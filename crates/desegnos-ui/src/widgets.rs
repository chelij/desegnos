use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputState};
use gpui_component::{
    IndexPath,
    select::{SearchableVec, SelectItem, SelectState},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum FieldMode {
    Single,
    SingleClearing,
    Multiline,
    Password,
}

enum LabelledField {
    Plain(FieldMode),
    Surface(FieldMode),
}

impl FieldMode {
    pub fn input(self, input: InputState) -> InputState {
        match self { Self::Multiline => input.multi_line(true).rows(4), Self::Password => input.masked(true), Self::SingleClearing => input.clean_on_escape(), Self::Single => input }
    }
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

pub(crate) struct Field {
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
                input: cx.new(|cx| mode.input(InputState::new(window, cx)).default_value(value)),
            })
            .input
            .clone()
    }
    pub fn existing_state(&self, key: &str) -> Option<Entity<InputState>> {
        self.values.get(key).map(|field| field.input.clone())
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
    pub(crate) fn take_field(&mut self, key: &str) -> Option<Field> {
        self.values.remove(key)
    }
    pub(crate) fn restore_field(&mut self, key: &str, field: Field) {
        self.values.insert(key.into(), field);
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
        self.labelled_input(key, label, value, LabelledField::Plain(mode), window, cx)
    }
    pub fn surface_input(
        &mut self,
        key: &str,
        label: &str,
        value: impl Into<SharedString>,
        mode: FieldMode,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        self.labelled_input(key, label, value, LabelledField::Surface(mode), window, cx)
    }
    fn labelled_input(
        &mut self,
        key: &str,
        label: &str,
        value: impl Into<SharedString>,
        appearance: LabelledField,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let (LabelledField::Plain(mode) | LabelledField::Surface(mode)) = appearance;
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
        let input = if matches!(appearance, LabelledField::Surface(_)) {
            crate::ui::field_input(&state, cx)
        } else {
            let input = Input::new(&state).w_full();
            match mode {
                FieldMode::Multiline => input.h(px(96.)),
                _ => input,
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(label.to_owned()),
            )
            .child(input)
    }
}
