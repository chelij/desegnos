use crate::native_files::LockExt;
use std::{io, sync::Mutex};
use crate::host::Manager;

pub(crate) fn finish(app: &crate::host::AppHandle) {
    crate::mcp_server::shutdown(app);
    if let Some(state) = app.try_state::<Mutex<crate::workspace::Workspace>>() {
        let mut workspace = state.locked();
        workspace.flush_recovery();
        workspace.close_for_shutdown();
    }
    crate::crash_report::finish();
}

pub fn install(app: crate::host::AppHandle) -> io::Result<()> {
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
            if app.push_ui_event("shutdown-requested", serde_json::Value::Null) {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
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
