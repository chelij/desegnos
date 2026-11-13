use super::*;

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
    pub properties_height: f64,
    pub properties_collapsed: bool,
    pub layers_collapsed: bool,
    /// Relative heights of the dock sections, by panel key.
    #[serde(default)]
    pub panel_weights: BTreeMap<String, f32>,
    /// History and Export sections the editor collapsed; both open by default.
    #[serde(default)]
    pub collapsed_panels: BTreeSet<String>,
    #[serde(skip)]
    pub split: Option<Split>,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            dock_width: RIGHT,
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
    Panel,
}
impl AppView {
    fn save_dock(&mut self, cx: &mut Context<Self>) {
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
        let Some(axis) = self.dock_drag else {
            return false;
        };
        match axis {
            Resize::Width => {
                self.dock_layout.dock_width =
                    (f64::from(window.viewport_size().width - event.position.x)).clamp(200., 600.)
            }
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
        self.cache.remove("layer-drop");
        if self.dock_drag.take().is_some() {
            self.dock_layout.split.take();
            self.save_dock(cx);
        }
    }
    /// The dock sections in order: History, Export, then the always-present Properties and Layers.
    fn dock_panels(&self) -> Vec<(&'static str, &'static str, bool)> {
        let mut panels = vec![];
        if self.panel == Some("history") {
            panels.push(("history", "History", true));
        }
        if self.panel == Some("export") {
            panels.push(("export", "Export", true));
        }
        panels.push(("properties", "Properties", false));
        panels.push(("layers", "Layers", false));
        panels
    }
    fn dock_header(
        &self,
        key: &'static str,
        name: &'static str,
        closable: bool,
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
        let collapse = div()
            .id(SharedString::from(format!("dock-collapse-{key}")))
            .w(px(crate::theme::CONTROL_SM))
            .h(px(crate::theme::CONTROL_SM))
            .min_h(px(crate::theme::CONTROL_SM))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .cursor_pointer()
            .text_color(t.muted)
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .active(move |d| d.bg(t.surface_sunken))
            .child(chevron)
            .tooltip(crate::ui::tip(format!(
                "{} {name}",
                if open { "Collapse" } else { "Expand" }
            )))
            .on_click(cx.listener(move |s, _, _, cx| {
                let open = s.dock_layout.open(key);
                if open && key == "properties" {
                    s.flush_properties(cx);
                }
                s.dock_layout.set_open(key, !open);
                s.save_dock(cx);
            }));
        let mut actions = div().flex().items_center().gap(px(crate::theme::SPACE_1)).child(collapse);
        if closable {
            actions = actions.child(
                crate::ui::dock_icon_button(
                    SharedString::from(format!("dock-close-{key}")),
                    "close",
                    cx,
                )
                .tooltip(crate::ui::tip(format!("Close {name}")))
                .on_click(cx.listener(move |s, _, _, cx| {
                    // Closing hides the section; it must not also collapse it, or the next
                    // open would show only its header.
                    if s.panel == Some(key) {
                        s.panel = None;
                    }
                    cx.notify();
                })),
            );
        }
        header.child(actions)
    }
    pub(super) fn render_dock(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let available = (f64::from(window.viewport_size().height) - TOP - 24.).max(160.) as f32;
        // A new selection opens Properties, the panel that describes it.
        let selection = format!(
            "{:?}|{:?}|{:?}|{:?}|{}",
            self.selected,
            self.boundary,
            self.reference,
            self.pointer,
            self.selected_items.len()
        );
        let changed = self.cache.get("dock-selection").map(Value::as_str) != Some(Some(&selection));
        if changed {
            self.cache.insert("dock-selection".into(), json!(selection));
            let picked = self.selected.is_some()
                || self.boundary.is_some()
                || self.reference.is_some()
                || self.pointer.is_some()
                || !self.selected_items.is_empty();
            if picked {
                self.dock_layout.properties_collapsed = false;
            }
        }
        // History and Export cannot sit beside a collapsed dock: both panels stay in view.
        if matches!(self.panel, Some("history" | "export"))
            && self.dock_layout.properties_collapsed
            && self.dock_layout.layers_collapsed
        {
            self.dock_layout.layers_collapsed = false;
        }
        let panels = self.dock_panels();
        let open = panels
            .iter()
            .filter(|(key, _, _)| self.dock_layout.open(key))
            .map(|(key, _, _)| *key)
            .collect::<Vec<_>>();
        // Export hugs its content in the web editor; a fixed height with its own scroll keeps
        // the Properties and Layers sections predictable around it.
        let export_height = 300f32;
        let export_open = open.contains(&"export");
        let weighted = open
            .iter()
            .filter(|key| **key != "export")
            .collect::<Vec<_>>();
        let total = weighted
            .iter()
            .map(|key| self.dock_layout.weight(key))
            .sum::<f32>()
            .max(0.1);
        // Collapsed headers and the splitters keep their space, so the open sections share what
        // remains and every header stays reachable without scrolling the dock.
        let space = (available
            - crate::theme::CONTROL_LG * (panels.len() - open.len()) as f32
            - 7. * open.len().saturating_sub(1) as f32)
            .max(160.);
        let shared = (space - if export_open { export_height } else { 0. }).max(160.);
        let mut heights = weighted
            .iter()
            .map(|key| (**key, (self.dock_layout.weight(key) / total * shared).max(160.)))
            .collect::<BTreeMap<_, _>>();
        if export_open {
            heights.insert("export", export_height);
        }
        if let Some(height) = heights.get("properties") {
            self.dock_layout.properties_height =
                (f64::from(*height) - f64::from(crate::theme::CONTROL_LG)).clamp(100., 800.);
        }
        let narrow = open.is_empty();
        let t = crate::theme::tokens(cx);
        let mut dock = div()
            .id("editor-dock")
            .absolute()
            .right_0()
            .top(px(TOP as f32))
            .bottom(px(24.))
            .w(px(if narrow {
                46.
            } else {
                self.dock_width() as f32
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
            .flex()
            .flex_col();
        if narrow {
            // The rail mirrors the web dock: one icon per section the editor actually has, so
            // History and Export only appear while they are open in the dock.
            for (key, name, _) in panels {
                let icon_name = match key {
                    "history" => "history",
                    "export" => "external",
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
                        .cursor_pointer()
                        .text_color(t.text)
                        .hover(move |d| d.bg(t.surface_muted))
                        .child(icon(icon_name, crate::theme::ICON_MD, t.text))
                        .tooltip(crate::ui::tip(name))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.dock_layout.set_open(key, true);
                            s.dock_layout.dock_width = s.dock_layout.dock_width.max(RIGHT);
                            s.save_dock(cx);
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
        for (key, name, closable) in panels {
            if !self.dock_layout.open(key) {
                let mut collapsed = div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(self.dock_header(key, name, closable, cx));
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
                .child(self.dock_header(key, name, closable, cx));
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
                "history" => {
                    let body = div()
                        .id("history-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(crate::theme::SPACE_5))
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_4));
                    section = section.child(self.history_panel(body, window, cx));
                }
                "export" => {
                    let body = div()
                        .id("export-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(crate::theme::SPACE_5))
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_2));
                    section = section.child(self.export_panel(body, window, cx));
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
                .hover(move |d| d.bg(t.accent_mix_45))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.dock_drag = Some(Resize::Width);
                        s.drag = None;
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
                    s.dock_drag = Some(Resize::Panel);
                    s.drag = None;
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
