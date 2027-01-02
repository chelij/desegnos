use std::{
    cell::Cell,
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
};

use desegnos_core::Rect;
use gpui::*;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AppView, canvas_worker};

pub(super) struct PreviewCef {
    pub(super) session: Uuid,
    pub(super) focus: FocusHandle,
    pub(super) worker: canvas_worker::Worker,
    pub(super) limits: [u32; 2],
    pub(super) viewport: [u32; 2],
    pub(super) dpr: f32,
    pub(super) dimensions: [usize; 2],
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) patches: Vec<canvas_worker::DirtyPatch>,
    pub(super) frame_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub(super) frame_pending: Rc<Cell<bool>>,
    pub(super) pressed: u32,
    pub(super) ready: bool,
    escape_pending: bool,
}

impl PreviewCef {
    pub(super) fn apply_paint(&mut self, paint: canvas_worker::Paint, window: &mut Window) {
        match paint.content {
            canvas_worker::PaintContent::Full(image) => {
                let old_image = self.image.replace(image);
                let old_patches = std::mem::take(&mut self.patches);
                self.dimensions = paint.dimensions;
                if old_image.is_some() || !old_patches.is_empty() {
                    window.on_next_frame(move |window, _| {
                        if let Some(img) = old_image {
                            let _ = window.drop_image(img);
                        }
                        for patch in old_patches {
                            let _ = window.drop_image(patch.image);
                        }
                    });
                }
            }
            canvas_worker::PaintContent::Patches(incoming) => {
                if self.image.is_some() && self.dimensions == paint.dimensions {
                    let mut retired = Vec::new();
                    for patch in incoming {
                        let [nx, ny, nw, nh] = patch.rect;
                        let mut i = 0;
                        while i < self.patches.len() {
                            let [ox, oy, ow, oh] = self.patches[i].rect;
                            if ox >= nx && oy >= ny && ox + ow <= nx + nw && oy + oh <= ny + nh {
                                retired.push(self.patches.remove(i).image);
                            } else {
                                i += 1;
                            }
                        }
                        self.patches.push(patch);
                    }
                    if !retired.is_empty() {
                        window.on_next_frame(move |window, _| {
                            for img in retired {
                                let _ = window.drop_image(img);
                            }
                        });
                    }
                } else {
                    window.on_next_frame(move |window, _| {
                        for patch in incoming {
                            let _ = window.drop_image(patch.image);
                        }
                    });
                }
            }
        }
    }

    pub(super) fn map_point(&self, pos: Point<Pixels>) -> Option<[i32; 2]> {
        let bounds = self.frame_bounds.get()?;
        let w = f64::from(bounds.size.width);
        let h = f64::from(bounds.size.height);
        if w <= 0. || h <= 0. {
            return None;
        }
        let vw = f64::from(self.viewport[0]);
        let vh = f64::from(self.viewport[1]);
        let x = ((f64::from(pos.x - bounds.origin.x) / w) * vw)
            .clamp(0., (vw - 1.).max(0.))
            .round() as i32;
        let y = ((f64::from(pos.y - bounds.origin.y) / h) * vh)
            .clamp(0., (vh - 1.).max(0.))
            .round() as i32;
        Some([x, y])
    }

    pub(super) fn send_move(&self, pos: Point<Pixels>, modifiers: Modifiers) {
        let Some([x, y]) = self.map_point(pos) else {
            return;
        };
        let mods = modifier_flags(modifiers) | self.pressed;
        self.worker.send(json!({
            "cmd": "move",
            "x": x,
            "y": y,
            "modifiers": mods,
            "leave": false,
        }));
    }

    pub(super) fn send_button(
        &mut self,
        pos: Point<Pixels>,
        button: MouseButton,
        modifiers: Modifiers,
        up: bool,
        count: usize,
    ) {
        let Some([x, y]) = self.map_point(pos) else {
            return;
        };
        let Some((name, flag)) = button_info(button) else {
            return;
        };
        if up {
            self.pressed &= !flag;
        } else {
            self.pressed |= flag;
            self.worker.send(json!({"cmd": "focus", "focused": true}));
        }
        let mods = modifier_flags(modifiers) | self.pressed;
        self.worker.send(json!({
            "cmd": "button",
            "x": x,
            "y": y,
            "button": name,
            "modifiers": mods,
            "up": up,
            "count": count.clamp(1, 3),
        }));
    }

    pub(super) fn send_wheel(
        &self,
        pos: Point<Pixels>,
        delta: ScrollDelta,
        modifiers: Modifiers,
    ) {
        let Some([x, y]) = self.map_point(pos) else {
            return;
        };
        let (dx, dy) = match delta {
            ScrollDelta::Lines(lines) => (
                (lines.x * 48.).round() as i32,
                (lines.y * 48.).round() as i32,
            ),
            ScrollDelta::Pixels(pixels) => (
                f32::from(pixels.x).round() as i32,
                f32::from(pixels.y).round() as i32,
            ),
        };
        if dx == 0 && dy == 0 {
            return;
        }
        let mods = modifier_flags(modifiers) | self.pressed;
        self.worker.send(json!({
            "cmd": "wheel",
            "x": x,
            "y": y,
            "dx": dx,
            "dy": dy,
            "modifiers": mods,
        }));
    }

    pub(super) fn send_key(&self, key: &Keystroke, up: bool, capslock: bool) {
        super::canvas_pane::send_cef_key(&self.worker, key, up, capslock);
    }

    pub(super) fn release_button_if_pressed(
        &mut self,
        pos: Point<Pixels>,
        button: MouseButton,
        modifiers: Modifiers,
    ) {
        let Some((_, flag)) = button_info(button) else {
            return;
        };
        if self.pressed & flag == 0 {
            return;
        }
        self.send_button(pos, button, modifiers, true, 1);
    }
}

pub(super) fn loopback_origin(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let port_end = rest.find('/').unwrap_or(rest.len());
    let port = &rest[..port_end];
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("http://127.0.0.1:{port}/"))
}

const MAX_PREVIEW_PIXELS: f64 = 3_700_000.0;

pub(super) fn preview_viewport(limits: [u32; 2], avail_w: f64, avail_h: f64) -> [u32; 2] {
    let vw = limits[0].max(1);
    let vh = limits[1].max(1);
    if vw < 900 {
        return [
            vw,
            desegnos_core::device_fold_height(desegnos_core::OutputType::Webpage, vw, vh),
        ];
    }
    if avail_w > 1.0 && avail_h > 1.0 {
        let aspect_h = (f64::from(vw) * (avail_h / avail_w))
            .round()
            .clamp(600.0, 1080.0) as u32;
        if vh > aspect_h {
            return [vw, aspect_h];
        }
    }
    [
        vw,
        desegnos_core::device_fold_height(desegnos_core::OutputType::Webpage, vw, vh),
    ]
}

pub(super) fn preview_dpr(
    viewport: [u32; 2],
    disp_w: f32,
    disp_h: f32,
    window_dpr: f32,
) -> f32 {
    let vw = f64::from(viewport[0].max(1));
    let vh = f64::from(viewport[1].max(1));
    let win_dpr = f64::from(window_dpr).clamp(1.0, 4.0);
    let display_scale = (f64::from(disp_w).max(1.) / vw)
        .min(f64::from(disp_h).max(1.) / vh);
    let target = (display_scale * win_dpr).clamp(0.5, win_dpr.max(display_scale * win_dpr).min(4.0));
    let budget_cap = (MAX_PREVIEW_PIXELS / (vw * vh)).sqrt();
    let dpr = target.min(budget_cap).max(0.25);
    let mut candidate = dpr as f32;
    while ((vw * f64::from(candidate)).ceil() * (vh * f64::from(candidate)).ceil())
        > MAX_PREVIEW_PIXELS
        && candidate > 0.25
    {
        candidate = (candidate - 0.05).max(0.25);
    }
    candidate
}

pub(super) async fn yield_to_event_loop() {
    let mut yielded = false;
    std::future::poll_fn(|cx| {
        if yielded {
            std::task::Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await;
}

pub(super) fn fit_preview_size(viewport: [u32; 2], avail_w: f64, avail_h: f64) -> (f32, f32) {
    let vw = f64::from(viewport[0]).max(1.);
    let vh = f64::from(viewport[1]).max(1.);
    let scale = (avail_w.max(1.) / vw).min(avail_h.max(1.) / vh);
    ((vw * scale).round().max(1.) as f32, (vh * scale).round().max(1.) as f32)
}

fn button_info(button: MouseButton) -> Option<(&'static str, u32)> {
    match button {
        MouseButton::Left => Some(("left", 1 << 4)),
        MouseButton::Middle => Some(("middle", 1 << 5)),
        MouseButton::Right => Some(("right", 1 << 6)),
        _ => None,
    }
}

fn modifier_flags(modifiers: Modifiers) -> u32 {
    let mut flags = 0;
    if modifiers.shift {
        flags |= 1 << 1;
    }
    if modifiers.control {
        flags |= 1 << 2;
    }
    if modifiers.alt {
        flags |= 1 << 3;
    }
    if modifiers.platform {
        flags |= 1 << 7;
    }
    flags
}

impl AppView {
    pub(super) fn try_open_cef_preview(
        &mut self,
        url: &str,
        token: &str,
        limits: [u32; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if std::env::var_os("DESEGNOS_PREVIEW_BACKEND").is_some_and(|v| v == "webkit") {
            return false;
        }
        let Some(binary) = canvas_worker::executable() else {
            return false;
        };
        let Some(origin) = loopback_origin(url) else {
            return false;
        };
        let dark = self
            .active_layout_in(self.canvas_project())
            .and_then(|(page, _)| page.appearance)
            .map(|value| value == desegnos_core::Appearance::Dark)
            .unwrap_or_else(|| {
                gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark
            });
        let preview_rect = self.preview_rect(window);
        let avail_w = (preview_rect.width - 24.).max(1.);
        let avail_h = (preview_rect.height - 36. - 24. - 24.).max(1.);
        let css_viewport = preview_viewport(limits, avail_w, avail_h);
        let (disp_w, disp_h) = fit_preview_size(css_viewport, avail_w, avail_h);
        let dpr = preview_dpr(css_viewport, disp_w, disp_h, window.scale_factor());
        let viewport = canvas_worker::Viewport {
            width: css_viewport[0],
            height: css_viewport[1],
            dpr,
        };
        let Ok((worker, inbox)) =
            canvas_worker::Worker::start_preview(binary, viewport, dark, true, &origin, token)
        else {
            return false;
        };
        worker.send(json!({
            "cmd": "load",
            "url": url,
        }));
        let session = Uuid::new_v4();
        let focus = cx.focus_handle();
        window.focus(&focus);
        self.preview_cef = Some(PreviewCef {
            session,
            focus,
            worker,
            limits,
            viewport: css_viewport,
            dpr,
            dimensions: viewport.pixels(),
            image: None,
            patches: Vec::new(),
            frame_bounds: Rc::new(Cell::new(None)),
            frame_pending: Rc::new(Cell::new(false)),
            pressed: 0,
            ready: false,
            escape_pending: false,
        });
        cx.spawn_in(window, async move |entity, cx| {
            while let Some((events, paint)) = inbox.next().await {
                let keep = entity
                    .update_in(cx, |app, window, cx| {
                        app.receive_preview_cef(session, events, paint, window, cx)
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                yield_to_event_loop().await;
            }
            let _ = entity.update_in(cx, |app, _, cx| {
                if app
                    .preview_cef
                    .as_ref()
                    .is_some_and(|p| p.session == session && !p.ready)
                {
                    app.fail_cef_preview("Preview did not finish loading.", cx);
                }
            });
        })
        .detach();
        true
    }

    fn receive_preview_cef(
        &mut self,
        session: Uuid,
        events: VecDeque<canvas_worker::Event>,
        paint: Option<canvas_worker::Paint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(preview) = self
            .preview_cef
            .as_mut()
            .filter(|p| p.session == session)
        else {
            return false;
        };
        let mut changed = false;
        let mut ipc_messages = Vec::new();
        let mut startup_failed = false;
        let mut close_preview = false;
        for event in events {
            match event {
                canvas_worker::Event::Ready => {}
                canvas_worker::Event::Error(message) => {
                    eprintln!("CEF preview: {message}");
                    if !preview.ready {
                        startup_failed = true;
                    }
                }
                canvas_worker::Event::Ipc(message) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&message) {
                        if value["event"] == "preview-ready" {
                            preview.ready = true;
                        }
                        if value["event"]=="preview-escape" {
                            if preview.escape_pending {
                                preview.escape_pending=false;
                                close_preview=value["consumed"]!=true;
                            }
                        } else {ipc_messages.push(value);}
                    }
                }
            }
        }
        if close_preview {
            self.dismiss_preview(cx);
            self.cache.remove("playing-preview");
            window.focus(&self.focus);
            cx.notify();
            return false;
        }
        if let Some(paint) = paint {
            preview.apply_paint(paint, window);
            changed = true;
        }
        if startup_failed {
            self.fail_cef_preview("Preview could not open.", cx);
            return false;
        }
        for value in ipc_messages {
            self.browser_message(value, cx);
        }
        if changed {
            if let Some(preview) = self
                .preview_cef
                .as_ref()
                .filter(|p| p.session == session)
                && !preview.frame_pending.replace(true)
            {
                let pending = preview.frame_pending.clone();
                window.on_next_frame(move |_, _| {
                    pending.set(false);
                });
                cx.notify();
            }
        }
        self.preview_cef
            .as_ref()
            .is_some_and(|p| p.session == session)
    }

    pub(super) fn preview_escape(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if let Some(preview)=self.preview_cef.as_mut(){
            if !preview.escape_pending{
                preview.escape_pending=true;
                preview.worker.send(json!({"cmd":"preview_escape"}));
            }
        }else{
            self.dismiss_preview(cx);
            self.cache.remove("playing-preview");
            window.focus(&self.focus);
        }
    }

    pub(super) fn preview_has_focus(&self, window: &Window) -> bool {
        self.preview_cef
            .as_ref()
            .is_some_and(|p| p.focus.is_focused(window))
    }

    pub(super) fn sync_preview_cef_size(&mut self, window: &Window) {
        let preview_rect = self.preview_rect(window);
        let avail_w = (preview_rect.width - 24.).max(1.);
        let avail_h = (preview_rect.height - 36. - 24. - 24.).max(1.);
        let scale_factor = window.scale_factor();
        let Some(p) = &mut self.preview_cef else {
            return;
        };
        let css_viewport = preview_viewport(p.limits, avail_w, avail_h);
        let (disp_w, disp_h) = fit_preview_size(css_viewport, avail_w, avail_h);
        let dpr = preview_dpr(css_viewport, disp_w, disp_h, scale_factor);
        if css_viewport != p.viewport || (dpr - p.dpr).abs() > 0.01 {
            let viewport = canvas_worker::Viewport {
                width: css_viewport[0],
                height: css_viewport[1],
                dpr,
            };
            p.viewport = css_viewport;
            p.dpr = dpr;
            p.dimensions = viewport.pixels();
            p.worker.resize(viewport);
        }
    }

    pub(super) fn close_preview_cef(&mut self) {
        if let Some(mut preview) = self.preview_cef.take() {
            if let Some(handle) = preview.worker.close() {
                self.preview_retiring.push(handle);
            }
            self.preview_retiring.retain(|h| !h.is_finished());
        }
    }

    pub(super) fn shutdown_preview_cef(&mut self) {
        self.close_preview_cef();
        for handle in self.preview_retiring.drain(..) {
            let _ = handle.join();
        }
    }

    pub(super) fn render_cef_preview_surface(
        &self,
        preview_rect: Rect,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preview = self.preview_cef.as_ref()?;
        let t = crate::theme::tokens(cx);
        let avail_w = (preview_rect.width - 24.).max(1.);
        let avail_h = (preview_rect.height - 36. - 24. - 24.).max(1.);
        let (disp_w, disp_h) = fit_preview_size(preview.viewport, avail_w, avail_h);
        let label = format!("{} × {} px", preview.viewport[0], preview.viewport[1]);
        let base_image = preview.image.clone();
        let patches = preview.patches.clone();
        let dims = preview.dimensions;
        let frame_bounds = preview.frame_bounds.clone();

        let surface = gpui::canvas(
            move |bounds, _, _| {
                frame_bounds.set(Some(bounds));
            },
            move |bounds, _, window, _| {
                let Some(image) = base_image else {
                    return;
                };
                let _ = window.paint_image(bounds, Corners::default(), image, 0, false);
                let [fw, fh] = dims;
                if fw > 0 && fh > 0 {
                    let bw = f64::from(bounds.size.width);
                    let bh = f64::from(bounds.size.height);
                    for patch in patches {
                        let [px_i, py_i, pw_i, ph_i] = patch.rect;
                        let target = Bounds::new(
                            point(
                                bounds.origin.x + px((bw * (px_i as f64 / fw as f64)) as f32),
                                bounds.origin.y + px((bh * (py_i as f64 / fh as f64)) as f32),
                            ),
                            size(
                                px((bw * (pw_i as f64 / fw as f64)).max(1.) as f32),
                                px((bh * (ph_i as f64 / fh as f64)).max(1.) as f32),
                            ),
                        );
                        let _ = window.paint_image(
                            target,
                            Corners::default(),
                            patch.image,
                            0,
                            false,
                        );
                    }
                }
            },
        )
        .size_full();

        let is_transparent_page = self
            .active_layout_in(self.canvas_project())
            .is_some_and(|(p, _)| p.background.trim().eq_ignore_ascii_case("transparent"));
        let frame_matte = if is_transparent_page {
            t.surface_raised
        } else {
            gpui::rgb(0xffffff)
        };
        let preview_focus = preview.focus.clone();
        let viewport_box = div()
            .id("cef-preview-frame")
            .track_focus(&preview_focus)
            .w(px(disp_w))
            .h(px(disp_h))
            .flex_none()
            .border_1()
            .border_color(t.border)
            .bg(frame_matte)
            .overflow_hidden()
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                let mods = e.keystroke.modifiers;
                if e.keystroke.key.eq_ignore_ascii_case("escape")
                    && !mods.control
                    && !mods.alt
                    && !mods.platform
                {
                    s.preview_escape(window,cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if let Some(p) = &s.preview_cef {
                    p.send_key(&e.keystroke, false, window.capslock().on);
                }
                cx.stop_propagation();
            }))
            .on_key_up(cx.listener(|s, e: &KeyUpEvent, window, cx| {
                if let Some(p) = &s.preview_cef {
                    p.send_key(&e.keystroke, true, window.capslock().on);
                }
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, _| {
                if let Some(p) = &s.preview_cef {
                    p.send_move(e.position, e.modifiers);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    if let Some(p) = &mut s.preview_cef {
                        window.focus(&p.focus);
                        p.send_button(e.position, MouseButton::Left, e.modifiers, false, e.click_count);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if let Some(p) = &mut s.preview_cef {
                        p.send_button(e.position, MouseButton::Left, e.modifiers, true, e.click_count);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, e: &MouseUpEvent, _, _| {
                    if let Some(p) = &mut s.preview_cef {
                        p.release_button_if_pressed(e.position, MouseButton::Left, e.modifiers);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    if let Some(p) = &mut s.preview_cef {
                        window.focus(&p.focus);
                        p.send_button(e.position, MouseButton::Right, e.modifiers, false, e.click_count);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|s, e: &MouseUpEvent, _, cx| {
                    if let Some(p) = &mut s.preview_cef {
                        p.send_button(e.position, MouseButton::Right, e.modifiers, true, e.click_count);
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|s, e: &MouseUpEvent, _, _| {
                    if let Some(p) = &mut s.preview_cef {
                        p.release_button_if_pressed(e.position, MouseButton::Right, e.modifiers);
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                if let Some(p) = &s.preview_cef {
                    p.send_wheel(e.position, e.delta, e.modifiers);
                }
                cx.stop_propagation();
            }))
            .child(surface);

        let group = div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(t.muted)
                    .child(label),
            )
            .child(viewport_box);

        Some(
            div()
                .absolute()
                .inset_0()
                .bg(t.surface_sunken)
                .p(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(group)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fit_preview_size, loopback_origin, preview_dpr, preview_viewport,
    };

    #[test]
    fn loopback_origin_accepts_only_local_http_ports() {
        assert_eq!(
            loopback_origin("http://127.0.0.1:43210/index.html").as_deref(),
            Some("http://127.0.0.1:43210/")
        );
        assert_eq!(loopback_origin("https://example.com/"), None);
        assert_eq!(loopback_origin("http://127.0.0.1/index.html"), None);
    }

    #[test]
    fn fit_preview_size_scales_to_fill_canvas_preserving_aspect_ratio() {
        assert_eq!(fit_preview_size([620, 440], 1000., 700.), (986., 700.));
        assert_eq!(fit_preview_size([1440, 900], 720., 600.), (720., 450.));
        assert_eq!(fit_preview_size([1440, 900], 1440., 450.), (720., 450.));
    }

    #[test]
    fn preview_viewport_keeps_tall_desktop_pages_full_width_and_scrollable() {
        assert_eq!(preview_viewport([1440, 1800], 1200., 750.), [1440, 900]);
        assert_eq!(preview_viewport([1440, 900], 1200., 750.), [1440, 900]);
        assert_eq!(preview_viewport([620, 440], 1200., 750.), [620, 440]);
        assert_eq!(preview_viewport([390, 844], 1200., 750.), [390, 844]);
        // DES-389: Tall Phone & Tablet pages use device fold viewports rather than shrunk full-strip viewports.
        let phone_vp = preview_viewport([390, 3500], 1200., 800.);
        assert_eq!(phone_vp, [390, 844]);
        assert_eq!(preview_viewport([768, 3500], 1200., 800.), [768, 1024]);
        let (disp_w, disp_h) = fit_preview_size(phone_vp, 1200., 800.);
        let phone_dpr = preview_dpr(phone_vp, disp_w, disp_h, 2.0);
        assert!(
            phone_dpr >= 1.5,
            "390x844 phone fold preview on 2x HiDPI must stay crisp (>=1.5 DPR), got {phone_dpr}"
        );
    }

    #[test]
    fn preview_dpr_respects_pixel_budget_for_tall_hidpi_pages() {
        let dpr = preview_dpr([1440, 1800], 720., 900., 2.0);
        let pixels = ((1440.0 * f64::from(dpr)).ceil() * (1800.0 * f64::from(dpr)).ceil()) as usize;
        assert!(pixels <= 3_700_000, "pixels {pixels} exceeded budget at dpr {dpr}");
        assert!((dpr - 1.0).abs() < 0.01, "expected ~1.0 dpr for 0.5x display at 2x window, got {dpr}");

        let unscaled = preview_dpr([1440, 1800], 1440., 1800., 2.0);
        let unscaled_pixels =
            ((1440.0 * f64::from(unscaled)).ceil() * (1800.0 * f64::from(unscaled)).ceil()) as usize;
        assert!(
            unscaled_pixels <= 3_700_000,
            "unscaled 2x tall page must still fit budget, got {unscaled_pixels} at dpr {unscaled}"
        );
    }
}
