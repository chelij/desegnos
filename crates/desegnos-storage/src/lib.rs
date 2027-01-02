mod checkpoint_queue;
pub mod identity_source;
pub mod project_db;
pub mod project_folder;
pub mod project_parts;
pub mod request_zip;
mod source_files;
pub mod system_tools;
pub mod website_export;
pub mod website_snapshot;
pub use checkpoint_queue::{CheckpointQueue, CheckpointStatus};
use desegnos_core::{Error, Result};
pub use identity_source::{
    IdentitySource, IdentitySourceAsset, IdentitySourceFile, SkipReason, SkippedFile,
    collect_identity_source, identity_source_from_files,
};
pub use project_db::{
    AutosaveProject, AutosaveSummary, BranchSummary, CompactReport, FileStamp, LoadedProject,
    ProjectDatabase, ProjectHistoryView, SaveFailure, SaveFailureKind, VersionSummary,
    load_project, read_autosave, read_autosave_summary, remove_project_files,
};
pub use project_folder::{create_project_folder, project_in_folder, sanitize_project_name};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
pub use website_export::{
    WrittenWebsiteExport, read_export_folder, write_export_into, write_export_named,
};
pub use website_snapshot::{
    WebsitePage, WebsiteSnapshot, new_import_folder, write_website_snapshot,
};

pub const PROJECT_FILE_EXTENSIONS: [&str; 1] = ["desegnos"];

pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        let cleaned = format!(r"\\{unc}");
        if cleaned.len() < 248 {
            return PathBuf::from(cleaned);
        }
    } else if let Some(rest) = raw.strip_prefix(r"\\?\")
        && rest.len() < 248
    {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

pub fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

pub fn humanize_io_error(error: &std::io::Error) -> String {
    #[cfg(windows)]
    if error.raw_os_error() == Some(32) {
        return "This file is currently in use by another program. Close it and try again.".into();
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => "The file or folder could not be found.".into(),
        std::io::ErrorKind::PermissionDenied => {
            "Permission was denied while accessing this file. Check folder permissions or close other apps using it."
                .into()
        }
        std::io::ErrorKind::AlreadyExists => "A file or folder with that name already exists.".into(),
        std::io::ErrorKind::InvalidInput => "The file path or name is not valid.".into(),
        std::io::ErrorKind::WriteZero | std::io::ErrorKind::UnexpectedEof => {
            "Could not finish reading or writing the file.".into()
        }
        _ => "A filesystem error occurred while accessing this file.".into(),
    }
}

pub(crate) fn io(error: impl std::fmt::Display) -> Error {
    let raw = error.to_string();
    if raw.contains("(os error 32)") {
        return Error(
            "This file is currently in use by another program. Close it and try again.".into(),
        );
    }
    if raw.contains("(os error 2)") || raw.contains("No such file or directory") {
        return Error("The file or folder could not be found.".into());
    }
    if raw.contains("(os error 5)") || raw.contains("Permission denied") || raw.contains("Access is denied") {
        return Error(
            "Permission was denied while accessing this file. Check folder permissions or close other apps using it."
                .into(),
        );
    }
    if raw.contains("readonly database") {
        return Error("This project file is read-only and cannot be modified.".into());
    }
    if raw.contains("database is locked") || raw.contains("database table is locked") {
        return Error("This project file is busy in another process. Try again in a moment.".into());
    }
    if raw.contains("database disk image is malformed") || raw.contains("file is not a database") {
        return Error("This file is not a valid Desegnos project or is damaged.".into());
    }
    if raw.contains("(os error ") {
        return Error("A filesystem error occurred while accessing this file.".into());
    }
    Error(raw)
}

pub(crate) fn ensure(condition: bool, message: impl Into<String>) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error(message.into()))
    }
}

pub fn write_text(path: &Path, text: &str) -> Result<()> {
    atomic_write(
        path,
        |file| file.write_all(text.as_bytes()).map_err(io),
        true,
    )
}

fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<()>,
    backup: bool,
) -> Result<()> {
    atomic_write_unsynced(path, write, backup)?;
    sync_parent(path)
}

fn atomic_write_unsynced(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<()>,
    backup: bool,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let temporary = parent.join(format!(".desegnos-{}.tmp", uuid::Uuid::new_v4()));
    let operation = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(io)?;
        write(&mut file)?;
        file.sync_all().map_err(io)?;
        drop(file);
        if backup && path.exists() {
            backup_file(path)?;
        }
        rename_with_retry(&temporary, path).map_err(|e| Error(humanize_io_error(&e)))
    })();
    match operation {
        Err(error) => {
            if let Err(cleanup) = fs::remove_file(&temporary)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                return Err(Error(format!(
                    "{error}; temporary file cleanup failed: {cleanup}"
                )));
            }
            Err(error)
        }
        result => result,
    }
}

fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0u32;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => {
                let transient = {
                    #[cfg(windows)]
                    {
                        error.raw_os_error() == Some(32)
                            || error.kind() == std::io::ErrorKind::PermissionDenied
                    }
                    #[cfg(not(windows))]
                    {
                        false
                    }
                };
                if transient && attempt < 5 {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10 * (1u64 << (attempt - 1))));
                    continue;
                }
                return Err(error);
            }
        }
    }
}

fn backup_file(path: &Path) -> Result<()> {
    let previous = path.with_file_name(format!(
        "{}.previous",
        path.file_name()
            .ok_or_else(|| Error("Invalid filename.".into()))?
            .to_string_lossy()
    ));
    atomic_write(
        &previous,
        |backup| {
            std::io::copy(&mut File::open(path).map_err(io)?, backup).map_err(io)?;
            Ok(())
        },
        false,
    )
}

fn sync_parent(path: &Path) -> Result<()> {
    sync_directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )
}

fn sync_directory(directory: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(directory).map_err(io)?.sync_all().map_err(io)?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}
