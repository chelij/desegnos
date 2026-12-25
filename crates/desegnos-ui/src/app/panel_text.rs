use std::ops::Range;

use gpui::{
    App, ClipboardItem, CursorStyle, Div, ElementId, FocusHandle, HighlightStyle,
    InteractiveElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    SharedString, Styled, StyledText, TextLayout, Window, canvas, div, px,
};
use gpui_component::ActiveTheme;

struct Selection {
    text: SharedString,
    focus: FocusHandle,
    anchor: usize,
    head: usize,
    dragging: bool,
}

impl Selection {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn index(&self, layout: &TextLayout, position: Point<Pixels>) -> usize {
        let index = layout
            .index_for_position(position)
            .unwrap_or_else(|nearest| nearest);
        self.text.floor_char_boundary(index.min(self.text.len()))
    }
}

pub(super) fn selectable_text(
    id: impl Into<ElementId>,
    text: &str,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = window.use_keyed_state(id, cx, |_, cx| Selection {
        text: text.to_owned().into(),
        focus: cx.focus_handle(),
        anchor: 0,
        head: 0,
        dragging: false,
    });
    if state.read(cx).text.as_str() != text {
        state.update(cx, |state, _| {
            state.text = text.to_owned().into();
            state.anchor = 0;
            state.head = 0;
            state.dragging = false;
        });
    }
    let selection = state.read(cx);
    let focus = selection.focus.clone();
    let range = selection.range();
    let mut text = StyledText::new(selection.text.clone());
    if focus.is_focused(window) && !range.is_empty() {
        text = text.with_highlights([(
            range,
            HighlightStyle {
                background_color: Some(cx.theme().selection),
                ..Default::default()
            },
        )]);
    }
    let layout = text.layout().clone();
    let select = state.clone();
    let drag_layout = layout.clone();
    div()
        .w_full()
        .min_w(px(0.))
        .flex_none()
        .whitespace_normal()
        .cursor(CursorStyle::IBeam)
        .track_focus(&focus)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let extend = event.modifiers.shift && focus.is_focused(window);
            window.focus(&focus);
            select.update(cx, |selection, cx| {
                let index = selection.index(&layout, event.position);
                if !extend {
                    selection.anchor = index;
                }
                selection.head = index;
                selection.dragging = true;
                cx.notify();
            });
            // Selection owns the gesture, not the floating window or canvas.
            cx.stop_propagation();
        })
        .on_key_down({
            let state = state.clone();
            move |event, _, cx| {
                if super::actions::action_matches("selectAll",&event.keystroke) {
                    state.update(cx, |selection, cx| {
                        selection.anchor = 0;
                        selection.head = selection.text.len();
                        selection.dragging = false;
                        cx.notify();
                    });
                    cx.stop_propagation();
                } else if super::actions::action_matches("copy",&event.keystroke) {
                    let selection = state.read(cx);
                    if let Some(text) = selection
                        .text
                        .get(selection.range())
                        .filter(|text| !text.is_empty())
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    }
                    cx.stop_propagation();
                }
            }
        })
        .child(text)
        .children(state.read(cx).dragging.then(|| {
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let update = state.clone();
                    let update_layout = drag_layout.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if !phase.capture() {
                            return;
                        }
                        update.update(cx, |selection, cx| {
                            selection.dragging = event.pressed_button == Some(MouseButton::Left);
                            if selection.dragging {
                                selection.head = selection.index(&update_layout, event.position);
                                cx.stop_propagation();
                            }
                            cx.notify();
                        });
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if !phase.capture() || event.button != MouseButton::Left {
                            return;
                        }
                        state.update(cx, |selection, cx| {
                            selection.head = selection.index(&drag_layout, event.position);
                            selection.dragging = false;
                            cx.stop_propagation();
                            cx.notify();
                        });
                    });
                },
            )
            .absolute()
            .size_0()
        }))
}
