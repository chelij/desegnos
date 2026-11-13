//! Browser integration shares the native host's platform event loop.
pub fn init() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    gtk::init().map_err(|e| anyhow::anyhow!("Couldn't start the desktop interface: {e}"))?;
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
/// Whether the desktop asks for reduced motion, React's `prefers-reduced-motion: reduce`. GTK
/// mirrors `org.gnome.desktop.interface enable-animations` (through XSettings or the settings
/// portal) into `gtk-enable-animations`.
#[cfg(target_os = "linux")]
pub fn prefers_reduced_motion() -> bool {
    use gtk::prelude::GtkSettingsExt;
    gtk::Settings::default().is_some_and(|settings| !settings.is_gtk_enable_animations())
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
