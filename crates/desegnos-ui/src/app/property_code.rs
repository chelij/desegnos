//! A small monospace code block: line numbers, syntax colouring and find come from the
//! shared code-editor input.
use super::*;

type Commit = Rc<dyn Fn(&mut AppView, &str, &mut Context<AppView>)>;
use gpui_component::input::{Input, InputEvent, InputState};

/// The editor's highlighter tab for a project language; unknown languages read as JavaScript,
/// exactly like the web editor's projection.
pub(super) fn editor_language(language: &str) -> &'static str {
    let language = language.trim();
    if language.eq_ignore_ascii_case("css") {
        "css"
    } else if language.eq_ignore_ascii_case("html") {
        "html"
    } else {
        "javascript"
    }
}

impl AppView {
    pub(super) fn code_field(
        &mut self,
        key: &str,
        language: &str,
        source: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let language = editor_language(language);
        let key = format!("{key}:{language}");
        let commit: Commit = Rc::new(commit);
        let state = if let Some(existing) = self.property_fields.inputs.get(&key) {
            let state = existing.state.clone();
            let initial = existing.initial.clone();
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            let current = state.read(cx).value().to_string();
            let replaced = !focused && initial != source && current == initial;
            if replaced {
                state.update(cx, |input, cx| {
                    input.set_value(source.to_owned(), window, cx)
                });
            }
            if let Some(existing) = self.property_fields.inputs.get_mut(&key)
                && (replaced || current == source)
            {
                existing.initial = source.to_owned();
            }
            state
        } else {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .code_editor(language.to_owned())
                    .default_value(source.to_owned())
            });
            let owned = key.clone();
            cx.subscribe_in(&state, window, move |s, input, event, _, cx| {
                if !matches!(event, InputEvent::Blur) {
                    return;
                }
                let commit = s
                    .property_fields
                    .inputs
                    .get(&owned)
                    .map(|field| field.commit.clone());
                if let Some(commit) = commit {
                    commit(s, input.read(cx).value().as_ref(), cx);
                }
            })
            .detach();
            self.property_fields.inputs.insert(
                key,
                property_fields::PropertyInput {
                    state: state.clone(),
                    initial: source.to_owned(),
                    commit,
                    enter_commits: false,
                    rule: None,
                },
            );
            state
        };
        div()
            .w_full()
            .h(px(160.))
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(crate::theme::tokens(cx).border)
            .bg(crate::theme::tokens(cx).surface_raised)
            .child(Input::new(&state).appearance(false).h_full().w_full())
    }
}
