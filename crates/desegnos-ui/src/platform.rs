//! Browser integration shares the native host's platform event loop.
pub fn init() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    {
        gtk::init().map_err(|e| anyhow::anyhow!("Couldn't start the desktop interface: {e}"))?;
        // The portal proxy is created asynchronously on this event loop. Reading it never
        // blocks a frame: until it answers, the GTK setting remains the fallback.
        portal::start();
    }
    Ok(())
}
pub fn pump_browser() {
    #[cfg(target_os = "linux")]
    for _ in 0..8 {
        if !gtk::events_pending() {
            break;
        }
        gtk::main_iteration_do(false);
    }
}
/// Whether the desktop asks for reduced motion, React's `prefers-reduced-motion: reduce`.
///
/// GTK mirrors `org.gnome.desktop.interface enable-animations` (through XSettings or the
/// settings portal) into `gtk-enable-animations`, and that is still authoritative when it is
/// off. Some desktops instead publish `org.freedesktop.appearance reduced-motion` only through
/// the XDG settings portal, so its cached preference can also ask for reduced motion. Neither
/// source blocks: the portal is read in the background and updated from `SettingChanged`. The
/// cached value is consulted whenever motion is about to start, so a change applies to the next
/// opening rather than interrupting an animation already in flight.
#[cfg(target_os = "linux")]
pub fn prefers_reduced_motion() -> bool {
    use gtk::prelude::GtkSettingsExt;
    let gtk_enable_animations =
        gtk::Settings::default().map(|settings| settings.is_gtk_enable_animations());
    reduced_motion(gtk_enable_animations, portal::preference())
}
/// Resolve the two Linux sources. A missing GTK setting keeps the old "motion stays" behaviour;
/// an unavailable or "no preference" portal does not override GTK.
#[cfg(target_os = "linux")]
fn reduced_motion(gtk_enable_animations: Option<bool>, portal: Option<bool>) -> bool {
    gtk_enable_animations == Some(false) || portal == Some(true)
}
/// Whether the desktop asks for reduced motion. Nothing portable asks here, so motion stays.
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
/// A non-blocking view of the XDG settings portal's reduced-motion preference.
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
    /// Build the proxy without launching a portal while the editor starts; the asynchronous
    /// first read may still activate an installed on-demand portal, and the name-owner watch
    /// picks one up if it appears later.
    const PROXY_FLAGS: gio::DBusProxyFlags = gio::DBusProxyFlags::DO_NOT_AUTO_START_AT_CONSTRUCTION;
    const CALL_FLAGS: gio::DBusCallFlags = gio::DBusCallFlags::NONE;
    const READ_TIMEOUT_MS: i32 = 2_000;

    thread_local! {
        /// `None` means no portal answer (yet); `Some(false)` is the portal's "no preference".
        /// The revision is bumped by `SettingChanged` and by owner transitions, so a delayed
        /// read only applies when the preference and name owner it started with are current.
        static PREFERENCE: Cell<(u64, Option<bool>)> = const { Cell::new((0, None)) };
        /// Kept alive so its signal and name-owner subscriptions stay connected.
        static PROXY: RefCell<Option<gio::DBusProxy>> = const { RefCell::new(None) };
    }

    /// Create the proxy once from `init`. Callers keep using the GTK fallback until it answers.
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
                    // No session bus, or a bus without a portal: stay on the GTK setting.
                    return;
                };
                PROXY.with(|slot| *slot.borrow_mut() = Some(proxy.clone()));
                watch(&proxy);
                read();
            },
        );
    }

    fn watch(proxy: &gio::DBusProxy) {
        // `g-signal` always ends with the signal name and its parameter tuple; `connect_local`
        // may or may not also include the proxy as value zero.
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
        // A portal can start after the editor, or be replaced on upgrade. Re-read on every name
        // owner transition; this is rare and does not create another proxy.
        let _ = proxy.connect_g_name_owner_notify(move |proxy| {
            if proxy.name_owner().is_some() {
                mark_changed();
                read();
            } else {
                // The running portal went away, so its cached value is no longer evidence.
                set(None);
            }
        });
    }

    fn changed_setting(parameters: &glib::Variant) -> Option<bool> {
        // `FromVariant` on the tuple checks both its length and argument types before we use it.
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
        // No owner may mean the portal can be activated on demand by this call. The proxy
        // was built without starting one, so this stays asynchronous.
        let owner = proxy.name_owner();
        let request_revision = revision();
        let parameters = (NAMESPACE, KEY).to_variant();
        let reply_proxy = proxy.clone();
        proxy.call(
            // `Read` is the legacy spelling but is implemented by every portal version. Its
            // reply may wrap the value in one or two variants; `parse_reduced_motion` handles
            // both, so one call covers version 1 and version 2 portals.
            "Read",
            Some(&parameters),
            CALL_FLAGS,
            READ_TIMEOUT_MS,
            gio::Cancellable::NONE,
            move |result| {
                // A SettingChanged or owner transition after this call began wins.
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
        // A D-Bus method reply is a tuple of its out arguments, one `v` here.
        let (value,) = value.get::<(glib::Variant,)>()?;
        parse_reduced_motion(&value)
    }

    /// Unwrap the variant layers of a portal value and interpret the unsigned integer. Unknown
    /// values (including a newer value this build does not know) mean "no preference", as the
    /// portal specification requires, rather than accidentally enabling or disabling motion.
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
            // The deprecated `Read` method wraps the value in an extra variant.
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
            // No GTK display/settings, and no portal answer, retains the old no-motion-request path.
            assert!(!reduced_motion(None, None));
            assert!(reduced_motion(None, Some(true)));
        }
    }
}
