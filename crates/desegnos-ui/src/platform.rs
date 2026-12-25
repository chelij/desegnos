pub fn init() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    portal::start();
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
        if supports_interface_size() {
            return x11_pointer_primary_down();
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn x11_pointer_primary_down() -> Option<bool> {
    use std::cell::RefCell;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask};
    use x11rb::rust_connection::RustConnection;

    thread_local! {
        static X11: RefCell<Option<(RustConnection, u32)>> = const { RefCell::new(None) };
    }

    X11.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.is_none() {
            let (conn, screen_num) = RustConnection::connect(None).ok()?;
            let root = conn.setup().roots.get(screen_num)?.root;
            *guard = Some((conn, root));
        }
        let reply = {
            let (conn, root) = guard.as_ref()?;
            conn.query_pointer(*root).ok().and_then(|c| c.reply().ok())
        };
        match reply {
            Some(reply) => Some(reply.mask.contains(KeyButMask::BUTTON1)),
            None => {
                *guard = None;
                None
            }
        }
    })
}

/// Confirm an already-armed temporary in-app camera hold on X11 before
/// starting a new canvas gesture. Alt/IME and window-manager grabs can
/// consume a key-up. This is a one-shot query of the named key only, not a
/// keyboard hook or a motion/polling loop; event handling remains primary.
/// Other backends return unknown, leaving their native key-up path intact.
pub fn x11_shortcut_key_down(key:&str)->Option<bool>{
    #[cfg(target_os="linux")]
    {
        if supports_interface_size(){
            return x11_physical_key_down(key)
        }
    }
    let _=key;
    None
}

#[cfg(target_os="linux")]
fn x11_physical_key_down(key:&str)->Option<bool>{
    use std::cell::RefCell;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;
    let symbol=match key{
        "space"=>u32::from(b' '),
        s if s.len()==1&&s.as_bytes()[0].is_ascii()=>u32::from(s.as_bytes()[0].to_ascii_lowercase()),
        _=>return None,
    };
    let alternate=if (b'a'..=b'z').contains(&(symbol as u8)){symbol-32}else{symbol};
    thread_local!{
        static X11_KEYS:RefCell<Option<RustConnection>>=const{RefCell::new(None)};
    }
    X11_KEYS.with(|slot|{
        let mut guard=slot.borrow_mut();
        if guard.is_none(){*guard=Some(RustConnection::connect(None).ok()?.0);}
        let state=(||{
            let conn=guard.as_ref()?;
            let first=conn.setup().min_keycode;
            let count=conn.setup().max_keycode.checked_sub(first)?.checked_add(1)?;
            let mapping=conn.get_keyboard_mapping(first,count).ok()?;
            let down=conn.query_keymap().ok()?;
            let mapping=mapping.reply().ok()?;
            let down=down.reply().ok()?;
            let stride=usize::from(mapping.keysyms_per_keycode);
            if stride==0{return None}
            let mut known=false;
            for (row,syms) in mapping.keysyms.chunks(stride).enumerate(){
                if !syms.iter().any(|s|*s==symbol||*s==alternate){continue}
                known=true;
                let code=usize::from(first)+row;
                if down.keys.get(code/8).is_some_and(|bits|bits&(1<<(code%8))!=0){
                    return Some(true)
                }
            }
            known.then_some(false)
        })();
        if state.is_none(){*guard=None;}
        state
    })
}

pub fn pump_browser() -> bool {
    false
}

#[cfg(target_os = "linux")]
pub fn prefers_reduced_motion() -> bool {
    reduced_motion(None, portal::preference())
}

#[cfg(target_os = "linux")]
fn reduced_motion(gtk_enable_animations: Option<bool>, portal: Option<bool>) -> bool {
    gtk_enable_animations == Some(false) || portal == Some(true)
}

#[cfg(not(target_os = "linux"))]
pub fn prefers_reduced_motion() -> bool {
    false
}

/// A known desktop preference, distinct from an unknown preference on a
/// system with no settings portal. Do not override Chromium's own OS media
/// defaults on platforms where Desegnos has not read a preference.
pub fn reduced_motion_preference() -> Option<bool> {
    #[cfg(target_os = "linux")]
    { portal::preference() }
    #[cfg(not(target_os = "linux"))]
    { None }
}

pub fn sync_browser() {}

#[cfg(target_os = "linux")]
mod portal {
    use std::sync::atomic::{AtomicU8, Ordering};
    use zbus::zvariant::Value;

    const BUS_NAME: &str = "org.freedesktop.portal.Desktop";
    const OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
    const INTERFACE: &str = "org.freedesktop.portal.Settings";
    const NAMESPACE: &str = "org.freedesktop.appearance";
    const KEY: &str = "reduced-motion";

    // 0 = unknown, 1 = false, 2 = true
    static PREFERENCE: AtomicU8 = AtomicU8::new(0);

    pub(super) fn start() {
        let _ = std::thread::Builder::new()
            .name("desegnos-portal-settings".into())
            .spawn(|| {
                let Ok(conn) = zbus::blocking::Connection::session() else {
                    return;
                };
                let Ok(proxy) = zbus::blocking::Proxy::new(&conn, BUS_NAME, OBJECT_PATH, INTERFACE)
                else {
                    return;
                };
                if let Ok(reply) =
                    proxy.call::<_, _, zbus::zvariant::OwnedValue>("Read", &(NAMESPACE, KEY))
                    && let Some(reduced) = parse_reduced_motion(&Value::from(reply))
                {
                    set(Some(reduced));
                }
                let Ok(signals) = proxy.receive_signal("SettingChanged") else {
                    return;
                };
                for signal in signals {
                    if let Ok((ns, key, value)) =
                        signal.body().deserialize::<(String, String, zbus::zvariant::OwnedValue)>()
                        && ns == NAMESPACE
                        && key == KEY
                        && let Some(reduced) = parse_reduced_motion(&Value::from(value))
                    {
                        set(Some(reduced));
                    }
                }
            });
    }

    fn parse_reduced_motion(value: &Value<'_>) -> Option<bool> {
        let mut current = value;
        for _ in 0..8 {
            match current {
                Value::Value(inner) => current = inner,
                Value::U32(n) => return Some(*n == 1),
                _ => return None,
            }
        }
        None
    }

    fn set(preference: Option<bool>) {
        let code = match preference {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        PREFERENCE.store(code, Ordering::Relaxed);
    }

    pub(super) fn preference() -> Option<bool> {
        match PREFERENCE.load(Ordering::Relaxed) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::platform::reduced_motion;

        #[test]
        fn reads_plain_and_nested_unsigned_values() {
            assert_eq!(parse_reduced_motion(&Value::U32(1)), Some(true));
            assert_eq!(parse_reduced_motion(&Value::U32(0)), Some(false));
            assert_eq!(
                parse_reduced_motion(&Value::Value(Box::new(Value::U32(1)))),
                Some(true)
            );
            assert_eq!(
                parse_reduced_motion(&Value::Value(Box::new(Value::Value(Box::new(
                    Value::U32(1)
                ))))),
                Some(true)
            );
        }

        #[test]
        fn unknown_values_mean_no_preference() {
            assert_eq!(parse_reduced_motion(&Value::U32(2)), Some(false));
            assert_eq!(parse_reduced_motion(&Value::Str("1".into())), None);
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
