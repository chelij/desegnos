#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::ffi::OsString;

fn main() {
    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let backend_mode = raw_args.iter().any(|arg| arg == "--gpui-backend");
    let software_flag = raw_args.iter().any(|arg| arg == "--software");
    let software_env = std::env::var_os("DESEGNOS_SOFTWARE_RENDERING")
        .is_some_and(|value| !value.is_empty() && value != "0");
    let software_mode = software_flag || software_env;
    let forwarded_args: Vec<OsString> = raw_args
        .into_iter()
        .filter(|arg| arg != "--software")
        .collect();

    let executable = match std::env::current_exe() {
        Ok(path) => path.with_file_name(if cfg!(windows) {
            "desegnos-gpui.exe"
        } else {
            "desegnos-gpui"
        }),
        Err(error) => {
            eprintln!("Desegnos could not find its editor: {error}");
            std::process::exit(1);
        }
    };

    #[cfg(target_os = "linux")]
    if backend_mode || software_mode {
        let mut command = build_command(&executable, &forwarded_args);
        if !backend_mode {
            configure_linux_command(&mut command, true);
        }
        exec_or_exit(command, &executable);
    } else {
        run_linux_hardware_with_fallback(&executable, &forwarded_args);
    }

    #[cfg(not(target_os = "linux"))]
    {
        let mut command = build_command(&executable, &forwarded_args);
        match command.status() {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(error) => {
                eprintln!(
                    "Desegnos could not start its GPUI editor ({}): {error}. Build both desktop packages with npm run build.",
                    executable.display()
                );
                std::process::exit(1);
            }
        }
    }
}

fn build_command(executable: &std::path::Path, args: &[OsString]) -> std::process::Command {
    let mut command = std::process::Command::new(executable);
    command.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // The GPUI executable also serves the stdio backend. Keep its pipes,
        // but do not allocate a console when the GUI launcher starts it.
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(target_os = "linux")]
fn configure_linux_command(command: &mut std::process::Command, software: bool) {
    #[cfg(target_env = "gnu")]
    if ["GLIBC_TUNABLES", "MALLOC_ARENA_MAX", "MALLOC_MMAP_THRESHOLD_"]
        .iter()
        .all(|key| std::env::var_os(key).is_none())
    {
        command.env(
            "GLIBC_TUNABLES",
            "glibc.malloc.arena_max=2:glibc.malloc.mmap_threshold=131072",
        );
    }
    if software {
        command
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("GALLIUM_DRIVER", "llvmpipe");
        if std::env::var_os("VK_DRIVER_FILES").is_none()
            && std::env::var_os("VK_ICD_FILENAMES").is_none()
        {
            for candidate in [
                "/usr/share/vulkan/icd.d/lvp_icd.json",
                "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
            ] {
                if std::path::Path::new(candidate).exists() {
                    command
                        .env("VK_DRIVER_FILES", candidate)
                        .env("VK_ICD_FILENAMES", candidate);
                    break;
                }
            }
        }
    }
    let wayland = std::env::var_os("DESEGNOS_NATIVE_WAYLAND").is_some_and(|value| value == "1")
        && (std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var_os("WAYLAND_SOCKET").is_some());
    if wayland {
        command
            .env("GDK_BACKEND", "wayland")
            .env("XDG_SESSION_TYPE", "wayland");
    } else {
        command
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env("GDK_BACKEND", "x11")
            .env("XDG_SESSION_TYPE", "x11");
    }
}

#[cfg(target_os = "linux")]
fn exec_or_exit(mut command: std::process::Command, executable: &std::path::Path) -> ! {
    use std::os::unix::process::CommandExt;
    let error = command.exec();
    eprintln!(
        "Desegnos could not start its GPUI editor ({}): {error}. Build both desktop packages with npm run build.",
        executable.display()
    );
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn is_confirmed_gpu_startup_failure(stderr_text: &str) -> bool {
    stderr_text.contains("NoSupportedDeviceFound")
        || stderr_text.contains("Unable to init GPU context")
}

#[cfg(target_os = "linux")]
fn run_linux_hardware_with_fallback(executable: &std::path::Path, args: &[OsString]) -> ! {
    use async_signal::{Signal, Signals};
    use futures_lite::StreamExt;
    use nix::sys::signal::{self, Signal as NixSignal};
    use nix::unistd::Pid;
    use std::io::{Read, Write};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let ready_file = std::env::temp_dir().join(format!(
        "desegnos-launcher-ready-{}-{nonce}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&ready_file);

    let child_pid = Arc::new(AtomicI32::new(0));
    let cancel_signal = Arc::new(AtomicI32::new(0));
    let mut signals_installed = false;
    if let Ok(mut signals) = Signals::new([Signal::Term, Signal::Int]) {
        signals_installed = true;
        let child_pid_for_thread = Arc::clone(&child_pid);
        let cancel_signal_for_thread = Arc::clone(&cancel_signal);
        std::thread::spawn(move || {
            futures_lite::future::block_on(async move {
                while let Some(Ok(sig)) = signals.next().await {
                    let (raw_sig, nix_sig) = match sig {
                        Signal::Int => (2, NixSignal::SIGINT),
                        _ => (15, NixSignal::SIGTERM),
                    };
                    let _ = cancel_signal_for_thread.compare_exchange(
                        0,
                        raw_sig,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                    let pid = child_pid_for_thread.load(Ordering::SeqCst);
                    if pid > 0 {
                        let _ = signal::kill(Pid::from_raw(pid), nix_sig);
                    }
                }
            });
        });
    }

    let mut command = build_command(executable, args);
    configure_linux_command(&mut command, false);
    command
        .env("DESEGNOS_LAUNCHER_READY_FILE", &ready_file)
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            eprintln!(
                "Desegnos could not start its GPUI editor ({}): {error}. Build both desktop packages with npm run build.",
                executable.display()
            );
            std::process::exit(1);
        }
    };

    let raw_pid = i32::try_from(child.id()).unwrap_or(0);
    child_pid.store(raw_pid, Ordering::SeqCst);
    if signals_installed && raw_pid > 0 {
        let pending = cancel_signal.load(Ordering::SeqCst);
        if pending != 0 {
            let nix_sig = if pending == 2 {
                NixSignal::SIGINT
            } else {
                NixSignal::SIGTERM
            };
            let _ = signal::kill(Pid::from_raw(raw_pid), nix_sig);
        }
    }

    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            const MAX_TAIL: usize = 8192;
            let mut buf = [0u8; 4096];
            let mut tail = String::new();
            let mut saw_gpu_failure = false;
            let mut parent_stderr = std::io::stderr();
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let _ = parent_stderr.write_all(&buf[..n]);
                let _ = parent_stderr.flush();
                if !saw_gpu_failure {
                    tail.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if is_confirmed_gpu_startup_failure(&tail) {
                        saw_gpu_failure = true;
                        tail.clear();
                    } else if tail.len() > MAX_TAIL {
                        let cut = tail.floor_char_boundary(tail.len() - MAX_TAIL / 2);
                        tail.drain(..cut);
                    }
                }
            }
            saw_gpu_failure
        })
    });

    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&ready_file);
            eprintln!("Desegnos failed while waiting for its editor: {error}");
            std::process::exit(1);
        }
    };
    child_pid.store(0, Ordering::SeqCst);

    let saw_gpu_failure = stderr_handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or(false);
    let opened_window = ready_file.exists();
    let _ = std::fs::remove_file(&ready_file);
    let cancelled_by = cancel_signal.load(Ordering::SeqCst);

    if cancelled_by == 0 && !status.success() && !opened_window && saw_gpu_failure {
        eprintln!(
            "Desegnos could not initialize a GPU context. Retrying once with software rendering; pass --software to skip this next time."
        );
        let mut retry = build_command(executable, args);
        configure_linux_command(&mut retry, true);
        retry.env_remove("DESEGNOS_LAUNCHER_READY_FILE");
        exec_or_exit(retry, executable);
    }

    if let Some(signal) = status.signal() {
        std::process::exit(128 + signal);
    }
    if cancelled_by != 0 {
        std::process::exit(128 + cancelled_by);
    }
    if let Some(code) = status.code() {
        std::process::exit(code);
    }
    std::process::exit(1);
}
