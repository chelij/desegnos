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
    let startup_paths = parse_startup_project_args(
        std::env::args_os().skip(1),
        std::env::current_dir().ok().as_deref(),
    );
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
                    let view = cx.new(|cx| {
                        let mut app = app::AppView::new(backend, interface_size, window, cx);
                        app.open_startup_projects(&startup_paths, cx);
                        app
                    });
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

pub(crate) fn parse_startup_project_args<I, S>(
    args: I,
    cwd: Option<&std::path::Path>,
) -> Vec<std::path::PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut paths = Vec::new();
    let mut after_double_dash = false;
    for raw in args {
        let os: std::ffi::OsString = raw.into();
        let text = os.to_string_lossy();
        if !after_double_dash {
            if text == "--" {
                after_double_dash = true;
                continue;
            }
            if text.starts_with('-') {
                continue;
            }
        }
        let candidate = if let Some(uri_rest) = text
            .strip_prefix("file://localhost")
            .or_else(|| text.strip_prefix("file://"))
        {
            let decoded = percent_decode_uri_path(uri_rest);
            #[cfg(windows)]
            let decoded = if decoded.starts_with('/')
                && decoded.as_bytes().get(2) == Some(&b':')
            {
                decoded[1..].replace('/', "\\")
            } else {
                decoded
            };
            std::path::PathBuf::from(decoded)
        } else {
            std::path::PathBuf::from(&os)
        };
        let is_desegnos = candidate
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("desegnos"));
        if !is_desegnos {
            continue;
        }
        let resolved = if candidate.is_relative() {
            match cwd {
                Some(base) => base.join(candidate),
                None => candidate,
            }
        } else {
            candidate
        };
        if !paths.contains(&resolved) {
            paths.push(resolved);
        }
    }
    paths
}

fn percent_decode_uri_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod cli_tests {
    use super::parse_startup_project_args;
    use std::path::{Path, PathBuf};

    #[test]
    fn des396_parses_positional_and_file_uri_desegnos_project_args() {
        let base = if cfg!(windows) {
            Path::new(r"C:\Users\demo\Sites")
        } else {
            Path::new("/home/demo/sites")
        };
        let uri = if cfg!(windows) {
            "file:///C:/Users/demo/My%20Site.desegnos"
        } else {
            "file:///home/demo/My%20Site.desegnos"
        };
        let parsed = parse_startup_project_args(
            ["--software", "landing.DESEGNOS", uri, "notes.txt", "landing.DESEGNOS"],
            Some(base),
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], base.join("landing.DESEGNOS"));
        let expected_uri = if cfg!(windows) {
            PathBuf::from(r"C:\Users\demo\My Site.desegnos")
        } else {
            PathBuf::from("/home/demo/My Site.desegnos")
        };
        assert_eq!(parsed[1], expected_uri);
    }
}
