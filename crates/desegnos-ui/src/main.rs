mod app;
mod assets;
mod backend;
#[cfg(target_os = "linux")]
mod backend_environment;
mod icons;
mod platform;
mod theme;
mod ui;
mod widgets;
use gpui::*;
use gpui_component::Root;

fn main() -> anyhow::Result<()> {
    if std::env::args().any(|arg| arg == "--gpui-backend") {
        desegnos_desktop::run_stdio_backend();
        return Ok(());
    }
    platform::init()?;
    let backend = backend::Backend::start()?;
    #[cfg(target_os = "linux")]
    let (backend, interface_size) = {
        let mut backend = backend;
        let interface_size = apply_saved_interface_size(&mut backend);
        (backend, interface_size)
    };
    #[cfg(not(target_os = "linux"))]
    let interface_size = None;
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            app::code_drawer::bind_keys(cx);
            theme::load_fonts(cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.spawn(async move |cx| {
                        Timer::after(std::time::Duration::from_millis(1)).await;
                        let _ = cx.update(|cx| cx.quit());
                    })
                    .detach();
                }
            })
            .detach();
            let mut initial = size(px(1380.), px(900.));
            if let Some(display) = cx.primary_display() {
                let available = display.bounds().size;
                initial.width = initial.width.min((available.width - px(48.)).max(px(760.)));
                initial.height = initial.height.min((available.height - px(48.)).max(px(600.)));
            }
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        initial,
                        cx,
                    ))),
                    app_id: Some("io.github.chelij.desegnos".into()),
                    window_min_size: Some(size(px(760.), px(600.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Desegnos".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let view = cx.new(|cx| app::AppView::new(backend, interface_size, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("Desegnos couldn't open its editor window");
            if let Some(ready_file) = std::env::var_os("DESEGNOS_LAUNCHER_READY_FILE") {
                let _ = std::fs::write(ready_file, b"ready\n");
            }
            cx.activate(true);
        });
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_saved_interface_size(backend: &mut backend::Backend) -> Option<u64> {
    if !platform::supports_interface_size()
        || std::env::var_os("GPUI_X11_SCALE_FACTOR").is_some_and(|value| !value.is_empty())
    {
        return None;
    }
    if let Ok(Ok(settings)) = backend
        .request("get_app_settings", serde_json::json!({}))
        .recv_timeout(std::time::Duration::from_secs(3))
        && let Some(percent @ (90 | 110 | 125 | 150)) = settings.metadata().and_then(|value| value["editorUiScale"].as_u64())
    {
        gpui::set_x11_application_ui_scale(percent as f32 / 100.0);
        Some(percent)
    } else {
        None
    }
}
