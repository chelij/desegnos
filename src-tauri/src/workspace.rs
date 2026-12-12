use crate::native_files::{
    LockExt, NativeResult, SMALL_RECORD_BYTES, message, open_lock_file, read_json,
};
use crate::project_history::ProjectHistoryView;
use desegnos_core::{
    Appearance, CanvasTemplate, Command, GenerationCandidate, GeometryDelta, Project, RequirementsSnapshot,
    Session,
    limits::{AUTOSAVE_INTERVAL_MS, MAX_NAME_CHARS},
};
use desegnos_storage::{
    AutosaveProject, CheckpointQueue, FileStamp, LoadedProject, ProjectDatabase, SaveFailure,
    SaveFailureKind, remove_project_files, write_text,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

pub(crate) type WorkspaceState<'a> = State<'a, Mutex<Workspace>>;

const AUTOSAVE_INTERVAL: Duration = Duration::from_millis(AUTOSAVE_INTERVAL_MS);

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ProjectOpenError {
    Recovery {
        code: &'static str,
        #[serde(rename = "projectId")]
        project_id: Uuid,
        path: PathBuf,
    },
    Recent(RecentProjectOpenError),
    Message(String),
}

impl From<String> for ProjectOpenError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}
impl From<&str> for ProjectOpenError {
    fn from(message: &str) -> Self {
        Self::Message(message.into())
    }
}
impl From<ProjectOpenError> for String {
    fn from(error: ProjectOpenError) -> Self {
        match error {
            ProjectOpenError::Message(message) => message,
            ProjectOpenError::Recent(error) => error.message,
            ProjectOpenError::Recovery { .. } => {
                "This project has unsaved changes from an earlier session.".into()
            }
        }
    }
}

type OpenResult<T> = Result<T, ProjectOpenError>;

fn lowest_unused_name(base: &str, names: impl IntoIterator<Item = String>) -> String {
    let used: BTreeSet<String> = names.into_iter().collect();
    let mut name = base.to_string();
    let mut number = 2;
    while used.contains(&name) {
        name = format!("{base} {number}");
        number += 1;
    }
    name
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionPointer {
    project_path: PathBuf,
    #[serde(default)]
    untitled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy: Option<LegacyRecovery>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyRecovery {
    base_manifest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    discarded: Option<(u64, i64)>,
}

struct LegacyWork {
    recovery: LegacyRecovery,
    path: PathBuf,
    file: Option<ProjectDatabase>,
}

impl LegacyWork {
    fn prepare(&mut self, origin: &ProjectDatabase) -> NativeResult<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let saved = origin.load().map_err(message)?;
        if saved.source_manifest.as_ref() != Some(&self.recovery.base_manifest) {
            return Err("This project's saved version changed. Reopen it before editing.".into());
        }
        let file = if self.path.exists() {
            let file = ProjectDatabase::open(&self.path).map_err(message)?;
            if file.load().map_err(message)?.project != saved.project {
                return Err("The recovered edits belong to a different saved version. The original remains on disk.".into());
            }
            file
        } else {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent).map_err(message)?;
            }
            ProjectDatabase::create(
                &self.path,
                &saved.project,
                desegnos_storage::project_db::now_millis(),
            )
            .map_err(message)?
        };
        self.file = Some(file);
        Ok(())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryInfo {
    project_id: Uuid,
    name: String,
    revision: u64,
    saved_path: Option<String>,
    edited_at_ms: u64,
}

struct RecoveryCandidate {
    info: RecoveryInfo,
    modified: SystemTime,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceView {
    can_generate_from_brief: bool,
    #[serde(serialize_with = "crate::native_rpc::serialize_workspace_project")]
    project: Option<Project>,
    path: Option<String>,
    dirty: bool,
    untitled: bool,
    can_undo: bool,
    can_redo: bool,
    history: Option<HistoryView>,
    recovery: Option<RecoveryInfo>,
    recoveries: Vec<RecoveryInfo>,
    recovery_error: Option<String>,
    open_projects: Vec<OpenProjectSummary>,
    any_dirty: bool,
    pointer_states: Vec<desegnos_core::PointerStateView>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum GeometryEditView {
    Compact {
        #[serde(rename = "geometryDelta")]
        delta: GeometryDelta,
        metadata: WorkspaceView,
    },
    Full(WorkspaceView),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameProjectView {
    project_id: Uuid,
    name: String,
    previous_revision: u64,
    revision: u64,
    dirty: bool,
    can_undo: bool,
    can_redo: bool,
    history: Option<HistoryView>,
    open_projects: Vec<OpenProjectSummary>,
    any_dirty: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryView {
    session_id: Uuid,
    start: usize,
    position: usize,
    end: usize,
    version: u64,
    entries: Vec<desegnos_core::HistoryEntry>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SaveProjectOutcome {
    Saved { workspace: Box<WorkspaceView> },
    Cancelled,
    Conflict { conflict: SaveConflict },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConflict {
    token: Uuid,
    kind: crate::project_history::SaveFailureKind,
    path: String,
    file_name: String,
    message: String,
    default_choice: &'static str,
    can_replace: bool,
    details: SaveConflictDetails,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveConflictDetails {
    expected: Option<crate::project_history::FileStamp>,
    actual: Option<crate::project_history::FileStamp>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaveConflictChoice {
    Copy,
    Replace,
    Cancel,
}

#[derive(Clone)]
enum SaveDestination {
    Current,
    New(PathBuf),
    Existing(PathBuf),
}

struct PendingSaveConflict {
    token: Uuid,
    project_id: Uuid,
    revision: u64,
    destination: SaveDestination,
    actual: Option<FileStamp>,
    can_replace: bool,
    save_as: bool,
    labels: Vec<String>,
    label: Option<String>,
}

pub struct Workspace {
    pub(crate) switch_guard: crate::ai_job::SwitchGuard,
    directory: PathBuf,
    system_project_location: PathBuf,
    active: Option<OpenProject>,
    recoveries: Vec<RecoveryCandidate>,
    recovery_error: Option<String>,
    autosave_error: Option<String>,
    recent_error: Option<String>,
    parked: Vec<OpenProject>,
    order: Vec<Uuid>,
}

struct AutosaveMark {
    at: Instant,
    revision: u64,
    data_version: i64,
    total_changes: u64,
}

struct OpenProject {
    session: Session,
    last_autosave: Option<AutosaveMark>,
    pending_checkpoint: Option<i64>,
    checkpoints: Option<CheckpointQueue>,
    prepared: Option<RequirementsSnapshot>,
    pending_save: Option<PendingSaveConflict>,
    file: Option<ProjectDatabase>,
    legacy: Option<LegacyWork>,
    stamp: Option<FileStamp>,
    ownership: Option<File>,
    saved_revision: Option<u64>,
    untitled: bool,
}

impl OpenProject {
    fn dirty(&self) -> bool {
        self.untitled || Some(self.session.project().revision) != self.saved_revision
    }

    fn invalidate_pending_save(&mut self) {
        self.pending_save = None;
    }

    fn mark_checkpoint(&mut self, before: u64, now: i64) {
        if !self.untitled
            && self.file.is_some()
            && self.session.project().revision != before
            && self.session.checkpoint_label().is_some()
        {
            self.pending_checkpoint = Some(now);
        }
    }

    fn prepare_edit(&mut self) -> NativeResult<()> {
        if self.untitled {
            return Ok(());
        }
        self.prepare_legacy_work()?;
        if self.checkpoints.is_none()
            && let Some(file) = self.recovery_file()
        {
            let id = self.session.project().id;
            self.checkpoints = Some(
                CheckpointQueue::start(file, move |status| {
                    if !cfg!(test) {
                        crate::native_rpc::notify_project_checkpoint(id, status.error.as_deref());
                    }
                })
                .map_err(message)?,
            );
        }
        self.retry_pending_checkpoint()?;
        if let Some(checkpoints) = &self.checkpoints {
            checkpoints
                .wait_for_room(self.session.project())
                .map_err(message)?;
        }
        Ok(())
    }

    fn prepare_legacy_work(&mut self) -> NativeResult<()> {
        if let Some(legacy) = &mut self.legacy {
            legacy.prepare(self.file.as_ref().ok_or("The project file is missing.")?)?;
        }
        Ok(())
    }

    fn recovery_file(&self) -> Option<&ProjectDatabase> {
        match &self.legacy {
            Some(legacy) => legacy.file.as_ref(),
            None => self.file.as_ref(),
        }
    }

    fn retry_pending_checkpoint(&mut self) -> NativeResult<()> {
        let Some(now) = self.pending_checkpoint else {
            return Ok(());
        };
        let queue = self
            .checkpoints
            .as_ref()
            .ok_or("The project history writer stopped.")?;
        let recovery_stamp;
        let stamp = if let Some(legacy) = &self.legacy {
            recovery_stamp = legacy
                .file
                .as_ref()
                .ok_or("The project history writer stopped.")?
                .stamp()
                .map_err(message)?;
            &recovery_stamp
        } else {
            self.stamp
                .as_ref()
                .ok_or("Save the project before checking in an edit.")?
        };
        let label = self
            .session
            .checkpoint_label()
            .ok_or("This edit cannot be checkpointed.")?;
        queue
            .enqueue(self.session.project(), stamp, label, now)
            .map_err(message)?;
        self.pending_checkpoint = None;
        Ok(())
    }

    fn flush_checkpoints(&mut self) -> NativeResult<()> {
        self.retry_pending_checkpoint()?;
        if let Some(checkpoints) = &self.checkpoints {
            checkpoints.flush().map_err(message)?;
        }
        Ok(())
    }

    fn open_private_history(&mut self) -> NativeResult<()> {
        // A restored project can be explicitly saved without editing again.
        // Do not create an empty upgrade sidecar merely to save it.
        if let Some(legacy) = &mut self.legacy
            && legacy.file.is_none()
            && legacy.path.exists()
        {
            legacy.file = Some(ProjectDatabase::open(&legacy.path).map_err(message)?);
        }
        Ok(())
    }

    fn private_history(&self) -> Option<&ProjectDatabase> {
        if self.untitled || self.legacy.is_some() {
            return self.recovery_file();
        }
        None
    }

    fn commit_ai<T>(
        &mut self,
        edit: impl FnOnce(
            &mut Session,
            &dyn Fn(&Project, &str) -> desegnos_core::Result<()>,
        ) -> desegnos_core::Result<T>,
    ) -> NativeResult<T> {
        self.prepare_legacy_work()?;
        // Earlier manual edits must be ordered before this one named request.
        self.flush_checkpoints()?;
        let (file, stamp) = if let Some(legacy) = &self.legacy {
            let file = legacy.file.as_ref().ok_or("The recovery file is missing.")?;
            (file, file.stamp().map_err(message)?)
        } else {
            // An untitled project has a private project DB too.
            let file = self.file.as_ref().ok_or("The project file is missing.")?;
            let stamp = self.stamp.clone().ok_or("The saved version is missing.")?;
            (file, stamp)
        };
        let now = desegnos_storage::project_db::now_millis();
        edit(&mut self.session, &|candidate, label| {
            file.checkpoint(candidate, &stamp, label, now)
        })
        .map_err(message)
    }

    fn discard_checkpoints(&mut self) {
        if let Some(queue) = self.checkpoints.take() {
            queue.discard();
        }
        self.pending_checkpoint = None;
    }

    fn discard_recovery(&mut self) -> NativeResult<()> {
        self.discard_checkpoints();
        if let Some(legacy) = &mut self.legacy {
            // The legacy file can contain recovery saved by a previous version.
            // Record the dismissal privately until Save can replace its head.
            if let Some(file) = &self.file
                && let Some(work) = file.autosave_work().map_err(message)?
            {
                legacy.recovery.discarded = Some((work.project.revision, work.created_at));
            }
            legacy.file = None;
            remove_project_files(&legacy.path).map_err(message)?;
        } else if let Some(file) = &self.file {
            file.discard_autosave().map_err(message)?;
        }
        self.last_autosave = None;
        Ok(())
    }
}

fn inline_edit_scope(open: &OpenProject) -> NativeResult<(Uuid, Option<String>)> {
    let branch = open.file.as_ref().map(ProjectDatabase::branch).transpose().map_err(message)?;
    Ok((open.session.history().session_id, branch))
}

fn autosave_open(open: &mut OpenProject, now: i64) -> NativeResult<()> {
    open.prepare_legacy_work()?;
    open.retry_pending_checkpoint()?;
    let file = match &open.legacy {
        Some(legacy) => legacy.file.as_ref(),
        None => open.file.as_ref(),
    };
    let Some(file) = file else {
        return Ok(());
    };
    let revision = open.session.project().revision;
    if let Some(queue) = &open.checkpoints {
        let status = queue.status();
        if let Some(error) = status.error {
            return Err(error);
        }
        if status.pending || status.persisted_revision == Some(revision) {
            return Ok(());
        }
    }
    let before = file.change_token().ok();
    if let Some((data_version, total_changes)) = before
        && let Some(mark) = open.last_autosave.as_mut()
        && mark.revision == revision
        && mark.data_version == data_version
        && mark.total_changes == total_changes
    {
        mark.at = Instant::now();
        return Ok(());
    }
    file.autosave(open.session.project(), now).map_err(message)?;
    let Some((data_version, _)) = before else {
        open.last_autosave = None;
        return Ok(());
    };
    let Ok((_, total_changes)) = file.change_token() else {
        open.last_autosave = None;
        return Ok(());
    };
    open.last_autosave = Some(AutosaveMark {
        at: Instant::now(),
        revision,
        data_version,
        total_changes,
    });
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenProjectSummary {
    id: Uuid,
    name: String,
    dirty: bool,
    active: bool,
    pages: Vec<OpenPageSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenPageSummary {
    id: Uuid,
    name: String,
}

impl Workspace {
    fn session(&self) -> Option<&Session> {
        self.active.as_ref().map(|open| &open.session)
    }
    fn session_mut(&mut self) -> Option<&mut Session> {
        self.active.as_mut().map(|open| &mut open.session)
    }
    fn with_session<T>(
        &mut self,
        change: impl FnOnce(&mut Session) -> desegnos_core::Result<T>,
    ) -> NativeResult<T> {
        let open = self
            .active
            .as_mut()
            .ok_or("Create or open a project first.")?;
        open.prepare_edit()?;
        let before = open.session.project().revision;
        let result = change(&mut open.session).map_err(message)?;
        let now = desegnos_storage::project_db::now_millis();
        open.mark_checkpoint(before, now);
        self.autosave_if_due();
        Ok(result)
    }
    fn file(&self) -> Option<&ProjectDatabase> {
        self.active.as_ref().and_then(|open| open.file.as_ref())
    }
    fn is_untitled(&self) -> bool {
        self.active.as_ref().is_some_and(|open| open.untitled)
    }

    pub(super) fn directory(&self) -> &std::path::Path {
        &self.directory
    }
    pub(super) fn system_project_location(&self) -> &std::path::Path {
        &self.system_project_location
    }
    fn project_location(&self) -> NativeResult<PathBuf> {
        crate::project_location::read(&self.directory, &self.system_project_location)
    }
    pub(super) fn project(&self) -> NativeResult<&Project> {
        self.session()
            .map(Session::project)
            .ok_or_else(|| "Create or open a project first.".into())
    }

    pub(super) fn head_version(&mut self) -> NativeResult<i64> {
        self.file()
            .ok_or("Save this project before exporting it.")?
            .head_version()
            .map_err(message)
    }

    pub(super) fn record_behaviours(
        &mut self,
        record: desegnos_core::ExportRecord,
    ) -> NativeResult<()> {
        self.with_session(|session| session.record_behaviours(record))
    }

    pub(super) fn record_export(
        &mut self,
        record: desegnos_core::ExportRecord,
    ) -> NativeResult<()> {
        let open = self
            .active
            .as_mut()
            .ok_or("Create or open a project first.")?;
        open.flush_checkpoints()?;
        let project = open.session.project();
        let file = open
            .file
            .as_ref()
            .ok_or("Save this project before exporting it.")?;
        if record.project_id != project.id
            || file.project_id().map_err(message)? != record.project_id
        {
            return Err("This export belongs to a different project.".into());
        }
        if record.version != file.head_version().map_err(message)? {
            return Err(
                "The project was saved after this export was prepared. Export it again.".into(),
            );
        }
        let clean = !open.dirty();
        if open.legacy.is_none() {
            file.record_export(&record).map_err(message)?;
        }
        open.session.record_export(record).map_err(message)?;
        if clean && open.legacy.is_none() {
            open.saved_revision = Some(open.session.project().revision);
        }
        Ok(())
    }

    pub(super) fn import_website(
        &mut self,
        imported: desegnos_core::ImportedWebsite,
        pictures: BTreeMap<Uuid, String>,
    ) -> NativeResult<WorkspaceView> {
        self.with_session(|session| {
            let revision = session.project().revision;
            session.execute(
                revision,
                Command::ImportWebsite {
                    pages: imported.pages,
                    reference: imported.reference,
                    pointers: imported.pointers,
                    pictures,
                },
            )
        })?;
        Ok(self.view())
    }

    pub(super) fn rewrite_pointer_comment(
        &mut self,
        pointer_id: Uuid,
        comment: &str,
        fingerprint: &str,
    ) -> NativeResult<()> {
        let wiring = desegnos_core::PointerWiring {
            fingerprint: fingerprint.to_owned(),
            generated_comment: comment.to_owned(),
        };
        self.with_session(|session| {
            let revision = session.project().revision;
            session.execute(
                revision,
                Command::SetPointerWiring {
                    pointer_id,
                    wiring: Some(wiring),
                    comment: Some(comment.to_owned()),
                },
            )
        })
    }

    pub(super) fn record_generated(
        &mut self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        attempt_ordinal: usize,
    ) -> NativeResult<()> {
        self.with_session(|session| session.record_generation(snapshot, candidate, attempt_ordinal))
    }

    pub(super) fn apply_generated(
        &mut self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        accepted_decision_indices: &[usize],
        generated_pictures: &std::collections::BTreeMap<String, String>,
    ) -> NativeResult<()> {
        let open = self
            .active
            .as_mut()
            .ok_or("Create or open a project first.")?;
        open.commit_ai(|session, checkpoint| {
            session.apply_generation_with_checkpoint(
                snapshot,
                candidate,
                accepted_decision_indices,
                generated_pictures,
                checkpoint,
            )
        })
    }

    pub(super) fn inline_edit_scope(&self) -> NativeResult<(Uuid, Option<String>)> {
        let open = self.active.as_ref().ok_or("Create or open a project first.")?;
        inline_edit_scope(open)
    }

    pub(super) fn commit_inline_edit(
        &mut self,
        original: &Project,
        proposed: &Project,
        scope: &(Uuid, Option<String>),
        target: Option<&crate::inline_edit::target::EditTarget>,
    ) -> NativeResult<crate::inline_edit::merge::Outcome> {
        use crate::inline_edit::merge::{self, Outcome};

        let open = self.active.iter_mut().chain(self.parked.iter_mut())
            .find(|open| open.session.project().id == original.id)
            .ok_or("The project was closed before the request finished.")?;
        if &inline_edit_scope(open)? != scope {
            return Err("The project version changed before the request finished. The draft is available to retry.".into());
        }
        let current = open.session.project();
        let (next, conflicts) = match target {
            Some(target) => merge::merge_for_target(original, current, proposed, target),
            None => merge::merge(original, current, proposed),
        }.map_err(message)?;
        let revision = if &next != current {
            let before = current.revision;
            open.commit_ai(|session, checkpoint| {
                session.commit_external_edit_with_checkpoint(
                    before,
                    next,
                    "AI inline edit",
                    checkpoint,
                )
            })?;
            Some(open.session.project().revision)
        } else {
            None
        };
        Ok(Outcome { revision, conflicts })
    }

    pub fn initialize(
        app: &AppHandle,
        directory: PathBuf,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut workspace = Self::from_directory(directory)?;
        if let Ok(documents) = app.path().document_dir() {
            workspace.system_project_location =
                crate::project_location::default_from_documents(&documents);
        }
        Ok(workspace)
    }

    fn from_directory(directory: PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
        fs::create_dir_all(&directory)?;
        let mut state = Self {
            system_project_location: directory.join("Projects"),
            directory,
            switch_guard: crate::ai_job::SwitchGuard::default(),
            active: None,
            recoveries: vec![],
            recovery_error: None,
            autosave_error: None,
            recent_error: None,
            parked: vec![],
            order: vec![],
        };
        state.refresh_recoveries();
        Ok(state)
    }

    fn pointer_path(&self, project_id: Uuid) -> PathBuf {
        self.directory.join(format!("{project_id}.recovery.json"))
    }

    fn acquire_ownership(&self, project_id: Uuid) -> NativeResult<Option<File>> {
        let path = self.directory.join(format!("{project_id}.session.lock"));
        let file = open_lock_file(&path).map_err(message)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(message(error)),
        }
    }

    fn read_pointer(&self, project_id: Uuid) -> NativeResult<SessionPointer> {
        read_json(
            &self.pointer_path(project_id),
            SMALL_RECORD_BYTES,
            "session record",
        )
    }

    fn write_pointer(&self, project_id: Uuid, path: &Path, untitled: bool) -> NativeResult<()> {
        self.write_pointer_with_legacy(project_id, path, untitled, None)
    }

    fn write_pointer_with_legacy(
        &self,
        project_id: Uuid,
        path: &Path,
        untitled: bool,
        legacy: Option<LegacyRecovery>,
    ) -> NativeResult<()> {
        let pointer = SessionPointer {
            project_path: path.to_owned(),
            untitled,
            legacy,
        };
        write_text(
            &self.pointer_path(project_id),
            &serde_json::to_string(&pointer).map_err(message)?,
        )
        .map_err(message)
    }

    fn legacy_work_path(&self, project_id: Uuid) -> PathBuf {
        self.directory
            .join("pending-layout-upgrades")
            .join(format!("{project_id}.desegnos"))
    }

    fn legacy_recovery_work(&self, project_id: Uuid) -> NativeResult<Option<AutosaveProject>> {
        let path = self.legacy_work_path(project_id);
        if !path.exists() {
            return Ok(None);
        }
        desegnos_storage::read_autosave(&path).map_err(message)
    }

    fn untitled_path(&self, project_id: Uuid) -> PathBuf {
        self.directory
            .join("untitled")
            .join(format!("{project_id}.desegnos"))
    }

    fn remove_untitled_database(&self, project_id: Uuid) {
        if let Err(error) = remove_project_files(&self.untitled_path(project_id)) {
            eprintln!("Could not remove the untitled recovery database: {error}");
        }
    }

    fn remove_pointer(&self, project_id: Uuid) {
        let _ = fs::remove_file(self.pointer_path(project_id));
    }

    fn read_recovery(
        &self,
        project_id: Uuid,
    ) -> NativeResult<Option<(AutosaveProject, PathBuf, bool)>> {
        let pointer = self.read_pointer(project_id)?;
        if pointer.legacy.is_some()
            && let Some(work) = self.legacy_recovery_work(project_id)?
        {
            if work.project.id != project_id {
                return Err(
                    "The recovered edits belong to another project. The originals remain on disk."
                        .into(),
                );
            }
            return Ok(Some((work, pointer.project_path, false)));
        }
        if !pointer.project_path.exists() {
            self.remove_pointer(project_id);
            return Ok(None);
        }
        let Some(work) = desegnos_storage::read_autosave(&pointer.project_path).map_err(message)?
        else {
            return Ok(None);
        };
        if pointer.legacy.as_ref().and_then(|legacy| legacy.discarded)
            == Some((work.project.revision, work.created_at))
        {
            return Ok(None);
        }
        if work.project.id != project_id {
            return Err(
                "The session record and project identity disagree. The originals remain on disk."
                    .into(),
            );
        }
        Ok(Some((work, pointer.project_path, pointer.untitled)))
    }

    fn refresh_recoveries(&mut self) {
        let mut candidates = vec![];
        let mut errors = vec![];
        let entries = match fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) => {
                self.recovery_error = Some(message(error));
                return;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    errors.push(message(error));
                    continue;
                }
            };
            let name = entry.file_name();
            let Some(stem) = name
                .to_str()
                .and_then(|name| name.strip_suffix(".recovery.json"))
            else {
                continue;
            };
            let Ok(project_id) = Uuid::parse_str(stem) else {
                continue;
            };
            if stem != project_id.to_string() {
                continue;
            }
            let ownership = match self.acquire_ownership(project_id) {
                Ok(Some(ownership)) => ownership,
                Ok(None) => continue,
                Err(error) => {
                    errors.push(format!("{project_id}: {error}"));
                    continue;
                }
            };
            match self.read_recovery(project_id) {
                Ok(Some((work, path, untitled))) => {
                    let modified = fs::metadata(&path)
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    candidates.push(RecoveryCandidate {
                        info: RecoveryInfo {
                            project_id,
                            name: work.project.name,
                            revision: work.project.revision,
                            saved_path: (!untitled).then(|| path.to_string_lossy().into_owned()),
                            edited_at_ms: work.created_at.max(0).try_into().unwrap_or(u64::MAX),
                        },
                        modified,
                    });
                }
                Ok(None) => {
                    if self
                        .read_pointer(project_id)
                        .is_ok_and(|pointer| pointer.untitled)
                    {
                        self.remove_pointer(project_id);
                        self.remove_untitled_database(project_id);
                    }
                }
                Err(error) => errors.push(format!("{project_id}: {error}")),
            }
            drop(ownership);
        }
        candidates.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.info.project_id.cmp(&b.info.project_id))
        });
        self.recoveries = candidates;
        self.recovery_error = if errors.is_empty() {
            None
        } else {
            Some(errors.join("\n"))
        };
    }

    pub(super) fn view(&self) -> WorkspaceView {
        self.view_with_project(self.session().map(|s| s.project().clone()))
    }

    fn view_with_project(&self, project: Option<Project>) -> WorkspaceView {
        WorkspaceView {
            can_generate_from_brief: self.session().is_some_and(|session| {
                let project = session.project();
                !project.brief.purpose.trim().is_empty()
                    && project
                        .pages
                        .first()
                        .is_some_and(|page| page.sizes.iter().all(|size| size.elements.is_empty()))
                    && !project
                        .requests
                        .iter()
                        .any(|request| request.is_described())
            }),
            pointer_states: self
                .session()
                .map(|session| session.project().pointer_states())
                .unwrap_or_default(),
            project,
            path: (!self.is_untitled())
                .then_some(self.file())
                .flatten()
                .map(|f| f.path().to_string_lossy().into_owned()),
            dirty: self.active_dirty(),
            untitled: self.is_untitled(),
            can_undo: self.session().is_some_and(Session::can_undo),
            can_redo: self.session().is_some_and(Session::can_redo),
            history: self.history_view(),
            recovery: self
                .recoveries
                .first()
                .map(|candidate| candidate.info.clone()),
            recoveries: self
                .recoveries
                .iter()
                .map(|candidate| candidate.info.clone())
                .collect(),
            recovery_error: self
                .autosave_error
                .clone()
                .or_else(|| self.recovery_error.clone()),
            open_projects: self.open_projects(),
            any_dirty: self.parked.iter().any(OpenProject::dirty) || self.active_dirty(),
        }
    }

    fn history_view(&self) -> Option<HistoryView> {
        self.session().map(|session| {
            let history = session.history();
            HistoryView {
                session_id: history.session_id,
                start: history.start,
                position: history.position,
                end: history.end,
                version: history.version,
                entries: session.history_entries().to_vec(),
            }
        })
    }

    fn rename_view(&self, previous_revision: u64) -> RenameProjectView {
        let session = self.session().expect("an active project");
        let project = session.project();
        RenameProjectView {
            project_id: project.id,
            name: project.name.clone(),
            previous_revision,
            revision: project.revision,
            dirty: self.active_dirty(),
            can_undo: session.can_undo(),
            can_redo: session.can_redo(),
            history: self.history_view(),
            open_projects: self.open_projects(),
            any_dirty: self.parked.iter().any(OpenProject::dirty) || self.active_dirty(),
        }
    }

    fn check_replace(&self, discard: bool) -> NativeResult<()> {
        if self.view().dirty && !discard {
            return Err(
                "Save your current project or explicitly discard its unsaved changes first.".into(),
            );
        }
        Ok(())
    }

    fn active_dirty(&self) -> bool {
        self.active.as_ref().is_some_and(OpenProject::dirty)
    }

    fn invalidate_pending_save(&mut self) {
        if let Some(open) = self.active.as_mut() {
            open.invalidate_pending_save();
        }
    }

    fn set_aside_recovery(&mut self) -> NativeResult<()> {
        let Some(id) = self.session().map(|session| session.project().id) else {
            return Ok(());
        };
        let open = self.active.as_mut().expect("active project");
        open.discard_recovery()?;
        if let Some(legacy) = &open.legacy
            && let Some(file) = &open.file
        {
            let (path, recovery) = (file.path().to_path_buf(), legacy.recovery.clone());
            self.write_pointer_with_legacy(id, &path, false, Some(recovery))?;
        } else {
            self.remove_pointer(id);
        }
        Ok(())
    }

    fn close(&mut self) {
        let position = self.session().and_then(|session| {
            let id = session.project().id;
            self.order.iter().position(|other| *other == id)
        });
        let untitled = if self.is_untitled() {
            self.session().map(|session| session.project().id)
        } else {
            None
        };
        if let Some(session) = self.session() {
            let id = session.project().id;
            self.order.retain(|other| *other != id);
        }
        self.active = None;
        if let Some(id) = untitled {
            self.remove_untitled_database(id);
            self.remove_pointer(id);
        }
        let next = position
            .and_then(|index| {
                self.order
                    .get(index)
                    .or_else(|| index.checked_sub(1).and_then(|last| self.order.get(last)))
            })
            .copied();
        if let Some(index) = next.and_then(|id| {
            self.parked
                .iter()
                .position(|open| open.session.project().id == id)
        }) {
            let project = self.parked.remove(index);
            self.unpark(project);
        }
        self.refresh_recoveries();
    }

    fn close_tab(&mut self, project_id: Option<Uuid>, discard: bool) -> NativeResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        let Some(target) = project_id.or_else(|| self.session().map(|s| s.project().id)) else {
            return Ok(());
        };
        if self
            .session()
            .is_some_and(|session| session.project().id == target)
        {
            if self.active_dirty() {
                self.check_replace(discard)?;
                self.set_aside_recovery()?;
            }
            self.close();
            return Ok(());
        }
        let index = self
            .parked
            .iter()
            .position(|open| open.session.project().id == target)
            .ok_or("That project is no longer open.")?;
        let mut project = self.parked.remove(index);
        if project.dirty() {
            if !discard {
                self.parked.insert(index, project);
                return Err(
                    "Save this project or explicitly discard its unsaved changes first.".into(),
                );
            }
            if let Err(error) = project.discard_recovery() {
                self.parked.insert(index, project);
                return Err(error);
            }
            if let Some(legacy) = &project.legacy
                && let Some(file) = &project.file
            {
                if let Err(error) = self.write_pointer_with_legacy(
                    target,
                    file.path(),
                    false,
                    Some(legacy.recovery.clone()),
                ) {
                    self.parked.insert(index, project);
                    return Err(error);
                }
            } else {
                self.remove_pointer(target);
            }
        }
        let untitled = project.untitled;
        drop(project);
        if untitled {
            self.remove_untitled_database(target);
        }
        self.order.retain(|other| *other != target);
        self.refresh_recoveries();
        Ok(())
    }

    fn open_projects(&self) -> Vec<OpenProjectSummary> {
        let summary = |project: &Project, dirty: bool, active: bool| OpenProjectSummary {
            id: project.id,
            name: project.name.clone(),
            dirty,
            active,
            pages: project
                .pages
                .iter()
                .map(|page| OpenPageSummary {
                    id: page.id,
                    name: page.name.clone(),
                })
                .collect(),
        };
        self.order
            .iter()
            .filter_map(|id| {
                if let Some(session) = self.session().filter(|s| s.project().id == *id) {
                    let dirty = self.active_dirty();
                    return Some(summary(session.project(), dirty, true));
                }
                self.parked
                    .iter()
                    .find(|open| open.session.project().id == *id)
                    .map(|open| summary(open.session.project(), open.dirty(), false))
            })
            .collect()
    }

    fn park_active(&mut self) -> NativeResult<()> {
        if let Some(open) = &mut self.active {
            open.flush_checkpoints()?;
            self.autosave_if_due();
        }
        if let Some(mut project) = self.active.take() {
            project.checkpoints = None;
            project.prepared = None;
            project.invalidate_pending_save();
            project.last_autosave = None;
            self.parked.push(project);
        }
        Ok(())
    }

    fn unpark(&mut self, project: OpenProject) {
        self.active = Some(project);
    }

    fn switch_to(&mut self, project_id: Uuid) -> NativeResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        if self.session().is_some_and(|s| s.project().id == project_id) {
            return Ok(());
        }
        let index = self
            .parked
            .iter()
            .position(|open| open.session.project().id == project_id)
            .ok_or("That project is no longer open.")?;
        self.park_active()?;
        let project = self.parked.remove(index);
        self.unpark(project);
        Ok(())
    }

    fn open_tab<T, E: From<String>>(
        &mut self,
        open: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        self.switch_guard.ensure_switch_allowed()?;
        let previous = self.session().map(|s| s.project().id);
        self.park_active()?;
        match open(self) {
            Ok(value) => Ok(value),
            Err(error) => {
                if self.session().is_none()
                    && let Some(id) = previous
                    && let Some(index) = self
                        .parked
                        .iter()
                        .position(|open| open.session.project().id == id)
                {
                    let project = self.parked.remove(index);
                    self.unpark(project);
                }
                Err(error)
            }
        }
    }

    fn open_document(
        &mut self,
        file: Option<ProjectDatabase>,
        loaded: LoadedProject,
        discard_recovery: bool,
    ) -> OpenResult<()> {
        let revision = loaded.project.revision;
        self.start_with_recovery(
            loaded.project,
            file,
            Some(revision),
            discard_recovery,
            false,
            loaded.source_manifest,
        )?;
        self.remember_recent(false);
        Ok(())
    }

    fn open_file_tab(&mut self, path: &std::path::Path, discard_recovery: bool) -> OpenResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        if path.is_dir()
            && let Some(file_path) = desegnos_storage::project_in_folder(path).map_err(message)?
        {
            return self.open_file_tab(&file_path, discard_recovery);
        }
        let active = self.file().is_some_and(|file| {
            file.path() == path || path.canonicalize().ok().as_deref() == Some(file.path())
        });
        match (active, self.view().dirty) {
            (true, false) => self.open_path(path, discard_recovery),
            (true, true) => Ok(()),
            (false, _) => self.open_tab(|state| state.open_path(path, discard_recovery)),
        }
    }

    fn open_path(&mut self, path: &std::path::Path, discard_recovery: bool) -> OpenResult<()> {
        let canonical = path.canonicalize().ok();
        if let Some(index) = self.parked.iter().position(|open| {
            open.file.as_ref().is_some_and(|file| {
                file.path() == path || canonical.as_deref() == Some(file.path())
            })
        }) {
            self.park_active()?;
            let project = self.parked.remove(index);
            self.unpark(project);
            return Ok(());
        }
        let (file, loaded) = if let Some(current) = self.file().filter(|file| {
            file.path() == path || path.canonicalize().ok().as_deref() == Some(file.path())
        }) {
            (None, current.load().map_err(message)?)
        } else {
            let file = ProjectDatabase::open(path).map_err(message)?;
            let loaded = file.load().map_err(message)?;
            (Some(file), loaded)
        };
        self.open_document(file, loaded, discard_recovery)
    }

    fn remember_recent(&mut self, saved: bool) {
        if let (Some(file), Some(session)) = (self.file(), self.session()) {
            let result = if saved {
                crate::recent::remember_saved(
                    &self.directory,
                    file.path(),
                    &session.project().name,
                )
            } else {
                crate::recent::remember(&self.directory, file.path(), &session.project().name)
            };
            self.recent_error = result.err();
        }
    }

    fn start_with_recovery(
        &mut self,
        project: Project,
        file: Option<ProjectDatabase>,
        saved_revision: Option<u64>,
        discard_recovery: bool,
        untitled: bool,
        migration: Option<String>,
    ) -> OpenResult<()> {
        if let Some(index) = self
            .parked
            .iter()
            .position(|open| open.session.project().id == project.id)
        {
            self.park_active()?;
            let open = self.parked.remove(index);
            self.unpark(open);
            return Ok(());
        }
        let same_project = self
            .session()
            .is_some_and(|session| session.project().id == project.id);
        let mut discarded = false;
        let mut legacy = migration.map(|base_manifest| LegacyRecovery {
            base_manifest,
            discarded: None,
        });
        let mut ownership = if same_project {
            if let Some(previous) = self.active.as_ref().and_then(|open| open.legacy.as_ref())
                && let Some(current) = &mut legacy
                && current.base_manifest == previous.recovery.base_manifest
            {
                current.discarded = previous.recovery.discarded;
            }
            None
        } else {
            let ownership = self
                .acquire_ownership(project.id)?
                .ok_or("This project is already active in another Desegnos window.")?;
            let checked = file
                .as_ref()
                .or_else(|| self.file().filter(|_| same_project));
            if let Some(file) = checked {
                if let Some(current) = &mut legacy {
                    let pointer = self.read_pointer(project.id).ok();
                    let sidecar = self.legacy_recovery_work(project.id)?;
                    if let Some(pointer) = pointer.as_ref()
                        && let Some(previous) = &pointer.legacy
                        && pointer.project_path == file.path()
                        && current.base_manifest == previous.base_manifest
                    {
                        current.discarded = previous.discarded;
                    } else if sidecar.is_some() {
                        return Err("A recovery exists for another saved version of this project. The original and recovery remain on disk.".into());
                    } else {
                        // The old private file was initialized but has no edits.
                        remove_project_files(&self.legacy_work_path(project.id))
                            .map_err(message)?;
                    }
                    if sidecar.is_some() {
                        if !discard_recovery {
                            return Err(ProjectOpenError::Recovery {
                                code: "pendingRecovery",
                                project_id: project.id,
                                path: file.path().to_path_buf(),
                            });
                        }
                        remove_project_files(&self.legacy_work_path(project.id))
                            .map_err(message)?;
                        discarded = true;
                    }
                } else if let Some(work) = self.legacy_recovery_work(project.id)? {
                    if work.project == project
                        && self
                            .read_pointer(project.id)
                            .is_ok_and(|pointer| pointer.project_path == file.path())
                    {
                        // A previous Save completed before it could remove the sidecar.
                        remove_project_files(&self.legacy_work_path(project.id))
                            .map_err(message)?;
                    } else {
                        return Err("A recovery exists for another saved version of this project. The original and recovery remain on disk.".into());
                    }
                }
                match file.autosave_work() {
                    Ok(Some(work))
                        if work.project != project
                            && !legacy.as_ref().is_some_and(|current| {
                                current.discarded == Some((work.project.revision, work.created_at))
                            }) =>
                    {
                        let work_mark = (work.project.revision, work.created_at);
                        if !discard_recovery {
                            return Err(ProjectOpenError::Recovery {
                                code: "pendingRecovery",
                                project_id: project.id,
                                path: file.path().to_path_buf(),
                            });
                        }
                        if let Some(current) = &mut legacy {
                            current.discarded = Some(work_mark);
                        } else {
                            file.discard_autosave().map_err(message)?;
                            self.remove_pointer(project.id);
                        }
                        discarded = true;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        return Err(format!(
                            "This project's unsaved work needs attention before it can be replaced: {error}"
                        )
                        .into());
                    }
                }
            }
            Some(ownership)
        };
        let result = self.activate(
            project,
            file,
            saved_revision,
            &mut ownership,
            untitled,
            legacy,
        );
        if discarded && result.is_err() {
            self.refresh_recoveries();
        }
        result.map_err(Into::into)
    }

    fn activate(
        &mut self,
        project: Project,
        file: Option<ProjectDatabase>,
        saved_revision: Option<u64>,
        ownership: &mut Option<File>,
        untitled: bool,
        legacy: Option<LegacyRecovery>,
    ) -> NativeResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        let session = Session::new(project).map_err(message)?;
        let id = session.project().id;
        let stamp = match file.as_ref() {
            Some(file) => Some(file.stamp().map_err(message)?),
            None => None,
        };
        if let Some(file) = file.as_ref().or_else(|| self.file()) {
            self.write_pointer_with_legacy(id, file.path(), untitled, legacy.clone())?;
        }
        if !self.order.contains(&id) {
            self.order.push(id);
        }
        let previous = self.active.take();
        let (previous_file, previous_stamp, previous_ownership) = previous
            .map(|open| (open.file, open.stamp, open.ownership))
            .unwrap_or_default();
        let has_file = file.is_some();
        self.active = Some(OpenProject {
            session,
            file: file.or(previous_file),
            legacy: legacy.map(|recovery| LegacyWork {
                recovery,
                path: self.legacy_work_path(id),
                file: None,
            }),
            stamp: if has_file { stamp } else { previous_stamp },
            ownership: ownership.take().or(previous_ownership),
            saved_revision,
            untitled,
            last_autosave: None,
            pending_checkpoint: None,
            checkpoints: None,
            prepared: None,
            pending_save: None,
        });
        self.autosave_error = None;
        self.refresh_recoveries();
        Ok(())
    }

    fn check_snapshot(&self, project: &Project) -> NativeResult<()> {
        let current = self.session().ok_or("The project was closed.")?.project();
        if current.id != project.id || current.revision != project.revision {
            return Err("The project changed while the file dialog was open. Save again from the current project.".into());
        }
        Ok(())
    }

    fn autosave_if_due(&mut self) {
        let Some(open) = self.active.as_mut() else {
            return;
        };
        if !open.dirty()
            || (open.pending_checkpoint.is_none()
                && open
                    .last_autosave
                    .as_ref()
                    .is_some_and(|mark| mark.at.elapsed() < AUTOSAVE_INTERVAL))
        {
            return;
        }
        match autosave_open(open, desegnos_storage::project_db::now_millis()) {
            Ok(()) => self.autosave_error = None,
            Err(error) => {
                self.autosave_error = Some(format!("Could not keep unsaved work: {error}"));
            }
        }
    }

    pub(super) fn flush_recovery(&mut self) {
        let now = desegnos_storage::project_db::now_millis();
        for open in self.active.iter_mut().chain(self.parked.iter_mut()) {
            if open.dirty()
                && let Err(error) = open
                    .flush_checkpoints()
                    .and_then(|()| autosave_open(open, now))
            {
                eprintln!("Could not keep unsaved work: {error}");
            }
        }
    }

    fn take_version_labels(&mut self) -> Vec<String> {
        self.session_mut()
            .map(Session::take_version_labels)
            .unwrap_or_default()
    }

    fn save_destination(&self, path: Option<PathBuf>) -> NativeResult<SaveDestination> {
        let Some(path) = path else {
            if self.is_untitled() {
                return Err("Choose a name and location for this project first.".into());
            }
            return if self.file().is_some() {
                Ok(SaveDestination::Current)
            } else {
                let project = self.project()?;
                let path = desegnos_storage::create_project_folder(
                    &self.project_location()?,
                    &project.name,
                )
                .map_err(message)?;
                Ok(SaveDestination::New(path))
            };
        };
        let path = if path.extension().is_none() {
            path.with_extension("desegnos")
        } else {
            path
        };
        let current = self.file().is_some_and(|file| {
            file.path() == path || path.canonicalize().ok().as_deref() == Some(file.path())
        });
        if current {
            Ok(SaveDestination::Current)
        } else if path.exists() {
            Ok(SaveDestination::Existing(path))
        } else {
            Ok(SaveDestination::New(path))
        }
    }

    fn destination_path(&self, destination: &SaveDestination) -> NativeResult<PathBuf> {
        match destination {
            SaveDestination::Current => self
                .file()
                .map(|file| file.path().to_path_buf())
                .ok_or_else(|| "Choose a project file first.".into()),
            SaveDestination::New(path) | SaveDestination::Existing(path) => Ok(path.clone()),
        }
    }

    fn finish_save(&mut self, project: &Project) -> NativeResult<()> {
        self.active.as_mut().expect("active project").stamp = self
            .file()
            .map(|file| file.stamp().map_err(message))
            .transpose()?;
        if let Some(file) = self.file() {
            self.write_pointer(project.id, file.path(), false)?;
        }
        let active = self.active.as_mut().expect("active project");
        if let Some(legacy) = active.legacy.take() {
            active.checkpoints = None;
            let path = legacy.path.clone();
            drop(legacy);
            if let Err(error) = remove_project_files(&path) {
                eprintln!("Could not clean up the completed layout upgrade: {error}");
            }
        }
        active.saved_revision = Some(project.revision);
        active.last_autosave = None;
        active.pending_checkpoint = None;
        self.remember_recent(true);
        Ok(())
    }

    fn write_destination(
        &mut self,
        destination: SaveDestination,
        project: &Project,
        labels: &[String],
        label: Option<&str>,
        checked: bool,
    ) -> std::result::Result<(), Box<SaveFailure>> {
        let now = desegnos_storage::project_db::now_millis();
        self.active
            .as_mut()
            .expect("active project")
            .open_private_history()
            .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
        match destination {
            SaveDestination::Current => {
                let active = self.active.as_mut().expect("active project");
                if (active.pending_checkpoint.is_some() || active.checkpoints.is_some())
                    && let Some(file) = active.file.as_ref()
                    && active.stamp.as_ref().is_some_and(|stamp| {
                        file.stamp().as_ref().is_ok_and(|actual| actual == stamp)
                    })
                {
                    active
                        .flush_checkpoints()
                        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
                }
                let file = self.file().ok_or_else(|| {
                    SaveFailure::new(SaveFailureKind::Io, "Choose a project file first.")
                })?;
                let stamp = self.active.as_ref().and_then(|open| open.stamp.clone());
                if let Some(legacy) = self.active.as_ref().and_then(|open| open.legacy.as_ref()) {
                    file.save_checked_with_private_history(
                        project,
                        stamp.as_ref(),
                        labels,
                        label,
                        now,
                        legacy.file.as_ref(),
                        Some(&legacy.recovery.base_manifest),
                    )?;
                } else {
                    file.save_checked(project, stamp.as_ref(), labels, label, now)?;
                }
            }
            SaveDestination::New(path) => {
                let active = self.active.as_mut().expect("active project");
                active
                    .flush_checkpoints()
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
                active.checkpoints = None;
                let file = if let Some(source) = active.private_history() {
                    ProjectDatabase::create_with_private_history(&path, project, now, source)
                } else {
                    ProjectDatabase::create(&path, project, now)
                }
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
                self.active.as_mut().expect("active project").file = Some(file);
            }
            SaveDestination::Existing(path) => {
                let active = self.active.as_mut().expect("active project");
                active
                    .flush_checkpoints()
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
                active.checkpoints = None;
                let file = ProjectDatabase::open(&path).map_err(|error| {
                    SaveFailure::new(SaveFailureKind::Unreadable, error.to_string())
                })?;
                if let Some(source) = active.private_history() {
                    file.save_checked_with_private_history(
                        project, None, labels, label, now, Some(source), None,
                    )?;
                } else if checked {
                    file.save_checked(project, None, labels, label, now)?;
                } else {
                    file.save(project, labels, label, now)
                        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
                }
                self.active.as_mut().expect("active project").file = Some(file);
            }
        }
        self.finish_save(project)
            .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))
    }

    fn next_untitled_name(&self, template: CanvasTemplate) -> String {
        let base = match template {
            CanvasTemplate::Blank => "Untitled canvas",
            CanvasTemplate::Website => "Untitled website",
            CanvasTemplate::AppScreen => "Untitled app",
            CanvasTemplate::SlideDeck => "Untitled deck",
            CanvasTemplate::SocialImage => "Untitled image",
        };
        let names = self
            .session()
            .map(|session| session.project().name.clone())
            .into_iter()
            .chain(
                self.parked
                    .iter()
                    .map(|project| project.session.project().name.clone()),
            );
        lowest_unused_name(base, names)
    }

    fn create_untitled(
        &mut self,
        appearance: Appearance,
        template: CanvasTemplate,
    ) -> NativeResult<()> {
        let project = Project::untitled(self.next_untitled_name(template), appearance, template)
            .map_err(message)?;
        let path = self.untitled_path(project.id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(message)?;
        }
        let file =
            ProjectDatabase::create(&path, &project, desegnos_storage::project_db::now_millis())
                .map_err(message)?;
        let revision = project.revision;
        self.open_tab(|state| {
            state
                .start_with_recovery(project, Some(file), Some(revision), false, true, None)
                .map_err(String::from)
        })
    }

    fn finish_untitled_save(&mut self, project: &Project) {
        if self.is_untitled() {
            self.active.as_mut().expect("active project").untitled = false;
            let recovery_path = self.untitled_path(project.id);
            if self.file().is_none_or(|file| file.path() != recovery_path) {
                self.remove_untitled_database(project.id);
            }
        }
    }

    fn save_untitled_checked(
        &mut self,
        project: &Project,
        path: PathBuf,
        label: Option<String>,
    ) -> NativeResult<SaveProjectOutcome> {
        self.save_snapshot_checked(project, Some(path), true, label)
    }

    fn save_snapshot(&mut self, project: &Project, path: Option<PathBuf>) -> NativeResult<()> {
        self.check_snapshot(project)?;
        self.invalidate_pending_save();
        let labels = self.take_version_labels();
        let destination = self.save_destination(path)?;
        self.write_destination(destination, project, &labels, None, false)
            .map_err(|failure| failure.message)?;
        self.finish_untitled_save(project);
        Ok(())
    }

    fn save_copy(&mut self, project: &Project, path: PathBuf) -> NativeResult<()> {
        self.check_snapshot(project)?;
        let path = if path.extension().is_none() {
            path.with_extension("desegnos")
        } else {
            path
        };
        ProjectDatabase::create(&path, project, desegnos_storage::project_db::now_millis())
            .map_err(message)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn save_conflict(
        &mut self,
        project: &Project,
        destination: SaveDestination,
        failure: SaveFailure,
        save_as: bool,
        labels: Vec<String>,
        label: Option<String>,
    ) -> NativeResult<SaveProjectOutcome> {
        if !matches!(
            failure.kind,
            SaveFailureKind::Changed
                | SaveFailureKind::DifferentProject
                | SaveFailureKind::Unreadable
        ) {
            return Err(failure.message);
        }
        let path = self.destination_path(&destination)?;
        let path = path.to_string_lossy().into_owned();
        let file_name = Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "project.desegnos".into());
        let different = failure
            .actual
            .as_ref()
            .is_some_and(|actual| actual.project_id != project.id);
        let can_replace = failure.actual.is_some() && (!different || save_as);
        let message = if different && save_as {
            format!("{file_name} is a different project. Replace it?")
        } else {
            failure.message
        };
        let token = Uuid::new_v4();
        let conflict = SaveConflict {
            token,
            kind: if different {
                SaveFailureKind::DifferentProject
            } else {
                failure.kind
            }
            .into(),
            path,
            file_name,
            message,
            default_choice: if different { "cancel" } else { "copy" },
            can_replace,
            details: SaveConflictDetails {
                expected: failure.expected.map(Into::into),
                actual: failure.actual.clone().map(Into::into),
            },
        };
        self.active.as_mut().expect("active project").pending_save = Some(PendingSaveConflict {
            token,
            project_id: project.id,
            revision: project.revision,
            destination,
            actual: failure.actual,
            can_replace,
            save_as,
            labels,
            label,
        });
        Ok(SaveProjectOutcome::Conflict { conflict })
    }

    fn save_snapshot_checked(
        &mut self,
        project: &Project,
        path: Option<PathBuf>,
        save_as: bool,
        label: Option<String>,
    ) -> NativeResult<SaveProjectOutcome> {
        self.check_snapshot(project)?;
        self.invalidate_pending_save();
        let labels = self.take_version_labels();
        let destination = self.save_destination(path)?;
        match self.write_destination(
            destination.clone(),
            project,
            &labels,
            label.as_deref(),
            true,
        ) {
            Ok(()) => {
                self.finish_untitled_save(project);
                Ok(SaveProjectOutcome::Saved {
                    workspace: Box::new(self.view()),
                })
            }
            Err(failure) => {
                self.save_conflict(project, destination, *failure, save_as, labels, label)
            }
        }
    }

    fn take_save_conflict(&mut self, token: Uuid) -> NativeResult<PendingSaveConflict> {
        let pending = self
            .active
            .as_ref()
            .and_then(|open| open.pending_save.as_ref())
            .filter(|pending| pending.token == token)
            .ok_or("This save choice expired. Save again.")?;
        let current = self.project()?;
        if current.id != pending.project_id || current.revision != pending.revision {
            return Err("The project changed while this save choice was open. Save again.".into());
        }
        self.active
            .as_mut()
            .expect("active project")
            .pending_save
            .take()
            .ok_or_else(|| "This save choice expired. Save again.".into())
    }

    fn cancel_save_conflict(&mut self, token: Uuid) -> NativeResult<()> {
        if self
            .active
            .as_ref()
            .and_then(|open| open.pending_save.as_ref())
            .is_none_or(|pending| pending.token != token)
        {
            return Err("This save choice expired. Save again.".into());
        }
        self.invalidate_pending_save();
        Ok(())
    }

    fn replace_save_conflict(&mut self, token: Uuid) -> NativeResult<SaveProjectOutcome> {
        let pending = self.take_save_conflict(token)?;
        if !pending.can_replace {
            return Err("This file cannot be replaced. Save a copy with a new name.".into());
        }
        let project = self.project()?.clone();
        let observed = pending
            .actual
            .clone()
            .ok_or("This file cannot be replaced. Save a copy with a new name.")?;
        let now = desegnos_storage::project_db::now_millis();
        let result: NativeResult<()> = (|| {
            let active = self.active.as_mut().expect("active project");
            active.open_private_history()?;
            active.flush_checkpoints()?;
            match &pending.destination {
                SaveDestination::Current => {
                    let file = active.file.as_ref().ok_or("Choose a project file first.")?;
                    file.save_replacing_with_private_history(
                        &project,
                        &observed,
                        pending.save_as,
                        &pending.labels,
                        pending.label.as_deref(),
                        now,
                        active.legacy.as_ref().and_then(|legacy| legacy.file.as_ref()),
                    )
                    .map(|_| ())
                    .map_err(|failure| failure.message)?;
                }
                SaveDestination::New(path) => {
                    active.checkpoints = None;
                    let file = if let Some(source) = active.private_history() {
                        ProjectDatabase::create_with_private_history(path, &project, now, source)
                    } else {
                        ProjectDatabase::create(path, &project, now)
                    }
                    .map_err(message)?;
                    active.file = Some(file);
                }
                SaveDestination::Existing(path) => {
                    active.checkpoints = None;
                    let file = ProjectDatabase::open(path).map_err(message)?;
                    file.save_replacing_with_private_history(
                        &project,
                        &observed,
                        true,
                        &pending.labels,
                        pending.label.as_deref(),
                        now,
                        active.private_history(),
                    )
                    .map(|_| ())
                    .map_err(|failure| failure.message)?;
                    active.file = Some(file);
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.finish_save(&project)?;
                self.finish_untitled_save(&project);
                Ok(SaveProjectOutcome::Saved {
                    workspace: Box::new(self.view()),
                })
            }
            Err(error) => {
                let failure = SaveFailure {
                    kind: SaveFailureKind::Io,
                    message: error,
                    expected: pending.actual.clone(),
                    actual: None,
                };
                self.save_conflict(
                    &project,
                    pending.destination,
                    failure,
                    pending.save_as,
                    pending.labels,
                    pending.label,
                )
            }
        }
    }

    fn dismiss_recovery(&mut self, project_id: Uuid) -> NativeResult<()> {
        if self
            .open_projects()
            .iter()
            .any(|open| open.id == project_id)
        {
            return Err("Close this project before dismissing its recovery.".into());
        }
        let _ownership = self
            .acquire_ownership(project_id)?
            .ok_or("This project is already active in another Desegnos window.")?;
        let (_, path, untitled) = self
            .read_recovery(project_id)?
            .ok_or("There are no unsaved changes to recover for this project.")?;
        let file = ProjectDatabase::open(&path).map_err(message)?;
        if let Some(base_manifest) = file.load().map_err(message)?.source_manifest {
            let discarded = file
                .autosave_work()
                .map_err(message)?
                .map(|work| (work.project.revision, work.created_at));
            remove_project_files(&self.legacy_work_path(project_id)).map_err(message)?;
            self.write_pointer_with_legacy(
                project_id,
                &path,
                false,
                Some(LegacyRecovery {
                    base_manifest,
                    discarded,
                }),
            )?;
        } else if self.read_pointer(project_id)?.legacy.is_some() {
            // The original has been changed since the legacy recovery was made.
            // The explicit dismissal only removes the private recovery.
            remove_project_files(&self.legacy_work_path(project_id)).map_err(message)?;
            self.remove_pointer(project_id);
        } else {
            file.discard_autosave().map_err(message)?;
            self.remove_pointer(project_id);
        }
        if untitled {
            self.remove_untitled_database(project_id);
        }
        self.refresh_recoveries();
        Ok(())
    }

    fn recover(&mut self, project_id: Option<Uuid>) -> NativeResult<()> {
        self.open_tab(|state| state.recover_inner(project_id))
    }

    fn recover_inner(&mut self, project_id: Option<Uuid>) -> NativeResult<()> {
        let project_id = match project_id {
            Some(project_id) => project_id,
            None => {
                self.refresh_recoveries();
                self.recoveries
                    .first()
                    .map(|candidate| candidate.info.project_id)
                    .ok_or("There are no unsaved changes to recover.")?
            }
        };
        if !self.pointer_path(project_id).exists() {
            return Err(
                "This recovery is no longer available. It may be active in another Desegnos window."
                    .into(),
            );
        }
        let ownership = self
            .acquire_ownership(project_id)?
            .ok_or("This project is already active in another Desegnos window.")?;
        let (work, path, untitled) = match self.read_recovery(project_id) {
            Ok(Some(recovery)) => recovery,
            Ok(None) => {
                drop(ownership);
                self.refresh_recoveries();
                let missing = if self
                    .recoveries
                    .iter()
                    .any(|candidate| candidate.info.project_id == project_id)
                {
                    "There are no unsaved changes to recover for this project."
                } else {
                    "This recovery is no longer available. It may be active in another Desegnos window."
                };
                return Err(missing.into());
            }
            Err(error) => {
                drop(ownership);
                self.refresh_recoveries();
                return Err(error);
            }
        };
        let file = ProjectDatabase::open(&path).map_err(message)?;
        let loaded = file.load().map_err(message)?;
        let saved_revision = Some(loaded.project.revision);
        let legacy = match (self.read_pointer(project_id)?.legacy, loaded.source_manifest) {
            (Some(old), Some(current)) if old.base_manifest == current => Some(old),
            (Some(_), _) => return Err("The project was saved in another session after these edits. The recovery and original both remain on disk.".into()),
            (None, Some(base_manifest)) => Some(LegacyRecovery { base_manifest, discarded: None }),
            (None, None) => None,
        };
        self.activate(
            work.project,
            Some(file),
            saved_revision,
            &mut Some(ownership),
            untitled,
            legacy,
        )?;
        Ok(())
    }
}

fn command_view(
    state: WorkspaceState<'_>,
    change: impl FnOnce(&mut Workspace) -> NativeResult<()>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<WorkspaceView> {
        let mut state = state.locked();
        change(&mut state)?;
        Ok(state.view())
    })
}

pub fn get_workspace(
    state: WorkspaceState<'_>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| {
        state.refresh_recoveries();
        Ok(())
    })
}

pub fn new_untitled_project(
    state: WorkspaceState<'_>,
    appearance: Option<Appearance>,
    template: Option<CanvasTemplate>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| {
        state.create_untitled(
            appearance.unwrap_or(Appearance::Light),
            template.unwrap_or_default(),
        )
    })
}

pub fn save_untitled_project(
    state: WorkspaceState<'_>,
    name: String,
    path: Option<PathBuf>,
    label: Option<String>,
) -> Result<SaveProjectOutcome, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation.run(
        || -> NativeResult<SaveProjectOutcome> {
            let mut state = state.locked();
            if !state.is_untitled() {
                return Err("This project already has a file. Use Save instead.".into());
            }
            let name = name.trim();
            if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
                return Err(format!(
                    "Enter a project name of up to {MAX_NAME_CHARS} characters."
                ));
            }
            let current = state.project()?.clone();
            if current.name != name {
                let revision = current.revision;
                state.with_session(|session| {
                    session.rename_project(revision, name.to_owned())
                })?;
            }
            if let Some(session) = state.session_mut() {
                session.end_history_step();
            }
            let path = match path {
                Some(path) => path,
                None => free_project_path(&state.project_location()?, name)?,
            };
            let project = state.project()?.clone();
            state.save_untitled_checked(&project, path, label)
        },
    )
}

fn free_project_path(directory: &Path, name: &str) -> NativeResult<PathBuf> {
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("The project folder could not be created: {error}"))?;
    let stem = desegnos_storage::sanitize_project_name(name);
    (1..1000)
        .map(|n| {
            directory.join(if n == 1 {
                format!("{stem}.desegnos")
            } else {
                format!("{stem} {n}.desegnos")
            })
        })
        .find(|path| !path.exists())
        .ok_or_else(|| "Choose a location for this project.".into())
}

pub async fn pick_project_save_path(
    app: AppHandle,
    state: WorkspaceState<'_>,
    name: String,
) -> Result<Option<PathBuf>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation
        .run_async(async {
            let directory = {
                let state = state.locked();
                state.project_location().ok()
            };
            let suggested = format!(
                "{}.desegnos",
                desegnos_storage::sanitize_project_name(&name)
            );
            let picked = tauri::async_runtime::spawn_blocking(move || {
                let mut dialog = app
                    .dialog()
                    .file()
                    .add_filter(
                        "Desegnos project",
                        &desegnos_storage::PROJECT_FILE_EXTENSIONS,
                    )
                    .set_file_name(suggested);
                if let Some(directory) = directory {
                    dialog = dialog.set_directory(directory);
                }
                crate::file_dialogs::picked(dialog.blocking_save_file())
            })
            .await
            .map_err(message)??;
            picked
                .map(|picked| picked.into_path().map_err(message))
                .transpose()
        })
        .await
}

pub fn switch_project(
    state: WorkspaceState<'_>,
    project_id: Uuid,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.switch_to(project_id))
}

pub fn close_project(
    state: WorkspaceState<'_>,
    project_id: Option<Uuid>,
    discard: bool,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.close_tab(project_id, discard))
}

#[allow(clippy::too_many_arguments)]
pub fn import_context(
    state: WorkspaceState<'_>,
    identity: State<'_, Mutex<crate::identity::IdentityService>>,
    revision: u64,
    identity_analysis_id: Uuid,
    identity_finding_indices: Vec<usize>,
    identity_asset_ids: Vec<Uuid>,
    identity_photo_ids: Option<Vec<Uuid>>,
    identity_item_indices: Option<Vec<usize>>,
    identity_page_paths: Option<Vec<String>>,
    attach_matching_pages: Option<bool>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| {
        let mut context = identity.locked().reviewed_context_selected(
            identity_analysis_id,
            &identity_finding_indices,
            &identity_asset_ids,
            identity_photo_ids.as_deref(),
            identity_item_indices.as_deref(),
            identity_page_paths.as_deref(),
        )?;
        context.attach_matching_pages = attach_matching_pages.unwrap_or(true);
        state.with_session(|session| session.import_context(revision, context))?;
        state.active.as_mut().expect("active project").prepared = None;
        Ok(())
    })
}

impl Workspace {
    fn require_saved_layout_upgrade(&self) -> NativeResult<()> {
        if self
            .active
            .as_ref()
            .is_some_and(|open| open.legacy.is_some())
        {
            return Err("Save the layout upgrade before changing saved version history.".into());
        }
        Ok(())
    }

    fn save_before_switch(&mut self) -> NativeResult<()> {
        self.require_saved_layout_upgrade()?;
        if !self.active_dirty() {
            return Ok(());
        }
        let project = self
            .session()
            .ok_or("Create or open a project first.")?
            .project()
            .clone();
        self.save_snapshot(&project, None)
    }

    fn switch_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.save_before_switch()?;
        let file = self.file().ok_or("Save this project first.")?;
        let loaded = file.switch_branch(name).map_err(message)?;
        let source = file.path().to_owned();
        let saved_revision = loaded.project.revision;
        let id = loaded.project.id;
        let legacy = loaded.source_manifest.map(|base_manifest| LegacyRecovery {
            base_manifest,
            discarded: None,
        });
        let legacy_path = self.legacy_work_path(id);
        self.write_pointer_with_legacy(id, &source, false, legacy.clone())?;
        let session = Session::new(loaded.project).map_err(message)?;
        let stamp = file.stamp().map_err(message)?;
        let active = self.active.as_mut().expect("active project");
        active.session = session;
        active.legacy = legacy.map(|recovery| LegacyWork {
            recovery,
            path: legacy_path,
            file: None,
        });
        active.checkpoints = None;
        active.pending_checkpoint = None;
        active.saved_revision = Some(saved_revision);
        active.stamp = Some(stamp);
        self.active.as_mut().expect("active project").last_autosave = None;
        self.active.as_mut().expect("active project").prepared = None;
        self.invalidate_pending_save();
        self.refresh_recoveries();
        Ok(())
    }

    fn create_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.save_before_switch()?;
        let file = self.file().ok_or("Save this project first.")?;
        file.create_branch(name).map_err(message)?;
        self.active.as_mut().expect("active project").stamp = Some(file.stamp().map_err(message)?);
        self.active.as_mut().expect("active project").saved_revision =
            self.session().map(|session| session.project().revision);
        Ok(())
    }

    fn rename_alternative(&mut self, from: &str, to: &str) -> NativeResult<()> {
        self.require_saved_layout_upgrade()?;
        self.active
            .as_mut()
            .ok_or("Create or open a project first.")?
            .flush_checkpoints()?;
        let file = self.file().ok_or("Create or open a project first.")?;
        file.rename_branch(from, to).map_err(message)?;
        Ok(())
    }

    fn delete_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.require_saved_layout_upgrade()?;
        self.active
            .as_mut()
            .ok_or("Create or open a project first.")?
            .flush_checkpoints()?;
        let file = self.file().ok_or("Create or open a project first.")?;
        let history = file.history().map_err(message)?;
        if history.branch == name {
            self.switch_alternative(&history.primary_branch)?;
        }
        let file = self.file().ok_or("Create or open a project first.")?;
        file.delete_branch(name).map_err(message)?;
        self.active.as_mut().expect("active project").stamp = Some(file.stamp().map_err(message)?);
        Ok(())
    }

    fn restore_version(&mut self, version: i64) -> NativeResult<()> {
        self.require_saved_layout_upgrade()?;
        self.active
            .as_mut()
            .ok_or("Create or open a project first.")?
            .flush_checkpoints()?;
        let file = self.file().ok_or("Create or open a project first.")?;
        let restored = file
            .restore(version, desegnos_storage::project_db::now_millis())
            .map_err(message)?;
        let stamp = file.stamp().map_err(message)?;
        let session = self
            .session_mut()
            .ok_or("Create or open a project first.")?;
        session.restore(restored).map_err(message)?;
        self.active.as_mut().expect("active project").saved_revision =
            Some(session.project().revision);
        self.active.as_mut().expect("active project").stamp = Some(stamp);
        self.active.as_mut().expect("active project").last_autosave = None;
        self.invalidate_pending_save();
        Ok(())
    }
}

pub fn rename_project(
    state: WorkspaceState<'_>,
    revision: u64,
    name: String,
) -> Result<RenameProjectView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<RenameProjectView> {
        let mut state = state.locked();
        let previous_revision = state.project()?.revision;
        state.with_session(|session| session.rename_project(revision, name))?;
        Ok(state.rename_view(previous_revision))
    })
}

pub fn edit_project(
    state: WorkspaceState<'_>,
    revision: u64,
    command: Command,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| {
        state
            .with_session(|session| session.execute(revision, command))
            .map(|_| ())
    })
}

pub fn edit_project_delta(
    state: WorkspaceState<'_>,
    project_id: Uuid,
    revision: u64,
    command: Command,
) -> Result<GeometryEditView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GeometryEditView> {
        let mut state = state.locked();
        let before = state.project()?;
        if before.id != project_id || before.revision != revision {
            return Err("The project changed before the geometry update could run.".into());
        }
        let page = command.geometry_page();
        let delta = state.with_session(|session| {
            session.execute_with_geometry_delta(revision, command, page)
        })?;
        Ok(match delta {
            Some(delta) => GeometryEditView::Compact {
                delta,
                metadata: state.view_with_project(None),
            },
            None => GeometryEditView::Full(state.view()),
        })
    })
}

fn history_project(
    state: WorkspaceState<'_>,
    change: fn(&mut Session) -> desegnos_core::Result<()>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.with_session(change).map(|_| ()))
}

pub fn undo_project(
    state: WorkspaceState<'_>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    history_project(state, Session::undo)
}

pub fn redo_project(
    state: WorkspaceState<'_>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    history_project(state, Session::redo)
}

pub fn undo_project_delta(
    state: WorkspaceState<'_>,
    project_id: Uuid,
    revision: u64,
) -> Result<GeometryEditView, crate::native_error::NativeFailure> {
    history_move_view(state, project_id, revision, Session::undo_with_geometry_delta)
}

pub fn redo_project_delta(
    state: WorkspaceState<'_>,
    project_id: Uuid,
    revision: u64,
) -> Result<GeometryEditView, crate::native_error::NativeFailure> {
    history_move_view(state, project_id, revision, Session::redo_with_geometry_delta)
}

fn history_move_view(
    state: WorkspaceState<'_>,
    project_id: Uuid,
    revision: u64,
    change: fn(&mut Session) -> desegnos_core::Result<Option<GeometryDelta>>,
) -> Result<GeometryEditView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GeometryEditView> {
        let mut state = state.locked();
        let before = state.project()?;
        if before.id != project_id || before.revision != revision {
            return Err("The project changed before the history step could run.".into());
        }
        let delta = state.with_session(change)?;
        Ok(match delta {
            Some(delta) => GeometryEditView::Compact {
                delta,
                metadata: state.view_with_project(None),
            },
            None => GeometryEditView::Full(state.view()),
        })
    })
}

pub fn end_history_step(
    state: WorkspaceState<'_>,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<()> {
        let mut state = state.locked();
        if let Some(session) = state.session_mut() {
            session.end_history_step();
        }
        Ok(())
    })
}

pub async fn open_project(
    app: AppHandle,
    state: WorkspaceState<'_>,
    folder: Option<bool>,
    path: Option<PathBuf>,
    discard_recovery: Option<bool>,
) -> Result<Option<WorkspaceView>, crate::native_error::NativeFailure> {
    let result: OpenResult<Option<WorkspaceView>> = async {
        let path = if let Some(path) = path {
            path
        } else {
            let picked = tauri::async_runtime::spawn_blocking(move || {
                let dialog = app.dialog().file();
                crate::file_dialogs::picked(if folder.unwrap_or(false) {
                    dialog
                        .set_title("Open project folder")
                        .blocking_pick_folder()
                } else {
                    dialog
                        .add_filter(
                            "Desegnos project",
                            &desegnos_storage::PROJECT_FILE_EXTENSIONS,
                        )
                        .blocking_pick_file()
                })
            })
            .await
            .map_err(message)??;
            let Some(picked) = picked else {
                return Ok(None);
            };
            picked.into_path().map_err(message)?
        };
        let mut state = state.locked();
        state.open_file_tab(&path, discard_recovery.unwrap_or(false))?;
        Ok(Some(state.view()))
    }
    .await;
    result.map_err(crate::native_error::NativeErrorKind::Command.failure())
}

async fn choose_save_path(app: AppHandle, suggested: String) -> NativeResult<Option<PathBuf>> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        crate::file_dialogs::picked(
            app.dialog()
                .file()
                .add_filter(
                    "Desegnos project",
                    &desegnos_storage::PROJECT_FILE_EXTENSIONS,
                )
                .set_file_name(suggested)
                .blocking_save_file(),
        )
    })
    .await
    .map_err(message)??;
    picked
        .map(|picked| picked.into_path().map_err(message))
        .transpose()
}

fn copy_destination(path: Option<PathBuf>) -> NativeResult<Option<PathBuf>> {
    path.map(|path| {
        let path = if path.extension().is_none() {
            path.with_extension("desegnos")
        } else {
            path
        };
        if path.exists() {
            return Ok(path);
        }
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_none_or(|ext| !desegnos_storage::PROJECT_FILE_EXTENSIONS.contains(&ext))
        {
            return Err("Project copies must use .desegnos.".into());
        }
        let parent = path.parent().ok_or("Choose a project location.")?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Choose a project name.")?;
        desegnos_storage::create_project_folder(parent, name).map_err(message)
    })
    .transpose()
}

pub async fn save_project_checked(
    app: AppHandle,
    state: WorkspaceState<'_>,
    save_as: bool,
    label: Option<String>,
) -> Result<SaveProjectOutcome, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation
        .run_async(async {
            let (project, choose_path) = {
                let mut state = state.locked();
                let project = state.project()?.clone();
                state.invalidate_pending_save();
                (project, save_as)
            };
            let picked = if choose_path {
                let suggested = format!(
                    "{}.desegnos",
                    desegnos_storage::sanitize_project_name(&project.name)
                );
                let Some(path) = choose_save_path(app, suggested).await? else {
                    return Ok(SaveProjectOutcome::Cancelled);
                };
                Some(path)
            } else {
                None
            };
            let mut state = state.locked();
            if let Some(session) = state.session_mut() {
                session.end_history_step();
            }
            state.check_snapshot(&project)?;
            let picked = copy_destination(picked)?;
            state.save_snapshot_checked(&project, picked, choose_path, label)
        })
        .await
}

pub async fn resolve_save_conflict(
    app: AppHandle,
    state: WorkspaceState<'_>,
    token: Uuid,
    choice: SaveConflictChoice,
) -> Result<SaveProjectOutcome, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation
        .run_async(async {
            match choice {
                SaveConflictChoice::Replace => state.locked().replace_save_conflict(token),
                SaveConflictChoice::Cancel => {
                    state.locked().cancel_save_conflict(token)?;
                    Ok(SaveProjectOutcome::Cancelled)
                }
                SaveConflictChoice::Copy => {
                    let (project, suggested, label) = {
                        let mut state = state.locked();
                        let pending = state.take_save_conflict(token)?;
                        let stem = state
                            .destination_path(&pending.destination)?
                            .file_stem()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "project".into());
                        (
                            state.project()?.clone(),
                            format!("{stem}-copy.desegnos"),
                            pending.label,
                        )
                    };
                    let Some(path) = choose_save_path(app, suggested).await? else {
                        return Ok(SaveProjectOutcome::Cancelled);
                    };
                    let mut state = state.locked();
                    state.check_snapshot(&project)?;
                    let path = copy_destination(Some(path))?;
                    state.save_snapshot_checked(&project, path, true, label)
                }
            }
        })
        .await
}

pub fn dismiss_recovery(
    state: WorkspaceState<'_>,
    project_id: Uuid,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.dismiss_recovery(project_id))
}

pub fn recover_project(
    state: WorkspaceState<'_>,
    project_id: Option<Uuid>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.recover(project_id))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentProjectsView {
    projects: Vec<crate::recent::RecentProject>,
    error: Option<String>,
}

pub fn get_recent_projects(
    state: WorkspaceState<'_>,
) -> Result<RecentProjectsView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<RecentProjectsView> {
        let state = state.locked();
        match crate::recent::read(&state.directory) {
            Ok(projects) => Ok(RecentProjectsView {
                projects,
                error: state.recent_error.clone(),
            }),
            Err(error) => Ok(RecentProjectsView {
                projects: vec![],
                error: Some(error),
            }),
        }
    })
}

#[derive(Debug, Serialize)]
pub struct RecentProjectOpenError {
    message: String,
    missing: bool,
}

impl From<RecentProjectOpenError> for ProjectOpenError {
    fn from(error: RecentProjectOpenError) -> Self {
        Self::Recent(error)
    }
}

impl From<String> for RecentProjectOpenError {
    fn from(message: String) -> Self {
        Self {
            message,
            missing: false,
        }
    }
}

pub fn open_recent_project(
    state: WorkspaceState<'_>,
    path: PathBuf,
    discard_recovery: Option<bool>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> OpenResult<WorkspaceView> {
        open_recent(&state, &path, discard_recovery.unwrap_or(false)).map_err(|error| match error {
            ProjectOpenError::Message(message) => RecentProjectOpenError::from(message).into(),
            error => error,
        })
    })
}

fn open_recent(
    state: &WorkspaceState<'_>,
    path: &Path,
    discard_recovery: bool,
) -> OpenResult<WorkspaceView> {
    let mut state = state.locked();
    if !crate::recent::read(&state.directory)?
        .iter()
        .any(|entry| entry.path == path)
    {
        return Err(
            "This project is not in your recent list. Use Open project to choose it."
                .to_owned()
                .into(),
        );
    }
    if let Err(error) = fs::metadata(path) {
        return Err(RecentProjectOpenError {
            missing: matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ),
            message: format!(
                "Could not open this recent project ({}): {error}",
                path.display()
            ),
        }
        .into());
    }
    state.open_file_tab(path, discard_recovery)?;
    Ok(state.view())
}

pub fn autosave_project(
    state: WorkspaceState<'_>,
) -> Result<Option<String>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation.run(|| -> NativeResult<Option<String>> {
        let mut state = state.locked();
        state.autosave_if_due();
        Ok(state
            .autosave_error
            .clone()
            .or_else(|| state.recovery_error.clone()))
    })
}

pub fn get_project_history(
    state: WorkspaceState<'_>,
    project_id: Option<Uuid>,
) -> Result<Option<ProjectHistoryView>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(
        || -> NativeResult<Option<ProjectHistoryView>> {
            let state = state.locked();
            if project_id.is_some_and(|id| !state.project().is_ok_and(|project| project.id == id)) {
                return Ok(None);
            }
            match state.file() {
                Some(file) => file
                    .history()
                    .map(|history| Some(history.into()))
                    .map_err(message),
                None => Ok(None),
            }
        },
    )
}

pub fn restore_version(
    state: WorkspaceState<'_>,
    version: i64,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| {
        state.restore_version(version)?;
        state.autosave_if_due();
        Ok(())
    })
}

pub fn switch_alternative(
    state: WorkspaceState<'_>,
    branch: String,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.switch_alternative(&branch))
}

pub fn create_alternative(
    state: WorkspaceState<'_>,
    name: String,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.create_alternative(&name))
}

pub fn rename_alternative(
    state: WorkspaceState<'_>,
    from: String,
    to: String,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.rename_alternative(&from, &to))
}

pub fn delete_alternative(
    state: WorkspaceState<'_>,
    name: String,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    command_view(state, |state| state.delete_alternative(&name))
}

pub async fn save_project_copy(
    app: AppHandle,
    state: WorkspaceState<'_>,
) -> Result<Option<WorkspaceView>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation
        .run_async(async {
            let (project, suggested) = {
                let state = state.locked();
                let project = state.project()?.clone();
                let suggested = format!(
                    "{}-copy.desegnos",
                    desegnos_storage::sanitize_project_name(&project.name)
                );
                (project, suggested)
            };
            let Some(path) = choose_save_path(app, suggested).await? else {
                return Ok(None);
            };
            let path = copy_destination(Some(path))?;
            let mut state = state.locked();
            state.check_snapshot(&project)?;
            if let Some(path) = path {
                state.save_copy(&project, path)?;
            }
            Ok(Some(state.view()))
        })
        .await
}

pub fn compact_history(
    state: WorkspaceState<'_>,
) -> Result<crate::project_history::CompactReport, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(
        || -> NativeResult<crate::project_history::CompactReport> {
            let mut state = state.locked();
            state.require_saved_layout_upgrade()?;
            state
                .active
                .as_mut()
                .ok_or("Create or open a project first.")?
                .flush_checkpoints()?;
            let file = state.file().ok_or("Create or open a project first.")?;
            file.compact(desegnos_storage::project_db::now_millis())
                .map(Into::into)
                .map_err(message)
        },
    )
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_workspace.rs"));

#[cfg(test)]
mod tests {
    use super::{
        Appearance, Project, ProjectDatabase, Session, Uuid, Workspace, lowest_unused_name,
    };

    #[test]
    fn legacy_layout_edits_recover_without_writing_the_original_until_save() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-layout-recovery-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Legacy.desegnos");
        let app_data = directory.join("app");
        let original = include_bytes!("../../tests/fixtures/layout-v14-migration.sqlite");
        std::fs::write(&path, original).unwrap();
        let mut workspace = Workspace::from_directory(app_data.clone()).unwrap();
        workspace.open_path(&path, false).unwrap();
        let id = workspace.project().unwrap().id;
        let saved = workspace.file().unwrap().load().unwrap();
        assert_eq!(workspace.project().unwrap().schema_version, 15);
        assert_eq!(&std::fs::read(&path).unwrap(), original);
        assert!(!workspace.legacy_work_path(id).exists());

        let revision = workspace.project().unwrap().revision;
        workspace
            .with_session(|session| session.rename_project(revision, "Recovered layout".into()))
            .unwrap();
        workspace.flush_recovery();
        assert_eq!(&std::fs::read(&path).unwrap(), original);
        assert!(workspace.legacy_work_path(id).exists());
        let edited = workspace.project().unwrap().clone();
        drop(workspace);

        let mut workspace = Workspace::from_directory(app_data).unwrap();
        assert!(matches!(
            workspace.open_path(&path, false),
            Err(super::ProjectOpenError::Recovery {
                code: "pendingRecovery",
                ..
            })
        ));
        workspace.recover(Some(id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &edited);
        assert_eq!(&std::fs::read(&path).unwrap(), original);
        workspace.save_snapshot(&edited, None).unwrap();
        assert!(!workspace.legacy_work_path(id).exists());
        let file = workspace.file().unwrap();
        assert_eq!(file.load().unwrap().source_schema, 15);
        assert_eq!(file.load().unwrap().project, edited);
        assert_eq!(file.version_project(saved.version).unwrap(), saved.project);
        assert_eq!(
            file.history().unwrap().versions[0].parent,
            Some(saved.version)
        );
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn dismissing_v14_recovery_does_not_write_the_unupgraded_project() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-layout-dismiss-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Legacy.desegnos");
        let app_data = directory.join("app");
        let original = include_bytes!("../../tests/fixtures/layout-v14-pending-recovery.sqlite");
        std::fs::write(&path, original).unwrap();
        let db = ProjectDatabase::open(&path).unwrap();
        let pending = db.autosave_work().unwrap().unwrap();
        assert_eq!(pending.project.name, "Abandoned v14 edits");
        drop(db);

        let mut workspace = Workspace::from_directory(app_data.clone()).unwrap();
        assert!(matches!(
            workspace.open_path(&path, false),
            Err(super::ProjectOpenError::Recovery {
                code: "pendingRecovery",
                ..
            })
        ));
        workspace.open_path(&path, true).unwrap();
        assert_ne!(workspace.project().unwrap().name, pending.project.name);
        drop(workspace);
        assert_eq!(&std::fs::read(&path).unwrap(), original);

        let mut workspace = Workspace::from_directory(app_data).unwrap();
        workspace.open_path(&path, false).unwrap();
        let saved = workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved, None).unwrap();
        let db = workspace.file().unwrap();
        assert!(db.autosave_work().unwrap().is_none());
        assert_eq!(db.load().unwrap().project, saved);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ai_checkpoint_is_immediate_in_the_untitled_private_database() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-untitled-ai-{}", Uuid::new_v4()));
        let mut workspace = Workspace::from_directory(directory.clone()).unwrap();
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        let original = workspace.project().unwrap().clone();
        let mut proposal = original.clone();
        proposal.pages[0].sizes[0].elements.push(desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect { x: 12., y: 20., width: 50., height: 50. },
        ));
        let scope = workspace.inline_edit_scope().unwrap();
        let result = workspace
            .commit_inline_edit(&original, &proposal, &scope, None)
            .unwrap();
        assert_eq!(result.revision, Some(original.revision + 1));
        let file = workspace.file().unwrap();
        let history = file.history().unwrap();
        assert_eq!(history.versions.len(), 2);
        assert_eq!(history.versions[0].label, "AI inline edit");
        assert_eq!(
            file.version_project(history.versions[0].id).unwrap(),
            *workspace.project().unwrap()
        );
        assert_eq!(file.load().unwrap().project, original);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, original.pages);
        workspace.with_session(Session::redo).unwrap();
        let saved = workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved, Some(directory.join("Named.desegnos"))).unwrap();
        let history = workspace.file().unwrap().history().unwrap();
        assert_eq!(
            history.versions.iter().filter(|version| version.label == "AI inline edit").count(),
            1,
        );
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn migrated_ai_checkpoint_does_not_write_the_v14_project() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-migrated-ai-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Legacy.desegnos");
        let bytes = include_bytes!("../../tests/fixtures/layout-v14-migration.sqlite");
        std::fs::write(&path, bytes).unwrap();
        let app_directory = directory.join("app");
        let mut workspace = Workspace::from_directory(app_directory.clone()).unwrap();
        workspace.open_path(&path, false).unwrap();
        let original_version = workspace.file().unwrap().load().unwrap().version;
        let original = workspace.project().unwrap().clone();
        let mut proposal = original.clone();
        proposal.pages[0].sizes[0].elements[0].text.push_str(" AI");
        let scope = workspace.inline_edit_scope().unwrap();
        let result = workspace
            .commit_inline_edit(&original, &proposal, &scope, None)
            .unwrap();
        assert_eq!(result.revision, Some(original.revision + 1));
        let history = workspace.active.as_ref().unwrap().recovery_file().unwrap()
            .history().unwrap();
        assert_eq!(history.versions.len(), 2);
        assert_eq!(history.versions[0].label, "AI inline edit");
        assert_eq!(&std::fs::read(&path).unwrap(), bytes);
        let edited = workspace.project().unwrap().clone();
        drop(workspace);

        // Recover and immediately save: the private DB has not been lazily
        // opened by a subsequent edit.
        let mut workspace = Workspace::from_directory(app_directory).unwrap();
        workspace.recover(Some(original.id)).unwrap();
        assert_eq!(&std::fs::read(&path).unwrap(), bytes);
        workspace.save_snapshot(&edited, None).unwrap();
        let file = workspace.file().unwrap();
        assert_eq!(file.load().unwrap().project, edited);
        let history = file.history().unwrap();
        assert_eq!(history.versions.len(), 2);
        assert_eq!(history.versions[0].label, "AI inline edit");
        assert_eq!(history.versions[0].parent, Some(original_version));
        assert_eq!(file.version_project(original_version).unwrap(), original);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn workspace_completed_edits_and_undo_are_individual_versions() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-workspace-checkpoints-{}", Uuid::new_v4()));
        let path = directory.join("Named.desegnos");
        let mut project = Project::new(
            "Named".into(),
            desegnos_core::Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut layer = desegnos_core::empty_element(
            desegnos_core::ElementKind::Text,
            desegnos_core::Rect {
                x: 8.0,
                y: 16.0,
                width: 96.0,
                height: 48.0,
            },
        );
        layer.text = "Before".into();
        project.pages[0].sizes[0].elements.push(layer);
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        let mut workspace = Workspace::from_directory(directory.join("app")).unwrap();
        workspace.open_path(&path, false).unwrap();

        for name in ["First", "Second"] {
            let revision = workspace.project().unwrap().revision;
            workspace
                .with_session(|session| {
                    session.rename_project(revision, name.into())?;
                    session.end_history_step();
                    Ok(())
                })
                .unwrap();
        }
        workspace.with_session(Session::undo).unwrap();
        workspace.with_session(Session::redo).unwrap();
        let original = workspace.project().unwrap().clone();
        let scope = workspace.inline_edit_scope().unwrap();
        let mut proposal = original.clone();
        proposal.pages[0].sizes[0].elements[0].text = "Request edit".into();
        workspace
            .commit_inline_edit(&original, &proposal, &scope, None)
            .unwrap();

        workspace
            .active
            .as_mut()
            .unwrap()
            .flush_checkpoints()
            .unwrap();
        let file = workspace.file().unwrap();
        let ids: Vec<_> = file
            .history()
            .unwrap()
            .versions
            .iter()
            .map(|version| version.id)
            .collect();
        assert_eq!(ids.len(), 6);
        assert_eq!(file.history().unwrap().versions[0].label, "AI inline edit");
        let inline = file.version_project(ids[0]).unwrap();
        assert_eq!(inline.pages[0].sizes[0].elements[0].text, "Request edit");
        assert_eq!(file.version_project(ids[1]).unwrap(), original);
        let names: Vec<_> = ids
            .iter()
            .map(|id| file.version_project(*id).unwrap().name)
            .collect();
        assert_eq!(
            names,
            ["Second", "Second", "First", "Second", "First", "Named"]
        );
        assert_eq!(file.load().unwrap().project, project);

        let state = workspace.project().unwrap().clone();
        drop(workspace);

        let mut workspace = Workspace::from_directory(directory.join("app")).unwrap();
        assert!(matches!(
            workspace.open_path(&path, false),
            Err(super::ProjectOpenError::Recovery { code: "pendingRecovery", project_id, .. })
                if project_id == project.id
        ));
        workspace.recover(Some(project.id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &state);
        workspace.save_snapshot(&state, None).unwrap();
        drop(workspace);
        let file = ProjectDatabase::open(&path).unwrap();
        assert_eq!(file.load().unwrap().project, state);
        assert_eq!(
            file.history()
                .unwrap()
                .versions
                .iter()
                .map(|version| version.id)
                .collect::<Vec<_>>(),
            ids,
        );
        drop(file);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn untitled_names_use_template_and_lowest_free_suffix() {
        assert_eq!(
            lowest_unused_name("Untitled deck", Vec::new()),
            "Untitled deck"
        );
        assert_eq!(
            lowest_unused_name(
                "Untitled deck",
                ["Untitled deck".into(), "Untitled deck 3".into()]
            ),
            "Untitled deck 2"
        );
        assert_eq!(
            lowest_unused_name("Untitled image", ["Untitled deck".into()]),
            "Untitled image"
        );
    }
}
