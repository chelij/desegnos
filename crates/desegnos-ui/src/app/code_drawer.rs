use super::*;
use gpui_component::input::Input;

#[path = "code_drawer_format.rs"]
mod formatting;

pub(super) const CODE_DRAWER_HEIGHT: f32 = 240.;

impl AppView {
    fn active_code_page_id(&self) -> Option<Uuid> {
        let project = self.session.project();
        self.selected
            .map(|(page, ..)| page)
            .or_else(|| self.boundary.map(|(page, _)| page))
            .filter(|id| project.page(*id).is_ok())
            .or_else(|| {
                project
                    .page(project.home_page_id)
                    .ok()
                    .map(|p| p.id)
                    .or_else(|| project.pages.first().map(|p| p.id))
            })
    }

    fn active_page_code(&self, page_id: Uuid) -> desegnos_core::PageCode {
        let project = self.session.project();
        if let Ok(page) = project.page(page_id)
            && let Some(code) = &page.code
        {
            return code.clone();
        }
        desegnos_core::generate_page_code(project, page_id).unwrap_or_default()
    }

    fn code_tab_text<'a>(code: &'a desegnos_core::PageCode, tab: &str) -> &'a str {
        match tab {
            "html" => &code.html,
            "js" => &code.js,
            _ => &code.css,
        }
    }

    fn commit_code_drawer(&mut self, page_id: Uuid, tab: &str, text: String, cx: &mut Context<Self>) {
        let mut code = self.active_page_code(page_id);
        match tab {
            "html" => code.html = text,
            "js" => code.js = text,
            _ => code.css = text,
        }
        self.execute(Command::SetPageCode { page_id, code }, cx);
    }

    pub(super) fn render_code_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.code_drawer_open || self.home || self.presenting() {
            return None;
        }
        let page_id = self.active_code_page_id()?;
        let revision = self.session.project().revision;
        let tab = self.code_drawer_tab;
        let field_key = "code-drawer-editor";
        let needs_sync = self.code_drawer_page.as_ref().is_none_or(|(page, rev, _)| {
            (*page, *rev) != (page_id, revision)
        }) || !self.fields.contains(field_key);
        let input = self.fields.state(field_key, "", FieldMode::Multiline, window, cx);
        if needs_sync {
            let code = self.active_page_code(page_id);
            let source = Self::code_tab_text(&code, tab);
            let formatted = SharedString::from(formatting::display_source(tab, source).into_owned());
            input.update(cx, |state, cx| {
                if state.value() != formatted {
                    state.set_value(formatted.clone(), window, cx);
                }
            });
            self.code_drawer_page = Some((page_id, revision, formatted));
        }

        let baseline = self.code_drawer_page.as_ref()?.2.clone();
        let dirty = input.read(cx).value().as_ref() != baseline.as_ref();
        let t = crate::theme::tokens(cx);
        let width = (f64::from(window.viewport_size().width) - LEFT - self.right_inset()).max(240.);

        let mut tabs = div().flex().items_center().gap(px(4.));
        for (id, label) in [("html", "HTML"), ("css", "CSS"), ("js", "JS")] {
            let active = tab == id;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("code-tab-{id}")))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(if active {
                        crate::theme::WEIGHT_MEDIUM
                    } else {
                        crate::theme::WEIGHT_REGULAR
                    })
                    .bg(if active { t.surface_raised } else { rgba(0x00000000) })
                    .text_color(if active { t.text } else { t.muted })
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.code_drawer_tab != id {
                            s.code_drawer_tab = id;
                            s.code_drawer_page = None;
                            cx.notify();
                        }
                    }))
                    .child(label),
            );
        }

        let selected_label = self
            .selected
            .map(|(_, elem_id, _)| format!("data-d=\"{elem_id}\""));

        let apply_input = input.clone();
        let apply_btn = crate::ui::primary_button("code-drawer-apply", "Apply", cx);
        let apply_btn = if dirty {
            apply_btn.on_click(cx.listener(move |s, _, _, cx| {
                let text = apply_input.read(cx).value().to_string();
                s.commit_code_drawer(page_id, tab, text, cx);
            }))
        } else {
            crate::ui::disabled(apply_btn)
        };

        let close_btn = div()
            .id("code-drawer-close")
            .h(px(24.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .text_size(px(crate::theme::TEXT_XS))
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .on_click(cx.listener(|s, _, _, cx| {
                s.code_drawer_open = false;
                cx.notify();
            }))
            .child("Close");

        let header = div()
            .h(px(32.))
            .w_full()
            .px(px(crate::theme::SPACE_4))
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_4))
                    .child(tabs)
                    .when_some(selected_label, |row, label| {
                        row.child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child(label),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(apply_btn)
                    .child(close_btn),
            );

        let key_input = input.clone();
        Some(
            div()
                .absolute()
                .left(px(LEFT as f32))
                .bottom(px(crate::theme::STATUS_BAR_HEIGHT))
                .w(px(width as f32))
                .h(px(CODE_DRAWER_HEIGHT))
                .flex()
                .flex_col()
                .bg(t.surface)
                .border_t_1()
                .border_color(t.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter"
                        && (e.keystroke.modifiers.control || e.keystroke.modifiers.platform)
                    {
                        let text = key_input.read(cx).value().to_string();
                        if text.as_str() != baseline.as_ref() {
                            s.commit_code_drawer(page_id, tab, text, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .child(header)
                .child(
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .p(px(crate::theme::SPACE_3))
                        .font_family("monospace")
                        .child(
                            Input::new(&input)
                                .appearance(false)
                                .size_full()
                                .text_size(px(crate::theme::TEXT_SM)),
                        ),
                ),
        )
    }
}
