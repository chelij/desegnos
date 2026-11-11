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
pub fn sync_browser() {
    #[cfg(target_os = "linux")]
    {
        if let Some(display) = gtk::gdk::Display::default() {
            display.sync();
        }
    }
}
