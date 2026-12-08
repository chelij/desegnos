
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MESSAGE: &str = "File dialogs need the desktop portal. Install xdg-desktop-portal and a backend such as xdg-desktop-portal-gtk, then try again.";

const CACHE: Duration = Duration::from_secs(2);

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const OBJECT: &str = "/org/freedesktop/portal/desktop";
const CHOOSER: &str = "org.freedesktop.portal.FileChooser";

static CHECKED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

pub fn available() -> bool {
    if let Ok(cache) = CHECKED.lock()
        && let Some((at, answer)) = *cache
        && at.elapsed() < CACHE
    {
        return answer;
    }
    let answer = ask();
    if let Ok(mut cache) = CHECKED.lock() {
        *cache = Some((Instant::now(), answer));
    }
    answer
}

fn ask() -> bool {
    use zbus::blocking::Proxy;
    use zbus::blocking::connection::Builder;
    let connection = Builder::session()
        .and_then(|builder| builder.method_timeout(Duration::from_secs(2)).build());
    let Ok(connection) = connection else {
        return false;
    };
    let Ok(proxy) = Proxy::new(&connection, PORTAL, OBJECT, CHOOSER) else {
        return false;
    };
    proxy.get_property::<u32>("version").is_ok()
}
