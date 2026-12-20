pub fn init() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        gtk::init().map_err(|e| anyhow::anyhow!("Couldn't start the desktop interface: {e}"))?;
        portal::start();
    }
    Ok(())
}
pub fn supports_interface_size() -> bool {
    #[cfg(target_os = "linux")]
    {
        gpui::guess_compositor() == "X11"
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// The live button state from X11, independent of an individual motion event.
/// Other backends use their own event state.
pub fn x11_primary_button_down() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        use gtk::gdk::prelude::SeatExt as _;
        if supports_interface_size() {
            let display = gtk::gdk::Display::default()?;
            let pointer = display.default_seat()?.pointer()?;
            let root = display.default_screen().root_window()?;
            let (_, _, _, state) = root.device_position(&pointer);
            return Some(state.contains(gtk::gdk::ModifierType::BUTTON1_MASK));
        }
    }
    None
}

pub fn pump_browser() -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_millis(8);
        // Leave a turn for GPUI even if GTK keeps receiving events.
        for _ in 0..128 {
            if !gtk::events_pending() {
                return false;
            }
            gtk::main_iteration_do(false);
            if Instant::now() >= deadline {
                break;
            }
        }
        gtk::events_pending()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}
#[cfg(target_os = "linux")]
pub fn prefers_reduced_motion() -> bool {
    use gtk::prelude::GtkSettingsExt;
    let gtk_enable_animations =
        gtk::Settings::default().map(|settings| settings.is_gtk_enable_animations());
    reduced_motion(gtk_enable_animations, portal::preference())
}
#[cfg(target_os = "linux")]
fn reduced_motion(gtk_enable_animations: Option<bool>, portal: Option<bool>) -> bool {
    gtk_enable_animations == Some(false) || portal == Some(true)
}
#[cfg(not(target_os = "linux"))]
pub fn prefers_reduced_motion() -> bool {
    false
}
pub fn sync_browser() {
    #[cfg(target_os = "linux")]
    {
        if let Some(display) = gtk::gdk::Display::default() {
            display.sync();
        }
    }
}
#[cfg(target_os = "linux")]
mod portal {
    use gtk::prelude::*;
    use gtk::{gio, glib};
    use std::cell::{Cell, RefCell};

    const BUS_NAME: &str = "org.freedesktop.portal.Desktop";
    const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
    const INTERFACE: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "reduced-motion";
    const PROXY_FLAGS: gio::DBusProxyFlags = gio::DBusProxyFlags::DO_NOT_AUTO_START_AT_CONSTRUCTION;
    const CALL_FLAGS: gio::DBusCallFlags = gio::DBusCallFlags::NONE;
    const READ_TIMEOUT_MS: i32 = 2_000;

    thread_local! {
        static PREFERENCE: Cell<(u64, Option<bool>)> = const { Cell::new((0, None)) };
        static PROXY: RefCell<Option<gio::DBusProxy>> = const { RefCell::new(None) };
    }

    pub(super) fn start() {
        gio::DBusProxy::for_bus(
            gio::BusType::Session,
            PROXY_FLAGS,
            None,
            BUS_NAME,
            OBJECT_PATH,
            INTERFACE,
            gio::Cancellable::NONE,
            move |result| {
                let Ok(proxy) = result else {
                    return;
                };
                PROXY.with(|slot| *slot.borrow_mut() = Some(proxy.clone()));
                watch(&proxy);
                read();
            },
        );
    }

    fn watch(proxy: &gio::DBusProxy) {
        let _ = proxy.connect_local("g-signal", false, move |values| {
            let (parameters, preceding) = values.split_last()?;
            let signal = preceding.last()?.get::<String>().ok()?;
            if signal == "SettingChanged"
                && let Some(parameters) = parameters.get::<glib::Variant>().ok()
                && let Some(reduced) = changed_setting(&parameters)
            {
                set(Some(reduced));
            }
            None
        });
        let _ = proxy.connect_g_name_owner_notify(move |proxy| {
            if proxy.name_owner().is_some() {
                mark_changed();
                read();
            } else {
                set(None);
            }
        });
    }

    fn changed_setting(parameters: &glib::Variant) -> Option<bool> {
        let (namespace, key, value) = parameters.get::<(String, String, glib::Variant)>()?;
        if namespace == NAMESPACE && key == KEY {
            parse_reduced_motion(&value)
        } else {
            None
        }
    }

    fn read() {
        let Some(proxy) = PROXY.with(|slot| slot.borrow().clone()) else {
            return;
        };
        let owner = proxy.name_owner();
        let request_revision = revision();
        let parameters = (NAMESPACE, KEY).to_variant();
        let reply_proxy = proxy.clone();
        proxy.call(
            "Read",
            Some(&parameters),
            CALL_FLAGS,
            READ_TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| {
                if revision() != request_revision {
                    return;
                }
                if let Some(owner) = owner.as_deref()
                    && reply_proxy.name_owner().as_deref() != Some(owner)
                {
                    return;
                }
                let Ok(value) = result else {
                    return;
                };
                if let Some(reduced) = parse_call_result(&value) {
                    set(Some(reduced));
                }
            },
        );
    }

    fn parse_call_result(value: &glib::Variant) -> Option<bool> {
        let (value,) = value.get::<(glib::Variant,)>()?;
        parse_reduced_motion(&value)
    }

    fn parse_reduced_motion(value: &glib::Variant) -> Option<bool> {
        let mut value = value.clone();
        for _ in 0..8 {
            if value.type_() == glib::VariantTy::VARIANT {
                value = value.get::<glib::Variant>()?;
                continue;
            }
            if value.type_() != glib::VariantTy::UINT32 {
                return None;
            }
            return Some(value.get::<u32>()? == 1);
        }
        None
    }

    fn cached() -> (u64, Option<bool>) {
        PREFERENCE.with(|cell| cell.get())
    }

    fn store(value: (u64, Option<bool>)) {
        PREFERENCE.with(|cell| cell.set(value));
    }

    fn revision() -> u64 {
        cached().0
    }

    fn mark_changed() {
        let (revision, preference) = cached();
        store((revision.wrapping_add(1), preference));
    }

    fn set(preference: Option<bool>) {
        let revision = revision().wrapping_add(1);
        store((revision, preference));
    }

    pub(super) fn preference() -> Option<bool> {
        cached().1
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::platform::reduced_motion;

        fn variant(text: &str) -> glib::Variant {
            glib::Variant::parse(None, text).expect("valid GVariant text")
        }

        #[test]
        fn reads_plain_and_nested_unsigned_values() {
            assert_eq!(parse_reduced_motion(&variant("uint32 1")), Some(true));
            assert_eq!(parse_reduced_motion(&variant("uint32 0")), Some(false));
            assert_eq!(parse_reduced_motion(&variant("<uint32 1>")), Some(true));
            assert_eq!(parse_reduced_motion(&variant("<<uint32 1>>")), Some(true));
        }

        #[test]
        fn unknown_values_mean_no_preference() {
            assert_eq!(parse_reduced_motion(&variant("uint32 2")), Some(false));
            assert_eq!(parse_reduced_motion(&variant("'1'")), None);
        }

        #[test]
        fn method_replies_are_unwrapped_from_their_tuple() {
            let reply = variant("(<uint32 1>,)");
            assert_eq!(parse_call_result(&reply), Some(true));
            assert_eq!(parse_call_result(&variant("()")), None);
            assert_eq!(parse_call_result(&variant("('1',)")), None);
        }

        #[test]
        fn setting_changed_checks_the_parameter_tuple() {
            let parameters =
                variant("('org.freedesktop.appearance', 'reduced-motion', <uint32 1>)");
            assert_eq!(changed_setting(&parameters), Some(true));
            assert_eq!(
                changed_setting(&variant("('org.freedesktop.appearance', 'reduced-motion')")),
                None
            );
            assert_eq!(changed_setting(&variant("(uint32 1,)")), None);
        }

        #[test]
        fn portal_only_overrides_gtk_when_it_asks_for_reduced_motion() {
            assert!(reduced_motion(Some(false), None));
            assert!(reduced_motion(Some(false), Some(false)));
            assert!(reduced_motion(Some(true), Some(true)));
            assert!(!reduced_motion(Some(true), Some(false)));
            assert!(!reduced_motion(None, None));
            assert!(reduced_motion(None, Some(true)));
        }
    }
}
