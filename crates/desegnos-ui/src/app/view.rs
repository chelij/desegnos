use super::*;

impl AppView {
    pub(super) fn zoom_step(&mut self, action: &str, window: &Window) {
        const LEVELS: [f64; 10] = [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.];
        let before = self.camera[2];
        let after = match action {
            "zoomIn" => LEVELS
                .into_iter()
                .find(|z| *z > before + 0.0001)
                .unwrap_or(4.),
            "zoomOut" => LEVELS
                .into_iter()
                .rev()
                .find(|z| *z < before - 0.0001)
                .unwrap_or(0.1),
            _ => 1.,
        };
        let x = (f64::from(window.viewport_size().width) - self.right_inset() + LEFT) / 2.;
        let y = (f64::from(window.viewport_size().height) + TOP - 24.) / 2.;
        self.camera[0] = x - (x - self.camera[0]) * after / before;
        self.camera[1] = y - (y - self.camera[1]) * after / before;
        self.camera[2] = after;
    }
    pub(super) fn right_inset(&self) -> f64 {
        if self.panels_hidden {
            0.
        } else if self.dock_layout.properties_collapsed && self.dock_layout.layers_collapsed {
            36.
        } else {
            self.dock_layout.dock_width
        }
    }
    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "space" => self.hold_pan = false,
            "z" => self.hold_zoom = false,
            _ => {}
        }
        cx.notify();
    }
    pub(super) fn save_view(&mut self, key: &str, cx: &mut Context<Self>) {
        let slot = key.parse::<usize>().ok().filter(|i| (1..=9).contains(i));
        let name = slot.map(|i| format!("View {i}")).unwrap_or_else(|| {
            let index = (1..)
                .find(|i| {
                    !self
                        .session
                        .project()
                        .views
                        .iter()
                        .any(|v| v.name == format!("View {i}"))
                })
                .expect("an unused view name");
            format!("View {index}")
        });
        let [screen_x, screen_y, zoom] = self.camera;
        let (x, y) = (screen_x - LEFT, screen_y - TOP);
        if let Some(view) = self.session.project().views.iter().find(|v| v.name == name) {
            self.execute(
                Command::UpdateNamedView {
                    view_id: view.id,
                    name: None,
                    x: Some(x),
                    y: Some(y),
                    zoom: Some(zoom),
                },
                cx,
            );
        } else {
            self.execute(Command::AddNamedView { name, x, y, zoom }, cx);
        }
    }
    pub(super) fn go_to_view(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(slot) = key.parse::<usize>().ok().filter(|i| (1..=9).contains(i)) else {
            self.show_panel("views", cx);
            return;
        };
        if let Some(view) = self
            .session
            .project()
            .views
            .iter()
            .find(|v| v.name == format!("View {slot}"))
        {
            self.camera = [view.x + LEFT, view.y + TOP, view.zoom];
            cx.notify();
        }
    }
    pub(super) fn views_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        for view in self.session.project().views.clone() {
            let id = view.id;
            content = content
                .child(self.fields.input(
                    &format!("view-name-{id}"),
                    "Name",
                    view.name,
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child(self.button(
                    &format!("view-go-{id}"),
                    "Go to view",
                    move |s, _, cx| {
                        s.camera = [view.x + LEFT, view.y + TOP, view.zoom];
                        s.panel = None;
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("view-rename-{id}"),
                    "Rename",
                    move |s, _, cx| {
                        let name = s.fields.value(&format!("view-name-{id}"), cx);
                        s.execute(
                            Command::UpdateNamedView {
                                view_id: id,
                                name: Some(name),
                                x: None,
                                y: None,
                                zoom: None,
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("view-remove-{id}"),
                    "Delete",
                    move |s, _, cx| s.execute(Command::RemoveNamedView { view_id: id }, cx),
                    cx,
                ));
        }
        content.child(self.button(
            "save-current-view",
            "Save current view",
            |s, _, cx| s.save_view("", cx),
            cx,
        ))
    }
    pub(super) fn render_minimap(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let boundaries = self
            .session
            .project()
            .pages
            .iter()
            .flat_map(|p| p.sizes.iter())
            .collect::<Vec<_>>();
        let x = boundaries.iter().map(|s| s.x).fold(0., f64::min);
        let y = boundaries.iter().map(|s| s.y).fold(0., f64::min);
        let width = boundaries
            .iter()
            .map(|s| s.x + s.width as f64)
            .fold(1., f64::max)
            - x;
        let height = boundaries
            .iter()
            .map(|s| s.y + s.height as f64)
            .fold(1., f64::max)
            - y;
        let scale = (160. / width).min(100. / height);
        let left = f64::from(window.viewport_size().width) - self.right_inset() - 184.;
        let top = f64::from(window.viewport_size().height) - 148.;
        let mut map = div()
            .id("minimap")
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .w(px(176.))
            .h(px(116.))
            .p_2()
            .bg(chrome_color(0xffffff, cx))
            .border_1()
            .border_color(chrome_color(0xd4d4d4, cx));
        for s in boundaries {
            map = map.child(
                div()
                    .absolute()
                    .left(px((8. + (s.x - x) * scale) as f32))
                    .top(px((8. + (s.y - y) * scale) as f32))
                    .w(px((s.width as f64 * scale).max(1.) as f32))
                    .h(px((s.height as f64 * scale).max(1.) as f32))
                    .bg(chrome_color(0xe0e0e0, cx))
                    .border_1()
                    .border_color(chrome_color(0x999999, cx)),
            );
        }
        map.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                let world_x = x + (f64::from(e.position.x) - left - 8.) / scale;
                let world_y = y + (f64::from(e.position.y) - top - 8.) / scale;
                s.camera[0] = (f64::from(w.viewport_size().width) - s.right_inset() + LEFT) / 2.
                    - world_x * s.camera[2];
                s.camera[1] =
                    (f64::from(w.viewport_size().height) + TOP - 24.) / 2. - world_y * s.camera[2];
                cx.stop_propagation();
                cx.notify();
            }),
        )
    }
}
