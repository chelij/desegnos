use gpui::*;
use gpui_component::input::InputState;
use gpui_component::select::{SearchableVec, SelectItem, SelectState};

#[derive(Clone, Copy)]
pub enum FieldMode {
    Single,
    SingleClearing,
    Multiline,
    Password,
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
pub(crate) struct Choice {
    pub(crate) items: Vec<ChoiceOption>,
    pub(crate) model_value: String,
    pub(crate) state: Entity<ChoiceState>,
}

pub(crate) struct Field {
    pub(crate) input: Entity<InputState>,
    pub(crate) initial: SharedString,
}
