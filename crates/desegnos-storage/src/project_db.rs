use crate::ensure;
use crate::project_parts::{self, PartData};
use desegnos_core::{
    Command, Element, Error, ExportRecord, Page, Project, Result, digest,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, config::DbConfig, params, types::{Value as SqlValue, ValueRef}};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const FORMAT_VERSION: u32 = 1;
pub const FORMAT: &str = "desegnos";
pub const DEFAULT_BRANCH: &str = "Main";
pub const AUTOSAVE_BRANCH: &str = "__autosave";
const RECOVERY_LABEL: &str = "Unsaved changes";
const MIGRATION_SOURCE_PREFIX: &str = "migration-source-version:";
pub const AMEND_WINDOW_MS: i64 = 5_000;
const MAX_LABEL_CHARS: usize = 120;
pub const MAX_BRANCH_CHARS: usize = 60;
const DAY_MS: i64 = 86_400_000;

const SCHEMA: &str = "
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS blobs(hash TEXT PRIMARY KEY, kind TEXT NOT NULL, bytes BLOB NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS versions(
    id INTEGER PRIMARY KEY,
    parent INTEGER REFERENCES versions(id),
    branch TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    label TEXT NOT NULL,
    manifest BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS branches(name TEXT PRIMARY KEY, head INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS head(branch TEXT PRIMARY KEY, version INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS versions_branch ON versions(branch);
CREATE INDEX IF NOT EXISTS versions_parent ON versions(parent);
";

use crate::io;

pub fn now_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
        Err(error) => -i64::try_from(error.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

fn project_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| crate::PROJECT_FILE_EXTENSIONS.contains(&extension))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub project_id: Uuid,
    pub version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveFailureKind {
    Changed,
    DifferentProject,
    Unreadable,
    InvalidProject,
    Io,
}

#[derive(Clone, Debug)]
pub struct SaveFailure {
    pub kind: SaveFailureKind,
    pub message: String,
    pub expected: Option<FileStamp>,
    pub actual: Option<FileStamp>,
}

impl std::fmt::Display for SaveFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SaveFailure {}

impl SaveFailure {
    pub fn new(kind: SaveFailureKind, message: impl Into<String>) -> Box<Self> {
        Box::new(Self {
            kind,
            message: message.into(),
            expected: None,
            actual: None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct LoadedProject {
    pub project: Project,
    pub source_schema: u32,
    pub source_manifest: Option<String>,
    pub branch: String,
    pub version: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct AutosaveProject {
    pub project: Project,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutosaveSummary {
    pub project_id: Uuid,
    pub name: String,
    pub revision: u64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct VersionSummary {
    pub id: i64,
    pub parent: Option<i64>,
    pub branch: String,
    pub label: String,
    pub created_at: i64,
    pub head: bool,
}

#[derive(Clone, Debug)]
pub struct BranchSummary {
    pub name: String,
    pub head: i64,
    pub current: bool,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct ProjectHistoryView {
    pub branch: String,
    pub primary_branch: String,
    pub branches: Vec<BranchSummary>,
    pub versions: Vec<VersionSummary>,
}

#[derive(Clone, Debug)]
pub struct CompactReport {
    pub removed_versions: usize,
    pub removed_blobs: usize,
}

#[derive(Clone, Debug)]
struct VersionRow {
    id: i64,
    parent: Option<i64>,
    branch: String,
    created_at: i64,
    label: String,
    manifest: Vec<u8>,
}

const MAX_AUTOSAVE_CACHE_BYTES: usize = 4 * 1024 * 1024;

struct CachedBoundary {
    metadata_json: Arc<[u8]>,
    hash: String,
    layout_artwork: Vec<BoundaryArtworkWitness>,
}

enum BoundaryArtworkWitness {
    MetadataOnly,
    Legacy(std::sync::Weak<Vec<Element>>),
}

impl BoundaryArtworkWitness {
    fn read(layout: &desegnos_core::PageSize) -> Self {
        match layout.artwork() {
            desegnos_core::LayoutArtwork::Compatibility {roots,..} if !roots.is_empty() =>
                Self::Legacy(roots.witness()),
            _ => Self::MetadataOnly,
        }
    }

    fn matches(&self, layout: &desegnos_core::PageSize) -> bool {
        match (self,layout.artwork()) {
            (Self::Legacy(previous), desegnos_core::LayoutArtwork::Compatibility {roots,..}) =>
                roots.matches_witness(previous),
            (Self::MetadataOnly, desegnos_core::LayoutArtwork::Document(_)) => true,
            (Self::MetadataOnly, desegnos_core::LayoutArtwork::Compatibility {roots,..}) => roots.is_empty(),
            (Self::Legacy(_), desegnos_core::LayoutArtwork::Document(_)) => false,
        }
    }
}

type AutosaveCache = BTreeMap<Uuid, CachedBoundary>;

pub struct ProjectDatabase {
    path: PathBuf,
    #[cfg(unix)]
    file_identity: (u64, u64),
    _lock: Arc<File>,
    connection: Connection,
    autosave_cache: RefCell<AutosaveCache>,
    saved_schema: Cell<Option<(i64, u32)>>,
    preserve_checkpoint: Cell<bool>,
}

impl ProjectDatabase {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_for_reading_head(path, false)
    }

    pub fn open_preserving_checkpoint(path: &Path) -> Result<Self> {
        Self::open_for_reading_head(path, true)
    }

    fn open_for_reading_head(path: &Path, preserve_checkpoint: bool) -> Result<Self> {
        ensure(
            project_extension(path),
            "Project files must use .desegnos.".to_string(),
        )?;
        let path = resolve_project_path(path)?;
        let database = Self::connect(path)?;
        if preserve_checkpoint {
            database.configure_close_checkpoint(false)?;
        }
        database.verify()?;
        Ok(database)
    }

    pub fn configure_close_checkpoint(&self, fold: bool) -> Result<()> {
        let preserve = !fold;
        if self.preserve_checkpoint.get() != preserve {
            self.connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, preserve)
                .map_err(io)?;
            self.preserve_checkpoint.set(preserve);
        }
        Ok(())
    }

    pub fn create(path: &Path, project: &Project, now: i64) -> Result<Self> {
        Self::create_database(path, |database| database.initialize(project, now))
    }

    pub fn create_with_private_history(
        path: &Path,
        project: &Project,
        now: i64,
        source: &Self,
    ) -> Result<Self> {
        let (base, versions) = private_timeline(&source.connection)?;
        if versions.is_empty() {
            return Self::create(path, project, now);
        }
        let base_project = project_from_manifest(&source.connection, &base.manifest)?;
        Self::create_database(path, |database| {
            database.connection.execute_batch(SCHEMA).map_err(io)?;
            let transaction = database.connection.unchecked_transaction().map_err(io)?;
            initialize_tables(&transaction, &base_project, base.created_at)?;
            save_with_private_in(
                &transaction,
                project,
                &[],
                None,
                now,
                true,
                false,
                Some(source),
            )?;
            transaction.commit().map_err(io)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_preserving_history(
        path: &Path,
        source: &Self,
        project: &Project,
        labels: &[String],
        label: Option<&str>,
        now: i64,
        private_history: Option<&Self>,
    ) -> Result<(Self, VersionSummary)> {
        project.validate()?;
        let mut saved_summary: Option<VersionSummary> = None;
        let database = Self::create_database(path, |database| {
            database.connection.execute_batch(SCHEMA).map_err(io)?;
            database
                .connection
                .execute_batch("PRAGMA foreign_keys = OFF;")
                .map_err(io)?;
            let copy_res = (|| -> Result<VersionSummary> {
                let read_tx = rusqlite::Transaction::new_unchecked(
                    &source.connection,
                    rusqlite::TransactionBehavior::Deferred,
                )
                .map_err(io)?;
                let write_tx = rusqlite::Transaction::new_unchecked(
                    &database.connection,
                    rusqlite::TransactionBehavior::Immediate,
                )
                .map_err(io)?;
                copy_history_tables(&read_tx, &write_tx)?;
                drop(read_tx);
                let summary = save_after_history_copy(
                    &write_tx,
                    project,
                    labels,
                    label,
                    now,
                    private_history,
                )?;
                write_tx.commit().map_err(io)?;
                Ok(summary)
            })();
            database
                .connection
                .execute_batch("PRAGMA foreign_keys = ON;")
                .map_err(io)?;
            let summary = copy_res?;
            let fk_violation: Option<String> = database
                .connection
                .query_row("PRAGMA foreign_key_check;", [], |row| row.get(0))
                .optional()
                .map_err(io)?;
            ensure(
                fk_violation.is_none(),
                "Copied project history failed integrity check.".to_string(),
            )?;
            checkpoint_wal_if_active(&database.connection)?;
            saved_summary = Some(summary);
            Ok(())
        })?;
        Ok((
            database,
            saved_summary.ok_or_else(|| Error("Save As did not record a version summary.".into()))?,
        ))
    }

    fn create_database(
        path: &Path,
        initialize: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<Self> {
        ensure(
            project_extension(path),
            "Project files must use .desegnos.".to_string(),
        )?;
        let requested_parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(requested_parent).map_err(io)?;
        let path = resolve_project_path(path)?;
        ensure(
            !path.exists(),
            "A file with that name already exists. Choose a new name.".to_string(),
        )?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let created = options.open(&path).map_err(io)?;
        created.sync_all().map_err(io)?;
        drop(created);
        let database = Self::connect(path)?;
        if let Err(error) = initialize(&database) {
            let path = database.path.clone();
            drop(database);
            if let Err(cleanup) = fs::remove_file(path) {
                return Err(Error(format!(
                    "{error}; incomplete project cleanup failed: {cleanup}"
                )));
            }
            return Err(error);
        }
        Ok(database)
    }

    fn connect(path: PathBuf) -> Result<Self> {
        let lock = acquire_lock(&path)?;
        #[cfg(unix)]
        let file_identity = file_identity(&path)?;
        let connection = open_connection(&path, ConnectionMode::Durable)?;
        Ok(Self {
            path,
            #[cfg(unix)]
            file_identity,
            _lock: Arc::new(lock),
            connection,
            autosave_cache: RefCell::default(),
            saved_schema: Cell::default(),
            preserve_checkpoint: Cell::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn matches_open_path(&self, canonical: &Path) -> Result<bool> {
        #[cfg(unix)]
        {
            let same_name = canonical == self.path;
            let same_file = file_identity(canonical)? == self.file_identity;
            if (same_name && !same_file)
                || (!same_name
                    && same_file
                    && file_identity(&self.path).ok() != Some(self.file_identity))
            {
                return Err(Error(format!(
                    "The open project file at {} was moved or replaced. Save your work as a new file if needed, then close the open project before trying again.",
                    self.path.display()
                )));
            }
            Ok(same_file)
        }
        #[cfg(not(unix))]
        Ok(canonical == self.path)
    }

    fn initialize(&self, project: &Project, now: i64) -> Result<()> {
        project.validate()?;
        self.connection.execute_batch(SCHEMA).map_err(io)?;
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        initialize_tables(&transaction, project, now)?;
        transaction.commit().map_err(io)?;
        Ok(())
    }

    fn verify(&self) -> Result<()> {
        let format = meta(&self.connection, "format")
            .map_err(|_| Error("This file is not a Desegnos project.".into()))?;
        ensure(
            format.as_deref() == Some(FORMAT),
            "This file is not a Desegnos project.".to_string(),
        )?;
        let version = meta(&self.connection, "format_version")?
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or_else(|| Error("This project has no format version.".into()))?;
        ensure(
            version == FORMAT_VERSION,
            "This project file was made by another version of Desegnos.".to_string(),
        )?;
        self.project_id()?;
        current_head(&self.connection)?;
        Ok(())
    }

    pub fn project_id(&self) -> Result<Uuid> {
        meta(&self.connection, "project_id")?
            .and_then(|value| Uuid::parse_str(&value).ok())
            .ok_or_else(|| Error("This project has no identity.".into()))
    }

    pub fn stamp(&self) -> Result<FileStamp> {
        self.stamp_with_branch().map(|(stamp, _)| stamp)
    }

    pub fn stamp_with_branch(&self) -> Result<(FileStamp, String)> {
        let (branch, version) = current_head(&self.connection)?;
        Ok((FileStamp {
            project_id: self.project_id()?,
            version,
        }, branch))
    }

    pub fn saved_manifest_anchor(&self, expected: &FileStamp) -> Result<String> {
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        let (branch, version) = current_head(&transaction)?;
        let id = meta(&transaction, "project_id")?.and_then(|raw| Uuid::parse_str(&raw).ok());
        ensure(
            id == Some(expected.project_id) && version == expected.version,
            "The saved version changed before its migration was prepared.",
        )?;
        let previous = version_row(&transaction, version)?.ok_or_else(|| {
            Error(format!("The saved version on {branch} is missing."))
        })?;
        Ok(digest(&previous.manifest))
    }

    pub fn head_version(&self) -> Result<i64> {
        Ok(current_head(&self.connection)?.1)
    }

    pub fn branch(&self) -> Result<String> {
        Ok(current_head(&self.connection)?.0)
    }

    pub fn record_export(&self, record: &ExportRecord) -> Result<()> {
        let (branch, _) = current_head(&self.connection)?;
        record_export_meta(&self.connection, &branch, record)
    }

    pub(crate) fn checkpoint_writer(&self) -> Result<Self> {
        let connection = open_connection(&self.path, ConnectionMode::Checkpoint)?;
        connection
            .busy_timeout(std::time::Duration::from_millis(500))
            .map_err(io)?;
        Ok(Self {
            path: self.path.clone(),
            #[cfg(unix)]
            file_identity: self.file_identity,
            _lock: Arc::clone(&self._lock),
            connection,
            autosave_cache: RefCell::new(AutosaveCache::new()),
            saved_schema: Cell::new(self.saved_schema.get()),
            preserve_checkpoint: Cell::default(),
        })
    }

    pub fn load(&self) -> Result<LoadedProject> {
        let (branch, version) = current_head(&self.connection)?;
        let loaded = load_saved_version(
            &self.connection,
            branch,
            version,
            "This project's current version is missing.",
        )?;
        self.saved_schema.set(Some((version, loaded.source_schema)));
        Ok(loaded)
    }

    pub fn save(
        &self,
        project: &Project,
        labels: &[String],
        label: Option<&str>,
        now: i64,
    ) -> Result<VersionSummary> {
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        let saved = save_in(&transaction, project, labels, label, now, true)?;
        transaction.commit().map_err(io)?;
        checkpoint_wal_if_active(&self.connection)?;
        Ok(saved)
    }

    pub fn save_checked(
        &self,
        project: &Project,
        expected: Option<&FileStamp>,
        labels: &[String],
        label: Option<&str>,
        now: i64,
    ) -> std::result::Result<VersionSummary, Box<SaveFailure>> {
        project.validate().map_err(|error| {
            SaveFailure::new(SaveFailureKind::InvalidProject, error.to_string())
        })?;
        check_stamp(self, project, expected, false)?;
        self.save(project, labels, label, now)
            .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_checked_with_private_history(
        &self,
        project: &Project,
        expected: Option<&FileStamp>,
        labels: &[String],
        label: Option<&str>,
        now: i64,
        source: Option<&Self>,
        source_manifest: Option<&str>,
    ) -> std::result::Result<VersionSummary, Box<SaveFailure>> {
        project.validate().map_err(|error| {
            SaveFailure::new(SaveFailureKind::InvalidProject, error.to_string())
        })?;
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
        check_stamp(self, project, expected, false)?;
        if let Some(source_manifest) = source_manifest {
            let actual = self.stamp().map_err(|error| {
                SaveFailure::new(SaveFailureKind::Unreadable, error.to_string())
            })?;
            let previous = version_row(&transaction, actual.version)
                .map_err(|error| SaveFailure::new(SaveFailureKind::Unreadable, error.to_string()))?
                .ok_or_else(|| {
                    SaveFailure::new(SaveFailureKind::Unreadable, "The saved version is missing.")
                })?;
            if digest(&previous.manifest) != source_manifest {
                return Err(Box::new(SaveFailure {
                    kind: SaveFailureKind::Changed,
                    message: "The saved layout version changed since it was opened. Save a copy to keep your work.".into(),
                    expected: expected.cloned(),
                    actual: Some(actual),
                }));
            }
            let key = format!("{MIGRATION_SOURCE_PREFIX}{}", previous.id);
            set_meta(&transaction, &key, &previous.id.to_string())
                .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
        }
        let result = save_with_private_in(
            &transaction, project, labels, label, now, true, source_manifest.is_some(), source,
        ).map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
        transaction.commit()
            .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
        checkpoint_wal_if_active(&self.connection)
            .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
        let _ = self.configure_close_checkpoint(true);
        Ok(result)
    }

    pub fn save_replacing(
        &self,
        project: &Project,
        observed: &FileStamp,
        allow_different_project: bool,
        labels: &[String],
        label: Option<&str>,
        now: i64,
    ) -> std::result::Result<VersionSummary, Box<SaveFailure>> {
        self.save_replacing_with_private_history(
            project, observed, allow_different_project, labels, label, now, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_replacing_with_private_history(
        &self,
        project: &Project,
        observed: &FileStamp,
        allow_different_project: bool,
        labels: &[String],
        label: Option<&str>,
        now: i64,
        source: Option<&Self>,
    ) -> std::result::Result<VersionSummary, Box<SaveFailure>> {
        self.save_replacing_preserving_history(
            project,
            observed,
            allow_different_project,
            labels,
            label,
            now,
            None,
            source,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_replacing_preserving_history(
        &self,
        project: &Project,
        observed: &FileStamp,
        allow_different_project: bool,
        labels: &[String],
        label: Option<&str>,
        now: i64,
        history_source: Option<&Self>,
        private_source: Option<&Self>,
    ) -> std::result::Result<VersionSummary, Box<SaveFailure>> {
        project.validate().map_err(|error| {
            SaveFailure::new(SaveFailureKind::InvalidProject, error.to_string())
        })?;
        let write_error = |error: Error| SaveFailure::new(SaveFailureKind::Io, error.to_string());
        let replacing_other_project = observed.project_id != project.id;
        if replacing_other_project && history_source.is_some() {
            self.connection
                .execute_batch("PRAGMA foreign_keys = OFF;")
                .map_err(io)
                .map_err(write_error)?;
        }
        let result = (|| -> std::result::Result<VersionSummary, Box<SaveFailure>> {
            let transaction = rusqlite::Transaction::new_unchecked(
                &self.connection,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(io)
            .map_err(write_error)?;
            check_stamp(self, project, Some(observed), allow_different_project)?;
            let saved = if replacing_other_project {
                transaction
                    .execute_batch(
                        "DELETE FROM head; DELETE FROM branches; DELETE FROM versions; DELETE FROM blobs; DELETE FROM meta;",
                    )
                    .map_err(io)
                    .map_err(write_error)?;
                if let Some(full_source) = history_source {
                    let read_tx = rusqlite::Transaction::new_unchecked(
                        &full_source.connection,
                        rusqlite::TransactionBehavior::Deferred,
                    )
                    .map_err(io)
                    .map_err(write_error)?;
                    copy_history_tables(&read_tx, &transaction).map_err(write_error)?;
                    drop(read_tx);
                    save_after_history_copy(
                        &transaction,
                        project,
                        labels,
                        label,
                        now,
                        private_source,
                    )
                    .map_err(write_error)?
                } else {
                    let base = private_source
                        .map(|source| private_timeline(&source.connection))
                        .transpose()
                        .map_err(write_error)?;
                    if let Some((base, versions)) = base
                        && !versions.is_empty()
                    {
                        let source = private_source.expect("timeline requires its source");
                        let base_project = project_from_manifest(&source.connection, &base.manifest)
                            .map_err(write_error)?;
                        initialize_tables(&transaction, &base_project, base.created_at)
                            .map_err(write_error)?;
                    } else {
                        initialize_tables(&transaction, project, now).map_err(write_error)?;
                    }
                    save_with_private_in(
                        &transaction,
                        project,
                        labels,
                        label,
                        now,
                        true,
                        false,
                        private_source,
                    )
                    .map_err(write_error)?
                }
            } else {
                save_with_private_in(
                    &transaction,
                    project,
                    labels,
                    label,
                    now,
                    true,
                    false,
                    private_source,
                )
                .map_err(write_error)?
            };
            transaction.commit().map_err(io).map_err(write_error)?;
            Ok(saved)
        })();
        if replacing_other_project && history_source.is_some() {
            let _ = self.connection.execute_batch("PRAGMA foreign_keys = ON;");
        }
        let saved = result?;
        checkpoint_wal_if_active(&self.connection).map_err(write_error)?;
        if replacing_other_project {
            self.autosave_cache.borrow_mut().clear();
            self.saved_schema.set(None);
        }
        Ok(saved)
    }

    pub fn change_token(&self) -> Result<(i64, u64)> {
        let data_version = self
            .connection
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(io)?;
        Ok((data_version, self.connection.total_changes()))
    }

    pub fn autosave(&self, project: &Project, now: i64) -> Result<()> {
        self.write_recovery(project, None, now)
    }

    pub fn checkpoint(
        &self,
        project: &Project,
        stamp: &FileStamp,
        label: &str,
        now: i64,
    ) -> Result<()> {
        ensure(
            label != RECOVERY_LABEL && !label.is_empty(),
            "Invalid edit label.",
        )?;
        self.write_recovery(project, Some((stamp, label)), now)
    }

    fn write_recovery(
        &self,
        project: &Project,
        checkpoint: Option<(&FileStamp, &str)>,
        now: i64,
    ) -> Result<()> {
        project.validate()?;
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(io)?;
        let (_, saved_head) = current_head(&transaction)?;
        if let Some((stamp, _)) = checkpoint {
            ensure(
                stamp.project_id == project.id && stamp == &self.stamp()?,
                "This file changed before the edit could be checkpointed. Save a copy to keep your work.",
            )?;
        }
        let edit_head = pending_edit_head(&transaction, saved_head)?;
        let parent = edit_head.unwrap_or(saved_head);
        let previous = version_row(&transaction, parent)?
            .ok_or_else(|| Error("This project's current version is missing.".into()))?;
        let schema = match self.saved_schema.get() {
            Some((version, schema)) if version == saved_head => schema,
            _ => {
                let schema = if parent == saved_head {
                    stored_schema(&transaction, &previous.manifest)?
                } else {
                    let saved = version_row(&transaction, saved_head)?
                        .ok_or_else(|| Error("This project's saved version is missing.".into()))?;
                    stored_schema(&transaction, &saved.manifest)?
                };
                self.saved_schema.set(Some((saved_head, schema)));
                schema
            }
        };
        ensure(
            schema == project.schema_version,
            "Keep the layout upgrade in private recovery until the project is saved.",
        )?;
        let stored_pictures = stored_picture_parts(&previous.manifest);
        let (manifest, next_cache) = write_autosave_parts(
            &transaction,
            project,
            &stored_pictures,
            &self.autosave_cache.borrow(),
        )?;
        discard_recovery_tail(&transaction)?;
        if checkpoint.is_some() || manifest != previous.manifest {
            let label = checkpoint.map_or(RECOVERY_LABEL, |(_, label)| label);
            let id = insert_version(
                &transaction,
                Some(parent),
                AUTOSAVE_BRANCH,
                now,
                label,
                &manifest,
            )?;
            set_recovery_head(&transaction, id)?;
        } else if let Some(edit_head) = edit_head {
            set_recovery_head(&transaction, edit_head)?;
        }
        transaction.commit().map_err(io)?;
        self.autosave_cache.replace(next_cache);
        Ok(())
    }

    pub fn autosave_work(&self) -> Result<Option<AutosaveProject>> {
        read_autosave_work(&self.connection)
    }

    pub fn discard_autosave(&self) -> Result<()> {
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        clear_autosave(&transaction)?;
        transaction.commit().map_err(io)?;
        Ok(())
    }

    pub fn history(&self) -> Result<ProjectHistoryView> {
        let (branch, saved_head) = current_head(&self.connection)?;
        let head = pending_edit_head(&self.connection, saved_head)?.unwrap_or(saved_head);
        let mut versions = Vec::new();
        let mut cursor = Some(head);
        let mut seen = BTreeSet::new();
        {
            let missing = || Error("This project history refers to a missing version.".into());
            let mut metadata = self.connection.prepare(
                "SELECT id, parent, branch, created_at, label,
                 CASE WHEN typeof(manifest) = 'blob' THEN X'' ELSE manifest END AS manifest
                 FROM versions WHERE id <= ?1 ORDER BY id DESC"
            ).map_err(io)?;
            while let Some(start) = cursor {
                let mut rows = metadata.query(params![start]).map_err(io)?;
                while let Some(id) = cursor {
                    ensure(seen.insert(id), "This project history contains a cycle.")?;
                    let row = rows.next().map_err(io)?.ok_or_else(missing)?;
                    if row.get::<_, i64>(0).map_err(io)? != id {
                        return Err(missing());
                    }
                    let parent = row.get(1).map_err(io)?;
                    let branch = row.get(2).map_err(io)?;
                    let created_at = row.get(3).map_err(io)?;
                    let label = row.get(4).map_err(io)?;
                    let _: Vec<u8> = row.get(5).map_err(io)?;
                    versions.push(VersionSummary { id, parent, branch, label, created_at, head: id == head });
                    cursor = parent;
                    if cursor != id.checked_sub(1) {
                        break;
                    }
                }
            }
        }
        let primary = primary_branch(&self.connection)?;
        let mut branches: Vec<BranchSummary> = self
            .branch_list()?
            .into_iter()
            .map(|(name, head)| BranchSummary {
                current: name == branch,
                primary: name == primary,
                name,
                head,
            })
            .collect();
        branches.sort_by(|left, right| {
            right
                .primary
                .cmp(&left.primary)
                .then_with(|| right.current.cmp(&left.current))
                .then_with(|| left.name.cmp(&right.name))
        });
        Ok(ProjectHistoryView {
            branches,
            branch,
            primary_branch: primary,
            versions,
        })
    }

    fn branch_list(&self) -> Result<Vec<(String, i64)>> {
        let mut statement = self
            .connection
            .prepare("SELECT name, head FROM branches WHERE name <> ?1 ORDER BY name")
            .map_err(io)?;
        let rows = statement
            .query_map(params![AUTOSAVE_BRANCH], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(io)?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row.map_err(io)?);
        }
        Ok(list)
    }

    pub fn version_project(&self, version: i64) -> Result<Project> {
        let row = version_row(&self.connection, version)?
            .ok_or_else(|| Error("That version is no longer in this project.".into()))?;
        project_from_manifest(&self.connection, &row.manifest)
    }

    pub fn restore(&self, version: i64, now: i64) -> Result<Project> {
        self.restore_with(version, now, Ok)
    }

    pub fn restore_with(
        &self, version: i64, now: i64, prepare: impl FnOnce(Project) -> Result<Project>,
    ) -> Result<Project> {
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.connection, rusqlite::TransactionBehavior::Immediate,
        ).map_err(io)?;
        let row = version_row(&transaction, version)?
            .ok_or_else(|| Error("That version is no longer in this project.".into()))?;
        let project = project_from_manifest(&transaction, &row.manifest)?;
        let (branch, _) = current_head(&transaction)?;
        let project = prepare(overlay_export_record(&transaction, &branch, project)?)?;
        save_in(
            &transaction,
            &project,
            &["Restored a version".to_string()],
            None,
            now,
            false,
        )?;
        transaction.commit().map_err(io)?;
        checkpoint_wal_if_active(&self.connection)?;
        Ok(project)
    }

    pub fn switch_branch(&self, name: &str) -> Result<LoadedProject> {
        self.switch_branch_with(name, None, None, |loaded, _| Ok(loaded))
    }

    pub fn validate_alternative(&self, name: &str) -> Result<()> {
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        load_alternative(&transaction, name, self.project_id()?)?;
        transaction.commit().map_err(io)
    }

    pub fn switch_branch_with<T>(
        &self,
        name: &str,
        expected: Option<&FileStamp>,
        save: Option<(&Project, &[String])>,
        prepare: impl FnOnce(LoadedProject, FileStamp) -> Result<T>,
    ) -> Result<T> {
        self.switch_branch_with_manifest(name, expected, save, |loaded, stamp, _| {
            prepare(loaded, stamp)
        })
    }

    pub fn switch_branch_with_manifest<T>(
        &self,
        name: &str,
        expected: Option<&FileStamp>,
        save: Option<(&Project, &[String])>,
        prepare: impl FnOnce(LoadedProject, FileStamp, String) -> Result<T>,
    ) -> Result<T> {
        let transaction = rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(io)?;
        let (current, saved_head) = current_head(&transaction)?;
        let project_id = self.project_id()?;
        ensure(
            expected.is_none_or(|stamp| stamp.project_id == project_id && stamp.version == saved_head),
            "This file changed since you opened it.",
        )?;
        ensure(
            save.is_none() || current != name,
            "Use Save to save the current alternative.",
        )?;
        ensure(
            save.is_some() || current == name || pending_edit_head(&transaction, saved_head)?.is_none(),
            "Save these edits before switching alternatives.",
        )?;
        let loaded = load_alternative(&transaction, name, project_id)?;
        let head = loaded.version;
        if let Some((project, labels)) = save {
            save_in(&transaction, project, labels, None, now_millis(), true)?;
        }
        if current != name {
            set_head(&transaction, name, head)?;
        }
        let source_schema = loaded.source_schema;
        let destination = version_row(&transaction, head)?
            .ok_or_else(|| Error("That alternative's version is missing.".into()))?;
        let prepared = prepare(
            loaded,
            FileStamp { project_id, version: head },
            digest(&destination.manifest),
        )?;
        transaction.commit().map_err(io)?;
        self.saved_schema.set(Some((head, source_schema)));
        Ok(prepared)
    }

    pub fn create_branch(&self, name: &str) -> Result<String> {
        let name = valid_branch_name(name)?;
        let (current, head) = current_head(&self.connection)?;
        ensure(
            pending_edit_head(&self.connection, head)?.is_none(),
            "Save these edits before creating an alternative.",
        )?;
        ensure(
            branch_head(&self.connection, &name)?.is_none(),
            "An alternative with that name already exists.".to_string(),
        )?;
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        transaction
            .execute(
                "INSERT INTO branches(name, head) VALUES (?1, ?2)",
                params![name, head],
            )
            .map_err(io)?;
        set_head(&transaction, &name, head)?;
        if let Some(record) = meta(&transaction, &export_record_key(&current))? {
            set_meta(&transaction, &export_record_key(&name), &record)?;
        }
        transaction.commit().map_err(io)?;
        Ok(name)
    }

    pub fn rename_branch(&self, from: &str, to: &str) -> Result<String> {
        let to = valid_branch_name(to)?;
        ensure(
            from != AUTOSAVE_BRANCH,
            "That branch is not an alternative.".to_string(),
        )?;
        ensure(
            branch_head(&self.connection, from)?.is_some(),
            "That alternative is no longer in this project.".to_string(),
        )?;
        ensure(
            branch_head(&self.connection, &to)?.is_none(),
            "An alternative with that name already exists.".to_string(),
        )?;
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        let export_record = meta(&transaction, &export_record_key(from))?;
        transaction
            .execute(
                "UPDATE branches SET name = ?1 WHERE name = ?2",
                params![to, from],
            )
            .map_err(io)?;
        transaction
            .execute(
                "UPDATE versions SET branch = ?1 WHERE branch = ?2",
                params![to, from],
            )
            .map_err(io)?;
        transaction
            .execute(
                "UPDATE head SET branch = ?1 WHERE branch = ?2",
                params![to, from],
            )
            .map_err(io)?;
        if meta(&transaction, "primary_branch")?.as_deref() == Some(from) {
            set_meta(&transaction, "primary_branch", &to)?;
        }
        if let Some(record) = export_record {
            set_meta(&transaction, &export_record_key(&to), &record)?;
        }
        transaction
            .execute(
                "DELETE FROM meta WHERE key = ?1",
                params![export_record_key(from)],
            )
            .map_err(io)?;
        transaction.commit().map_err(io)?;
        Ok(to)
    }

    pub fn delete_branch(&self, name: &str) -> Result<()> {
        ensure(
            name != AUTOSAVE_BRANCH,
            "That branch is not an alternative.".to_string(),
        )?;
        let (current, _) = current_head(&self.connection)?;
        let primary = primary_branch(&self.connection)?;
        ensure(
            name != primary,
            "The main branch cannot be deleted.".to_string(),
        )?;
        ensure(
            name != current,
            "Switch to another alternative before deleting this one.".to_string(),
        )?;
        let branches = self.branch_list()?;
        ensure(
            branches.iter().any(|(branch, _)| branch == name),
            "That alternative is no longer in this project.".to_string(),
        )?;
        ensure(
            branches.len() > 1,
            "A project keeps at least one branch.".to_string(),
        )?;
        let used = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM versions child JOIN versions parent ON parent.id = child.parent WHERE child.branch <> ?1 AND parent.branch = ?1)",
            params![name],
            |row| row.get::<_, bool>(0),
        ).map_err(io)?;
        ensure(
            !used,
            "Another alternative started from this one. Delete that one first.".to_string(),
        )?;
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        let mut ids = Vec::new();
        {
            let mut statement = transaction
                .prepare("SELECT id FROM versions WHERE branch = ?1 ORDER BY id DESC")
                .map_err(io)?;
            let rows = statement
                .query_map(params![name], |row| row.get::<_, i64>(0))
                .map_err(io)?;
            for row in rows {
                ids.push(row.map_err(io)?);
            }
        }
        for id in ids {
            let parent = version_row(&transaction, id)?.and_then(|row| row.parent);
            transaction
                .execute(
                    "UPDATE versions SET parent = ?1 WHERE parent = ?2",
                    params![parent, id],
                )
                .map_err(io)?;
            transaction
                .execute("DELETE FROM versions WHERE id = ?1", params![id])
                .map_err(io)?;
        }
        transaction
            .execute("DELETE FROM branches WHERE name = ?1", params![name])
            .map_err(io)?;
        transaction
            .execute(
                "DELETE FROM meta WHERE key = ?1",
                params![export_record_key(name)],
            )
            .map_err(io)?;
        transaction.commit().map_err(io)?;
        Ok(())
    }

    pub fn compact(&self, now: i64) -> Result<CompactReport> {
        let mut removed_versions = 0;
        let transaction = self.connection.unchecked_transaction().map_err(io)?;
        let migration_sources = {
            let mut pins = transaction.prepare(
                "SELECT CAST(value AS INTEGER) FROM meta WHERE key GLOB ?1",
            ).map_err(io)?;
            let rows = pins.query_map([format!("{MIGRATION_SOURCE_PREFIX}*")], |row| row.get(0))
                .map_err(io)?;
            rows.collect::<std::result::Result<BTreeSet<i64>, _>>().map_err(io)?
        };
        for (branch, _) in self.branch_list()? {
            let chain = branch_chain(&transaction, &branch)?;
            if chain.is_empty() {
                continue;
            }
            let keep = kept_versions(&chain, now);
            for version in chain {
                if keep.contains(&version.id) || migration_sources.contains(&version.id) {
                    continue;
                }
                transaction
                    .execute(
                        "UPDATE versions SET parent = ?1 WHERE parent = ?2",
                        params![version.parent, version.id],
                    )
                    .map_err(io)?;
                transaction
                    .execute("DELETE FROM versions WHERE id = ?1", params![version.id])
                    .map_err(io)?;
                removed_versions += 1;
            }
        }
        let referenced = referenced_blobs(&transaction)?;
        let mut stored = blob_hashes(&transaction)?;
        stored.retain(|hash| !referenced.contains(hash));
        for chunk in stored.chunks(BLOB_FETCH_BATCH) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            transaction
                .prepare_cached(&format!("DELETE FROM blobs WHERE hash IN ({placeholders})"))
                .map_err(io)?
                .execute(rusqlite::params_from_iter(chunk))
                .map_err(io)?;
        }
        let removed_blobs = stored.len();
        transaction.commit().map_err(io)?;
        self.connection.execute_batch("VACUUM").map_err(io)?;
        checkpoint_wal_if_active(&self.connection)?;
        Ok(CompactReport {
            removed_versions,
            removed_blobs,
        })
    }
}

pub fn load_project(path: &Path) -> Result<Project> {
    let connection = open_read_connection(path)?;
    let (branch, version) = current_head(&connection)?;
    let row = version_row(&connection, version)?
        .ok_or_else(|| Error("This project's current version is missing.".into()))?;
    let project = project_from_manifest(&connection, &row.manifest)?;
    overlay_export_record(&connection, &branch, project)
}

pub fn read_autosave(path: &Path) -> Result<Option<AutosaveProject>> {
    if !project_extension(path) {
        return Ok(None);
    }
    let connection = open_read_connection(path)?;
    if meta(&connection, "format")?.as_deref() != Some(FORMAT) {
        return Err(Error("This file is not a Desegnos project.".into()));
    }
    read_autosave_work(&connection)
}

pub fn read_autosave_summary(path: &Path) -> Result<Option<AutosaveSummary>> {
    if !project_extension(path) {
        return Ok(None);
    }
    let connection = open_read_connection(path)?;
    if meta(&connection, "format")?.as_deref() != Some(FORMAT) {
        return Err(Error("This file is not a Desegnos project.".into()));
    }
    read_autosave_summary_work(&connection)
}

#[cfg(unix)]
fn file_identity(path: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = path.metadata().map_err(io)?;
    Ok((metadata.dev(), metadata.ino()))
}

fn resolve_project_path(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| Error("Choose a project filename.".into()))?;
    if path.exists() {
        let resolved = crate::strip_verbatim_prefix(&path.canonicalize().map_err(io)?);
        let metadata = resolved.metadata().map_err(io)?;
        ensure(
            metadata.is_file(),
            "Choose a regular .desegnos project file.".to_string(),
        )?;
        return Ok(resolved);
    }
    let parent = crate::strip_verbatim_prefix(&parent.canonicalize().map_err(io)?);
    Ok(parent.join(name))
}

fn lock_path(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| Error("Choose a project filename.".into()))?;
    Ok(path.with_file_name(format!(".{}.lock", name.to_string_lossy())))
}

pub fn remove_project_files(path: &Path) -> Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| Error("Choose a project filename.".into()))?
        .to_string_lossy()
        .into_owned();
    for file in [
        path.to_owned(),
        path.with_file_name(format!("{name}-journal")),
        path.with_file_name(format!("{name}-wal")),
        path.with_file_name(format!("{name}-shm")),
        lock_path(path)?,
    ] {
        match fs::remove_file(file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(error)),
        }
    }
    Ok(())
}

fn acquire_lock(path: &Path) -> Result<File> {
    let lock_path = lock_path(path)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options.open(&lock_path).map_err(io)?;
    lock.try_lock()
        .map_err(|_| Error("This project is already open for writing in another window.".into()))?;
    Ok(lock)
}

#[derive(Clone, Copy)]
enum ConnectionMode {
    ReadOnly,
    Durable,
    Checkpoint,
}

fn humanize_sqlite_error(error: &rusqlite::Error) -> String {
    match error {
        rusqlite::Error::SqliteFailure(err, _) => match err.code {
            rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt => {
                "This file is not a valid Desegnos project or is damaged.".into()
            }
            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked => {
                "This project file is busy in another process. Try again in a moment.".into()
            }
            rusqlite::ErrorCode::CannotOpen => {
                "Could not open this project file. Check that it exists and you have permission to read it."
                    .into()
            }
            rusqlite::ErrorCode::ReadOnly => {
                "This project file is read-only and cannot be modified.".into()
            }
            rusqlite::ErrorCode::DiskFull => {
                "There is not enough free disk space to save this project.".into()
            }
            _ => "This file is not a readable Desegnos project.".into(),
        },
        _ => "This file is not a readable Desegnos project.".into(),
    }
}

fn has_sqlite_sidecar(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    path.with_file_name(format!("{name}-journal")).exists()
        || path.with_file_name(format!("{name}-wal")).exists()
}

fn open_read_connection(path: &Path) -> Result<Connection> {
    let connection = open_connection(path, ConnectionMode::ReadOnly)?;
    let probe = connection
        .query_row(
            "SELECT value FROM meta WHERE key = 'format'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional();
    match probe {
        Ok(_) => Ok(connection),
        Err(error) => {
            let needs_journal_recovery = matches!(
                &error,
                rusqlite::Error::SqliteFailure(err, _) if err.code == rusqlite::ErrorCode::ReadOnly
            ) && has_sqlite_sidecar(path);
            if !needs_journal_recovery {
                return Err(Error(humanize_sqlite_error(&error)));
            }
            drop(connection);
            let _lock = acquire_lock(path)?;
            let rw = open_connection(path, ConnectionMode::Durable)?;
            let _schema: i64 = rw
                .query_row("PRAGMA schema_version", [], |row| row.get(0))
                .map_err(|err| Error(humanize_sqlite_error(&err)))?;
            let _ = checkpoint_wal_if_active(&rw);
            drop(rw);
            drop(_lock);
            let reopened = open_connection(path, ConnectionMode::ReadOnly)?;
            reopened
                .query_row(
                    "SELECT value FROM meta WHERE key = 'format'",
                    [],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|err| Error(humanize_sqlite_error(&err)))?;
            Ok(reopened)
        }
    }
}

fn open_connection(path: &Path, mode: ConnectionMode) -> Result<Connection> {
    let flags = match mode {
        ConnectionMode::ReadOnly => OpenFlags::SQLITE_OPEN_READ_ONLY,
        ConnectionMode::Durable | ConnectionMode::Checkpoint => OpenFlags::SQLITE_OPEN_READ_WRITE,
    };
    let connection = Connection::open_with_flags(path, flags)
        .map_err(|error| Error(humanize_sqlite_error(&error)))?;
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| Error(humanize_sqlite_error(&error)))?;
    let unreadable = |error: rusqlite::Error| Error(humanize_sqlite_error(&error));
    let pragmas = match mode {
        ConnectionMode::ReadOnly => "PRAGMA foreign_keys = ON",
        ConnectionMode::Durable => {
            "PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON"
        }
        ConnectionMode::Checkpoint => {
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON"
        }
    };
    connection.execute_batch(pragmas).map_err(unreadable)?;
    Ok(connection)
}

fn checkpoint_wal_if_active(connection: &Connection) -> Result<()> {
    let mode: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .map_err(io)?;
    if mode.eq_ignore_ascii_case("wal") {
        connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .map_err(io)?;
        let _ = connection.query_row("PRAGMA journal_mode = DELETE", [], |row| {
            row.get::<_, String>(0)
        });
    }
    Ok(())
}

impl Drop for ProjectDatabase {
    fn drop(&mut self) {
        if !self.preserve_checkpoint.get() && Arc::strong_count(&self._lock) == 1 {
            let _ = checkpoint_wal_if_active(&self.connection);
        }
    }
}

fn initialize_tables(connection: &Connection, project: &Project, now: i64) -> Result<()> {
    let manifest = write_parts(connection, project, &BTreeMap::new())?;
    let version = insert_version(
        connection,
        None,
        DEFAULT_BRANCH,
        now,
        "Created the project",
        &manifest,
    )?;
    connection
        .execute(
            "INSERT INTO branches(name, head) VALUES (?1, ?2)",
            params![DEFAULT_BRANCH, version],
        )
        .map_err(io)?;
    set_head(connection, DEFAULT_BRANCH, version)?;
    for (key, value) in [
        ("format", FORMAT.to_owned()),
        ("format_version", FORMAT_VERSION.to_string()),
        ("project_id", project.id.to_string()),
        ("name", project.name.clone()),
        ("primary_branch", DEFAULT_BRANCH.to_owned()),
        ("created_at", now.to_string()),
        ("updated_at", now.to_string()),
    ] {
        set_meta(connection, key, &value)?;
    }
    Ok(())
}

fn meta(connection: &Connection, key: &str) -> Result<Option<String>> {
    connection
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| Error(humanize_sqlite_error(&error)))
}

fn set_meta(connection: &Connection, key: &str, value: &str) -> Result<()> {
    connection
        .execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(io)?;
    Ok(())
}

fn export_record_key(branch: &str) -> String {
    format!("export_record:{branch}")
}

fn record_export_meta(connection: &Connection, branch: &str, record: &ExportRecord) -> Result<()> {
    record.validate()?;
    let stored_id = meta(connection, "project_id")?
        .and_then(|value| Uuid::parse_str(&value).ok())
        .ok_or_else(|| Error("This project has no identity.".into()))?;
    ensure(
        stored_id == record.project_id,
        "This export belongs to a different project.".to_string(),
    )?;
    let serialized = serde_json::to_string(record)
        .map_err(|error| Error(format!("An export record could not be stored: {error}")))?;
    set_meta(connection, &export_record_key(branch), &serialized)
}

fn overlay_export_record(
    connection: &Connection,
    branch: &str,
    project: Project,
) -> Result<Project> {
    let Some(value) = meta(connection, &export_record_key(branch))? else {
        return Ok(project);
    };
    let record: ExportRecord = serde_json::from_str(&value)
        .map_err(|error| Error(format!("An export record is damaged: {error}")))?;
    ensure(
        record.project_id == project.id,
        "An export record belongs to a different project.".to_string(),
    )?;
    if project.last_export.as_ref().map(|saved| saved.id) == Some(record.id) {
        return Ok(project);
    }
    let revision = project.revision;
    let mut next = project.apply(revision, Command::RecordExport { record })?;
    next.revision = revision;
    Ok(next)
}

fn load_alternative(connection: &Connection, name: &str, project_id: Uuid) -> Result<LoadedProject> {
    ensure(name != AUTOSAVE_BRANCH, "That branch is not an alternative.")?;
    let head = branch_head(connection, name)?
        .ok_or_else(|| Error("That alternative is no longer in this project.".into()))?;
    let loaded = load_saved_version(
        connection,
        name.to_owned(),
        head,
        "That alternative's version is missing.",
    )?;
    ensure(
        loaded.project.id == project_id,
        "That alternative belongs to a different project.",
    )?;
    Ok(loaded)
}

fn load_saved_version(
    connection: &Connection,
    branch: String,
    version: i64,
    missing: &str,
) -> Result<LoadedProject> {
    let row = version_row(connection, version)?.ok_or_else(|| Error(missing.into()))?;
    let (project, source_schema) = project_from_manifest_with_schema(connection, &row.manifest)?;
    let project = overlay_export_record(connection, &branch, project)?;
    Ok(LoadedProject {
        project,
        source_schema,
        source_manifest: (source_schema == desegnos_core::LEGACY_LAYOUT_SCHEMA_VERSION)
            .then(|| digest(&row.manifest)),
        branch,
        version,
        created_at: row.created_at,
    })
}

fn current_head(connection: &Connection) -> Result<(String, i64)> {
    connection
        .query_row("SELECT branch, version FROM head", [], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()
        .map_err(io)?
        .ok_or_else(|| Error("This project has no current branch.".into()))
}

fn branch_head(connection: &Connection, name: &str) -> Result<Option<i64>> {
    connection
        .query_row(
            "SELECT head FROM branches WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )
        .optional()
        .map_err(io)
}

fn set_head(connection: &Connection, branch: &str, version: i64) -> Result<()> {
    connection.execute("DELETE FROM head", []).map_err(io)?;
    connection
        .execute(
            "INSERT INTO head(branch, version) VALUES (?1, ?2)",
            params![branch, version],
        )
        .map_err(io)?;
    connection
        .execute(
            "INSERT INTO branches(name, head) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET head = excluded.head",
            params![branch, version],
        )
        .map_err(io)?;
    Ok(())
}

fn primary_branch(connection: &Connection) -> Result<String> {
    Ok(meta(connection, "primary_branch")?.unwrap_or_else(|| DEFAULT_BRANCH.to_owned()))
}

fn version_row(connection: &Connection, id: i64) -> Result<Option<VersionRow>> {
    #[cfg(test)]
    VERSION_ROW_QUERIES.with(|count| count.set(count.get() + 1));
    connection
        .query_row(
            "SELECT id, parent, branch, created_at, label, manifest FROM versions WHERE id = ?1",
            params![id],
            |row| {
                Ok(VersionRow {
                    id: row.get(0)?,
                    parent: row.get(1)?,
                    branch: row.get(2)?,
                    created_at: row.get(3)?,
                    label: row.get(4)?,
                    manifest: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(io)
}

fn insert_version(
    connection: &Connection,
    parent: Option<i64>,
    branch: &str,
    now: i64,
    label: &str,
    manifest: &[u8],
) -> Result<i64> {
    connection
        .execute(
            "INSERT INTO versions(parent, branch, created_at, label, manifest)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![parent, branch, now, label, manifest],
        )
        .map_err(io)?;
    Ok(connection.last_insert_rowid())
}

fn version_has_dependents(connection: &Connection, id: i64, branch: &str) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM versions WHERE parent = ?1)
                OR EXISTS(SELECT 1 FROM branches WHERE head = ?1 AND name <> ?2)",
            params![id, branch],
            |row| row.get(0),
        )
        .map_err(io)
}

fn stored_picture_parts(manifest: &[u8]) -> BTreeMap<String, String> {
    serde_json::from_slice::<BTreeMap<String, String>>(manifest)
        .map(|hashes| {
            hashes
                .into_iter()
                .filter(|(name, _)| name.starts_with("picture/"))
                .collect()
        })
        .unwrap_or_default()
}

fn write_parts(
    connection: &Connection,
    project: &Project,
    stored_pictures: &BTreeMap<String, String>,
) -> Result<Vec<u8>> {
    write_manifest(
        connection,
        project_parts::split_project(project)?,
        stored_pictures,
        serde_json::Map::new(),
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PageSizeMetadata<'a> {
    id: Uuid,
    label: &'a str,
    width: u32,
    height: u32,
    kind: &'a desegnos_core::BoundaryKind,
    x: f64,
    y: f64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PageMetadata<'a> {
    id: Uuid,
    name: &'a str,
    path: &'a str,
    included: bool,
    output: &'a desegnos_core::OutputType,
    sizes: Vec<PageSizeMetadata<'a>>,
    background: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    appearance: Option<&'a desegnos_core::Appearance>,
}

fn page_metadata(page: &Page) -> PageMetadata<'_> {
    let Page {
        id,
        name,
        path,
        included,
        output,
        sizes,
        background,
        appearance,
    } = page;
    PageMetadata {
        id: *id,
        name,
        path,
        included: *included,
        output,
        sizes: sizes
            .iter()
            .map(|size| {
                let desegnos_core::PageSize {
                    id,
                    label,
                    width,
                    height,
                    kind,
                    x,
                    y,
                ..
                } = size;
                PageSizeMetadata {
                    id: *id,
                    label,
                    width: *width,
                    height: *height,
                    kind,
                    x: *x,
                    y: *y,
                }
            })
            .collect(),
        background,
        appearance: appearance.as_ref(),
    }
}

fn write_autosave_parts(
    connection: &Connection,
    project: &Project,
    stored_pictures: &BTreeMap<String, String>,
    previous: &AutosaveCache,
) -> Result<(Vec<u8>, AutosaveCache)> {
    let mut header = project_parts::split_project_header(project)?;
    project_parts::add_code_parts(project, &mut header);
    let mut hashes = serde_json::Map::new();
    let mut next = AutosaveCache::new();
    let mut remaining = MAX_AUTOSAVE_CACHE_BYTES;
    let mut metadata_json = Vec::new();
    let cold = previous.is_empty()
        && project.pages.len() >= 8
        && project
            .pages
            .iter()
            .flat_map(|page| &page.sizes)
            .map(|size| size.elements().len())
            .sum::<usize>()
            >= 512;
    let mut prepared = std::collections::VecDeque::new();
    let mut contains = connection
        .prepare_cached("SELECT 1 FROM blobs WHERE hash = ?1 AND kind = 'json'")
        .map_err(io)?;
    let mut insert = connection
        .prepare_cached("INSERT OR IGNORE INTO blobs(hash, kind, bytes) VALUES (?1, 'json', ?2)")
        .map_err(io)?;
    for (index, page) in project.pages.iter().enumerate() {
        if cold && prepared.is_empty() {
            fn prepare_cold<'a>(
                pages: impl Iterator<Item = &'a Page>,
            ) -> Result<std::collections::VecDeque<Vec<u8>>> {
                fn encode_page(page: &Page) -> Result<Vec<u8>> {
                    let page = project_parts::page_without_code(page);
                    Ok(project_parts::canonical_json_owned(
                        serde_json::to_value(&page).map_err(io)?,
                    ))
                }
                let pages: Vec<&Page> = pages.collect();
                std::thread::scope(|scope| {
                    let mut handles = Vec::with_capacity(pages.len());
                    let mut results: Vec<Option<Result<Vec<u8>>>> =
                        (0..pages.len()).map(|_| None).collect();
                    for (offset, page) in pages.iter().enumerate() {
                        match std::thread::Builder::new()
                            .spawn_scoped(scope, move || encode_page(page))
                        {
                            Ok(handle) => handles.push((offset, handle)),
                            Err(_) => results[offset] = Some(encode_page(page)),
                        }
                    }
                    for (offset, handle) in handles {
                        results[offset] = Some(
                            handle
                                .join()
                                .map_err(|_| {
                                    io(std::io::Error::other("cold prepare worker panicked"))
                                })
                                .and_then(|result| result),
                        );
                    }
                    let mut prepared = std::collections::VecDeque::new();
                    for result in results {
                        prepared.push_back(
                            result
                                .ok_or_else(|| {
                                    Error("missing prepared cold page".into())
                                })??,
                        );
                    }
                    Ok(prepared)
                })
            }
            prepared = prepare_cold(project.pages[index..].iter().take(4))?;
        }
        let prepared_canonical = if cold { prepared.pop_front() } else { None };
        metadata_json.clear();
        if remaining > 0 || previous.contains_key(&page.id) {
            let metadata = page_metadata(page);
            serde_json::to_writer(&mut metadata_json, &metadata).map_err(io)?;
        }
        let cached = cached_boundary(&mut contains, page, &metadata_json, previous)?;
        let hash = match cached {
            Some(old) => old.hash.clone(),
            None => {
                let bytes = match prepared_canonical {
                    Some(canonical) => canonical,
                    None => {
                        let boundary_page = project_parts::page_without_code(page);
                        project_parts::canonical_json_owned(
                            serde_json::to_value(&boundary_page).map_err(io)?,
                        )
                    }
                };
                let hash = digest(&bytes);
                let already_stored = previous
                    .get(&page.id)
                    .is_some_and(|old| old.hash == hash)
                    && contains.exists([&hash]).map_err(io)?;
                if !already_stored {
                    insert.execute(params![&hash, bytes]).map_err(io)?;
                }
                hash
            }
        };
        if !metadata_json.is_empty() && metadata_json.len() <= remaining {
            let metadata = previous
                .get(&page.id)
                .filter(|old| old.metadata_json.as_ref() == metadata_json.as_slice())
                .map(|old| Arc::clone(&old.metadata_json))
                .unwrap_or_else(|| Arc::from(metadata_json.as_slice()));
            remaining -= metadata.len();
            next.insert(
                page.id,
                CachedBoundary {
                    metadata_json: metadata,
                    hash: hash.clone(),
                    layout_artwork: page
                        .sizes
                        .iter()
                        .map(BoundaryArtworkWitness::read)
                        .collect(),
                },
            );
        }
        hashes.insert(
            project_parts::boundary_part(index, page.id),
            serde_json::Value::String(hash),
        );
    }
    Ok((
        write_manifest(connection, header, stored_pictures, hashes)?,
        next,
    ))
}

fn cached_boundary<'a>(
    contains: &mut rusqlite::CachedStatement<'_>,
    page: &Page,
    metadata_json: &[u8],
    previous: &'a AutosaveCache,
) -> Result<Option<&'a CachedBoundary>> {
    let Some(cached) = previous.get(&page.id) else {
        return Ok(None);
    };
    if metadata_json.is_empty()
        || cached.metadata_json.as_ref() != metadata_json
        || page.sizes.len() != cached.layout_artwork.len()
        || page
            .sizes
            .iter()
            .zip(&cached.layout_artwork)
            .any(|(size, artwork)| !artwork.matches(size))
    {
        return Ok(None);
    }
    Ok(contains
        .exists([&cached.hash])
        .map_err(io)?
        .then_some(cached))
}

fn write_manifest(
    connection: &Connection,
    parts: BTreeMap<String, PartData>,
    stored_pictures: &BTreeMap<String, String>,
    mut hashes: serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<u8>> {
    for (name, part) in parts {
        match &part {
            project_parts::PartData::Json(bytes) => {
                let hash = digest(bytes);
                connection
                    .execute(
                        "INSERT OR IGNORE INTO blobs(hash, kind, bytes) VALUES (?1, ?2, ?3)",
                        params![hash, "json", bytes],
                    )
                    .map_err(io)?;
                hashes.insert(name, serde_json::Value::String(hash));
            }
            project_parts::PartData::Code(bytes) => {
                let hash = format!("code:{}", digest(bytes));
                connection
                    .execute(
                        "INSERT OR IGNORE INTO blobs(hash, kind, bytes) VALUES (?1, ?2, ?3)",
                        params![hash, "code", bytes],
                    )
                    .map_err(io)?;
                hashes.insert(name, serde_json::Value::String(hash));
            }
            project_parts::PartData::Picture(picture) => {
                if let Some(hash) = stored_pictures.get(&name) {
                    hashes.insert(name, serde_json::Value::String(hash.clone()));
                    continue;
                }
                let hash = picture.hash_hex();
                connection
                    .execute(
                        "INSERT OR IGNORE INTO blobs(hash, kind, bytes) VALUES (?1, ?2, ?3)",
                        params![hash, picture.mime(), picture.bytes()],
                    )
                    .map_err(io)?;
                hashes.insert(name, serde_json::Value::String(hash));
            }
        }
    }
    Ok(project_parts::canonical_json_owned(
        serde_json::Value::Object(hashes),
    ))
}

const BLOB_FETCH_BATCH: usize = 256;

#[cfg(test)]
thread_local! {
    static BLOB_FETCH_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static VERSION_ROW_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn project_from_manifest(connection: &Connection, manifest: &[u8]) -> Result<Project> {
    project_from_manifest_with_schema(connection, manifest).map(|(project, _)| project)
}

fn read_manifest_parts(
    connection: &Connection,
    manifest: &[u8],
) -> Result<(BTreeMap<String, String>, BTreeMap<String, PartData>)> {
    let hashes: BTreeMap<String, String> = serde_json::from_slice(manifest)
        .map_err(|error| Error(format!("A version's manifest is damaged: {error}")))?;
    let mut by_hash = BTreeMap::<_, Vec<_>>::new();
    for (name, hash) in &hashes {
        by_hash.entry(hash.clone()).or_default().push(name.clone());
    }
    let requested: Vec<_> = by_hash.keys().cloned().collect();
    let mut parts = BTreeMap::new();
    for chunk in requested.chunks(BLOB_FETCH_BATCH) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let statement_text = format!(
            "SELECT hash, kind, bytes FROM blobs WHERE hash IN ({placeholders})"
        );
        #[cfg(test)]
        BLOB_FETCH_QUERIES.with(|count| count.set(count.get() + 1));
        let mut statement = connection.prepare(&statement_text).map_err(io)?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(chunk), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, SqlValue>(2)?,
                ))
            })
            .map_err(io)?;
        for row in rows {
            let (hash, kind, value) = row.map_err(io)?;
            let bytes = match value {
                SqlValue::Blob(bytes) => bytes,
                _ => return Err(Error("A stored part is not binary data.".into())),
            };
            let Some(mut names) = by_hash.remove(&hash) else {
                continue;
            };
            let part = if kind == "json" {
                PartData::Json(bytes)
            } else if kind == "code" {
                PartData::Code(bytes)
            } else {
                PartData::Picture(desegnos_core::PictureData::from_raw_parts(kind, bytes))
            };
            if let Some(last) = names.pop() {
                for name in names {
                    parts.insert(name, part.clone());
                }
                parts.insert(last, part);
            }
        }
    }
    ensure(
        by_hash.is_empty(),
        "A version refers to a stored part that is missing.",
    )?;
    Ok((hashes, parts))
}

fn project_from_manifest_with_schema(
    connection: &Connection,
    manifest: &[u8],
) -> Result<(Project, u32)> {
    let (_, parts) = read_manifest_parts(connection, manifest)?;
    project_parts::join_project_with_schema(&parts)
}

fn stored_schema(connection: &Connection, manifest: &[u8]) -> Result<u32> {
    let hashes: BTreeMap<String, String> = serde_json::from_slice(manifest).map_err(io)?;
    let settings = hashes
        .get(project_parts::SETTINGS)
        .ok_or_else(|| Error("A stored version is missing its settings.".into()))?;
    let bytes: Vec<u8> = connection
        .query_row(
            "SELECT bytes FROM blobs WHERE hash = ?1 AND kind = 'json'",
            [settings],
            |row| row.get(0),
        )
        .map_err(io)?;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Settings {
        schema_version: u32,
    }
    let settings: Settings = serde_json::from_slice(&bytes).map_err(io)?;
    Ok(settings.schema_version)
}

fn copy_history_tables(source: &Connection, dest: &Connection) -> Result<()> {
    {
        let mut read = source
            .prepare("SELECT key, value FROM meta")
            .map_err(io)?;
        let mut write = dest
            .prepare("INSERT INTO meta(key, value) VALUES (?1, ?2)")
            .map_err(io)?;
        let mut rows = read.query([]).map_err(io)?;
        while let Some(row) = rows.next().map_err(io)? {
            let key: String = row.get(0).map_err(io)?;
            let value: String = row.get(1).map_err(io)?;
            write.execute(params![key, value]).map_err(io)?;
        }
    }
    {
        let mut read = source
            .prepare("SELECT hash, kind, bytes FROM blobs")
            .map_err(io)?;
        let mut write = dest
            .prepare("INSERT INTO blobs(hash, kind, bytes) VALUES (?1, ?2, ?3)")
            .map_err(io)?;
        let mut rows = read.query([]).map_err(io)?;
        while let Some(row) = rows.next().map_err(io)? {
            let hash: String = row.get(0).map_err(io)?;
            let kind: String = row.get(1).map_err(io)?;
            let bytes: Vec<u8> = row.get(2).map_err(io)?;
            write.execute(params![hash, kind, bytes]).map_err(io)?;
        }
    }
    {
        let mut read = source
            .prepare("SELECT id, parent, branch, created_at, label, manifest FROM versions ORDER BY id")
            .map_err(io)?;
        let mut write = dest
            .prepare(
                "INSERT INTO versions(id, parent, branch, created_at, label, manifest) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(io)?;
        let mut rows = read.query([]).map_err(io)?;
        while let Some(row) = rows.next().map_err(io)? {
            let id: i64 = row.get(0).map_err(io)?;
            let parent: Option<i64> = row.get(1).map_err(io)?;
            let branch: String = row.get(2).map_err(io)?;
            let created_at: i64 = row.get(3).map_err(io)?;
            let label: String = row.get(4).map_err(io)?;
            let manifest: Vec<u8> = row.get(5).map_err(io)?;
            write
                .execute(params![id, parent, branch, created_at, label, manifest])
                .map_err(io)?;
        }
    }
    {
        let mut read = source
            .prepare("SELECT name, head FROM branches")
            .map_err(io)?;
        let mut write = dest
            .prepare("INSERT INTO branches(name, head) VALUES (?1, ?2)")
            .map_err(io)?;
        let mut rows = read.query([]).map_err(io)?;
        while let Some(row) = rows.next().map_err(io)? {
            let name: String = row.get(0).map_err(io)?;
            let head: i64 = row.get(1).map_err(io)?;
            write.execute(params![name, head]).map_err(io)?;
        }
    }
    {
        let mut read = source
            .prepare("SELECT branch, version FROM head")
            .map_err(io)?;
        let mut write = dest
            .prepare("INSERT INTO head(branch, version) VALUES (?1, ?2)")
            .map_err(io)?;
        let mut rows = read.query([]).map_err(io)?;
        while let Some(row) = rows.next().map_err(io)? {
            let branch: String = row.get(0).map_err(io)?;
            let version: i64 = row.get(1).map_err(io)?;
            write.execute(params![branch, version]).map_err(io)?;
        }
    }
    Ok(())
}

fn save_after_history_copy(
    connection: &Connection,
    project: &Project,
    labels: &[String],
    label: Option<&str>,
    now: i64,
    private_history: Option<&ProjectDatabase>,
) -> Result<VersionSummary> {
    let explicit_label = label.map(str::trim).filter(|l| !l.is_empty());
    let (branch, saved_head) = current_head(connection)?;
    let pending_edit = pending_edit_head(connection, saved_head)?;
    if explicit_label.is_none()
        && pending_edit.is_none()
        && private_history.is_none()
        && let Some(saved) = version_row(connection, saved_head)?
    {
        let stored_pictures = stored_picture_parts(&saved.manifest);
        let manifest = write_parts(connection, project, &stored_pictures)?;
        if saved.manifest == manifest {
            clear_autosave(connection)?;
            set_meta(connection, "name", &project.name)?;
            set_meta(connection, "updated_at", &now.to_string())?;
            return Ok(VersionSummary {
                id: saved.id,
                parent: saved.parent,
                branch,
                created_at: saved.created_at,
                label: saved.label,
                head: true,
            });
        }
    }
    save_with_private_in(
        connection,
        project,
        labels,
        label,
        now,
        true,
        false,
        private_history,
    )
}

fn save_in(
    connection: &Connection,
    project: &Project,
    labels: &[String],
    label: Option<&str>,
    now: i64,
    allow_amend: bool,
) -> Result<VersionSummary> {
    save_with_private_in(connection, project, labels, label, now, allow_amend, false, None)
}

#[allow(clippy::too_many_arguments)]
fn save_with_private_in(
    connection: &Connection,
    project: &Project,
    labels: &[String],
    label: Option<&str>,
    now: i64,
    allow_amend: bool,
    preserve_saved_manifest: bool,
    source: Option<&ProjectDatabase>,
) -> Result<VersionSummary> {
    project.validate()?;
    let stored_id = meta(connection, "project_id")?
        .and_then(|value| Uuid::parse_str(&value).ok())
        .ok_or_else(|| Error("This project has no identity.".into()))?;
    ensure(
        stored_id == project.id,
        "This file is a different project. Save a copy with a new name.".to_string(),
    )?;
    let (branch, saved_head) = current_head(connection)?;
    let saved = version_row(connection, saved_head)?;
    let schema_changed = match &saved {
        Some(row) => stored_schema(connection, &row.manifest)? != project.schema_version,
        None => false,
    };
    if schema_changed {
        clear_autosave(connection)?;
    }
    let imported = match source {
        Some(source) => promote_private_checkpoints(connection, source, project, saved_head)?,
        None => false,
    };
    let pending_edit = pending_edit_head(connection, saved_head)?;
    let head = pending_edit.unwrap_or(saved_head);
    let previous = if head == saved_head {
        saved
    } else {
        version_row(connection, head)?
    };
    let stored_pictures = previous
        .as_ref()
        .map(|row| stored_picture_parts(&row.manifest))
        .unwrap_or_default();
    let manifest = write_parts(connection, project, &stored_pictures)?;
    let explicit_label = label.map(str::trim).filter(|label| !label.is_empty());
    let label = if let Some(label) = explicit_label {
        clean_label(label)
    } else if pending_edit.is_some() && allow_amend {
        "Saved".into()
    } else {
        describe_labels(labels)
    };
    let checkpoint_history =
        pending_edit.is_some() || meta(connection, "edit_checkpoints")?.is_some();
    if pending_edit.is_some() {
        set_meta(connection, "edit_checkpoints", "true")?;
        discard_recovery_tail(connection)?;
        connection
            .execute(
                "UPDATE versions SET branch = ?1 WHERE branch = ?2",
                params![branch, AUTOSAVE_BRANCH],
            )
            .map_err(io)?;
        set_head(connection, &branch, head)?;
    }
    let amend = previous
        .as_ref()
        .filter(|previous| {
            allow_amend && !preserve_saved_manifest && !schema_changed && !checkpoint_history && {
                previous.branch == branch
                    && now.saturating_sub(previous.created_at) <= AMEND_WINDOW_MS
            }
        });
    let amend = match amend {
        Some(previous) if !version_has_dependents(connection, head, &branch)? => Some(previous),
        _ => None,
    };
    let already_checkpointed = previous.as_ref().filter(|previous| {
        checkpoint_history
            && allow_amend
            && (explicit_label.is_none() || imported)
            && previous.manifest == manifest
    });
    let (id, parent, saved_label, created_at) = if let Some(previous) = already_checkpointed {
        (
            head,
            previous.parent,
            previous.label.clone(),
            previous.created_at,
        )
    } else if let Some(previous) = amend {
        let merged = merge_labels(&previous.label, &label);
        connection
            .execute(
                "UPDATE versions SET manifest = ?1, created_at = ?2, label = ?3 WHERE id = ?4",
                params![manifest, now, merged, head],
            )
            .map_err(io)?;
        (head, previous.parent, merged, now)
    } else {
        let id = insert_version(connection, Some(head), &branch, now, &label, &manifest)?;
        set_head(connection, &branch, id)?;
        (id, Some(head), label, now)
    };
    clear_autosave(connection)?;
    connection
        .execute(
            "DELETE FROM meta WHERE key = ?1",
            params![export_record_key(&branch)],
        )
        .map_err(io)?;
    set_meta(connection, "name", &project.name)?;
    set_meta(connection, "updated_at", &now.to_string())?;
    Ok(VersionSummary {
        id,
        parent,
        branch,
        label: saved_label,
        created_at,
        head: true,
    })
}

fn private_timeline(connection: &Connection) -> Result<(VersionRow, Vec<i64>)> {
    let (_, saved) = current_head(connection)?;
    let mut cursor = pending_edit_head(connection, saved)?.unwrap_or(saved);
    let corrupt = || Error("The private checkpoint history is damaged.".into());
    let mut versions = Vec::new();
    loop {
        let row = version_row(connection, cursor)?.ok_or_else(corrupt)?;
        let Some(parent) = row.parent else {
            return Ok((row, versions));
        };
        ensure(parent < cursor && row.label != RECOVERY_LABEL, "The private checkpoint history is damaged.")?;
        versions.push(cursor);
        cursor = parent;
    }
}

fn promote_private_checkpoints(
    destination: &Connection,
    source: &ProjectDatabase,
    project: &Project,
    saved_head: i64,
) -> Result<bool> {
    let read = source.connection.unchecked_transaction().map_err(io)?;
    ensure(
        source.project_id()? == project.id,
        "The private checkpoints belong to another project.",
    )?;
    let (_, versions) = private_timeline(&read)?;
    if versions.is_empty() {
        return Ok(false);
    }
    let corrupt = || Error("The private checkpoint history is damaged.".into());
    let mut parent = pending_edit_head(destination, saved_head)?.unwrap_or(saved_head);
    let _ = version_row(destination, parent)?.ok_or_else(corrupt)?;
    let mut copied = HashSet::<String>::new();
    let mut dest_has_blob = destination
        .prepare_cached("SELECT 1 FROM blobs WHERE hash = ?1")
        .map_err(io)?;
    let mut dest_insert_blob = destination
        .prepare_cached("INSERT OR IGNORE INTO blobs(hash, kind, bytes) VALUES (?1, ?2, ?3)")
        .map_err(io)?;
    for id in versions.into_iter().rev() {
        let row = version_row(&read, id)?.ok_or_else(corrupt)?;
        let (hashes, parts) = read_manifest_parts(&read, &row.manifest)?;
        let settings_bytes = parts
            .get(project_parts::SETTINGS)
            .and_then(PartData::json)
            .ok_or_else(|| Error("A stored version is missing its settings.".into()))?;
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CheckpointSettings {
            schema_version: u32,
            id: Uuid,
        }
        let settings: CheckpointSettings = serde_json::from_slice(settings_bytes)
            .map_err(|error| Error(format!("A stored checkpoint is damaged: {error}")))?;
        ensure(
            settings.schema_version == project.schema_version && settings.id == project.id,
            "A private checkpoint does not match this project's edit history.",
        )?;
        let mut manifest_map = serde_json::Map::with_capacity(hashes.len());
        for (name, hash) in hashes {
            if copied.insert(hash.clone()) {
                let part = parts.get(&name).ok_or_else(|| {
                    Error("A version refers to a stored part that is missing.".into())
                })?;
                let (kind, bytes, hash_matches): (&str, &[u8], bool) = match part {
                    PartData::Json(bytes) => ("json", bytes, digest(bytes) == hash),
                    PartData::Code(bytes) => {
                        ("code", bytes, format!("code:{}", digest(bytes)) == hash)
                    }
                    PartData::Picture(picture) => {
                        (picture.mime(), picture.bytes(), picture.hash_hex() == hash)
                    }
                };
                ensure(
                    hash_matches,
                    "A private checkpoint contains a damaged part.",
                )?;
                if !dest_has_blob.exists([&hash]).map_err(io)? {
                    dest_insert_blob
                        .execute(params![&hash, kind, bytes])
                        .map_err(io)?;
                }
            }
            manifest_map.insert(name, serde_json::Value::String(hash));
        }
        let manifest = project_parts::canonical_json_owned(serde_json::Value::Object(manifest_map));
        parent = insert_version(
            destination,
            Some(parent),
            AUTOSAVE_BRANCH,
            row.created_at,
            &row.label,
            &manifest,
        )?;
    }
    discard_recovery_tail(destination)?;
    set_recovery_head(destination, parent)?;
    read.commit().map_err(io)?;
    Ok(true)
}

fn pending_edit_head(connection: &Connection, saved_head: i64) -> Result<Option<i64>> {
    let mut checkpoints = connection
        .prepare_cached(
            "SELECT id, parent FROM versions WHERE branch = ?1 AND label <> ?2 ORDER BY id LIMIT 1",
        )
        .map_err(io)?;
    let root: Option<(i64, Option<i64>)> = checkpoints
        .query_row(params![AUTOSAVE_BRANCH, RECOVERY_LABEL], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()
        .map_err(io)?;
    let Some((root_id, parent)) = root else {
        return Ok(None);
    };
    ensure(
        parent == Some(saved_head),
        "The saved project changed after these edits. Open the recovery or save a copy before overwriting it.",
    )?;
    let latest: i64 = connection
        .query_row(
            "SELECT id FROM versions WHERE branch = ?1 AND label <> ?2 ORDER BY id DESC LIMIT 1",
            params![AUTOSAVE_BRANCH, RECOVERY_LABEL],
            |row| row.get(0),
        )
        .map_err(io)?;
    ensure(
        latest >= root_id,
        "The project has a damaged recovery history.",
    )?;
    Ok(Some(latest))
}

fn discard_recovery_tail(connection: &Connection) -> Result<()> {
    connection
        .execute(
            "DELETE FROM versions WHERE id = (SELECT head FROM branches WHERE name = ?1)
             AND branch = ?1 AND label = ?2",
            params![AUTOSAVE_BRANCH, RECOVERY_LABEL],
        )
        .map_err(io)?;
    connection
        .execute(
            "DELETE FROM branches WHERE name = ?1",
            params![AUTOSAVE_BRANCH],
        )
        .map_err(io)?;
    Ok(())
}

fn set_recovery_head(connection: &Connection, id: i64) -> Result<()> {
    connection
        .execute(
            "INSERT INTO branches(name, head) VALUES (?1, ?2)",
            params![AUTOSAVE_BRANCH, id],
        )
        .map_err(io)?;
    Ok(())
}

fn clear_autosave(connection: &Connection) -> Result<()> {
    connection
        .execute(
            "DELETE FROM versions WHERE branch = ?1",
            params![AUTOSAVE_BRANCH],
        )
        .map_err(io)?;
    connection
        .execute(
            "DELETE FROM branches WHERE name = ?1",
            params![AUTOSAVE_BRANCH],
        )
        .map_err(io)?;
    Ok(())
}

fn read_autosave_summary_work(connection: &Connection) -> Result<Option<AutosaveSummary>> {
    let row = connection
        .query_row(
            "SELECT created_at, manifest FROM versions WHERE branch = ?1 ORDER BY id DESC LIMIT 1",
            params![AUTOSAVE_BRANCH],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )
        .optional()
        .map_err(io)?;
    let Some((created_at, manifest)) = row else {
        return Ok(None);
    };
    let (_, head) = current_head(connection)?;
    let Some(head_row) = version_row(connection, head)? else {
        return Ok(None);
    };
    if manifest == head_row.manifest {
        return Ok(None);
    }
    let summary = autosave_summary_from_manifest(connection, &manifest, created_at).map_err(|_| {
        Error(
            "Desegnos couldn't restore an unsaved project. Its original file is still on disk."
                .into(),
        )
    })?;
    Ok(Some(summary))
}

fn autosave_summary_from_manifest(
    connection: &Connection,
    manifest: &[u8],
    created_at: i64,
) -> Result<AutosaveSummary> {
    let hashes: BTreeMap<String, String> = serde_json::from_slice(manifest)
        .map_err(|error| Error(format!("A version's manifest is damaged: {error}")))?;
    let settings_hash = hashes
        .get(project_parts::SETTINGS)
        .ok_or_else(|| Error("A stored version is missing its settings.".into()))?;
    let bytes: Vec<u8> = connection
        .query_row(
            "SELECT bytes FROM blobs WHERE hash = ?1 AND kind = 'json'",
            [settings_hash],
            |row| row.get(0),
        )
        .map_err(io)?;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SettingsSummary {
        id: Uuid,
        name: String,
        revision: u64,
        schema_version: u32,
    }
    let settings: SettingsSummary = serde_json::from_slice(&bytes).map_err(io)?;
    ensure(
        settings.schema_version == desegnos_core::LEGACY_LAYOUT_SCHEMA_VERSION
            || settings.schema_version == desegnos_core::SCHEMA_VERSION,
        "This project uses an unsupported schema version. The original has not been changed.",
    )?;
    Ok(AutosaveSummary {
        project_id: settings.id,
        name: settings.name,
        revision: settings.revision,
        created_at,
    })
}

fn read_autosave_work(connection: &Connection) -> Result<Option<AutosaveProject>> {
    let row = connection
        .query_row(
            "SELECT created_at, manifest FROM versions WHERE branch = ?1 ORDER BY id DESC LIMIT 1",
            params![AUTOSAVE_BRANCH],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )
        .optional()
        .map_err(io)?;
    let Some((created_at, manifest)) = row else {
        return Ok(None);
    };
    let (branch, head) = current_head(connection)?;
    let Some(head_row) = version_row(connection, head)? else {
        return Ok(None);
    };
    if manifest == head_row.manifest {
        return Ok(None);
    }
    let project = project_from_manifest(connection, &manifest).map_err(|_| {
        Error(
            "Desegnos couldn't restore an unsaved project. Its original file is still on disk."
                .into(),
        )
    })?;
    let project = overlay_export_record(connection, &branch, project)?;
    Ok(Some(AutosaveProject {
        project,
        created_at,
    }))
}

fn check_stamp(
    database: &ProjectDatabase,
    project: &Project,
    expected: Option<&FileStamp>,
    allow_different_project: bool,
) -> std::result::Result<(), Box<SaveFailure>> {
    let actual = database
        .stamp()
        .map_err(|error| SaveFailure::new(SaveFailureKind::Unreadable, error.to_string()))?;
    if actual.project_id != project.id && !allow_different_project {
        return Err(Box::new(SaveFailure {
            kind: SaveFailureKind::DifferentProject,
            message: "This file is a different project. Save a copy with a new name.".into(),
            expected: expected.cloned(),
            actual: Some(actual),
        }));
    }
    if expected.is_some_and(|expected| *expected != actual) {
        return Err(Box::new(SaveFailure {
            kind: SaveFailureKind::Changed,
            message: "This file changed since you opened it.".into(),
            expected: expected.cloned(),
            actual: Some(actual),
        }));
    }
    Ok(())
}

fn valid_branch_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure(
        !name.is_empty() && name.chars().count() <= MAX_BRANCH_CHARS,
        format!("Name the alternative in {MAX_BRANCH_CHARS} characters or fewer."),
    )?;
    ensure(
        !name.chars().any(char::is_control),
        "That alternative name contains invalid characters.".to_string(),
    )?;
    ensure(
        name != AUTOSAVE_BRANCH,
        "That name is reserved. Choose another one.".to_string(),
    )?;
    Ok(name.to_owned())
}

fn describe_labels(labels: &[String]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for label in labels {
        let label = label.trim();
        if !label.is_empty() && !unique.contains(&label) {
            unique.push(label);
        }
    }
    if unique.is_empty() {
        return "Saved".into();
    }
    clean_label(&unique.join(", "))
}

fn clean_label(label: &str) -> String {
    let flattened: String = label
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let trimmed = flattened.trim();
    if trimmed.chars().count() <= MAX_LABEL_CHARS {
        return trimmed.to_owned();
    }
    let mut cut: String = trimmed.chars().take(MAX_LABEL_CHARS - 1).collect();
    cut.push('…');
    cut
}

fn merge_labels(existing: &str, incoming: &str) -> String {
    let mut merged: Vec<&str> = existing
        .split(", ")
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .collect();
    for label in incoming.split(", ").map(str::trim) {
        if !label.is_empty() && label != "Saved" && !merged.contains(&label) {
            merged.push(label);
        }
    }
    clean_label(&merged.join(", "))
}

fn branch_chain(connection: &Connection, branch: &str) -> Result<Vec<VersionRow>> {
    let Some(head) = branch_head(connection, branch)? else {
        return Ok(vec![]);
    };
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cursor = Some(head);
    while let Some(id) = cursor {
        let row = version_row(connection, id)?
            .filter(|_| seen.insert(id))
            .ok_or_else(|| Error("This project's version history is damaged.".into()))?;
        cursor = row.parent;
        chain.push(row);
    }
    Ok(chain)
}

fn kept_versions(chain: &[VersionRow], now: i64) -> BTreeSet<i64> {
    let mut keep = BTreeSet::new();
    let mut days = BTreeSet::new();
    let mut weeks = BTreeSet::new();
    for (index, version) in chain.iter().enumerate() {
        let age = now.saturating_sub(version.created_at);
        if index == 0 || age <= 7 * DAY_MS {
            keep.insert(version.id);
        } else if age <= 37 * DAY_MS {
            let day = version.created_at.div_euclid(DAY_MS);
            if days.insert(day) {
                keep.insert(version.id);
            }
        } else {
            let week = (version.created_at.div_euclid(DAY_MS) + 3).div_euclid(7);
            if weeks.insert(week) {
                keep.insert(version.id);
            }
        }
    }
    keep
}

fn manifest_cache_key(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    let end = bytes.len();
    let mid = end / 2;
    end.hash(&mut hasher);
    hasher.write(&bytes[..end.min(32)]);
    hasher.write(&bytes[mid..(mid + 32).min(end)]);
    hasher.write(&bytes[end.saturating_sub(32)..]);
    hasher.finish()
}

fn referenced_blobs(connection: &Connection) -> Result<BTreeSet<String>> {
    const MAX_CACHED_MANIFESTS: usize = 32;
    const MAX_CACHED_MANIFEST_BYTES: usize = 64 * 1024;
    let mut statement = connection
        .prepare("SELECT manifest FROM versions")
        .map_err(io)?;
    let mut rows = statement.query([]).map_err(io)?;
    let mut referenced = BTreeSet::new();
    let mut verified = HashMap::<u64, Vec<u8>>::new();
    while let Some(row) = rows.next().map_err(io)? {
        let bytes = match row.get_ref(0).map_err(io)? {
            ValueRef::Blob(bytes) => bytes,
            value => {
                return Err(io(rusqlite::Error::InvalidColumnType(
                    0,
                    "manifest".into(),
                    value.data_type(),
                )));
            }
        };
        let key = (bytes.len() <= MAX_CACHED_MANIFEST_BYTES).then(|| manifest_cache_key(bytes));
        if key.and_then(|key| verified.get(&key)).is_some_and(|cached| cached == bytes) {
            continue;
        }
        let manifest: BTreeMap<String, String> = serde_json::from_slice(bytes)
            .map_err(|error| Error(format!("A version's manifest is damaged: {error}")))?;
        referenced.extend(manifest.into_values());
        if let Some(key) = key {
            if verified.len() == MAX_CACHED_MANIFESTS {
                verified.clear();
            }
            verified.insert(key, bytes.to_vec());
        }
    }
    Ok(referenced)
}

fn blob_hashes(connection: &Connection) -> Result<Vec<String>> {
    let mut statement = connection.prepare("SELECT hash FROM blobs").map_err(io)?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(io)?;
    let mut hashes = Vec::new();
    for row in rows {
        hashes.push(row.map_err(io)?);
    }
    Ok(hashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, ElementKind, Rect, Viewport, empty_element};
    use std::path::PathBuf;

    const DAY: i64 = 86_400_000;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("desegnos-db-{label}-{}", Uuid::new_v4().simple()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn project_path(&self) -> PathBuf {
            self.0.join("project.desegnos")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn project() -> Project {
        let project = Project::new(
            "History".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page = project.home_page_id;
        let mut element = empty_element(
            ElementKind::Text,
            Rect {
                x: 10.0,
                y: 10.0,
                width: 200.0,
                height: 40.0,
            },
        );
        element.text = "Start".into();
        project
            .apply(
                project.revision,
                desegnos_core::Command::InsertElements {
                    page_id: page,
                    parent_id: None,
                    index: 0,
                    elements: vec![element],
                    picture_data_uri: None,
                    size_id: None,
                },
            )
            .unwrap()
    }

    fn version_at(database: &ProjectDatabase, project: &Project, now: i64, label: &str) -> i64 {
        let transaction = database.connection.unchecked_transaction().unwrap();
        let version = save_in(&transaction, project, &[], Some(label), now, true).unwrap();
        transaction.commit().unwrap();
        version.id
    }

    fn image_heavy_project(pictures: usize) -> Project {
        let mut project = project();
        for index in 0..pictures {
            let mut bytes = b"GIF89a".to_vec();
            bytes.extend_from_slice(&1_u16.to_le_bytes());
            bytes.extend_from_slice(&1_u16.to_le_bytes());
            bytes.extend_from_slice(&(index as u32).to_le_bytes());
            bytes.push(b';');
            let uri = desegnos_core::limits::image_data_uri("image/gif", &bytes);
            let (id, stored) = Project::prepare_picture(&uri, 1).unwrap();
            project
                .pictures
                .insert(id, desegnos_core::PictureData::from_data_uri(&stored).unwrap());
        }
        project.validate().unwrap();
        project
    }

    #[test]
    fn history_follows_branch_jumps_and_validates_only_its_ancestors() {
        let directory = TempDir::new("history-ancestry");
        let path = directory.project_path();
        let database = ProjectDatabase::create(&path, &project(), 1).unwrap();
        let db = &database.connection;
        let head = current_head(db).unwrap().1;
        let manifest = version_row(db, head).unwrap().unwrap().manifest;
        for (id, parent) in [(2, 1), (3, 2), (4, 2), (5, 4), (6, 5), (7, 2), (8, 6)] {
            let branch = if matches!(id, 4 | 5 | 6 | 8) { "Review" } else { DEFAULT_BRANCH };
            assert_eq!(insert_version(db, Some(parent), branch, id, "Saved", &manifest).unwrap(), id);
        }
        set_head(db, "Review", 8).unwrap();
        db.execute("UPDATE versions SET manifest = 'unused branch damage' WHERE id = 7", []).unwrap();

        let history = database.history().unwrap();
        assert_eq!(history.branch, "Review");
        assert_eq!(history.primary_branch, DEFAULT_BRANCH);
        assert_eq!(history.branches.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), [DEFAULT_BRANCH, "Review"]);
        assert_eq!(history.versions.iter().map(|v| (v.id, v.parent, v.head)).collect::<Vec<_>>(),
            [(8, Some(6), true), (6, Some(5), false), (5, Some(4), false), (4, Some(2), false), (2, Some(1), false), (1, None, false)]);

        db.execute("UPDATE versions SET parent = 6 WHERE id = 4", []).unwrap();
        assert_eq!(database.history().unwrap_err().0, "This project history contains a cycle.");
        db.execute("UPDATE versions SET parent = 2, manifest = 'bad type' WHERE id = 4", []).unwrap();
        assert_eq!(database.history().unwrap_err().0, "Invalid column type Text at index: 5, name: manifest");

        db.execute("UPDATE versions SET manifest = ?1 WHERE id = 4", [&manifest]).unwrap();
        db.execute_batch("PRAGMA foreign_keys = OFF; DELETE FROM versions WHERE id = 5;").unwrap();
        assert_eq!(database.history().unwrap_err().0, "This project history refers to a missing version.");
    }

    #[test]
    fn save_reads_the_current_version_only_once_and_returns_the_same_summary() {
        let directory = TempDir::new("save-head-once");
        let path = directory.project_path();
        let project = project();
        let database = ProjectDatabase::create(&path, &project, 1).unwrap();
        let mut edited = project.clone();
        edited.name = "Saved once".into();
        edited.revision += 1;

        let saved_at = 1 + AMEND_WINDOW_MS + 1;
        VERSION_ROW_QUERIES.with(|count| count.set(0));
        let saved = database.save(&edited, &[], Some("Saved"), saved_at).unwrap();
        let queries = VERSION_ROW_QUERIES.with(|count| count.get());
        assert_eq!(queries, 1, "the head row is not read again after writing");
        assert_eq!(saved.label, "Saved");
        assert_eq!(saved.created_at, saved_at);
        assert_eq!(saved.parent, Some(1));
        assert!(saved.head);
        assert_eq!(database.load().unwrap().project, edited);
    }

    #[test]
    fn image_heavy_open_batches_blob_reads_and_rejects_a_missing_part() {
        let directory = TempDir::new("batch-load");
        let path = directory.project_path();
        let project = image_heavy_project(BLOB_FETCH_BATCH + 20);
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        let part_count = project_parts::split_project(&project).unwrap().len();
        assert!(part_count > BLOB_FETCH_BATCH);

        BLOB_FETCH_QUERIES.with(|count| count.set(0));
        let loaded = load_project(&path).unwrap();
        let queries = BLOB_FETCH_QUERIES.with(|count| count.get());
        assert_eq!(loaded, project, "batched reads preserve every picture");
        assert_eq!(
            queries, 2,
            "parts are read in {BLOB_FETCH_BATCH}-hash batches, not one query per part"
        );
        assert!(queries < part_count);

        let observer = Connection::open(&path).unwrap();
        let missing: String = observer
            .query_row(
                "SELECT hash FROM blobs WHERE kind = 'image/gif' LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        observer
            .execute("DELETE FROM blobs WHERE hash = ?1", rusqlite::params![missing])
            .unwrap();
        let error = load_project(&path).unwrap_err();
        assert!(
            error.to_string().contains("missing"),
            "a corrupt import still fails loudly: {error}"
        );
    }

    #[test]
    fn streaming_parts_preserve_shared_hash_names_and_corruption_precedence() {
        let directory = TempDir::new("stream-parts");
        let mut expected = image_heavy_project(2);
        let shared = expected.pictures.values().next().unwrap().clone();
        expected.pictures.insert(Uuid::new_v4(), shared);
        let database = ProjectDatabase::create(&directory.project_path(), &expected, 1).unwrap();
        assert_eq!(database.load().unwrap().project, expected);

        let mut edit = expected.clone();
        edit.name = "Recovered with shared picture".into();
        edit.revision += 1;
        database.autosave(&edit, 2).unwrap();
        assert_eq!(database.autosave_work().unwrap().unwrap().project, edit);

        let hashes: Vec<String> = database.connection
            .prepare("SELECT hash FROM blobs WHERE kind = 'image/gif' ORDER BY hash")
            .unwrap().query_map([], |row| row.get(0)).unwrap()
            .collect::<std::result::Result<_, _>>().unwrap();
        assert_eq!(hashes.len(), 2);
        database.connection.execute("DELETE FROM blobs WHERE hash = ?1", [&hashes[0]]).unwrap();
        database.connection.execute("UPDATE blobs SET bytes = 'not bytes' WHERE hash = ?1", [&hashes[1]]).unwrap();
        assert_eq!(database.load().unwrap_err().0, "A stored part is not binary data.");
        database.connection.execute("UPDATE blobs SET bytes = X'00' WHERE hash = ?1", [&hashes[1]]).unwrap();
        assert_eq!(database.load().unwrap_err().0, "A version refers to a stored part that is missing.");
        assert_eq!(database.autosave_work().unwrap_err().0,
            "Desegnos couldn't restore an unsaved project. Its original file is still on disk.");
    }

    #[test]
    fn image_heavy_recovery_reads_blobs_in_batches_and_keeps_the_saved_identity() {
        let directory = TempDir::new("batch-recovery");
        let path = directory.project_path();
        let project = image_heavy_project(BLOB_FETCH_BATCH + 20);
        let database = ProjectDatabase::create(&path, &project, 1).unwrap();
        let mut edited = project.clone();
        edited.name = "Recovered".into();
        edited.revision += 1;
        database.autosave(&edited, 2).unwrap();
        drop(database);

        BLOB_FETCH_QUERIES.with(|count| count.set(0));
        let recovered = read_autosave(&path).unwrap().unwrap();
        let queries = BLOB_FETCH_QUERIES.with(|count| count.get());
        assert_eq!(recovered.project, edited);
        assert_eq!(recovered.created_at, 2);
        assert_eq!(
            queries, 2,
            "recovery uses the same batched blob reader as a normal open"
        );
    }

    #[test]
    fn change_token_sees_another_connection_discarding_autosave() {
        let directory = TempDir::new("change-token");
        let now = 100 * DAY;
        let project = project();
        let database =
            ProjectDatabase::create(&directory.project_path(), &project, now - DAY).unwrap();
        let mut changed = project.clone();
        changed.name = "Unsaved".into();
        database.autosave(&changed, now).unwrap();
        let before = database.change_token().unwrap();

        let other = open_connection(database.path(), ConnectionMode::Durable).unwrap();
        let transaction = other.unchecked_transaction().unwrap();
        clear_autosave(&transaction).unwrap();
        transaction.commit().unwrap();

        let after = database.change_token().unwrap();
        assert_ne!(after.0, before.0, "the other connection's discard is visible");
        assert_eq!(after.1, before.1, "this connection wrote nothing");
    }

    #[test]
    fn saves_amend_only_inside_the_window_and_without_children() {
        let directory = TempDir::new("amend");
        let now = 100 * DAY;
        let project = project();
        let database =
            ProjectDatabase::create(&directory.project_path(), &project, now - DAY).unwrap();

        let mut first = project.clone();
        first.name = "First".into();
        let id = version_at(&database, &first, now, "First");
        let mut second = project.clone();
        second.name = "Second".into();
        let amended = version_at(&database, &second, now + AMEND_WINDOW_MS, "Second");
        assert_eq!(amended, id, "a save inside the window amends");
        assert_eq!(database.load().unwrap().project.name, "Second");

        let mut third = project.clone();
        third.name = "Third".into();
        let next = version_at(&database, &third, now + 2 * AMEND_WINDOW_MS + 1, "Third");
        assert_ne!(next, id, "a save after the window is a new version");
        assert_eq!(database.history().unwrap().versions.len(), 3);

        let transaction = database.connection.unchecked_transaction().unwrap();
        let manifest = version_row(&transaction, next).unwrap().unwrap().manifest;
        insert_version(&transaction, Some(next), "Child", now + 10, "Child", &manifest).unwrap();
        transaction.commit().unwrap();
        let mut fourth = project.clone();
        fourth.name = "Fourth".into();
        let after_child = version_at(&database, &fourth, now + 2 * AMEND_WINDOW_MS + 2, "Fourth");
        assert_ne!(
            after_child, next,
            "a version with children keeps its history"
        );
    }

    #[test]
    fn compaction_reference_scan_distinguishes_equal_length_manifests_and_keeps_error_order() {
        let db = Connection::open_in_memory().unwrap();
        db.execute("CREATE TABLE versions (manifest BLOB NOT NULL)", []).unwrap();
        for index in 0..130 {
            let json = format!(r#"{{"same":"unused","same":"part-{index:03}"}}"#);
            db.execute("INSERT INTO versions VALUES (?1)", [json.as_bytes()]).unwrap();
        }
        let alternate: &[u8] = br#"{"same":"unused","same":"part-new"}"#;
        db.execute("INSERT INTO versions VALUES (?1)", [alternate]).unwrap();
        db.execute("INSERT INTO versions VALUES (?1)", [alternate]).unwrap();
        for suffix in ["one", "two"] {
            let json = format!(r#"{{"{}":"fingerprint-{suffix}","{}":"common"}}"#, "a".repeat(80), "b".repeat(256));
            let collision_key = manifest_cache_key(json.as_bytes());
            let peer = json.replace(suffix, "six");
            assert_eq!(collision_key, manifest_cache_key(peer.as_bytes()));
            db.execute("INSERT INTO versions VALUES (?1)", [json.as_bytes()]).unwrap();
        }
        let oversized = format!(r#"{{"{}":"over-budget"}}"#, "x".repeat(2 * 1024 * 1024));
        let expected = (0..130).map(|i| format!("part-{i:03}")).chain([
            "part-new".to_owned(), "over-budget".to_owned(), "fingerprint-one".to_owned(),
            "fingerprint-two".to_owned(), "common".to_owned(),
        ]).collect::<BTreeSet<_>>();
        for _ in 0..2 {
            db.execute("INSERT INTO versions VALUES (?1)", [oversized.as_bytes()]).unwrap();
        }
        assert_eq!(referenced_blobs(&db).unwrap(), expected);

        let damaged: &[u8] = br#"{"same":"unused","same":42}"#;
        db.execute("INSERT INTO versions VALUES (?1)", [damaged]).unwrap();
        db.execute("INSERT INTO versions VALUES ('wrong type')", []).unwrap();
        let parse_error = serde_json::from_slice::<BTreeMap<String, String>>(damaged).unwrap_err();
        assert_eq!(referenced_blobs(&db).unwrap_err().0, format!("A version's manifest is damaged: {parse_error}"));
        db.execute("DELETE FROM versions WHERE manifest = ?1", [damaged]).unwrap();
        assert_eq!(referenced_blobs(&db).unwrap_err().0, "Invalid column type Text at index: 0, name: manifest");
    }

    #[test]
    fn incomplete_layout_source_never_discards_the_recovery_or_changes_the_original() {
        let directory = TempDir::new("incomplete-layout-document");
        let path = directory.project_path();
        let mut project = project();
        let size = &mut project.pages[0].sizes[0];
        let missing = project_parts::code_html_part(size.id);
        size.replace_file_code(Some(desegnos_core::PageCode {
            html: "<main>Saved artwork</main>".into(),
            css: "main{background:teal}".into(),
            js: String::new(),
        }.into()));
        let database = ProjectDatabase::create(&path, &project, 100).unwrap();
        let mut recovery = project.clone();
        recovery.revision += 1;
        recovery.pages[0].sizes[0].code_mut().unwrap().html =
            "<main>Still recoverable</main>".into();
        database.autosave(&recovery, 200).unwrap();

        let pending: i64 = database.connection.query_row(
            "SELECT id FROM versions WHERE branch = ?1", [AUTOSAVE_BRANCH], |row| row.get(0),
        ).unwrap();
        let valid = version_row(&database.connection, pending).unwrap().unwrap().manifest;
        let mut partial: BTreeMap<String, String> = serde_json::from_slice(&valid).unwrap();
        partial.remove(&missing).unwrap();
        let incomplete = serde_json::to_vec(&partial).unwrap();
        database.connection.execute(
            "UPDATE versions SET manifest = ?1 WHERE id = ?2", params![incomplete, pending],
        ).unwrap();
        drop(database);

        let checked_before = std::fs::read(&path).unwrap();
        let reopened = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        assert_eq!(reopened.load().unwrap().project, project);
        let error = project_from_manifest_with_schema(&reopened.connection, &incomplete)
            .unwrap_err().to_string();
        assert!(error.contains(&missing), "{error}");
        assert!(reopened.autosave_work().unwrap_err().to_string().contains("original file is still on disk"));
        assert_eq!(version_row(&reopened.connection, pending).unwrap().unwrap().manifest, incomplete);
        drop(reopened);
        assert_eq!(std::fs::read(&path).unwrap(), checked_before);
        let reopened = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        reopened.connection.execute(
            "UPDATE versions SET manifest = ?1 WHERE id = ?2", params![valid, pending],
        ).unwrap();
        assert_eq!(reopened.autosave_work().unwrap().unwrap().project, recovery);
    }

    #[test]
    fn losing_every_source_part_cannot_silently_recover_a_blank_layout() {
        let directory = TempDir::new("missing-layout-source");
        let path = directory.project_path();
        let mut saved = project();
        let database = ProjectDatabase::create(&path, &saved, 100).unwrap();
        let mut recovery = saved.clone();
        let layout = &mut recovery.pages[0].sizes[0];
        let id = layout.id;
        layout.replace_file_code(Some(desegnos_core::PageCode {
            html: "<main>Only copy of my pending design</main>".into(),
            css: String::new(),
            js: String::new(),
        }.into()));
        recovery.revision += 1;
        saved.revision += 1;
        database.autosave(&saved, 150).unwrap();
        recovery.revision += 1;
        database.autosave(&recovery, 200).unwrap();
        let pending: i64 = database.connection.query_row(
            "SELECT id FROM versions WHERE branch = ?1", [AUTOSAVE_BRANCH], |row| row.get(0),
        ).unwrap();
        let valid = version_row(&database.connection, pending).unwrap().unwrap().manifest;
        let mut missing: BTreeMap<String, String> = serde_json::from_slice(&valid).unwrap();
        for part in [
            project_parts::code_html_part(id),
            project_parts::code_css_part(id),
            project_parts::code_js_part(id),
        ] {
            missing.remove(&part).unwrap();
        }
        let broken = serde_json::to_vec(&missing).unwrap();
        let update = "UPDATE versions SET manifest = ?1 WHERE id = ?2";
        database.connection.execute(update, params![broken, pending]).unwrap();
        drop(database);

        let checked_before = std::fs::read(&path).unwrap();
        let reopened = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        let error = project_from_manifest_with_schema(&reopened.connection, &broken)
            .unwrap_err().to_string();
        assert!(error.contains("missing all its document files"), "{error}");
        assert!(reopened.autosave_work().is_err());
        assert_eq!(version_row(&reopened.connection, pending).unwrap().unwrap().manifest, broken);
        drop(reopened);
        assert_eq!(std::fs::read(&path).unwrap(), checked_before);
        let reopened = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        reopened.connection.execute(update, params![valid, pending]).unwrap();
        assert_eq!(reopened.autosave_work().unwrap().unwrap().project, recovery);
    }

    #[test]
    fn logical_group_snapshot_survives_saved_head_and_autosave_reopen() {
        use desegnos_core::{CanvasDocument, Command, PageCode, Session, SharedPageCode};
        let directory = TempDir::new("logical-group-reopen");
        let path = directory.project_path();
        let mut project = project();
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let group = Uuid::from_u128(401);
        let a = Uuid::from_u128(402);
        let b = Uuid::from_u128(403);
        let source = PageCode {
            html: format!("<main><div data-d='{group}' data-d-kind='group'></div><i data-d='{a}'>First</i><i data-d='{b}'>Second</i></main>"),
            css: format!("[data-d='{group}']{{display:contents}}"),
            js: "window.fixture = 'keep author code'".into(),
        };
        project.pages[0].sizes[0].replace_legacy_elements(Default::default());
        project.pages[0].sizes[0].replace_file_code(Some(SharedPageCode::new(source.clone())));
        let expected_art = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
        let groups = BTreeMap::from([(group, vec![a,b])]);
        project.pages[0].sizes[0].replace_file_code(Some(SharedPageCode::new(source).with_logical_groups(groups.clone()).unwrap()));
        let database = ProjectDatabase::create(&path, &project, 100).unwrap();
        assert_eq!(database.load().unwrap().project, project);
        let mut active = Session::new(project.clone()).unwrap();
        active.execute(project.revision, Command::RemoveElements { page_id: page, ids: vec![a] }).unwrap();
        let edited = active.project().clone();
        database.autosave(&edited, 200).unwrap();
        drop(database);
        let saved_bytes = std::fs::read(&path).unwrap();
        let reopened = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        let original = reopened.load().unwrap().project;
        assert_eq!(original, project);
        assert_eq!(CanvasDocument::for_editor_layout(&original, page, size).unwrap(), expected_art);
        let recovery = reopened.autosave_work().unwrap().unwrap().project;
        assert_eq!(recovery, edited);
        let code = recovery.page(page).unwrap().size(size).unwrap().document_source().unwrap();
        assert_eq!(code.logical_groups()[&group], [b]);
        assert_eq!(code.layer_index().unwrap().editor_parent(b), Some(group));
        assert_eq!(code.layer_index().unwrap().get(b).unwrap().parent, None);
        assert!(code.layer_index().unwrap().get(a).is_none());
        drop(reopened);
        assert_eq!(std::fs::read(&path).unwrap(), saved_bytes);
    }

    #[test]
    fn damaged_autosave_manifest_rolls_back_compaction_history_thinning() {
        let directory = TempDir::new("compact-damaged-autosave");
        let now = 200 * DAY;
        let start = now - 20 * DAY;
        let project = project();
        let database = ProjectDatabase::create(&directory.project_path(), &project, start).unwrap();
        let mut saved = project.clone();
        saved.revision += 1;
        saved.name = "Saved".into();
        version_at(&database, &saved, start + 2 * AMEND_WINDOW_MS, "Saved");
        saved.revision += 1;
        saved.name = "Saved again".into();
        version_at(&database, &saved, start + 4 * AMEND_WINDOW_MS, "Saved again");
        let mut recovery = saved.clone();
        recovery.revision += 1;
        recovery.name = "Recovery".into();
        database.autosave(&recovery, now).unwrap();
        let connection = &database.connection;
        let orphan = "orphan-before-scan";
        connection.execute("INSERT INTO blobs VALUES (?1, 'json', X'00')", [orphan]).unwrap();
        let before = database.history().unwrap();
        let before_blobs = blob_hashes(connection).unwrap();
        let autosave_id: i64 = connection.query_row(
            "SELECT id FROM versions WHERE branch = ?1", [AUTOSAVE_BRANCH], |row| row.get(0),
        ).unwrap();
        let original = version_row(connection, autosave_id).unwrap().unwrap().manifest;
        let invalid: &[u8] = b"{";
        connection.execute("UPDATE versions SET manifest = ?1 WHERE id = ?2", params![invalid, autosave_id]).unwrap();
        assert!(database.compact(now).unwrap_err().0.starts_with("A version's manifest is damaged:"));
        assert_eq!(format!("{:?}", database.history().unwrap().versions), format!("{:?}", before.versions));
        assert_eq!(blob_hashes(connection).unwrap(), before_blobs);
        connection.execute("UPDATE versions SET manifest = ?1 WHERE id = ?2", params![original, autosave_id]).unwrap();
        let result = database.compact(now).unwrap();
        assert_eq!(result.removed_versions, 1);
        assert!(result.removed_blobs >= 1);
        assert_eq!(database.load().unwrap().project, saved);
        assert_eq!(database.autosave_work().unwrap().unwrap().project, recovery);
        assert!(!blob_hashes(connection).unwrap().contains(&orphan.to_string()));
    }

    #[test]
    fn compact_batches_are_atomic_and_preserve_recovery_references() {
        let directory = TempDir::new("compact-batches");
        let now = 200 * DAY;
        let project = project();
        let database =
            ProjectDatabase::create(&directory.project_path(), &project, now - 20 * DAY).unwrap();
        let mut latest = project.clone();
        latest.name = "Saved".into();
        latest.revision += 1;
        version_at(&database, &latest, now - 20 * DAY + 10_000, "Saved");
        let mut unsaved = latest.clone();
        unsaved.name = "Recovery still present".into();
        unsaved.revision += 1;
        database.autosave(&unsaved, now).unwrap();
        let transaction = database.connection.unchecked_transaction().unwrap();
        for index in 0..(BLOB_FETCH_BATCH + 17) {
            transaction.execute(
                "INSERT INTO blobs(hash, kind, bytes) VALUES (?1, 'json', X'00')",
                [format!("orphan/{index:05}")],
            ).unwrap();
        }
        transaction.commit().unwrap();
        let all_blobs = blob_hashes(&database.connection).unwrap().into_iter().collect::<BTreeSet<_>>();
        let history_before = database.history().unwrap();
        database.connection.execute_batch(
            "CREATE TEMP TRIGGER stop_cleanup BEFORE DELETE ON blobs
             WHEN OLD.hash = 'orphan/00258'
             BEGIN SELECT RAISE(ABORT, 'synthetic cleanup abort'); END;",
        ).unwrap();
        assert!(database.compact(now).unwrap_err().0.contains("synthetic cleanup abort"));
        assert_eq!(blob_hashes(&database.connection).unwrap().into_iter().collect::<BTreeSet<_>>(), all_blobs);
        let history_after = database.history().unwrap();
        assert_eq!(format!("{:?}", history_after.versions), format!("{:?}", history_before.versions));
        assert_eq!(database.autosave_work().unwrap().unwrap().project, unsaved);
        database.connection.execute_batch("DROP TRIGGER stop_cleanup").unwrap();
        let report = database.compact(now).unwrap();
        assert!(report.removed_blobs >= BLOB_FETCH_BATCH + 17);
        let remaining = blob_hashes(&database.connection).unwrap().into_iter().collect::<BTreeSet<_>>();
        assert_eq!(remaining, referenced_blobs(&database.connection).unwrap());
        assert_eq!(database.load().unwrap().project, latest);
        assert_eq!(database.autosave_work().unwrap().unwrap().project, unsaved);
    }

    #[test]
    fn compact_keeps_the_documented_versions_and_drops_unreferenced_blobs() {
        let directory = TempDir::new("compact");
        let now = 200 * DAY;
        let project = project();
        let database =
            ProjectDatabase::create(&directory.project_path(), &project, now - 100 * DAY).unwrap();

        let times = [
            now - 40 * DAY,
            now - 20 * DAY,
            now - 20 * DAY + 3_600_000,
            now - 20 * DAY + 7_200_000,
            now - 2 * DAY,
            now,
        ];
        let mut versions = Vec::new();
        for (index, time) in times.iter().enumerate() {
            let mut changed = project.clone();
            changed.revision = index as u64 + 1;
            changed.pages[0].sizes[0].legacy_elements_mut()[0].text = format!("Version {index}");
            versions.push(version_at(&database, &changed, *time, &format!("V{index}")));
        }
        let before_blobs: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0))
            .unwrap();
        let report = database.compact(now).unwrap();
        assert_eq!(
            report.removed_versions, 2,
            "same-day older versions are thinned"
        );
        assert!(
            report.removed_blobs >= 2,
            "blobs only the removed versions used are gone"
        );
        let after_blobs: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before_blobs - after_blobs, report.removed_blobs as i64);

        let mut labels = Vec::new();
        let mut statement = database
            .connection
            .prepare("SELECT label FROM versions ORDER BY id")
            .unwrap();
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap();
        for row in rows {
            labels.push(row.unwrap());
        }
        assert!(labels.contains(&"Created the project".to_string()));
        assert!(labels.contains(&"V0".to_string()), "an old week is kept");
        assert!(
            labels.contains(&"V3".to_string()),
            "the newest of the day is kept"
        );
        assert!(labels.contains(&"V4".to_string()), "the last 7 days stay");
        assert!(labels.contains(&"V5".to_string()), "the head stays");
        assert!(
            !labels.contains(&"V1".to_string()),
            "older same-day versions go"
        );
        assert!(
            !labels.contains(&"V2".to_string()),
            "older same-day versions go"
        );
        assert!(versions.contains(&versions[5]), "the head id is stable");
    }

    #[test]
    fn cached_boundary_requires_live_identity_metadata_and_a_stored_blob() {
        let project = project();
        let mut page = project.pages[0].clone();
        page.sizes[0].x = 0.0;
        let metadata_json = serde_json::to_vec(&page_metadata(&page)).unwrap();
        let hash = "cached-boundary";
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch("CREATE TABLE blobs(hash TEXT, kind TEXT, bytes BLOB);")
            .unwrap();
        connection
            .execute(
                "INSERT INTO blobs(hash, kind, bytes) VALUES (?1, 'json', ?2)",
                params![hash, b"{}"],
            )
            .unwrap();
        let mut previous = AutosaveCache::new();
        previous.insert(
            page.id,
            CachedBoundary {
                metadata_json: Arc::from(metadata_json.as_slice()),
                hash: hash.into(),
                layout_artwork: page
                    .sizes
                    .iter()
                    .map(BoundaryArtworkWitness::read)
                    .collect(),
            },
        );
        let mut contains = connection
            .prepare_cached("SELECT 1 FROM blobs WHERE hash = ?1 AND kind = 'json'")
            .unwrap();

        assert!(
            cached_boundary(&mut contains, &page, &metadata_json, &previous)
                .unwrap()
                .is_some()
        );

        let mut signed_zero = page.clone();
        signed_zero.sizes[0].x = -0.0;
        let signed_zero_metadata = serde_json::to_vec(&page_metadata(&signed_zero)).unwrap();
        assert!(
            cached_boundary(&mut contains, &signed_zero, &signed_zero_metadata, &previous)
                .unwrap()
                .is_none()
        );

        let mut mutated = page.clone();
        mutated.sizes[0].legacy_elements_mut().clear();
        assert!(
            cached_boundary(&mut contains, &mutated, &metadata_json, &previous)
                .unwrap()
                .is_none()
        );

        connection
            .execute("DELETE FROM blobs WHERE hash = ?1", params![hash])
            .unwrap();
        assert!(
            cached_boundary(&mut contains, &page, &metadata_json, &previous)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn document_autosave_boundary_has_no_element_identity_dependency() {
        let original = project();
        let source = desegnos_core::prepare_document_projects(&original).unwrap();
        let size = &source.pages[0].sizes[0];
        assert!(size.document_source().is_some());
        let witness = BoundaryArtworkWitness::read(size);
        assert!(matches!(witness, BoundaryArtworkWitness::MetadataOnly));
        let mut edited = size.clone();
        edited.replace_legacy_elements(Default::default());
        edited.code_mut().unwrap().css.push_str(" /* source-only edit */");
        assert!(witness.matches(&edited));
        assert!(!witness.matches(&original.pages[0].sizes[0]), "a stored model must not reuse the metadata-only blob");
    }

    #[test]
    fn first_save_of_mirror_free_layout_keeps_document_assets_and_authored_script() {
        use desegnos_core::{CanvasDocument, PageCode, PictureData, prepare_document_projects};
        let temporary = TempDir::new("document-assets-first-save");
        let path = temporary.project_path();
        let mut base = project();
        let page = base.home_page_id;
        let size = base.pages[0].base_size_id();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;
        let (picture, uri) = Project::prepare_picture_bytes("image/svg+xml", svg, 8).unwrap();
        let image = PictureData::from_data_uri(&uri).unwrap();
        let src = format!("assets/{}.svg", picture.simple());
        let mut layer = empty_element(
            ElementKind::Image,
            Rect { x: 8.0, y: 8.0, width: 64.0, height: 64.0 },
        );
        layer.image = Some(picture);
        let id = layer.id;
        let private_note = "Private migration fixture text, never in markup.";
        layer.meta.image_source = Some(private_note.into());
        let text = base.pages[0].sizes[0].elements()[0].id;
        base.pictures.insert(picture, image.clone());
        base.pages[0].sizes[0].legacy_elements_mut().push(layer);
        let authored_js = format!("window.fixture = 'café 🌷'; window.picture = './{src}';");
        base.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<!doctype html><main><p data-d="{text}">Start</p><template data-d="{id}" data-desegnos-model></template></main>"#),
            css: String::new(),
            js: authored_js.clone(),
        }.into()));
        let origin = ProjectDatabase::create(&path, &base, 1).unwrap();
        let stamp = origin.stamp().unwrap();
        let anchor = origin.saved_manifest_anchor(&stamp).unwrap();
        let before = fs::read(&path).unwrap();

        let mut converted = prepare_document_projects(&base).unwrap();
        let layout = &converted.pages[0].sizes[0];
        assert!(layout.elements().is_empty());
        assert!(layout.code().unwrap().html.contains(&src));
        assert!(!layout.code().unwrap().html.contains(private_note));
        assert_eq!(converted.document_layer_notes[&size][&id].image_source.as_deref(), Some(private_note));
        converted.revision += 1;
        converted.prune_picture_store().unwrap();
        assert_eq!(converted.pictures.get(&picture), Some(&image));
        let private_path = path.with_file_name("private.desegnos");
        let private = ProjectDatabase::create(&private_path, &base, 2).unwrap();
        private.autosave(&converted, 3).unwrap();
        drop(private);
        assert_eq!(fs::read(&path).unwrap(), before);
        let private = ProjectDatabase::open(&private_path).unwrap();
        let recovered = private.autosave_work().unwrap().unwrap();
        assert_eq!(recovered.project, converted);
        let private_before = fs::read(&private_path).unwrap();

        origin.connection.execute_batch(
            "CREATE TEMP TRIGGER interrupt_first_save BEFORE INSERT ON versions
             BEGIN SELECT RAISE(ABORT, 'synthetic interrupted first save'); END;",
        ).unwrap();
        let failure = origin.save_checked_with_private_history(
            &recovered.project, Some(&stamp), &[], None, 4, Some(&private), Some(&anchor),
        ).unwrap_err();
        assert!(failure.to_string().contains("synthetic interrupted first save"));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(origin.stamp().unwrap(), stamp);
        assert_eq!(origin.saved_manifest_anchor(&stamp).unwrap(), anchor);
        assert_eq!(origin.load().unwrap().project, base);
        assert_eq!(fs::read(&private_path).unwrap(), private_before);
        origin.connection.execute_batch("DROP TRIGGER interrupt_first_save").unwrap();

        origin.save_checked_with_private_history(
            &recovered.project, Some(&stamp), &[], None, 4, Some(&private), Some(&anchor),
        ).unwrap();
        drop(origin);

        let reopened = ProjectDatabase::open(&path).unwrap();
        let saved = reopened.load().unwrap().project;
        assert_eq!(saved, converted);
        let doc = CanvasDocument::for_editor_layout(&saved, page, size).unwrap();
        assert!(doc.html.contains(&src));
        assert_eq!(doc.assets[&src].as_slice(), image.bytes());
        assert_eq!(
            doc.assets[&CanvasDocument::page_script(page)].as_slice(),
            authored_js.as_bytes()
        );
        let plan = desegnos_core::plan_export(&saved, &[page], Uuid::new_v4()).unwrap();
        let bundle = desegnos_core::direct_export_bundle_from_plan(&saved, &plan).unwrap();
        assert_eq!(bundle.files[&src].as_slice(), image.bytes());
        assert_eq!(reopened.version_project(stamp.version).unwrap(), base);
    }

    #[test]
    fn document_upgrade_retains_the_exact_predecessor_through_history_compaction() {
        let temporary = TempDir::new("retain-document-upgrade-source");
        let path = temporary.project_path();
        let raw = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
        fs::write(&path, raw).unwrap();
        let origin = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        let old = origin.load().unwrap();
        let source = version_row(&origin.connection, old.version).unwrap().unwrap();
        let mut upgraded = desegnos_core::prepare_document_projects(&old.project).unwrap();
        upgraded.revision += 1;
        let time = source.created_at + 1000;
        let stamp = origin.stamp().unwrap();
        origin.save_checked_with_private_history(
            &upgraded, Some(&stamp), &[], Some("Document conversion"), time, None,
            old.source_manifest.as_deref(),
        ).unwrap();
        upgraded.revision += 1;
        upgraded.name = "Later edit in the same week".into();
        origin.save(&upgraded, &[], None, time + 3_600_000).unwrap();
        origin.compact(time + 60 * DAY_MS).unwrap();
        let retained = version_row(&origin.connection, old.version).unwrap().unwrap();
        assert_eq!(retained.manifest, source.manifest);
        assert_eq!(retained.label, source.label);
        assert_eq!(origin.version_project(old.version).unwrap(), old.project);
        assert_eq!(origin.load().unwrap().project, upgraded);
    }

    #[test]
    fn first_save_promotes_named_v14_private_checkpoints_exactly_once() {
        let temporary = TempDir::new("promote-v14-checkpoints");
        let path = temporary.project_path();
        let bytes = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
        fs::write(&path, bytes).unwrap();
        let origin = ProjectDatabase::open(&path).unwrap();
        origin.create_branch("Alternative").unwrap();
        let original = origin.switch_branch("Alternative").unwrap();
        let before = fs::read(&path).unwrap();
        let stamp = origin.stamp().unwrap();
        let original_manifest = version_row(&origin.connection, original.version).unwrap().unwrap().manifest;

        let private = ProjectDatabase::create(&path.with_file_name("private.desegnos"), &original.project, 1).unwrap();
        let private_stamp = private.stamp().unwrap();
        let mut first = original.project.clone();
        first.name = "First request".into();
        first.revision += 1;
        private.checkpoint(&first, &private_stamp, "Request one", 2).unwrap();
        let mut second = first.clone();
        second.name = "Second request".into();
        second.revision += 1;
        private.checkpoint(&second, &private_stamp, "Request two", 3).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
        let private_before = fs::read(private.path()).unwrap();

        let wrong_base = origin.save_checked_with_private_history(
            &second, Some(&stamp), &[], None, 4, Some(&private), Some("wrong digest"),
        ).unwrap_err();
        assert_eq!(wrong_base.kind, SaveFailureKind::Changed);
        assert_eq!(fs::read(&path).unwrap(), before);
        let saved = origin.save_checked_with_private_history(
            &second, Some(&stamp), &[], Some("Final save"), 4, Some(&private), original.source_manifest.as_deref(),
        ).unwrap();
        assert_eq!(saved.label, "Request two", "identical final state has one checkpoint");
        assert_eq!(origin.load().unwrap().project, second);
        let history = origin.history().unwrap();
        assert_eq!(history.branch, "Alternative");
        assert_eq!(history.versions.len(), 3);
        assert_eq!(history.versions[0].created_at, 3);
        assert_eq!(history.versions[1].label, "Request one");
        assert_eq!(history.versions[1].created_at, 2);
        assert_eq!(history.versions[1].parent, Some(original.version));
        assert_eq!(origin.version_project(history.versions[1].id).unwrap(), first);
        assert_eq!(version_row(&origin.connection, original.version).unwrap().unwrap().manifest, original_manifest);
        assert_eq!(origin.switch_branch("Main").unwrap().source_schema, 14);
        assert_eq!(fs::read(private.path()).unwrap(), private_before);
    }

    #[test]
    fn first_save_as_copies_private_named_states_without_replacing_unapproved_files() {
        let temporary = TempDir::new("first-save-as-history");
        let private_path = temporary.project_path();
        let base = project();
        let private = ProjectDatabase::create(&private_path, &base, 1).unwrap();
        let mut first = base.clone();
        first.name = "A complete inline edit".into();
        first.revision += 1;
        private.checkpoint(&first, &private.stamp().unwrap(), "AI inline edit", 2).unwrap();
        let mut latest = first.clone();
        latest.name = "A later unsaved edit".into();
        latest.revision += 1;
        private.autosave(&latest, 3).unwrap();
        let private_before = fs::read(&private_path).unwrap();

        let path = private_path.with_file_name("Named.desegnos");
        let created = ProjectDatabase::create_with_private_history(&path, &latest, 4, &private).unwrap();
        let history = created.history().unwrap();
        assert_eq!(history.versions.len(), 3);
        assert_eq!(history.versions[0].label, "Saved");
        assert_eq!(history.versions[1].label, "AI inline edit");
        assert_eq!(created.version_project(history.versions[1].id).unwrap(), first);
        assert_eq!(created.load().unwrap().project, latest);
        assert_eq!(fs::read(&private_path).unwrap(), private_before);

        let occupied_path = private_path.with_file_name("Occupied.desegnos");
        let occupied = ProjectDatabase::create(&occupied_path, &project(), 1).unwrap();
        let occupied_before = fs::read(&occupied_path).unwrap();
        assert!(ProjectDatabase::create_with_private_history(&occupied_path, &latest, 4, &private).is_err());
        let observed = occupied.stamp().unwrap();
        let unauthorized = occupied.save_replacing_with_private_history(
            &latest, &observed, false, &[], None, 4, Some(&private),
        ).unwrap_err();
        assert_eq!(unauthorized.kind, SaveFailureKind::DifferentProject);
        assert_eq!(fs::read(&occupied_path).unwrap(), occupied_before);
        let replaced = occupied.save_replacing_with_private_history(
            &latest, &observed, true, &[], None, 4, Some(&private),
        ).unwrap();
        assert_eq!(replaced.label, "Saved");
        assert_eq!(occupied.history().unwrap().versions[1].label, "AI inline edit");
        assert_eq!(occupied.load().unwrap().project, latest);
    }

    #[test]
    fn corrupted_second_private_checkpoint_rolls_back_the_entire_explicit_save() {
        let temporary = TempDir::new("private-checkpoint-rollback");
        let path = temporary.project_path();
        let bytes = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
        fs::write(&path, bytes).unwrap();
        let origin = ProjectDatabase::open(&path).unwrap();
        let original = origin.load().unwrap();
        let private = ProjectDatabase::create(&path.with_file_name("private.desegnos"), &original.project, 1).unwrap();
        let private_stamp = private.stamp().unwrap();
        let mut latest = original.project.clone();
        for (time, label) in [(2, "Request one"), (3, "Request two")] {
            latest.name = label.into();
            latest.revision += 1;
            private.checkpoint(&latest, &private_stamp, label, time).unwrap();
        }
        private.connection.execute("UPDATE versions SET manifest = X'7b' WHERE label = 'Request two'", []).unwrap();
        let private_before = fs::read(private.path()).unwrap();
        assert!(origin.save_checked_with_private_history(
            &latest, Some(&origin.stamp().unwrap()), &[], None, 4, Some(&private), original.source_manifest.as_deref(),
        ).is_err());
        assert_eq!(&fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(private.path()).unwrap(), private_before);
        assert_eq!(origin.history().unwrap().versions.len(), 1);
    }

    #[test]
    fn save_as_keeps_private_checkpoints_already_committed_by_restore() {
        let temporary = TempDir::new("save-as-private-history-restored");
        let private_path = temporary.project_path();
        let base = project();
        let private = ProjectDatabase::create(&private_path, &base, 1).unwrap();
        let mut first = base.clone();
        first.name = "A request".into();
        first.revision += 1;
        private.checkpoint(&first, &private.stamp().unwrap(), "AI inline edit", 2).unwrap();
        let version = private.history().unwrap().versions[0].id;
        private.restore(version, 3).unwrap();
        assert!(private.autosave_work().unwrap().is_none());
        let target = private_path.with_file_name("Named.desegnos");
        let saved = ProjectDatabase::create_with_private_history(&target, &first, 4, &private).unwrap();
        let history = saved.history().unwrap();
        assert_eq!(history.versions.len(), 3);
        assert_eq!(history.versions[0].label, "Restored a version");
        assert_eq!(history.versions[1].label, "AI inline edit");
        assert_eq!(saved.load().unwrap().project, first);
    }

    #[test]
    fn read_autosave_summary_skips_pictures_while_read_autosave_validates_parts() {
        let temporary = TempDir::new("autosave-summary-lightweight");
        let path = temporary.project_path();
        let base = project();
        let db = ProjectDatabase::create(&path, &base, 1).unwrap();
        let mut edited = base.clone();
        edited.name = "Recovered Photos".into();
        edited.revision += 1;
        let pic_id = Uuid::new_v4();
        edited.pictures.insert(
            pic_id,
            desegnos_core::PictureData::from_data_uri("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap(),
        );
        db.autosave(&edited, 42).unwrap();
        db.connection
            .execute("DELETE FROM blobs WHERE kind = 'image/png'", [])
            .unwrap();
        drop(db);

        let summary = read_autosave_summary(&path).unwrap().unwrap();
        assert_eq!(
            summary,
            AutosaveSummary {
                project_id: edited.id,
                name: "Recovered Photos".into(),
                revision: edited.revision,
                created_at: 42,
            }
        );
        assert!(read_autosave(&path).is_err());
    }

    #[test]
    fn promote_private_checkpoints_copies_raw_picture_blobs_and_rejects_missing_blob() {
        let temporary = TempDir::new("promote-raw-blobs");
        let origin_path = temporary.project_path();
        let base = project();
        let origin = ProjectDatabase::create(&origin_path, &base, 1).unwrap();
        let stamp = origin.stamp().unwrap();

        let private_path = origin_path.with_file_name("private.desegnos");
        let private = ProjectDatabase::create(&private_path, &base, 1).unwrap();
        let private_stamp = private.stamp().unwrap();
        let mut with_photo = base.clone();
        with_photo.name = "With Photo".into();
        with_photo.revision += 1;
        with_photo.pictures.insert(
            Uuid::new_v4(),
            desegnos_core::PictureData::from_data_uri("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap(),
        );
        private
            .checkpoint(&with_photo, &private_stamp, "Add photo", 2)
            .unwrap();

        let saved = origin
            .save_checked_with_private_history(
                &with_photo,
                Some(&stamp),
                &[],
                None,
                3,
                Some(&private),
                None,
            )
            .unwrap();
        assert_eq!(saved.label, "Add photo");
        assert_eq!(origin.load().unwrap().project, with_photo);

        let origin2_path = origin_path.with_file_name("origin2.desegnos");
        let origin2 = ProjectDatabase::create(&origin2_path, &base, 1).unwrap();
        let stamp2 = origin2.stamp().unwrap();
        private
            .connection
            .execute("DELETE FROM blobs WHERE kind = 'image/png'", [])
            .unwrap();
        assert!(
            origin2
                .save_checked_with_private_history(
                    &with_photo,
                    Some(&stamp2),
                    &[],
                    None,
                    3,
                    Some(&private),
                    None,
                )
                .is_err()
        );
        assert_eq!(origin2.history().unwrap().versions.len(), 1);
    }

    #[test]
    fn promote_private_checkpoints_rejects_malformed_boundary_json_and_preserves_missing_blob_precedence() {
        let temporary = TempDir::new("promote-malformed-boundary");
        let origin_path = temporary.project_path();
        let base = project();
        let origin = ProjectDatabase::create(&origin_path, &base, 1).unwrap();
        let origin_before = fs::read(&origin_path).unwrap();
        let stamp = origin.stamp().unwrap();

        let private_path = origin_path.with_file_name("private.desegnos");
        let private = ProjectDatabase::create(&private_path, &base, 1).unwrap();
        let private_stamp = private.stamp().unwrap();

        let mut first = base.clone();
        first.name = "Historical step".into();
        first.revision += 1;
        first.pages[0].name = "Historical page".into();
        first.pictures.insert(
            Uuid::new_v4(),
            desegnos_core::PictureData::from_data_uri("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap(),
        );
        private
            .checkpoint(&first, &private_stamp, "Historical step", 2)
            .unwrap();

        let mut second = first.clone();
        second.name = "Valid newer head".into();
        second.revision += 1;
        second.pages[0].name = "Valid newer page".into();
        private
            .checkpoint(&second, &private_stamp, "Valid newer head", 3)
            .unwrap();

        let first_manifest: Vec<u8> = private
            .connection
            .query_row(
                "SELECT manifest FROM versions WHERE label = 'Historical step'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let first_hashes: BTreeMap<String, String> =
            serde_json::from_slice(&first_manifest).unwrap();
        let boundary_hash = first_hashes
            .iter()
            .find_map(|(name, hash)| name.starts_with("boundary/").then(|| hash.clone()))
            .unwrap();
        private
            .connection
            .execute(
                "UPDATE blobs SET bytes = X'7b' WHERE hash = ?1",
                params![boundary_hash],
            )
            .unwrap();

        let err = origin
            .save_checked_with_private_history(
                &second,
                Some(&stamp),
                &[],
                None,
                4,
                Some(&private),
                None,
            )
            .unwrap_err();
        assert_eq!(err.kind, SaveFailureKind::Io);
        assert_eq!(fs::read(&origin_path).unwrap(), origin_before);
        assert_eq!(origin.history().unwrap().versions.len(), 1);

        private
            .connection
            .execute("DELETE FROM blobs WHERE kind = 'image/png'", [])
            .unwrap();
        let missing_err = origin
            .save_checked_with_private_history(
                &second,
                Some(&stamp),
                &[],
                None,
                5,
                Some(&private),
                None,
            )
            .unwrap_err();
        assert!(
            missing_err
                .message
                .contains("A version refers to a stored part that is missing."),
            "expected missing-blob precedence, got: {}",
            missing_err.message
        );
        assert_eq!(fs::read(&origin_path).unwrap(), origin_before);
        assert_eq!(origin.history().unwrap().versions.len(), 1);
    }

    #[test]
    fn wal_sidecars_are_removed_on_save_and_close() {
        let dir = TempDir::new("wal-sidecars");
        let path = dir.project_path();
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        let shm = PathBuf::from(format!("{}-shm", path.display()));

        let mut project = project();
        let db = ProjectDatabase::create(&path, &project, 1).unwrap();
        let stamp = db.stamp().unwrap();

        let writer = db.checkpoint_writer().unwrap();
        project.name = "Edited".into();
        project.revision += 1;
        writer.autosave(&project, 2).unwrap();
        assert!(wal.exists(), "WAL checkpoint writer should create -wal while open");
        drop(writer);

        db.save_checked(&project, Some(&stamp), &[], None, 3)
            .unwrap();
        assert!(!wal.exists(), "-wal must be removed after explicit Save");
        assert!(!shm.exists(), "-shm must be removed after explicit Save");

        let writer = db.checkpoint_writer().unwrap();
        project.name = "Unsaved edit".into();
        project.revision += 1;
        writer.autosave(&project, 4).unwrap();
        assert!(wal.exists(), "WAL checkpoint writer should recreate -wal on autosave");
        drop(writer);
        drop(db);

        assert!(!wal.exists(), "-wal must be removed after closing the project");
        assert!(!shm.exists(), "-shm must be removed after closing the project");
        assert!(path.exists(), "the single .desegnos file must remain");

        let reopened = ProjectDatabase::open(&path).unwrap();
        let recovered = reopened.autosave_work().unwrap().expect("recovery present");
        assert_eq!(recovered.project.name, "Unsaved edit");
    }

    #[test]
    fn des366_hot_rollback_journal_recovers_cleanly_on_read_and_preserves_readonly() {
        let dir = TempDir::new("des366-hot-journal");
        let source = dir.project_path();
        let crashed = dir.0.join("crashed.desegnos");
        let crashed_journal = dir.0.join("crashed.desegnos-journal");
        let readonly_clean = dir.0.join("readonly-clean.desegnos");
        let readonly_crashed = dir.0.join("readonly-crashed.desegnos");
        let readonly_crashed_journal = dir.0.join("readonly-crashed.desegnos-journal");

        let mut proj = project();
        let db = ProjectDatabase::create(&source, &proj, 1).unwrap();
        proj.name = "Committed Autosave".into();
        proj.revision += 1;
        db.autosave(&proj, 2).unwrap();
        drop(db);

        fs::copy(&source, &readonly_clean).unwrap();
        let mut ro_clean_perms = fs::metadata(&readonly_clean).unwrap().permissions();
        ro_clean_perms.set_readonly(true);
        fs::set_permissions(&readonly_clean, ro_clean_perms).unwrap();
        let ro_summary = read_autosave_summary(&readonly_clean).unwrap().expect("summary");
        assert_eq!(ro_summary.name, "Committed Autosave");
        assert!(
            !lock_path(&readonly_clean).unwrap().exists(),
            "reading a clean read-only database must not create a lock file"
        );
        let mut rw_clean_perms = fs::metadata(&readonly_clean).unwrap().permissions();
        rw_clean_perms.set_readonly(false);
        fs::set_permissions(&readonly_clean, rw_clean_perms).unwrap();

        let source_journal = PathBuf::from(format!("{}-journal", source.display()));
        {
            let mut raw = Connection::open(&source).unwrap();
            raw.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA locking_mode = NORMAL; PRAGMA cache_size = 1;")
                .unwrap();
            let tx = raw
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .unwrap();
            for i in 0..32 {
                tx.execute(
                    "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![format!("uncommitted_{i}"), "x".repeat(512)],
                )
                .unwrap();
            }
            assert!(
                fs::metadata(&source_journal).map(|m| m.len()).unwrap_or(0) >= 4616,
                "spilled write transaction must flush a hot rollback journal"
            );
            fs::copy(&source, &crashed).unwrap();
            fs::copy(&source_journal, &crashed_journal).unwrap();
            fs::copy(&source, &readonly_crashed).unwrap();
            fs::copy(&source_journal, &readonly_crashed_journal).unwrap();
            drop(tx);
        }

        let summary = read_autosave_summary(&crashed)
            .expect("hot rollback journal must recover during read_autosave_summary")
            .expect("autosave summary must be readable");
        assert_eq!(summary.name, "Committed Autosave");
        assert!(
            !crashed_journal.exists(),
            "hot rollback journal must be rolled back and removed after recovery"
        );
        let recovered = read_autosave(&crashed).unwrap().expect("autosave work");
        assert_eq!(recovered.project.name, "Committed Autosave");
        let loaded = load_project(&crashed).unwrap();
        assert_eq!(loaded.id, proj.id);

        let mut ro_crashed_perms = fs::metadata(&readonly_crashed).unwrap().permissions();
        ro_crashed_perms.set_readonly(true);
        fs::set_permissions(&readonly_crashed, ro_crashed_perms).unwrap();
        let ro_err = read_autosave_summary(&readonly_crashed).unwrap_err();
        assert!(
            !ro_err.0.contains("attempt to write a readonly database"),
            "raw SQLite error must not leak: {}",
            ro_err.0
        );
        let mut rw_crashed_perms = fs::metadata(&readonly_crashed).unwrap().permissions();
        rw_crashed_perms.set_readonly(false);
        fs::set_permissions(&readonly_crashed, rw_crashed_perms).unwrap();
    }

}
