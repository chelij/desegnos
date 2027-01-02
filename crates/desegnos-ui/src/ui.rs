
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

fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

fn button_frame(id: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into())
        .h(px(CONTROL_MD))
        .min_h(px(CONTROL_MD))
        .flex()
        .items_center()
        .text_size(px(TEXT_SM))
        .font_weight(WEIGHT_MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
}

fn control(id: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    button_frame(id)
        .justify_center()
        .gap(px(SPACE_3))
        .px(px(SPACE_5))
        .border_1()
        .border_color(t.border)
        .rounded(px(RADIUS_SM))
        .bg(t.surface_raised)
        .text_color(t.text)
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
}

fn hoverable(control: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    control
        .hover(move |d| d.bg(t.surface_muted))
        .active(move |d| d.bg(t.surface_sunken))
}

pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    hoverable(control(id, cx), cx).child(label.into())
}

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

pub fn icon_button(id: impl Into<SharedString>, name: &str, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    tinted_icon_button(id, name, t.text, cx)
}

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

pub(crate) fn square_action_frame(id: impl Into<SharedString>, side: f32) -> Stateful<Div> {
    div()
        .id(id.into())
        .w(px(side))
        .h(px(side))
        .min_h(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
}

pub fn icon_action(
    id: impl Into<SharedString>,
    name: &str,
    size: f32,
    color: Rgba,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let id = id.into();
    let group = SharedString::from(format!("icon-action-{id}"));
    square_action_frame(id, 28.)
        .group(group.clone())
        .min_w(px(28.))
        .border_color(rgba(0x00000000))
        .bg(rgba(0x00000000))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
        .hover(move |d| {
            d.bg(t.surface_raised)
                .border_color(t.surface_raised)
                .text_color(t.text)
        })
        .active(move |d| d.bg(t.surface_sunken))
        .child(icon(name, size, color).group_hover(group, move |d| d.text_color(t.text)))
}

pub fn active(control: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    control.bg(t.selected).border_color(t.accent)
}

pub fn disabled(control: Stateful<Div>) -> Stateful<Div> {
    control.opacity(0.4).cursor_default().tab_stop(false)
}

fn row_input(state: &Entity<InputState>, height: f32, disabled: bool) -> Input {
    Styled::h(Input::new(state).appearance(false), px(height))
        .px(px(SPACE_2))
        .text_size(px(TEXT_SM))
        .disabled(disabled)
}

pub type ScrubStart = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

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

const PROPERTY_LABEL_WIDTH: f32 = 68.;
pub const PROPERTY_NUMBER_MIN_WIDTH: f32 = 60.;
pub const PROPERTY_NUMBER_ROW_MIN_WIDTH: f32 = PROPERTY_LABEL_WIDTH + SPACE_4 + PROPERTY_NUMBER_MIN_WIDTH;

pub fn property_row(
    label: &str,
    scrub: Option<ScrubStart>,
    control: impl IntoElement,
    minimum: Pixels,
    cx: &App,
) -> Div {
    let t = tokens(cx);
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_start()
        .gap_x(px(SPACE_4))
        .gap_y(px(SPACE_2))
        .child(
            prefix_label(label.to_owned(), scrub, (t.muted, t.text))
                .w(px(PROPERTY_LABEL_WIDTH))
                .h(px(PROPS_FIELD))
                .flex()
                .items_center(),
        )
        .child(div().flex_1().min_w(minimum).child(control))
}

pub fn prefixed_field(
    key: impl Into<SharedString>,
    prefix: impl IntoElement,
    unit: Option<&str>,
    state: &Entity<InputState>,
    disabled: bool,
    scrub: Option<ScrubStart>,
    cx: &App,
) -> Stateful<Div> {
    prefixed_field_with(
        key,
        Some(prefix_label(prefix, scrub, (tokens(cx).muted, tokens(cx).text))),
        unit,
        state,
        disabled,
        cx,
    )
}

pub fn prefixed_field_with(
    key: impl Into<SharedString>,
    prefix: Option<Div>,
    unit: Option<&str>,
    state: &Entity<InputState>,
    disabled: bool,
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
        .children(prefix)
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
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(rgba(0x00000000))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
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

pub fn section_add_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    expanded: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let id = id.into();
    let group = SharedString::from(format!("section-add-{id}"));
    div()
        .id(id)
        .group(group.clone())
        .w(px(18.))
        .h(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .border_1()
        .border_color(rgba(0x00000000))
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
        .hover(move |d| d.bg(t.surface_muted))
        .tooltip(tip(label))
        .child(
            icon("plus", 12., if expanded { t.text } else { t.muted })
                .group_hover(group, move |d| d.text_color(t.text)),
        )
}

pub fn dock_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    hoverable(control(id, cx), cx).child(label.into())
}

pub fn add_modifier_button(
    id: impl Into<SharedString>,
    tooltip_text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    hoverable(control(id, cx), cx)
        .gap(px(SPACE_1))
        .tooltip(tip(tooltip_text.into()))
        .child(icon("plus", 11., t.muted))
        .child("Add modifier")
}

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
        .px(px(SPACE_1))
        .py(px(SPACE_1))
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(rgba(0x00000000))
        .text_size(px(TEXT_XS))
        .font_weight(WEIGHT_MEDIUM)
        .text_color(t.accent_ink)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
        .hover(move |d| d.text_color(t.accent_strong_hover))
        .child(label.into())
}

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

pub const COMPACT_SELECT_MENU_WIDTH: Pixels = px(176.);

pub fn select(
    state: &Entity<ChoiceState>,
    trigger_width: Option<Pixels>,
) -> Select<SearchableVec<ChoiceOption>> {
    let select = Select::new(state).empty(
        div()
            .px(px(SPACE_3))
            .py(px(SPACE_2))
            .text_size(px(TEXT_XS))
            .child("No options"),
    );
    match trigger_width {
        Some(width) => select.w(width).menu_width(width.max(COMPACT_SELECT_MENU_WIDTH)),
        None => select,
    }
}

pub fn props_select(
    state: &Entity<ChoiceState>,
    width: Option<Pixels>,
    cx: &App,
) -> Select<SearchableVec<ChoiceOption>> {
    let t = tokens(cx);
    select(state, width)
        .empty(
            div()
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .text_size(px(TEXT_XS))
                .text_color(t.muted)
                .child("No options"),
        )
        .small()
        .h(px(CONTROL_MD))
        .px(px(SPACE_4))
        .rounded(px(RADIUS_SM))
        .border_color(t.border)
        .bg(t.surface_raised)
        .text_size(px(TEXT_SM))
}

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

pub fn segmented_button_roving(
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
        .cursor_pointer()
        .focusable()
        .tab_stop(selected)
        .focus(move |s| s.border_color(t.accent));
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

pub fn segmented_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    height: f32,
    cx: &App,
) -> Stateful<Div> {
    segmented_button_roving(id, label, selected, height, cx)
}

pub fn primary_small(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    primary_button(id, label, cx)
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .px(px(SPACE_4))
        .text_size(px(TEXT_XS))
}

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
        ChipTone::Info => (t.accent_tint, t.accent_border_subtle, t.accent_ink),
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


pub fn close_button(id: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    close_button_with_tip(id, "Close", cx)
}

pub fn close_button_with_tip(
    id: impl Into<SharedString>,
    tooltip_text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let id = id.into();
    let group = SharedString::from(format!("close-btn-{id}"));
    square_action_frame(id, CONTROL_SM)
        .group(group.clone())
        .border_color(rgba(0x00000000))
        .bg(rgba(0x00000000))
        .text_color(t.muted)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
        .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
        .tooltip(tip(tooltip_text))
        .child(icon("close", ICON_MD, t.muted).group_hover(group, move |d| d.text_color(t.text)))
}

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
        .focusable()
        .tab_stop(!disabled)
        .focus(move |s| s.border_color(t.accent_ink))
        .child(knob);
    if disabled { switch.opacity(0.4).cursor_default() } else { switch }
}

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

pub fn tab(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    button_frame(id)
        .px(px(SPACE_4))
        .border_b_2()
        .border_color(if selected { t.accent } else { rgba(0x00000000) })
        .text_color(if selected { t.accent_ink } else { t.muted })
        .focusable()
        .tab_stop(selected)
        .focus(move |s| s.border_color(t.accent))
        .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
        .child(label.into())
}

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

pub fn check_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    checked: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let label = label.into();
    div()
        .id(id.into())
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(SPACE_4))
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(rgba(0x00000000))
        .text_size(px(TEXT_SM))
        .text_color(t.text)
        .cursor_pointer()
        .focusable()
        .tab_stop(true)
        .focus(move |s| s.border_color(t.accent))
        .tooltip(tip(label.clone()))
        .child(checkbox(checked, cx))
        .child(div().min_w(px(0.)).truncate().child(label))
}

pub fn h3(label: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .text_size(px(TEXT_MD))
        .font_weight(WEIGHT_SEMIBOLD)
        .text_color(t.text)
        .child(tracked(label, TEXT_MD, -0.015))
}

pub fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    section_label_tracked(label, 0.02, cx)
}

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

pub const CONTEXT_MENU_WIDTH: f32 = 256.;
pub const CONTEXT_MENU_ROW_HEIGHT: f32 = 28.;

pub fn context_menu_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
    check: Option<bool>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let mut row = div()
        .id(id.into())
        .h(px(CONTEXT_MENU_ROW_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .gap(px(SPACE_3))
        .px(px(SPACE_3))
        .rounded(px(RADIUS_SM))
        .text_size(px(TEXT_SM))
        .text_color(t.text);
    if let Some(checked) = check {
        row = row.child(
            div()
                .w(px(14.))
                .flex_none()
                .when(checked, |d| d.child("✓")),
        );
    }
    row.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .whitespace_nowrap()
            .truncate()
            .child(label.into()),
    )
    .child(
        div()
            .flex_none()
            .min_w(px(64.))
            .text_right()
            .whitespace_nowrap()
            .text_size(px(TEXT_XS))
            .text_color(t.muted)
            .child(shortcut.into()),
    )
}

pub fn isolate_floating_div(el: Div) -> Div {
    el.occlude()
        .cursor(CursorStyle::Arrow)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
}

pub fn isolate_floating(el: Stateful<Div>) -> Stateful<Div> {
    el.occlude()
        .cursor(CursorStyle::Arrow)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
}
