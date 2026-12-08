//! The native browser host keeps the embedded X11 webview and adds GTK hosts for Wayland.
//!
//! Wry's `build_as_child` only understands X11 window handles. On a Wayland session the
//! same WebKitGTK renderer is hosted by a GTK widget instead: a top-level window for the
//! preview and a standalone, unparented box for a background import. The GPUI editor still
//! owns the state; the GTK window only draws the page, and closing it reports the same event
//! as pressing Escape inside the page.
#[cfg(target_os = "linux")]
use gtk::prelude::{GtkWindowExt, WidgetExt, WidgetExtManual};
use serde_json::Value;
#[cfg(target_os = "linux")]
use serde_json::json;
#[cfg(target_os = "linux")]
use std::cell::Cell;
use std::{cell::RefCell, rc::Rc};

pub(super) struct BrowserView {
    /// Kept in an `Option` so `Drop` can release the WebView before its GTK host window.
    web: Option<wry::WebView>,
    host: Host,
    #[cfg(target_os = "linux")]
    visible: Cell<bool>,
    #[cfg(target_os = "linux")]
    requested_size: Cell<Option<(i32, i32)>>,
}

enum Host {
    Embedded,
    #[cfg(target_os = "linux")]
    Preview {
        window: gtk::Window,
        /// Set by programmatic cleanup so the titlebar handler lets the default close through
        /// instead of reporting another preview-escape.
        closing: Rc<Cell<bool>>,
    },
    #[cfg(target_os = "linux")]
    Background {
        /// Retained so the WebView's GTK widget has a live container for its whole lifetime.
        /// A bare, unparented box is enough for background WebKitGTK work.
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
        }
    }

    fn web(&self) -> &wry::WebView {
        self.web
            .as_ref()
            .expect("the webview is released only on drop")
    }

    /// Mirrors the existing `wry::WebView` surface the editor uses. An embedded webview keeps
    /// Wry's bounds and visibility behaviour; a GTK preview sizes its own top-level window
    /// once, and a background host never becomes visible.
    pub(super) fn set_bounds(&self, bounds: wry::Rect) -> wry::Result<()> {
        match &self.host {
            Host::Embedded => self.web().set_bounds(bounds),
            #[cfg(target_os = "linux")]
            Host::Background { .. } => Ok(()),
            #[cfg(target_os = "linux")]
            Host::Preview { window, .. } => {
                let size = bounds.size.to_logical::<i32>(1.0);
                let target = (size.width.max(100), size.height.max(100));
                // The editor calls set_bounds every frame. Size the detached top-level window
                // only on the first request: after that it belongs to the window manager and
                // the user may resize or move it independently of the GPUI window.
                if self.requested_size.get().is_none() {
                    self.requested_size.set(Some(target));
                    window.resize(target.0, target.1);
                }
                Ok(())
            }
        }
    }

    /// True when the page lives in a separate native top-level window, so the editor must
    /// not paint its own preview surface underneath the detached host.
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
                // Map only on a real transition, as the editor asks for the same visibility
                // on every frame. `show_all` would otherwise repeatedly raise the window.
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
        // The WebView's GTK widget must be released while its container is still alive.
        self.web.take();
        // Close the preview through GTK's normal close path. The window stays referenced by
        // `self.host` until `close` has dispatched its delete event, and the flag makes the
        // titlebar handler allow the default close instead of reporting another escape.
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

/// The GTK side of a browser host, created on the UI thread before the Wry builder is
/// consumed so the builder can borrow the real container.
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
        // The detached preview is a real top-level window: the user can resize and move it
        // independently; `BrowserView::set_bounds` only supplies its initial size.
        window.set_resizable(true);
        window.set_default_size(960, 720);
        // A titlebar close takes the same path as Escape in the page. Inhibit the default
        // destroy so the editor can drop the retained host outside this GTK callback.
        let close_messages = messages.clone();
        let close_token = token.clone();
        // Programmatic cleanup sets this before asking GTK to close, so it does not look like
        // the user dismissing the preview and the default close is allowed to run.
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
        // Escape can arrive here before the page (or its iframe) has focus, so the HTML
        // handler is not the only source of the close event. Report the same token.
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
        // A standalone, unparented box is enough for WebKitGTK's background work. It is
        // retained for the WebView's lifetime but never mapped or attached to a top-level.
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
            // The background box stays standalone and unapparent; WebKitGTK can still run
            // its extraction JavaScript without a mapped window.
            Self::Background { .. } => {}
        }
    }

    /// Close a host that was created but never handed to a `BrowserView`, such as when
    /// `build_gtk` fails. This must run outside any GTK signal callback.
    fn destroy(&self) {
        match self {
            Self::Preview {
                window, closing, ..
            } => {
                // `gtk_window_close` needs a realized window. Suppress the preview-escape
                // report and let GTK's default delete handler destroy it.
                closing.set(true);
                window.realize();
                window.close();
            }
            // The background box has no top-level to close; dropping the host releases it
            // after the failed builder has been dropped.
            Self::Background { .. } => {}
        }
    }
}

/// Chosen before a `WebViewBuilder` is made, so the GTK container can be borrowed for the
/// same lifetime as the builder. An empty host means the embedded X11/non-Linux path.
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

    /// Build the WebView into the retained GTK container. Callers use the embedded Wry path
    /// when `is_gtk` is false.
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
                    // The window is still only referenced by this host, so destroy it here
                    // instead of leaving an invisible native window behind.
                    host.destroy();
                    return Err(error);
                }
            };
            // Build the child before realizing the window, so the WebView joins the widget
            // tree while the window is still unmapped.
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
fn gdk_wayland() -> bool {
    // The active default display is the backend GPUI is drawing through. Do not guess from
    // DISPLAY/WAYLAND_DISPLAY: a Wayland session can still expose an Xwayland display.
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

    pub(super) fn connect_canvas_input(
        &self,
        position: Rc<Cell<(i32, i32)>>,
        input: Rc<RefCell<Vec<gpui::PlatformInput>>>,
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
        }
        widget.add_events(
            EventMask::BUTTON_PRESS_MASK
                | EventMask::BUTTON_RELEASE_MASK
                | EventMask::POINTER_MOTION_MASK
                | EventMask::SCROLL_MASK
                | EventMask::SMOOTH_SCROLL_MASK,
        );
        widget.connect_event(move |_, event| {
            let position_in_editor = |(x, y): (f64, f64)| {
                let (left, top) = position.get();
                point(px(left as f32 + x as f32), px(top as f32 + y as f32))
            };
            let kind = event.event_type();
            let translated = if let Some(event) = event.downcast_ref::<EventButton>() {
                let button = match event.button() {
                    1 => MouseButton::Left,
                    2 => MouseButton::Middle,
                    3 => MouseButton::Right,
                    _ => return Propagation::Proceed,
                };
                let position = position_in_editor(event.position());
                let modifiers = modifiers(event.state());
                match kind {
                    EventType::ButtonPress | EventType::DoubleButtonPress => {
                        PlatformInput::MouseDown(MouseDownEvent {
                            button, position, modifiers, first_mouse: false,
                            click_count: if kind == EventType::DoubleButtonPress { 2 } else { 1 },
                        })
                    }
                    EventType::ButtonRelease => PlatformInput::MouseUp(MouseUpEvent {
                        button, position, modifiers, click_count: 1,
                    }),
                    _ => return Propagation::Proceed,
                }
            } else if let Some(event) = event.downcast_ref::<EventMotion>() {
                let state = event.state();
                let pressed_button = [
                    (ModifierType::BUTTON1_MASK, MouseButton::Left),
                    (ModifierType::BUTTON2_MASK, MouseButton::Middle),
                    (ModifierType::BUTTON3_MASK, MouseButton::Right),
                ].into_iter().find_map(|(mask, button)| state.contains(mask).then_some(button));
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: position_in_editor(event.position()),
                    pressed_button, modifiers: modifiers(state),
                })
            } else if let Some(event) = event.downcast_ref::<EventScroll>() {
                let (dx, dy) = match event.direction() {
                    ScrollDirection::Up => (0., -1.),
                    ScrollDirection::Down => (0., 1.),
                    ScrollDirection::Left => (-1., 0.),
                    ScrollDirection::Right => (1., 0.),
                    ScrollDirection::Smooth => event.delta(),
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
            let handled = matches!(translated, PlatformInput::ScrollWheel(_))
                || matches!(&translated, PlatformInput::MouseDown(e) if e.button == MouseButton::Right);
            input.borrow_mut().push(translated);
            if handled { Propagation::Stop } else { Propagation::Proceed }
        });
    }
}
