//! The Behaviour section: a layer or boundary's own pointer comment, its state and the clash
//! actions that resolve it.
use super::*;
use desegnos_core::{Pointer, PointerSource, PointerState};

/// True when a pointer's source names this layer or boundary, ignoring linked sizes.
fn same_source(pointer: &PointerSource, source: &PointerSource) -> bool {
    match (pointer, source) {
        (
            PointerSource::Element {
                page_id: first_page,
                element_id: first_element,
                ..
            },
            PointerSource::Element {
                page_id: second_page,
                element_id: second_element,
                ..
            },
        ) => first_page == second_page && first_element == second_element,
        (
            PointerSource::Boundary {
                page_id: first_page,
                ..
            },
            PointerSource::Boundary {
                page_id: second_page,
                ..
            },
        ) => first_page == second_page,
        _ => false,
    }
}

/// The behaviour pointer that belongs to one layer or boundary.
pub(super) fn behaviour_for(project: &Project, source: &PointerSource) -> Option<Pointer> {
    project
        .pointers
        .iter()
        .find(|pointer| pointer.is_behaviour() && same_source(&pointer.from, source))
        .cloned()
}

fn source_exists(project: &Project, source: &PointerSource) -> bool {
    match source {
        PointerSource::Element {
            page_id,
            element_id,
            ..
        } => project.page(*page_id).is_ok_and(|page| {
            project
                .element(*element_id)
                .is_some_and(|(owner, _)| owner.id == page.id)
        }),
        PointerSource::Boundary { page_id, .. } => project.page(*page_id).is_ok(),
    }
}

/// The dock's words for a behaviour's state.
pub(super) fn behaviour_state_label(state: Option<PointerState>) -> &'static str {
    match state {
        Some(PointerState::Wired) => "Built",
        Some(
            PointerState::Unwired | PointerState::NeedsGenerating | PointerState::NeedsExporting,
        ) => "Not built yet",
        _ => "",
    }
}

fn action_row(actions: Vec<AnyElement>) -> Div {
    let mut row = div().w_full().flex().items_center().gap_1();
    for action in actions {
        row = row.child(action);
    }
    row
}

fn quiet_action(id: &str, label: &str, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(id.to_owned()))
        .h(px(26.))
        .px_2()
        .flex()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(chrome_color(0xd4d4d4, cx))
        .text_xs()
        .opacity(0.4)
        .child(label.to_owned())
        .into_any_element()
}

impl AppView {
    /// The Behaviour section for a layer or boundary, or `None` when it has no behaviour.
    pub(super) fn behaviour_note(
        &mut self,
        source: &PointerSource,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (pointer, state, broken, start_missing, ai_connected) = {
            let project = self.session.project();
            let pointer = behaviour_for(project, source)?;
            let state = project
                .pointer_states()
                .into_iter()
                .find(|view| view.id == pointer.id);
            let broken = pointer.is_broken(project);
            let start_missing = !source_exists(project, &pointer.from);
            let ai_connected = self
                .cache
                .get("ai")
                .is_some_and(|ai| ai["readiness"]["ready"] == true);
            (pointer, state, broken, start_missing, ai_connected)
        };
        let mut note = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(pointer.comment.clone()));
        let clash = broken
            || matches!(
                state.as_ref().map(|view| view.state),
                Some(PointerState::CodeChanged | PointerState::Contradicts)
            );
        if !clash {
            let label = behaviour_state_label(state.as_ref().map(|view| view.state));
            if !label.is_empty() {
                note = note.child(
                    div()
                        .text_xs()
                        .text_color(chrome_color(0x666666, cx))
                        .child(label),
                );
            }
            return Some(note);
        }
        let state = state?;
        let id = pointer.id;
        match state.state {
            PointerState::Broken => {
                note = note.child(div().child(format!(
                    "Its {} no longer exists.",
                    if start_missing { "start" } else { "target" }
                )));
                let from = pointer.from.clone();
                let reattach = self
                    .button(
                        "behaviour-reattach",
                        "Reattach",
                        move |s, _, cx| {
                            s.flush_properties(cx);
                            s.pointer_start = Some(from.clone());
                            s.tool = "pointer";
                            s.pointer = None;
                            s.selected = None;
                            s.additional.clear();
                            s.selected_items.clear();
                            cx.notify();
                        },
                        cx,
                    )
                    .into_any_element();
                let remove = self
                    .button(
                        "behaviour-remove",
                        "Remove",
                        move |s, _, cx| {
                            s.execute(Command::RemovePointers { ids: vec![id] }, cx);
                            s.pointer = None;
                        },
                        cx,
                    )
                    .into_any_element();
                note = note.child(action_row(vec![reattach, remove]));
            }
            PointerState::CodeChanged => {
                note = note.child(div().child("Its exported code changed outside the pointer."));
                let export = matches!(
                    state.state,
                    PointerState::CodeChanged | PointerState::NeedsExporting
                );
                let keep_comment = self
                    .button(
                        "behaviour-keep-comment",
                        "Keep comment",
                        move |s, _, cx| {
                            s.execute(
                                if export {
                                    Command::ForgetExportPointer { pointer_id: id }
                                } else {
                                    Command::SetPointerWiring {
                                        pointer_id: id,
                                        wiring: None,
                                        comment: None,
                                    }
                                },
                                cx,
                            )
                        },
                        cx,
                    )
                    .into_any_element();
                let keep_code = if ai_connected {
                    self.button(
                        "behaviour-keep-code",
                        "Keep code",
                        move |s, _, cx| {
                            s.invoke(
                                "keep_pointer_code",
                                json!({"projectId":s.session.project().id,"pointerId":id}),
                                cx,
                            )
                        },
                        cx,
                    )
                    .into_any_element()
                } else {
                    quiet_action("behaviour-keep-code", "Keep code", cx)
                };
                note = note.child(action_row(vec![keep_comment, keep_code]));
                if !ai_connected {
                    note = note.child(
                        div()
                            .text_xs()
                            .text_color(chrome_color(0x666666, cx))
                            .child("Connect AI to rewrite the comment from the code."),
                    );
                }
            }
            PointerState::Contradicts => {
                note = note.child(
                    div().child("Another pointer from the same source says something different."),
                );
                let other = state.clash_with.first().copied();
                let merged = other.and_then(|other_id| {
                    self.session
                        .project()
                        .pointers
                        .iter()
                        .find(|other| other.id == other_id)
                        .map(|other| {
                            [pointer.comment.trim(), other.comment.trim()]
                                .into_iter()
                                .filter(|comment| !comment.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n\n")
                        })
                });
                let keep_this = match other {
                    Some(other) => self
                        .button(
                            "behaviour-keep-this",
                            "Keep this one",
                            move |s, _, cx| {
                                s.execute(
                                    Command::ResolvePointerClash {
                                        keep: id,
                                        drop: vec![other],
                                        merged_comment: None,
                                    },
                                    cx,
                                );
                            },
                            cx,
                        )
                        .into_any_element(),
                    None => quiet_action("behaviour-keep-this", "Keep this one", cx),
                };
                let merge = match (other, merged) {
                    (Some(other), Some(comment)) => self
                        .button(
                            "behaviour-merge",
                            "Merge",
                            move |s, _, cx| {
                                s.execute(
                                    Command::ResolvePointerClash {
                                        keep: id,
                                        drop: vec![other],
                                        merged_comment: Some(comment.clone()),
                                    },
                                    cx,
                                );
                            },
                            cx,
                        )
                        .into_any_element(),
                    _ => quiet_action("behaviour-merge", "Merge", cx),
                };
                note = note.child(action_row(vec![keep_this, merge]));
            }
            _ => {}
        }
        Some(note)
    }
}
