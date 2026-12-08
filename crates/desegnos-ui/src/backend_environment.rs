use std::{ffi::OsStr, path::Path};

const EXPLICIT_SYNC: &str = "__NV_DISABLE_EXPLICIT_SYNC";

fn needs_workaround(
    nvidia_loaded: bool,
    backend: Option<&OsStr>,
    wayland_display: Option<&OsStr>,
    wayland_socket: Option<&OsStr>,
    explicit_sync: Option<&OsStr>,
) -> bool {
    let wayland_allowed = backend.is_none_or(|value| {
        value.to_str().is_some_and(|backends| {
            backends
                .split(',')
                .any(|backend| matches!(backend.trim(), "wayland" | "*"))
        })
    });
    nvidia_loaded
        && wayland_allowed
        && [wayland_display, wayland_socket]
            .into_iter()
            .flatten()
            .any(|value| !value.is_empty())
        && explicit_sync.is_none()
}

pub fn explicit_sync_override() -> Option<(&'static str, &'static str)> {
    override_for(
        Path::new("/sys/module/nvidia").is_dir(),
        std::env::var_os("GDK_BACKEND").as_deref(),
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        std::env::var_os("WAYLAND_SOCKET").as_deref(),
        std::env::var_os(EXPLICIT_SYNC).as_deref(),
    )
}

fn override_for(
    nvidia_loaded: bool,
    backend: Option<&OsStr>,
    wayland_display: Option<&OsStr>,
    wayland_socket: Option<&OsStr>,
    explicit_sync: Option<&OsStr>,
) -> Option<(&'static str, &'static str)> {
    needs_workaround(
        nvidia_loaded,
        backend,
        wayland_display,
        wayland_socket,
        explicit_sync,
    )
    .then_some((EXPLICIT_SYNC, "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nvidia_wayland_without_a_user_override_needs_compatibility() {
        let cases = [
            (true, Some("wayland"), Some("wayland-1"), None, None, true),
            (true, None, Some("wayland-1"), None, None, true),
            (
                true,
                Some("x11,wayland"),
                Some("wayland-1"),
                None,
                None,
                true,
            ),
            (true, Some("*"), None, Some("3"), None, true),
            (false, Some("wayland"), Some("wayland-1"), None, None, false),
            (true, Some("x11"), Some("wayland-1"), None, None, false),
            (true, Some("broadway"), Some("wayland-1"), None, None, false),
            (true, None, None, None, None, false),
            (true, None, Some(""), Some(""), None, false),
            (true, None, Some("wayland-1"), None, Some("0"), false),
            (true, None, Some("wayland-1"), None, Some("1"), false),
            (true, None, Some("wayland-1"), None, Some(""), false),
        ];
        for (nvidia, backend, display, socket, setting, expected) in cases {
            assert_eq!(
                needs_workaround(
                    nvidia,
                    backend.map(OsStr::new),
                    display.map(OsStr::new),
                    socket.map(OsStr::new),
                    setting.map(OsStr::new),
                ),
                expected,
                "Unexpected startup policy for backend {backend:?}, display {display:?}, socket {socket:?}, override {setting:?}"
            );
        }
    }

    #[test]
    fn flag_is_child_only_and_does_not_override_explicit_values() {
        let original = std::env::var_os(EXPLICIT_SYNC);
        for override_value in [None, Some("0"), Some("")] {
            let mut child = std::process::Command::new("/bin/sh");
            child.args(["-c", r#"test "$__NV_DISABLE_EXPLICIT_SYNC" = "$1" && test "$2" = 'argument with spaces'"#, "desegnos-startup-check", override_value.unwrap_or("1"), "argument with spaces"]);
            if let Some(value) = override_value {
                child.env(EXPLICIT_SYNC, value);
            }
            let setting = override_for(
                true,
                Some(OsStr::new("wayland")),
                Some(OsStr::new("wayland-1")),
                None,
                override_value.map(OsStr::new),
            );
            assert_eq!(setting.is_some(), override_value.is_none());
            if let Some((key, value)) = setting {
                child.env(key, value);
            }
            assert!(child.status().unwrap().success());
        }
        assert_eq!(std::env::var_os(EXPLICIT_SYNC), original);
    }
}
