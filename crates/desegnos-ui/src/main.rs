//! Desegnos's native GPUI frontend.
mod app;
mod assets;
mod backend;
mod icons;
mod platform;
mod theme;
mod ui;
mod widgets;
use gpui::*;
use gpui_component::Root;

fn main() -> anyhow::Result<()> {
    platform::init()?;
    let backend = backend::Backend::start()?;
    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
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
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(1380.), px(900.)),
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
                    let view = cx.new(|cx| app::AppView::new(backend, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("Desegnos couldn't open its editor window");
            cx.activate(true);
        });
    Ok(())
}
