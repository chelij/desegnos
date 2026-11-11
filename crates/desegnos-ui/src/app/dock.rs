use super::*;

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Layout {
    pub dock_width: f64,
    pub properties_height: f64,
    pub properties_collapsed: bool,
    pub layers_collapsed: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            dock_width: RIGHT,
            properties_height: 504.,
            properties_collapsed: false,
            layers_collapsed: false,
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Resize {
    Width,
    Height,
}
impl AppView {
    fn save_dock(&mut self, cx: &mut Context<Self>) {
        self.invoke("set_editor_layout", json!({"value":self.dock_layout}), cx);
        cx.notify();
    }
    pub(super) fn resize_dock(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(axis) = self.dock_drag else {
            return false;
        };
        match axis {
            Resize::Width => {
                self.dock_layout.dock_width =
                    (f64::from(window.viewport_size().width - event.position.x)).clamp(200., 600.)
            }
            Resize::Height => {
                self.dock_layout.properties_height =
                    (f64::from(event.position.y) - TOP - 24.).clamp(100., 800.)
            }
        }
        cx.notify();
        true
    }
    pub(super) fn finish_dock_resize(&mut self, cx: &mut Context<Self>) {
        if self.dock_drag.take().is_some() {
            self.save_dock(cx);
        }
    }
    pub(super) fn render_dock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let properties = self.dock_layout.properties_collapsed;
        let layers = self.dock_layout.layers_collapsed;
        let narrow = properties && layers;
        let mut dock = div()
            .id("editor-dock")
            .absolute()
            .right_0()
            .top(px(TOP as f32))
            .bottom(px(24.))
            .w(px(self.right_inset() as f32))
            .overflow_hidden()
            .bg(chrome_color(0xf0f0f0, cx))
            .border_l_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .flex()
            .flex_col();
        dock = dock.child(self.button(
            "collapse-properties",
            if narrow {
                "P"
            } else if properties {
                "▸ Properties"
            } else {
                "▾ Properties"
            },
            |s, _, cx| {
                s.flush_properties(cx);
                s.dock_layout.properties_collapsed = !s.dock_layout.properties_collapsed;
                s.save_dock(cx);
            },
            cx,
        ));
        if !properties {
            dock = dock.child(self.render_properties(window, cx));
        }
        if !properties && !layers {
            dock = dock.child(
                div()
                    .id("dock-split")
                    .h(px(5.))
                    .flex_shrink_0()
                    .cursor(CursorStyle::ResizeUpDown)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.dock_drag = Some(Resize::Height);
                            s.drag = None;
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        dock = dock.child(self.button(
            "collapse-layers",
            if narrow {
                "L"
            } else if layers {
                "▸ Layers"
            } else {
                "▾ Layers"
            },
            |s, _, cx| {
                s.dock_layout.layers_collapsed = !s.dock_layout.layers_collapsed;
                s.save_dock(cx);
            },
            cx,
        ));
        if !layers {
            dock = dock.child(self.render_layers(cx));
        }
        if !narrow {
            dock = dock.child(
                div()
                    .id("dock-width")
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(5.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.dock_drag = Some(Resize::Width);
                            s.drag = None;
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        dock
    }
}
