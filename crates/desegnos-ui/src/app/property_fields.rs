//! Small property-panel controls: draft fields that commit on Enter or blur, segmented
//! choices, check rows and collapsible sections. Values arrive as `Option`, where `None` is
//! the "Mixed" state of a multi-selection. Every control commits through a closure that gets
//! the raw draft text, so one control can edit all selected layers.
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

/// React's `useFieldDraft` constraint: what a draft must be before it commits, and the hint
/// shown under the field when the last entry was rejected.
#[derive(Clone)]
pub(super) struct FieldRule {
    valid: Rc<dyn Fn(&str) -> bool>,
    constraint: SharedString,
    /// React's `resolve`: turns a draft into the text to commit, or `None` when invalid.
    resolve: Option<Resolve>,
    /// The bounds the value is checked against and a scrub clamps to.
    min: Option<f64>,
    max: Option<f64>,
    /// React's `normalise`, for values such as an angle that has a natural range.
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

    /// React's `CompactNumberField`: a number within the field's bounds.
    pub(super) fn number(min: Option<f64>, max: Option<f64>) -> Self {
        Self::new(
            move |text| number(text).is_some_and(|value| within(value, min, max)),
            number_constraint(min, max),
        )
        .range(min, max)
        .arithmetic()
    }

    /// A number field that accepts an empty draft to clear the value.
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

    /// A boundary side: a whole number within `min..=max`.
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

    /// Apply `normalise` to a scrubbed value before it commits.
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

/// React's `PropsSection add`: a header '+' with its tooltip label, whether its row is open,
/// and what pressing it does.
pub(super) struct SectionAdd {
    pub(super) label: &'static str,
    pub(super) expanded: bool,
    pub(super) action: fn(&mut AppView, &mut Context<AppView>),
}

/// A labelled text field's own text: its draft key, the muted label above it, the current
/// value (`None` when a multi-selection differs) and the placeholder of an empty draft.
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
    /// Multiline code editors keep Enter for newlines; ordinary fields commit on it.
    pub(super) enter_commits: bool,
    /// What the field accepts, when a rejected entry must be explained rather than kept.
    pub(super) rule: Option<FieldRule>,
}

/// React's prefix scrub: dragging a number field's label changes its value by one unit per
/// two pixels, ten while Shift is held, and commits once on release.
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
    /// Decoded thumbnails for request attachment chips, by attachment id.
    pub(super) attachment_images: BTreeMap<String, Option<Arc<Image>>>,
    pub(super) images_loading: usize,
    pub(super) sliders: BTreeMap<String, Entity<gpui_component::slider::SliderState>>,
    /// The slider's dragged value while the pointer is down; it commits once on release.
    pub(super) slider_preview: Option<f64>,
    pub(super) slider_commit: Option<SliderCommit>,
    /// The number field whose prefix is being dragged, and the value it shows meanwhile.
    pub(super) scrub: Option<Scrub>,
    /// The hint under a field whose last entry was rejected, with the attempt that showed it so
    /// an older timer cannot clear a newer hint.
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
        self.scrub = None;
        self.images.clear();
        self.attachment_images.clear();
        self.constraints.clear();
    }
}

/// Numbers show rounded to at most two decimals, like every other editor field.
pub(super) fn shown_number(value: f64) -> String {
    let rounded = (value * 100.).round() / 100.;
    if rounded.fract() == 0. {
        format!("{rounded:.0}")
    } else {
        rounded.to_string()
    }
}

impl AppView {
    /// React's `busy`: an edit is in flight or queued, so every property field and action is
    /// inert until it lands.
    pub(super) fn properties_busy(&self) -> bool {
        self.pending.iter().any(|p| p.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(command, ..)| command == "edit_project")
    }

    /// A dock action that goes inert while an edit is in flight, like React's `disabled`.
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
            let initial = existing.initial.clone();
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            let current = state.read(cx).value().to_string();
            // A native draft may lag behind a React-style echo; only acknowledge a matching
            // text, and only overwrite a field the user is not editing.
            let replaced = !focused && initial != value && current == initial;
            if replaced {
                state.update(cx, |input, cx| {
                    input.set_value(value.to_owned(), window, cx)
                });
            }
            if let Some(existing) = self.property_fields.inputs.get_mut(key) {
                if replaced || current == value {
                    existing.initial = value.to_owned();
                }
                existing.commit = commit;
                existing.enter_commits = enter_commits;
                existing.rule = rule;
            }
            return state;
        }
        let state = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder(placeholder.to_owned());
            let input = match mode {
                FieldMode::Multiline => input.multi_line(true),
                FieldMode::Password => input.masked(true),
                FieldMode::SingleClearing => input.clean_on_escape(),
                FieldMode::Single => input,
            };
            input.default_value(value.to_owned())
        });
        let owned = key.to_owned();
        cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
            if matches!(event, InputEvent::Change)
                && s.property_fields.constraints.remove(&owned).is_some()
            {
                cx.notify();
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
                return;
            }
            if resolved != text {
                // Show the resolved expression before the edit lands, like React.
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
                enter_commits,
                rule,
            },
        );
        state
    }

    /// Keep the rejected draft, like React, and explain it under the field for a moment.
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

    /// React's `.property-constraint`: the hint a rejected entry leaves under its field.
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

    /// A `.dock-field`: a muted label above a full-width text input.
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
                .h(px(64.))
                .w_full()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM)),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_number(
        &mut self,
        key: &str,
        prefix: &str,
        unit: Option<&str>,
        value: Option<f64>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        rule: FieldRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = value.map(shown_number).unwrap_or_default();
        let busy = self.properties_busy();
        let state = self.property_state(
            key,
            &text,
            placeholder,
            FieldMode::Single,
            true,
            Rc::new(commit),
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
        div()
            .relative()
            .w_full()
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::prefixed_field(
                SharedString::from(format!("field-{key}")),
                prefix.to_owned(),
                unit,
                &state,
                busy,
                scrub,
                cx,
            ))
            .children(hint)
    }

    /// A `.props-num` whose prefix is an icon instead of a letter.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn field_number_icon(
        &mut self,
        key: &str,
        icon_name: &str,
        unit: Option<&str>,
        value: Option<f64>,
        placeholder: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        rule: FieldRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = value.map(shown_number).unwrap_or_default();
        let busy = self.properties_busy();
        let state = self.property_state(
            key,
            &text,
            placeholder,
            FieldMode::Single,
            true,
            Rc::new(commit),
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
        div()
            .relative()
            .w_full()
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::prefixed_icon_field(
                SharedString::from(format!("field-{key}")),
                icon_name,
                unit,
                &state,
                busy,
                scrub,
                cx,
            ))
            .children(hint)
    }

    /// A segmented row of mutually exclusive choices with a muted label on the left.
    pub(super) fn field_choice(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choices: &[(&'static str, &'static str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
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
                button.on_click(cx.listener(move |s, _, _, cx| choose(s, &picked, cx)))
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

    /// A slim slider for percentages; it previews while dragging and commits once on release,
    /// like the web editor's opacity slider.
    pub(super) fn field_slider(
        &mut self,
        key: &str,
        percent: Option<f64>,
        commit: impl Fn(&mut AppView, f64, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let settle: SliderCommit = Rc::new(commit);
        self.property_fields.slider_commit = Some(settle);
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
                    // A change made while an edit is in flight must not queue another.
                    if s.properties_busy() {
                        return;
                    }
                    let percent = f64::from(value.start());
                    if s.property_fields.slider_preview != Some(percent) {
                        s.property_fields.slider_preview = Some(percent);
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
        div().w_full().when(busy, |el| el.opacity(0.4)).child(
            Slider::new(&state)
                .horizontal()
                .w_full()
                .h(px(crate::theme::PROPS_FIELD))
                .bg(t.border)
                .text_color(t.accent)
                .disabled(busy),
        )
    }

    /// React settles the opacity slider on release, so the whole drag is one undo step.
    pub(super) fn settle_slider_preview(&mut self, cx: &mut Context<Self>) {
        let Some(percent) = self.property_fields.slider_preview.take() else {
            return;
        };
        let Some(commit) = self.property_fields.slider_commit.clone() else {
            return;
        };
        commit(self, percent, cx);
    }

    /// React's `beginScrub`: a press on a number field's prefix starts a drag that changes the
    /// value, from the draft it shows or this bound when the draft is not a number.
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

    /// Continue a prefix scrub, showing its value without committing it; returns whether the
    /// move belonged to one, like React's pointer capture.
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

    /// React's `endScrub`: a release commits the scrubbed value once, and a plain press focuses
    /// the field instead.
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

    /// Segmented buttons without a label, sized to their text; used inside titles.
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
    ) -> Div {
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
            .flex_none()
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .child(crate::ui::props_caret(&state, width.unwrap_or(px(32.)), cx).disabled(busy))
    }

    /// A collapsible Properties section: muted title with a caret on the right.
    pub(super) fn property_section(
        &mut self,
        id: &'static str,
        title: &str,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, None, body, cx)
    }

    /// The same section with React's `PropsSection add`: a '+' beside the title that opens an
    /// add row, placed ahead of the caret.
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
                // The header toggles the section; the '+' only opens its add row.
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
        !self
            .cache
            .get("properties-collapsed")
            .and_then(Value::as_array)
            .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(id)))
    }

    fn toggle_section(&mut self, id: &str) {
        let mut list = self
            .cache
            .get("properties-collapsed")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        match list.iter().position(|v| v.as_str() == Some(id)) {
            Some(index) => {
                list.remove(index);
            }
            None => list.push(json!(id)),
        }
        self.cache
            .insert("properties-collapsed".into(), json!(list));
    }
}
