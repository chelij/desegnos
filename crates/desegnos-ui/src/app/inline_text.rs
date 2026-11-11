use super::*;
use gpui_component::input::{Input, InputEvent};

impl AppView {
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
            cx.subscribe_in(&input, window, move |s, input, event, _, cx| {
                if s.inline_text != Some(target) {
                    return;
                }
                if matches!(event, InputEvent::Blur) {
                    let text = input.read(cx).value().to_string();
                    s.inline_text = None;
                    s.commit_property(target, "/text", &json!(hit.element.text), &text, cx);
                    cx.notify();
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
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
                .child(Input::new(&input).appearance(false).w_full()),
        )
    }
}
