use crate::native_files::{LockExt, SMALL_RECORD_BYTES, lock_for_update, read_json};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use crate::host::{AppHandle, State};
use uuid::Uuid;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    default_project_location: Option<PathBuf>,
    show_start_page: Option<bool>,
    diagnostics_opt_in: Option<bool>,
    editor_theme: Option<EditorTheme>,
    editor_ui_scale: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_search: Option<crate::web_reference::SearchPreferences>,
    editor_layout: Option<EditorLayout>,
    recent_commands: Option<Vec<String>>,
    paste_mode: Option<PasteMode>,
    request_enter_sends: Option<bool>,
    export_folders: Option<BTreeMap<String, String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLocationView {
    path: PathBuf,
    system_default: PathBuf,
    customized: bool,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum EditorTheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PasteMode {
    Linked,
    #[default]
    Unlinked,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorLayout {
    dock_width: f64,
    #[serde(default = "default_code_width")]
    code_width: f64,
    properties_height: f64,
    properties_collapsed: bool,
    layers_collapsed: bool,
    #[serde(default)]
    panel_weights: BTreeMap<String, f64>,
    #[serde(default)]
    collapsed_panels: Vec<String>,
}
fn default_code_width() -> f64 {
    480.
}

impl Default for EditorLayout {
    fn default() -> Self {
        Self {
            dock_width: 264.,
            code_width: default_code_width(),
            properties_height: 504.,
            properties_collapsed: false,
            layers_collapsed: false,
            panel_weights: BTreeMap::new(),
            collapsed_panels: vec![],
        }
    }
}

const PANEL_KEYS: [&str; 4] = ["history", "export", "properties", "layers"];
const RECENT_COMMANDS_LIMIT: usize = 6;
const RECENT_COMMAND_ID_CHARS: usize = 200;
const EXPORT_FOLDERS_LIMIT: usize = 200;
const EXPORT_PATH_CHARS: usize = 4096;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsView {
    show_start_page: bool,
    diagnostics_opt_in: Option<bool>,
    editor_theme: Option<EditorTheme>,
    editor_ui_scale: Option<u16>,
    editor_layout: Option<EditorLayout>,
    recent_commands: Vec<String>,
    paste_mode: Option<PasteMode>,
    request_enter_sends: bool,
    export_folders: BTreeMap<String, String>,
}

impl From<Settings> for AppSettingsView {
    fn from(settings: Settings) -> Self {
        Self {
            show_start_page: settings.show_start_page.unwrap_or(true),
            diagnostics_opt_in: settings.diagnostics_opt_in,
            editor_theme: Some(settings.editor_theme.unwrap_or_default()),
            editor_ui_scale: settings.editor_ui_scale,
            editor_layout: Some(settings.editor_layout.unwrap_or_default()),
            recent_commands: settings.recent_commands.unwrap_or_default(),
            paste_mode: settings.paste_mode,
            request_enter_sends: settings.request_enter_sends.unwrap_or(true),
            export_folders: settings.export_folders.unwrap_or_default(),
        }
    }
}

pub fn default_from_documents(documents: &Path) -> PathBuf {
    documents.join("Desegnos")
}

fn read_settings(directory: &Path) -> Result<Settings, String> {
    let path = directory.join("project-settings.json");
    if !path.exists() {
        return Ok(Settings::default());
    }
    read_json(&path, SMALL_RECORD_BYTES, "project settings file")
}

fn update_settings(
    directory: &Path,
    change: impl FnOnce(&mut Settings),
) -> Result<Settings, String> {
    let _lock = lock_for_update(&directory.join("project-settings.lock"), "project settings")?;
    let mut settings = read_settings(directory)?;
    change(&mut settings);
    let json = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
    desegnos_storage::write_text(&directory.join("project-settings.json"), &json)
        .map_err(|e| e.to_string())?;
    Ok(settings)
}

pub(crate) fn read_web_search(directory: &Path) -> Result<crate::web_reference::SearchPreferences, String> {
    Ok(read_settings(directory)?.web_search.unwrap_or_default())
}

pub(crate) fn write_web_search(
    directory: &Path,
    preferences: crate::web_reference::SearchPreferences,
) -> Result<(), String> {
    update_settings(directory, |settings| settings.web_search = Some(preferences))?;
    Ok(())
}

pub fn is_diagnostics_enabled(directory: &Path) -> bool {
    read_settings(directory).is_ok_and(|settings| settings.diagnostics_opt_in == Some(true))
}

pub fn read(directory: &Path, default: &Path) -> Result<PathBuf, String> {
    let settings = read_settings(directory)?;
    let path = settings
        .default_project_location
        .unwrap_or_else(|| default.to_owned());
    validate(&path)?;
    Ok(path)
}

fn validate(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path.as_os_str().len() > 4096
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("Choose a folder for your projects.".into());
    }
    Ok(())
}

fn view(state: &crate::workspace::Workspace) -> Result<ProjectLocationView, String> {
    let path = read(state.directory(), state.system_project_location())?;
    Ok(ProjectLocationView {
        customized: path != state.system_project_location(),
        path,
        system_default: state.system_project_location().to_owned(),
    })
}

fn update_app_settings(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    change: impl FnOnce(&mut Settings),
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        Ok(update_settings(state.directory(), change)?.into())
    })
}

pub fn get_project_location(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
) -> Result<ProjectLocationView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<ProjectLocationView, String> {
        let state = state.locked();
        view(&state)
    })
}

pub fn get_app_settings(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = read_settings(state.directory())?;
        Ok(settings.into())
    })
}

pub fn set_show_start_page(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: bool,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    update_app_settings(state, |settings| settings.show_start_page = Some(value))
}

pub fn set_diagnostics_opt_in(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: bool,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.diagnostics_opt_in = Some(value);
        })?;
        crate::crash_report::set_enabled(state.directory(), value);
        Ok(settings.into())
    })
}

pub fn set_request_enter_sends(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: bool,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    update_app_settings(state, |settings| settings.request_enter_sends = Some(value))
}

pub fn set_editor_theme(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: EditorTheme,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    update_app_settings(state, |settings| settings.editor_theme = Some(value))
}

pub fn set_editor_ui_scale(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: Option<u16>,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        if !matches!(value, None | Some(90 | 110 | 125 | 150)) {
            return Err("Choose an available interface size.".into());
        }
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.editor_ui_scale = value;
        })?;
        Ok(settings.into())
    })
}

pub fn set_editor_layout(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: EditorLayout,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        if !value.dock_width.is_finite()
            || !(200.0..=600.0).contains(&value.dock_width)
            || !(260.0..=840.0).contains(&value.code_width)
            || !value.properties_height.is_finite()
            || !(100.0..=800.0).contains(&value.properties_height)
        {
            return Err("Choose a valid editor panel size.".into());
        }
        if value.panel_weights.iter().any(|(key, weight)| {
            !PANEL_KEYS.contains(&key.as_str()) || !weight.is_finite() || *weight <= 0.
        }) || value
            .collapsed_panels
            .iter()
            .any(|key| !PANEL_KEYS.contains(&key.as_str()))
        {
            return Err("Choose a valid editor panel layout.".into());
        }
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.editor_layout = Some(value);
        })?;
        Ok(settings.into())
    })
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ElementRequestDraft {
    text: String,
    size: Uuid,
    offset: Option<[f64; 2]>,
}

type ElementRequestDrafts = BTreeMap<String, ElementRequestDraft>;

fn request_draft_key(size: Uuid, id: Uuid) -> String {
    format!("{size}/{id}")
}

fn read_request_drafts(path: &Path) -> Result<ElementRequestDrafts, String> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    // The old file used a bare hook UUID and stored its layout in the value.
    // Convert it in memory; do not rewrite the user's file simply by opening it.
    let raw: ElementRequestDrafts = read_json(path, SMALL_RECORD_BYTES, "request drafts file")?;
    let mut drafts = ElementRequestDrafts::new();
    for (key, draft) in raw {
        let id = if let Some((size, id)) = key.split_once('/') {
            if Uuid::parse_str(size).ok() != Some(draft.size) {
                return Err("Request draft layout identity does not match its saved layout.".into());
            }
            Uuid::parse_str(id)
        } else {
            Uuid::parse_str(&key)
        }.map_err(|_| "Invalid saved request draft identity.".to_string())?;
        // Prefer the explicit composite entry if both formats coexist.
        let qualified = request_draft_key(draft.size, id);
        if key == qualified || !drafts.contains_key(&qualified) {
            drafts.insert(qualified, draft);
        }
    }
    Ok(drafts)
}

fn element_drafts_path(
    state: &crate::workspace::Workspace,
    project_id: Uuid,
    owner_id: Option<Uuid>,
) -> Result<PathBuf, String> {
    let owner = state.request_owner()?;
    if state.project()?.id != project_id || owner_id.is_some_and(|expected| expected != owner) {
        return Err("The active project file or alternative changed.".into());
    }
    // Old request-drafts-{projectId}.json has no way to identify its file or
    // alternative. Keep it intact rather than choosing an owner silently.
    Ok(state.directory().join(format!("request-drafts-{project_id}-{owner}.json")))
}

pub fn get_element_request_drafts(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    project_id: Uuid,
    owner_id: Option<Uuid>,
) -> Result<ElementRequestDrafts, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| {
        let state = state.locked();
        let path = element_drafts_path(&state, project_id, owner_id)?;
        read_request_drafts(&path)
    })
}

pub fn set_element_request_draft(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    project_id: Uuid,
    element_id: Uuid,
    owner_id: Option<Uuid>,
    value: ElementRequestDraft,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| {
        let state = state.locked();
        let path = element_drafts_path(&state, project_id, owner_id)?;
        let _lock = lock_for_update(&path.with_extension("lock"), "request drafts")?;
        let mut drafts = read_request_drafts(&path)?;
        if value.text.is_empty() && value.offset.is_none() {
            drafts.remove(&request_draft_key(value.size, element_id));
        } else {
            drafts.insert(request_draft_key(value.size, element_id), value);
        }
        crate::native_files::write_json(&path, &drafts, SMALL_RECORD_BYTES, "request drafts file")
    })
}

pub fn set_recent_commands(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: Vec<String>,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        if value.len() > RECENT_COMMANDS_LIMIT
            || value
                .iter()
                .any(|id| id.is_empty() || id.chars().count() > RECENT_COMMAND_ID_CHARS)
        {
            return Err("Choose valid recent commands.".into());
        }
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.recent_commands = Some(value);
        })?;
        Ok(settings.into())
    })
}

pub fn set_paste_mode(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: PasteMode,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    update_app_settings(state, |settings| settings.paste_mode = Some(value))
}

pub fn set_export_folders(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: BTreeMap<String, String>,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        if value.len() > EXPORT_FOLDERS_LIMIT
            || value.iter().any(|(id, path)| {
                Uuid::parse_str(id).is_err()
                    || path.is_empty()
                    || path.chars().count() > EXPORT_PATH_CHARS
            })
        {
            return Err("Choose valid export folders.".into());
        }
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.export_folders = Some(value);
        })?;
        Ok(settings.into())
    })
}

pub async fn pick_project_location(
    app: AppHandle,
) -> Result<Option<PathBuf>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            crate::host::async_runtime::spawn_blocking(move || -> Result<Option<PathBuf>, String> {
                let Some(picked) = crate::file_dialogs::picked(
                    app.dialog()
                        .file()
                        .set_title("Choose project location")
                        .blocking_pick_folder(),
                )?
                else {
                    return Ok(None);
                };
                picked.into_path().map(Some).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        })
        .await
}

pub fn set_project_location(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    path: Option<PathBuf>,
) -> Result<ProjectLocationView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation.run(
        || -> Result<ProjectLocationView, String> {
            let state = state.locked();
            if let Some(path) = &path {
                validate(path)?;
                if !path.is_dir() {
                    return Err("Choose an existing parent folder.".into());
                }
            }
            update_settings(state.directory(), |settings| {
                settings.default_project_location = path;
            })?;
            view(&state)
        },
    )
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_project_location.rs"));

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_draft_file_upgrades_bare_keys_and_separates_same_hook_by_layout() {
        let root = std::env::temp_dir().join(format!("desegnos-draft-migration-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("drafts.json");
        let hook = Uuid::new_v4(); let desktop = Uuid::new_v4(); let phone = Uuid::new_v4();
        let original = serde_json::json!({
            (hook.to_string()): {"text":"Desktop draft","size":desktop,"offset":null},
            (request_draft_key(phone, hook)): {"text":"Phone draft","size":phone,"offset":[1.,2.]},
        });
        let bytes = serde_json::to_vec(&original).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let stored = read_request_drafts(&path).unwrap();
        assert_eq!(stored[&request_draft_key(desktop,hook)].text, "Desktop draft");
        assert_eq!(stored[&request_draft_key(phone,hook)].text, "Phone draft");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "Opening does not rewrite the existing file");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn layouts_saved_before_dock_preferences_still_load() {
        let layout: EditorLayout = serde_json::from_str(
            r#"{"dockWidth":340,"propertiesHeight":400,"propertiesCollapsed":true,"layersCollapsed":false}"#,
        )
        .unwrap();
        assert_eq!(layout.code_width, default_code_width());
        assert!(layout.panel_weights.is_empty());
        assert!(layout.collapsed_panels.is_empty());
    }
    #[test]
    fn documents_default_and_persisted_override_and_reset() {
        let root =
            std::env::temp_dir().join(format!("desegnos-locations-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let default = default_from_documents(&root.join("Documents"));
        assert_eq!(
            read(&root, &default).unwrap(),
            root.join("Documents/Desegnos")
        );
        let settings = root.join("project-settings.json");
        std::fs::write(
            &settings,
            serde_json::to_vec(&Settings {
                default_project_location: Some(root.clone()),
                show_start_page: None,
                diagnostics_opt_in: None,
                editor_theme: None,
                editor_ui_scale: None,
                web_search: None,
                editor_layout: None,
                recent_commands: None,
                paste_mode: None,
                export_folders: None,
                request_enter_sends: None,
            })
            .unwrap(),
        )
        .unwrap();
        assert_eq!(read(&root, &default).unwrap(), root);
        std::fs::write(&settings, b"{\"defaultProjectLocation\":null}").unwrap();
        assert_eq!(read(&root, &default).unwrap(), default);
        std::fs::write(
            &settings,
            b"{\"defaultProjectLocation\":null,\"showStartPage\":false}",
        )
        .unwrap();
        assert!(!read_settings(&root).unwrap().show_start_page.unwrap());
        update_settings(&root, |settings| settings.show_start_page = Some(true)).unwrap();
        let reread = read_settings(&root).unwrap();
        assert_eq!(reread.show_start_page, Some(true));
        assert!(
            reread.default_project_location.is_none(),
            "the location stays unset"
        );
        update_settings(&root, |settings| {
            settings.editor_theme = Some(EditorTheme::Dark)
        })
        .unwrap();
        update_settings(&root, |settings| settings.show_start_page = Some(false)).unwrap();
        let reread = read_settings(&root).unwrap();
        assert_eq!(reread.editor_theme, Some(EditorTheme::Dark));
        assert_eq!(reread.show_start_page, Some(false));
        std::fs::write(&settings, b"broken").unwrap();
        assert!(read(&root, &default).is_err());
        assert_eq!(std::fs::read(&settings).unwrap(), b"broken");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn diagnostics_opt_in_is_off_by_default_and_persists_explicit_choices() {
        let root =
            std::env::temp_dir().join(format!("desegnos-diag-opt-in-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        assert!(!is_diagnostics_enabled(&root));
        assert_eq!(read_settings(&root).unwrap().diagnostics_opt_in, None);

        let enabled = update_settings(&root, |s| s.diagnostics_opt_in = Some(true)).unwrap();
        assert_eq!(enabled.diagnostics_opt_in, Some(true));
        assert!(is_diagnostics_enabled(&root));

        let disabled = update_settings(&root, |s| s.diagnostics_opt_in = Some(false)).unwrap();
        assert_eq!(disabled.diagnostics_opt_in, Some(false));
        assert!(!is_diagnostics_enabled(&root));
        std::fs::remove_dir_all(root).unwrap();
    }
}
