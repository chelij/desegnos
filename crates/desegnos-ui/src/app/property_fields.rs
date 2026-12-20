use super::*;
use super::properties::number;
use gpui_component::{
    input::{Input, InputEvent, InputState},
    select::SelectEvent,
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
    empty_default: Option<&'static str>,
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
            empty_default: None,
            min: None,
            max: None,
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

    fn resolve_commit(&self, text: &str, initial: &str) -> Option<String> {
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
    focused: bool,
    previewing: bool,
) -> (bool, bool) {
    if previewing || initial_matches_value {
        return (false, false);
    }
    let replaced = !focused && current_matches_initial;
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

struct SliderDrag {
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

    fn stage_motion(&mut self, x: Pixels) -> bool {
        let value = self.value_at(x);
        if self.observed_release.is_some() || self.pending_motion.unwrap_or(self.value) == value {
            return false;
        }
        self.pending_motion = Some(value);
        true
    }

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

#[derive(Default)]
pub(super) struct PropertyFields {
    pub(super) inputs: BTreeMap<String, PropertyInput>,
    scrub_previews: BTreeMap<String, SliderPreview>,
    pub(super) pickers: BTreeMap<String, super::property_colour::PropertyColourPicker>,
    pub(super) images: BTreeMap<Uuid, Option<Arc<Image>>>,
    pub(super) attachment_images: BTreeMap<String, Option<Arc<Image>>>,
    pub(super) images_loading: usize,
    sliders: BTreeMap<&'static str, PropertySlider>,
    slider_drag: Option<SliderDrag>,
    pub(super) slider_released: Option<(&'static str, f64)>,
    pub(super) flow_layer_cache: Option<(Uuid, u64, Arc<BTreeSet<Uuid>>)>,
    pub(super) scrub: Option<Scrub>,
    pub(super) constraints: BTreeMap<String, (u64, SharedString)>,
    pub(super) constraint_attempt: u64,
    pub(super) alignment_hover: Option<AlignmentHover>,
}

impl PropertyFields {
    pub(super) fn clear(&mut self) {
        self.inputs.clear();
        self.scrub_previews.clear();
        self.pickers.clear();
        self.sliders.clear();
        self.slider_drag = None;
        self.slider_released = None;
        self.flow_layer_cache = None;
        self.scrub = None;
        self.images.clear();
        self.images_loading = 0;
        self.alignment_hover = None;
        self.attachment_images.clear();
        self.constraints.clear();
    }

    pub(super) fn slider_value(&self, key: &str) -> Option<f64> {
        self.slider_drag.as_ref().filter(|drag| drag.key == key).map(|drag| drag.value)
            .or_else(|| self.slider_released.filter(|(active, _)| *active == key).map(|(_, value)| value))
    }

    pub(super) fn slider_preview(&self) -> Option<(&'static str, f64)> {
        let drag = self.slider_drag.as_ref()?;
        (drag.initial != Some(drag.value) || drag.previewed).then_some((drag.key, drag.value))
    }

    pub(super) fn has_pointer_gesture(&self) -> bool {
        self.slider_drag.is_some() || self.scrub.is_some()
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
    Label(&'a str, Option<Box<Stateful<Div>>>),
}

impl<'a> From<&'a str> for NumberFieldPrefix<'a> {
    fn from(prefix: &'a str) -> Self {
        Self::Text(prefix)
    }
}

impl AppView {
    pub(super) fn property_pointer_capture(&self, cx: &Context<Self>) -> impl IntoElement {
        let editor = cx.entity().downgrade();
        gpui::canvas(|_, _, _| (), move |_, _, window, _| {
            // Install these even on the frame before the press. Input can arrive
            // between paints, and the release needn't hit any editor control.
            let active = move |phase, cx: &App| {
                (phase == DispatchPhase::Capture).then(|| editor.upgrade()).flatten()
                    .filter(|editor| editor.read(cx).property_fields.has_pointer_gesture())
            };
            let on_release = active.clone();
            let on_exit = active.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if e.button == MouseButton::Left
                    && let Some(editor) = on_release(phase, cx)
                {
                    editor.update(cx, |s, cx| s.release_property_pointer(e, window, cx));
                }
            });
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && cx.has_active_drag()
                    && !cx.has_active_drag_of::<ExternalPaths>()
                    && (!e.dragging()
                        || !window.is_window_active()
                        || crate::platform::x11_primary_button_down() == Some(false)
                        || pointer_at_window_edge(e.position, window.viewport_size()))
                {
                    cx.stop_active_drag(window);
                }
                if let Some(editor) = active(phase, cx) {
                    editor.update(cx, |s, cx| s.move_property_pointer(e, window, cx));
                }
            });
            window.on_mouse_event(move |e: &MouseExitEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && cx.has_active_drag()
                    && !cx.has_active_drag_of::<ExternalPaths>()
                {
                    cx.stop_active_drag(window);
                }
                if let Some(editor) = on_exit(phase, cx) {
                    editor.update(cx, |s, cx| {
                        if let Some(drag) = s.property_fields.slider_drag.as_mut() {
                            drag.value = drag.value_at(e.position.x);
                        }
                        s.finish_property_pointer(false, window, cx);
                    });
                }
            });
        }).absolute().size_0()
    }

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
            let active_scrub = self
                .property_fields
                .scrub
                .as_ref()
                .is_some_and(|scrub| scrub.key == key);
            let previewing_input = active_scrub
                || (existing.preview.is_some()
                    && self.display_project.is_some()
                    && self.width_preview.is_none());
            let (replaced, adopt_initial) = {
                let input = state.read(cx);
                let current = input.text();
                let focused = input.focus_handle(cx).is_focused(window);
                sync_property_input_state(
                    existing.initial == value,
                    current == existing.initial.as_str(),
                    current == value,
                    focused,
                    previewing_input,
                )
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
                if !active_scrub {
                    existing.commit = commit;
                }
                existing.enter_commits = enter_commits;
                existing.rule = rule;
            }
            if !active_scrub {
                self.property_fields.scrub_previews.remove(key);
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
                Some(rule) => match rule.resolve_commit(&text, &initial) {
                    Some(resolved) => resolved,
                    None => {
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
            s.property_fields.constraints.remove(&owned);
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
        self.property_fields.scrub_previews.remove(key);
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
        let control = div()
            .w_full()
            .min_w(px(0.))
            .when(busy, |field| field.opacity(0.4).cursor_default())
            .child(crate::ui::field_input(&state, cx).disabled(busy));
        crate::ui::property_row(label, None, control, px(124.), cx)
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
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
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
        key: &'static str,
        percent: Option<f64>,
        commit: impl Fn(&mut AppView, f64, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)> + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let busy = self.properties_busy();
        let shown = self.property_fields.slider_value(key).or(percent).unwrap_or(0.);
        let settling = self.property_fields.slider_released.is_some_and(|(active, _)| active == key);
        self.property_fields.sliders.insert(key, PropertySlider {
            commit: Rc::new(commit),
            preview: Rc::new(preview),
        });
        let t = crate::theme::tokens(cx);
        let rail = Rc::new(Cell::<Option<SliderRail>>::new(None));
        div().id(SharedString::from(format!("{key}-hover")))
            .when_some(property_hover_name(key), |field, name| field.tooltip(crate::ui::tip(name)))
            .relative()
            .w_full()
            .h(px(crate::theme::PROPS_FIELD))
            .when(busy && !settling, |el| el.opacity(0.4))
            .when(!busy, |el| {
                let rail = rail.clone();
                el.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, window, cx| {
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
                    s.property_fields.slider_drag = Some(drag);
                    s.watch_slider_release(window, cx);
                    if s.property_fields.slider_preview().is_some() {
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
        if !event.dragging()
            || !window.is_window_active()
            || crate::platform::x11_primary_button_down() == Some(false)
        {
            // Do not use a hover position to finish a gesture whose release was lost.
            self.finish_property_pointer(false, window, cx);
            return;
        }
        if pointer_at_window_edge(event.position, window.viewport_size()) {
            if let Some(drag) = self.property_fields.slider_drag.as_mut() {
                drag.value = drag.value_at(event.position.x);
            }
            self.finish_property_pointer(false, window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(drag) = self.property_fields.slider_drag.as_mut() else { return };
        if drag.stage_motion(event.position.x) {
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
        if let Some(drag) = self.property_fields.slider_drag.as_mut() {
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

    fn finish_property_slider(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.property_fields.slider_drag.take() {
            if drag.initial != Some(drag.value) {
                if let Some(commit) = self.property_fields.sliders.get(drag.key).map(|slider| slider.commit.clone()) {
                    self.property_fields.slider_released = Some((drag.key, drag.value));
                    commit(self, drag.value, cx);
                }
            } else if drag.previewed {
                self.refresh();
            }
            cx.notify();
        }
    }

    fn watch_slider_release(&self, window: &Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        cx.spawn(async move |view, cx| {
            loop {
                Timer::after(Duration::from_millis(50)).await;
                let active = window_handle
                    .update(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(false);
                let keep_watching = view
                    .update(cx, |s, cx| {
                        if s.property_fields.slider_drag.is_none() {
                            return false;
                        }
                        if !active || crate::platform::x11_primary_button_down() == Some(false) {
                            s.finish_property_slider(cx);
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
            }
        })
        .detach();
    }

    fn queue_slider_preview(&mut self, cx: &mut Context<Self>) {
        if self.slider_preview_queued {
            return;
        }
        self.slider_preview_queued = true;
        cx.spawn(async move |view, cx| {
            Timer::after(Duration::from_millis(0)).await;
            let observed_release = view.update(cx, |s, cx| {
                s.slider_preview_queued = false;
                let drag = s.property_fields.slider_drag.as_mut()?;
                if drag.pending_motion.is_some() {
                    // X11 motion and release can arrive separately. Never paint
                    // motion whose button is already up at delivery. Check once
                    // per coalesced slider update, not per pointer packet.
                    if let Some(release) = drag.confirm_motion(crate::platform::x11_primary_button_down()) {
                        return Some(release);
                    }
                    cx.notify();
                }
                let (key, percent) = s.property_fields.slider_preview()?;
                let build = s.property_fields.sliders.get(key)?.preview.clone();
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
                    if let Some(drag) = s.property_fields.slider_drag.as_mut() {
                        drag.previewed = true;
                    }
                    cx.notify();
                }
                None
            })
            .ok()
            .flatten();
            if let Some(release) = observed_release {
                // Give the real mouse-up a chance to supply its exact coordinate.
                // If it never arrives, commit the last value confirmed while held.
                Timer::after(Duration::from_millis(20)).await;
                view.update(cx, |s, cx| {
                    if s.property_fields.slider_drag.as_ref().is_some_and(|drag| drag.observed_release == Some(release)) {
                        s.finish_property_slider(cx);
                    }
                }).ok();
            }
        })
        .detach();
    }

    pub(super) fn set_scrub_preview(
        &mut self,
        key: &str,
        preview: impl Fn(&AppView, f64) -> Option<(Project, Option<Uuid>)> + 'static,
    ) {
        if self
            .property_fields
            .scrub
            .as_ref()
            .is_some_and(|scrub| scrub.key == key)
            && self.property_fields.scrub_previews.contains_key(key)
        {
            return;
        }
        self.property_fields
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
                previewed: false,
                last_preview: None,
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
        if !e.dragging() {
            self.settle_scrub(false, window, cx);
            return false;
        }
        let (key, value, text, changed) = {
            let Some(scrub) = self.property_fields.scrub.as_mut() else {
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
                .property_fields
                .inputs
                .get(&key)
                .map(|field| field.state.clone())
        {
            let preview = self.property_fields.scrub_previews.get(&key).cloned();
            state.update(cx, |input, cx| input.set_value(text, window, cx));
            if let Some(build) = preview
                && let Some((project, page)) = build(self, value)
            {
                let page = page.filter(|page| {
                    page_local_preview(
                        self.session.project(),
                        &project,
                        *page,
                        self.play.is_some() || self.width_preview.is_some() || self.drag.is_some(),
                    )
                });
                self.show_preview(project, page);
                if let Some(scrub) = self.property_fields.scrub.as_mut() {
                    scrub.previewed = true;
                }
            }
            cx.notify();
        }
        true
    }

    fn settle_scrub(&mut self, released: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scrub) = self.property_fields.scrub.take() else {
            return;
        };
        let Some(field) = self.property_fields.inputs.get(&scrub.key) else {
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
        let LabeledText { key, label, value, placeholder } = field;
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
            value.unwrap_or_default(),
            window,
            cx,
        );
        if fresh {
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
        crate::ui::property_row(
            label,
            None,
            crate::ui::props_select(&state, None, cx)
                .w_full()
                .menu_width(crate::ui::COMPACT_SELECT_MENU_WIDTH)
                .placeholder(placeholder.to_owned())
                .disabled(busy),
            px(92.),
            cx,
        )
            .id(SharedString::from(key.to_owned()))
            .when(busy, |row| row.opacity(0.4).cursor_default())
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
        project.pages[0].sizes[0].elements.push(element);
        project.pages[0].sizes[0].code = Some((PageCode {
            html: format!("<div class=\"hero\" data-d=\"{el_id}\">Hero</div>"),
            css: ".hero { position: absolute; left: 120px; top: 60px; }".into(),
            js: String::new(),
        }).into());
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
            false,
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
            session.project().pages[0].sizes[0].elements[0].rect.x,
            160.
        );

        // One Undo restores the original X position.
        session.undo().unwrap();
        assert_eq!(
            session.project().pages[0].sizes[0].elements[0].rect.x,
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
}
