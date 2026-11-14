use super::*;
use gpui_component::input::{Input, InputEvent, InputState};

/// Ctrl/Cmd+Enter commits, so the line break the key typed comes back out of the text first.
fn drop_entered_newline(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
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
    /// A Text-tool press starts a draft where it landed: the layer only exists once committed.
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
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.boundary = Some((page, size.id));
        self.reference = None;
        cx.notify();
    }

    /// The colour a Text-tool draft takes while typing, and the one its layer gets once
    /// committed: light on a dark page, with the text colour last picked in Properties winning.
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

    /// Insert the typed draft as a layer sized to its text; nothing typed inserts nothing.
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
        // Text typed on a dark page starts light, and a colour picked in Properties wins.
        element.style.text_style.color = self.draft_text_colour(draft.page);
        // The core measures Hug text after the insert, so the box hugs what was typed.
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
            .map(|p| p.elements.len())
            .unwrap_or(0);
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
        // The reference leaves the new text unselected on its page, so Properties shows the Page.
        self.selected = None;
        self.boundary = Some((draft.page, draft.size));
        self.additional.clear();
        self.selected_items.clear();
    }

    /// The Text tool's editor: typing happens on the canvas, at the click point.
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
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { secondary: true } => {
                        // Ctrl/Cmd+Enter commits the typing, as the reference does, instead of
                        // typing a new line; the key must not reach the Preview shortcut.
                        drop_entered_newline(input, window, cx);
                        s.commit_text_draft(cx);
                        cx.stop_propagation();
                        window.focus(&s.focus);
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary: false } => {
                        // Enter types a new line, as in the reference; the canvas must not read it
                        // as a shortcut.
                        cx.stop_propagation();
                    }
                    InputEvent::Blur => {
                        let field = input.read(cx).focus_handle(cx);
                        s.commit_text_draft(cx);
                        // The keyboard returns to the canvas once the text is committed, so tool
                        // shortcuts work straight away; another field keeps the focus it took.
                        if window.focused(cx).is_none_or(|focused| focused == field) {
                            window.focus(&s.focus);
                        }
                        cx.notify();
                    }
                    _ => {}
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
        // The draft reads in the colour its layer gets, as the reference's editor does.
        let colour = color(&self.draft_text_colour(draft.page));
        // The core measures a text layer the same way, so the draft box is the box it becomes.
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
        // Every line typed grows the box, as the reference's textarea does.
        let lines = text.split('\n').count() as f64;
        let measured = ((font_size * line_height).ceil() + 1.) * lines;
        // The box is never shorter than the field it holds.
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
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .px(px(0.))
                        .py(px(0.))
                        .w_full()
                        // The field takes the box's height so every typed line stays in view.
                        .h(px(height as f32))
                        .text_size(px(font_size as f32))
                        // The field spaces its lines as the layer will, so the box holds them.
                        .line_height(relative(
                            desegnos_core::ElementTextStyle::default().line_height as f32,
                        ))
                        .text_color(colour),
                ),
        )
    }

    /// Closes the open inline editor, keeping what was typed; React commits on Escape and blur.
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
            .find(|h| (h.page, h.element.id, h.size) == target)?
            .clone();
        let key = format!("inline-text:{}:{}", target.1, target.2);
        let fresh = !self.fields.contains(&key);
        let input = self.fields.state(
            &key,
            hit.element.text.clone(),
            FieldMode::Multiline,
            window,
            cx,
        );
        if fresh {
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.inline_text != Some(target) {
                    return;
                }
                match event {
                    InputEvent::PressEnter { secondary: true } => {
                        // Ctrl/Cmd+Enter commits the edit, as the reference does, instead of
                        // typing a new line; the canvas must not read it as the Preview shortcut.
                        drop_entered_newline(input, window, cx);
                        s.commit_inline_text(cx);
                        cx.stop_propagation();
                        window.focus(&s.focus);
                        cx.notify();
                    }
                    InputEvent::PressEnter { secondary: false } => {
                        // Enter types a new line; the canvas must not read it as a shortcut and
                        // reopen the edit over the text being typed.
                        cx.stop_propagation();
                    }
                    InputEvent::Blur => {
                        let field = input.read(cx).focus_handle(cx);
                        s.commit_inline_text(cx);
                        // Editing ends with the keyboard back on the canvas, as the reference does,
                        // unless another field took the focus.
                        if window.focused(cx).is_none_or(|focused| focused == field) {
                            window.focus(&s.focus);
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            // The press that opens the editor selects the layer, and the canvas claims the keyboard
            // for a selection. The editor holds it instead: it focuses its field as it opens, and
            // asks again once this frame has drawn, so a focus call the frame defers cannot leave
            // the editor open with the typing going to the canvas.
            input.update(cx, |input, cx| input.focus(window, cx));
            let deferred = input.clone();
            cx.defer_in(window, move |s, window, cx| {
                let editing = s.inline_text == Some(target);
                let focused = deferred.read(cx).focus_handle(cx).is_focused(window);
                if editing && !focused {
                    deferred.update(cx, |input, cx| input.focus(window, cx));
                }
            });
        }
        let rect = hit.rect;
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
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .w_full()
                        // The typing reads in the layer's own text colour, as the reference does.
                        .text_color(color(&hit.element.style.text_style.color)),
                ),
        )
    }
}
