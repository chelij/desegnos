#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(not(debug_assertions), dev))]
compile_error!("Release builds require the custom-protocol feature.");

mod ai_access;
mod ai_job;
mod ai_settings;
mod browser_capture;
#[cfg(target_os = "linux")]
mod canvas_capture;
mod chatgpt;
mod clipboard;
mod crash_report;
mod data_location;
mod export;
mod file_dialogs;
mod fonts;
mod generation;
mod identity;
mod inline_edit;
mod request_log;
#[cfg(target_os = "linux")]
mod linux_startup;
mod local_site;
mod native_error;
mod native_files;
mod native_rpc;
#[cfg(all(target_os = "linux", feature = "portal-dialogs"))]
mod portal;
mod project_history;
mod project_location;
mod recent;
mod release;
mod shutdown;
mod system_open;
mod testing;
mod updates;
mod usage;
mod website_import;
mod web_reference;
#[cfg(target_os = "linux")]
mod temporary_searxng;
mod workspace;

use tauri::Manager;

fn main() {
    if !std::env::args().any(|arg| arg == "--gpui-backend") {
        let executable = match std::env::current_exe() {
            Ok(path) => path.with_file_name(if cfg!(windows) { "desegnos-gpui.exe" } else { "desegnos-gpui" }),
            Err(error) => { eprintln!("Desegnos could not find its editor: {error}"); std::process::exit(1); }
        };
        let mut command = std::process::Command::new(&executable);
        command.args(std::env::args_os().skip(1));
        #[cfg(target_os = "linux")]
        {
            // Apply before exec, when glibc reads allocator settings. Keep a
            // small number of arenas, and map large transient pixel buffers
            // independently so Home can release them. Never override a
            // caller's allocator configuration or edit the user's environment.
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
            command.env("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
            if std::env::var_os("DESEGNOS_HARDWARE_RENDERING").is_none() {
                command.env("LIBGL_ALWAYS_SOFTWARE", "1").env("GALLIUM_DRIVER", "llvmpipe");
            }
            let wayland = std::env::var_os("DESEGNOS_NATIVE_WAYLAND").is_some_and(|value| value == "1")
                && (std::env::var_os("WAYLAND_DISPLAY").is_some()
                    || std::env::var_os("WAYLAND_SOCKET").is_some());
            if wayland {
                command.env("GDK_BACKEND", "wayland").env("XDG_SESSION_TYPE", "wayland");
            } else {
                command.env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET")
                    .env("GDK_BACKEND", "x11").env("XDG_SESSION_TYPE", "x11");
            }
        }
        // The editor starts a separate backend when needed. On Linux the entry
        // point can become the editor, rather than keeping a second copy of the
        // desktop host and its libraries resident just to wait for its exit.
        #[cfg(target_os = "linux")]
        let error = {
            use std::os::unix::process::CommandExt;
            command.exec()
        };
        #[cfg(not(target_os = "linux"))]
        let error = match command.status() {
            Ok(status) => std::process::exit(status.code().unwrap_or(1)),
            Err(error) => error,
        };
        eprintln!("Desegnos could not start its GPUI editor ({}): {error}. Build both desktop packages with npm run build.", executable.display());
        std::process::exit(1);
    }
    crash_report::install_hook();
    #[cfg(target_os = "linux")]
    if let Err(error) = linux_startup::prepare() {
        eprintln!("Desegnos could not prepare its graphics startup: {error}");
        std::process::exit(1);
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::UpdateState::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            file_dialogs::note_missing_portal();
            let mut data = match data_location::start(app.handle()) {
                Ok(data) => data,
                Err(problem) => quit(&problem),
            };
            crash_report::start(data.path());
            let services = loop {
                match Services::initialize(app.handle(), data.path()) {
                    Ok(services) => break services,
                    Err(problem) => match data_location::recover(app.handle(), problem) {
                        Ok(next) => data = next,
                        Err(problem) => quit(&problem),
                    },
                }
            };
            app.manage(data);
            app.manage(web_reference::WebSearchState::default());
            app.manage(std::sync::Mutex::new(services.workspace));
            app.manage(std::sync::Mutex::new(services.exports));
            app.manage(std::sync::Mutex::new(local_site::LocalSite::default()));
            app.manage(std::sync::Mutex::new(
                website_import::WebsiteImportState::default(),
            ));
            app.manage(chatgpt::ChatgptState::initialize(
                services.settings.chatgpt_directory(),
            ));
            app.manage(std::sync::Mutex::new(services.settings));
            app.manage(std::sync::Mutex::new(services.generation));
            app.manage(std::sync::Mutex::new(services.identity));
            app.manage(std::sync::Mutex::new(inline_edit::InlineEditState::default()));
            shutdown::install(app.handle().clone())?;
            native_rpc::start(app.handle().clone());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Desegnos could not start its native application")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                crash_report::finish();
            }
        });
}

struct Services {
    workspace: workspace::Workspace,
    settings: ai_settings::AiSettingsStore,
    generation: generation::GenerationService,
    identity: identity::IdentityService,
    exports: export::ExportService,
}

impl Services {
    fn initialize(
        app: &tauri::AppHandle,
        data: &std::path::Path,
    ) -> Result<Self, data_location::Problem> {
        let workspace = workspace::Workspace::initialize(app, data.to_owned())
            .map_err(|error| data_location::Problem::error(data, error.as_ref()))?;
        let guard = workspace.switch_guard.clone();
        Ok(Self {
            settings: ai_settings::AiSettingsStore::initialize(data, guard.clone())
                .map_err(|_| data_location::Problem::unusable(data))?,
            generation: generation::GenerationService::initialize(data, guard.clone()),
            identity: identity::IdentityService::initialize(data, guard.clone()),
            exports: export::ExportService::initialize(data, guard),
            workspace,
        })
    }
}

fn quit(problem: &data_location::Problem) -> ! {
    crash_report::finish();
    eprintln!("{problem}");
    std::process::exit(1);
}
