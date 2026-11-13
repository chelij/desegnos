use crate::native_files::{LockExt, SMALL_RECORD_BYTES, lock_for_update, read_json};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

/// App-level settings, kept beside the project files. Older files only hold the default
/// project location; a missing start-page choice means the start page is shown.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    default_project_location: Option<PathBuf>,
    show_start_page: Option<bool>,
    editor_theme: Option<EditorTheme>,
    editor_layout: Option<EditorLayout>,
    /// The command palette's recent commands, newest first.
    recent_commands: Option<Vec<String>>,
    /// How plain Ctrl/Cmd+V pastes; a missing choice means Unlinked.
    paste_mode: Option<PasteMode>,
    /// The export folder chosen for each project, by project id.
    export_folders: Option<BTreeMap<String, String>>,
}

#[derive(ts_rs::TS, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLocationView {
    path: PathBuf,
    system_default: PathBuf,
    customized: bool,
}

#[derive(ts_rs::TS, Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum EditorTheme {
    #[default]
    System,
    Light,
    Dark,
}

/// How plain Ctrl/Cmd+V pastes. Unset means Unlinked; Ctrl+Shift+V always asks.
#[derive(ts_rs::TS, Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PasteMode {
    Linked,
    #[default]
    Unlinked,
}

#[derive(ts_rs::TS, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditorLayout {
    dock_width: f64,
    properties_height: f64,
    properties_collapsed: bool,
    layers_collapsed: bool,
    /// Relative heights of the dock sections, by panel key.
    #[serde(default)]
    panel_weights: BTreeMap<String, f64>,
    /// Dock sections the editor collapsed; History and Export start open.
    #[serde(default)]
    collapsed_panels: Vec<String>,
}
impl Default for EditorLayout {
    fn default() -> Self {
        Self {
            dock_width: 264.,
            properties_height: 504.,
            properties_collapsed: false,
            layers_collapsed: false,
            panel_weights: BTreeMap::new(),
            collapsed_panels: vec![],
        }
    }
}

const PANEL_KEYS: [&str; 4] = ["history", "export", "properties", "layers"];
/// The palette keeps a short list, so a stale or broken client cannot grow the settings file.
const RECENT_COMMANDS_LIMIT: usize = 6;
const RECENT_COMMAND_ID_CHARS: usize = 200;
/// The settings file keeps one export folder per project, so a broken client cannot grow it.
const EXPORT_FOLDERS_LIMIT: usize = 200;
const EXPORT_PATH_CHARS: usize = 4096;

#[derive(ts_rs::TS, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsView {
    show_start_page: bool,
    #[ts(optional)]
    editor_theme: Option<EditorTheme>,
    #[ts(optional)]
    editor_layout: Option<EditorLayout>,
    recent_commands: Vec<String>,
    #[ts(optional)]
    paste_mode: Option<PasteMode>,
    export_folders: BTreeMap<String, String>,
}

impl From<Settings> for AppSettingsView {
    fn from(settings: Settings) -> Self {
        Self {
            show_start_page: settings.show_start_page.unwrap_or(true),
            editor_theme: Some(settings.editor_theme.unwrap_or_default()),
            editor_layout: Some(settings.editor_layout.unwrap_or_default()),
            recent_commands: settings.recent_commands.unwrap_or_default(),
            paste_mode: settings.paste_mode,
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

/// Read, change and write the settings under one lock so two windows cannot drop each
/// other's choice.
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

#[tauri::command]
pub fn get_project_location(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
) -> Result<ProjectLocationView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<ProjectLocationView, String> {
        let state = state.locked();
        view(&state)
    })
}

#[tauri::command]
pub fn get_app_settings(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = read_settings(state.directory())?;
        Ok(settings.into())
    })
}

#[tauri::command]
pub fn set_show_start_page(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: bool,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.show_start_page = Some(value);
        })?;
        Ok(settings.into())
    })
}

#[tauri::command]
pub fn set_editor_theme(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: EditorTheme,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.editor_theme = Some(value);
        })?;
        Ok(settings.into())
    })
}

#[tauri::command]
pub fn set_editor_layout(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: EditorLayout,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        if !value.dock_width.is_finite()
            || !(200.0..=600.0).contains(&value.dock_width)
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

#[tauri::command]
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

#[tauri::command]
pub fn set_paste_mode(
    state: State<'_, Mutex<crate::workspace::Workspace>>,
    value: PasteMode,
) -> Result<AppSettingsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<AppSettingsView, String> {
        let state = state.locked();
        let settings = update_settings(state.directory(), |settings| {
            settings.paste_mode = Some(value);
        })?;
        Ok(settings.into())
    })
}

/// The export panel remembers the folder chosen for each project, as React keeps them in its
/// `desegnos.export-folders` preference; a project without one exports to Documents/Desegnos.
#[tauri::command]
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

#[tauri::command]
pub async fn pick_project_location(
    app: AppHandle,
) -> Result<Option<PathBuf>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            tauri::async_runtime::spawn_blocking(move || -> Result<Option<PathBuf>, String> {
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

#[tauri::command]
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
    fn layouts_saved_before_dock_preferences_still_load() {
        let layout: EditorLayout = serde_json::from_str(
            r#"{"dockWidth":340,"propertiesHeight":400,"propertiesCollapsed":true,"layersCollapsed":false}"#,
        )
        .unwrap();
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
                editor_theme: None,
                editor_layout: None,
                recent_commands: None,
                paste_mode: None,
                export_folders: None,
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
}
