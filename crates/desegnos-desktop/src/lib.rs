#![recursion_limit = "256"]

mod ai_access;
mod ai_job;
mod ai_settings;
mod browser_capture;
mod canvas_capture;
mod chatgpt;
mod clipboard;
mod crash_report;
mod data_location;
mod export;
mod file_dialogs;
mod fonts;
mod generation;
pub mod host;
mod identity;
pub mod doc_ops;
mod inline_edit;
mod mcp_parity;
mod mcp_parity_design;
mod mcp_parity_structure;
mod mcp_parity_workflow;
mod mcp_server;
mod mcp_tools;
pub mod mcp_ui_bridge;
mod request_log;
#[cfg(target_os = "linux")]
mod linux_startup;
mod local_site;
mod native_error;
mod native_files;
pub mod native_rpc;
#[cfg(all(target_os = "linux", feature = "portal-dialogs"))]
mod portal;
mod project_history;
mod project_location;
mod recent;
mod release;
mod shutdown;
mod system_open;
mod temporary_searxng;
mod testing;
mod updates;
mod usage;
mod web_reference;
mod website_import;
mod workspace;

use crate::host::{AppHandle, Manager};
pub use crate::canvas_capture::{document_selection_png, document_selection_raster_svg, document_selection_svg};
pub use crate::native_rpc::{InProcessReply, dispatch_in_process};

struct Services {
    workspace: workspace::Workspace,
    settings: ai_settings::AiSettingsStore,
    identity: identity::IdentityService,
    exports: export::ExportService,
}

impl Services {
    fn initialize(
        app: &AppHandle,
        data: &std::path::Path,
    ) -> Result<Self, data_location::Problem> {
        let workspace = workspace::Workspace::initialize(app, data.to_owned())
            .map_err(|error| data_location::Problem::error(data, error.as_ref()))?;
        let guard = workspace.switch_guard.clone();
        Ok(Self {
            settings: ai_settings::AiSettingsStore::initialize(data, guard.clone())
                .map_err(|_| data_location::Problem::unusable(data))?,
            identity: identity::IdentityService::initialize(data, guard.clone()),
            exports: export::ExportService::initialize(data, guard),
            workspace,
        })
    }
}

pub fn initialize_host(
    event_sink: Option<(
        std::sync::mpsc::Sender<(String, serde_json::Value)>,
        std::sync::Arc<dyn Fn() + Send + Sync>,
    )>,
) -> Result<AppHandle, String> {
    crash_report::install_hook();
    let app = AppHandle::new();
    if let Some((tx, wake)) = event_sink {
        app.set_event_sink(tx, wake);
    }
    native_rpc::register_event_app(&app);
    app.manage(updates::UpdateState::default());
    file_dialogs::note_missing_portal();
    let mut data = data_location::start(&app).map_err(|problem| problem.to_string())?;
    crash_report::start(data.path());
    let services = loop {
        match Services::initialize(&app, data.path()) {
            Ok(services) => break services,
            Err(problem) => match data_location::recover(&app, problem) {
                Ok(next) => data = next,
                Err(problem) => return Err(problem.to_string()),
            },
        }
    };
    let mcp_data_dir = data.path().to_path_buf();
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
    app.manage(std::sync::Mutex::new(services.identity));
    app.manage(std::sync::Mutex::new(inline_edit::InlineEditState::default()));
    app.manage(mcp_ui_bridge::McpUiBridge::default());
    app.manage(std::sync::Mutex::new(
        mcp_parity_structure::McpClipboardState::default(),
    ));
    app.manage(std::sync::Mutex::new(
        mcp_server::McpServerState::initialize(&app, mcp_data_dir),
    ));
    let _ = shutdown::install(app.clone());
    Ok(app)
}

pub fn shutdown_host(app: &AppHandle) {
    shutdown::finish(app);
}

pub fn run_stdio_backend() {
    #[cfg(target_os = "linux")]
    if let Err(error) = linux_startup::prepare() {
        eprintln!("Desegnos could not prepare its graphics startup: {error}");
        std::process::exit(1);
    }
    let app = match initialize_host(None) {
        Ok(app) => app,
        Err(problem) => {
            crash_report::finish();
            eprintln!("{problem}");
            std::process::exit(1);
        }
    };
    native_rpc::run_blocking(app);
}
