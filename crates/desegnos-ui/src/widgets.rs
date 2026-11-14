use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputState};
use gpui_component::{
    ActiveTheme as _, IndexPath,
    select::{SearchableVec, SelectItem, SelectState},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum FieldMode {
    Single,
    /// Single line whose Escape key clears the text instead of propagating.
    SingleClearing,
    Multiline,
    Password,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChoiceOption {
    pub label: String,
    pub value: String,
}
impl SelectItem for ChoiceOption {
    type Value = String;
    fn title(&self) -> SharedString {
        self.label.clone().into()
    }
    fn value(&self) -> &String {
        &self.value
    }
}
pub type ChoiceState = SelectState<SearchableVec<ChoiceOption>>;
struct Choice {
    items: Vec<ChoiceOption>,
    model_value: String,
    state: Entity<ChoiceState>,
}

struct Field {
    input: Entity<InputState>,
    initial: SharedString,
}

#[derive(Default)]
pub struct Fields {
    values: BTreeMap<String, Field>,
    choices: BTreeMap<String, Choice>,
}
impl Fields {
    pub fn choice(
        &mut self,
        key: &str,
        items: Vec<String>,
        selected: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<ChoiceState>, bool) {
        self.labelled_choice(
            key,
            items
                .into_iter()
                .map(|value| ChoiceOption {
                    label: value.clone(),
                    value,
                })
                .collect(),
            selected,
            window,
            cx,
        )
    }
    pub fn labelled_choice(
        &mut self,
        key: &str,
        items: Vec<ChoiceOption>,
        selected: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<ChoiceState>, bool) {
        if let Some(Choice {
            items: previous,
            model_value,
            state,
        }) = self.choices.get_mut(key)
        {
            let items_changed = previous != &items;
            let model_changed = model_value != selected;
            let current = state.read(cx).selected_value().cloned();
            if items_changed {
                state.update(cx, |state, cx| {
                    state.set_items(SearchableVec::new(items.clone()), window, cx)
                });
                *previous = items;
            }
            if model_changed || items_changed {
                let value = if model_changed {
                    Some(selected.to_owned())
                } else {
                    current
                };
                state.update(cx, |state, cx| match value {
                    Some(value) => state.set_selected_value(&value, window, cx),
                    None => state.set_selected_index(None, window, cx),
                });
                *model_value = selected.to_owned();
            }
            return (state.clone(), false);
        }
        let index = items
            .iter()
            .position(|s| s.value == selected)
            .map(IndexPath::new);
        let state = cx.new(|cx| {
            SelectState::new(SearchableVec::new(items.clone()), index, window, cx).searchable(true)
        });
        self.choices.insert(
            key.into(),
            Choice {
                items,
                model_value: selected.to_owned(),
                state: state.clone(),
            },
        );
        (state, true)
    }
    pub fn state(
        &mut self,
        key: &str,
        value: impl Into<SharedString>,
        mode: FieldMode,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<InputState> {
        let value = value.into();
        self.values
            .entry(key.into())
            .or_insert_with(|| Field {
                initial: value.clone(),
                input: cx.new(|cx| {
                    let input = InputState::new(window, cx);
                    let input = match mode {
                        FieldMode::Multiline => input.multi_line(true),
                        FieldMode::Password => input.masked(true),
                        FieldMode::SingleClearing => input.clean_on_escape(),
                        FieldMode::Single => input,
                    };
                    input.default_value(value)
                }),
            })
            .input
            .clone()
    }
    pub fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }
    pub fn reset_prefix(&mut self, prefix: &str) {
        self.values.retain(|key, _| !key.starts_with(prefix));
        self.choices.retain(|key, _| !key.starts_with(prefix));
    }
    pub fn value(&self, key: &str, cx: &App) -> String {
        self.values
            .get(key)
            .map(|v| v.input.read(cx).value().to_string())
            .unwrap_or_default()
    }
    pub fn reset(&mut self, key: &str) {
        self.values.remove(key);
        self.choices.remove(key);
    }
    pub fn input(
        &mut self,
        key: &str,
        label: &str,
        value: impl Into<SharedString>,
        mode: FieldMode,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let input = self.control(key, value, mode, false, window, cx);
        field_row(label, input, cx)
    }
    /// [`input`](Self::input) drawn on the theme's field surface, as the Properties fields are.
    pub fn surface_input(
        &mut self,
        key: &str,
        label: &str,
        value: impl Into<SharedString>,
        mode: FieldMode,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let input = self.control(key, value, mode, true, window, cx);
        field_row(label, input, cx)
    }
    /// The field's input control, kept in step with the value the caller renders.
    fn control(
        &mut self,
        key: &str,
        value: impl Into<SharedString>,
        mode: FieldMode,
        on_surface: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Input {
        let value = value.into();
        let state = self.state(key, value.clone(), mode, window, cx);
        if let Some(field) = self.values.get_mut(key) {
            if field.initial != value
                && !state.read(cx).focus_handle(cx).is_focused(window)
                && state.read(cx).value() == field.initial
            {
                state.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                field.initial = value;
            } else if state.read(cx).value() == value {
                field.initial = value;
            }
        }
        if on_surface {
            crate::ui::field_input(&state, cx)
        } else {
            Input::new(&state).w_full()
        }
    }
}

/// A dialog field's caption above its input.
fn field_row(label: &str, input: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .w_full()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label.to_owned()),
        )
        .child(input)
}
