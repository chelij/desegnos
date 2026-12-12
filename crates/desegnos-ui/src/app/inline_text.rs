use super::*;
use gpui_component::input::{Input, InputEvent, InputState};

pub(super) fn drop_entered_newline(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    let (value, cursor) = {
        let state = input.read(cx);
        (state.value(), state.cursor())
    };
    let (Some(before), Some(after)) = (value.get(..cursor), value.get(cursor..)) else {
        return;
    };
    let Some(before) = before.strip_suffix('\n') else {
        return;
    };
    let text = format!("{before}{after}");
    input.update(cx, |input, cx| input.set_value(text, window, cx));
}

impl AppView {
    fn canvas_text_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
        commit: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        match event {
            InputEvent::PressEnter { secondary: true } => {
                drop_entered_newline(input, window, cx);
                commit(self, cx);
                cx.stop_propagation();
                window.focus(&self.focus);
                cx.notify();
            }
            InputEvent::PressEnter { secondary: false } => {
                cx.stop_propagation();
            }
            InputEvent::Blur => {
                let field = input.read(cx).focus_handle(cx);
                commit(self, cx);
                if window.focused(cx).is_none_or(|focused| focused == field) {
                    window.focus(&self.focus);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn begin_text_draft(
        &mut self,
        page: Uuid,
        size: desegnos_core::PageSize,
        rect: Rect,
        click: bool,
        cx: &mut Context<Self>,
    ) {
        self.fields.reset_prefix("canvas-text:");
        self.text_draft = Some(TextDraft {
            page,
            size: size.id,
            origin: (size.x, size.y),
            rect: Rect {
                x: rect.x,
                y: rect.y,
                width: if click { 0. } else { rect.width },
                height: 0.,
            },
            hugs: click,
            field: format!("canvas-text:{}", Uuid::new_v4()),
        });
        self.clear_boundary_selection();
        self.boundary = Some((page, size.id));
        cx.notify();
    }

    fn draft_text_colour(&self, page: Uuid) -> String {
        if let Some(Some(colour)) = self.picked("text") {
            return colour;
        }
        let dark = self
            .session
            .project()
            .page(page)
            .is_ok_and(|page| page.color_scheme() == "dark");
        if dark {
            super::gestures::DARK_TEXT_COLOUR.to_owned()
        } else {
            desegnos_core::ElementTextStyle::default().color
        }
    }

    pub(super) fn commit_text_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.text_draft.take() else {
            return;
        };
        let text = self.fields.value(&draft.field, cx);
        self.fields.reset(&draft.field);
        if text.trim().is_empty() {
            cx.notify();
            return;
        }
        let mut element = empty_element(
            ElementKind::Text,
            Rect {
                x: draft.rect.x - draft.origin.0,
                y: draft.rect.y - draft.origin.1,
                width: draft.rect.width,
                height: 0.,
            },
        );
        element.text = text;
        element.style.text_style.size = new_text_size(
            self.session
                .project()
                .page(draft.page)
                .map(|p| p.output)
                .unwrap_or_default(),
        );
        element.style.text_style.color = self.draft_text_colour(draft.page);
        element.style.sizing.width = if draft.hugs {
            desegnos_core::SizingMode::Fit
        } else {
            desegnos_core::SizingMode::Fixed
        };
        element.style.sizing.height = desegnos_core::SizingMode::Fit;
        let index = self
            .session
            .project()
            .page(draft.page)
            .ok()
            .and_then(|p| p.size(draft.size))
            .map_or(0, |layout| layout.elements.len());
        self.execute(
            Command::InsertElements {
                page_id: draft.page,
                parent_id: None,
                index,
                elements: vec![element],
                picture_data_uri: None,
                size_id: Some(draft.size),
            },
            cx,
        );
        self.clear_elements();
        self.boundary = Some((draft.page, draft.size));
    }

    pub(super) fn text_draft_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.text_draft.clone()?;
        let key = draft.field.clone();
        let fresh = !self.fields.contains(&key);
        let input = self.fields.state(&key, "", FieldMode::Multiline, window, cx);
        if fresh {
            let watched = key.clone();
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.text_draft.as_ref().is_none_or(|d| d.field != watched) {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                } else {
                    s.canvas_text_event(input, event, window, cx, Self::commit_text_draft);
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let text = input.read(cx).value().to_string();
        let [x, y, zoom] = self.camera;
        let output = self
            .session
            .project()
            .page(draft.page)
            .map(|p| p.output)
            .unwrap_or_default();
        let font_size = new_text_size(output) * zoom;
        let colour = color(&self.draft_text_colour(draft.page));
        let width = if !draft.hugs {
            (draft.rect.width * zoom).max(2.)
        } else if text.is_empty() {
            2.
        } else {
            text.split('\n')
                .filter(|line| !line.is_empty())
                .map(|line| {
                    let shape = window.text_system().layout_line(
                        line,
                        px(font_size as f32),
                        &[TextRun {
                            len: line.len(),
                            font: font(crate::theme::FONT_UI),
                            color: colour,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    f64::from(shape.width).ceil() + 1.
                })
                .fold(2., f64::max)
        };
        let line_height = desegnos_core::ElementTextStyle::default().line_height;
        let lines = text.split('\n').count() as f64;
        let measured = ((font_size * line_height).ceil() + 1.) * lines;
        let height = measured.max(f64::from(crate::theme::CONTROL_LG));
        Some(
            div()
                .absolute()
                .left(px((x - LEFT + draft.rect.x * zoom) as f32))
                .top(px((y - TOP + draft.rect.y * zoom) as f32))
                .w(px(width as f32))
                .h(px(height as f32))
                .border_1()
                .border_color(crate::theme::tokens(cx).accent)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .px(px(0.))
                        .py(px(0.))
                        .w_full()
                        .h(px(height as f32))
                        .text_size(px(font_size as f32))
                        .line_height(relative(
                            desegnos_core::ElementTextStyle::default().line_height as f32,
                        ))
                        .text_color(colour),
                ),
        )
    }

    pub(super) fn commit_inline_text(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.inline_text.take() else {
            return;
        };
        let key = format!("inline-text:{}:{}", target.1, target.2);
        let text = self.fields.value(&key, cx);
        self.commit_property(target, "/text", &Value::Null, &text, cx);
    }

    pub(super) fn inline_text_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let target = self.inline_text?;
        let hit = self
            .hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)?;
        let rect = hit.rect;
        let text_colour = color(&hit.element.style.text_style.color);
        let key = format!("inline-text:{}:{}", target.1, target.2);
        let (input, fresh) = match self.fields.existing_state(&key) {
            Some(input) => (input, false),
            None => (
                self.fields.state(
                    &key,
                    hit.element.text.clone(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ),
                true,
            ),
        };
        if fresh {
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.inline_text != Some(target) {
                    return;
                }
                s.canvas_text_event(input, event, window, cx, Self::commit_inline_text);
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let [x, y, zoom] = self.camera;
        Some(
            div()
                .absolute()
                .left(px((x - LEFT + rect.x * zoom) as f32))
                .top(px((y - TOP + rect.y * zoom) as f32))
                .w(px((rect.width * zoom).clamp(160., 600.) as f32))
                .min_h(px((rect.height * zoom).clamp(80., 320.) as f32))
                .bg(chrome_color(0xffffff, cx))
                .border_1()
                .border_color(rgb(0x0d99ff))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .w_full()
                        .text_color(text_colour),
                ),
        )
    }
}
