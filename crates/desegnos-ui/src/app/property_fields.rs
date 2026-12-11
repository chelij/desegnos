use super::*;
use super::properties::number;
use gpui_component::{
    input::{Input, InputEvent, InputState},
    select::SelectEvent,
    slider::{Slider, SliderEvent, SliderState},
};

pub(super) type Commit = Rc<dyn Fn(&mut AppView, &str, &mut Context<AppView>)>;
pub(super) type Resolve = Rc<dyn Fn(&str, &str) -> Option<String>>;
pub(super) type SliderCommit = Rc<dyn Fn(&mut AppView, f64, &mut Context<AppView>)>;
pub(super) type SliderPreview = Rc<dyn Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)>>;
pub(super) type TextPreview = Rc<dyn Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)>>;

#[derive(Clone)]
pub(super) struct FieldRule {
    valid: Rc<dyn Fn(&str) -> bool>,
    constraint: SharedString,
    resolve: Option<Resolve>,
    min: Option<f64>,
    max: Option<f64>,
    normalise: Option<Rc<dyn Fn(f64) -> f64>>,
}

impl FieldRule {
    pub(super) fn new(
        valid: impl Fn(&str) -> bool + 'static,
        constraint: impl Into<SharedString>,
    ) -> Self {
        Self {
            valid: Rc::new(valid),
            constraint: constraint.into(),
            resolve: None,
            min: None,
            max: None,
            normalise: None,
        }
    }

    pub(super) fn number(min: Option<f64>, max: Option<f64>) -> Self {
        Self::new(
            move |text| number(text).is_some_and(|value| within(value, min, max)),
            number_constraint(min, max),
        )
        .range(min, max)
        .arithmetic()
    }

    pub(super) fn optional_number(min: Option<f64>, max: Option<f64>) -> Self {
        Self::new(
            move |text| {
                text.trim().is_empty() || number(text).is_some_and(|value| within(value, min, max))
            },
            number_constraint(min, max),
        )
        .range(min, max)
        .arithmetic()
    }

    pub(super) fn whole(min: f64, max: f64) -> Self {
        Self::new(
            move |text| {
                text.trim()
                    .parse::<u32>()
                    .is_ok_and(|value| (min..=max).contains(&f64::from(value)))
            },
            format!(
                "Enter a whole number from {} to {}.",
                shown_number(min),
                shown_number(max)
            ),
        )
        .range(Some(min), Some(max))
        .arithmetic()
    }

    pub(super) fn normalised(mut self, normalise: impl Fn(f64) -> f64 + 'static) -> Self {
        self.normalise = Some(Rc::new(normalise));
        self
    }

    fn range(mut self, min: Option<f64>, max: Option<f64>) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    fn arithmetic(mut self) -> Self {
        self.resolve = Some(Rc::new(super::number_expression::resolve));
        self
    }
}

fn within(value: f64, min: Option<f64>, max: Option<f64>) -> bool {
    min.is_none_or(|min| value >= min) && max.is_none_or(|max| value <= max)
}

fn clamp_number(value: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    let value = min.map_or(value, |min| value.max(min));
    max.map_or(value, |max| value.min(max))
}

fn number_constraint(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!(
            "Enter a number from {} to {}.",
            shown_number(min),
            shown_number(max)
        ),
        (Some(min), None) => format!("Enter a number ≥ {}.", shown_number(min)),
        (None, Some(max)) => format!("Enter a number ≤ {}.", shown_number(max)),
        (None, None) => "Enter a number.".to_owned(),
    }
}

pub(super) struct SectionAdd {
    pub(super) label: &'static str,
    pub(super) expanded: bool,
    pub(super) action: fn(&mut AppView, &mut Context<AppView>),
}

pub(super) struct LabeledText<'a> {
    pub(super) key: &'a str,
    pub(super) label: &'a str,
    pub(super) value: Option<&'a str>,
    pub(super) placeholder: &'a str,
}

pub(super) struct PropertyInput {
    pub(super) state: Entity<InputState>,
    pub(super) initial: String,
    pub(super) commit: Commit,
    pub(super) preview: Option<TextPreview>,
    pub(super) enter_commits: bool,
    pub(super) wheel_commit: Option<Task<()>>,
    pub(super) rule: Option<FieldRule>,
}

pub(super) struct Scrub {
    key: String,
    start: f64,
    origin: f64,
    value: f64,
    moved: bool,
    min: Option<f64>,
    max: Option<f64>,
    normalise: Option<Rc<dyn Fn(f64) -> f64>>,
}

#[derive(Default)]
pub(super) struct PropertyFields {
    pub(super) inputs: BTreeMap<String, PropertyInput>,
    pub(super) pickers: BTreeMap<String, Entity<gpui_component::color_picker::ColorPickerState>>,
    pub(super) images: BTreeMap<Uuid, Option<Arc<Image>>>,
    pub(super) attachment_images: BTreeMap<String, Option<Arc<Image>>>,
    pub(super) images_loading: usize,
    pub(super) sliders: BTreeMap<String, Entity<gpui_component::slider::SliderState>>,
    pub(super) slider_preview: Option<f64>,
    pub(super) slider_commit: Option<SliderCommit>,
    pub(super) slider_preview_project: Option<SliderPreview>,
    pub(super) scrub: Option<Scrub>,
    pub(super) constraints: BTreeMap<String, (u64, SharedString)>,
    pub(super) constraint_attempt: u64,
}

impl PropertyFields {
    pub(super) fn clear(&mut self) {
        self.inputs.clear();
        self.pickers.clear();
        self.sliders.clear();
        self.slider_preview = None;
        self.slider_commit = None;
        self.slider_preview_project = None;
        self.scrub = None;
        self.images.clear();
        self.attachment_images.clear();
        self.constraints.clear();
    }
}

pub(super) fn shown_number(value: f64) -> String {
    let rounded = (value * 100.).round() / 100.;
    if rounded.fract() == 0. {
        format!("{rounded:.0}")
    } else {
        rounded.to_string()
    }
}

fn property_hover_name(key: &str) -> Option<&'static str> {
    Some(match key {
        "property-width" => "Width",
        "property-height" => "Height",
        "property-x" => "X position",
        "property-y" => "Y position",
        "property-rotation" => "Rotation",
        "property-sizing-width" => "Width sizing: Fixed, Hug content, or Fill available space",
        "property-sizing-height" => "Height sizing: Fixed, Hug content, or Fill available space",
        "property-limit-minWidth" => "Minimum width",
        "property-limit-maxWidth" => "Maximum width",
        "property-limit-minHeight" => "Minimum height",
        "property-limit-maxHeight" => "Maximum height",
        "property-padding" => "Padding inside the container",
        "property-padding-top" => "Top padding",
        "property-padding-right" => "Right padding",
        "property-padding-bottom" => "Bottom padding",
        "property-padding-left" => "Left padding",
        "property-text-size" => "Font size",
        "property-text-weight" => "Font weight",
        "property-text-line-height" => "Line height",
        "property-text-letter-spacing" => "Letter spacing",
        "property-stroke-width" => "Stroke width",
        "property-radius" => "Corner radius",
        "property-opacity" | "property-opacity-slider" => "Opacity",
        "property-color-filter" => "Colour filter",
        "property-filter-strength" | "property-filter-slider" => "Filter strength",
        "property-shadow-x" => "Horizontal shadow offset",
        "property-shadow-y" => "Vertical shadow offset",
        "property-shadow-blur" => "Shadow blur",
        "property-css-animation" => "Animation",
        "property-css-animation-dur" => "Animation duration",
        "property-css-animation-delay" => "Animation delay",
        "property-css-hover" => "Hover effect",
        _ => return None,
    })
}

pub(super) enum NumberFieldPrefix<'a> {
    Text(&'a str),
    Icon(&'a str),
}

impl<'a> From<&'a str> for NumberFieldPrefix<'a> {
    fn from(prefix: &'a str) -> Self {
        Self::Text(prefix)
    }
}

impl AppView {
    pub(super) fn properties_busy(&self) -> bool {
        self.pending.iter().any(|p| p.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(command, ..)| command == "edit_project")
    }

    pub(super) fn property_action(
        &self,
        action: Stateful<Div>,
        click: impl Fn(&mut AppView, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.properties_busy() {
            return crate::ui::disabled(action);
        }
        action.on_click(cx.listener(move |s, _, _, cx| click(s, cx)))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn property_state(
        &mut self,
        key: &str,
        value: &str,
        placeholder: &str,
        mode: FieldMode,
        enter_commits: bool,
        commit: Commit,
        rule: Option<FieldRule>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(existing) = self.property_fields.inputs.get(key) {
            let state = existing.state.clone();
            let (replaced, adopt_initial) = if existing.initial == value {
                (false, false)
            } else {
                let input = state.read(cx);
                let current = input.text();
                let replaced = !input.focus_handle(cx).is_focused(window)
                    && current == existing.initial.as_str();
                (replaced, replaced || current == value)
            };
            if replaced {
                state.update(cx, |input, cx| {
                    input.set_value(value.to_owned(), window, cx)
                });
            }
            if let Some(existing) = self.property_fields.inputs.get_mut(key) {
                if adopt_initial {
                    existing.initial = value.to_owned();
                }
                existing.commit = commit;
                existing.enter_commits = enter_commits;
                existing.rule = rule;
            }
            return state;
        }
        let state = cx.new(|cx| {
            mode.input(InputState::new(window, cx).placeholder(placeholder.to_owned()))
                .default_value(value.to_owned())
        });
        let owned = key.to_owned();
        cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let mut changed = s.property_fields.constraints.remove(&owned).is_some();
                if let Some(preview) = s
                    .property_fields
                    .inputs
                    .get(&owned)
                    .and_then(|field| field.preview.clone())
                {
                    let live = input.read(cx).value().to_string();
                    if let Some((project, page)) = preview(s, &live) {
                        s.show_preview(project, page);
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            }
            let commit_now = match event {
                InputEvent::Blur => true,
                InputEvent::PressEnter { secondary: false } => s
                    .property_fields
                    .inputs
                    .get(&owned)
                    .is_some_and(|field| field.enter_commits),
                _ => false,
            };
            if !commit_now {
                return;
            }
            if let Some(field) = s.property_fields.inputs.get_mut(&owned) {
                field.wheel_commit = None;
            }
            let Some((text, initial, commit, rule)) =
                s.property_fields.inputs.get(&owned).map(|field| {
                    (
                        input.read(cx).value().to_string(),
                        field.initial.clone(),
                        field.commit.clone(),
                        field.rule.clone(),
                    )
                })
            else {
                return;
            };
            if text == initial {
                return;
            }
            let resolved = match rule {
                Some(rule) => {
                    let resolved = match &rule.resolve {
                        Some(resolve) => resolve(&text, &initial),
                        None => Some(text.clone()),
                    };
                    match resolved.filter(|resolved| (rule.valid)(resolved)) {
                        Some(resolved) => resolved,
                        None => {
                            s.show_constraint(&owned, rule.constraint, cx);
                            return;
                        }
                    }
                }
                None => text.clone(),
            };
            if resolved == initial {
                if s.property_fields
                    .inputs
                    .get(&owned)
                    .is_some_and(|field| field.preview.is_some())
                {
                    s.refresh();
                    cx.notify();
                }
                return;
            }
            if resolved != text {
                input.update(cx, |input, cx| {
                    input.set_value(resolved.clone(), window, cx)
                });
            }
            s.property_fields.constraints.remove(&owned);
            commit(s, &resolved, cx);
        })
        .detach();
        self.property_fields.inputs.insert(
            key.to_owned(),
            PropertyInput {
                state: state.clone(),
                initial: value.to_owned(),
                commit,
                preview: None,
                enter_commits,
                wheel_commit: None,
                rule,
            },
        );
        state
    }

    fn show_constraint(&mut self, key: &str, constraint: SharedString, cx: &mut Context<Self>) {
        self.property_fields.constraint_attempt += 1;
        let attempt = self.property_fields.constraint_attempt;
        self.property_fields
            .constraints
            .insert(key.to_owned(), (attempt, constraint));
        let field = key.to_owned();
        cx.spawn(async move |s, cx| {
            Timer::after(Duration::from_millis(2500)).await;
            let _ = s.update(cx, |s, cx| {
                let stale = s
                    .property_fields
                    .constraints
                    .get(&field)
                    .is_some_and(|(shown, _)| *shown == attempt);
                if stale {
                    s.property_fields.constraints.remove(&field);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn constraint_hint(&self, key: &str, cx: &App) -> Option<Div> {
        let (_, constraint) = self.property_fields.constraints.get(key)?;
        let t = crate::theme::tokens(cx);
        Some(
            div()
                .absolute()
                .left(px(0.))
                .top(px(crate::theme::PROPS_FIELD + 4.))
                .max_w(px(220.))
                .px(px(crate::theme::SPACE_4))
                .py(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.danger)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.text)
                .child(constraint.clone()),
        )
    }

    pub(super) fn field_text(
        &mut self,
        key: &str,
        value: Option<&str>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let state = self.property_state(
            key,
            value.unwrap_or_default(),
            placeholder,
            FieldMode::Single,
            true,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        div()
            .w_full()
            .min_w(px(0.))
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::field_input(&state, cx).disabled(busy))
    }

    pub(super) fn field_labeled_text(
        &mut self,
        field: LabeledText<'_>,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let LabeledText {
            key,
            label,
            value,
            placeholder,
        } = field;
        let busy = self.properties_busy();
        let state = self.property_state(
            key,
            value.unwrap_or_default(),
            placeholder,
            FieldMode::Single,
            true,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(label.to_owned()),
            )
            .child(crate::ui::field_input(&state, cx).disabled(busy))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_note(
        &mut self,
        key: &str,
        label: &str,
        value: &str,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.property_state(
            key,
            value,
            placeholder,
            FieldMode::Multiline,
            false,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        let t = crate::theme::tokens(cx);
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child(label.to_owned()),
            )
            .child(
                Input::new(&state)
                    .small()
                    .h(px(96.))
                    .w_full()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM)),
            )
    }

    pub(super) fn field_long_text_preview(
        &mut self,
        key: &str,
        value: Option<&str>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.property_state(
            key,
            value.unwrap_or_default(),
            placeholder,
            FieldMode::Multiline,
            true,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        if let Some(field) = self.property_fields.inputs.get_mut(key) {
            field.preview = Some(Rc::new(preview));
        }
        let t = crate::theme::tokens(cx);
        div().w_full().min_w(px(0.)).child(
            Input::new(&state)
                .small()
                .h(px(96.))
                .w_full()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM)),
        )
    }

    pub(super) fn field_long_text(
        &mut self,
        key: &str,
        value: Option<&str>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.property_state(
            key,
            value.unwrap_or_default(),
            placeholder,
            FieldMode::Multiline,
            true,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        let t = crate::theme::tokens(cx);
        div().w_full().min_w(px(0.)).child(
            Input::new(&state)
                .small()
                .h(px(96.))
                .w_full()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM)),
        )
    }

    fn queue_property_wheel_commit(&mut self, key: String, value: String, cx: &mut Context<Self>) {
        let Some(field) = self.property_fields.inputs.get_mut(&key) else {
            return;
        };
        field.wheel_commit = Some(cx.spawn(async move |view, cx| {
            loop {
                // Accumulate a wheel burst and wait for any earlier edit to settle.
                Timer::after(Duration::from_millis(75)).await;
                let done = view.update(cx, |s, cx| {
                    if s.properties_busy() {
                        return false;
                    }
                    if let Some(field) = s.property_fields.inputs.get(&key)
                        && field.initial != value
                        && field.state.read(cx).value().as_str() == value
                    {
                        let commit = field.commit.clone();
                        commit(s, &value, cx);
                        cx.notify();
                    }
                    true
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn number_field_frame(
        &mut self,
        key: &str,
        value: Option<f64>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        rule: FieldRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Div, bool, Option<crate::ui::ScrubStart>, Option<Div>) {
        let text = value.map(shown_number).unwrap_or_default();
        let busy = self.properties_busy();
        let commit_rc: Commit = Rc::new(commit);
        let state = self.property_state(
            key,
            &text,
            placeholder,
            FieldMode::Single,
            true,
            commit_rc.clone(),
            Some(rule.clone()),
            window,
            cx,
        );
        let scrub = if busy {
            None
        } else {
            Some(self.scrub_start(key, &rule, &state, cx))
        };
        let hint = self.constraint_hint(key, cx);
        let nudge_state = state.clone();
        let nudge_rule = rule.clone();
        let nudge_commit = commit_rc.clone();
        let scroll_state = state.clone();
        let scroll_rule = rule;
        let scroll_key = key.to_owned();
        let frame = div()
            .relative()
            .w_full()
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .on_scroll_wheel(cx.listener(move |s, e: &ScrollWheelEvent, window, cx| {
                if !scroll_state.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                let dy = f64::from(e.delta.pixel_delta(px(16.)).y);
                if dy.abs() < 0.01 {
                    return;
                }
                cx.stop_propagation();
                let dir = if dy > 0.0 { 1.0 } else { -1.0 };
                let step = if e.modifiers.shift { 10.0 } else { 1.0 };
                let text = scroll_state.read(cx).value();
                let current = number(&text).unwrap_or(0.0);
                let mut next = clamp_number(
                    (current + dir * step).round(), scroll_rule.min, scroll_rule.max,
                );
                if let Some(normalise) = &scroll_rule.normalise {
                    next = normalise(next);
                }
                let formatted = shown_number(next);
                if text.as_str() == formatted {
                    return;
                }
                scroll_state.update(cx, |input, cx| {
                    input.set_value(formatted.clone(), window, cx)
                });
                s.queue_property_wheel_commit(scroll_key.clone(), formatted, cx);
                cx.notify();
            }))
            .when(!busy, |field| {
                field.on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    let mods = e.keystroke.modifiers;
                    if e.keystroke.key.eq_ignore_ascii_case("z")
                        && (mods.control || mods.platform)
                        && !mods.alt
                    {
                        window.focus(&s.focus);
                        if mods.shift {
                            s.redo(cx);
                        } else {
                            s.undo(cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    let dir = match e.keystroke.key.as_str() {
                        "up" => 1.0,
                        "down" => -1.0,
                        _ => return,
                    };
                    let current = number(&nudge_state.read(cx).value()).unwrap_or(0.0);
                    let step = if e.keystroke.modifiers.shift { 10.0 } else { 1.0 };
                    let mut next = current + dir * step;
                    if let Some(min) = nudge_rule.min {
                        next = next.max(min);
                    }
                    if let Some(max) = nudge_rule.max {
                        next = next.min(max);
                    }
                    if let Some(normalise) = &nudge_rule.normalise {
                        next = normalise(next);
                    }
                    let formatted = shown_number(next);
                    nudge_state.update(cx, |input, cx| {
                        input.set_value(formatted.clone(), window, cx)
                    });
                    nudge_commit(s, &formatted, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
            });
        (state, frame, busy, scrub, hint)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_number<'a>(
        &mut self,
        key: &str,
        prefix: impl Into<NumberFieldPrefix<'a>>,
        unit: Option<&str>,
        value: Option<f64>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        rule: FieldRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (state, frame, busy, scrub, hint) =
            self.number_field_frame(key, value, placeholder, commit, rule, window, cx);
        let field = match prefix.into() {
            NumberFieldPrefix::Text(prefix) => crate::ui::prefixed_field(
                SharedString::from(format!("field-{key}")),
                prefix.to_owned(),
                unit,
                &state,
                busy,
                scrub,
                cx,
            ),
            NumberFieldPrefix::Icon(icon_name) => crate::ui::prefixed_icon_field(
                SharedString::from(format!("field-{key}")),
                icon_name,
                unit,
                &state,
                busy,
                scrub,
                cx,
            ),
        };
        let field = field.when_some(property_hover_name(key), |field, name| field.tooltip(crate::ui::tip(name)));
        frame.child(field).children(hint)
    }

    pub(super) fn field_choice(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choices: &[(&'static str, &'static str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        self.field_choice_inner(key, label, value, choices, choose, None, cx)
    }

    pub(super) fn field_choice_preview(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choices: &[(&'static str, &'static str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)> + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        self.field_choice_inner(key, label, value, choices, choose, Some(Rc::new(preview)), cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn field_choice_inner(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choices: &[(&'static str, &'static str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        preview: Option<Rc<dyn Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)>>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let choose = Rc::new(choose);
        let mut segmented = crate::ui::segmented_track(cx);
        for (id, text) in choices {
            let selected = value == Some(*id);
            let picked = (*id).to_owned();
            let choose = choose.clone();
            let button = crate::ui::segmented_button(
                SharedString::from(format!("{key}-{id}")),
                *text,
                selected,
                22.,
                cx,
            );
            segmented = segmented.child(if busy {
                button
            } else {
                let button = if let Some(preview) = preview.clone() {
                    let preview_value = (*id).to_owned();
                    let hover_token = format!("{key}:choice:{id}");
                    button.on_hover(cx.listener(move |s, hovered: &bool, _, cx| {
                        if *hovered {
                            s.cache
                                .insert("property-hover-preview".into(), json!(hover_token));
                            if let Some((project, page)) = preview(s, &preview_value) {
                                s.show_preview(project, page);
                                cx.notify();
                            }
                        } else if s.cache.get("property-hover-preview") == Some(&json!(hover_token))
                        {
                            s.cache.remove("property-hover-preview");
                            s.refresh();
                            cx.notify();
                        }
                    }))
                } else {
                    button
                };
                button.on_click(cx.listener(move |s, _, _, cx| {
                    s.cache.remove("property-hover-preview");
                    choose(s, &picked, cx);
                }))
            });
        }
        let mut row = div().w_full().min_w(px(0.)).flex().items_center().gap(px(crate::theme::SPACE_4));
        if !label.is_empty() {
            row = row.child(
                div()
                    .flex_none()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(label.to_owned()),
            );
        }
        row.when(busy, |row| row.opacity(0.4).cursor_default())
            .child(div().flex_1().min_w(px(0.)).child(segmented))
    }

    pub(super) fn field_slider(
        &mut self,
        key: &str,
        percent: Option<f64>,
        commit: impl Fn(&mut AppView, f64, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.properties_busy();
        let settle: SliderCommit = Rc::new(commit);
        self.property_fields.slider_commit = Some(settle);
        self.property_fields.slider_preview_project = Some(Rc::new(preview));
        let shown = self.property_fields.slider_preview.or(percent).unwrap_or(0.);
        let state = match self.property_fields.sliders.get(key).cloned() {
            Some(state) => state,
            None => {
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(0.)
                        .max(100.)
                        .step(1.)
                        .default_value(shown as f32)
                });
                cx.subscribe(&state, move |s, _, event: &SliderEvent, cx| {
                    let SliderEvent::Change(value) = event;
                    if s.properties_busy() {
                        return;
                    }
                    let percent = f64::from(value.start());
                    if s.property_fields.slider_preview != Some(percent) {
                        s.property_fields.slider_preview = Some(percent);
                        if s.property_fields.slider_preview_project.is_some() {
                            s.queue_slider_preview(cx);
                        }
                        cx.notify();
                    }
                })
                .detach();
                self.property_fields
                    .sliders
                    .insert(key.to_owned(), state.clone());
                state
            }
        };
        if (state.read(cx).value().start() - shown as f32).abs() > 0.5 {
            state.update(cx, |state, cx| state.set_value(shown as f32, window, cx));
        }
        let t = crate::theme::tokens(cx);
        div().id(SharedString::from(format!("{key}-hover")))
            .when_some(property_hover_name(key), |field, name| field.tooltip(crate::ui::tip(name)))
            .w_full().when(busy, |el| el.opacity(0.4)).child(
            Slider::new(&state)
                .horizontal()
                .w_full()
                .h(px(crate::theme::PROPS_FIELD))
                .bg(t.border)
                .text_color(t.accent)
                .disabled(busy),
        )
    }

    pub(super) fn settle_slider_preview(&mut self, cx: &mut Context<Self>) {
        let Some(percent) = self.property_fields.slider_preview.take() else {
            return;
        };
        let Some(commit) = self.property_fields.slider_commit.clone() else {
            return;
        };
        commit(self, percent, cx);
    }

    fn queue_slider_preview(&mut self, cx: &mut Context<Self>) {
        if self.slider_preview_queued {
            return;
        }
        self.slider_preview_queued = true;
        cx.spawn(async move |view, cx| {
            Timer::after(Duration::from_millis(0)).await;
            view.update(cx, |s, cx| {
                s.slider_preview_queued = false;
                let Some(percent) = s.property_fields.slider_preview else {
                    return;
                };
                let Some(build) = s.property_fields.slider_preview_project.clone() else {
                    return;
                };
                if let Some((project, page)) = build(s, percent) {
                    let page = page.filter(|page| {
                        page_local_preview(
                            s.session.project(),
                            &project,
                            *page,
                            s.play.is_some() || s.width_preview.is_some() || s.drag.is_some(),
                        )
                    });
                    s.show_preview(project, page);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn scrub_start(
        &self,
        key: &str,
        rule: &FieldRule,
        state: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> crate::ui::ScrubStart {
        let key = key.to_owned();
        let state = state.clone();
        let (min, max, normalise) = (rule.min, rule.max, rule.normalise.clone());
        Rc::new(cx.listener(move |s, e: &MouseDownEvent, _, cx| {
            let draft = state.read(cx).value().to_string();
            let current = draft
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite());
            let origin = current.unwrap_or(min.unwrap_or(0.));
            s.property_fields.scrub = Some(Scrub {
                key: key.clone(),
                start: f64::from(e.position.x),
                origin,
                value: clamp_number(origin, min, max),
                moved: false,
                min,
                max,
                normalise: normalise.clone(),
            });
            cx.notify();
        }))
    }

    pub(super) fn scrub_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (key, text) = {
            let Some(scrub) = self.property_fields.scrub.as_mut() else {
                return false;
            };
            let distance = f64::from(e.position.x) - scrub.start;
            if !scrub.moved && distance.abs() < 1. {
                return true;
            }
            scrub.moved = true;
            let steps = distance / 2. * (if e.modifiers.shift { 10. } else { 1. });
            scrub.value = clamp_number(scrub.origin + steps, scrub.min, scrub.max);
            (scrub.key.clone(), shown_number(scrub.value))
        };
        if let Some(field) = self.property_fields.inputs.get(&key) {
            field
                .state
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        cx.notify();
        true
    }

    pub(super) fn settle_scrub(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scrub) = self.property_fields.scrub.take() else {
            return;
        };
        let Some(field) = self.property_fields.inputs.get(&scrub.key) else {
            return;
        };
        let state = field.state.clone();
        let initial = field.initial.clone();
        let commit = field.commit.clone();
        if !scrub.moved {
            let focus = state.read(cx).focus_handle(cx);
            window.focus(&focus);
            return;
        }
        let value = match &scrub.normalise {
            Some(normalise) => normalise(scrub.value),
            None => scrub.value,
        };
        let next = shown_number(value);
        state.update(cx, |input, cx| input.set_value(next.clone(), window, cx));
        if next == initial {
            return;
        }
        commit(self, &next, cx);
    }

    pub(super) fn field_segmented(
        &mut self,
        key: &str,
        value: Option<&str>,
        choices: &[(&'static str, &'static str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let choose = Rc::new(choose);
        let mut row = crate::ui::segmented_track(cx).flex_none();
        for (id, text) in choices {
            let selected = value == Some(*id);
            let picked = (*id).to_owned();
            let choose = choose.clone();
            let button = crate::ui::segmented_button(
                SharedString::from(format!("{key}-{id}")),
                *text,
                selected,
                20.,
                cx,
            )
            .flex_none()
            .flex_basis(gpui::auto())
            .px(px(crate::theme::SPACE_3))
            .text_size(px(crate::theme::TEXT_XS));
            row = row.child(if busy {
                button
            } else {
                button.on_click(cx.listener(move |s, _, _, cx| choose(s, &picked, cx)))
            });
        }
        row.when(busy, |row| row.opacity(0.4).cursor_default())
    }

    pub(super) fn field_check(
        &mut self,
        key: &str,
        label: &str,
        checked: bool,
        toggle: impl Fn(&mut AppView, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let busy = self.properties_busy();
        let boxed = if checked {
            div()
                .size_full()
                .bg(t.accent)
                .flex()
                .items_center()
                .justify_center()
                .child(icon("check", 10., rgb(0xffffff)))
        } else {
            div().size_full().bg(t.surface_raised)
        };
        div()
            .id(SharedString::from(format!("{key}-check")))
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_4))
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .when(!busy, |row| row.cursor_pointer())
            .child(
                div()
                    .flex_none()
                    .w(px(14.))
                    .h(px(14.))
                    .overflow_hidden()
                    .rounded(px(crate::theme::RADIUS_XS))
                    .border_1()
                    .border_color(t.border)
                    .child(boxed),
            )
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child(label.to_owned()),
            )
            .when(!busy, |row| {
                row.on_click(cx.listener(move |s, _, _, cx| toggle(s, cx)))
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_select(
        &mut self,
        key: &str,
        width: Option<Pixels>,
        value: &str,
        choices: &[(&str, &str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.properties_busy();
        let (state, fresh) = self.fields.labelled_choice(
            key,
            choices
                .iter()
                .map(|(value, label)| crate::widgets::ChoiceOption {
                    label: (*label).into(),
                    value: (*value).into(),
                })
                .collect(),
            value,
            window,
            cx,
        );
        if fresh {
            let choose = Rc::new(choose);
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if s.properties_busy() {
                    return;
                }
                if let SelectEvent::Confirm(Some(value)) = event {
                    choose(s, value, cx);
                }
            })
            .detach();
        }
        div()
            .id(SharedString::from(format!("{key}-hover")))
            .when_some(property_hover_name(key), |field, name| field.tooltip(crate::ui::tip(name)))
            .flex_none()
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .child(crate::ui::props_caret(&state, width.unwrap_or(px(32.)), cx).disabled(busy))
    }

    pub(super) fn property_section(
        &mut self,
        id: &'static str,
        title: &str,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, None, body, cx)
    }

    pub(super) fn property_section_add(
        &mut self,
        id: &'static str,
        title: &str,
        add: SectionAdd,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, Some(add), body, cx)
    }

    fn property_section_with(
        &mut self,
        id: &'static str,
        title: &str,
        add: Option<SectionAdd>,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let open = self.property_section_open(id);
        let add_button = add.map(|add| {
            crate::ui::section_add_button(
                SharedString::from(format!("property-section-add-{id}")),
                add.label,
                add.expanded,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                (add.action)(s, cx);
            }))
        });
        let header = crate::ui::section_header(
            SharedString::from(format!("property-section-{id}")),
            title.to_owned(),
            open,
            add_button,
            cx,
        )
        .on_click(cx.listener(move |s, _, _, cx| {
            s.toggle_section(id);
            cx.notify();
        }));
        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .pt(px(crate::theme::PROPS_ROW))
            .border_t_1()
            .border_color(t.border_soft)
            .child(header);
        if open {
            section = section.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW))
                    .child(body),
            );
        }
        section
    }

    pub(super) fn property_section_open(&self, id: &str) -> bool {
        super::CollapsedSections::open(&self.cache, "properties-collapsed", id)
    }

    fn toggle_section(&mut self, id: &str) {
        super::CollapsedSections::toggle(&mut self.cache, "properties-collapsed", id);
    }
}
