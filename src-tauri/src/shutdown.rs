use crate::native_files::LockExt;
use std::{io, sync::Mutex};
use tauri::Manager;

pub(crate) fn finish(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<Mutex<crate::workspace::Workspace>>() {
        state.locked().flush_recovery();
    }
    crate::crash_report::finish();
}

pub fn install(app: tauri::AppHandle) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let wait = {
        let _entered = runtime.enter();
        termination()?
    };
    std::thread::Builder::new()
        .name("orderly-shutdown".into())
        .spawn(move || {
            runtime.block_on(wait);
            finish(&app);
            #[cfg(not(windows))]
            app.exit(0);
            #[cfg(windows)]
            std::process::exit(0);
        })?;
    Ok(())
}

#[cfg(unix)]
fn termination() -> io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
        }
    })
}

#[cfg(windows)]
fn termination() -> io::Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::windows;
    let mut interrupt = windows::ctrl_c()?;
    let mut ctrl_break = windows::ctrl_break()?;
    let mut close = windows::ctrl_close()?;
    let mut logoff = windows::ctrl_logoff()?;
    let mut shutdown = windows::ctrl_shutdown()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = ctrl_break.recv() => {}
            _ = close.recv() => {}
            _ = logoff.recv() => {}
            _ = shutdown.recv() => {}
        }
    })
}

#[cfg(not(any(unix, windows)))]
fn termination() -> io::Result<impl std::future::Future<Output = ()>> {
    Ok(std::future::pending())
}
