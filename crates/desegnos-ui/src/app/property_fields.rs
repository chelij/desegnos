//! Small property-panel controls: draft fields that commit on Enter or blur, segmented
//! choices, check rows and collapsible sections. Values arrive as `Option`, where `None` is
//! the "Mixed" state of a multi-selection. Every control commits through a closure that gets
//! the raw draft text, so one control can edit all selected layers.
use super::*;
use gpui_component::{
    input::{Input, InputEvent, InputState},
    select::SelectEvent,
    slider::{SliderEvent, SliderState},
};

pub(super) type Commit = Rc<dyn Fn(&mut AppView, &str, &mut Context<AppView>)>;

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
}

#[derive(Default)]
pub(super) struct PropertyFields {
    pub(super) inputs: BTreeMap<String, PropertyInput>,
    pub(super) pickers: BTreeMap<String, Entity<gpui_component::color_picker::ColorPickerState>>,
    pub(super) images: BTreeMap<Uuid, Option<Arc<Image>>>,
    pub(super) images_loading: usize,
    pub(super) sliders: BTreeMap<String, Entity<gpui_component::slider::SliderState>>,
}

impl PropertyFields {
    pub(super) fn clear(&mut self) {
        self.inputs.clear();
        self.pickers.clear();
        self.sliders.clear();
        self.images.clear();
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
            }
            return state;
        }
        let state = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder(placeholder.to_owned());
            let input = match mode {
                FieldMode::Multiline => input.multi_line(true),
                FieldMode::Password => input.masked(true),
                FieldMode::Single => input,
            };
            input.default_value(value.to_owned())
        });
        let owned = key.to_owned();
        cx.subscribe_in(&state, window, move |s, input, event, _, cx| {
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
            let Some((text, initial, commit)) = s.property_fields.inputs.get(&owned).map(|field| {
                (
                    input.read(cx).value().to_string(),
                    field.initial.clone(),
                    field.commit.clone(),
                )
            }) else {
                return;
            };
            if text == initial {
                return;
            }
            commit(s, &text, cx);
        })
        .detach();
        self.property_fields.inputs.insert(
            key.to_owned(),
            PropertyInput {
                state: state.clone(),
                initial: value.to_owned(),
                commit,
                enter_commits,
            },
        );
        state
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
            window,
            cx,
        );
        div()
            .w_full()
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::prefixed_field(
                SharedString::from(format!("field-{key}")),
                prefix.to_owned(),
                unit,
                &state,
                busy,
                cx,
            ))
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
            window,
            cx,
        );
        div()
            .w_full()
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::prefixed_icon_field(
                SharedString::from(format!("field-{key}")),
                icon_name,
                unit,
                &state,
                busy,
                cx,
            ))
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

    /// A slim slider for percentages; commits on each change like the web editor's preview.
    pub(super) fn field_slider(
        &mut self,
        key: &str,
        percent: Option<f64>,
        commit: impl Fn(&mut AppView, f64, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<gpui_component::slider::SliderState> {
        let shown = percent.unwrap_or(0.);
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
                let commit = Rc::new(commit);
                cx.subscribe(&state, move |s, _, event: &SliderEvent, cx| {
                    let SliderEvent::Change(value) = event;
                    // A change made while an edit is in flight must not queue another.
                    if s.properties_busy() {
                        return;
                    }
                    commit(s, f64::from(value.start()), cx);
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
        state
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
