use super::*;
use super::properties::number;
use gpui_component::{
    input::{Input, InputEvent, InputState},
    select::SelectEvent,
};

pub(super) type Commit = Rc<dyn Fn(&mut AppView, &str, &mut Context<AppView>)>;
pub(super) type SelectCommit =
    Rc<dyn Fn(&mut AppView, &str, &mut Window, &mut Context<AppView>)>;
pub(super) type Resolve = Rc<dyn Fn(&str, &str) -> Option<String>>;
pub(super) type SliderCommit = Rc<dyn Fn(&mut AppView, f64, &mut Context<AppView>)>;
pub(super) type SliderPreview = Rc<dyn Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)>>;
pub(super) type TextPreview = Rc<dyn Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)>>;

#[derive(Clone)]
pub(super) struct FieldRule {
    valid: Rc<dyn Fn(&str) -> bool>,
    constraint: SharedString,
    resolve: Option<Resolve>,
    empty_default: Option<&'static str>,
    min: Option<f64>,
    max: Option<f64>,
    step: f64,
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
            empty_default: None,
            min: None,
            max: None,
            step: 1.0,
            normalise: None,
        }
    }

    pub(super) fn number(min: Option<f64>, max: Option<f64>) -> Self {
        let mut rule = Self::new(
            move |text| number(text).is_some_and(|value| within(value, min, max)),
            number_constraint(min, max),
        )
        .range(min, max)
        .arithmetic();
        if within(0.0, min, max) {
            rule.empty_default = Some("0");
        }
        rule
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
        let mut rule = Self::new(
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
        .arithmetic();
        if within(0.0, Some(min), Some(max)) {
            rule.empty_default = Some("0");
        }
        rule
    }

    pub(super) fn resolve_commit(&self, text: &str, initial: &str) -> Option<String> {
        if text.trim().is_empty()
            && let Some(fallback) = self.empty_default
        {
            return Some(fallback.to_owned());
        }
        let resolved = match &self.resolve {
            Some(resolve) => resolve(text, initial),
            None => Some(text.to_owned()),
        };
        resolved.filter(|resolved| (self.valid)(resolved))
    }

    pub(super) fn constraint(&self) -> SharedString { self.constraint.clone() }

    pub(super) fn normalised(mut self, normalise: impl Fn(f64) -> f64 + 'static) -> Self {
        self.normalise = Some(Rc::new(normalise));
        self
    }

    pub(super) fn range(mut self, min: Option<f64>, max: Option<f64>) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    pub(super) fn step(mut self, step: f64) -> Self {
        if step.is_finite() && step > 0.0 {
            self.step = step;
        }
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

pub(super) fn step_number_value(
    current: f64,
    dir: f64,
    base_step: f64,
    shift: bool,
    min: Option<f64>,
    max: Option<f64>,
    normalise: Option<&Rc<dyn Fn(f64) -> f64>>,
) -> f64 {
    let step = if shift { base_step * 10.0 } else { base_step };
    let raw = current + dir * step;
    let quantized = if base_step >= 1.0 && (current - current.round()).abs() <= 1e-6 {
        raw.round()
    } else {
        (raw * 1_000_000.0).round() / 1_000_000.0
    };
    let mut next = clamp_number(quantized, min, max);
    if let Some(normalise) = normalise {
        next = normalise(next);
    }
    next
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
    pub(super) locked: bool,
}

pub(super) struct Scrub {
    key: String,
    start: f64,
    origin: f64,
    value: f64,
    moved: bool,
    previewed: bool,
    last_preview: Option<String>,
    min: Option<f64>,
    max: Option<f64>,
    normalise: Option<Rc<dyn Fn(f64) -> f64>>,
}

impl Scrub {
    fn dragged_value(&mut self, pointer_x: f64, shift: bool) -> Option<(f64, String, bool)> {
        let distance = pointer_x - self.start;
        if !self.moved && distance.abs() < 1. {
            return None;
        }
        self.moved = true;
        let steps = distance / 2. * (if shift { 10. } else { 1. });
        self.value = clamp_number(self.origin + steps, self.min, self.max);
        let shown = match &self.normalise {
            Some(normalise) => normalise(self.value),
            None => self.value,
        };
        let text = shown_number(shown);
        let changed = self.last_preview.as_deref() != Some(text.as_str());
        if changed {
            self.last_preview = Some(text.clone());
        }
        Some((shown, text, changed))
    }

    fn settled_text(&self) -> String {
        let value = match &self.normalise {
            Some(normalise) => normalise(self.value),
            None => self.value,
        };
        shown_number(value)
    }
}

fn sync_property_input_state(
    initial_matches_value: bool,
    current_matches_initial: bool,
    current_matches_value: bool,
    previewing: bool,
) -> (bool, bool) {
    if previewing || initial_matches_value {
        return (false, false);
    }
    // Focus is not a draft. A coupled edit may commit after Tab has
    // already focused this pristine field. Adopt the authoritative value
    // without overwriting any text the user has actually changed.
    let replaced = current_matches_initial;
    (replaced, replaced || current_matches_value)
}

pub(super) struct AlignmentHover {
    pub(super) align: desegnos_core::TextAlign,
    pub(super) vertical: desegnos_core::VerticalAlign,
    pub(super) visible: bool,
    pub(super) _task: Task<()>,
}

struct PropertySlider {
    commit: SliderCommit,
    preview: SliderPreview,
}

const SLIDER_THUMB: Pixels = px(7.);

#[derive(Clone, Copy)]
struct SliderRail {
    left: Pixels,
    right: Pixels,
}

impl SliderRail {
    fn span(self) -> Pixels {
        self.right - self.left
    }

    fn position(self, value: f64) -> Pixels {
        self.left + self.span() * (value.clamp(0., 100.) as f32 / 100.)
    }

    fn value(self, x: Pixels) -> f64 {
        f64::from(((x - self.left) / self.span()).clamp(0., 1.) * 100.).round()
    }
}

pub(super) struct SliderDrag {
    key: &'static str,
    rail: SliderRail,
    grab_offset: Pixels,
    value: f64,
    pending_motion: Option<f64>,
    observed_release: Option<Instant>,
    initial: Option<f64>,
    previewed: bool,
}

impl SliderDrag {
    fn value_at(&self, x: Pixels) -> f64 {
        self.rail.value(x - self.grab_offset)
    }

    #[cfg(test)]
    fn stage_motion(&mut self, x: Pixels) -> bool {
        let value = self.value_at(x);
        if self.observed_release.is_some() || self.pending_motion.unwrap_or(self.value) == value {
            return false;
        }
        self.pending_motion = Some(value);
        true
    }

    #[cfg(test)]
    fn confirm_motion(&mut self, primary_down: Option<bool>) -> Option<Instant> {
        let value = self.pending_motion.take()?;
        if primary_down == Some(false) {
            let release = Instant::now();
            self.observed_release = Some(release);
            return Some(release);
        }
        self.value = value;
        None
    }
}

pub(super) fn pointer_at_window_edge(pos: Point<Pixels>, viewport: Size<Pixels>) -> bool {
    viewport.width > px(8.)
        && viewport.height > px(8.)
        && (pos.x <= px(1.)
            || pos.x >= viewport.width - px(2.)
            || pos.y <= px(1.)
            || pos.y >= viewport.height - px(2.))
}

#[cfg(test)]
mod slider_tests {
    use super::{SliderDrag, SliderRail, point, pointer_at_window_edge, px, size};

    #[test]
    fn a_late_drag_sample_cannot_move_a_slider_after_the_button_is_up() {
        let mut drag = SliderDrag {
            key: "opacity",
            rail: SliderRail { left: px(10.), right: px(110.) },
            grab_offset: px(0.),
            value: 25.,
            pending_motion: None,
            observed_release: None,
            initial: Some(25.),
            previewed: false,
        };
        assert!(drag.stage_motion(px(70.)));
        assert_eq!(drag.confirm_motion(Some(true)), None);
        assert_eq!(drag.value, 60.);
        assert!(drag.stage_motion(px(100.)));
        assert!(drag.confirm_motion(Some(false)).is_some());
        assert_eq!(drag.value, 60., "Release preserves the last confirmed held value");
        assert!(!drag.stage_motion(px(20.)), "Late motion must not restart the gesture");
        assert_eq!(drag.pending_motion, None);
    }

    #[test]
    fn pointer_at_window_edge_triggers_only_at_outer_edges() {
        let viewport = size(px(1440.), px(900.));
        // All four outer window/monitor edges trigger release.
        assert!(pointer_at_window_edge(point(px(0.), px(450.)), viewport));
        assert!(pointer_at_window_edge(point(px(1.), px(450.)), viewport));
        assert!(pointer_at_window_edge(point(px(1438.), px(450.)), viewport));
        assert!(pointer_at_window_edge(point(px(1440.), px(450.)), viewport));
        assert!(pointer_at_window_edge(point(px(720.), px(0.)), viewport));
        assert!(pointer_at_window_edge(point(px(720.), px(1.)), viewport));
        assert!(pointer_at_window_edge(point(px(720.), px(898.)), viewport));
        assert!(pointer_at_window_edge(point(px(720.), px(900.)), viewport));

        // Interior positions, including the Properties sidebar rail, stay active.
        assert!(!pointer_at_window_edge(point(px(2.), px(450.)), viewport));
        assert!(!pointer_at_window_edge(point(px(1260.), px(320.)), viewport));
        assert!(!pointer_at_window_edge(point(px(1437.), px(450.)), viewport));
        assert!(!pointer_at_window_edge(point(px(720.), px(2.)), viewport));
        assert!(!pointer_at_window_edge(point(px(720.), px(897.)), viewport));

        // Uninitialized or degenerate viewports never false-trigger.
        assert!(!pointer_at_window_edge(point(px(0.), px(0.)), size(px(0.), px(0.))));
        assert!(!pointer_at_window_edge(point(px(1.), px(1.)), size(px(8.), px(8.))));
    }
}

enum LabelledField {
    Plain(FieldMode),
    Surface(FieldMode),
}

/// Unified typed registry for all general form inputs, choice dropdowns, and
/// Properties controls (merging the former `Fields` and `PropertyFields`).
#[derive(Default)]
pub(super) struct FormFields {
    values: BTreeMap<String, crate::widgets::Field>,
    pub(super) choices: BTreeMap<String, crate::widgets::Choice>,
    pub(super) select_commits: BTreeMap<String, SelectCommit>,
    pub(super) inputs: BTreeMap<String, PropertyInput>,
    scrub_previews: BTreeMap<String, SliderPreview>,
    pub(super) pickers: BTreeMap<String, super::property_colour::PropertyColourPicker>,
    pub(super) images: BTreeMap<Uuid, Option<Arc<Image>>>,
    pub(super) attachment_images: BTreeMap<String, Option<Arc<Image>>>,
    pub(super) images_loading: usize,
    sliders: BTreeMap<&'static str, PropertySlider>,
    pub(super) segment_focus: BTreeMap<String, FocusHandle>,
    pub(super) composer_rings: Vec<Vec<FocusHandle>>,
    pub(super) appearance_menu_scroll: ScrollHandle,
    pub(super) slider_released: Option<(&'static str, f64)>,
    pub(super) presenting_properties: bool,
    pub(super) presenting_element_locked: bool,
    pub(super) flow_layer_cache: Option<(Uuid, u64, Arc<BTreeSet<Uuid>>)>,
    pub(super) constraints: BTreeMap<String, (u64, SharedString)>,
    pub(super) constraint_attempt: u64,
    pub(super) alignment_hover: Option<AlignmentHover>,
}

impl FormFields {
    pub(super) fn segment_has_focus(&self,prefix:&str,window:&Window)->bool{self.segment_focus.iter().any(|(k,h)|k.starts_with(prefix)&&h.is_focused(window))}
    pub(super) fn control_handle(&mut self, key: String, tab_stop: bool, cx: &mut App) -> FocusHandle {
        let handle = self
            .segment_focus
            .entry(key)
            .or_insert_with(|| cx.focus_handle());
        *handle = handle.clone().tab_stop(tab_stop);
        handle.clone()
    }
    pub(super) fn push_composer_ring(&mut self, ring: Vec<FocusHandle>) {
        if !ring.is_empty() {
            self.composer_rings.push(ring);
        }
    }
    pub(super) fn cycle_composer_focus(&self, reverse: bool, window: &mut Window) -> bool {
        for ring in &self.composer_rings {
            if let Some(idx) = ring.iter().position(|h| h.is_focused(window)) {
                if ring.len() > 1 {
                    let next = if reverse {
                        (idx + ring.len() - 1) % ring.len()
                    } else {
                        (idx + 1) % ring.len()
                    };
                    window.focus(&ring[next]);
                }
                return true;
            }
        }
        false
    }
    pub(super) fn has_focused_text_input(&self, window: &Window, cx: &App) -> bool {
        self.values
            .values()
            .any(|field| field.input.read(cx).focus_handle(cx).is_focused(window))
            || self
                .inputs
                .values()
                .any(|field| field.state.read(cx).focus_handle(cx).is_focused(window))
    }

    pub(super) fn clear(&mut self) {
        self.inputs.clear();
        self.select_commits.clear();
        self.scrub_previews.clear();
        self.pickers.clear();
        self.sliders.clear();
        self.segment_focus.clear();
        self.composer_rings.clear();
        self.slider_released = None;
        self.flow_layer_cache = None;
        self.images.clear();
        self.images_loading = 0;
        self.alignment_hover = None;
        self.attachment_images.clear();
        self.constraints.clear();
    }

    pub(super) fn labelled_choice(
        &mut self,
        key: &str,
        items: Vec<crate::widgets::ChoiceOption>,
        selected: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> (Entity<crate::widgets::ChoiceState>, bool) {
        if let Some(crate::widgets::Choice {
            items: previous,
            model_value,
            state,
        }) = self.choices.get_mut(key)
        {
            let items_changed = previous != &items;
            let model_changed = model_value != selected;
            let current = state.read(cx).selected_value().cloned();
            let widget_stale = current.as_deref().unwrap_or_default() != selected;
            if items_changed {
                state.update(cx, |state, cx| {
                    state.set_items(
                        gpui_component::select::SearchableVec::new(items.clone()),
                        window,
                        cx,
                    )
                });
                *previous = items;
            }
            if model_changed || items_changed || widget_stale {
                let has_selected = previous.iter().any(|item| item.value == selected);
                let target = if has_selected {
                    Some(selected.to_owned())
                } else {
                    None
                };
                state.update(cx, |state, cx| match target {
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
            .map(gpui_component::IndexPath::new);
        let state = cx.new(|cx| {
            gpui_component::select::SelectState::new(
                gpui_component::select::SearchableVec::new(items.clone()),
                index,
                window,
                cx,
            )
            .searchable(true)
        });
        self.choices.insert(
            key.into(),
            crate::widgets::Choice {
                items,
                model_value: selected.to_owned(),
                state: state.clone(),
            },
        );
        (state, true)
    }

    pub(super) fn state(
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
            .or_insert_with(|| crate::widgets::Field {
                initial: value.clone(),
                input: cx.new(|cx| mode.input(InputState::new(window, cx)).default_value(value)),
            })
            .input
            .clone()
    }

    pub(super) fn existing_state(&self, key: &str) -> Option<Entity<InputState>> {
        self.values.get(key).map(|field| field.input.clone())
    }

    pub(super) fn contains(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    pub(super) fn reset_prefix(&mut self, prefix: &str) {
        self.values.retain(|key, _| !key.starts_with(prefix));
        self.choices.retain(|key, _| !key.starts_with(prefix));
        self.select_commits.retain(|key, _| !key.starts_with(prefix));
    }

    pub(super) fn value(&self, key: &str, cx: &App) -> String {
        self.values
            .get(key)
            .map(|v| v.input.read(cx).value().to_string())
            .unwrap_or_default()
    }

    pub(super) fn take_field(&mut self, key: &str) -> Option<crate::widgets::Field> {
        self.values.remove(key)
    }

    pub(super) fn restore_field(&mut self, key: &str, field: crate::widgets::Field) {
        self.values.insert(key.into(), field);
    }

    pub(super) fn reset(&mut self, key: &str) {
        self.values.remove(key);
        self.choices.remove(key);
        self.select_commits.remove(key);
    }

    pub(super) fn input(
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

    pub(super) fn surface_input(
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
        "property-filter-strength" | "property-filter-slider" => "Filter strength",
        "property-shadow-x" => "Horizontal shadow offset",
        "property-shadow-y" => "Vertical shadow offset",
        "property-shadow-blur" => "Shadow blur",
        "property-css-animation-dur" => "Animation duration",
        "property-css-animation-delay" => "Animation delay",
        _ => return None,
    })
}

pub(super) enum NumberFieldPrefix<'a> {
    Text(&'a str),
    Bare,
    Label(&'a str, Option<Box<Stateful<Div>>>),
}

impl<'a> From<&'a str> for NumberFieldPrefix<'a> {
    fn from(prefix: &'a str) -> Self {
        Self::Text(prefix)
    }
}

impl AppView {
    pub(super) fn slider_value(&self, key: &str) -> Option<f64> {
        self.input_router
            .property_slider_drag()
            .filter(|drag| drag.key == key)
            .map(|drag| drag.value)
            .or_else(|| {
                self.fields
                    .slider_released
                    .filter(|(active, _)| *active == key)
                    .map(|(_, value)| value)
            })
    }

    pub(super) fn slider_preview(&self) -> Option<(&'static str, f64)> {
        let drag = self.input_router.property_slider_drag()?;
        (drag.initial != Some(drag.value) || drag.previewed).then_some((drag.key, drag.value))
    }

    pub(super) fn properties_ownership_locked(&self) -> bool {
        if self.fields.presenting_element_locked || self.selection_has_locked() {
            return true;
        }
        let sel = self.selection();
        !sel.is_empty()
            && sel.iter().any(|hit| {
                self.request_locks_page(hit.page)
                    || self.request_locks_layer(hit.page, hit.size, hit.element.id)
            })
    }

    pub(super) fn properties_busy(&self) -> bool {
        self.properties_ownership_locked()
            || self.pending.iter().any(|p| p.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(command, ..)| command == "edit_project")
    }

    pub(super) fn cancel_focused_property_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((key, state, initial, had_preview)) = self
            .fields
            .inputs
            .iter()
            .find(|(_, field)| field.state.read(cx).focus_handle(cx).is_focused(window))
            .map(|(key, field)| {
                (
                    key.clone(),
                    field.state.clone(),
                    field.initial.clone(),
                    field.preview.is_some(),
                )
            })
        else {
            return false;
        };
        if let Some(field) = self.fields.inputs.get_mut(&key) {
            field.wheel_commit = None;
        }
        self.fields.constraints.remove(&key);
        state.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
        });
        if had_preview && self.display_project.is_some() {
            self.refresh();
        }
        window.focus(&self.focus);
        true
    }

    pub(super) fn property_action(
        &self,
        action: Stateful<Div>,
        click: impl Fn(&mut AppView, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.properties_ownership_locked() {
            return crate::ui::disabled(action);
        }
        action.on_click(cx.listener(move |s, _, _, cx| {
            if !s.properties_busy() {
                click(s, cx);
            }
        }))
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
        let ownership_locked = self.properties_ownership_locked();
        if let Some(existing) = self.fields.inputs.get(key) {
            let state = existing.state.clone();
            let active_scrub = self
                .input_router
                .property_scrub_drag()
                .is_some_and(|scrub| scrub.key == key);
            if ownership_locked {
                let had_preview = existing.preview.is_some();
                let needs_revert = state.read(cx).text() != value;
                if let Some(existing) = self.fields.inputs.get_mut(key) {
                    existing.locked = true;
                    existing.wheel_commit = None;
                    existing.initial = value.to_owned();
                    existing.enter_commits = enter_commits;
                    existing.rule = rule;
                }
                if needs_revert {
                    state.update(cx, |input, cx| {
                        input.set_value(value.to_owned(), window, cx)
                    });
                }
                if had_preview && self.display_project.is_some() {
                    self.refresh();
                }
                self.fields.scrub_previews.remove(key);
                return state;
            }
            let previewing_input = active_scrub
                || (existing.preview.is_some()
                    && self.display_project.is_some()
                    && self.width_preview.is_none());
            let (replaced, adopt_initial) = {
                let input = state.read(cx);
                let current = input.text();
                sync_property_input_state(
                    existing.initial == value,
                    current == existing.initial.as_str(),
                    current == value,
                    previewing_input,
                )
            };
            // Adopt the authoritative baseline before set_value queues
            // Change, so readback cannot be interpreted as an unsaved draft.
            if let Some(existing) = self.fields.inputs.get_mut(key) {
                existing.locked = false;
                if adopt_initial {
                    existing.initial = value.to_owned();
                }
                if !active_scrub {
                    existing.commit = commit;
                }
                existing.enter_commits = enter_commits;
                existing.rule = rule;
            }
            if replaced {
                state.update(cx, |input, cx| {
                    input.set_value(value.to_owned(), window, cx)
                });
            }
            if !active_scrub {
                self.fields.scrub_previews.remove(key);
            }
            return state;
        }
        let state = self.spawn_property_input(
            key.to_owned(),
            value,
            placeholder.to_owned(),
            mode,
            window,
            cx,
        );
        self.fields.inputs.insert(
            key.to_owned(),
            PropertyInput {
                state: state.clone(),
                initial: value.to_owned(),
                commit,
                preview: None,
                enter_commits,
                wheel_commit: None,
                rule,
                locked: ownership_locked,
            },
        );
        self.fields.scrub_previews.remove(key);
        state
    }

    fn spawn_property_input(
        &mut self,
        key: String,
        value: &str,
        placeholder: String,
        mode: FieldMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let state = cx.new(|cx| {
            mode.input(InputState::new(window, cx).placeholder(placeholder.clone()))
                .default_value(value.to_owned())
        });
        let owned = key;
        cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
            if s.fields
                .inputs
                .get(&owned)
                .is_none_or(|field| field.state != *input)
            {
                return;
            }
            let ownership_locked = s.properties_ownership_locked()
                || s.fields
                    .inputs
                    .get(&owned)
                    .is_some_and(|field| field.locked);
            if matches!(event, InputEvent::Change) {
                if ownership_locked {
                    let Some((initial, had_preview)) = s.fields.inputs.get_mut(&owned).map(|field| {
                        field.wheel_commit = None;
                        (field.initial.clone(), field.preview.is_some())
                    }) else {
                        return;
                    };
                    if input.read(cx).value().as_str() != initial {
                        input.update(cx, |input, cx| {
                            input.set_value(initial, window, cx)
                        });
                    }
                    if had_preview && s.display_project.is_some() {
                        s.refresh();
                        cx.notify();
                    }
                    return;
                }
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                // Only clear an active constraint hint when the user edits while focused;
                // programmatic revert `set_value(initial)` during `InputEvent::Blur` emits a
                // deferred `Change` while unfocused and must not erase the blur constraint notice.
                let mut changed = if focused {
                    s.fields.constraints.remove(&owned).is_some()
                } else {
                    false
                };
                // InputState also emits Change when the inspector adopts a
                // committed value programmatically (inline text, Undo/Redo,
                // or a different selection). That is readback, not a user
                // draft. Publishing a preview of the readback leaves CEF on
                // a synthetic revision while the project is already committed.
                if focused
                    && let Some((initial, preview)) = s.fields.inputs.get(&owned)
                        .and_then(|field| field.preview.clone().map(|preview| (field.initial.clone(), preview)))
                {
                    let live = input.read(cx).value().to_string();
                    if live == initial {
                        if s.display_project.is_some() {
                            s.refresh();
                            changed = true;
                        }
                    } else if let Some((project, page)) = preview(s, &live) {
                        s.show_preview(project, page);
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
            }
            let is_enter_commit = matches!(event, InputEvent::PressEnter { secondary: false });
            let commit_now = match event {
                InputEvent::Blur => {
                    // Command palette search temporarily owns keyboard focus,
                    // but opening it is not committing the source field.
                    !(s.input_router.overlays.is_palette_open()
                        && s.history_trigger_focus.as_ref().is_some_and(|focus|
                            *focus == input.read(cx).focus_handle(cx)))
                }

                InputEvent::PressEnter { secondary: false } => s
                    .fields
                    .inputs
                    .get(&owned)
                    .is_some_and(|field| field.enter_commits),
                _ => false,
            };
            if !commit_now {
                return;
            }
            if let Some(field) = s.fields.inputs.get_mut(&owned) {
                field.wheel_commit = None;
            }
            if ownership_locked {
                if let Some((initial, had_preview)) = s
                    .fields
                    .inputs
                    .get(&owned)
                    .map(|field| (field.initial.clone(), field.preview.is_some()))
                {
                    if input.read(cx).value().as_str() != initial {
                        input.update(cx, |input, cx| {
                            input.set_value(initial, window, cx)
                        });
                    }
                    if had_preview && s.display_project.is_some() {
                        s.refresh();
                        cx.notify();
                    }
                }
                return;
            }
            let Some((text, initial, commit, rule)) =
                s.fields.inputs.get(&owned).map(|field| {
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
                Some(rule) => match rule.resolve_commit(&text, &initial) {
                    Some(resolved) => resolved,
                    None => {
                        if !is_enter_commit {
                            input.update(cx, |input, cx| {
                                input.set_value(initial.clone(), window, cx)
                            });
                            if s.fields
                                .inputs
                                .get(&owned)
                                .is_some_and(|field| field.preview.is_some())
                                && s.display_project.is_some()
                            {
                                s.refresh();
                            }
                        }
                        s.show_constraint(&owned, rule.constraint, cx);
                        return;
                    }
                },
                None => text.clone(),
            };
            if resolved != text {
                input.update(cx, |input, cx| {
                    input.set_value(resolved.clone(), window, cx)
                });
            }
            s.fields.constraints.remove(&owned);
            if resolved == initial {
                if s.fields
                    .inputs
                    .get(&owned)
                    .is_some_and(|field| field.preview.is_some())
                {
                    s.refresh();
                    cx.notify();
                }
                return;
            }
            if let Some(field) = s.fields.inputs.get_mut(&owned) {
                field.initial = resolved.clone();
            }
            if is_enter_commit {
                let fresh = s.spawn_property_input(
                    owned.clone(),
                    &resolved,
                    placeholder.clone(),
                    mode,
                    window,
                    cx,
                );
                if let Some(field) = s.fields.inputs.get_mut(&owned) {
                    field.state = fresh.clone();
                }
                fresh.update(cx, |input, cx| {
                    input.set_value(resolved.clone(), window, cx);
                    input.focus(window, cx);
                });
            }
            commit(s, &resolved, cx);
        })
        .detach();
        state
    }

    pub(super) fn show_constraint(&mut self, key: &str, constraint: SharedString, cx: &mut Context<Self>) {
        self.fields.constraint_attempt += 1;
        let attempt = self.fields.constraint_attempt;
        self.fields
            .constraints
            .insert(key.to_owned(), (attempt, constraint));
        let field = key.to_owned();
        cx.spawn(async move |s, cx| {
            Timer::after(Duration::from_millis(2500)).await;
            let _ = s.update(cx, |s, cx| {
                let stale = s
                    .fields
                    .constraints
                    .get(&field)
                    .is_some_and(|(shown, _)| *shown == attempt);
                if stale {
                    s.fields.constraints.remove(&field);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn constraint_hint(&self, key: &str, cx: &App) -> Option<Div> {
        let (_, constraint) = self.fields.constraints.get(key)?;
        let t = crate::theme::tokens(cx);
        Some(
            div()
                .w_full()
                .min_w(px(0.))
                .mt(px(crate::theme::SPACE_2))
                .px(px(crate::theme::SPACE_3))
                .py(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.notice_error_border)
                .bg(t.danger_tint)
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.danger)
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
        let locked = self.properties_ownership_locked();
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
            .when(locked, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::field_input(&state, cx).disabled(locked))
    }

    pub(super) fn field_labeled_text(
        &mut self,
        field: LabeledText<'_>,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.field_labeled_text_with_rule(field, commit, None, window, cx)
    }

    pub(super) fn field_labeled_text_with_rule(
        &mut self,
        field: LabeledText<'_>,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        rule: Option<FieldRule>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let LabeledText {
            key,
            label,
            value,
            placeholder,
        } = field;
        let locked = self.properties_ownership_locked();
        let state = self.property_state(
            key,
            value.unwrap_or_default(),
            placeholder,
            FieldMode::Single,
            true,
            Rc::new(commit),
            rule,
            window,
            cx,
        );
        let control = div()
            .w_full()
            .min_w(px(0.))
            .when(locked, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::field_input(&state, cx).disabled(locked));
        let row = crate::ui::property_row(label, None, control, px(124.), cx);
        if let Some(hint) = self.constraint_hint(key, cx) {
            div().w_full().min_w(px(0.)).flex().flex_col().child(row).child(hint)
        } else { row }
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
        LabeledText { key, value, placeholder, .. }: LabeledText<'_>,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let locked = self.properties_ownership_locked();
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
        if let Some(field) = self.fields.inputs.get_mut(key) {
            field.preview = Some(Rc::new(preview));
        }
        let t = crate::theme::tokens(cx);
        div()
            .w_full()
            .min_w(px(0.))
            .when(locked, |field| field.opacity(0.4).cursor_default())
            .child(
                Input::new(&state)
                    .small()
                    .h(px(96.))
                    .w_full()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .disabled(locked),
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
        let locked = self.properties_ownership_locked();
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
        div()
            .w_full()
            .min_w(px(0.))
            .when(locked, |field| field.opacity(0.4).cursor_default())
            .child(
                Input::new(&state)
                    .small()
                    .h(px(96.))
                    .w_full()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .disabled(locked),
            )
    }

    fn queue_property_wheel_commit(&mut self, key: String, value: String, cx: &mut Context<Self>) {
        if self.properties_ownership_locked() {
            if let Some(field) = self.fields.inputs.get_mut(&key) {
                field.wheel_commit = None;
            }
            return;
        }
        let Some(field) = self.fields.inputs.get_mut(&key) else {
            return;
        };
        field.wheel_commit = Some(cx.spawn(async move |view, cx| {
            loop {
                // Accumulate a wheel burst and wait for any earlier edit to settle.
                Timer::after(Duration::from_millis(75)).await;
                let done = view.update(cx, |s, cx| {
                    if s.properties_ownership_locked()
                        || s.fields
                            .inputs
                            .get(&key)
                            .is_none_or(|field| field.locked)
                    {
                        if let Some(field) = s.fields.inputs.get_mut(&key) {
                            field.wheel_commit = None;
                        }
                        return true;
                    }
                    if s.properties_busy() {
                        return false;
                    }
                    if let Some(field) = s.fields.inputs.get_mut(&key)
                        && field.initial != value
                        && field.state.read(cx).value().as_str() == value
                    {
                        field.initial = value.clone();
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
        let locked = self.properties_ownership_locked();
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
        let scrub = if locked {
            None
        } else {
            Some(self.scrub_start(key, &rule, &state, cx))
        };
        let hint = self.constraint_hint(key, cx);
        let nudge_state = state.clone();
        let nudge_rule = rule.clone();
        let nudge_commit = commit_rc.clone();
        let nudge_key = key.to_owned();
        let scroll_state = state.clone();
        let scroll_rule = rule;
        let scroll_key = key.to_owned();
        let frame = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .when(locked, |field| field.opacity(0.4).cursor_default())
            .on_scroll_wheel(cx.listener(move |s, e: &ScrollWheelEvent, window, cx| {
                if s.properties_busy()
                    || !scroll_state.read(cx).focus_handle(cx).is_focused(window)
                {
                    return;
                }
                let dy = f64::from(e.delta.pixel_delta(px(16.)).y);
                if dy.abs() < 0.01 {
                    return;
                }
                cx.stop_propagation();
                let dir = if dy > 0.0 { 1.0 } else { -1.0 };
                let text = scroll_state.read(cx).value();
                let current = number(&text).unwrap_or(0.0);
                let next = step_number_value(
                    current,
                    dir,
                    scroll_rule.step,
                    e.modifiers.shift,
                    scroll_rule.min,
                    scroll_rule.max,
                    scroll_rule.normalise.as_ref(),
                );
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
            .when(!locked, |field| {
                field.on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    if s.properties_busy() {
                        return;
                    }
                    let dir = match e.keystroke.key.as_str() {
                        "up" => 1.0,
                        "down" => -1.0,
                        _ => return,
                    };
                    let current = number(&nudge_state.read(cx).value()).unwrap_or(0.0);
                    let next = step_number_value(
                        current,
                        dir,
                        nudge_rule.step,
                        e.keystroke.modifiers.shift,
                        nudge_rule.min,
                        nudge_rule.max,
                        nudge_rule.normalise.as_ref(),
                    );
                    let formatted = shown_number(next);
                    nudge_state.update(cx, |input, cx| {
                        input.set_value(formatted.clone(), window, cx)
                    });
                    if let Some(field) = s.fields.inputs.get_mut(&nudge_key) {
                        field.initial = formatted.clone();
                    }
                    nudge_commit(s, &formatted, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
            });
        (state, frame, locked, scrub, hint)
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
            NumberFieldPrefix::Bare => crate::ui::prefixed_field_with(
                SharedString::from(format!("field-{key}")),
                None, unit, &state, busy, cx,
            ),
            NumberFieldPrefix::Text(prefix) => crate::ui::prefixed_field(
                SharedString::from(format!("field-{key}")),
                prefix.to_owned(),
                unit,
                &state,
                busy,
                scrub,
                cx,
            ),
            NumberFieldPrefix::Label(label, slider) => {
                let input = crate::ui::prefixed_field_with(
                    SharedString::from(format!("field-{key}")),
                    None,
                    unit,
                    &state,
                    busy,
                    cx,
                );
                let (control, minimum) = if let Some(slider) = slider {
                    (
                        div().w_full().flex().items_center().gap(px(crate::theme::PROPS_ROW))
                            .child(div().flex_none().w(px(64.)).child(input))
                            .child(div().flex_1().min_w(px(28.)).child(*slider)),
                        px(100.),
                    )
                } else {
                    (div().child(input), px(crate::ui::PROPERTY_NUMBER_MIN_WIDTH))
                };
                crate::ui::property_row(label, scrub, control, minimum, cx)
                    .id(SharedString::from(format!("label-{key}")))
            }
        };
        let dragging = self.input_router.property_slider_drag().is_some()
            || self.input_router.property_scrub_drag().is_some();
        let field = field.when_some(
            (!dragging).then(|| property_hover_name(key)).flatten(),
            |field, name| field.tooltip(crate::ui::tip(name)),
        );
        frame.child(field).children(hint)
    }

    /// Allocate persistent group-local roving `FocusHandle`s for a segmented
    /// control or tab bar. Only the active (or first enabled) option is a `Tab`
    /// stop; `Left`/`Right`/`Home`/`End` stay strictly inside the group and skip
    /// disabled items.
    pub(super) fn roving_handles(
        &mut self,
        group_key: &str,
        option_keys: &[&str],
        active_idx: usize,
        disabled_mask: &[bool],
        cx: &mut Context<Self>,
    ) -> (Rc<Vec<FocusHandle>>, Rc<Vec<bool>>) {
        let fallback_tab = disabled_mask.iter().position(|d| !*d);
        let tab_index = if disabled_mask.get(active_idx).copied().unwrap_or(false) {
            fallback_tab
        } else {
            Some(active_idx)
        };
        let handles = option_keys
            .iter()
            .enumerate()
            .map(|(idx, opt)| {
                let disabled = disabled_mask.get(idx).copied().unwrap_or(false);
                let handle = self
                    .fields
                    .segment_focus
                    .entry(format!("roving:{group_key}:{opt}"))
                    .or_insert_with(|| cx.focus_handle());
                *handle = handle.clone().tab_stop(!disabled && tab_index == Some(idx));
                handle.clone()
            })
            .collect::<Vec<_>>();
        (Rc::new(handles), Rc::new(disabled_mask.to_vec()))
    }

    pub(super) fn attach_roving_keys(
        button: Stateful<Div>,
        idx: usize,
        handles: Rc<Vec<FocusHandle>>,
        disabled_mask: Rc<Vec<bool>>,
        activate: impl Fn(&mut AppView, usize, &mut Window, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tracked = button
            .track_focus(&handles[idx])
            .tab_stop(handles[idx].tab_stop);
        if disabled_mask.get(idx).copied().unwrap_or(false) {
            return tracked;
        }
        tracked.on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
            let mods = e.keystroke.modifiers;
            if mods.control || mods.alt || mods.platform || mods.shift {
                return;
            }
            let len = handles.len();
            if len == 0 {
                return;
            }
            let next = match e.keystroke.key.as_str() {
                "right" => (1..=len)
                    .map(|step| (idx + step) % len)
                    .find(|&i| !disabled_mask.get(i).copied().unwrap_or(false)),
                "left" => (1..=len)
                    .map(|step| (idx + len - step) % len)
                    .find(|&i| !disabled_mask.get(i).copied().unwrap_or(false)),
                "home" => (0..len).find(|&i| !disabled_mask.get(i).copied().unwrap_or(false)),
                "end" => (0..len)
                    .rev()
                    .find(|&i| !disabled_mask.get(i).copied().unwrap_or(false)),
                _ => return,
            };
            cx.stop_propagation();
            if let Some(target) = next {
                window.focus(&handles[target]);
                if target != idx {
                    activate(s, target, window, cx);
                }
            }
        }))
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
        let locked = self.properties_ownership_locked();
        let choose = Rc::new(choose);
        let mut segmented = crate::ui::segmented_track(cx);
        let choice_ids: Vec<&'static str> = choices.iter().map(|(id, _)| *id).collect();
        let tab_index = choices.iter().position(|(id, _)| value == Some(*id)).unwrap_or(0);
        // Keep per-segment handles across renders. Arrow navigation must move
        // focus, not just change the value captured by the old segment.
        let handles: Rc<Vec<FocusHandle>> = Rc::new(choices.iter().enumerate()
            .map(|(idx, (id, _))| {
                let handle = self.fields.segment_focus.entry(format!("{key}-{id}"))
                    .or_insert_with(|| cx.focus_handle());
                *handle = handle.clone().tab_stop(!locked && idx == tab_index);
                handle.clone()
            }).collect());
        for (idx, (id, text)) in choices.iter().enumerate() {
            let selected = value == Some(*id);
            let picked = (*id).to_owned();
            let choose = choose.clone();
            let button = crate::ui::segmented_button_roving(
                SharedString::from(format!("{key}-{id}")),
                *text,
                selected,
                22.,
                cx,
            ).track_focus(&handles[idx]);
            segmented = segmented.child(if locked {
                button.tab_stop(false)
            } else {
                let choose_key = choose.clone();
                let ids = choice_ids.clone();
                let handles = handles.clone();
                button
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.properties_busy() {
                            return;
                        }
                        s.cache.remove("property-hover-preview");
                        choose(s, &picked, cx);
                    }))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                        let mods = e.keystroke.modifiers;
                        if mods.control || mods.alt || mods.platform || mods.shift || s.properties_busy() {
                            return;
                        }
                        // Enter/Space use GPUI's click activation. Only
                        // roving left/right/home/end navigation needs a key handler.
                        let next = match e.keystroke.key.as_str() {
                            "right" if !ids.is_empty() => Some((idx + 1) % ids.len()),
                            "left" if !ids.is_empty() => Some((idx + ids.len() - 1) % ids.len()),
                            "home" if !ids.is_empty() => Some(0),
                            "end" if !ids.is_empty() => Some(ids.len() - 1),
                            _ => None,
                        };
                        if let Some(next) = next {
                            cx.stop_propagation();
                            window.focus(&handles[next]);
                            s.cache.remove("property-hover-preview");
                            choose_key(s, ids[next], cx);
                        }
                    }))
            });
        }
        let mut row = div().w_full().min_w(px(0.)).flex().items_center().gap(px(crate::theme::SPACE_4));
        if !label.is_empty() {
            row = row.child(
                div()
                    .id(SharedString::from(format!("{key}-label")))
                    .flex_none()
                    .w(px(68.))
                    .truncate()
                    .tooltip(crate::ui::tip(label.to_owned()))
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(label.to_owned()),
            );
        }
        row.when(locked, |row| row.opacity(0.4).cursor_default())
            .child(div().flex_1().min_w(px(0.)).child(segmented))
    }

    pub(super) fn field_slider(
        &mut self,
        key: &'static str,
        percent: Option<f64>,
        commit: impl Fn(&mut AppView, f64, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)> + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let locked = self.properties_ownership_locked();
        let shown = self.slider_value(key).or(percent).unwrap_or(0.);
        let commit = Rc::new(commit);
        self.fields.sliders.insert(key, PropertySlider {
            commit: commit.clone(),
            preview: Rc::new(preview),
        });
        let t = crate::theme::tokens(cx);
        let rail = Rc::new(Cell::<Option<SliderRail>>::new(None));
        let dragging = self.input_router.property_slider_drag().is_some()
            || self.input_router.property_scrub_drag().is_some();
        div().id(SharedString::from(format!("{key}-hover")))
            .when_some(
                (!dragging).then(|| property_hover_name(key)).flatten(),
                |field, name| field.tooltip(crate::ui::tip(name)),
            )
            .relative()
            .w_full()
            .h(px(crate::theme::PROPS_FIELD))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(rgba(0x00000000))
            .when(locked, |el| el.opacity(0.4))
            .when(!locked, |el| {
                let rail = rail.clone();
                let commit_key = commit.clone();
                el.cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus(move |s| s.border_color(t.accent))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                        let mods = e.keystroke.modifiers;
                        if mods.control || mods.alt || mods.platform || s.properties_busy() {
                            return;
                        }
                        let current = s.slider_value(key).or(percent).unwrap_or(0.);
                        if let Some(next) = slider_keyboard_value(current, e.keystroke.key.as_str(), mods.shift) {
                            cx.stop_propagation();
                            commit_key(s, next, cx);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    let Some(rail) = rail.get().filter(|_| !s.properties_busy()) else { return };
                    let distance = e.position.x - rail.position(shown);
                    let grab_offset = if percent.is_some() && distance.abs() <= SLIDER_THUMB {
                        distance
                    } else {
                        px(0.)
                    };
                    let drag = SliderDrag {
                        key,
                        rail,
                        grab_offset,
                        value: rail.value(e.position.x - grab_offset),
                        pending_motion: None,
                        observed_release: None,
                        initial: percent,
                        previewed: false,
                    };
                    window.focus(&s.focus);
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::PropertySlider(drag),
                    );
                    if s.slider_preview().is_some() {
                        s.queue_slider_preview(cx);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }))
            })
            .child(
                gpui::canvas(
                    move |bounds: Bounds<Pixels>, _, _| {
                        let rail_bounds = SliderRail {
                            left: bounds.left() + SLIDER_THUMB,
                            right: bounds.right() - SLIDER_THUMB,
                        };
                        let valid = (rail_bounds.span() > px(0.)).then_some(rail_bounds);
                        rail.set(valid);
                        valid
                    },
                    move |bounds, rail, window, _| {
                        let Some(rail) = rail else { return };
                        let y = bounds.top() + bounds.size.height / 2.;
                        let radius = px(2.);
                        let origin = point(rail.left, y - radius);
                        let thumb = rail.position(shown);
                        window.paint_quad(gpui::fill(Bounds::new(origin, size(rail.span(), radius * 2.)), t.border)
                            .corner_radii(radius));
                        if thumb > rail.left {
                            window.paint_quad(gpui::fill(Bounds::new(origin, size(thumb - rail.left, radius * 2.)), t.accent)
                                .corner_radii(radius));
                        }
                        let knob = Bounds::new(point(thumb - SLIDER_THUMB, y - SLIDER_THUMB),
                            size(SLIDER_THUMB * 2., SLIDER_THUMB * 2.));
                        window.paint_quad(gpui::fill(knob, t.accent).corner_radii(SLIDER_THUMB));
                    },
                ).absolute().size_full(),
            )
    }

    pub(super) fn move_property_pointer(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() || !window.is_window_active() {
            // Do not use a hover position to finish a gesture whose release was lost.
            self.finish_property_pointer(false, window, cx);
            return;
        }
        let Some(drag) = self.input_router.property_slider_drag_mut() else { return };
        let next = drag.value_at(event.position.x);
        if drag.observed_release.is_none() && drag.value != next {
            drag.value = next;
            drag.pending_motion = Some(next);
            self.queue_slider_preview(cx);
        }
        cx.stop_propagation();
    }

    pub(super) fn release_property_pointer(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(drag) = self.input_router.property_slider_drag_mut() {
            // A quick flick can deliver its first motion and mouse-up together.
            drag.value = drag.value_at(event.position.x);
        }
        self.finish_property_pointer(true, window, cx);
    }

    pub(super) fn finish_property_pointer(
        &mut self,
        released: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_property_slider(cx);
        self.settle_scrub(released, window, cx);
    }

    pub(super) fn cancel_property_slider(
        &mut self,
        drag: SliderDrag,
        cx: &mut Context<Self>,
    ) {
        self.fields.slider_released = None;
        if drag.previewed || self.display_project.is_some() {
            self.display_project = None;
            self.web_preview_css = None;
            self.refresh();
        }
        cx.notify();
    }

    pub(super) fn cancel_property_scrub(
        &mut self,
        scrub: Scrub,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(field) = self.fields.inputs.get(&scrub.key) {
            let state = field.state.clone();
            let initial = field.initial.clone();
            if let Some(window) = window {
                state.update(cx, |input, cx| input.set_value(initial, window, cx));
            }
        }
        if scrub.previewed || self.display_project.is_some() {
            self.display_project = None;
            self.web_preview_css = None;
            self.refresh();
        }
        cx.notify();
    }

    fn finish_property_slider(&mut self, cx: &mut Context<Self>) {
        if self.input_router.property_slider_drag().is_some()
            && let Some(session) = self.input_router.take_gesture()
            && let super::input_router::GestureKind::PropertySlider(drag) = session.kind
        {
            if drag.initial != Some(drag.value) {
                if let Some(commit) = self
                    .fields
                    .sliders
                    .get(drag.key)
                    .map(|slider| slider.commit.clone())
                {
                    self.fields.slider_released = Some((drag.key, drag.value));
                    // Separate two deliberate slider gestures, even if released in quick succession.
                    self.invoke("end_history_step", json!({}), cx);
                    commit(self, drag.value, cx);
                }
            } else if drag.previewed {
                self.refresh();
            }
            cx.notify();
        }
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
                if let Some(drag) = s.input_router.property_slider_drag_mut() {
                    if let Some(value) = drag.pending_motion.take() {
                        drag.value = value;
                    }
                } else {
                    return;
                }
                let Some((key, percent)) = s.slider_preview() else {
                    cx.notify();
                    return;
                };
                let Some(build) = s
                    .fields
                    .sliders
                    .get(key)
                    .map(|slider| slider.preview.clone())
                else {
                    return;
                };
                if let Some((project, page)) = build(s, percent) {
                    let page = page.filter(|page| {
                        page_local_preview(
                            s.session.project(),
                            &project,
                            *page,
                            s.play.is_some()
                                || s.width_preview.is_some()
                                || s.input_router.canvas_drag().is_some(),
                        )
                    });
                    s.show_preview(project, page);
                    if let Some(drag) = s.input_router.property_slider_drag_mut() {
                        drag.previewed = true;
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn set_scrub_preview(
        &mut self,
        key: &str,
        preview: impl Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)> + 'static,
    ) {
        if self
            .input_router
            .property_scrub_drag()
            .is_some_and(|scrub| scrub.key == key)
            && self.fields.scrub_previews.contains_key(key)
        {
            return;
        }
        self.fields
            .scrub_previews
            .insert(key.to_owned(), Rc::new(preview));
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
            if s.properties_busy() {
                return;
            }
            let draft = state.read(cx).value().to_string();
            let current = draft
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite());
            let origin = current.unwrap_or(min.unwrap_or(0.));
            s.start_gesture(
                MouseButton::Left,
                super::input_router::GestureKind::PropertyScrub(Scrub {
                    key: key.clone(),
                    start: f64::from(e.position.x),
                    origin,
                    value: clamp_number(origin, min, max),
                    moved: false,
                    previewed: false,
                    last_preview: None,
                    min,
                    max,
                    normalise: normalise.clone(),
                }),
            );
            cx.notify();
        }))
    }

    pub(super) fn scrub_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !e.dragging() {
            self.settle_scrub(false, window, cx);
            return false;
        }
        let (key, value, text, changed) = {
            let Some(scrub) = self.input_router.property_scrub_drag_mut() else {
                return false;
            };
            let Some((shown, text, changed)) =
                scrub.dragged_value(f64::from(e.position.x), e.modifiers.shift)
            else {
                return true;
            };
            (scrub.key.clone(), shown, text, changed)
        };
        if changed
            && let Some(state) = self
                .fields
                .inputs
                .get(&key)
                .map(|field| field.state.clone())
        {
            let preview = self.fields.scrub_previews.get(&key).cloned();
            state.update(cx, |input, cx| input.set_value(text, window, cx));
            if let Some(build) = preview
                && let Some((project, page)) = build(self, value)
            {
                let page = page.filter(|page| {
                    page_local_preview(
                        self.session.project(),
                        &project,
                        *page,
                        self.play.is_some()
                            || self.width_preview.is_some()
                            || self.input_router.canvas_drag().is_some(),
                    )
                });
                self.show_preview(project, page);
                if let Some(scrub) = self.input_router.property_scrub_drag_mut() {
                    scrub.previewed = true;
                }
            }
            cx.notify();
        }
        true
    }

    fn settle_scrub(&mut self, released: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_router.property_scrub_drag().is_none() {
            return;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return;
        };
        let super::input_router::GestureKind::PropertyScrub(scrub) = session.kind else {
            return;
        };
        let Some(field) = self.fields.inputs.get(&scrub.key) else {
            if scrub.previewed {
                self.refresh();
                cx.notify();
            }
            return;
        };
        let state = field.state.clone();
        let initial = field.initial.clone();
        let commit = field.commit.clone();
        if !scrub.moved {
            if released {
                let focus = state.read(cx).focus_handle(cx);
                window.focus(&focus);
            }
            return;
        }
        let next = scrub.settled_text();
        state.update(cx, |input, cx| input.set_value(next.clone(), window, cx));
        if next == initial {
            if scrub.previewed {
                self.refresh();
                cx.notify();
            }
            return;
        }
        // Like an Enter or wheel commit, mark the submitted draft now so a
        // following blur or Save cannot replay the same relative scrub.
        if let Some(field) = self.fields.inputs.get_mut(&scrub.key) {
            field.initial = next.clone();
        }
        self.invoke("end_history_step", json!({}), cx);
        commit(self, &next, cx);
    }

    pub(super) fn field_select(
        &mut self,
        field: LabeledText<'_>,
        choices: &[(&str, &str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.field_select_impl(field,choices,choose,false,window,cx)
    }
    pub(super) fn field_select_commit(
        &mut self,
        field:LabeledText<'_>,
        choices:&[(&str,&str)],
        choose:impl Fn(&mut AppView,&str,&mut Context<AppView>)+'static,
        window:&mut Window,
        cx:&mut Context<Self>,
    )->Stateful<Div>{
        self.field_select_impl(field,choices,choose,true,window,cx)
    }
    fn field_select_impl(
        &mut self,
        field: LabeledText<'_>,
        choices: &[(&str, &str)],
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        commit_to_canvas: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let LabeledText { key, label, value, placeholder } = field;
        let locked = self.properties_ownership_locked();
        let (state, fresh) = self.fields.labelled_choice(
            key,
            choices
                .iter()
                .map(|(value, label)| crate::widgets::ChoiceOption {
                    label: (*label).into(),
                    value: (*value).into(),
                })
                .collect(),
            value.unwrap_or_default(),
            window,
            cx,
        );
        self.fields.select_commits.insert(
            key.to_owned(),
            Rc::new(move |s, value, window, cx| {
                choose(s, value, cx);
                if commit_to_canvas {
                    window.focus(&s.focus);
                }
            }),
        );
        if fresh {
            let owned_key = key.to_owned();
            cx.subscribe_in(&state, window, move |s, _, event, window, cx| {
                if s.properties_busy() {
                    cx.notify();
                    return;
                }
                if let SelectEvent::Confirm(Some(value)) = event
                    && let Some(handler) = s.fields.select_commits.get(&owned_key).cloned()
                {
                    handler(s, value, window, cx);
                    cx.notify();
                }
            })
            .detach();
        }
        crate::ui::property_row(
            label,
            None,
            crate::ui::props_select(&state, None, cx)
                .w_full()
                .menu_width(crate::ui::COMPACT_SELECT_MENU_WIDTH)
                .placeholder(placeholder.to_owned())
                .disabled(locked),
            px(92.),
            cx,
        )
            .id(SharedString::from(key.to_owned()))
            .when(locked, |row| row.opacity(0.4).cursor_default())
    }

    pub(super) fn property_section(
        &mut self,
        id: &'static str,
        title: &str,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, None, true, body, cx)
    }

    pub(super) fn property_section_default(
        &mut self,
        id: &'static str,
        title: &str,
        default_open: bool,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, None, default_open, body, cx)
    }

    pub(super) fn property_section_add(
        &mut self,
        id: &'static str,
        title: &str,
        add: SectionAdd,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        self.property_section_with(id, title, Some(add), true, body, cx)
    }

    fn property_section_with(
        &mut self,
        id: &'static str,
        title: &str,
        add: Option<SectionAdd>,
        default_open: bool,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let open = self.property_section_open_default(id, default_open);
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
            toggle_property_section(&mut s.cache, id, default_open);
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
        self.property_section_open_default(id, true)
    }

    pub(super) fn property_section_open_default(&self, id: &str, default_open: bool) -> bool {
        property_section_is_open(&self.cache, id, default_open)
    }
}

const PROPERTY_SECTION_STATE_KEY: &str = "properties-section-state";

pub(super) fn property_section_is_open(
    cache: &BTreeMap<String, Value>,
    id: &str,
    default_open: bool,
) -> bool {
    if let Some(explicit) = cache
        .get(PROPERTY_SECTION_STATE_KEY)
        .and_then(Value::as_object)
        .and_then(|map| map.get(id))
        .and_then(Value::as_bool)
    {
        return explicit;
    }
    if !super::CollapsedSections::open(cache, "properties-collapsed", id) {
        return false;
    }
    default_open
}

pub(super) fn toggle_property_section(
    cache: &mut BTreeMap<String, Value>,
    id: &str,
    default_open: bool,
) -> bool {
    let next = !property_section_is_open(cache, id, default_open);
    let mut map = cache
        .get(PROPERTY_SECTION_STATE_KEY)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    map.insert(id.to_owned(), json!(next));
    cache.insert(PROPERTY_SECTION_STATE_KEY.into(), Value::Object(map));
    next
}

#[cfg(test)]
mod section_tests {
    use super::{property_section_is_open, toggle_property_section};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    #[test]
    fn default_collapsed_sections_respect_unset_default_and_explicit_toggles() {
        let mut cache: BTreeMap<String, Value> = BTreeMap::new();
        assert!(!property_section_is_open(&cache, "props-project-brief", false));
        assert!(!property_section_is_open(&cache, "props-shadow", false));
        assert!(property_section_is_open(&cache, "props-shadow", true));
        assert!(property_section_is_open(&cache, "props-layout", true));

        assert!(toggle_property_section(&mut cache, "props-shadow", false));
        assert!(property_section_is_open(&cache, "props-shadow", false));
        // Becoming set after the user opened the section must keep it open.
        assert!(property_section_is_open(&cache, "props-shadow", true));

        assert!(!toggle_property_section(&mut cache, "props-shadow", true));
        assert!(!property_section_is_open(&cache, "props-shadow", true));
    }

    #[test]
    fn legacy_collapsed_list_still_collapses_until_explicitly_toggled() {
        let mut cache: BTreeMap<String, Value> = BTreeMap::new();
        cache.insert("properties-collapsed".into(), json!(["props-layout"]));
        assert!(!property_section_is_open(&cache, "props-layout", true));
        assert!(toggle_property_section(&mut cache, "props-layout", true));
        assert!(property_section_is_open(&cache, "props-layout", true));
    }

    #[test]
    fn property_readback_updates_pristine_tab_target_but_preserves_drafts() {
        use super::sync_property_input_state as sync;
        // Width committed 200 -> 300 while Tab already focused Height.
        // Height still contains its original 100; readback is now 150.
        assert_eq!(sync(false, true, false, false), (true, true));
        // If the user has already typed a different Height draft, leave it.
        assert_eq!(sync(false, false, false, false), (false, false));
        // A draft identical to the authoritative value becomes pristine.
        assert_eq!(sync(false, false, true, false), (false, true));
        // Do not adopt transient slider/scrub values or unchanged readback.
        assert_eq!(sync(false, true, false, true), (false, false));
        assert_eq!(sync(true, true, true, false), (false, false));
    }

    #[test]
    fn scrubbing_authored_x_commits_on_release_and_undoes_in_one_step() {
        use super::{Scrub, shown_number, sync_property_input_state};
        use desegnos_core::{
            Appearance, Command, ElementKind, ElementPatch, PageCode, Project, Rect, Session,
            Viewport, empty_element,
        };

        let mut project = Project::new(
            "ScrubAuthored".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let original_rect = Rect {
            x: 120.,
            y: 60.,
            width: 240.,
            height: 80.,
        };
        let element = empty_element(ElementKind::Box, original_rect);
        let el_id = element.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(element);
        project.pages[0].sizes[0].replace_file_code(Some((PageCode {
            html: format!("<div class=\"hero\" data-d=\"{el_id}\">Hero</div>"),
            css: ".hero { position: absolute; left: 120px; top: 60px; }".into(),
            js: String::new(),
        }).into()));
        let mut session = Session::new(project).unwrap();
        let mut initial = shown_number(original_rect.x);
        assert_eq!(initial, "120");

        // Start scrubbing X at pointer x = 200 and drag right by 80px (+40px value).
        let mut scrub = Scrub {
            key: "property-x".into(),
            start: 200.,
            origin: original_rect.x,
            value: original_rect.x,
            moved: false,
            previewed: false,
            last_preview: None,
            min: None,
            max: None,
            normalise: None,
        };
        let (preview_x, current_input, changed) = scrub
            .dragged_value(280., false)
            .expect("drag past threshold produces preview value");
        assert!(changed);
        assert_eq!(preview_x, 160.);
        assert_eq!(current_input, "160");
        scrub.previewed = true;

        // While the live preview is rendered, Properties sees value == "160" == current_input.
        // The input must NOT adopt the previewed value as `initial`, or release would skip commit.
        let (replaced, adopt_initial) = sync_property_input_state(
            initial == current_input,
            current_input == initial,
            current_input == current_input,
            true,
        );
        assert!(!replaced);
        assert!(!adopt_initial);
        if adopt_initial {
            initial = current_input.clone();
        }
        assert_eq!(initial, "120");

        // On release, settled_text differs from initial, so the commit fires one UpdateElements.
        let next = scrub.settled_text();
        assert_eq!(next, "160");
        assert_ne!(next, initial);
        let committed_x: f64 = next.parse().unwrap();
        let revision = session.project().revision;
        let history_pos = session.history().position;
        session
            .execute(
                revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: el_id,
                        size_id: Some(size_id),
                        rect: Some(Rect {
                            x: committed_x,
                            ..original_rect
                        }),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        assert_eq!(session.project().revision, revision + 1);
        assert_eq!(session.history().position, history_pos + 1);
        assert_eq!(
            session.project().pages[0].sizes[0].elements()[0].rect.x,
            160.
        );

        // One Undo restores the original X position.
        session.undo().unwrap();
        assert_eq!(
            session.project().pages[0].sizes[0].elements()[0].rect.x,
            120.
        );
    }

    #[test]
    fn empty_numeric_fields_default_to_zero_when_zero_is_in_range() {
        use super::FieldRule;
        assert_eq!(FieldRule::number(None, None).resolve_commit("", "42"), Some("0".into()));
        assert_eq!(
            FieldRule::number(Some(0.0), Some(100.0)).resolve_commit("   ", "50"),
            Some("0".into())
        );
        assert_eq!(FieldRule::whole(0.0, 10.0).resolve_commit("", "4"), Some("0".into()));
        // Optional number fields (e.g. min/max width) still keep empty as unset.
        assert_eq!(
            FieldRule::optional_number(Some(0.0), None).resolve_commit("", "100"),
            Some(String::new())
        );
        // Fields where 0 is below min (e.g. font size >= 1) do not silently commit 0.
        assert_eq!(FieldRule::number(Some(1.0), Some(200.0)).resolve_commit("", "16"), None);
    }

    #[test]
    fn slider_keyboard_stepping_handles_arrows_shift_home_and_end() {
        assert_eq!(super::slider_keyboard_value(50.0, "left", false), Some(49.0));
        assert_eq!(super::slider_keyboard_value(50.0, "down", false), Some(49.0));
        assert_eq!(super::slider_keyboard_value(50.0, "right", false), Some(51.0));
        assert_eq!(super::slider_keyboard_value(50.0, "up", false), Some(51.0));
        assert_eq!(super::slider_keyboard_value(50.0, "left", true), Some(40.0));
        assert_eq!(super::slider_keyboard_value(50.0, "right", true), Some(60.0));
        assert_eq!(super::slider_keyboard_value(3.0, "left", true), Some(0.0));
        assert_eq!(super::slider_keyboard_value(97.0, "right", true), Some(100.0));
        assert_eq!(super::slider_keyboard_value(50.0, "home", false), Some(0.0));
        assert_eq!(super::slider_keyboard_value(50.0, "end", false), Some(100.0));
        assert_eq!(super::slider_keyboard_value(50.0, "a", false), None);
    }

    #[test]
    fn des329_step_number_value_preserves_fractional_steps_and_clamps_cleanly() {
        // Fractional base_step (e.g. 0.1s animation duration or 0.05em letter-spacing)
        // must never round 0.3 + 0.1 to 0 or 1.
        assert_eq!(
            super::step_number_value(0.3, 1.0, 0.1, false, Some(0.0), Some(10.0), None),
            0.4
        );
        assert_eq!(
            super::step_number_value(1.0, -1.0, 0.05, false, Some(0.0), Some(10.0), None),
            0.95
        );
        assert_eq!(
            super::step_number_value(0.2, 1.0, 0.1, true, Some(0.0), Some(10.0), None),
            1.2
        );
        // Whole-number base_step = 1.0 on integer values stays crisp integer.
        assert_eq!(
            super::step_number_value(16.0, 1.0, 1.0, false, Some(1.0), Some(512.0), None),
            17.0
        );
        // Whole-number base_step = 1.0 on fractional authored values (e.g. 16.5px) preserves .5!
        assert_eq!(
            super::step_number_value(16.5, 1.0, 1.0, false, Some(1.0), Some(512.0), None),
            17.5
        );
    }
}

pub(super) fn slider_keyboard_value(current: f64, key: &str, shift: bool) -> Option<f64> {
    let step = if shift { 10.0 } else { 1.0 };
    let next = match key {
        "left" | "down" => (current - step).clamp(0.0, 100.0),
        "right" | "up" => (current + step).clamp(0.0, 100.0),
        "home" => 0.0,
        "end" => 100.0,
        _ => return None,
    };
    Some(next.round())
}
