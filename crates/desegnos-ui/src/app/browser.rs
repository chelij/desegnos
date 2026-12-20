#[cfg(target_os = "linux")]
use gtk::prelude::{GtkWindowExt, WidgetExt};
use serde_json::Value;
#[cfg(target_os = "linux")]
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub(super) struct BrowserView {
    web: Option<wry::WebView>,
    host: Host,
    last_bounds: Cell<Option<(i32, i32, u32, u32)>>,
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
            last_bounds: Cell::new(None),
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

    pub(super) fn set_bounds(&self, bounds: wry::Rect) -> wry::Result<()> {
        match &self.host {
            Host::Embedded => {
                let pos = bounds.position.to_physical::<i32>(1.0);
                let size = bounds.size.to_physical::<u32>(1.0);
                let key = (pos.x, pos.y, size.width, size.height);
                if self.last_bounds.get() == Some(key) {
                    return Ok(());
                }
                self.last_bounds.set(Some(key));
                self.web().set_bounds(bounds)
            }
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
                last_bounds: Cell::new(None),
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
pub(super) fn sync_gtk_color_scheme(dark: bool) {
    use gtk::prelude::GtkSettingsExt;
    if let Some(settings) = gtk::Settings::default()
        && settings.is_gtk_application_prefer_dark_theme() != dark
    {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}

#[cfg(target_os = "linux")]
fn gdk_wayland() -> bool {
    gtk::gdk::Display::default()
        .is_some_and(|display| gtk::glib::ObjectExt::type_(&display).name() == "GdkWaylandDisplay")
}
