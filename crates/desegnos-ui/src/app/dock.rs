use super::*;

pub(super) const COLLAPSED_DOCK_WIDTH: f64 = 46.;

#[derive(Clone)]
pub(super) struct Split {
    above: String,
    below: String,
    start_y: f32,
    above_px: f32,
    below_px: f32,
    available: f32,
    total: f32,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Layout {
    pub dock_width: f64,
    #[serde(default = "default_code_width")]
    pub code_width: f64,
    pub properties_height: f64,
    pub properties_collapsed: bool,
    pub layers_collapsed: bool,
    #[serde(default)]
    pub panel_weights: BTreeMap<String, f32>,
    #[serde(default)]
    pub collapsed_panels: BTreeSet<String>,
    #[serde(skip)]
    pub split: Option<Split>,
}
fn default_code_width() -> f64 { code_drawer::DEFAULT_WIDTH }

impl Default for Layout {
    fn default() -> Self {
        Self {
            dock_width: RIGHT,
            code_width: default_code_width(),
            properties_height: 504.,
            properties_collapsed: false,
            layers_collapsed: false,
            panel_weights: BTreeMap::new(),
            collapsed_panels: BTreeSet::new(),
            split: None,
        }
    }
}
impl Layout {
    fn weight(&self, key: &str) -> f32 {
        self.panel_weights.get(key).copied().unwrap_or(match key {
            "history" => 0.8,
            "export" => 0.9,
            "properties" => 1.6,
            _ => 1.1,
        })
    }
    fn open(&self, key: &str) -> bool {
        match key {
            "properties" => !self.properties_collapsed,
            "layers" => !self.layers_collapsed,
            _ => !self.collapsed_panels.contains(key),
        }
    }
    fn set_open(&mut self, key: &str, open: bool) {
        match key {
            "properties" => self.properties_collapsed = !open,
            "layers" => self.layers_collapsed = !open,
            _ => {
                if open {
                    self.collapsed_panels.remove(key);
                } else {
                    self.collapsed_panels.insert(key.to_owned());
                }
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum Resize {
    Width,
    Code { offset: f64 },
    Panel,
}
impl AppView {
    pub(super) fn save_dock(&mut self, cx: &mut Context<Self>) {
        self.invoke(
            "set_editor_layout",
            json!({"value":self.dock_layout}),
            cx,
        );
        cx.notify();
    }
    pub(super) fn resize_dock(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(axis) = self.input_router.dock_resize_drag().map(|d| d.axis) else {
            return false;
        };
        match axis {
            Resize::Width => {
                self.dock_layout.dock_width =
                    (f64::from(window.viewport_size().width - event.position.x)).clamp(200., 600.)
            }
            Resize::Code { offset } => self.resize_code_pane(
                f64::from(window.viewport_size().width), f64::from(event.position.x), offset,
            ),
            Resize::Panel => {
                let Some(split) = self.dock_layout.split.clone() else {
                    return false;
                };
                let dy = f64::from(event.position.y) - f64::from(split.start_y);
                let pair = split.above_px + split.below_px;
                let minimum = 160f32.min(pair / 2.);
                let above = (split.above_px + dy as f32).clamp(minimum, pair - minimum);
                let below = pair - above;
                if split.total > 0. {
                    self.dock_layout.panel_weights.insert(
                        split.above.clone(),
                        above / split.available * split.total,
                    );
                    self.dock_layout.panel_weights.insert(
                        split.below.clone(),
                        below / split.available * split.total,
                    );
                }
            }
        }
        cx.notify();
        true
    }
    pub(super) fn finish_dock_resize(&mut self, cx: &mut Context<Self>) {
        if self.input_router.dock_resize_drag().is_some() {
            self.cache.remove("layer-drop");
            self.input_router.take_gesture();
            self.dock_layout.split.take();
            self.save_dock(cx);
        }
    }
    fn dock_header(
        &self,
        key: &'static str,
        name: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let open = self.dock_layout.open(key);
        let header = div()
            .h(px(crate::theme::CONTROL_LG))
            .min_h(px(crate::theme::CONTROL_LG))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_3))
            .pl(px(crate::theme::SPACE_5))
            .pr(px(crate::theme::SPACE_4))
            .border_b_1()
            .border_color(t.border_soft)
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_MD))
                    .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    .text_color(t.text)
                    .child(name),
            );
        let chevron = if open {
            icon("chevron-down", crate::theme::ICON_MD, t.muted)
        } else {
            icon("chevron-right", crate::theme::ICON_MD, t.muted)
        };
        let collapse = crate::ui::square_action_frame(
            SharedString::from(format!("dock-collapse-{key}")),
            crate::theme::CONTROL_SM,
        )
            .border_color(t.border)
            .bg(t.surface_raised)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus(move |s| s.border_color(t.accent))
            .text_color(t.muted)
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .active(move |d| d.bg(t.surface_sunken))
            .child(chevron)
            .tooltip(crate::ui::tip(format!(
                "{} {name}",
                if open { "Collapse" } else { "Expand" }
            )))
            .on_click(cx.listener(move |s, _, window, cx| {
                let win_w = f64::from(window.viewport_size().width);
                let open = s.dock_layout.open(key);
                if open && key == "properties" {
                    s.flush_properties(cx);
                }
                s.dock_layout.set_open(key, !open);
                if s.dock_auto_collapsed(win_w) && s.narrow_dock_expanded {
                    if !s.dock_layout.open("properties") && !s.dock_layout.open("layers") {
                        s.narrow_dock_expanded = false;
                    }
                    cx.notify();
                    return;
                }
                s.save_dock(cx);
            }));
        header.child(collapse)
    }
    pub(super) fn render_dock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let available = (f64::from(window.viewport_size().height) - TOP - 24.).max(160.) as f32;
        let panels = [("properties", "Properties"), ("layers", "Layers")];
        let open = panels.iter().filter_map(|&(key, _)| self.dock_layout.open(key).then_some(key)).collect::<Vec<_>>();
        let total = open.iter().map(|key| self.dock_layout.weight(key)).sum::<f32>().max(0.1);
        let space = (available
            - crate::theme::CONTROL_LG * (panels.len() - open.len()) as f32
            - 7. * open.len().saturating_sub(1) as f32)
            .max(160.);
        let heights = open.iter().map(|&key| (key, (self.dock_layout.weight(key) / total * space).max(160.)))
            .collect::<BTreeMap<_, _>>();
        if let Some(height) = heights.get("properties") {
            self.dock_layout.properties_height =
                (f64::from(*height) - f64::from(crate::theme::CONTROL_LG)).clamp(100., 800.);
        }
        let window_width = f64::from(window.viewport_size().width);
        let auto_narrow = self.dock_auto_collapsed(window_width);
        if !auto_narrow && self.narrow_dock_expanded {
            self.narrow_dock_expanded = false;
        }
        let narrow = self.dock_effectively_collapsed(window_width);
        let t = crate::theme::tokens(cx);
        let mut dock = div()
            .id("editor-dock")
            .absolute()
            .right_0()
            .top(px(TOP as f32))
            .bottom(px(24.))
            .w(px(if narrow {
                COLLAPSED_DOCK_WIDTH as f32
            } else {
                self.dock_width(window_width) as f32
            }))
            .overflow_hidden()
            .when(narrow, |d| {
                d.items_center()
                    .gap(px(crate::theme::SPACE_1))
                    .pt(px(crate::theme::SPACE_3))
            })
            .bg(t.surface)
            .border_l_1()
            .border_color(t.border_soft)
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col();
        if narrow {
            for (key, name) in panels {
                let icon_name = match key {
                    "layers" => "layers",
                    _ => "properties",
                };
                dock = dock.child(
                    div()
                        .id(SharedString::from(format!("dock-show-{key}")))
                        .w(px(32.))
                        .h(px(32.))
                        .min_h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus(move |s| s.border_color(t.accent))
                        .text_color(t.text)
                        .hover(move |d| d.bg(t.surface_muted))
                        .child(icon(icon_name, crate::theme::ICON_MD, t.text))
                        .tooltip(crate::ui::tip(name))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            if s.dock_auto_collapsed(f64::from(window.viewport_size().width)) {
                                s.narrow_dock_expanded = true;
                            }
                            if !s.dock_layout.open(key) {
                                s.dock_layout.set_open(key, true);
                                s.dock_layout.dock_width = s.dock_layout.dock_width.max(RIGHT);
                                s.save_dock(cx);
                            } else {
                                cx.notify();
                            }
                        })),
                );
            }
            return dock;
        }
        let mut body = div()
            .id("dock-panels")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let mut previous: Option<(&'static str, f32)> = None;
        for (key, name) in panels {
            if !self.dock_layout.open(key) {
                let mut collapsed = div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(self.dock_header(key, name, cx));
                if key != "layers" {
                    collapsed = collapsed.border_b_1().border_color(t.border_soft);
                }
                body = body.child(collapsed);
                continue;
            }
            let height = heights.get(key).copied().unwrap_or(160.);
            if let Some((above, above_height)) = previous {
                body = body.child(self.dock_splitter(
                    above,
                    above_height,
                    key,
                    height,
                    space,
                    total,
                    cx,
                ));
            }
            let mut section = div()
                .id(SharedString::from(format!("dock-section-{key}")))
                .h(px(height))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(self.dock_header(key, name, cx));
            if key != "layers" {
                section = section.border_b_1().border_color(t.border_soft);
            }
            let inner = (height - 32.).max(0.);
            match key {
                "properties" => {
                    section = section.child(
                        self.render_properties(window, cx)
                            .h(px(inner))
                            .flex_shrink_0(),
                    );
                }
                "layers" => {
                    section = section.child(self.render_layers(window, cx));
                }
                _ => {}
            }
            body = body.child(section);
            previous = Some((key, height));
        }
        dock.child(body).child(
            div()
                .id("dock-width")
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(6.))
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(move |d| d.bg(t.accent_hover_tint))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        let prev_layout = s.dock_layout.clone();
                        s.start_gesture(
                            MouseButton::Left,
                            super::input_router::GestureKind::DockResize(
                                super::input_router::DockResizeDrag {
                                    axis: Resize::Width,
                                    prev_layout,
                                },
                            ),
                        );
                        cx.stop_propagation();
                    }),
                ),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn dock_splitter(
        &self,
        above: &'static str,
        above_px: f32,
        below: &'static str,
        below_px: f32,
        available: f32,
        total: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        div()
            .id(SharedString::from(format!("dock-split-{above}-{below}")))
            .h(px(7.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .child(
                div()
                    .w(px(54.))
                    .h(px(3.))
                    .rounded(px(crate::theme::RADIUS_XS))
                    .bg(t.border)
                    .opacity(0.6),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    let prev_layout = s.dock_layout.clone();
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::DockResize(
                            super::input_router::DockResizeDrag {
                                axis: Resize::Panel,
                                prev_layout,
                            },
                        ),
                    );
                    s.dock_layout.split = Some(Split {
                        above: above.to_owned(),
                        below: below.to_owned(),
                        start_y: f32::from(e.position.y),
                        above_px,
                        below_px,
                        available,
                        total,
                    });
                    cx.stop_propagation();
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Layout;

    #[test]
    fn old_layouts_load_with_default_panel_preferences() {
        let layout: Layout = serde_json::from_str(
            r#"{"dockWidth":340,"propertiesHeight":400,"propertiesCollapsed":true,"layersCollapsed":false}"#,
        )
        .unwrap();
        assert!(layout.panel_weights.is_empty());
        assert!(layout.collapsed_panels.is_empty());
        assert!(layout.open("history"));
    }

    #[test]
    fn panel_weights_and_collapsed_sections_round_trip() {
        let mut layout = Layout::default();
        layout.panel_weights.insert("properties".into(), 2.2);
        layout.set_open("export", false);
        let saved = serde_json::to_string(&layout).unwrap();
        let loaded: Layout = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.weight("properties"), 2.2);
        assert!(!loaded.open("export"));
        assert!(loaded.open("history"));
    }
}
