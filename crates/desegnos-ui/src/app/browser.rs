#[cfg(target_os = "linux")]
use gtk::prelude::{GtkWindowExt, WidgetExt, WidgetExtManual};
use serde_json::Value;
#[cfg(target_os = "linux")]
use serde_json::json;
#[cfg(target_os = "linux")]
use std::cell::Cell;
use std::{cell::RefCell, rc::Rc};

pub(super) struct BrowserView {
    web: Option<wry::WebView>,
    host: Host,
    #[cfg(target_os = "linux")]
    visible: Cell<bool>,
    #[cfg(target_os = "linux")]
    requested_size: Cell<Option<(i32, i32)>>,
    #[cfg(target_os = "linux")]
    shape: RefCell<Option<(x11rb::rust_connection::RustConnection, u32, i32)>>,
}

enum Host {
    Embedded,
    #[cfg(target_os = "linux")]
    Preview {
        window: gtk::Window,
        closing: Rc<Cell<bool>>,
    },
    #[cfg(target_os = "linux")]
    Background {
        _container: gtk::Box,
    },
}

impl BrowserView {
    pub(super) fn build_embedded(
        window: &gpui::Window,
        builder: wry::WebViewBuilder<'_>,
    ) -> wry::Result<Self> {
        builder.build_as_child(window).map(Self::embedded)
    }

    fn embedded(web: wry::WebView) -> Self {
        Self {
            web: Some(web),
            host: Host::Embedded,
            #[cfg(target_os = "linux")]
            visible: Cell::new(true),
            #[cfg(target_os = "linux")]
            requested_size: Cell::new(None),
            #[cfg(target_os = "linux")]
            shape: RefCell::new(None),
        }
    }

    fn web(&self) -> &wry::WebView {
        self.web
            .as_ref()
            .expect("the webview is released only on drop")
    }

    pub(super) fn set_bounds(&self, bounds: wry::Rect) -> wry::Result<()> {
        match &self.host {
            Host::Embedded => self.web().set_bounds(bounds),
            #[cfg(target_os = "linux")]
            Host::Background { .. } => Ok(()),
            #[cfg(target_os = "linux")]
            Host::Preview { window, .. } => {
                let size = bounds.size.to_logical::<i32>(1.0);
                let target = (size.width.max(100), size.height.max(100));
                if self.requested_size.get().is_none() {
                    self.requested_size.set(Some(target));
                    window.resize(target.0, target.1);
                }
                Ok(())
            }
        }
    }

    pub(super) fn detached(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            matches!(&self.host, Host::Preview { .. })
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub(super) fn set_visible(&self, visible: bool) -> wry::Result<()> {
        match &self.host {
            Host::Embedded => self.web().set_visible(visible),
            #[cfg(target_os = "linux")]
            Host::Background { .. } => Ok(()),
            #[cfg(target_os = "linux")]
            Host::Preview { window, .. } => {
                if self.visible.get() == visible {
                    return Ok(());
                }
                self.visible.set(visible);
                self.web().set_visible(visible)?;
                if visible {
                    window.show_all();
                } else {
                    window.hide();
                }
                Ok(())
            }
        }
    }
}

impl Drop for BrowserView {
    fn drop(&mut self) {
        self.web.take();
        #[cfg(target_os = "linux")]
        match &self.host {
            Host::Embedded => {}
            Host::Preview { window, closing } => {
                closing.set(true);
                window.close();
            }
            Host::Background { .. } => {}
        }
    }
}

#[cfg(target_os = "linux")]
enum GtkHost {
    Preview {
        window: gtk::Window,
        container: gtk::Box,
        closing: Rc<Cell<bool>>,
    },
    Background {
        container: gtk::Box,
    },
}

#[cfg(target_os = "linux")]
impl GtkHost {
    fn preview(messages: Rc<RefCell<Vec<Value>>>, token: String) -> Self {
        use gtk::prelude::*;
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_title("Desegnos Preview");
        window.set_resizable(true);
        window.set_default_size(960, 720);
        let close_messages = messages.clone();
        let close_token = token.clone();
        let closing = Rc::new(Cell::new(false));
        let close_closing = closing.clone();
        window.connect_delete_event(move |_, _| {
            if close_closing.get() {
                return gtk::glib::Propagation::Proceed;
            }
            close_messages.borrow_mut().push(json!({
                "event": "preview-escape",
                "token": close_token.clone(),
            }));
            gtk::glib::Propagation::Stop
        });
        window.connect_key_press_event(move |_, event| {
            if event.keyval() == gtk::gdk::keys::constants::Escape {
                messages.borrow_mut().push(json!({
                    "event": "preview-escape",
                    "token": token.clone(),
                }));
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.add(&container);
        Self::Preview {
            window,
            container,
            closing,
        }
    }

    fn background() -> Self {
        Self::Background {
            container: gtk::Box::new(gtk::Orientation::Vertical, 0),
        }
    }

    fn container(&self) -> &gtk::Box {
        match self {
            Self::Preview { container, .. } | Self::Background { container, .. } => container,
        }
    }

    fn realize(&self) {
        use gtk::prelude::*;
        match self {
            Self::Preview { window, .. } => window.realize(),
            Self::Background { .. } => {}
        }
    }

    fn destroy(&self) {
        match self {
            Self::Preview {
                window, closing, ..
            } => {
                closing.set(true);
                window.realize();
                window.close();
            }
            Self::Background { .. } => {}
        }
    }
}

pub(super) struct BrowserHost {
    #[cfg(target_os = "linux")]
    gtk: Option<GtkHost>,
}

impl BrowserHost {
    pub(super) fn preview(messages: Rc<RefCell<Vec<Value>>>, token: String) -> Self {
        #[cfg(target_os = "linux")]
        {
            if gdk_wayland() {
                return Self {
                    gtk: Some(GtkHost::preview(messages, token)),
                };
            }
            let _ = (messages, token);
            Self { gtk: None }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (messages, token);
            Self {}
        }
    }

    pub(super) fn background() -> Self {
        #[cfg(target_os = "linux")]
        {
            if gdk_wayland() {
                return Self {
                    gtk: Some(GtkHost::background()),
                };
            }
            Self { gtk: None }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {}
        }
    }

    pub(super) fn is_gtk(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.gtk.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    pub(super) fn build<'a>(
        &'a self,
        builder: wry::WebViewBuilder<'a>,
    ) -> wry::Result<BrowserView> {
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            let host = self.gtk.as_ref().expect("checked with is_gtk");
            let web = match builder.build_gtk(host.container()) {
                Ok(web) => web,
                Err(error) => {
                    host.destroy();
                    return Err(error);
                }
            };
            host.realize();
            let host = match host {
                GtkHost::Preview {
                    window, closing, ..
                } => Host::Preview {
                    window: window.clone(),
                    closing: closing.clone(),
                },
                GtkHost::Background { container } => Host::Background {
                    _container: container.clone(),
                },
            };
            Ok(BrowserView {
                web: Some(web),
                host,
                visible: Cell::new(false),
                requested_size: Cell::new(None),
                shape: RefCell::new(None),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (self, builder);
            Err(wry::Error::UnsupportedWindowHandle)
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn sync_gtk_color_scheme(dark: bool) {
    use gtk::prelude::GtkSettingsExt;
    if let Some(settings) = gtk::Settings::default()
        && settings.is_gtk_application_prefer_dark_theme() != dark
    {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}

#[cfg(target_os = "linux")]
fn smooth_canvas_scroll((x, y): (f64, f64)) -> Option<(f64, f64)> {
    // XI2 valuators can deliver a large accumulated delta when the pointer
    // crosses between the editor and the embedded window. Keep smooth input
    // fractional, but don't let a single report fling the canvas.
    (x.is_finite() && y.is_finite() && (x != 0. || y != 0.))
        .then(|| (x.clamp(-4., 4.), y.clamp(-4., 4.)))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn gtk_smooth_scroll_rejects_invalid_values_and_bounds_spikes() {
    assert_eq!(smooth_canvas_scroll((0.25, -0.75)), Some((0.25, -0.75)));
    assert_eq!(smooth_canvas_scroll((20., -21.)), Some((4., -4.)));
    assert_eq!(smooth_canvas_scroll((f64::NAN, 1.)), None);
    assert_eq!(smooth_canvas_scroll((0., f64::INFINITY)), None);
    assert_eq!(smooth_canvas_scroll((0., 0.)), None);
}

#[cfg(target_os = "linux")]
fn gdk_wayland() -> bool {
    gtk::gdk::Display::default()
        .is_some_and(|display| gtk::glib::ObjectExt::type_(&display).name() == "GdkWaylandDisplay")
}

#[cfg(target_os = "linux")]
pub(super) fn supports_embedded(window: &gpui::Window) -> bool {
    use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    !gdk_wayland()
        && HasWindowHandle::window_handle(window)
            .is_ok_and(|handle| matches!(handle.as_raw(), RawWindowHandle::Xlib(_)))
}

#[cfg(target_os = "linux")]
#[derive(PartialEq, Eq)]
pub(super) struct CanvasCutout {
    pub(super) position: [i32; 2],
    pub(super) clip: [i32; 4],
    pub(super) rects: Vec<[i32; 4]>,
    pub(super) native_input: bool,
}

#[cfg(target_os = "linux")]
impl BrowserView {
    pub(super) fn evaluate(&self, script: &str) -> wry::Result<()> {
        self.web().evaluate_script(script)
    }

    #[cfg(test)]
    pub(super) fn screen_origin(&self) -> Option<(i32, i32)> {
        use wry::WebViewExtUnix;
        let (_, x, y) = self.web().webview().toplevel()?.window()?.origin();
        Some((x, y))
    }

    pub(super) fn gtk_scale_factor(&self) -> i32 {
        use wry::WebViewExtUnix;
        self.web().webview().scale_factor().max(1)
    }

    pub(super) fn ensure_opaque_backing(&self, dark: bool) {
        use gtk::prelude::CastNone;
        use wry::WebViewExtUnix;
        sync_gtk_color_scheme(dark);
        let webview = self.web().webview();
        webview.set_app_paintable(false);
        if let Some(window) = webview.toplevel().and_downcast::<gtk::Window>() {
            window.set_app_paintable(false);
            window.set_opacity(1.0);
        }
    }

    pub(super) fn default_gtk_scale_factor() -> i32 {
        use gtk::prelude::MonitorExt;
        gtk::gdk::Display::default()
            .and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)))
            .map_or(1, |m| m.scale_factor().max(1))
    }

    pub(super) fn set_canvas_cutout(&self, cutout: Option<&CanvasCutout>, previous: Option<&CanvasCutout>) -> anyhow::Result<()> {
        use gtk::cairo::{RectangleInt, Region};
        use gtk::prelude::Cast;
        use wry::WebViewExtUnix;
        use x11rb::protocol::{
            shape::{ConnectionExt, SK, SO},
            xproto::{ClipOrdering, ConfigureWindowAux, ConnectionExt as _, Rectangle},
        };

        let mut shape = self.shape.borrow_mut();
        if shape.is_none() {
            let window = self.web().webview()
                .toplevel()
                .and_then(|widget| widget.window())
                .ok_or_else(|| anyhow::anyhow!("The canvas has no X11 window"))?;
            let xid = window.downcast_ref::<gdkx11::X11Window>()
                .ok_or_else(|| anyhow::anyhow!("The canvas has no X11 window"))?
                .xid().try_into()?;
            let (connection, _) = x11rb::connect(Some(window.display().name().as_str()))?;
            *shape = Some((connection, xid, window.scale_factor().max(1)));
        }
        let (connection, window, scale) = shape.as_ref().expect("initialized X11 canvas shape");
        let native_input_changed = cutout.is_some_and(|mask| mask.native_input)
            != previous.is_some_and(|mask| mask.native_input);
        if native_input_changed {
            if cutout.is_some_and(|mask| mask.native_input) {
                connection.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, *window, 0, 0, &[])?.check()?;
            } else {
                connection.shape_mask(SO::SET, SK::INPUT, *window, 0, 0, x11rb::NONE)?.check()?;
            }
        }
        let Some(CanvasCutout { position, clip: [x, y, w, h], rects, .. }) = cutout else {
            connection
                .shape_mask(SO::SET, SK::BOUNDING, *window, 0, 0, x11rb::NONE)?
                .check()?;
            return Ok(());
        };
        // Moving the native window carries its presented pixels and hit surface together.
        // Queue the shape and position on the same connection before checking the replies.
        let shape = if previous.is_none_or(|old| old.clip != [*x, *y, *w, *h] || old.rects != *rects) {
            let region = Region::create_rectangle(&RectangleInt::new(*x, *y, *w, *h));
            for &[x, y, width, height] in rects {
                region.subtract_rectangle(&RectangleInt::new(x, y, width, height))?;
            }
            let rectangles = (0..region.num_rectangles())
                .map(|index| {
                    let rect = region.rectangle(index);
                    Ok(Rectangle {
                        x: (rect.x() * scale).try_into()?,
                        y: (rect.y() * scale).try_into()?,
                        width: (rect.width() * scale).try_into()?,
                        height: (rect.height() * scale).try_into()?,
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            Some(connection.shape_rectangles(
                SO::SET, SK::BOUNDING, ClipOrdering::UNSORTED, *window, 0, 0, &rectangles,
            )?)
        } else {
            None
        };
        let movement = if previous.is_none_or(|old| old.position != *position) {
            let [x, y] = position;
            let geometry = ConfigureWindowAux::new().x(x * scale).y(y * scale);
            Some(connection.configure_window(*window, &geometry)?)
        } else {
            None
        };
        if let Some(shape) = shape {
            shape.check()?;
        }
        if let Some(movement) = movement {
            movement.check()?;
        }
        Ok(())
    }

    pub(super) fn connect_canvas_input(
        &self,
        position: Rc<Cell<(f64, f64, f64)>>,
        input: Rc<RefCell<Vec<gpui::PlatformInput>>>,
        context_menu_open: Rc<Cell<bool>>,
        wake: Rc<super::WakeSignal>,
    ) {
        use gpui::*;
        use gtk::gdk::{
            EventButton, EventMask, EventMotion, EventScroll, EventType, ModifierType,
            ScrollDirection,
        };
        use gtk::glib::{Propagation, object::CastNone};
        use wry::WebViewExtUnix;

        fn modifiers(state: ModifierType) -> Modifiers {
            Modifiers {
                control: state.contains(ModifierType::CONTROL_MASK),
                shift: state.contains(ModifierType::SHIFT_MASK),
                alt: state.contains(ModifierType::MOD1_MASK),
                platform: state.contains(ModifierType::SUPER_MASK),
                ..Default::default()
            }
        }

        let widget = self.web().webview();
        widget.set_can_focus(false);
        if let Some(window) = widget.toplevel().and_downcast::<gtk::Window>() {
            window.set_accept_focus(false);
            window.set_focus_on_map(false);
            // X11 can deliver keys to the child under the pointer while the editor has focus.
            let press_input = input.clone();
            let press_wake = wake.clone();
            window.connect_key_press_event(move |_, event| {
                use gtk::gdk::keys::constants::{
                    BackSpace as BACKSPACE, Delete as DELETE, Down as DOWN, Left as LEFT,
                    Escape as ESCAPE, ISO_Left_Tab as LEFT_TAB, KP_Enter as KEYPAD_ENTER,
                    Return as ENTER, Right as RIGHT, Tab as TAB, Up as UP, c as C_KEY,
                    q as Q_KEY, s as S_KEY, space as SPACE, v as V_KEY, z,
                };
                let modifiers = modifiers(event.state());
                let shortcut = !modifiers.alt && (modifiers.control || modifiers.platform);
                let key = match event.keyval().to_lower() {
                    LEFT => "left",
                    RIGHT => "right",
                    UP => "up",
                    DOWN => "down",
                    DELETE => "delete",
                    BACKSPACE => "backspace",
                    ESCAPE => "escape",
                    ENTER | KEYPAD_ENTER if context_menu_open.get() => "enter",
                    TAB | LEFT_TAB if context_menu_open.get() => "tab",
                    Q_KEY if modifiers == Modifiers::default() => "q",
                    SPACE if modifiers == Modifiers::default() => "space",
                    C_KEY if shortcut && !modifiers.shift => "c",
                    S_KEY if shortcut => "s",
                    V_KEY if shortcut => "v",
                    key if key == z
                        && !modifiers.alt
                        && (!modifiers.shift || modifiers.control || modifiers.platform) =>
                    {
                        "z"
                    }
                    _ => return Propagation::Proceed,
                };
                press_input.borrow_mut().push(PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers,
                        key: key.into(),
                        key_char: None,
                    },
                    is_held: false,
                }));
                press_wake.signal();
                Propagation::Stop
            });
            let release_input = input.clone();
            let release_wake = wake.clone();
            window.connect_key_release_event(move |_, event| {
                use gtk::gdk::keys::constants::{space as SPACE, z as Z};
                let key = match event.keyval().to_lower() {
                    Z => "z",
                    SPACE => "space",
                    _ => return Propagation::Proceed,
                };
                release_input.borrow_mut().push(PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: Keystroke {
                        modifiers: modifiers(event.state()),
                        key: key.into(),
                        key_char: None,
                    },
                }));
                release_wake.signal();
                Propagation::Stop
            });
        }
        widget.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );
        // Child-relative motion changes as the WebView moves with the camera.
        // Anchor a drag to the X11 root coordinates of its press.
        let drag_anchor = Cell::new(None::<((f64, f64), Point<Pixels>, f64)>);
        widget.connect_event(move |_, event| {
            let (left, top, scale) = position.get();
            let inv = if scale > 0. { 1. / scale } else { 1. };
            let position_in_editor = |(x, y): (f64, f64)| {
                point(
                    px(left as f32 + (x * inv) as f32),
                    px(top as f32 + (y * inv) as f32),
                )
            };
            let position_in_drag = |local, (x, y)| {
                drag_anchor.get().map_or_else(
                    || position_in_editor(local),
                    |((start_x, start_y), start, inv)| {
                        point(start.x + px(((x - start_x) * inv) as f32),
                              start.y + px(((y - start_y) * inv) as f32))
                    },
                )
            };
            let kind = event.event_type();
            let translated = if let Some(event) = event.downcast_ref::<EventButton>() {
                let button = match event.button() {
                    1 => MouseButton::Left,
                    2 => MouseButton::Middle,
                    3 => MouseButton::Right,
                    _ => return Propagation::Proceed,
                };
                let modifiers = modifiers(event.state());
                match kind {
                    EventType::ButtonPress | EventType::DoubleButtonPress => {
                        let position = position_in_editor(event.position());
                        if button != MouseButton::Right {
                            drag_anchor.set(Some((event.root(), position, inv)));
                        }
                        PlatformInput::MouseDown(MouseDownEvent {
                            button, position, modifiers, first_mouse: false,
                            click_count: if kind == EventType::DoubleButtonPress { 2 } else { 1 },
                        })
                    }
                    EventType::ButtonRelease => {
                        let position = if button == MouseButton::Right {
                            position_in_editor(event.position())
                        } else {
                            let position = position_in_drag(event.position(), event.root());
                            drag_anchor.set(None);
                            position
                        };
                        PlatformInput::MouseUp(MouseUpEvent {
                            button, position, modifiers, click_count: 1,
                        })
                    }
                    _ => return Propagation::Proceed,
                }
            } else if let Some(event) = event.downcast_ref::<EventMotion>() {
                let state = event.state();
                let pressed_button = [
                    (ModifierType::BUTTON1_MASK, MouseButton::Left),
                    (ModifierType::BUTTON2_MASK, MouseButton::Middle),
                    (ModifierType::BUTTON3_MASK, MouseButton::Right),
                ].into_iter().find_map(|(mask, button)| state.contains(mask).then_some(button));
                let position = if matches!(pressed_button, Some(MouseButton::Left | MouseButton::Middle)) {
                    position_in_drag(event.position(), event.root())
                } else {
                    position_in_editor(event.position())
                };
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button, modifiers: modifiers(state),
                })
            } else if let Some(event) = event.downcast_ref::<EventScroll>() {
                let (dx, dy) = match event.direction() {
                    ScrollDirection::Up => (0., -1.),
                    ScrollDirection::Down => (0., 1.),
                    ScrollDirection::Left => (-1., 0.),
                    ScrollDirection::Right => (1., 0.),
                    ScrollDirection::Smooth => {
                        if event.is_stop() {
                            return Propagation::Stop;
                        }
                        let Some(delta) = smooth_canvas_scroll(event.delta()) else {
                            return Propagation::Stop;
                        };
                        delta
                    }
                    _ => return Propagation::Proceed,
                };
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: position_in_editor(event.position()),
                    delta: ScrollDelta::Lines(point(-3. * dx as f32, -3. * dy as f32)),
                    modifiers: modifiers(event.state()),
                    touch_phase: TouchPhase::Moved,
                })
            } else {
                return Propagation::Proceed;
            };
            input.borrow_mut().push(translated);
            wake.signal();
            Propagation::Stop
        });
    }
}
