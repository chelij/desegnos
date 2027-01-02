use crate::native_files::{
    LockExt, NativeResult, SMALL_RECORD_BYTES, message, open_lock_file, read_json,
};
use crate::project_history::ProjectHistoryView;
use desegnos_core::{
    Appearance, CanvasTemplate, Command, GeometryDelta, Project, RequirementsSnapshot,
    Session,
    limits::{AUTOSAVE_INTERVAL_MS, MAX_NAME_CHARS},
};
use desegnos_storage::{
    AutosaveProject, AutosaveSummary, CheckpointQueue, FileStamp, LoadedProject, ProjectDatabase,
    SaveFailure, SaveFailureKind, VersionSummary, remove_project_files, write_text,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use crate::host::{AppHandle, Manager, State};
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

const LEGACY_LAYOUT_ERROR: &str =
    "This project uses an older layout format. Open it in an earlier version of Desegnos.";

fn document_cutover_probe() -> bool {
    desegnos_core::LEGACY_LAYOUT_FIXTURES && cfg!(debug_assertions)
        && std::env::var_os("DESEGNOS_QA_DOCUMENT_CUTOVER").is_some_and(|flag| flag == "1")
}

enum LayoutOpenMigration {
    None,
    Checked,
    Prepared(Box<Project>),
}

impl LayoutOpenMigration {
    fn choose(project: &Project, required: bool, allow_native: bool) -> Self {
        if project.pages.is_empty() {
            return Self::None;
        }
        if project.has_only_document_layouts() {
            if allow_native
                && let Some(candidate) = desegnos_core::ensure_project_document_data_d_hooks(project)
            {
                return Self::Prepared(Box::new(candidate));
            }
            return Self::None;
        }
        if required {
            return Self::Checked;
        }
        if allow_native && let Some(candidate) = desegnos_core::prepare_document_open(project) {
            let candidate =
                desegnos_core::ensure_project_document_data_d_hooks(&candidate).unwrap_or(candidate);
            return Self::Prepared(Box::new(candidate));
        }
        Self::None
    }

    fn wanted(&self) -> bool { !matches!(self, Self::None) }

    fn project(self, original: Project) -> desegnos_core::Result<Project> {
        match self {
            Self::None => Ok(original),
            Self::Checked => desegnos_core::prepare_document_projects(&original).map(|migrated| {
                desegnos_core::ensure_project_document_data_d_hooks(&migrated).unwrap_or(migrated)
            }),
            Self::Prepared(candidate) => Ok(*candidate),
        }
    }
}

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
        let current = file_migration_anchor(origin, saved.source_manifest.clone())?;
        if current != self.recovery.base_manifest {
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

fn file_migration_anchor(file: &ProjectDatabase, legacy: Option<String>) -> NativeResult<String> {
    if let Some(anchor) = legacy {
        Ok(anchor)
    } else {
        let stamp = file.stamp().map_err(message)?;
        file.saved_manifest_anchor(&stamp).map_err(message)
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
    pub(crate) project: Option<Project>,
    path: Option<String>,
    active_alternative: Option<String>,
    request_owner: Option<Uuid>,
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
    allow_legacy_fixtures: bool,
    active: Option<OpenProject>,
    recoveries: Vec<RecoveryCandidate>,
    recovery_error: Option<String>,
    autosave_error: Option<String>,
    recent_error: Option<String>,
    parked: Vec<OpenProject>,
    order: Vec<Uuid>,
}

impl Drop for Workspace {
    fn drop(&mut self) {
        crate::canvas_capture::shutdown_warm_cef_pool();
    }
}

struct AutosaveMark {
    at: Instant,
    revision: u64,
    change_token: Option<(i64, u64)>,
}

struct OpenProject {
    session: Session,
    save_recovery_error: Option<String>,
    last_autosave: Option<AutosaveMark>,
    pending_checkpoint: Option<i64>,
    checkpoints: Option<CheckpointQueue>,
    prepared: Option<RequirementsSnapshot>,
    pending_save: Option<PendingSaveConflict>,
    file: Option<ProjectDatabase>,
    legacy: Option<LegacyWork>,
    stamp: Option<FileStamp>,
    alternative: Option<String>,
    request_owner: Option<(crate::request_log::OwnerKey, Uuid)>,
    ownership: Option<File>,
    saved_revision: Option<u64>,
    untitled: bool,
}

impl OpenProject {
    fn request_key(&self) -> crate::request_log::OwnerKey {
        use crate::request_log::OwnerKey;
        match (self.untitled, self.file.as_ref(), self.alternative.as_deref()) {
            (false, Some(file), Some(alternative)) => OwnerKey::saved(file.path(), alternative),
            _ => OwnerKey::untitled(),
        }
    }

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

    fn ensure_checkpoint_queue(&mut self) -> NativeResult<()> {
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
        Ok(())
    }

    fn prepare_edit(&mut self) -> NativeResult<()> {
        if self.untitled {
            return Ok(());
        }
        self.prepare_legacy_work()?;
        self.ensure_checkpoint_queue()?;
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

    fn prepare_private_document_transition(&mut self, directory: &Path) -> NativeResult<()> {
        if self.untitled || self.legacy.is_some() || self.file.is_none() {
            return Ok(());
        }
        let id = self.session.project().id;
        let path = pending_layout_upgrade_path(directory, id);
        self.flush_checkpoints()?;
        self.checkpoints = None;
        let file = self.file.as_ref().expect("saved project");
        let expected = self.stamp.as_ref().ok_or("The saved version is missing.")?;
        let recovery = LegacyRecovery {
            base_manifest: file.saved_manifest_anchor(expected).map_err(message)?,
            discarded: None,
        };
        let mut work = LegacyWork { recovery: recovery.clone(), path, file: None };
        work.prepare(file)?;
        file.configure_close_checkpoint(false).map_err(message)?;
        write_session_pointer(directory, id, file.path(), false, Some(recovery))?;
        self.legacy = Some(work);
        self.last_autosave = None;
        Ok(())
    }

    fn commit_ai<T>(
        &mut self,
        edit: impl FnOnce(
            &mut Session,
            &dyn Fn(&Project, &str) -> desegnos_core::Result<()>,
        ) -> desegnos_core::Result<T>,
    ) -> NativeResult<T> {
        self.prepare_legacy_work()?;
        self.flush_checkpoints()?;
        let (file, stamp) = if let Some(legacy) = &self.legacy {
            let file = legacy.file.as_ref().ok_or("The recovery file is missing.")?;
            (file, file.stamp().map_err(message)?)
        } else {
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

fn pending_layout_upgrade_path(directory: &Path, project_id: Uuid) -> PathBuf {
    directory.join("pending-layout-upgrades").join(format!("{project_id}.desegnos"))
}

fn write_session_pointer(
    directory: &Path, project_id: Uuid, path: &Path, untitled: bool, legacy: Option<LegacyRecovery>,
) -> NativeResult<()> {
    let pointer = SessionPointer { project_path: path.to_owned(), untitled, legacy };
    write_text(&directory.join(format!("{project_id}.recovery.json")),
        &serde_json::to_string(&pointer).map_err(message)?).map_err(message)
}

fn starts_document_artwork(before: &Project, after: &Project) -> bool {
    !before.pages.ptr_eq(&after.pages) && !before.has_only_document_layouts() && after.pages.iter().any(|page| {
        let previous = before.page(page.id).ok();
        page.sizes.iter().any(|layout| layout.document_source().is_some()
            && previous.and_then(|page| page.size(layout.id))
                .is_none_or(|old| old.document_source().is_none()))
    })
}

fn inline_owner_matches(open: &OpenProject, scope: &(Uuid, Option<String>), owner: Uuid) -> NativeResult<()> {
    if &inline_edit_scope(open)? != scope || open.request_owner.as_ref().map(|(_, id)| *id) != Some(owner) {
        return Err("The project version changed before the request finished. The draft is available to retry.".into());
    }
    Ok(())
}

fn same_inline_area(before: &Project, after: &Project, (page, size): (Uuid, Uuid)) -> bool {
    let (Ok(a), Ok(b)) = (before.page(page), after.page(page)) else { return false; };
    a.size(size) == b.size(size) && a.background == b.background && a.output == b.output
        && a.appearance == b.appearance && before.styles == after.styles && before.linked == after.linked
}

fn load_request_owner(
    directory: &Path,
    open: &mut OpenProject,
    move_from: Option<crate::request_log::OwnerKey>,
    fresh: bool,
) {
    let key = open.request_key();
    if move_from.is_none() && !fresh && open.request_owner.as_ref().is_some_and(|(known, _)| known == &key) {
        return;
    }
    let id = open.session.project().id;
    let result = if move_from.is_some() || fresh {
        crate::request_log::move_owner(directory, id, move_from, key.clone())
    } else {
        crate::request_log::owner(directory, id, key.clone())
    };
    let owner = match result {
        Ok(owner) => Some((key, owner)),
        Err(error) => {
            eprintln!("Could not open request history for this project: {error}");
            None
        }
    };
    if open.request_owner.as_ref().map(|(_, id)| id) != owner.as_ref().map(|(_, id)| id) {
        open.session.clear_request_layer_protection();
    }
    open.request_owner = owner;
}

fn schedule_untitled_autosave(open: &mut OpenProject, now: i64) -> NativeResult<()> {
    open.ensure_checkpoint_queue()?;
    let Some(queue) = &open.checkpoints else {
        return Ok(());
    };
    let revision = open.session.project().revision;
    let status = queue.status();
    if status.persisted_revision != Some(revision) || status.pending {
        queue
            .enqueue_autosave(open.session.project(), now)
            .map_err(message)?;
    }
    open.last_autosave = Some(AutosaveMark {
        at: Instant::now(),
        revision,
        change_token: None,
    });
    if let Some(error) = status.error {
        return Err(error);
    }
    Ok(())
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
    if let Some(before_token) = before
        && let Some(mark) = open.last_autosave.as_mut()
        && mark.revision == revision
        && mark.change_token == Some(before_token)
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
        change_token: Some((data_version, total_changes)),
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
    fn touches_mixed_document_store(project: &Project, command: &Command) -> bool {
        match command {
            Command::MoveDocumentClipboard { page_id, size_id, .. } =>
                project.page(*page_id).ok().and_then(|page| page.size(*size_id))
                    .is_some_and(|layout| layout.document_source().is_none()),
            Command::MoveElements { moves } => moves.iter().any(|movement| {
                let Some(size) = movement.size_id else { return false };
                let Some((from_page,from_size,_)) = project.element_with_size(movement.id) else { return false };
                (from_page.id,from_size.id) != (movement.to_page_id,size)
                    && project.page(movement.to_page_id).ok().and_then(|page| page.size(size))
                        .is_some_and(|layout| layout.document_source().is_some())
            }),
            Command::CreateBoundary { page, .. }
            | Command::AdaptBoundaryToOutput { page, .. }
            | Command::DuplicateSlide { page, .. } =>
                !project.has_only_document_layouts()
                && page.sizes.iter().any(|size| size.document_source().is_some()),
            Command::AddPageSize { size, .. } | Command::AddCanvasPage { size, .. } =>
                !project.has_only_document_layouts() && size.document_source().is_some(),
            Command::AdaptLayout { page_id, source_size_id, size_id } =>
                project.page(*page_id).ok().and_then(|page| Some((page.size(*source_size_id)?,page.size(*size_id)?)))
                    .is_some_and(|(source,target)| source.document_source().is_some() != target.document_source().is_some()),
            Command::ReferenceToElement { item_id,page_id,size_id,.. } =>
                project.reference.iter().any(|item| item.id==*item_id
                    && matches!(item.kind,desegnos_core::ReferenceKind::Image { artwork:Some(_),.. }))
                && project.page(*page_id).ok().and_then(|page| size_id.map_or_else(
                    || page.sizes.first(),|size| page.size(size)))
                    .is_some_and(|layout| layout.document_source().is_none()),
            Command::ImportWebsite { document_source: true, pages, .. } =>
                !project.has_only_document_layouts() && !pages.is_empty(),
            Command::EditBatch { commands, .. } =>
                commands.iter().any(|command| Self::touches_mixed_document_store(project,command)),
            _ => false,
        }
    }

    fn prepare_manual_document_edit(
        &mut self, revision: u64, command: Command, delta_page: Option<Uuid>,
    ) -> NativeResult<desegnos_core::PreparedEditorEdit> {
        let open = self.active.as_mut().ok_or("Create or open a project first.")?;
        let prepare_private = !open.untitled && open.legacy.is_none() && open.file.is_some();
        let mixed = prepare_private && Self::touches_mixed_document_store(open.session.project(), &command);
        let plan = open.session.prepare_editor_edit(revision, command, delta_page).map_err(message)?;
        if let Some(candidate) = plan.candidate() {
            crate::canvas_capture::verify_locked_layers_in_browser(open.session.project(), candidate)?;
        }
        if prepare_private && plan.candidate().is_some_and(|candidate|
            mixed || starts_document_artwork(open.session.project(), candidate))
        {
            open.prepare_private_document_transition(&self.directory)?;
        }
        Ok(plan)
    }

    fn execute_manual_document_edit(
        &mut self, revision: u64, command: Command, delta_page: Option<Uuid>,
    ) -> NativeResult<Option<desegnos_core::GeometryDelta>> {
        let plan = self.prepare_manual_document_edit(revision, command, delta_page)?;
        self.with_session(|session| session.commit_prepared_editor_edit(plan))
    }

    fn file(&self) -> Option<&ProjectDatabase> {
        self.active.as_ref().and_then(|open| open.file.as_ref())
    }
    fn saved_file(&self) -> Option<&ProjectDatabase> {
        self.active
            .as_ref()
            .filter(|open| !open.untitled)
            .and_then(|open| open.file.as_ref())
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
        self.saved_file()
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
        if open.untitled {
            return Err("Save this project before exporting it.".into());
        }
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
        native_artwork: BTreeMap<Uuid, Vec<desegnos_core::Element>>,
        pictures: BTreeMap<Uuid, String>,
    ) -> NativeResult<WorkspaceView> {
        let revision=self.project()?.revision;
        let command=Command::ImportWebsite {
            pages:imported.pages, reference:imported.reference, pointers:imported.pointers,
            native_artwork, pictures, document_source:true,
        };
        self.execute_manual_document_edit(revision, command, None)?;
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

    pub(super) fn inline_edit_scope(&self) -> NativeResult<(Uuid, Option<String>)> {
        self.working_version()
    }

    pub(super) fn working_version(&self) -> NativeResult<(Uuid, Option<String>)> {
        let open = self.active.as_ref().ok_or("Create or open a project first.")?;
        inline_edit_scope(open)
    }

    pub(super) fn request_owner(&self) -> NativeResult<Uuid> {
        let open = self.active.as_ref().ok_or("Create or open a project first.")?;
        if inline_edit_scope(open)?.1 != open.alternative {
            return Err("The saved alternative changed. Reopen the project before sending a request.".into());
        }
        open.request_owner.as_ref().map(|(_, id)| *id)
            .ok_or_else(|| "Desegnos could not open requests for this project.".into())
    }

    pub(super) fn protect_inline_layers(
        &mut self,
        original: &Project,
        scope: &(Uuid, Option<String>),
        owner: Uuid,
        lock: &std::sync::Arc<desegnos_core::RequestLayerLock>,
    ) -> NativeResult<()> {
        if self.project()?.id != original.id || self.project()?.revision != original.revision
            || &self.inline_edit_scope()? != scope || self.request_owner()? != owner
        {
            return Err("The canvas changed before the request started. Send the request again.".into());
        }
        self.session_mut().ok_or("Open a project first.")?.protect_request_layers(lock);
        Ok(())
    }

    pub(super) fn changed_inline_area(
        &self,
        original: &Project,
        scope: &(Uuid, Option<String>),
        owner: Uuid,
        layout: (Uuid, Uuid),
    ) -> NativeResult<Option<Project>> {
        let open = self.active.iter().chain(self.parked.iter())
            .find(|open| open.session.project().id == original.id)
            .ok_or("The project was closed before the request finished.")?;
        inline_owner_matches(open, scope, owner)?;
        let live = open.session.project();
        Ok((!same_inline_area(original, live, layout)).then(|| live.clone()))
    }

    pub(super) fn inline_live_snapshot(
        &self, original: &Project, scope: &(Uuid, Option<String>), owner: Uuid,
    ) -> NativeResult<Project> {
        let open = self.active.iter().chain(self.parked.iter())
            .find(|open| open.session.project().id == original.id)
            .ok_or("The project was closed before the request finished.")?;
        inline_owner_matches(open, scope, owner)?;
        Ok(open.session.project().clone())
    }

    pub(super) fn commit_inline_edit_batch(
        &mut self,
        original: &Project,
        batch: &crate::doc_ops::DocOpBatch,
        scope: &(Uuid, Option<String>),
        owner: Uuid,
        run_id: Uuid,
        checked_area: Option<((Uuid, Uuid), Option<u64>)>,
        inputs: &crate::doc_ops::ReplayInputs,
    ) -> NativeResult<crate::doc_ops::Outcome> {
        use crate::doc_ops::{DocOpConflict, Outcome};

        let open = self.active.iter_mut().chain(self.parked.iter_mut())
            .find(|open| open.session.project().id == original.id)
            .ok_or("The project was closed before the request finished.")?;
        inline_owner_matches(open, scope, owner)?;
        let current = open.session.project();
        if let Some((layout, rechecked_revision)) = checked_area
            && !rechecked_revision.map_or_else(
                || same_inline_area(original, current, layout),
                |revision| revision == current.revision,
            )
        {
            return Err("No changes applied. The layout changed while the result was being checked. Try the request again.".into());
        }
        let next = match batch.dry_run_with_inputs(current, Some(owner), run_id, false, Some(original), inputs) {
            Ok(next) => next,
            Err(conflict @ (DocOpConflict::Conflict { .. } | DocOpConflict::MissingTarget(_) | DocOpConflict::MissingLayout { .. })) => {
                return Ok(Outcome {
                    revision: None,
                    conflicts: vec![conflict.into_conflict()],
                    changes: None,
                });
            }
            Err(other) => return Err(other.to_string().into()),
        };
        validate_referenced_document_assets(current, &next)?;
        let (revision, changes) = if &next != current {
            let before = current.revision;
            let changes = crate::request_log::RequestChanges::between(current, &next);
            if starts_document_artwork(current, &next) {
                open.prepare_private_document_transition(&self.directory)?;
            }
            open.commit_ai(|session, checkpoint| {
                session.commit_external_edit_with_checkpoint(
                    before,
                    next,
                    "AI inline edit",
                    checkpoint,
                )
            })?;
            (Some(open.session.project().revision), Some(changes))
        } else {
            (None, None)
        };
        Ok(Outcome { revision, conflicts: Vec::new(), changes })
    }

    pub(super) fn apply_inline_proposed_layouts(
        &mut self,
        project_id: Uuid,
        expected_owner: Option<Uuid>,
        layouts: &[crate::inline_edit::ProposedLayoutCode],
    ) -> NativeResult<(u64, Uuid, Option<crate::request_log::RequestChanges>)> {
        let open = self
            .active
            .iter_mut()
            .find(|open| open.session.project().id == project_id)
            .ok_or("The active project changed.")?;
        let owner = open
            .request_owner
            .as_ref()
            .map(|(_, id)| *id)
            .ok_or("Desegnos could not open requests for this project.")?;
        if expected_owner.is_some_and(|expected| expected != owner) {
            return Err(
                "The active alternative changed. Switch back before applying this AI proposal."
                    .into(),
            );
        }
        let current = open.session.project().clone();
        let mut next = current.clone();
        let mut updated_pages = std::collections::HashSet::new();
        for layout in layouts {
            let proposed_code = desegnos_core::PageCode {
                html: layout.html.clone(),
                css: layout.css.clone(),
                js: layout.js.clone(),
            };
            if let Ok(existing_page) = next.page(layout.page_id).cloned() {
                if layout.page_meta_changed && updated_pages.insert(layout.page_id) {
                    next = next
                        .apply(
                            next.revision,
                            Command::UpdatePage {
                                page_id: layout.page_id,
                                name: layout.page_name.clone(),
                                path: layout
                                    .page_path
                                    .clone()
                                    .unwrap_or_else(|| existing_page.path.clone()),
                                background: layout
                                    .page_background
                                    .clone()
                                    .unwrap_or_else(|| existing_page.background.clone()),
                                included: layout.page_included.unwrap_or(existing_page.included),
                            },
                        )
                        .map_err(|e| e.to_string())?;
                }
                if existing_page.size(layout.size_id).is_some() {
                    next = next
                        .apply(
                            next.revision,
                            Command::SetLayoutCode {
                                page_id: layout.page_id,
                                size_id: layout.size_id,
                                code: proposed_code,
                            },
                        )
                        .map_err(|e| e.to_string())?;
                } else if layout.is_new_layout || layout.is_new_page {
                    let x = existing_page
                        .sizes
                        .iter()
                        .map(|s| s.x + f64::from(s.width))
                        .fold(0.0_f64, f64::max)
                        + if existing_page.sizes.is_empty() { 0.0 } else { 64.0 };
                    let mut size = desegnos_core::PageSize::new_document(
                        layout.size_id,
                        layout.size_name.clone(),
                        layout.width.unwrap_or(1440),
                        layout.height.unwrap_or(900),
                        layout
                            .size_kind
                            .unwrap_or(desegnos_core::BoundaryKind::Page),
                        x,
                        0.0,
                    );
                    size.try_replace_file_code(Some(desegnos_core::SharedPageCode::new(
                        proposed_code,
                    )))
                    .map_err(|e| e.to_string())?;
                    next = next
                        .apply(
                            next.revision,
                            Command::AddPageSize {
                                page_id: layout.page_id,
                                size,
                                moves: Vec::new(),
                                reference: Vec::new(),
                            },
                        )
                        .map_err(|e| e.to_string())?;
                } else {
                    return Err("The target page or layout no longer exists.".into());
                }
            } else if layout.is_new_page {
                let x = next
                    .pages
                    .iter()
                    .flat_map(|p| p.sizes.iter())
                    .map(|s| s.x + f64::from(s.width))
                    .fold(0.0_f64, f64::max)
                    + if next.pages.is_empty() { 0.0 } else { 120.0 };
                let mut size = desegnos_core::PageSize::new_document(
                    layout.size_id,
                    layout.size_name.clone(),
                    layout.width.unwrap_or(1440),
                    layout.height.unwrap_or(900),
                    layout
                        .size_kind
                        .unwrap_or(desegnos_core::BoundaryKind::Page),
                    x,
                    0.0,
                );
                size.try_replace_file_code(Some(desegnos_core::SharedPageCode::new(
                    proposed_code,
                )))
                .map_err(|e| e.to_string())?;
                let page_path = layout
                    .page_path
                    .clone()
                    .unwrap_or_else(|| format!("/{}", layout.page_id));
                let after_page_id = next.pages.last().map(|p| p.id);
                next = next
                    .apply(
                        next.revision,
                        Command::CreateBoundary {
                            page: desegnos_core::Page {
                                id: layout.page_id,
                                name: layout.page_name.clone(),
                                path: page_path,
                                included: layout.page_included.unwrap_or(true),
                                output: layout
                                    .page_output
                                    .unwrap_or(desegnos_core::OutputType::Webpage),
                                sizes: vec![size].into(),
                                background: layout
                                    .page_background
                                    .clone()
                                    .unwrap_or_else(|| "#ffffff".into()),
                                appearance: None,
                            },
                            after_page_id,
                            moves: Vec::new(),
                            reference: Vec::new(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                updated_pages.insert(layout.page_id);
            } else {
                return Err("The target page or layout no longer exists.".into());
            }
        }
        validate_referenced_document_assets(&current, &next)?;
        crate::canvas_capture::verify_locked_layers_in_browser(&current, &next)?;
        let before = current.revision;
        let changes = crate::request_log::RequestChanges::between(&current, &next);
        if starts_document_artwork(&current, &next) {
            open.prepare_private_document_transition(&self.directory)?;
        }
        open.commit_ai(|session, checkpoint| {
            session.commit_external_edit_with_checkpoint(
                before,
                next,
                "Apply AI proposal",
                checkpoint,
            )
        })?;
        Ok((open.session.project().revision, owner, Some(changes)))
    }
}

fn collect_project_document_asset_refs(project: &Project) -> std::collections::BTreeSet<Uuid> {
    let mut ids = std::collections::BTreeSet::new();
    for page in &project.pages {
        for size in &page.sizes {
            if let Some(code) = size.code() {
                desegnos_core::collect_document_picture_ids(&code.html, &mut ids);
                desegnos_core::collect_document_picture_ids(&code.css, &mut ids);
                desegnos_core::collect_document_picture_ids(&code.js, &mut ids);
            }
        }
    }
    ids
}

fn validate_referenced_document_assets(current: &Project, next: &Project) -> Result<(), String> {
    let prev_refs = collect_project_document_asset_refs(current);
    let next_refs = collect_project_document_asset_refs(next);
    for id in next_refs {
        if !next.has_picture(id) && !prev_refs.contains(&id) {
            return Err(format!(
                "Referenced asset 'assets/{}' is missing from the project. Import it with import_asset first.",
                id.simple()
            ));
        }
    }
    Ok(())
}

impl Workspace {
    pub(crate) fn commit_mcp_mutation(
        &mut self,
        label: &str,
        auth_check: Option<&crate::mcp_server::McpAuthCheck>,
        mutate: impl FnOnce(&Project) -> Result<(Project, serde_json::Value), String>,
    ) -> NativeResult<(u64, Uuid, serde_json::Value)> {
        if let Some(check) = auth_check {
            check()?;
        }
        let open = self
            .active
            .as_mut()
            .ok_or("No open project. Open or create a project in Desegnos first.")?;
        let current = open.session.project().clone();
        let (next, payload) = mutate(&current)?;
        validate_referenced_document_assets(&current, &next)?;
        let project_id = current.id;
        if next == current {
            return Ok((current.revision, project_id, payload));
        }
        crate::canvas_capture::verify_locked_layers_in_browser(&current, &next)?;
        if let Some(check) = auth_check {
            check()?;
        }
        let before = current.revision;
        if starts_document_artwork(&current, &next) {
            open.prepare_private_document_transition(&self.directory)?;
        }
        open.commit_ai(|session, checkpoint| {
            session.commit_external_edit_with_checkpoint(before, next, label, checkpoint)
        })?;
        Ok((open.session.project().revision, project_id, payload))
    }

    pub(crate) fn undo_mcp(
        &mut self,
        auth_check: Option<&crate::mcp_server::McpAuthCheck>,
    ) -> NativeResult<(u64, Uuid)> {
        if let Some(check) = auth_check {
            check()?;
        }
        let open = self
            .active
            .as_mut()
            .ok_or("No open project. Open or create a project in Desegnos first.")?;
        let project_id = open.session.project().id;
        open.session.undo().map_err(|e| e.to_string())?;
        Ok((open.session.project().revision, project_id))
    }

    pub(crate) fn redo_mcp(
        &mut self,
        auth_check: Option<&crate::mcp_server::McpAuthCheck>,
    ) -> NativeResult<(u64, Uuid)> {
        if let Some(check) = auth_check {
            check()?;
        }
        let open = self
            .active
            .as_mut()
            .ok_or("No open project. Open or create a project in Desegnos first.")?;
        let project_id = open.session.project().id;
        open.session.redo().map_err(|e| e.to_string())?;
        Ok((open.session.project().revision, project_id))
    }

    pub(super) fn pin_inline_variation_reference(
        &mut self,
        project_id: Uuid,
        scope: &(Uuid, Option<String>),
        owner: Uuid,
        rect: desegnos_core::Rect,
        name: String,
        picture_data_uri: String,
    ) -> NativeResult<(u64, Uuid)> {
        let open = self
            .active
            .iter_mut()
            .chain(self.parked.iter_mut())
            .find(|open| open.session.project().id == project_id)
            .ok_or("The project was closed before pinning this variation.")?;
        inline_owner_matches(open, scope, owner)?;
        let mut rect = rect;
        {
            let project = open.session.project();
            let occupied: Vec<desegnos_core::Rect> = project
                .pages
                .iter()
                .flat_map(|page| page.sizes.iter().map(|size| size.rect()))
                .chain(project.reference.iter().map(|item| item.rect))
                .collect();
            let intersects = |a: desegnos_core::Rect, b: desegnos_core::Rect| {
                a.x < b.x + b.width
                    && a.x + a.width > b.x
                    && a.y < b.y + b.height
                    && a.y + a.height > b.y
            };
            while let Some(max_right) = occupied
                .iter()
                .filter(|other| intersects(rect, **other))
                .map(|other| other.x + other.width)
                .reduce(f64::max)
            {
                rect.x = max_right + 48.0;
            }
        }
        open.prepare_edit()?;
        let revision = open.session.project().revision;
        let reference_id = Uuid::new_v4();
        let item = desegnos_core::ReferenceItem {
            id: reference_id,
            rect,
            kind: desegnos_core::ReferenceKind::Image {
                picture: Uuid::new_v4(),
                name,
                artwork: Default::default(),
            },
        };
        open.session
            .execute(
                revision,
                Command::AddReferenceItem {
                    item,
                    picture_data_uri: Some(picture_data_uri),
                },
            )
            .map_err(|err| err.to_string())?;
        let now = desegnos_storage::project_db::now_millis();
        open.mark_checkpoint(revision, now);
        let new_revision = open.session.project().revision;
        self.autosave_if_due();
        Ok((new_revision, reference_id))
    }

    pub fn initialize(
        app: &AppHandle,
        directory: PathBuf,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let allow_legacy_fixtures = cfg!(test) || document_cutover_probe()
            || desegnos_core::LEGACY_LAYOUT_FIXTURES && cfg!(debug_assertions)
                && std::env::var_os("DESEGNOS_QA_LEGACY_NEW").is_some_and(|flag| flag == "1");
        let mut workspace = Self::from_directory(directory, allow_legacy_fixtures)?;
        if let Ok(documents) = app.path().document_dir() {
            workspace.system_project_location =
                crate::project_location::default_from_documents(&documents);
        }
        Ok(workspace)
    }

    fn from_directory(
        directory: PathBuf,
        allow_legacy_fixtures: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        fs::create_dir_all(&directory)?;
        let mut state = Self {
            system_project_location: directory.join("Projects"),
            directory,
            allow_legacy_fixtures,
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

    fn require_document_layouts(&self, project: &Project) -> NativeResult<()> {
        if self.allow_legacy_fixtures || project.pages.is_empty() || project.has_only_document_layouts() {
            Ok(())
        } else {
            Err(LEGACY_LAYOUT_ERROR.into())
        }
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
        write_session_pointer(&self.directory, project_id, path, untitled, legacy)
    }

    fn legacy_work_path(&self, project_id: Uuid) -> PathBuf {
        pending_layout_upgrade_path(&self.directory, project_id)
    }

    fn legacy_recovery_work(&self, project_id: Uuid) -> NativeResult<Option<AutosaveProject>> {
        let path = self.legacy_work_path(project_id);
        if !path.exists() {
            return Ok(None);
        }
        desegnos_storage::read_autosave(&path).map_err(message)
    }

    fn legacy_recovery_summary(&self, project_id: Uuid) -> NativeResult<Option<AutosaveSummary>> {
        let path = self.legacy_work_path(project_id);
        if !path.exists() {
            return Ok(None);
        }
        desegnos_storage::read_autosave_summary(&path).map_err(message)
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
    ) -> NativeResult<Option<(AutosaveProject, PathBuf, bool, bool)>> {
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
            return Ok(Some((work, pointer.project_path, false, true)));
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
        Ok(Some((work, pointer.project_path, pointer.untitled, false)))
    }

    fn read_recovery_summary(
        &self,
        project_id: Uuid,
    ) -> NativeResult<Option<(AutosaveSummary, PathBuf, bool)>> {
        let pointer = self.read_pointer(project_id)?;
        if pointer.legacy.is_some()
            && let Some(summary) = self.legacy_recovery_summary(project_id)?
        {
            if summary.project_id != project_id {
                return Err(
                    "The recovered edits belong to another project. The originals remain on disk."
                        .into(),
                );
            }
            return Ok(Some((summary, pointer.project_path, false)));
        }
        if !pointer.project_path.exists() {
            self.remove_pointer(project_id);
            return Ok(None);
        }
        let Some(summary) =
            desegnos_storage::read_autosave_summary(&pointer.project_path).map_err(message)?
        else {
            return Ok(None);
        };
        if pointer.legacy.as_ref().and_then(|legacy| legacy.discarded)
            == Some((summary.revision, summary.created_at))
        {
            return Ok(None);
        }
        if summary.project_id != project_id {
            return Err(
                "The session record and project identity disagree. The originals remain on disk."
                    .into(),
            );
        }
        Ok(Some((summary, pointer.project_path, pointer.untitled)))
    }

    fn recovery_error_label(&self, project_id: Uuid) -> String {
        match self.read_pointer(project_id) {
            Ok(pointer) if !pointer.untitled => pointer
                .project_path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| "Saved project".into()),
            _ => "Untitled project".into(),
        }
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
                    errors.push(format!("{}: {error}", self.recovery_error_label(project_id)));
                    continue;
                }
            };
            match self.read_recovery_summary(project_id) {
                Ok(Some((summary, path, untitled))) => {
                    let modified = fs::metadata(&path)
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    candidates.push(RecoveryCandidate {
                        info: RecoveryInfo {
                            project_id,
                            name: summary.name,
                            revision: summary.revision,
                            saved_path: (!untitled).then(|| path.to_string_lossy().into_owned()),
                            edited_at_ms: summary.created_at.max(0).try_into().unwrap_or(u64::MAX),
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
                Err(error) => {
                    errors.push(format!("{}: {error}", self.recovery_error_label(project_id)));
                }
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
                        .is_some_and(|page| page.sizes.iter().all(|size| size.elements().is_empty()))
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
                .map(|f| desegnos_storage::display_path(f.path())),
            active_alternative: self.active.as_ref().and_then(|open| open.alternative.clone()),
            request_owner: self.active.as_ref().and_then(|open| open.request_owner.as_ref().map(|(_, id)| *id)),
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
            recovery_error: self.displayed_recovery_error(),
            open_projects: self.open_projects(),
            any_dirty: self.parked.iter().any(OpenProject::dirty) || self.active_dirty(),
        }
    }

    pub(crate) fn data_directory(&self) -> &Path {
        &self.directory
    }

    fn displayed_recovery_error(&self) -> Option<String> {
        self.active
            .as_ref()
            .and_then(|open| open.save_recovery_error.as_ref())
            .or(self.autosave_error.as_ref())
            .or(self.recovery_error.as_ref())
            .cloned()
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
        if self.active.is_none() {
            crate::canvas_capture::shutdown_warm_cef_pool();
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

    fn unpark(&mut self, mut project: OpenProject) {
        if project.untitled {
            let _ = project.ensure_checkpoint_queue();
        }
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

    fn open_file_tab(&mut self, path: &Path, discard_recovery: bool) -> OpenResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        if path.is_dir()
            && let Some(file_path) = desegnos_storage::project_in_folder(path).map_err(message)?
        {
            return self.open_file_tab(&file_path, discard_recovery);
        }
        self.open_path(path, discard_recovery)
    }

    fn open_path(&mut self, path: &Path, discard_recovery: bool) -> OpenResult<()> {
        self.open_path_with_layout_migration(path, discard_recovery, document_cutover_probe(), true)
    }

    #[cfg(test)]
    fn open_path_with_document_conversion(
        &mut self, path: &Path, discard_recovery: bool, convert: bool,
    ) -> OpenResult<()> {
        self.open_path_with_layout_migration(path, discard_recovery, convert, false)
    }

    fn open_path_with_layout_migration(
        &mut self, path: &Path, discard_recovery: bool, required: bool, allow_native: bool,
    ) -> OpenResult<()> {
        let canonical = path
            .canonicalize()
            .map_err(|e| ProjectOpenError::Message(desegnos_storage::humanize_io_error(&e)))?;
        for open in self.active.iter().chain(&self.parked) {
            if let Some(file) = &open.file
                && file.matches_open_path(&canonical).map_err(message)?
            {
                return self
                    .switch_to(open.session.project().id)
                    .map_err(Into::into);
            }
        }

        let file = ProjectDatabase::open_preserving_checkpoint(path).map_err(message)?;
        let id = file.project_id().map_err(message)?;
        if let Some(open) = self
            .active
            .iter()
            .chain(&self.parked)
            .find(|open| open.session.project().id == id)
        {
            let original = open.file.as_ref().map_or_else(
                || "the original".into(),
                |file| desegnos_storage::display_path(file.path()),
            );
            return Err(format!(
                "Cannot open {} while {original} is open. They have the same project ID. Save or discard any changes, close the original, then open the copy again.",
                desegnos_storage::display_path(file.path())
            ).into());
        }

        let LoadedProject {
            project,
            source_manifest,
            ..
        } = file.load().map_err(message)?;
        self.require_document_layouts(&project)?;
        if !self.allow_legacy_fixtures && source_manifest.is_some() {
            return Err(LEGACY_LAYOUT_ERROR.into());
        }
        let revision = project.revision;
        let convert = LayoutOpenMigration::choose(&project, required, allow_native);
        let source_manifest = if convert.wanted() {
            Some(file_migration_anchor(&file, source_manifest)?)
        } else if source_manifest.is_none()
            && let Ok(pointer) = self.read_pointer(id)
            && pointer.project_path == file.path()
            && !pointer.untitled
            && let Some(recorded) = pointer.legacy
        {
            let anchor = file_migration_anchor(&file, None)?;
            (recorded.base_manifest == anchor).then_some(anchor)
        } else {
            source_manifest
        };
        self.open_tab(|state| {
            state.start_with_recovery(
                project,
                file,
                revision,
                discard_recovery,
                false,
                source_manifest,
                convert,
            )?;
            state.remember_recent(false);
            Ok(())
        })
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
        file: ProjectDatabase,
        saved_revision: u64,
        discard_recovery: bool,
        untitled: bool,
        migration: Option<String>,
        convert: LayoutOpenMigration,
    ) -> OpenResult<()> {
        let mut discarded = false;
        let mut remove_private = false;
        let mut remove_saved_autosave = false;
        let mut legacy = migration.map(|base_manifest| LegacyRecovery {
            base_manifest,
            discarded: None,
        });
        let ownership = self
            .acquire_ownership(project.id)?
            .ok_or("This project is already active in another Desegnos window.")?;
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
                remove_private = true;
            }
            if sidecar.is_some() {
                if !discard_recovery {
                    return Err(ProjectOpenError::Recovery {
                        code: "pendingRecovery",
                        project_id: project.id,
                        path: file.path().to_path_buf(),
                    });
                }
                remove_private = true;
                discarded = true;
            }
        } else if let Some(work) = self.legacy_recovery_work(project.id)? {
            if work.project == project
                && self
                    .read_pointer(project.id)
                    .is_ok_and(|pointer| pointer.project_path == file.path())
            {
                remove_private = true;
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
                    remove_saved_autosave = true;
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
        let project = convert.project(project).map_err(message)?;
        self.require_document_layouts(&project)?;
        if remove_private {
            remove_project_files(&self.legacy_work_path(project.id)).map_err(message)?;
        }
        if remove_saved_autosave {
            file.discard_autosave().map_err(message)?;
            self.remove_pointer(project.id);
        }
        if legacy.is_none() {
            file.configure_close_checkpoint(true).map_err(message)?;
        }
        let result = self.activate(
            project,
            Some(file),
            Some(saved_revision),
            &mut Some(ownership),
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
        self.require_document_layouts(&project)?;
        let session = Session::new(project).map_err(message)?;
        let id = session.project().id;
        let (stamp, alternative) = match file.as_ref() {
            Some(file) => {
                let (stamp, branch) = file.stamp_with_branch().map_err(message)?;
                (Some(stamp), Some(branch))
            }
            None => (None, None),
        };
        if let Some(file) = file.as_ref().or_else(|| self.file()) {
            self.write_pointer_with_legacy(id, file.path(), untitled, legacy.clone())?;
        }
        if !self.order.contains(&id) {
            self.order.push(id);
        }
        let previous = self.active.take();
        let (previous_file, previous_stamp, previous_alternative, previous_ownership) = previous
            .map(|open| (open.file, open.stamp, open.alternative, open.ownership))
            .unwrap_or_default();
        let has_file = file.is_some();
        let mut open = OpenProject {
            session,
            save_recovery_error: None,
            file: file.or(previous_file),
            legacy: legacy.map(|recovery| LegacyWork {
                recovery,
                path: self.legacy_work_path(id),
                file: None,
            }),
            stamp: if has_file { stamp } else { previous_stamp },
            alternative: if has_file { alternative } else { previous_alternative },
            request_owner: None,
            ownership: ownership.take().or(previous_ownership),
            saved_revision,
            untitled,
            last_autosave: None,
            pending_checkpoint: None,
            checkpoints: None,
            prepared: None,
            pending_save: None,
        };
        load_request_owner(&self.directory, &mut open, None, false);
        if open.untitled {
            open.ensure_checkpoint_queue()?;
        }
        self.active = Some(open);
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
        let now = desegnos_storage::project_db::now_millis();
        let result = if open.untitled {
            schedule_untitled_autosave(open, now)
        } else {
            autosave_open(open, now)
        };
        match result {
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

    pub(super) fn close_for_shutdown(&mut self) {
        self.active = None;
        self.parked.clear();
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

    fn finish_save(&mut self, project: &Project, saved: Option<VersionSummary>) {
        let file = self.file().expect("a committed save has a file");
        let saved = match saved {
            Some(summary) => Ok((
                FileStamp { project_id: project.id, version: summary.id },
                summary.branch,
            )),
            None => file.stamp_with_branch(),
        };
        let (stamp, alternative, verification_error) = match saved {
            Ok((stamp, branch)) => (Some(stamp), Some(branch), None),
            Err(error) => {
                eprintln!("Could not check the version after saving: {error}");
                let warning = "Project saved, but its version could not be checked. Close and reopen it before editing.";
                (None, None, Some(warning.into()))
            }
        };
        let pointer_error = self
            .write_pointer(project.id, file.path(), false)
            .err()
            .map(|error| {
                eprintln!("Could not update the recovery record after saving: {error}");
                "Project saved, but crash recovery was not updated. Save again to retry.".into()
            });
        let active = self.active.as_mut().expect("active project");
        active.stamp = stamp;
        active.alternative = alternative;
        active.save_recovery_error = verification_error.or(pointer_error);
        if !active.untitled {
            load_request_owner(&self.directory, active, None, false);
        }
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
        active.session.take_version_labels();
        self.autosave_error = None;
        self.remember_recent(true);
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
        let saved = match destination {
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
                    active.checkpoints = None;
                }
                let file = self.file().ok_or_else(|| {
                    SaveFailure::new(SaveFailureKind::Io, "Choose a project file first.")
                })?;
                let stamp = self.active.as_ref().and_then(|open| open.stamp.as_ref())
                    .ok_or_else(|| SaveFailure::new(
                        SaveFailureKind::Io,
                        "Close and reopen the project before saving it again.",
                    ))?;
                if let Some(legacy) = self.active.as_ref().and_then(|open| open.legacy.as_ref()) {
                    Some(file.save_checked_with_private_history(
                        project,
                        Some(stamp),
                        labels,
                        label,
                        now,
                        legacy.file.as_ref(),
                        Some(&legacy.recovery.base_manifest),
                    )?)
                } else {
                    Some(file.save_checked(project, Some(stamp), labels, label, now)?)
                }
            }
            SaveDestination::New(path) => {
                let active = self.active.as_mut().expect("active project");
                active
                    .flush_checkpoints()
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
                let (file, saved) = if !active.untitled
                    && let Some(source) = active.file.as_ref()
                {
                    let (file, summary) = ProjectDatabase::create_preserving_history(
                        &path,
                        source,
                        project,
                        labels,
                        label,
                        now,
                        active.private_history(),
                    )
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
                    (file, Some(summary))
                } else if let Some(source) = active.private_history() {
                    let file = ProjectDatabase::create_with_private_history(&path, project, now, source)
                        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
                    (file, None)
                } else {
                    let file = ProjectDatabase::create(&path, project, now)
                        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?;
                    (file, None)
                };
                active.checkpoints = None;
                active.file = Some(file);
                saved
            }
            SaveDestination::Existing(path) => {
                let active = self.active.as_mut().expect("active project");
                active
                    .flush_checkpoints()
                    .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error))?;
                let file = ProjectDatabase::open(&path).map_err(|error| {
                    SaveFailure::new(SaveFailureKind::Unreadable, error.to_string())
                })?;
                let saved = if let Some(source) = active.private_history() {
                    file.save_checked_with_private_history(
                        project, None, labels, label, now, Some(source), None,
                    )?
                } else if checked {
                    file.save_checked(project, None, labels, label, now)?
                } else {
                    file.save(project, labels, label, now)
                        .map_err(|error| SaveFailure::new(SaveFailureKind::Io, error.to_string()))?
                };
                active.checkpoints = None;
                active.file = Some(file);
                Some(saved)
            }
        };
        self.finish_save(project, saved);
        Ok(())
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
        let legacy_fixture = desegnos_core::LEGACY_LAYOUT_FIXTURES && cfg!(debug_assertions)
            && std::env::var_os("DESEGNOS_QA_LEGACY_NEW").is_some_and(|flag| flag == "1");
        self.create_untitled_with_document_conversion(appearance, template, !legacy_fixture)
    }

    fn create_untitled_with_document_conversion(
        &mut self,
        appearance: Appearance,
        template: CanvasTemplate,
        convert: bool,
    ) -> NativeResult<()> {
        let name = self.next_untitled_name(template);
        let project = if convert {
            Project::untitled_document(name, appearance, template)
        } else {
            Project::untitled(name, appearance, template)
        }.map_err(message)?;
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
                .start_with_recovery(project, file, revision, false, true, None, LayoutOpenMigration::None)
                .map_err(String::from)
        })
    }

    fn finish_untitled_save(&mut self, project: &Project) {
        if self.is_untitled() {
            let open = self.active.as_mut().expect("active project");
            let from = open.request_key();
            open.untitled = false;
            load_request_owner(&self.directory, open, Some(from), false);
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
        let labels = self.session().expect("active project").version_labels().to_vec();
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
        if save_as {
            self.switch_guard.ensure_switch_allowed().map_err(|_| {
                "Wait for the active AI request to finish, or cancel it before using Save As."
                    .to_owned()
            })?;
        }
        self.invalidate_pending_save();
        let labels = self.session().expect("active project").version_labels().to_vec();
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
        let saved = {
            let active = self.active.as_mut().expect("active project");
            active.open_private_history()?;
            active.flush_checkpoints()?;
            active.checkpoints = None;
            match &pending.destination {
                SaveDestination::Current => {
                    let file = active.file.as_ref().ok_or("Choose a project file first.")?;
                    Some(file.save_replacing_with_private_history(
                        &project,
                        &observed,
                        pending.save_as,
                        &pending.labels,
                        pending.label.as_deref(),
                        now,
                        active.legacy.as_ref().and_then(|legacy| legacy.file.as_ref()),
                    )
                    .map_err(|failure| failure.message)?)
                }
                SaveDestination::New(path) => {
                    let (file, saved) = if !active.untitled
                        && let Some(source) = active.file.as_ref()
                    {
                        let (file, summary) = ProjectDatabase::create_preserving_history(
                            path,
                            source,
                            &project,
                            &pending.labels,
                            pending.label.as_deref(),
                            now,
                            active.private_history(),
                        )
                        .map_err(message)?;
                        (file, Some(summary))
                    } else if let Some(source) = active.private_history() {
                        let file = ProjectDatabase::create_with_private_history(path, &project, now, source)
                            .map_err(message)?;
                        (file, None)
                    } else {
                        let file = ProjectDatabase::create(path, &project, now).map_err(message)?;
                        (file, None)
                    };
                    active.checkpoints = None;
                    active.file = Some(file);
                    saved
                }
                SaveDestination::Existing(path) => {
                    let file = ProjectDatabase::open(path).map_err(message)?;
                    let history_source = (!active.untitled).then_some(active.file.as_ref()).flatten();
                    let saved = file.save_replacing_preserving_history(
                        &project,
                        &observed,
                        true,
                        &pending.labels,
                        pending.label.as_deref(),
                        now,
                        history_source,
                        active.private_history(),
                    )
                    .map_err(|failure| failure.message)?;
                    active.checkpoints = None;
                    active.file = Some(file);
                    Some(saved)
                }
            }
        };
        self.finish_save(&project, saved);
        self.finish_untitled_save(&project);
        Ok(SaveProjectOutcome::Saved {
            workspace: Box::new(self.view()),
        })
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
        let (_, path, untitled, _) = self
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
        self.open_tab(|state| state.recover_inner(project_id, document_cutover_probe(), true))
    }

    #[cfg(test)]
    fn recover_with_document_conversion(
        &mut self, project_id: Option<Uuid>, convert: bool,
    ) -> NativeResult<()> {
        self.open_tab(|state| state.recover_inner(project_id, convert, false))
    }

    fn recover_inner(&mut self, project_id: Option<Uuid>, required: bool, allow_native: bool) -> NativeResult<()> {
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
        let (work, path, untitled, from_private_timeline) = match self.read_recovery(project_id) {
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
        let file = ProjectDatabase::open_preserving_checkpoint(&path).map_err(message)?;
        let loaded = file.load().map_err(message)?;
        self.require_document_layouts(&loaded.project)?;
        self.require_document_layouts(&work.project)?;
        if !self.allow_legacy_fixtures && loaded.source_manifest.is_some() {
            return Err(LEGACY_LAYOUT_ERROR.into());
        }
        let saved_revision = Some(loaded.project.revision);
        let convert = if from_private_timeline && !required {
            LayoutOpenMigration::None
        } else {
            LayoutOpenMigration::choose(&work.project, required && !untitled, allow_native && !untitled)
        };
        let saved_manifest = if convert.wanted() {
            Some(file_migration_anchor(&file, loaded.source_manifest)?)
        } else {
            loaded.source_manifest
        };
        let legacy = match self.read_pointer(project_id)?.legacy {
            Some(old) => {
                if old.base_manifest != file_migration_anchor(&file, saved_manifest)? {
                    if loaded.project == work.project {
                        self.activate(
                            loaded.project,
                            Some(file),
                            saved_revision,
                            &mut Some(ownership),
                            untitled,
                            None,
                        )?;
                        if let Err(error) = remove_project_files(&self.legacy_work_path(project_id)) {
                            eprintln!("Could not remove the committed layout recovery: {error}");
                        }
                        return Ok(());
                    }
                    return Err("The project was saved in another session after these edits. The recovery and original both remain on disk.".into());
                }
                Some(old)
            }
            None => saved_manifest.map(|base_manifest| LegacyRecovery { base_manifest, discarded: None }),
        };
        let recovered = convert.project(work.project).map_err(message)?;
        let recovered = if untitled && allow_native {
            desegnos_core::ensure_project_document_data_d_hooks(&recovered).unwrap_or(recovered)
        } else {
            recovered
        };
        if legacy.is_none() {
            file.configure_close_checkpoint(true).map_err(message)?;
        }
        self.activate(
            recovered,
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
    app: AppHandle,
    state: WorkspaceState<'_>,
    name: String,
    path: Option<PathBuf>,
    label: Option<String>,
) -> Result<SaveProjectOutcome, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation.run(
        || -> NativeResult<SaveProjectOutcome> {
            let (outcome, rebind) = {
                let mut state = state.locked();
                if !state.is_untitled() {
                    return Err("This project already has a file. Use Save instead.".into());
                }
                let old_owner = state.request_owner().ok();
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
                let outcome = state.save_untitled_checked(&project, path, label)?;
                let rebind = if matches!(outcome, SaveProjectOutcome::Saved { .. })
                    && let Some(prev_owner) = old_owner
                    && let (Ok(new_owner), Ok(new_scope), Ok(saved_project)) = (
                        state.request_owner(),
                        state.inline_edit_scope(),
                        state.project(),
                    ) {
                    Some((
                        project.id,
                        prev_owner,
                        new_owner,
                        new_scope,
                        saved_project.revision,
                    ))
                } else {
                    None
                };
                (outcome, rebind)
            };
            if let Some((project_id, prev_owner, new_owner, new_scope, saved_revision)) = rebind {
                let inline = app.state::<Mutex<crate::inline_edit::InlineEditState>>();
                inline.locked().rebind_owner(
                    project_id,
                    prev_owner,
                    new_owner,
                    new_scope,
                    Some(saved_revision),
                );
            }
            Ok(outcome)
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
            let picked = crate::host::async_runtime::spawn_blocking(move || {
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
    app: AppHandle,
    state: WorkspaceState<'_>,
    project_id: Option<Uuid>,
    discard: bool,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<WorkspaceView> {
        let (view, closed) = {
            let mut state = state.locked();
            let closed = project_id.or_else(|| state.session().map(|session| session.project().id));
            state.close_tab(project_id, discard)?;
            if let Some(id) = closed {
                app.state::<Mutex<crate::export::ExportService>>()
                    .locked().evict_closed_project(id);
            }
            (state.view(), closed)
        };
        if let Some(id) = closed {
            crate::inline_edit::close_project(&app, id);
        }
        Ok(view)
    })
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

enum HistoryArtworkSource {
    DocumentOnly,
    AllDocument,
    Mixed(Vec<(Uuid,Uuid)>),
}

impl HistoryArtworkSource {
    fn current(project: &Project, allow_legacy_fixtures: bool) -> Self {
        if !allow_legacy_fixtures {
            return Self::DocumentOnly;
        }
        if project.has_only_document_layouts() { return Self::AllDocument; }
        Self::Mixed(project.pages.iter().flat_map(|page| page.sizes.iter()
            .filter(|layout| layout.document_source().is_some()).map(|layout| (page.id,layout.id))).collect())
    }

    fn prepare(&self, project: Project) -> desegnos_core::Result<(Project,bool)> {
        match self {
            Self::DocumentOnly if !project.pages.is_empty() && !project.has_only_document_layouts() => {
                Err(desegnos_core::Error(LEGACY_LAYOUT_ERROR.into()))
            }
            Self::AllDocument if !project.has_only_document_layouts() => {
                Ok((desegnos_core::prepare_document_projects(&project)?,true))
            }
            Self::Mixed(layouts) => {
                let matching:Vec<_>=layouts.iter().copied().filter(|&(page,size)|
                    project.page(page).ok().and_then(|page| page.size(size))
                        .is_some_and(|layout| layout.document_source().is_none())).collect();
                if matching.is_empty() { return Ok((project,false)); }
                Ok((desegnos_core::prepare_document_layouts(&project,&matching)?,true))
            }
            _ => Ok((project,false)),
        }
    }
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

    fn require_no_pending_layout_edits(&self) -> NativeResult<()> {
        if let Some(active) = self.active.as_ref()
            && let Some(legacy) = active.legacy.as_ref()
            && (active.dirty() || legacy.file.is_some() || legacy.path.exists()
                || active.pending_checkpoint.is_some() || active.checkpoints.is_some())
        {
            return Err("Save the layout upgrade before changing saved version history.".into());
        }
        Ok(())
    }

    fn save_before_switch(&mut self) -> NativeResult<()> {
        self.require_no_pending_layout_edits()?;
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

    fn ensure_branch_or_history_mutation_allowed(&self) -> NativeResult<()> {
        self.switch_guard.ensure_switch_allowed()?;
        self.session()
            .ok_or("Create or open a project first.")?
            .check_restore_allowed()
            .map_err(message)?;
        Ok(())
    }

    fn switch_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.ensure_branch_or_history_mutation_allowed()?;
        self.require_no_pending_layout_edits()?;
        let active = self.active.as_mut().ok_or("Save this project first.")?;
        if active.untitled {
            return Err("Save this project before switching alternatives.".into());
        }
        if active.alternative.as_deref() == Some(name) {
            return Ok(());
        }
        let dirty = active.dirty();
        if dirty
            && (active.pending_checkpoint.is_some()
                || active.checkpoints.as_ref().is_some_and(|queue| queue.status().pending))
        {
            active.file.as_ref().ok_or("Save this project first.")?
                .validate_alternative(name).map_err(message)?;
            active.flush_checkpoints()?;
        }
        let active = self.active.as_ref().expect("active project");
        let file = active.file.as_ref().ok_or("Save this project first.")?;
        let expected = active.stamp.as_ref().ok_or("The saved version is missing.")?;
        let source = file.path();
        let id = active.session.project().id;
        let snapshot = dirty.then(|| (active.session.project(), active.session.version_labels()));
        let mut previous_pointer = None;
        let from_upgrade = active.legacy.is_some();
        let history_source=HistoryArtworkSource::current(active.session.project(), self.allow_legacy_fixtures);
        let switched = file.switch_branch_with_manifest(name, Some(expected), snapshot, |loaded, stamp, manifest| {
            if !self.allow_legacy_fixtures && loaded.source_manifest.is_some() {
                return Err(desegnos_core::Error(LEGACY_LAYOUT_ERROR.into()));
            }
            let (project,converted)=history_source.prepare(loaded.project)?;
            let source_manifest=if converted { Some(manifest) } else { loaded.source_manifest };
            let session = Session::new(project)?;
            let legacy = source_manifest.map(|base_manifest| LegacyWork {
                recovery: LegacyRecovery { base_manifest, discarded: None },
                path: self.legacy_work_path(id),
                file: None,
            });
            if from_upgrade || legacy.is_some() {
                let pointer = self.read_pointer(id).map_err(desegnos_core::Error)?;
                if pointer.project_path != source || pointer.untitled {
                    return Err(desegnos_core::Error(
                        "The recovery record changed. Save the current alternative before switching.".into(),
                    ));
                }
                previous_pointer = Some(pointer);
                self.write_pointer_with_legacy(id, source, false, legacy.as_ref().map(|work| work.recovery.clone()))
                    .map_err(desegnos_core::Error)?;
            }
            Ok((loaded.branch, session, stamp, legacy))
        });
        let (branch, session, stamp, legacy) = match switched {
            Ok(switched) => switched,
            Err(error) => {
                if let Some(pointer) = previous_pointer
                    && let Err(restore) = self.write_pointer_with_legacy(
                        id,
                        &pointer.project_path,
                        pointer.untitled,
                        pointer.legacy,
                    )
                {
                    return Err(format!("{error}; could not restore the recovery record: {restore}"));
                }
                return Err(message(error));
            }
        };
        let saved_revision = session.project().revision;
        let active = self.active.as_mut().expect("active project");
        active.alternative = Some(branch);
        active.session = session;
        if legacy.is_some() {
            active.save_recovery_error = None;
        }
        active.legacy = legacy;
        active.checkpoints = None;
        active.pending_checkpoint = None;
        active.saved_revision = Some(saved_revision);
        active.stamp = Some(stamp);
        load_request_owner(&self.directory, active, None, false);
        active.last_autosave = None;
        active.prepared = None;
        active.invalidate_pending_save();
        self.autosave_error = None;
        if dirty {
            self.remember_recent(true);
        }
        self.refresh_recoveries();
        Ok(())
    }

    fn create_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.ensure_branch_or_history_mutation_allowed()?;
        if self.is_untitled() {
            return Err("Save this project to track versions and alternatives.".into());
        }
        self.save_before_switch()?;
        let file = self
            .saved_file()
            .ok_or("Save this project to track versions and alternatives.")?;
        let branch = file.create_branch(name).map_err(message)?;
        let stamp = file.stamp().map_err(message)?;
        let active = self.active.as_mut().expect("active project");
        active.alternative = Some(branch);
        active.stamp = Some(stamp);
        active.saved_revision = Some(active.session.project().revision);
        load_request_owner(&self.directory, active, None, true);
        Ok(())
    }

    fn rename_alternative(&mut self, from: &str, to: &str) -> NativeResult<()> {
        self.ensure_branch_or_history_mutation_allowed()?;
        if self.is_untitled() {
            return Err("Save this project to track versions and alternatives.".into());
        }
        self.require_no_pending_layout_edits()?;
        self.active
            .as_mut()
            .ok_or("Create or open a project first.")?
            .flush_checkpoints()?;
        let file = self
            .saved_file()
            .ok_or("Save this project to track versions and alternatives.")?;
        let branch = file.rename_branch(from, to).map_err(message)?;
        let source = crate::request_log::OwnerKey::saved(file.path(), from);
        let destination = crate::request_log::OwnerKey::saved(file.path(), &branch);
        let active = self.active.as_mut().expect("active project");
        if active.alternative.as_deref() == Some(from) {
            active.alternative = Some(branch);
            load_request_owner(&self.directory, active, Some(source), false);
        } else if let Err(error) = crate::request_log::move_owner(
            &self.directory, active.session.project().id, Some(source), destination,
        ) {
            eprintln!("Could not move requests for this alternative: {error}");
        }
        Ok(())
    }

    fn delete_alternative(&mut self, name: &str) -> NativeResult<()> {
        self.ensure_branch_or_history_mutation_allowed()?;
        if self.is_untitled() {
            return Err("Save this project to track versions and alternatives.".into());
        }
        self.require_no_pending_layout_edits()?;
        self.active
            .as_mut()
            .ok_or("Create or open a project first.")?
            .flush_checkpoints()?;
        let file = self
            .saved_file()
            .ok_or("Save this project to track versions and alternatives.")?;
        let history = file.history().map_err(message)?;
        if history.branch == name {
            self.switch_alternative(&history.primary_branch)?;
        }
        let file = self
            .saved_file()
            .ok_or("Save this project to track versions and alternatives.")?;
        file.delete_branch(name).map_err(message)?;
        self.active.as_mut().expect("active project").stamp = Some(file.stamp().map_err(message)?);
        Ok(())
    }

    fn restore_version(&mut self, version: i64) -> NativeResult<()> {
        self.ensure_branch_or_history_mutation_allowed()?;
        if self.is_untitled() {
            return Err("Save this project to track versions and alternatives.".into());
        }
        self.require_no_pending_layout_edits()?;
        let active = self
            .active
            .as_mut()
            .ok_or("Create or open a project first.")?;
        let restoring_upgrade = active.legacy.is_some();
        active.flush_checkpoints()?;
        active.checkpoints = None;
        active.pending_checkpoint = None;
        let history_source=HistoryArtworkSource::current(active.session.project(), self.allow_legacy_fixtures);
        let file = self
            .saved_file()
            .ok_or("Save this project to track versions and alternatives.")?;
        let restored = file
            .restore_with(version, desegnos_storage::project_db::now_millis(), |project| {
                history_source.prepare(project).map(|(restored,_)| restored)
            })
            .map_err(message)?;
        let stamp = file.stamp().map_err(message)?;
        let session = self
            .session_mut()
            .ok_or("Create or open a project first.")?;
        session.restore(restored).map_err(message)?;
        if restoring_upgrade {
            let project = session.project().clone();
            self.finish_save(&project, None);
            self.invalidate_pending_save();
            return Ok(());
        }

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
        state.execute_manual_document_edit(revision, command, None).map(|_| ())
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
        let delta = state.execute_manual_document_edit(revision, command, page)?;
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
            let picked = crate::host::async_runtime::spawn_blocking(move || {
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
    let picked = crate::host::async_runtime::spawn_blocking(move || {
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
            let (project, choose_path, old_owner) = {
                let mut state = state.locked();
                let project = state.project()?.clone();
                if save_as && !state.is_untitled() {
                    state.switch_guard.ensure_switch_allowed().map_err(|_| {
                        "Wait for the active AI request to finish, or cancel it before using Save As."
                            .to_owned()
                    })?;
                }
                let old_owner = state.request_owner().ok();
                state.invalidate_pending_save();
                (project, save_as, old_owner)
            };
            let picked = if choose_path {
                let suggested = format!(
                    "{}.desegnos",
                    desegnos_storage::sanitize_project_name(&project.name)
                );
                let Some(path) = choose_save_path(app.clone(), suggested).await? else {
                    return Ok(SaveProjectOutcome::Cancelled);
                };
                Some(path)
            } else {
                None
            };
            let (outcome, rebind) = {
                let mut state = state.locked();
                if let Some(session) = state.session_mut() {
                    session.end_history_step();
                }
                state.check_snapshot(&project)?;
                let picked = copy_destination(picked)?;
                let outcome = state.save_snapshot_checked(&project, picked, choose_path, label)?;
                let rebind = if choose_path
                    && matches!(outcome, SaveProjectOutcome::Saved { .. })
                    && let Some(prev_owner) = old_owner
                    && let (Ok(new_owner), Ok(new_scope), Ok(saved_project)) = (
                        state.request_owner(),
                        state.inline_edit_scope(),
                        state.project(),
                    ) {
                    Some((prev_owner, new_owner, new_scope, saved_project.revision))
                } else {
                    None
                };
                (outcome, rebind)
            };
            if let Some((prev_owner, new_owner, new_scope, saved_revision)) = rebind {
                let inline = app.state::<Mutex<crate::inline_edit::InlineEditState>>();
                inline.locked().rebind_owner(
                    project.id,
                    prev_owner,
                    new_owner,
                    new_scope,
                    Some(saved_revision),
                );
            }
            Ok(outcome)
        })
        .await
}

pub async fn save_project_as_path(
    app: AppHandle,
    state: WorkspaceState<'_>,
    path: PathBuf,
    label: Option<String>,
) -> Result<SaveProjectOutcome, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::SaveLocation
        .run_async(async {
            let (project, old_owner) = {
                let mut state = state.locked();
                let project = state.project()?.clone();
                if !state.is_untitled() {
                    state.switch_guard.ensure_switch_allowed().map_err(|_| {
                        "Wait for the active AI request to finish, or cancel it before using Save As."
                            .to_owned()
                    })?;
                }
                let old_owner = state.request_owner().ok();
                state.invalidate_pending_save();
                (project, old_owner)
            };
            let (outcome, rebind) = {
                let mut state = state.locked();
                if let Some(session) = state.session_mut() {
                    session.end_history_step();
                }
                state.check_snapshot(&project)?;
                let target = if path.extension().is_none() {
                    path.with_extension("desegnos")
                } else {
                    path
                };
                if target
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_none_or(|ext| !desegnos_storage::PROJECT_FILE_EXTENSIONS.contains(&ext))
                {
                    return Err("Project files must use .desegnos.".into());
                }
                if let Some(parent) = target.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent).map_err(message)?;
                }
                let outcome = state.save_snapshot_checked(&project, Some(target), true, label)?;
                let rebind = if matches!(outcome, SaveProjectOutcome::Saved { .. })
                    && let Some(prev_owner) = old_owner
                    && let (Ok(new_owner), Ok(new_scope), Ok(saved_project)) = (
                        state.request_owner(),
                        state.inline_edit_scope(),
                        state.project(),
                    ) {
                    Some((prev_owner, new_owner, new_scope, saved_project.revision))
                } else {
                    None
                };
                (outcome, rebind)
            };
            if let Some((prev_owner, new_owner, new_scope, saved_revision)) = rebind
                && let Some(inline) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>()
            {
                inline.locked().rebind_owner(
                    project.id,
                    prev_owner,
                    new_owner,
                    new_scope,
                    Some(saved_revision),
                );
            }
            Ok(outcome)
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
        open_recent(&mut state.locked(), &path, discard_recovery.unwrap_or(false)).map_err(
            |error| match error {
                ProjectOpenError::Message(message) => RecentProjectOpenError::from(message).into(),
                error => error,
            },
        )
    })
}

fn open_recent(
    state: &mut Workspace,
    path: &Path,
    discard_recovery: bool,
) -> OpenResult<WorkspaceView> {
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
        let missing = matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        );
        let detail = if missing {
            "The file could not be found. It may have been moved or deleted.".to_owned()
        } else {
            desegnos_storage::humanize_io_error(&error)
        };
        return Err(RecentProjectOpenError {
            missing,
            message: format!(
                "Could not open this recent project ({}): {detail}",
                desegnos_storage::display_path(path)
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
        Ok(state.displayed_recovery_error())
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
            match state.saved_file() {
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
    command_view(state, |state| state.restore_version(version))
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
            if state.is_untitled() {
                return Err("Save this project to track versions and alternatives.".into());
            }
            state.require_saved_layout_upgrade()?;
            state.ensure_branch_or_history_mutation_allowed()?;
            let active = state
                .active
                .as_mut()
                .ok_or("Create or open a project first.")?;
            active.flush_checkpoints()?;
            active.checkpoints = None;
            active.pending_checkpoint = None;
            let file = state
                .saved_file()
                .ok_or("Save this project to track versions and alternatives.")?;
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

    fn fixture_workspace(directory: std::path::PathBuf) -> Result<Workspace, Box<dyn std::error::Error>> {
        Workspace::from_directory(directory, true)
    }

    fn file_open_fixture(label: &str) -> (std::path::PathBuf, Workspace, Project) {
        let directory =
            std::env::temp_dir().join(format!("desegnos-open-{label}-{}", Uuid::new_v4()));
        let workspace = fixture_workspace(directory.join("app")).unwrap();
        let project = Project::new(
            "Original".into(),
            desegnos_core::Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        (directory.canonicalize().unwrap(), workspace, project)
    }

    fn rename_for_file_test(workspace: &mut Workspace, name: &str) {
        let revision = workspace.project().unwrap().revision;
        workspace
            .with_session(|session| {
                session.rename_project(revision, name.into())?;
                session.end_history_step();
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_distinct_same_id_copy_is_refused_without_switching_or_writing_either_file() {
        let (directory, mut workspace, project) = file_open_fixture("duplicate");
        let original_path = directory.join("Original.desegnos");
        let backup_path = directory.join("Backup.desegnos");
        drop(ProjectDatabase::create(&original_path, &project, 1).unwrap());
        std::fs::copy(&original_path, &backup_path).unwrap();
        let bytes = std::fs::read(&original_path).unwrap();
        workspace.open_file_tab(&original_path, false).unwrap();

        for discard_recovery in [false, true] {
            let error = workspace
                .open_file_tab(&backup_path, discard_recovery)
                .unwrap_err();
            let super::ProjectOpenError::Message(error) = error else {
                panic!("expected a project identity collision");
            };
            assert!(error.contains("Backup.desegnos"));
            assert!(error.contains("Original.desegnos"));
            assert!(error.contains("close the original"));
            assert_eq!(workspace.file().unwrap().path(), original_path);
            assert_eq!(workspace.open_projects().len(), 1);
            assert_eq!(std::fs::read(&original_path).unwrap(), bytes);
            assert_eq!(std::fs::read(&backup_path).unwrap(), bytes);
        }

        workspace.close_tab(None, false).unwrap();
        workspace.open_file_tab(&backup_path, false).unwrap();
        assert_eq!(workspace.file().unwrap().path(), backup_path);
        assert_eq!(workspace.project().unwrap().id, project.id);
        rename_for_file_test(&mut workspace, "Changes to the backup only");
        let edited = workspace.project().unwrap().clone();
        workspace.save_snapshot(&edited, None).unwrap();
        drop(workspace);

        assert_eq!(std::fs::read(&original_path).unwrap(), bytes);
        assert_ne!(std::fs::read(&backup_path).unwrap(), bytes);
        let original = ProjectDatabase::open(&original_path).unwrap();
        let backup = ProjectDatabase::open(&backup_path).unwrap();
        assert_eq!(original.load().unwrap().project, project);
        assert_eq!(backup.load().unwrap().project, edited);
        drop((original, backup));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_committed_replacement_is_saved_even_if_the_recovery_record_cannot_be_updated() {
        use super::SaveProjectOutcome;

        let (directory, mut workspace, existing) = file_open_fixture("save-recovery-record");
        let path = directory.join("Existing.desegnos");
        drop(ProjectDatabase::create(&path, &existing, 1).unwrap());
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        rename_for_file_test(&mut workspace, "Replacement");
        let replacement = workspace.project().unwrap().clone();
        let private_path = workspace.untitled_path(replacement.id);
        let SaveProjectOutcome::Conflict { conflict } = workspace
            .save_untitled_checked(&replacement, path.clone(), None)
            .unwrap()
        else {
            panic!("a different project needs explicit replacement approval");
        };
        assert!(conflict.can_replace);

        let pointer = workspace.pointer_path(replacement.id);
        let backup = pointer.with_extension("test-backup");
        std::fs::rename(&pointer, &backup).unwrap();
        std::fs::create_dir(&pointer).unwrap();
        let SaveProjectOutcome::Saved { workspace: saved } =
            workspace.replace_save_conflict(conflict.token).unwrap()
        else {
            panic!("a committed replacement must report success");
        };
        assert_eq!(saved.project.as_ref(), Some(&replacement));
        assert_eq!(saved.path.as_deref(), path.to_str());
        assert!(!saved.dirty && !saved.untitled);
        assert!(saved.recovery_error.as_deref().unwrap().contains("crash recovery"));
        assert!(!private_path.exists());
        let file = workspace.file().unwrap();
        assert_eq!(file.load().unwrap().project, replacement);
        assert_eq!(workspace.active.as_ref().unwrap().stamp, Some(file.stamp().unwrap()));

        std::fs::remove_dir(&pointer).unwrap();
        std::fs::rename(backup, &pointer).unwrap();
        rename_for_file_test(&mut workspace, "Saved after repairing recovery");
        let edited = workspace.project().unwrap().clone();
        workspace.save_snapshot(&edited, None).unwrap();
        assert!(workspace.view().recovery_error.is_none());
        let pointer = workspace.read_pointer(edited.id).unwrap();
        assert_eq!(pointer.project_path, path);
        assert!(!pointer.untitled);
        drop(workspace);
        assert_eq!(ProjectDatabase::open(&path).unwrap().load().unwrap().project, edited);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn fresh_artwork_templates_start_with_only_document_layouts() {
        use desegnos_core::{CanvasTemplate, Command, ElementKind, Rect, empty_element};
        let (directory, mut workspace, _) = file_open_fixture("document-fresh");
        for template in [CanvasTemplate::Website, CanvasTemplate::AppScreen,
                         CanvasTemplate::SlideDeck, CanvasTemplate::SocialImage] {
            workspace.create_untitled(Appearance::Light, template).unwrap();
            let live = workspace.project().unwrap().clone();
            assert_eq!(live.template, template);
            assert!(live.has_only_document_layouts());
            assert_eq!(workspace.file().unwrap().load().unwrap().project, live);

            let page = &live.pages[0];
            let size = page.base_size_id();
            let element = empty_element(ElementKind::Box, Rect {
                x: 25., y: 40., width: 160., height: 90.,
            });
            let id = element.id;
            let next = live.apply(live.revision, Command::InsertElements {
                page_id: page.id, parent_id: None, size_id: Some(size), index: 0,
                elements: vec![element], picture_data_uri: None,
            }).unwrap();
            let authored = next.page(page.id).unwrap().size(size).unwrap().document_source().unwrap();
            assert!(authored.layer_index().unwrap().get(id).is_some());
            assert!(!authored.html.contains("data-desegnos-model"));
            for other in page.sizes.iter().filter(|other| other.id != size) {
                assert_eq!(next.page(page.id).unwrap().size(other.id), Some(other));
            }
        }
        workspace.create_untitled_with_document_conversion(Appearance::Light, CanvasTemplate::Website, false)
            .unwrap();
        assert!(!workspace.project().unwrap().has_only_document_layouts(), "the private legacy fixture constructor still makes original v15 artwork");
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_materializes_a_blank_old_layout_without_writing_the_file() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, Rect, empty_element};
        let (directory, mut workspace, original) = file_open_fixture("blank-old-doc");
        let page = original.home_page_id;
        let size = original.pages[0].base_size_id();
        assert!(original.pages[0].sizes[0].code().is_none());
        let file = directory.join("Blank old file.desegnos");
        drop(ProjectDatabase::create(&file, &original, 1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        let paint = CanvasDocument::for_editor_layout(&original, page, size).unwrap();
        workspace.open_path(&file, false).unwrap();
        let live = workspace.project().unwrap();
        let code = live.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(code.layer_index().unwrap().roots().is_empty());
        let current = CanvasDocument::for_editor_layout(live, page, size).unwrap();
        assert_eq!(current.css, paint.css);
        assert_eq!(current.js, paint.js);
        let revision = live.revision;
        let box_layer = empty_element(ElementKind::Box, Rect { x: 10., y: 20., width: 100., height: 80. });
        let id = box_layer.id;
        workspace.with_session(|session| session.execute(revision, Command::InsertElements {
            page_id: page, size_id: Some(size), parent_id: None, index: 0,
            elements: vec![box_layer], picture_data_uri: None,
        })).unwrap();
        assert!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap()
            .layer_index().unwrap().get(id).is_some());
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &code);
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn clean_open_upgrade_allows_alternatives_but_never_publishes_unsaved_artwork() {
        let (directory, mut workspace, old) = file_open_fixture("clean-upgrade-history");
        let path = directory.join("Old blank history.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let version = workspace.file().unwrap().stamp().unwrap().version;

        workspace.create_alternative("Discard").unwrap();
        workspace.switch_alternative("Main").unwrap();
        workspace.delete_alternative("Discard").unwrap();
        workspace.create_alternative("Temporary name").unwrap();
        workspace.rename_alternative("Temporary name", "Other").unwrap();
        assert_eq!(workspace.file().unwrap().load().unwrap().project, old);
        workspace.switch_alternative("Main").unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        assert_eq!(workspace.file().unwrap().load().unwrap().project, old);
        assert!(workspace.read_pointer(old.id).unwrap().legacy.is_some());

        workspace.restore_version(version).unwrap();
        let restored = workspace.file().unwrap().load().unwrap().project;
        assert!(restored.has_only_document_layouts());
        assert_eq!(workspace.project().unwrap().pages, restored.pages);
        assert!(!workspace.active_dirty());
        assert!(workspace.read_pointer(old.id).unwrap().legacy.is_none());

        workspace.switch_alternative("Other").unwrap();
        assert!(workspace.read_pointer(old.id).unwrap().legacy.is_some());
        workspace.switch_alternative("Main").unwrap();
        assert!(workspace.read_pointer(old.id).unwrap().legacy.is_none());
        workspace.switch_alternative("Other").unwrap();
        rename_for_file_test(&mut workspace, "Only in recovery");
        workspace.flush_recovery();
        let before = workspace.file().unwrap().stamp().unwrap();
        let clean_bytes = std::fs::read(&path).unwrap();
        assert!(workspace.switch_alternative("Main").is_err());
        assert!(workspace.restore_version(version).is_err());
        assert!(workspace.create_alternative("Do not save").is_err());
        assert!(workspace.rename_alternative("Other", "Renamed").is_err());
        assert!(workspace.delete_alternative("Other").is_err());
        assert_eq!(workspace.file().unwrap().stamp().unwrap(), before);
        assert_eq!(workspace.file().unwrap().load().unwrap().project, old);
        assert_eq!(workspace.project().unwrap().name, "Only in recovery");
        assert_eq!(std::fs::read(&path).unwrap(), clean_bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_converts_a_backed_authored_button_without_touching_the_saved_file() {
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-authored-doc");
        let page = legacy.home_page_id;
        let layout = legacy.pages[0].base_size_id();
        let mut button = desegnos_core::empty_element(desegnos_core::ElementKind::Button,
            desegnos_core::Rect { x: 220., y: 180., width: 160., height: 100. });
        button.text = "Ship it".into();
        let id = button.id;
        legacy.pages[0].sizes[0].legacy_elements_mut().push(button);
        let css = "#authored-button{position:absolute;left:220px;top:180px;width:160px;height:100px}";
        let js = "document.querySelector('#authored-button').onclick=()=>document.title='clicked';";
        legacy.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html: format!(r#"<main><button data-d="{id}" id="authored-button"><span>Ship it</span></button></main>"#),
            css: css.into(), js: js.into(),
        }.into()));
        let path = directory.join("Legacy authored.desegnos");
        drop(ProjectDatabase::create(&path, &legacy, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let current = workspace.project().unwrap();
        assert!(current.has_only_document_layouts());
        let code = current.page(page).unwrap().size(layout).unwrap().document_source().unwrap();
        assert!(code.html.contains("Ship it") && code.html.contains("authored-button"));
        assert!(code.layer_index().unwrap().get(id).is_some());
        assert_eq!(code.css, css);
        assert_eq!(code.js, js);
        drop(workspace);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_expands_mixed_slots_and_preserves_unpainted_artwork_for_recovery() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        for include_slot in [true, false] {
            let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-mixed-document");
            let page = legacy.home_page_id;
            let size = legacy.pages[0].base_size_id();
            let button = empty_element(ElementKind::Button, Rect { x:20., y:30., width:120., height:60. });
            let mut box_layer = empty_element(ElementKind::Box, Rect { x:210., y:80., width:124., height:86. });
            box_layer.style.fill = Some("#755dcc".into());
            let (button_id, box_id) = (button.id, box_layer.id);
            let slot = if include_slot {
                format!(r#"<template data-desegnos-model data-d="{box_id}"></template>"#)
            } else { String::new() };
            let script = "document.querySelector('#keep').onclick=()=>document.title='Mixed';";
            legacy.pages[0].sizes[0].replace_legacy_elements(vec![button, box_layer].into());
            legacy.pages[0].sizes[0].replace_file_code(Some(PageCode {
                html: format!(r#"<!doctype html><html><body><div class="desegnos-viewport"><main class="desegnos-page"><button data-d="{button_id}" id="keep">Styled UI</button>{slot}</main></div></body></html>"#),
                css: "#keep{position:absolute;left:20px;top:30px;width:120px;height:60px}".into(),
                js: script.into(),
            }.into()));
            let before = CanvasDocument::for_editor_layout(&legacy,page,size).unwrap();
            let path = directory.join("Old mixed project.desegnos");
            drop(ProjectDatabase::create(&path,&legacy,1).unwrap());
            let original = std::fs::read(&path).unwrap();
            workspace.open_path(&path,false).unwrap();
            let current = workspace.project().unwrap();
            let layout = current.page(page).unwrap().size(size).unwrap();
            if include_slot {
                let source = layout.document_source().expect("ordinary Open expands the historical slot");
                assert!(layout.elements().is_empty() && source.dormant_layers().is_empty());
                let index = source.layer_index().unwrap();
                assert!(index.get(button_id).is_some() && index.get(box_id).is_some());
                assert!(!source.html.contains("data-desegnos-model"));
                assert_eq!(source.js,script);
                assert_eq!(CanvasDocument::for_editor_layout(current,page,size).unwrap().css,before.css);
            } else {
                let old_source = layout.document_source().expect("ordinary Open keeps the unpainted layer as source").clone();
                assert!(layout.elements().is_empty());
                assert!(old_source.dormant_layers().contains_key(&box_id));
                assert!(old_source.layer_index().unwrap().get(box_id).is_none());
                assert_eq!(CanvasDocument::for_editor_layout(current,page,size).unwrap().css,before.css);
                let revision = current.revision;
                workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
                    page_id:page, patches:vec![ElementPatch {
                        id:box_id,size_id:Some(size),visible:Some(true),..Default::default()
                    }],
                })).unwrap();
                let restored = workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
                assert!(restored.dormant_layers().is_empty());
                assert!(restored.layer_index().unwrap().get(box_id).is_some());
                assert!(restored.css.contains("#755dcc"));
                workspace.with_session(Session::undo).unwrap();
                assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(),&old_source);
            }
            assert_eq!(std::fs::read(&path).unwrap(), original);
            drop(workspace);
            assert_eq!(std::fs::read(&path).unwrap(), original);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn ordinary_inert_author_template_keeps_observed_paint_and_recovered_source() {
        use desegnos_core::{CanvasDocument,Command,ElementKind,ElementPatch,PageCode,Rect,empty_element};
        let (directory,mut workspace,mut legacy)=file_open_fixture("observed-inert-author-template");
        let page=legacy.home_page_id;
        let size=legacy.pages[0].base_size_id();
        let button=empty_element(ElementKind::Button,Rect{x:25.,y:30.,width:150.,height:60.});
        let mut dormant=empty_element(ElementKind::Box,Rect{x:250.,y:80.,width:135.,height:80.});
        dormant.style.fill=Some("#2c9b67".into());
        let (button_id,dormant_id)=(button.id,dormant.id);
        let css="#keep{position:absolute;left:25px;top:30px;width:150px;height:60px;background:#20222c}template[data-desegnos-model]+#keep{background:#de2457}";
        let js="document.querySelector('#keep').dataset.inert=document.querySelector('template[data-desegnos-model]').getAttribute('data-desegnos-model');";
        let marker=format!(r#"<template data-desegnos-model="{dormant_id}"></template>"#);
        legacy.pages[0].sizes[0].replace_legacy_elements(vec![button,dormant].into());
        legacy.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<!doctype html><html><body><main>{marker}<button id="keep" data-d="{button_id}">Keep original</button></main></body></html>"#),
            css:css.into(),js:js.into(),
        }.into()));
        let before=CanvasDocument::for_editor_layout(&legacy,page,size).unwrap();
        let file=directory.join("Inert authored legacy.desegnos");
        drop(ProjectDatabase::create(&file,&legacy,1).unwrap());
        let original=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        let source=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap().clone();
        assert!(source.html.contains(&marker));
        assert!(source.dormant_layers().contains_key(&dormant_id));
        assert!(source.layer_index().unwrap().get(dormant_id).is_none());
        assert_eq!((source.css.as_str(),source.js.as_str()),(css,js));
        let after=CanvasDocument::for_editor_layout(workspace.project().unwrap(),page,size).unwrap();
        if crate::browser_capture::find_headless_browser().is_some() {
            let pixels=|doc:&CanvasDocument| image::load_from_memory(&crate::browser_capture::capture_html_to_png(
                &crate::browser_capture::CaptureInput{html:&doc.html,css:&doc.css,js:&doc.js,assets:&doc.assets,width:800,height:600,scale:1.}
            ).unwrap()).unwrap().to_rgba8();
            assert_eq!(pixels(&before),pixels(&after),"inert authored marker must retain exact visible pixels");
        }
        assert_eq!(std::fs::read(&file).unwrap(),original);
        workspace.save_snapshot(&workspace.project().unwrap().clone(),None).unwrap();
        drop(workspace);
        let mut workspace=fixture_workspace(directory.join("app")).unwrap();
        workspace.open_path(&file,false).unwrap();
        let saved=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(saved,&source);
        let revision=workspace.project().unwrap().revision;
        workspace.with_session(|session|session.execute(revision,Command::UpdateElements{
            page_id:page,patches:vec![ElementPatch{id:dormant_id,size_id:Some(size),visible:Some(true),..Default::default()}]
        })).unwrap();
        let restored=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert!(restored.dormant_layers().is_empty());
        assert!(restored.layer_index().unwrap().get(dormant_id).is_some());
        assert!(restored.html.contains(&marker));
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(),&source);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_open_preserves_path_nodes_and_embedded_picture() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, PathNode, Rect, VectorPath, empty_element};
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-vector-and-picture");
        let page = legacy.home_page_id;
        let size = legacy.pages[0].base_size_id();
        let mut corner = PathNode::corner(1.,0.);
        corner.in_handle = Some([0.7,0.1]);
        corner.out_handle = Some([0.9,0.25]);
        let path = VectorPath { nodes:vec![PathNode::corner(0.,0.2),corner,PathNode::corner(0.6,1.)], closed:true };
        let shape = empty_element(ElementKind::Path { path:path.clone() }, Rect {
            x:30.,y:40.,width:160.,height:110.,
        });
        let mut picture = empty_element(ElementKind::Image, Rect {
            x:240.,y:40.,width:100.,height:125.,
        });
        picture.meta.image_source = Some("Fixture art".into());
        let (shape_id, picture_id) = (shape.id,picture.id);
        legacy.pages[0].sizes[0].legacy_elements_mut().push(shape);
        const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        legacy = legacy.apply(legacy.revision,Command::InsertElements {
            page_id:page, size_id:Some(size), parent_id:None, index:1,
            elements:vec![picture], picture_data_uri:Some(PNG.into()),
        }).unwrap();
        let stored_picture = legacy.pages[0].sizes[0].elements()[1].image.unwrap();
        let old_render = CanvasDocument::for_editor_layout(&legacy,page,size).unwrap();
        let file = directory.join("Old vector and picture.desegnos");
        drop(ProjectDatabase::create(&file,&legacy,1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let converted = workspace.project().unwrap();
        assert!(converted.has_only_document_layouts());
        assert_eq!(converted.picture_bytes(stored_picture),legacy.picture_bytes(stored_picture));
        let paint = CanvasDocument::for_editor_layout(converted,page,size).unwrap();
        assert_eq!(paint.assets,old_render.assets);
        assert_eq!(paint.css,old_render.css);
        assert!(paint.html.contains("<svg") && paint.html.contains("<img"));
        let editable = |id| desegnos_core::document_layer_projection(converted,page,size,id).unwrap();
        assert_eq!(editable(shape_id).kind,ElementKind::Path { path });
        assert_eq!(editable(picture_id).image,Some(stored_picture));
        assert_eq!(editable(picture_id).meta.image_source.as_deref(),Some("Fixture art"));
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_open_keeps_nested_stack_and_grid_source_editable() {
        use desegnos_core::{CanvasDocument, ElementKind, ElementLayout, Rect, StackAlign, StackDirection, StackJustify, empty_element};
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-stack-and-grid");
        let page = legacy.home_page_id;
        let size = legacy.pages[0].base_size_id();
        let mut stack = empty_element(ElementKind::Group, Rect { x:24.,y:36.,width:610.,height:430. });
        stack.layout = ElementLayout::Stack {
            direction:StackDirection::Column,gap:13.,padding:17.,
            align:StackAlign::Start,justify:StackJustify::Start,wrap:false,
        };
        let mut grid = empty_element(ElementKind::Group, Rect { x:0.,y:0.,width:426.,height:160. });
        grid.layout = ElementLayout::Grid { columns:2,gap:11.,padding:19. };
        let tiles = (0..2).map(|_| empty_element(ElementKind::Box, Rect { x:0.,y:0.,width:125.,height:87. })).collect::<Vec<_>>();
        let tiles_ids = tiles.iter().map(|tile| tile.id).collect::<Vec<_>>();
        grid.children = tiles;
        let (stack_id,grid_id) = (stack.id,grid.id);
        stack.children.push(grid);
        legacy.pages[0].sizes[0].legacy_elements_mut().push(stack.clone());
        let before = CanvasDocument::for_editor_layout(&legacy,page,size).unwrap();
        let file = directory.join("Old nested layout.desegnos");
        drop(ProjectDatabase::create(&file,&legacy,1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let next = workspace.project().unwrap();
        assert!(next.has_only_document_layouts());
        let source = next.pages[0].sizes[0].document_source().unwrap();
        let index = source.layer_index().unwrap();
        assert_eq!(index.get(stack_id).unwrap().children,[grid_id]);
        assert_eq!(index.get(grid_id).unwrap().children,tiles_ids);
        let read = |id| desegnos_core::document_layer_projection(next,page,size,id).unwrap();
        assert_eq!(read(stack_id).layout,stack.layout);
        assert_eq!(read(grid_id).layout,stack.children[0].layout);
        assert_eq!(CanvasDocument::for_editor_layout(next,page,size).unwrap().css,before.css);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_open_keeps_shared_edits_local_overrides_and_reference_pointers() {
        use desegnos_core::{Command, DocumentComponentIndex, ElementKind, ElementPatch,
            LinkedDefinition, Pointer, PointerKind, PointerSource, PointerTarget, Rect, empty_element};
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-native-shared");
        let page = legacy.home_page_id;
        let size = legacy.pages[0].base_size_id();
        let definition = Uuid::new_v4();
        let template = Rect { x:0.,y:0.,width:120.,height:70. };
        let mut master = empty_element(ElementKind::Button,template);
        master.text = "Keep master".into();
        legacy.linked.insert(definition, LinkedDefinition { id:definition, name:"Shared button".into(), master });
        let mut first = empty_element(ElementKind::Box,Rect { x:40.,y:30.,..template });
        first.link = Some(definition);
        let mut second = empty_element(ElementKind::Box,Rect { x:230.,y:30.,..template });
        second.link = Some(definition);
        second.meta.component_overrides.text = Some("Keep local".into());
        let (a,b) = (first.id,second.id);
        legacy.pages[0].sizes[0].replace_legacy_elements(vec![first,second].into());
        let pointer = Pointer {
            id:Uuid::new_v4(),
            from:PointerSource::Element { page_id:page,element_id:a,size_id:Some(size) },
            to:PointerTarget::Element { page_id:page,element_id:b,size_id:Some(size) },
            comment:"Keep annotated relationship".into(), kind:PointerKind::Reference,
            wiring:None,play:None,play_comment:String::new(),
        };
        assert!(!pointer.is_broken(&legacy));
        legacy.pointers.push(pointer.clone());
        let file = directory.join("Old annotated component.desegnos");
        drop(ProjectDatabase::create(&file,&legacy,1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live = workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let old_source = live.pages[0].sizes[0].document_source().unwrap().clone();
        let bindings = DocumentComponentIndex::from_code(live,&old_source).unwrap();
        assert!(bindings.binding(a).is_some() && bindings.binding(b).is_some());
        assert_eq!(live.pointers.as_slice(),[pointer.clone()]);
        assert!(!pointer.is_broken(live));
        let revision = live.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,
            patches:vec![ElementPatch { id:a,size_id:Some(size), text:Some("New shared label".into()), ..Default::default() }],
        })).unwrap();
        let changed = workspace.project().unwrap();
        let source = changed.pages[0].sizes[0].document_source().unwrap();
        assert!(source.html.contains("New shared label") && source.html.contains("Keep local"));
        assert_eq!(changed.linked[&definition].master.text,"New shared label");
        assert!(!pointer.is_broken(changed));
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(),&old_source);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_authored_shared_component_keeps_css_ancestry_and_local_text() {
        use desegnos_core::{CanvasDocument, Command, DocumentComponentIndex, ElementKind, ElementPatch,
            LinkedDefinition, PageCode, Rect, empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("ordinary-authored-shared");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let definition=Uuid::new_v4();
        let rect=Rect { x:0.,y:0.,width:150.,height:55. };
        let mut master=empty_element(ElementKind::Button,rect);
        master.text="Shared label".into();
        old.linked.insert(definition,LinkedDefinition { id:definition,name:"Shared CTA".into(),master });
        let mut first=empty_element(ElementKind::Box,Rect { x:35.,y:60.,..rect });
        first.link=Some(definition);
        let mut second=empty_element(ElementKind::Box,Rect { x:235.,y:60.,..rect });
        second.link=Some(definition);
        second.meta.component_overrides.text=Some("Independent label".into());
        let (first_id,second_id)=(first.id,second.id);
        old.pages[0].sizes[0].replace_legacy_elements(vec![first,second].into());
        let styles="main > .custom:nth-child(2) { border-color: #d12348 }
.custom:hover + .custom { opacity: .67 }
";
        let script="document.querySelector('#shared').addEventListener('click',()=>document.title='keep authored listener')";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode { html:format!(r#"
            <!doctype html><html><head><title>Shared author source</title></head><body>
               <div class="desegnos-viewport"><main class="desegnos-page">
                 <script>window.keepSiblingIndex=true;</script>
                 <button class="custom" id="shared" data-d="{first_id}">Old copy</button>
                 <button class="custom" id="local" data-d="{second_id}">Old local copy</button>
                 <span id="keep-unrelated">Unrelated sibling</span>
               </main></div>
            </body></html>"#),css:styles.into(),js:script.into() }.into()));
        let mut phone=old.pages[0].sizes[0].clone();
        phone.id=Uuid::new_v4();
        phone.label="Phone".into();
        phone.width=390;
        phone.x=1200.;
        let phone_id=phone.id;
        let mut third=empty_element(ElementKind::Button,Rect { x:30.,y:120.,..rect });
        third.text="Independent phone".into();
        let third_id=third.id;
        phone.replace_legacy_elements(vec![third].into());
        let phone_styles="main > .phone-only{outline:2px dashed #411a71}";
        phone.replace_file_code(Some(PageCode { html:format!(r#"<!doctype html><html><body>
          <div class="desegnos-viewport"><main class="desegnos-page">
            <button class="phone-only" data-d="{third_id}">Independent phone</button>
          </main></div></body></html>"#),css:phone_styles.into(),js:String::new() }.into()));
        old.pages[0].sizes.push(phone);
        let previous=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        assert!(previous.html.contains("Shared label") && previous.html.contains("Independent label"));
        let file=directory.join("Legacy authored shared.desegnos");
        drop(ProjectDatabase::create(&file,&old,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let original=live.pages[0].sizes[0].document_source().unwrap().clone();
        let original_phone=live.page(page).unwrap().size(phone_id).unwrap().document_source().unwrap().clone();
        assert!(original_phone.css.starts_with(phone_styles));
        assert!(original_phone.html.contains("Independent phone"));
        assert!(original.css.starts_with(styles));
        assert_eq!(original.js,script);
        let bindings=DocumentComponentIndex::from_code(live,&original).unwrap();
        assert!(bindings.binding(first_id).is_some() && bindings.binding(second_id).is_some());
        let rendered=CanvasDocument::for_editor_layout(live,page,size).unwrap();
        let css=|document:&CanvasDocument| document.css.trim().to_owned();
        assert_eq!(css(&rendered),css(&previous));
        let positions=["<main ","<script>window.keepSiblingIndex=true;</script>",
            "id=\"shared\"","id=\"local\"","id=\"keep-unrelated\""]
            .map(|needle| rendered.html.find(needle).unwrap());
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        if let Some(browser)=std::env::var_os("DESEGNOS_TEST_CHROMIUM") {
            let inspect=|document:&CanvasDocument| {
                let temp=directory.join(format!("browser-{}",Uuid::new_v4()));
                std::fs::create_dir_all(&temp).unwrap();
                for (relative,data) in &document.assets {
                    let file=temp.join(relative);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file,data.as_slice()).unwrap();
                }
                std::fs::write(temp.join("index.css"),&document.css).unwrap();
                let html=document.html.replace("</body>",r#"<script>window.addEventListener('load',()=>{
                     const el=document.getElementById('shared'), r=el.getBoundingClientRect();
                     el.click(); document.body.setAttribute('data-probe',JSON.stringify([
                         r.x,r.y,r.width,r.height,getComputedStyle(el).borderTopColor,document.title
                     ]));
                 });</script></body>"#);
                let file=temp.join("index.html");
                std::fs::write(&file,html).unwrap();
                let output=std::process::Command::new(&browser).args([
                    "--headless","--disable-gpu","--disable-background-networking","--no-first-run",
                    "--virtual-time-budget=2000", "--dump-dom",
                    &format!("--user-data-dir={}/profile",temp.display()),&format!("file://{}",file.display()),
                ]).output().unwrap();
                assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
                let result=String::from_utf8(output.stdout).unwrap();
                assert!(result.contains("<title>keep authored listener</title>"),"{result}");
                let tail=result.split_once("data-probe=\"").expect("live browser result").1;
                tail.split_once('"').unwrap().0.to_owned()
            };
            assert_eq!(inspect(&previous),inspect(&rendered));
            eprintln!("Chromium: shared CTA retains actual bounds, authored selector and click listener");
        }
        let revision=live.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id:first_id,size_id:Some(size),
                text:Some("New shared name".into()),..Default::default() }],
        })).unwrap();
        let next=workspace.project().unwrap();
        let updated=next.pages[0].sizes[0].document_source().unwrap();
        assert!(updated.html.contains("New shared name") && updated.html.contains("Independent label"));
        assert!(updated.html.contains("Unrelated sibling"));
        assert_eq!(updated.css,original.css);
        assert_eq!(updated.js,script);
        let changed_phone=next.page(page).unwrap().size(phone_id).unwrap().document_source().unwrap();
        assert_eq!(changed_phone,&original_phone);
        assert_eq!(next.linked[&definition].master.text,"New shared name");
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(),&original);
        assert_eq!(workspace.project().unwrap().page(page).unwrap().size(phone_id).unwrap().document_source().unwrap(),&original_phone);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn mixed_shared_edit_keeps_the_first_promoted_component_write_private_until_save() {
        use desegnos_core::{Command,ElementKind,ElementPatch,LinkedDefinition,Rect,empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("mixed-component-private-first-save");
        let page=old.home_page_id;
        let desktop=old.pages[0].base_size_id();
        let definition=Uuid::new_v4();
        let bounds=Rect{x:0.,y:0.,width:180.,height:65.};
        let mut master=empty_element(ElementKind::Button,bounds);
        master.text="Old shared value".into();
        old.linked.insert(definition,LinkedDefinition{id:definition,name:"Shared button".into(),master});
        let mut left=empty_element(ElementKind::Box,Rect{x:40.,y:65.,..bounds});
        let mut right=empty_element(ElementKind::Box,Rect{x:30.,y:85.,..bounds});
        left.link=Some(definition);
        right.link=Some(definition);
        let ids=[left.id,right.id];
        old.pages[0].sizes[0].replace_legacy_elements(vec![left].into());
        let mut narrow=old.pages[0].sizes[0].clone();
        narrow.id=Uuid::new_v4();
        narrow.label="Phone".into();
        narrow.width=390;
        narrow.replace_legacy_elements(vec![right].into());
        let phone=narrow.id;
        old.pages[0].sizes.push(narrow);
        let original=desegnos_core::prepare_document_layouts(&old,&[(page,desktop)]).unwrap();
        let file=directory.join("Partly migrated component.desegnos");
        drop(ProjectDatabase::create(&file,&original,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path_with_document_conversion(&file,false,false).unwrap();
        assert!(workspace.project().unwrap().pages[0].size(phone).unwrap().document_source().is_none());
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch{id:ids[0],size_id:Some(desktop),
                text:Some("Published once".into()),..Default::default()}],
        },None).unwrap();
        workspace.flush_recovery();
        let edited=workspace.project().unwrap().clone();
        assert!(edited.has_only_document_layouts());
        for (size,id) in [desktop,phone].into_iter().zip(ids) {
            assert_eq!(desegnos_core::document_layer_projection(&edited,page,size,id).unwrap().text,"Published once");
        }
        assert!(std::fs::read(&file).unwrap()==bytes,"only the private recovery may contain the shared edit");
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,original.pages);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,edited.pages);
        workspace.flush_recovery();
        drop(workspace);
        let mut recovered=fixture_workspace(directory.join("app")).unwrap();
        recovered.recover(Some(old.id)).unwrap();
        assert_eq!(recovered.project().unwrap().pages,edited.pages);
        assert!(std::fs::read(&file).unwrap()==bytes,"opening recovery cannot mutate the original");
        let working=recovered.project().unwrap().clone();
        recovered.save_snapshot(&working,None).unwrap();
        drop(recovered);
        let mut reopened=fixture_workspace(directory.join("app")).unwrap();
        reopened.open_path(&file,false).unwrap();
        assert_eq!(reopened.project().unwrap().pages,edited.pages);
        assert_eq!(reopened.project().unwrap().linked,edited.linked);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_upgrades_safe_artboard_but_leaves_observed_phone_metadata_exact() {
        use desegnos_core::{CanvasDocument,Command,ElementKind,ElementPatch,Rect,empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("partial-ordinary-open");
        let page=old.home_page_id;
        let desktop=old.pages[0].base_size_id();
        let mut label=empty_element(ElementKind::Text,Rect { x:25.,y:45.,width:230.,height:70. });
        label.text="Desktop safe artwork".into();
        let layer=label.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(label);
        let phone=metadata_sensitive_layout(&old.pages[0].sizes[0],390);
        old.pages[0].sizes.push(phone.clone());
        let old_paint=CanvasDocument::for_editor_layout(&old,page,desktop).unwrap();
        let phone_paint=CanvasDocument::for_editor_layout(&old,page,phone.id).unwrap();
        let file=directory.join("Safe Desktop, observed Phone.desegnos");
        let database=ProjectDatabase::create(&file,&old,1).unwrap();
        database.create_branch("Archive").unwrap();
        database.switch_branch("Main").unwrap();
        let before_version=database.stamp().unwrap().version;
        drop(database);
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let working=workspace.project().unwrap();
        assert!(working.pages[0].size(desktop).unwrap().document_source().is_some());
        assert_eq!(working.pages[0].size(phone.id),Some(&phone));
        let current=CanvasDocument::for_editor_layout(working,page,desktop).unwrap();
        assert_eq!(current.css,old_paint.css);
        let unchanged=CanvasDocument::for_editor_layout(working,page,phone.id).unwrap();
        assert_eq!((unchanged.html,unchanged.css,unchanged.js),(phone_paint.html,phone_paint.css,phone_paint.js));
        let revision=working.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id:layer,size_id:Some(desktop),
                text:Some("Edited only Desktop".into()),..Default::default() }],
        })).unwrap();
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        let active=workspace.project().unwrap().clone();
        drop(workspace);
        let mut recovered=fixture_workspace(directory.join("app")).unwrap();
        recovered.recover(Some(old.id)).unwrap();
        assert_eq!(recovered.project().unwrap(),&active);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        recovered.save_snapshot(&active,None).unwrap();
        drop(recovered);
        let saved=ProjectDatabase::open(&file).unwrap().load().unwrap().project;
        assert_eq!(&saved,&active);
        assert_eq!(saved.pages[0].size(phone.id),Some(&phone));
        let mut reopened=fixture_workspace(directory.join("app")).unwrap();
        reopened.open_path(&file,false).unwrap();
        reopened.restore_version(before_version).unwrap();
        let restored=reopened.project().unwrap();
        assert_eq!(restored.pages[0].size(phone.id),Some(&phone));
        let restored_desktop=restored.pages[0].size(desktop).unwrap().document_source().unwrap();
        assert!(restored_desktop.html.contains("Desktop safe artwork"));
        assert!(!restored_desktop.html.contains("Edited only Desktop"));
        assert_eq!(reopened.file().unwrap().version_project(before_version).unwrap(),old);
        reopened.switch_alternative("Archive").unwrap();
        let alternative=reopened.project().unwrap();
        assert_eq!(alternative.pages[0].size(phone.id),Some(&phone));
        assert!(alternative.pages[0].size(desktop).unwrap().document_source().unwrap().html.contains("Desktop safe artwork"));
        let archive_saved=reopened.file().unwrap().load().unwrap();
        assert_eq!(archive_saved.branch,"Archive");
        assert!(archive_saved.project.pages[0].size(desktop).unwrap().document_source().is_none());
        assert_eq!(archive_saved.project.pages[0].size(phone.id),Some(&phone));
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_keeps_private_layer_labels_through_recovery_and_first_save() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("private-display-label");
        let page = old.home_page_id;
        let size = old.pages[0].base_size_id();
        let mut layer = empty_element(ElementKind::Box, Rect {x:20.,y:30.,width:100.,height:80.});
        layer.name = Some("Editor card".into());
        let id = layer.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(layer);
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><div data-d="{id}" id="card" data-d-name="catalogue"></div><b>Keep</b></main>"#),
            css: r#"[data-d-name="catalogue"] + b{color:green}
[data-desegnos-editor-label] + b{color:red}"#.into(),
            js: "document.body.dataset.authorName=document.querySelector('#card').dataset.dName;".into(),
        }.into()));
        let old_paint = CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        let path = directory.join("Authored labels.desegnos");
        drop(ProjectDatabase::create(&path,&old,1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path,false).unwrap();
        let label = |project: &Project| desegnos_core::editor_layer_description(project,Some(page),Some(size),id).unwrap().2;
        let live = workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        assert_eq!(label(live),"Editor card");
        let before_rename = CanvasDocument::for_editor_layout(live,page,size).unwrap();
        assert_eq!(before_rename.css,old_paint.css);
        assert_eq!(before_rename.js,old_paint.js);
        let revision=live.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch {id,size_id:Some(size),name:Some(Some("Private card".into())),..Default::default()}],
        })).unwrap();
        assert_eq!(label(workspace.project().unwrap()),"Private card");
        let after_rename=CanvasDocument::for_editor_layout(workspace.project().unwrap(),page,size).unwrap();
        assert_eq!((after_rename.html,after_rename.css,after_rename.js),
            (before_rename.html,before_rename.css,before_rename.js));
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(label(workspace.project().unwrap()),"Editor card");
        workspace.with_session(Session::redo).unwrap();
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(),bytes);
        let active=workspace.project().unwrap().clone();
        drop(workspace);
        let mut recovered=fixture_workspace(directory.join("app")).unwrap();
        recovered.recover(Some(old.id)).unwrap();
        assert_eq!(recovered.project().unwrap(),&active);
        assert_eq!(std::fs::read(&path).unwrap(),bytes);
        recovered.save_snapshot(&active,None).unwrap();
        drop(recovered);
        let saved=ProjectDatabase::open(&path).unwrap().load().unwrap().project;
        assert_eq!(saved,active);
        let mut reopened=fixture_workspace(directory.join("app")).unwrap();
        reopened.open_path(&path,false).unwrap();
        assert_eq!(label(reopened.project().unwrap()),"Private card");
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_and_recovery_keep_an_observed_visibility_edit_document_only() {
        use desegnos_core::{Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("old-observed-visibility");
        let page = old.home_page_id;
        let desktop = old.pages[0].base_size_id();
        let mut badge = empty_element(ElementKind::Box, Rect { x: 20., y: 30., width: 120., height: 100. });
        badge.visible = false;
        let id = badge.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(badge);
        let css = "[data-d-visible='false'] + b { color:#af2364 }";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><div data-d="{id}" data-d-visible="false" style="display:none">Badge</div><b>Neighbor</b></main>"#),
            css: css.into(), js: String::new(),
        }.into()));
        let phone = metadata_sensitive_layout(&old.pages[0].sizes[0], 390);
        old.pages[0].sizes.push(phone.clone());
        let path = directory.join("Observed visibility.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        let live = workspace.project().unwrap();
        let baseline = live.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(baseline.html.contains(r#"data-desegnos-editor-visible="false""#));
        let revision = live.revision;
        workspace.with_session(|session| session.execute(revision, Command::UpdateElements {
            page_id: page, patches: vec![ElementPatch { id, size_id: Some(desktop),
                visible: Some(true), ..Default::default() }],
        })).unwrap();
        let result = workspace.project().unwrap();
        let shown = result.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(shown.html.contains(r#"data-d-visible="false""#));
        assert!(shown.html.contains(r#"data-desegnos-editor-visible="true""#));
        assert!(!shown.html.contains("display:none"));
        assert_eq!(shown.css, css);
        assert_eq!(result.pages[0].sizes[1], phone);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &baseline);
        workspace.with_session(Session::redo).unwrap();
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover(Some(old.id)).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &shown);
        assert_eq!(workspace.project().unwrap().pages[0].sizes[1], phone);
        let dirty = workspace.project().unwrap().clone();
        workspace.save_snapshot(&dirty, None).unwrap();
        drop(workspace);
        let saved = ProjectDatabase::open(&path).unwrap().load().unwrap().project;
        assert_eq!(saved.pages[0].sizes[0].document_source().unwrap(), &shown);
        assert_eq!(saved.pages[0].sizes[1], phone);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_migrates_an_authored_remote_embed_without_touching_its_attributes() {
        use desegnos_core::{Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("authored-remote-iframe");
        let page = old.home_page_id;
        let size = old.pages[0].base_size_id();
        let mut frame = empty_element(ElementKind::Embed, Rect { x: 30., y: 40., width: 240., height: 180. });
        let id = frame.id;
        let before = "https://example.invalid/old";
        let after = "https://example.invalid/new";
        frame.url = Some(before.into());
        old.pages[0].sizes[0].legacy_elements_mut().push(frame);
        let css = "main > iframe {width:240px;height:180px;border:0}";
        let js = "document.querySelector('iframe').dataset.owned='true';";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><iframe data-d="{id}" id="frame" title="Article" src="{before}" loading="lazy" sandbox referrerpolicy="no-referrer"></iframe><iframe src="https://example.invalid/neighbor"></iframe></main>"#),
            css: css.into(), js: js.into(),
        }.into()));
        let path = directory.join("Old external iframe.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        let current = workspace.project().unwrap();
        let baseline = current.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(baseline.layer_index().unwrap().get(id).unwrap().direct_remote_embed);
        let revision = current.revision;
        let invalid = Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
            id, size_id: Some(size), url: Some(Some("mailto:hello@example.invalid".into())), ..Default::default()
        }] };
        assert!(workspace.with_session(|session| session.execute(revision, invalid)).is_err());
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &baseline);
        workspace.with_session(|session| session.execute(revision, Command::UpdateElements {
            page_id: page, patches: vec![ElementPatch { id, size_id: Some(size),
                url: Some(Some(after.into())), ..Default::default() }],
        })).unwrap();
        let expected = baseline.html.replace(before, after);
        let edited = workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(edited.html, expected);
        assert_eq!(edited.css, css);
        assert_eq!(edited.js, js);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &baseline);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn flat_group_visibility_hides_its_siblings_without_overwriting_their_source_state() {
        verify_flat_group_visibility(false);
    }

    #[test]
    fn migrated_logical_group_keeps_author_observed_visibility_markers_private() {
        verify_flat_group_visibility(true);
    }

    fn verify_flat_group_visibility(observed: bool) {
        use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, PageCode, SharedPageCode, Rect, empty_element};
        let (directory,mut workspace,mut project)=file_open_fixture("logical-visibility-siblings");
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let [group,left,right,already_hidden,neighbor]=[Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()];
        let mut css=r#"@charset "UTF-8";
@layer components{#right{display:grid!important}}
main>div:not(#group){position:absolute;top:50px;width:65px;height:65px;}
#left{left:40px;background:#a81835} #right{left:120px;background:#2650a1}
#hidden{left:200px;background:#df3ecc} #neighbor{left:300px;background:#20ad71}
"#.to_owned();
        if observed {
            css.push_str(r#"[data-d-visible="false"] ~ #neighbor,[data-desegnos-editor-visible="false"] ~ #neighbor,[data-desegnos-logical-hidden="true"] ~ #neighbor {background:#e11b27}"#);
        }
        let markers=if observed {r#" data-d-visible="author" data-desegnos-editor-visible="author" data-desegnos-logical-hidden="author""#} else {""};
        let raw=PageCode {
            html: format!(r#"<!doctype html><html><head><style>@layer earliest{{#right{{display:flex!important}}}}</style></head><body><main><div id="group" data-d="{group}" data-d-kind="group"{markers}></div><div id="left" data-d="{left}" style="display:grid!important"></div><div id="right" data-d="{right}"></div><div id="hidden" data-d="{already_hidden}" hidden></div><div id="neighbor" data-d="{neighbor}"></div></main></body></html>"#),
            css,js:String::new(),
        };
        if observed {
            let node=|id,kind,x,visible| {
                let mut element=empty_element(kind,Rect { x,y:50.,width:65.,height:65. });
                element.id=id; element.visible=visible; element
            };
            let mut anchor=node(group,ElementKind::Group,40.,true);
            anchor.children=vec![node(left,ElementKind::Box,40.,true),node(right,ElementKind::Box,120.,true),
                node(already_hidden,ElementKind::Box,200.,false)];
            project.pages[0].sizes[0].replace_legacy_elements(vec![anchor,node(neighbor,ElementKind::Box,300.,true)].into());
            project.pages[0].sizes[0].replace_file_code(Some(raw.into()));
        } else {
            let source=SharedPageCode::new(raw).with_logical_groups(std::collections::BTreeMap::from([(group,vec![left,right,already_hidden])])).unwrap();
            project.pages[0].sizes[0].replace_file_code(Some(source));
        }
        let original_paint=observed.then(||CanvasDocument::for_editor_layout(&project,page,size).unwrap());
        let file=directory.join("Flat group visibility.desegnos");
        drop(ProjectDatabase::create(&file,&project,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        assert!(std::fs::read(&file).unwrap()==bytes,"opening an existing source-only layout must not edit its file");
        let render=|workspace:&Workspace| CanvasDocument::for_editor_layout(workspace.project().unwrap(),page,size).unwrap();
        let baseline=render(&workspace);
        let source=workspace.project().unwrap().pages[0].sizes[0].document_source().expect("original flat group promotes without changing its artwork").clone();
        if observed {
            assert!(source.html.contains(markers));
            assert_eq!(source.private_layer_metadata()[&group].logical_hidden,Some(false));
        }
        let visibility=|visible| Command::UpdateElements { page_id:page,patches:vec![
            ElementPatch{id:group,size_id:Some(size),visible:Some(visible),..Default::default()}
        ] };
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(false),None).unwrap();
        let hidden=render(&workspace);
        assert!(hidden.css.starts_with("@charset"));
        assert!(hidden.css.contains("desegnos-logical-visibility"));
        let live=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(live.css,source.css);
        assert!(live.html.contains(r#"id="left""#));
        assert!(live.html.contains(r#"style="display:grid!important""#));
        let hidden_index=live.layer_index().unwrap();
        assert!(hidden_index.get(group).unwrap().html_hidden);
        if observed {
            assert!(live.html.contains(markers));
            assert_eq!(live.private_layer_metadata()[&group].logical_hidden,Some(true));
            assert!(hidden_index.hides_logical_members(group));
        }
        assert!(!hidden_index.get(left).unwrap().html_hidden);
        assert!(!hidden_index.get(right).unwrap().html_hidden);
        assert!(hidden_index.get(already_hidden).unwrap().html_hidden);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(render(&workspace),baseline);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(render(&workspace),hidden);
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(true),None).unwrap();
        let shown=render(&workspace);

        if crate::browser_capture::find_headless_browser().is_some() {
            let pixels=|doc:&CanvasDocument| {
                let png=crate::browser_capture::capture_html_to_png(&crate::browser_capture::CaptureInput {
                    html:&doc.html,css:&doc.css,js:&doc.js,assets:&doc.assets,width:800,height:600,scale:1.,
                }).unwrap();
                image::load_from_memory(&png).unwrap().to_rgba8()
            };
            let a=pixels(&baseline);
            if let Some(original) = &original_paint {
                assert!(pixels(original)==a,"ordinary legacy Open must preserve exact composed pixels");
            }
            let b=pixels(&hidden);
            let c=pixels(&shown);
            for (colour,wanted) in [([168,24,53],true),([38,80,161],true),([223,62,204],false),([32,173,113],true)] {
                let painted=|image:&image::RgbaImage| image.pixels().filter(|p| p.0[..3]==colour).count();
                let before=painted(&a);
                let after=painted(&b);
                assert_eq!(before>0,wanted,"fixture colour {colour:?}");
                assert_eq!(painted(&c),before,"show must restore the same member paint");
                if colour==[32,173,113] { assert_eq!(after,before); } else { assert_eq!(after,0); }
            }
            assert!(a==c,"show must restore the exact composed pixels");
        }

        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,Command::UpdateElements {page_id:page,patches:vec![
            ElementPatch{id:group,size_id:Some(size),locked:Some(true),..Default::default()}
        ]},None).unwrap();
        let locked=workspace.project().unwrap().clone();
        assert!(workspace.execute_manual_document_edit(locked.revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch{id:left,size_id:Some(size),
                visible:Some(false),..Default::default()}],
        },None).is_err());
        assert_eq!(workspace.project().unwrap(),&locked);
        workspace.with_session(Session::undo).unwrap();
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(false),None).unwrap();
        let saved=workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved,None).unwrap();
        drop(workspace);
        let mut reopened=fixture_workspace(directory.join("app")).unwrap();
        reopened.open_path(&file,false).unwrap();
        assert_eq!(render(&reopened),hidden);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn old_nested_group_migrates_and_edits_its_actual_paint_in_chromium() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        let (directory,mut workspace,mut project)=file_open_fixture("nested-logical-visibility-siblings");
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let [group,nested,left,right,already_hidden,neighbor]=std::array::from_fn(|_| Uuid::new_v4());
        let css=r#"@charset "UTF-8";
@layer components{#right{display:grid!important}}
#group,#nested{display:contents}
main>div:not(#group,#nested){position:absolute;top:50px;width:65px;height:65px;}
#left{left:40px;background:#a81835} #right{left:120px;background:#2650a1}
#hidden{left:200px;background:#df3ecc} #neighbor{left:300px;background:#20ad71}
"#;
        let source=PageCode {
            html: format!(r#"<main><div id="group" data-d="{group}" data-d-kind="group"></div><div id="nested" data-d="{nested}" data-d-kind="group"></div><div id="left" data-d="{left}" style="display:grid!important"></div><div id="right" data-d="{right}"></div><div id="hidden" data-d="{already_hidden}" hidden></div><div id="neighbor" data-d="{neighbor}"></div></main>"#),
            css:css.into(),js:String::new(),
        };
        project.pages[0].sizes[0].replace_file_code(Some(source.clone().into()));
        let element=|id,kind| {
            let mut el=empty_element(kind,Rect{x:40.,y:50.,width:65.,height:65.});
            el.id=id;
            el
        };
        let mut hidden_child=element(already_hidden,ElementKind::Box);
        hidden_child.visible=false;
        let mut branch=element(nested,ElementKind::Group);
        branch.children=vec![element(left,ElementKind::Box),element(right,ElementKind::Box)];
        let mut root=element(group,ElementKind::Group);
        root.children=vec![branch,hidden_child];
        project.pages[0].sizes[0].replace_legacy_elements(vec![root,element(neighbor,ElementKind::Box)].into());
        let file=directory.join("Flat group visibility.desegnos");
        drop(ProjectDatabase::create(&file,&project,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        assert!(std::fs::read(&file).unwrap()==bytes,"opening an existing source-only layout must not edit its file");
        let render=|workspace:&Workspace| CanvasDocument::for_editor_layout(workspace.project().unwrap(),page,size).unwrap();
        let baseline=render(&workspace);
        let migrated=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(migrated.layer_index().unwrap().editor_parent(left),Some(nested));
        assert_eq!(migrated.layer_index().unwrap().editor_parent(nested),Some(group));
        let migrated_css=migrated.css.clone();
        let legacy=CanvasDocument::for_editor_layout(&project,page,size).unwrap();
        let visibility=|visible| Command::UpdateElements { page_id:page,patches:vec![
            ElementPatch{id:group,size_id:Some(size),visible:Some(visible),..Default::default()}
        ] };
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(false),None).unwrap();
        let hidden=render(&workspace);
        assert!(hidden.css.starts_with("@charset"));
        assert!(hidden.css.contains("desegnos-logical-visibility"));
        let live=workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(live.css,migrated_css);
        assert!(live.html.contains(r#"id="left""#));
        assert!(live.html.contains(r#"style="display:grid!important""#));
        let hidden_index=live.layer_index().unwrap();
        assert!(hidden_index.get(group).unwrap().html_hidden);
        assert!(!hidden_index.get(left).unwrap().html_hidden);
        assert!(!hidden_index.get(right).unwrap().html_hidden);
        assert!(hidden_index.get(already_hidden).unwrap().html_hidden);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(render(&workspace),baseline);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(render(&workspace),hidden);
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(true),None).unwrap();
        let shown=render(&workspace);

        if crate::browser_capture::find_headless_browser().is_some() {
            let pixels=|doc:&CanvasDocument| {
                let png=crate::browser_capture::capture_html_to_png(&crate::browser_capture::CaptureInput {
                    html:&doc.html,css:&doc.css,js:&doc.js,assets:&doc.assets,width:800,height:600,scale:1.,
                }).unwrap();
                image::load_from_memory(&png).unwrap().to_rgba8()
            };
            let a=pixels(&baseline);
            let b=pixels(&hidden);
            assert!(a==pixels(&legacy),"ordinary migration must preserve all paint");
            let c=pixels(&shown);
            for (colour,wanted) in [([168,24,53],true),([38,80,161],true),([223,62,204],false),([32,173,113],true)] {
                let painted=|image:&image::RgbaImage| image.pixels().filter(|p| p.0[..3]==colour).count();
                let before=painted(&a);
                let after=painted(&b);
                assert_eq!(before>0,wanted,"fixture colour {colour:?}");
                assert_eq!(painted(&c),before,"show must restore the same member paint");
                if colour==[32,173,113] { assert_eq!(after,before); } else { assert_eq!(after,0); }
            }
            assert!(a==c,"show must restore the exact composed pixels");
        }

        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,Command::UpdateElements {page_id:page,patches:vec![
            ElementPatch{id:group,size_id:Some(size),locked:Some(true),..Default::default()}
        ]},None).unwrap();
        let locked=workspace.project().unwrap().clone();
        assert!(workspace.execute_manual_document_edit(locked.revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch{id:left,size_id:Some(size),
                visible:Some(false),..Default::default()}],
        },None).is_err());
        assert_eq!(workspace.project().unwrap(),&locked);
        workspace.with_session(Session::undo).unwrap();
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,visibility(false),None).unwrap();
        assert!(std::fs::read(&file).unwrap()==bytes,"migrated edits must stay private until explicit Save");
        let saved=workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved,None).unwrap();
        drop(workspace);
        let mut reopened=fixture_workspace(directory.join("app")).unwrap();
        reopened.open_path(&file,false).unwrap();
        assert_eq!(render(&reopened),hidden);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_preserves_a_sandboxed_inline_embed_and_refuses_url_replacement() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        for permissions in ["","allow-scripts","allow-forms","allow-scripts allow-forms"] {
            let (directory, mut workspace, mut project) = file_open_fixture("authored-inline-sandbox");
            let page = project.home_page_id;
            let size = project.pages[0].base_size_id();
            let mut frame = empty_element(ElementKind::Embed, Rect { x: 30., y: 40., width: 240., height: 180. });
            frame.url = Some("https://example.invalid/historical-mirror".into());
            let id = frame.id;
            project.pages[0].sizes[0].legacy_elements_mut().push(frame);
            let inner = if !permissions.contains("allow-scripts") {
                "&lt;style&gt;body{background:#b7f2cc}&lt;/style&gt;&lt;h1&gt;Static local note&lt;/h1&gt;"
            } else {
                "&lt;h1&gt;Scripted local note&lt;/h1&gt;&lt;script&gt;document.body.style.background='#b7f2cc'&lt;/script&gt;"
            };
            let literal = format!(r#"sandbox="{permissions}" title="Local note" src="https://example.invalid/legacy-fallback" srcdoc="{inner}""#);
            project.pages[0].sizes[0].replace_file_code(Some(PageCode {
                html: format!(r#"<main><iframe id="frame" data-d="{id}" {literal}></iframe><h2>Neighbor</h2></main>"#),
                css: "iframe {width:240px; height:180px; border:0}".into(),
                js: "document.body.dataset.layout='stable'".into(),
            }.into()));
            let path = directory.join("Local note.desegnos");
            drop(ProjectDatabase::create(&path, &project, 1).unwrap());
            let bytes = std::fs::read(&path).unwrap();
            let original_render = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
            workspace.open_path(&path, false).unwrap();
            let live = workspace.project().unwrap();
            let source = live.pages[0].sizes[0].document_source().unwrap().clone();
            assert!(source.html.contains(&literal));
            assert_eq!(source.html.contains("allow-scripts"),permissions.contains("allow-scripts"));
            assert!(source.html.contains("<h2>Neighbor</h2>"));
            let render = CanvasDocument::for_editor_layout(live, page, size).unwrap();
            assert!(render.html.contains(&literal));
            assert_eq!((&render.css, &render.js), (&original_render.css, &original_render.js));
            if crate::browser_capture::find_headless_browser().is_some() {
                let screenshot=|document:&CanvasDocument| {
                    let bytes=crate::browser_capture::capture_html_to_png(&crate::browser_capture::CaptureInput {
                        html:&document.html, css:&document.css, js:&document.js, assets:&document.assets,
                        width:800, height:600, scale:1.,
                    }).unwrap();
                    image::load_from_memory(&bytes).unwrap().to_rgba8()
                };
                let before=screenshot(&original_render);
                let after=screenshot(&render);
                assert!(after.pixels().any(|pixel| pixel.0[..3]==[183,242,204]), "browser must really paint the sandboxed srcdoc");
                assert!(before==after, "standalone source changed the inline frame or surrounding paint");
            }
            let revision = live.revision;
            let replacement = Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
                id, size_id: Some(size), url: Some(Some("https://example.invalid/wrong-source".into())),
                ..Default::default()
            }] };
            assert!(workspace.execute_manual_document_edit(revision, replacement, None).is_err());
            assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &source);
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            let saved=workspace.project().unwrap().clone();
            workspace.save_snapshot(&saved,None).unwrap();
            drop(workspace);
            let reopened=ProjectDatabase::open(&path).unwrap().load().unwrap().project;
            assert_eq!(reopened.pages[0].sizes[0].document_source().unwrap(), &source);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn ordinary_open_migrates_eligible_artboard_alongside_an_unverified_authored_embed() {
        use desegnos_core::{CanvasDocument, ElementKind, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut original) = file_open_fixture("scope-form-migration");
        let page = original.home_page_id;
        let desktop = original.pages[0].base_size_id();
        let rect = Rect { x: 50., y: 35., width: 180., height: 100. };
        let mut headline = empty_element(ElementKind::Text, rect);
        headline.text = "Desktop stays editable".into();
        original.pages[0].sizes[0].legacy_elements_mut().push(headline);
        let mut phone = original.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.width = 390;
        phone.label = "Phone".into();
        let mut frame = empty_element(ElementKind::Embed, rect);
        frame.url = Some("https://example.invalid/legacy".into());
        phone.replace_file_code(Some(PageCode {
            html: format!(r#"<main><iframe data-d="{}" title="Owned preview" sandbox="allow-same-origin" src="https://example.invalid/legacy" srcdoc="&lt;p&gt;Local preview&lt;/p&gt;"></iframe></main>"#, frame.id),
            css: "iframe {width: 100%; border: 0}".into(), js: String::new(),
        }.into()));
        phone.replace_legacy_elements(vec![frame].into());
        original.pages[0].sizes.push(phone.clone());
        let path = directory.join("Independent embed.desegnos");
        drop(ProjectDatabase::create(&path, &original, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let paint = CanvasDocument::for_editor_layout(&original, page, phone.id).unwrap();
        workspace.open_path(&path, false).unwrap();
        let live = workspace.project().unwrap();
        assert!(live.pages[0].size(desktop).unwrap().document_source().unwrap().html.contains("Desktop stays editable"));
        assert_eq!(live.pages[0].size(phone.id), Some(&phone));
        let untouched = CanvasDocument::for_editor_layout(live, page, phone.id).unwrap();
        assert_eq!((untouched.html, untouched.css, untouched.js), (paint.html, paint.css, paint.js));
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn phone_only_play_swap_does_not_prevent_desktop_source_migration() {
        scoped_play_swap_migration(false, false);
    }

    #[test]
    fn missing_phone_swap_donor_does_not_keep_unrelated_artwork_in_compatibility() {
        scoped_play_swap_migration(true, false);
    }

    #[test]
    fn removing_last_legacy_play_dependency_prepares_private_first_save() {
        scoped_play_swap_migration(false, true);
    }

    fn scoped_play_swap_migration(missing_replacement: bool, only_blocked: bool) {
        use desegnos_core::{CanvasDocument, ElementKind, PlayAction, Pointer, PointerKind,
            PointerSource, PointerTarget, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("scoped-play-migration");
        let page = old.home_page_id;
        let desktop = old.pages[0].base_size_id();
        let rect = Rect { x: 30., y: 40., width: 100., height: 60. };
        let mut header = empty_element(ElementKind::Text, rect);
        header.text = "Independent Desktop".into();
        old.pages[0].sizes[0].legacy_elements_mut().push(header);
        let mut phone = old.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        let button = empty_element(ElementKind::Button, rect);
        let original = empty_element(ElementKind::Box, Rect { x: 160., ..rect });
        let mut alternative = empty_element(ElementKind::Box, Rect { y: 145., ..rect });
        alternative.style.stroke.width = 6.;
        alternative.style.stroke.color = Some("#6a54d4".into());
        let mut active = empty_element(ElementKind::Button, Rect { x: 10., y: 11., width: 30., height: 25. });
        active.url = Some("https://example.invalid/reference".into());
        alternative.children.push(active);
        let (source, target, replacement) = (button.id, original.id, alternative.id);
        let mut phone_artwork = vec![button, original];
        if !missing_replacement { phone_artwork.push(alternative); }
        phone.replace_legacy_elements(phone_artwork.into());
        if only_blocked {
            old.pages[0].sizes = vec![phone.clone()].into();
        } else {
            old.pages[0].sizes.push(phone.clone());
        }
        let play = PlayAction::Swap { element: target, with_element: replacement };
        let pointer = Pointer {
            id: Uuid::new_v4(), kind: PointerKind::Change,
            from: PointerSource::Element { page_id: page, element_id: source, size_id: Some(phone.id) },
            to: PointerTarget::Element { page_id: page, element_id: target, size_id: Some(phone.id) },
            wiring: None, comment: "Swap Phone artwork only".into(), play: Some(play.clone()),
            play_comment: "Swap".into(),
        };
        old.pointers.push(pointer.clone());
        assert!(desegnos_core::prepare_document_layouts(&old,&[(page,phone.id)])
            .unwrap_err().to_string().contains("legacy Play"));
        if !only_blocked {
            let projected=desegnos_core::prepare_document_layouts(&old,&[(page,desktop)]).unwrap();
            assert_eq!(projected.pages[0].size(phone.id),Some(&phone));
            assert_eq!(projected.pointers,old.pointers);
        }
        let file = directory.join("Scoped Play.desegnos");
        drop(ProjectDatabase::create(&file, &old, 1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        let before = CanvasDocument::for_editor_layout(&old, page, phone.id).unwrap();
        workspace.open_path(&file, false).unwrap();
        let live = workspace.project().unwrap();
        if only_blocked {
            assert!(workspace.active.as_ref().unwrap().legacy.is_none());
        } else {
            assert!(live.pages[0].size(desktop).unwrap().document_source().unwrap().html.contains("Independent Desktop"));
        }
        assert_eq!(live.pages[0].size(phone.id), Some(&phone));
        assert_eq!(&live.pointers, &[pointer]);
        assert_eq!(live.pointers[0].play_action_for_layer(page, phone.id, source), Some(&play));
        assert_eq!(live.pointers[0].play_action_for_layer(page, desktop, source), None);
        assert_eq!(CanvasDocument::for_editor_layout(live, page, phone.id).unwrap(), before);
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        let original = live.clone();
        let mut without_pointer = original.clone();
        without_pointer.pointers.clear();
        let baseline = CanvasDocument::for_editor_layout(&without_pointer, page, phone.id).unwrap();
        let pointer_id = original.pointers[0].id;
        let revision = original.revision;
        workspace.execute_manual_document_edit(revision, desegnos_core::Command::RemovePointers {
            ids: vec![pointer_id],
        }, None).unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        let promoted = workspace.project().unwrap().clone();
        assert!(promoted.has_only_document_layouts());
        assert!(promoted.pointers.is_empty());
        assert_eq!(promoted.pages[0].size(desktop), original.pages[0].size(desktop));
        let index = promoted.pages[0].size(phone.id).unwrap().document_source().unwrap().layer_index().unwrap();
        assert!(index.get(source).is_some() && index.get(target).is_some());
        assert_eq!(index.get(replacement).is_some(), !missing_replacement);
        let paint = CanvasDocument::for_editor_layout(&promoted, page, phone.id).unwrap();
        assert_eq!((paint.css, paint.js, paint.assets), (baseline.css, baseline.js, baseline.assets));
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, original.pages);
        assert_eq!(workspace.project().unwrap().pointers, original.pointers);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, promoted.pages);
        let saved = workspace.project().unwrap().clone();
        if only_blocked {
            workspace.flush_recovery();
            drop(workspace);
            assert_eq!(std::fs::read(&file).unwrap(), bytes);
            workspace = fixture_workspace(directory.join("app")).unwrap();
            workspace.recover(Some(saved.id)).unwrap();
            assert_eq!(workspace.project().unwrap(), &saved);
        }
        workspace.save_snapshot(&saved, None).unwrap();
        drop(workspace);
        let reopened = ProjectDatabase::open(&file).unwrap().load().unwrap().project;
        assert!(reopened.has_only_document_layouts());
        assert_eq!(reopened.pages, saved.pages);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn authored_phone_does_not_hold_native_play_or_navigation_in_legacy() {
        use desegnos_core::{CanvasDocument, ElementKind, PageCode, PlayAction, Pointer, PointerKind,
            PointerSource, PointerTarget, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("local-play-migration");
        let page = old.home_page_id;
        let desktop = old.pages[0].base_size_id();
        let rect = Rect { x: 30., y: 40., width: 100., height: 60. };
        let toggle = empty_element(ElementKind::Button, rect);
        let mut target = empty_element(ElementKind::Box, Rect { x: 160., ..rect });
        target.style.fill = Some("#a754d4".into());
        let (source, target_id) = (toggle.id, target.id);
        old.pages[0].sizes[0].replace_legacy_elements(vec![toggle, target].into());
        let mut phone = old.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        let navigation = empty_element(ElementKind::Button, rect);
        let nav = navigation.id;
        phone.replace_legacy_elements(vec![navigation].into());
        phone.replace_file_code(Some(PageCode {
            html: format!("<main><button data-d=\"{nav}\">First artboard</button></main>"),
            css: "main { display: flex; }".into(), js: String::new(),
        }.into()));
        let phone_id = phone.id;
        old.pages[0].sizes.push(phone);
        let toggle = PlayAction::Toggle { element: target_id };
        let go = PlayAction::GoTo { boundary: page };
        let pointers = vec![
            Pointer { id: Uuid::new_v4(), kind: PointerKind::Change,
                from: PointerSource::Element { page_id: page, element_id: source, size_id: Some(desktop) },
                to: PointerTarget::Element { page_id: page, element_id: target_id, size_id: Some(desktop) },
                wiring: None, comment: "Toggle Desktop".into(), play: Some(toggle.clone()), play_comment: String::new() },
            Pointer { id: Uuid::new_v4(), kind: PointerKind::Change,
                from: PointerSource::Element { page_id: page, element_id: nav, size_id: Some(phone_id) },
                to: PointerTarget::Boundary { page_id: page, size_id: Some(desktop) },
                wiring: None, comment: "Navigate to Desktop".into(), play: Some(go.clone()), play_comment: String::new() },
        ];
        old.pointers = pointers.clone();
        let before = CanvasDocument::for_editor_layout(&old, page, phone_id).unwrap();
        let path = directory.join("Native and authored Play.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        let project = workspace.project().unwrap();
        assert!(project.has_only_document_layouts());
        assert_eq!(project.pointers, pointers);
        assert!(project.pointers.iter().all(|pointer| !pointer.is_broken(project)));
        assert_eq!(project.pointers[0].play_action_for_layer(page, desktop, source), Some(&toggle));
        assert_eq!(project.pointers[0].play_action_for_layer(page, phone_id, source), None);
        assert_eq!(project.pointers[1].play_action_for_layer(page, phone_id, nav), Some(&go));
        assert_eq!(project.pointers[1].play_action_for_layer(page, desktop, nav), None);
        let after = CanvasDocument::for_editor_layout(project, page, phone_id).unwrap();
        assert_eq!((after.css, after.js), (before.css, before.js));
        assert!(after.html.contains("First artboard"));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_unused_compatibility_definition_does_not_keep_independent_layouts_in_legacy() {
        use desegnos_core::{ElementKind, LinkedDefinition, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("unused-compatibility-component");
        let rect = Rect { x: 0., y: 0., width: 110., height: 85. };
        let mut master = empty_element(ElementKind::Embed, rect);
        master.url = Some("/later".into());
        let id = Uuid::new_v4();
        old.linked.insert(id, LinkedDefinition { id, name: "Saved legacy embed".into(), master });
        let mut text = empty_element(ElementKind::Text, Rect { x: 40., y: 25., ..rect });
        text.text = "Independent text".into();
        old.pages[0].sizes[0].legacy_elements_mut().push(text);
        let path = directory.join("Independent from library.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        let current = workspace.project().unwrap();
        assert!(current.has_only_document_layouts());
        assert!(current.pages[0].sizes[0].document_source().unwrap().html.contains("Independent text"));
        assert_eq!(current.linked, old.linked);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_import_in_a_compatibility_project_creates_private_recovery_and_only_new_source() {
        use std::collections::BTreeMap;
        let (directory,mut workspace,mut original)=file_open_fixture("scoped-import");
        original.pages[0].sizes[0]=metadata_sensitive_layout(&original.pages[0].sizes[0],800);
        let file=directory.join("Existing layout plus import.desegnos");
        drop(ProjectDatabase::create(&file,&original,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let old=workspace.project().unwrap().clone();
        assert!(!old.has_only_document_layouts());
        assert!(workspace.active.as_ref().unwrap().legacy.is_none());

        let captures=[(1440., "Desktop headline"), (390., "Phone headline")].map(|(width,text)| {
            serde_json::from_value::<desegnos_core::WebCapture>(serde_json::json!({
                "url":"https://example.invalid/index.html","route":"/site","site":"Fixture",
                "title":"Fixture","width":width,"height":700,
                "nodes":[{"tag":"h1","text":text,"rect":{"x":24,"y":28,"width":300,"height":63},
                    "styles":{"color":"#234567","fontSize":24,"display":"block"}}],
            })).unwrap()
        });
        let (imported, artwork) = desegnos_core::import_website_document(&captures, &BTreeMap::new(), &old).unwrap();
        let added=imported.pages[0].id;
        workspace.import_website(imported, artwork, BTreeMap::new()).unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        let read=|p:&Project| {
            let imported=p.page(added).unwrap();
            assert_eq!(imported.sizes.len(),2);
            for (width,text) in [(1440,"Desktop headline"),(390,"Phone headline")] {
                let source=imported.sizes.iter().find(|size| size.width==width).unwrap().document_source().unwrap();
                assert!(source.html.contains(text));
                assert_eq!(source.layer_index().unwrap().roots().len(),1);
            }
            assert_eq!(p.pages[0],old.pages[0]);
        };
        read(workspace.project().unwrap());
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,old.pages);
        workspace.with_session(Session::redo).unwrap();
        let saved=workspace.project().unwrap().clone();
        read(&saved);
        workspace.save_snapshot(&saved,None).unwrap();
        drop(workspace);
        let loaded=ProjectDatabase::open(&file).unwrap().load().unwrap().project;
        read(&loaded);
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn metadata_sensitive_layout(base: &desegnos_core::PageSize, width: u32) -> desegnos_core::PageSize {
        use desegnos_core::{ElementKind,PageCode,Rect,empty_element};
        let mut other=base.clone();
        other.id=Uuid::new_v4();
        other.label="Existing authored variant".into();
        other.width=width;
        let mut hidden=empty_element(ElementKind::Box,Rect { x:12.,y:10.,width:80.,height:20. });
        hidden.visible=false;
        other.replace_file_code(Some(PageCode {
            html:format!("<main><div id='always-hidden' data-d='{}' style='display:none'>Hidden badge</div><b>Label</b></main>",hidden.id),
            css:"#always-hidden{display:none!important} b{background:#176aba} [data-d-visible='false']+b{background:#e11b27} [data-desegnos-editor-visible='false']+b{outline:1px solid orange}".into(),
            js:String::new(),
        }.into()));
        other.replace_legacy_elements(vec![hidden].into());
        other
    }

    #[test]
    fn deleting_a_fidelity_blocker_promotes_surviving_authored_layers_in_one_edit() {
        use desegnos_core::{CanvasDocument, Command, ElementKind, Rect, empty_element};
        let (directory, mut workspace, mut original) = file_open_fixture("remove-visibility-blocker");
        let page = original.home_page_id;
        let mut legacy = metadata_sensitive_layout(&original.pages[0].sizes[0], 800);
        let size = legacy.id;
        let blocker = legacy.elements()[0].id;
        let mut label = empty_element(ElementKind::Text, Rect { x:30.,y:45.,width:200.,height:32. });
        label.text = "Keep this caption".into();
        let survivor = label.id;
        let source = legacy.code_mut().unwrap();
        source.html = source.html.replace("<b>Label</b>", &format!(r#"<b data-d="{survivor}">Keep this caption</b>"#));
        legacy.legacy_elements_mut().push(label);
        original.pages[0].sizes[0] = legacy;
        assert!(desegnos_core::prepare_document_layouts(&original, &[(page,size)]).is_err());
        let file = directory.join("Existing authored file.desegnos");
        drop(ProjectDatabase::create(&file, &original, 1).unwrap());
        let before = std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let opened = workspace.project().unwrap().clone();
        assert!(!opened.has_only_document_layouts());
        let edit = Command::RemoveElements {page_id:page,ids:vec![blocker]};
        let old_writer = opened.apply(opened.revision, edit.clone()).unwrap();
        assert!(!old_writer.has_only_document_layouts());
        let old_paint = CanvasDocument::for_editor_layout(&old_writer,page,size).unwrap();
        workspace.execute_manual_document_edit(opened.revision,edit,None).unwrap();
        let promoted = workspace.project().unwrap().clone();
        assert!(promoted.has_only_document_layouts());
        let document = promoted.pages[0].sizes[0].document_source().unwrap();
        let index = document.layer_index().unwrap();
        assert!(index.get(blocker).is_none());
        assert!(index.get(survivor).is_some());
        assert!(document.html.contains("Keep this caption"));
        let new_paint = CanvasDocument::for_editor_layout(&promoted,page,size).unwrap();
        assert_eq!((new_paint.css,new_paint.js,new_paint.assets),(old_paint.css,old_paint.js,old_paint.assets));
        assert_eq!(std::fs::read(&file).unwrap(),before);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,opened.pages);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,promoted.pages);
        let saved=workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved,None).unwrap();
        drop(workspace);
        assert_eq!(ProjectDatabase::open(&file).unwrap().load().unwrap().project.pages,saved.pages);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn direct_source_publish_eliminates_an_authored_visibility_blocker_atomically() {
        use desegnos_core::{Command, ElementPatch};
        let (directory,mut workspace,mut original)=file_open_fixture("publish-unblocked-visibility");
        original.pages[0].sizes[0]=metadata_sensitive_layout(&original.pages[0].sizes[0],800);
        let page=original.home_page_id;
        let size=original.pages[0].base_size_id();
        let badge=original.pages[0].sizes[0].elements()[0].id;
        let file=directory.join("Legacy hidden badge.desegnos");
        drop(ProjectDatabase::create(&file,&original,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let prior=workspace.project().unwrap().clone();
        assert!(!prior.has_only_document_layouts());
        let layout=prior.pages[0].size(size).unwrap();
        let mut draft=layout.code().unwrap().as_ref().clone();
        draft.css=draft.css.replace("#always-hidden{display:none!important}","");
        workspace.execute_manual_document_edit(prior.revision,Command::SetLayoutCode {
            page_id:page,size_id:size,code:draft.clone(),
        },None).unwrap();
        let promoted=workspace.project().unwrap().clone();
        let source=promoted.pages[0].size(size).unwrap().document_source().unwrap();
        assert!(promoted.has_only_document_layouts());
        assert_eq!(source.css,draft.css);
        assert!(source.layer_index().unwrap().get(badge).is_some());
        assert!(!desegnos_core::document_layer_projection(&promoted,page,size,badge).unwrap().visible);
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,prior.pages);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(workspace.project().unwrap().pages,promoted.pages);
        let revision=workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id:badge,size_id:Some(size),visible:Some(true),..Default::default() }],
        },None).unwrap();
        assert!(desegnos_core::document_layer_projection(workspace.project().unwrap(),page,size,badge).unwrap().visible);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        let saved=workspace.project().unwrap().clone();
        workspace.save_snapshot(&saved,None).unwrap();
        drop(workspace);
        assert_eq!(ProjectDatabase::open(&file).unwrap().load().unwrap().project.pages,saved.pages);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_code_blocks_keep_editable_literal_source_and_language() {
        use desegnos_core::{Command,ElementKind,ElementPatch,Rect,empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("old-native-code-block");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let previous="\n<article>Keep literal & text</article>\n";
        let code=empty_element(ElementKind::Code { language:"html".into(),source:previous.into() },
            Rect { x:30.,y:40.,width:260.,height:130. });
        let id=code.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(code);
        let path=directory.join("Old code block.desegnos");
        drop(ProjectDatabase::create(&path,&old,1).unwrap());
        let bytes=std::fs::read(&path).unwrap();
        workspace.open_path(&path,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let read=|project:&Project| desegnos_core::document_layer_projection(project,page,size,id).unwrap();
        assert_eq!(read(live).kind,ElementKind::Code { language:"html".into(),source:previous.into() });
        let revision=live.revision;
        let updated="\n<p>Source edit, not HTML execution</p>\n";
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch {
                id,size_id:Some(size),language:Some("xml".into()),source:Some(updated.into()),..Default::default()
            }],
        })).unwrap();
        let edited=workspace.project().unwrap();
        assert_eq!(read(edited).kind,ElementKind::Code { language:"xml".into(),source:updated.into() });
        let html=&edited.pages[0].sizes[0].document_source().unwrap().html;
        assert!(html.contains("&lt;p&gt;Source edit, not HTML execution&lt;/p&gt;"));
        assert_eq!(std::fs::read(&path).unwrap(),bytes);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(read(workspace.project().unwrap()).kind,ElementKind::Code { language:"html".into(),source:previous.into() });
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn mixed_layout_moves_keep_original_bytes_and_recover_private_history_in_both_directions() {
        use desegnos_core::{Command, ElementKind, ElementMove, PageCode, Rect, empty_element};
        for reverse in [false,true] {
            let (directory,mut workspace,mut legacy) = file_open_fixture("mixed-move-private");
            let page = legacy.home_page_id;
            let original_size = legacy.pages[0].base_size_id();
            let document_size = Uuid::new_v4();
            let document_layer = Uuid::new_v4();
            let before_rect = Rect { x:40.,y:32.,width:125.,height:96. };
            let older = empty_element(ElementKind::Box,before_rect);
            let old_id = older.id;
            let keep_legacy = empty_element(ElementKind::Textarea,Rect { x:240., ..before_rect });
            legacy.pages[0].sizes[0].replace_legacy_elements(vec![older,keep_legacy].into());
            let mut doc=legacy.pages[0].sizes[0].clone();
            doc.id=document_size;
            doc.label="Phone".into();
            doc.x=1000.;
            doc.width=430;
            doc.replace_legacy_elements(Default::default());
            doc.replace_file_code(Some(PageCode {
                html:format!(r#"<main><button data-d="{document_layer}" style="position:absolute;left:40px;top:32px;width:125px;height:96px">Kept artwork</button></main>"#),
                css:String::new(),js:String::new(),
            }.into()));
            legacy.pages[0].sizes.push(doc);
            let untouched=metadata_sensitive_layout(&legacy.pages[0].sizes[0],510);
            legacy.pages[0].sizes.push(untouched);
            let file=directory.join("Mixed work.desegnos");
            let database=ProjectDatabase::create(&file,&legacy,1).unwrap();
            let old_version=database.stamp().unwrap().version;
            drop(database);
            let bytes=std::fs::read(&file).unwrap();
            workspace.open_path_with_layout_migration(&file,false,false,false).unwrap();
            assert!(workspace.active.as_ref().unwrap().legacy.is_none(),"the explicit compatibility fixture starts with original artwork");
            let live=workspace.project().unwrap();
            let revision=live.revision;
            let motion=|rect| Command::MoveElements { moves:vec![ElementMove {
                id:old_id,to_page_id:page,to_parent_id:None,index:0,rect,size_id:Some(document_size),
            }] };
            assert!(workspace.execute_manual_document_edit(revision,motion(Rect { width:f64::NAN,..before_rect }),None).is_err());
            assert!(workspace.active.as_ref().unwrap().legacy.is_none());
            assert_eq!(std::fs::read(&file).unwrap(),bytes);

            let action=if reverse {
                Command::MoveDocumentClipboard {
                    bundle:workspace.project().unwrap().capture_authored_copy(&[(page,document_size,document_layer)]).unwrap().unwrap(),
                    page_id:page,size_id:original_size,parent_id:None,offset:0.,offset_xy:Some([20.,25.]),
                }
            } else {
                motion(Rect { x:55.,y:65.,..before_rect })
            };
            workspace.execute_manual_document_edit(revision, action, None).unwrap();
            assert!(workspace.active.as_ref().unwrap().legacy.is_some());
            let expected=workspace.project().unwrap().clone();
            workspace.with_session(Session::undo).unwrap();
            assert_eq!(workspace.project().unwrap().pages,legacy.pages);
            workspace.with_session(Session::redo).unwrap();
            assert_eq!(workspace.project().unwrap().pages,expected.pages);
            workspace.flush_recovery();
            assert_eq!(std::fs::read(&file).unwrap(),bytes);
            drop(workspace);
            let mut recovered=fixture_workspace(directory.join("app")).unwrap();
            recovered.recover(Some(legacy.id)).unwrap();
            assert_eq!(recovered.project().unwrap().pages,expected.pages);
            assert_eq!(std::fs::read(&file).unwrap(),bytes);
            let saved=recovered.project().unwrap().clone();
            if reverse {
                recovered.save_snapshot(&saved,None).unwrap();
                drop(recovered);
            } else {
                assert!(!saved.has_only_document_layouts());
                let sidecar=recovered.legacy_work_path(legacy.id);
                let state=recovered.active.as_mut().unwrap();
                state.open_private_history().unwrap();
                let work=state.legacy.as_ref().unwrap();
                state.file.as_ref().unwrap().save_checked_with_private_history(
                    &saved,state.stamp.as_ref(),&[],None,3,
                    work.file.as_ref(),Some(&work.recovery.base_manifest),
                ).unwrap();
                drop(recovered);
                assert!(sidecar.exists());
                let mut interrupted=fixture_workspace(directory.join("app")).unwrap();
                interrupted.recover(Some(legacy.id)).unwrap();
                assert_eq!(interrupted.project().unwrap(),&saved);
                assert!(!interrupted.active_dirty() && !sidecar.exists());
                drop(interrupted);
            }
            let reopened=ProjectDatabase::open(&file).unwrap();
            assert_eq!(reopened.load().unwrap().project,saved);
            assert_eq!(reopened.version_project(old_version).unwrap(),legacy);
            drop(reopened);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn ordinary_native_open_keeps_download_link_and_pinned_colour_editable() {
        use desegnos_core::{CanvasDocument, ColourStyle, Command, ElementKind, ElementPatch, Rect, empty_element};
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-native-linked-button");
        let page = legacy.home_page_id;
        let size = legacy.pages[0].base_size_id();
        let colour = Uuid::new_v4();
        legacy.styles.colours.push(ColourStyle { id:colour,name:"CTA".into(),value:"#9642bd".into() });
        let mut cta = empty_element(ElementKind::Button,Rect { x:40.,y:30.,width:140.,height:76. });
        cta.name = Some("Download".into());
        cta.text = "Download".into();
        cta.url = Some("https://example.invalid/download".into());
        cta.meta.link_new_tab = true;
        cta.style.references.fill = Some(colour);
        cta.style.fill = Some("#9642bd".into());
        let id = cta.id;
        legacy.pages[0].sizes[0].legacy_elements_mut().push(cta);
        let before = CanvasDocument::for_editor_layout(&legacy,page,size).unwrap();
        let file = directory.join("Old link.desegnos");
        drop(ProjectDatabase::create(&file,&legacy,1).unwrap());
        let bytes = std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let current = workspace.project().unwrap();
        assert!(current.has_only_document_layouts());
        let read = |project: &Project| desegnos_core::document_layer_projection(project,page,size,id).unwrap();
        let live = read(current);
        assert_eq!(live.kind,ElementKind::Button);
        assert_eq!(live.url.as_deref(),Some("https://example.invalid/download"));
        assert!(live.meta.link_new_tab);
        assert_eq!(live.style.references.fill,Some(colour));
        assert_eq!(CanvasDocument::for_editor_layout(current,page,size).unwrap().css,before.css);
        let original = current.pages[0].sizes[0].document_source().unwrap().clone();
        let revision = current.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),
                url:Some(Some("https://example.invalid/other".into())),..Default::default() }],
        })).unwrap();
        let changed = read(workspace.project().unwrap());
        assert!(changed.meta.link_new_tab);
        assert_eq!(changed.url.as_deref(),Some("https://example.invalid/other"));
        assert_eq!(changed.style.references.fill,Some(colour));
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(),&original);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_open_keeps_form_control_types_visible_values_and_source_bytes() {
        use desegnos_core::{CanvasDocument, ElementKind, InputType, Rect, empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("old-form-controls");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut email=empty_element(ElementKind::Input { input_type:InputType::Email },
            Rect { x:30.,y:40.,width:150.,height:80. });
        email.text="name@example.invalid".into();
        let mut select=empty_element(ElementKind::Select { options:vec!["Red".into(),"Blue".into()] },
            Rect { x:220.,y:40.,width:150.,height:80. });
        select.text="Blue".into();
        let mut radio=empty_element(ElementKind::Radio,Rect { x:30.,y:160.,width:150.,height:55. });
        radio.text="Include art".into();
        let mut textarea=empty_element(ElementKind::Textarea,Rect {
            x:220.,y:160.,width:150.,height:100.,
        });
        textarea.text="\nKeep line breaks\nSecond line".into();
        let (email_id,select_id,radio_id,textarea_id)=(email.id,select.id,radio.id,textarea.id);
        old.pages[0].sizes[0].replace_legacy_elements(vec![email,select,radio,textarea].into());
        let before=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        let path=directory.join("Old form controls.desegnos");
        drop(ProjectDatabase::create(&path,&old,1).unwrap());
        let bytes=std::fs::read(&path).unwrap();
        workspace.open_path(&path,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let read=|id| desegnos_core::document_layer_projection(live,page,size,id).unwrap();
        assert_eq!(read(email_id).kind,ElementKind::Input { input_type:InputType::Email });
        assert_eq!(read(email_id).text,"name@example.invalid");
        assert_eq!(read(select_id).text,"Blue");
        assert_eq!(read(radio_id).kind,ElementKind::Radio);
        assert_eq!(read(radio_id).text,"Include art");
        assert_eq!(read(textarea_id).kind,ElementKind::Textarea);
        assert_eq!(read(textarea_id).text,"\nKeep line breaks\nSecond line");
        assert_eq!(CanvasDocument::for_editor_layout(live,page,size).unwrap().css,before.css);
        assert_eq!(std::fs::read(&path).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_validates_authored_controls_without_changing_their_html_or_css() {
        use desegnos_core::{Command, ElementKind, ElementPatch, InputType, PageCode, Rect, empty_element};
        for real_input in [true, false] {
            let (directory, mut workspace, mut old) = file_open_fixture("authored-form-migration");
            let page = old.home_page_id;
            let size = old.pages[0].base_size_id();
            let rect = Rect { x: 10., y: 20., width: 195., height: 40. };
            let input = empty_element(ElementKind::Input { input_type: InputType::Text }, rect);
            let radio = empty_element(ElementKind::Radio, rect);
            let select = empty_element(ElementKind::Select { options: vec!["Annual".into()] }, rect);
            let textarea = empty_element(ElementKind::Textarea, rect);
            let (input_id, radio_id, select_id, textarea_id) = (input.id, radio.id, select.id, textarea.id);
            old.pages[0].sizes[0].replace_legacy_elements(vec![input, radio, select, textarea].into());
            let body = if real_input {
                r#"<input id="email" placeholder="Email" />"#
            } else {
                "<span>This is not a control</span>"
            };
            let css = "form > label:first-child input{border:2px solid blue} select{color:purple} textarea{white-space:pre-wrap}";
            let js = "document.querySelector('form').addEventListener('submit', event => event.preventDefault());";
            old.pages[0].sizes[0].replace_file_code(Some(PageCode {
                html: format!(r#"<form><label data-d="{input_id}">{body}</label><label data-d="{radio_id}"><input type="RADIO" checked>Retain plan</label><select data-d="{select_id}"><option value="m">Monthly</option><option value="a" selected>Annual</option></select><textarea data-d="{textarea_id}">A &amp; B</textarea></form>"#),
                css: css.into(), js: js.into(),
            }.into()));
            let path = directory.join("Authored controls.desegnos");
            drop(ProjectDatabase::create(&path, &old, 1).unwrap());
            let bytes = std::fs::read(&path).unwrap();
            workspace.open_path(&path, false).unwrap();
            let current = workspace.project().unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            if real_input {
                assert!(current.has_only_document_layouts());
                let read = |project: &Project, id| desegnos_core::document_layer_projection(project, page, size, id).unwrap();
                assert_eq!(read(current, input_id).text, "Email");
                assert_eq!(read(current, radio_id).kind, ElementKind::Radio);
                assert_eq!(read(current, select_id).text, "Annual");
                assert_eq!(read(current, textarea_id).text, "A & B");
                let previous = current.pages[0].sizes[0].document_source().unwrap().clone();
                let revision = current.revision;
                assert_eq!(previous.css, css);
                assert_eq!(previous.js, js);
                let command = Command::UpdateElements { page_id: page, patches: vec![
                    ElementPatch { id: input_id, size_id: Some(size), text: Some("Your email".into()), ..Default::default() },
                    ElementPatch { id: select_id, size_id: Some(size), text: Some("Monthly".into()), ..Default::default() },
                ] };
                workspace.with_session(|session| session.execute(revision, command)).unwrap();
                let changed = workspace.project().unwrap();
                assert_eq!(read(changed, input_id).text, "Your email");
                assert_eq!(read(changed, select_id).text, "Monthly");
                let code = changed.pages[0].sizes[0].document_source().unwrap();
                assert_eq!(code.css, css);
                assert_eq!(code.js, js);
                assert!(code.html.contains(r#"value="m""#) && code.html.contains(r#"value="a""#));
                workspace.with_session(|session| session.undo()).unwrap();
                assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &previous);
            } else {
                assert!(current.pages[0].sizes[0].document_source().is_none());
                assert_eq!(current.pages[0].sizes[0], old.pages[0].sizes[0]);
            }
            drop(workspace);
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn simple_authored_css_command_switches_only_the_edited_scope_to_source() {
        use desegnos_core::{Command, ElementKind, PageCode, Rect, empty_element};
        use std::collections::BTreeMap;
        let (directory, mut workspace, mut original) = file_open_fixture("css-patch-source-scope");
        let page = original.home_page_id;
        let size = original.pages[0].base_size_id();
        let item = empty_element(ElementKind::Button, Rect { x: 30., y: 40., width: 180., height: 70. });
        let id = item.id;
        original.pages[0].sizes[0].legacy_elements_mut().push(item);
        let css = ".cta{border:0;background:conic-gradient(red, yellow, red);color:blue} .cta:hover{opacity:.8}";
        let js = "document.querySelector('#cta').onclick=()=>document.title='Kept';";
        original.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><button id="cta" class="cta" data-d="{id}">Styled</button></main>"#),
            css: css.into(), js: js.into(),
        }.into()));
        let phone = metadata_sensitive_layout(&original.pages[0].sizes[0], 390);
        original.pages[0].sizes.push(phone.clone());
        let path = directory.join("Patch legacy CSS.desegnos");
        drop(ProjectDatabase::create(&path, &original, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path_with_layout_migration(&path, false, false, false).unwrap();
        assert!(workspace.project().unwrap().pages[0].sizes[0].document_source().is_none());
        let command = Command::PatchLayoutCss {
            page_id: page, size_id: size, selector_id: id.to_string(), breakpoint_max_width: None,
            declarations: BTreeMap::from([("border-radius".into(), Some("21px".into()))]),
        };
        let revision = workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision, command, None).unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        let live = workspace.project().unwrap();
        let code = live.pages[0].sizes[0].document_source().unwrap().clone();
        assert!(code.css.starts_with(css));
        assert_eq!(code.js, js);
        assert_eq!(desegnos_core::resolve_element_css_property_for_width(&code.html, &code.css, id, "border-radius", 800.).as_deref(), Some("21px"));
        assert_eq!(live.pages[0].sizes[1], phone);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, original.pages);
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &code);
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover(Some(original.id)).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &code);
        assert_eq!(workspace.project().unwrap().pages[0].sizes[1], phone);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_runtime_text_edit_upgrades_its_authored_scope_without_changing_ai_draft_representation() {
        use desegnos_core::{Command, ElementKind, ElementPatch, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut old) = file_open_fixture("authored-text-edit-source");
        let page = old.home_page_id;
        let size = old.pages[0].base_size_id();
        let mut text = empty_element(ElementKind::Text, Rect { x: 40., y: 35., width: 200., height: 80. });
        text.text = "Before only".into();
        let id = text.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(text);
        let css = "main > h2:first-child + div {color:#a158c4}";
        let js = "document.querySelector('#owned').onclick=()=>document.title='Kept';";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><h2 data-d="{id}" id="owned">Before only</h2><div>Unrelated</div></main>"#),
            css: css.into(), js: js.into(),
        }.into()));
        let phone = metadata_sensitive_layout(&old.pages[0].sizes[0], 390);
        old.pages[0].sizes.push(phone.clone());
        let path = directory.join("Legacy text.desegnos");
        drop(ProjectDatabase::create(&path, &old, 1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let command = Command::UpdateElements { page_id: page, patches: vec![
            ElementPatch { id, size_id: Some(size), text: Some("New heading".into()), ..Default::default() },
        ] };
        let draft = old.apply(old.revision, command.clone()).unwrap();
        assert!(draft.pages[0].sizes[0].document_source().is_none());
        assert_eq!(draft.pages[0].sizes[0].elements()[0].text, "New heading");
        assert_eq!(old.pages[0].sizes[0].elements()[0].text, "Before only");

        workspace.open_path_with_layout_migration(&path, false, false, false).unwrap();
        let revision = workspace.project().unwrap().revision;
        workspace.execute_manual_document_edit(revision, command, None).unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        let live = workspace.project().unwrap();
        let edited = live.pages[0].sizes[0].document_source().unwrap().clone();
        assert_eq!(edited.css, css);
        assert_eq!(edited.js, js);
        let read = desegnos_core::document_layer_projection(live, page, size, id).unwrap();
        assert_eq!(read.text, "New heading");
        let block = desegnos_core::focused_page_html(&edited.html, &[id]);
        assert!(block.iter().any(|entry| entry.opening_tag.contains(r#"id="owned""#) && entry.element.ends_with(">New heading</h2>")));
        assert!(edited.html.contains("<div>Unrelated</div>"));
        assert_eq!(live.pages[0].sizes[1], phone);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, old.pages);
        workspace.with_session(Session::redo).unwrap();
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover(Some(old.id)).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].document_source().unwrap(), &edited);
        assert_eq!(workspace.project().unwrap().pages[0].sizes[1], phone);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn publishing_old_code_uses_private_recovery_without_converting_other_layouts() {
        use desegnos_core::{CodeDraft, Command, ElementKind, LayoutCodeDraft, PageCode, Rect, empty_element};
        let (directory,mut workspace,mut project)=file_open_fixture("publish-legacy-code");
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let element=empty_element(ElementKind::Button,Rect { x:35.,y:40.,width:130.,height:70. });
        let layer=element.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(element);
        let old_css="#btn{color:blue}";
        let new_css="#btn{color:#aa356c} /* preserve comment */\r\n";
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><button id="btn" data-d="{layer}">Old authored label</button></main>"#),
            css:old_css.into(),js:String::new(),
        }.into()));
        let other=metadata_sensitive_layout(&project.pages[0].sizes[0],390);
        project.pages[0].sizes.push(other.clone());
        let file=directory.join("Old code editing.desegnos");
        drop(ProjectDatabase::create(&file,&project,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path_with_layout_migration(&file,false,false,false).unwrap();
        let initial=workspace.project().unwrap();
        assert!(initial.pages[0].sizes[0].document_source().is_none());
        let revision=initial.revision;
        let old_html=initial.pages[0].sizes[0].code().unwrap().html.clone();
        let new_html=old_html.replace("Old authored label", "<span>Edited label &amp; icon</span>");
        let command=Command::PublishCodeDrafts { layouts:vec![LayoutCodeDraft {
            page_id:page,size_id:size,html:Some(CodeDraft { expected:old_html,text:new_html }),js:None,
            css:Some(CodeDraft { expected:old_css.into(),text:new_css.into() }),
        }] };
        workspace.execute_manual_document_edit(revision, command, None).unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        let actual=workspace.project().unwrap();
        assert_eq!(actual.pages[0].sizes[0].document_source().unwrap().css,new_css);
        assert!(actual.pages[0].sizes[0].document_source().unwrap().html.contains("<span>Edited label &amp; icon</span>"));
        assert_eq!(actual.pages[0].sizes[1],other);
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        let mut recovered=fixture_workspace(directory.join("app")).unwrap();
        recovered.recover(Some(project.id)).unwrap();
        let actual=recovered.project().unwrap().clone();
        assert_eq!(actual.pages[0].sizes[0].document_source().unwrap().css,new_css);
        assert!(actual.pages[0].sizes[0].document_source().unwrap().html.contains("<span>Edited label &amp; icon</span>"));
        assert_eq!(actual.pages[0].sizes[1],other);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        recovered.save_snapshot(&actual,None).unwrap();
        drop(recovered);
        assert_eq!(ProjectDatabase::open(&file).unwrap().load().unwrap().project,actual);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_open_keeps_authored_stack_selectors_behaviour_and_real_parent() {
        use desegnos_core::{CanvasDocument,ElementKind,ElementLayout,PageCode,Rect,
            StackAlign,StackDirection,StackJustify,empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("authored-stack-document");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut stack=empty_element(ElementKind::Group,Rect { x:40.,y:40.,width:300.,height:160. });
        stack.layout=ElementLayout::Stack { direction:StackDirection::Row,gap:18.,padding:12.,
            align:StackAlign::Start,justify:StackJustify::Start,wrap:false };
        let first=empty_element(ElementKind::Button,Rect { x:12.,y:12.,width:100.,height:50. });
        let second=empty_element(ElementKind::Text,Rect { x:130.,y:12.,width:100.,height:50. });
        let (owner,button,text)=(stack.id,first.id,second.id);
        stack.children=vec![first,second];
        old.pages[0].sizes[0].legacy_elements_mut().push(stack.clone());
        let css="main > .stack {display:flex;gap:18px;padding:12px;align-items:flex-start} .stack > button + span {color:#337a55} .stack button:hover {opacity:.6}";
        let js="document.querySelector('#cta').onclick=()=>document.title='clicked'";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><section class="stack" data-d="{owner}"><button id="cta" data-d="{button}">Run</button><span data-d="{text}">Keep optical colour</span></section></main>"#),
            css:css.into(),js:js.into(),
        }.into()));
        let previous=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        let file=directory.join("Old authored stack.desegnos");
        drop(ProjectDatabase::create(&file,&old,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let source=live.pages[0].sizes[0].document_source().unwrap();
        assert_eq!(source.css,css);
        assert_eq!(source.js,js);
        assert_eq!(source.layer_index().unwrap().get(owner).unwrap().children,[button,text]);
        let view=desegnos_core::document_layer_projection(live,page,size,owner).unwrap();
        assert_eq!(view.layout,stack.layout);
        assert_eq!(CanvasDocument::for_editor_layout(live,page,size).unwrap().css,previous.css);
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_authored_open_bakes_link_semantics_without_replacing_click_handlers() {
        use desegnos_core::{CanvasDocument, ElementKind, PageCode, Rect, empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("authored-download-link");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut cta=empty_element(ElementKind::Button,Rect { x:40.,y:35.,width:160.,height:70. });
        cta.url=Some("https://example.invalid/download".into());
        cta.meta.link_new_tab=true;
        let layer=cta.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(cta);
        let css="#download{background:#734dea} #download:hover::after{content:'!'}";
        let js="document.querySelector('#download').onclick=()=>document.body.dataset.downloaded='true'";
        old.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><button id="download" data-d="{layer}"><span>Download</span></button></main>"#),
            css:css.into(),js:js.into(),
        }.into()));
        let rendered=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        assert!(rendered.html.contains("https://example.invalid/download"));
        let file=directory.join("Old authored download.desegnos");
        drop(ProjectDatabase::create(&file,&old,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let view=desegnos_core::document_layer_projection(live,page,size,layer).unwrap();
        assert_eq!(view.kind,ElementKind::Button);
        assert_eq!(view.url.as_deref(),Some("https://example.invalid/download"));
        assert!(view.meta.link_new_tab);
        let source=live.pages[0].sizes[0].document_source().unwrap();
        assert_eq!(source.css,css);
        assert_eq!(source.js,js);
        assert!(source.html.contains(r#"id="download""#) && source.html.contains("<span>Download</span>"));
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_media_open_keeps_source_urls_and_edits_only_the_selected_media() {
        use desegnos_core::{CanvasDocument,Command,ElementKind,ElementPatch,Rect,empty_element};
        let (directory,mut workspace,mut old)=file_open_fixture("old-native-media");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut video=empty_element(ElementKind::Video,Rect { x:35.,y:40.,width:250.,height:125. });
        video.url=Some("https://example.invalid/fixture.mp4".into());
        let mut audio=empty_element(ElementKind::Audio,Rect { x:35.,y:230.,width:250.,height:80. });
        audio.url=Some("https://example.invalid/fixture.ogg".into());
        let mut frame=empty_element(ElementKind::Embed,Rect { x:360.,y:40.,width:250.,height:185. });
        frame.url=Some("https://example.invalid/fixture.html".into());
        let (video_id,audio_id,frame_id)=(video.id,audio.id,frame.id);
        old.pages[0].sizes[0].replace_legacy_elements(vec![video,audio,frame].into());
        let old_css=CanvasDocument::for_editor_layout(&old,page,size).unwrap().css;
        let file=directory.join("Old native media.desegnos");
        drop(ProjectDatabase::create(&file,&old,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let read=|project:&Project,id| desegnos_core::document_layer_projection(project,page,size,id).unwrap();
        assert_eq!(read(live,video_id).kind,ElementKind::Video);
        assert_eq!(read(live,audio_id).kind,ElementKind::Audio);
        assert_eq!(read(live,frame_id).kind,ElementKind::Embed);
        assert_eq!(CanvasDocument::for_editor_layout(live,page,size).unwrap().css,old_css);
        let before=live.pages[0].sizes[0].code().cloned();
        let revision=live.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id:audio_id,size_id:Some(size),
                url:Some(Some("https://example.invalid/updated.ogg".into())),..Default::default() }],
        })).unwrap();
        let live=workspace.project().unwrap();
        assert_eq!(read(live,audio_id).url.as_deref(),Some("https://example.invalid/updated.ogg"));
        assert_eq!(read(live,video_id).url.as_deref(),Some("https://example.invalid/fixture.mp4"));
        assert_eq!(read(live,frame_id).url.as_deref(),Some("https://example.invalid/fixture.html"));
        assert!(live.pages[0].sizes[0].code().unwrap().html.contains("sandbox="));
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages[0].sizes[0].code(),before.as_ref());
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_project_open_keeps_internal_embed_route_until_explicit_save() {
        ordinary_internal_embed_migration(false,false);
    }

    #[test]
    fn ordinary_native_project_open_keeps_linked_internal_embed_route() {
        ordinary_internal_embed_migration(true,false);
    }

    #[test]
    fn ordinary_mixed_project_open_keeps_internal_embed_until_explicit_save() {
        ordinary_internal_embed_migration(false,true);
    }

    fn ordinary_internal_embed_migration(linked: bool,mixed:bool) {
        use desegnos_core::{BoundaryKind, CanvasDocument, Command, ElementKind, ElementPatch,
            Rect, empty_element};
        let (directory,mut workspace,old)=file_open_fixture("old-native-internal-embed");
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut session=Session::new(old).unwrap();
        for (index, (name, path)) in [("Details","/details"),("Support","/support")].into_iter().enumerate() {
            session.execute(session.project().revision,Command::AddCanvasPage {
                name:name.into(),path:path.into(),moves:vec![],reference:vec![],
                size:desegnos_core::StoredPageSize { id:Uuid::new_v4(),label:"Desktop".into(),width:600,height:400,
                    kind:BoundaryKind::Page,x:1400. * (index as f64 + 1.),y:0.,
                    elements:Default::default(),code:None }.into(),
            }).unwrap();
        }
        let mut old=session.project().clone();
        let mut frame=empty_element(ElementKind::Embed,Rect { x:35.,y:45.,width:420.,height:250. });
        frame.url=Some("/details".into());
        let id=frame.id;
        old.pages[0].sizes[0].legacy_elements_mut().push(frame);
        if linked {
            old = old.apply(old.revision,Command::LinkElements { ids:vec![id],source_id:Some(id) }).unwrap();
        }
        if mixed {
            let mut caption=empty_element(ElementKind::Text,Rect{x:480.,y:45.,width:140.,height:60.});
            caption.text="Keep authored caption".into();
            let caption_id=caption.id;
            old.pages[0].sizes[0].legacy_elements_mut().push(caption);
            old.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode{
                html:format!(r#"<!doctype html><html><body><main><template data-desegnos-model data-d="{id}"></template><b data-d="{caption_id}" id="caption">Keep authored caption</b></main></body></html>"#),
                css:"#caption {color:#a95427}".into(),js:"document.getElementById('caption').dataset.kept='yes';".into(),
            }.into()));
        }
        let original=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
        let file=directory.join("Old native embed.desegnos");
        drop(ProjectDatabase::create(&file,&old,1).unwrap());
        let bytes=std::fs::read(&file).unwrap();
        workspace.open_path(&file,false).unwrap();
        let live=workspace.project().unwrap();
        assert!(live.has_only_document_layouts());
        let get_url=|p:&Project| desegnos_core::document_layer_projection(p,page,size,id).unwrap().url;
        assert_eq!(get_url(live).as_deref(),Some("/details"));
        let opened=CanvasDocument::for_editor_layout(live,page,size).unwrap();
        if linked {
            let source=live.pages[0].sizes[0].document_source().unwrap();
            assert!(desegnos_core::DocumentComponentIndex::from_code(live,source).unwrap().instance(id).is_some());
            assert_eq!(live.linked,old.linked);
            assert!(opened.html.contains("<iframe"));
        } else if mixed {
            let source=live.pages[0].sizes[0].document_source().unwrap();
            assert!(!source.html.contains("data-desegnos-model"));
            assert!(source.html.contains("Keep authored caption"));
            assert!(source.html.contains("<iframe"));
            assert!(source.css.starts_with("#caption {color:#a95427}"));
            assert_eq!(source.js,"document.getElementById('caption').dataset.kept='yes';");
            assert_eq!(opened.js,original.js);
        }else{
            assert_eq!(opened.html, original.html);
        }
        assert_eq!(opened.css, original.css);
        assert_eq!(opened.assets, original.assets);
        let revision=live.revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),
                url:Some(Some("/support".into())),..Default::default() }],
        })).unwrap();
        assert_eq!(get_url(workspace.project().unwrap()).as_deref(),Some("/support"));
        assert_eq!(std::fs::read(&file).unwrap(),bytes);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(get_url(workspace.project().unwrap()).as_deref(),Some("/details"));
        workspace.with_session(Session::redo).unwrap();
        assert_eq!(get_url(workspace.project().unwrap()).as_deref(),Some("/support"));
        workspace.save_snapshot(&workspace.project().unwrap().clone(),None).unwrap();
        drop(workspace);
        assert_ne!(std::fs::read(&file).unwrap(),bytes);
        let saved=ProjectDatabase::open(&file).unwrap().load().unwrap().project;
        assert!(saved.has_only_document_layouts());
        assert_eq!(get_url(&saved).as_deref(),Some("/support"));
        if mixed {
            let code=saved.pages[0].sizes[0].document_source().unwrap();
            assert!(code.html.contains("Keep authored caption"));
            assert_eq!(code.js,"document.getElementById('caption').dataset.kept='yes';");
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_native_open_preserves_plain_play_actions_and_scope() {
        use desegnos_core::{CanvasDocument,ElementKind,ExportBehaviour,ExportRecord,ExportedPointer,
            PlayAction,Pointer,PointerKind,PointerSource,PointerTarget,Rect,behaviour_fingerprint,empty_element};
        use std::collections::BTreeMap;
        for (cached, classified) in [(false,false),(true,false),(false,true),(true,true)] {
            let (directory,mut workspace,mut old)=file_open_fixture("old-native-play");
            let page=old.home_page_id;
            let size=old.pages[0].base_size_id();
            let mut trigger=empty_element(ElementKind::Button,Rect { x:35.,y:40.,width:150.,height:70. });
            trigger.name=Some("Play trigger".into());
            let target=empty_element(ElementKind::Box,Rect { x:260.,y:40.,width:170.,height:130. });
            let (button,box_id)=(trigger.id,target.id);
            old.pages[0].sizes[0].replace_legacy_elements(vec![trigger,target].into());
            let action=PlayAction::Toggle { element:box_id };
            let pointer=Pointer {
                id:Uuid::new_v4(),kind:PointerKind::Change,
                from:PointerSource::Element { page_id:page,element_id:button,size_id:Some(size) },
                to:PointerTarget::Element { page_id:page,element_id:box_id,size_id:Some(size) },
                wiring:None,comment:"Toggle this box".into(),play:classified.then_some(action.clone()),
                play_comment:if classified { "Toggle".into() } else { String::new() },
            };
            old.pointers.push(pointer.clone());
            let program=format!(r#"const source=document.querySelector('[data-desegnos-id="{button}"]');
                const target=document.querySelector('[data-desegnos-id="{box_id}"]');
                source.onclick=()=>{{if(source.dataset.dName===undefined)target.hidden=!target.hidden;}};"#);
            if cached {
                let record=ExportRecord {
                    id:Uuid::new_v4(),project_id:old.id,version:0,destination:String::new(),exported_at:"now".into(),
                    pages:vec![],pointers:BTreeMap::from([(pointer.id,ExportedPointer {
                        fingerprint:"a".repeat(64),comment:pointer.comment.clone(),
                    })]),behaviours:BTreeMap::from([(pointer.id,ExportBehaviour {
                        fingerprint:behaviour_fingerprint(&old,&pointer),accepted_revision:old.revision,js:program.clone(),
                    })]),
                };
                old = old.apply(old.revision, desegnos_core::Command::RecordExport { record }).unwrap();
                assert!(old.pointers[0].wiring.is_some(), "model the real previous export receipt");
            }
            let before=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
            let path=directory.join("Old native Play.desegnos");
            drop(ProjectDatabase::create(&path,&old,1).unwrap());
            let bytes=std::fs::read(&path).unwrap();
            workspace.open_path(&path,false).unwrap();
            let live=workspace.project().unwrap();
            assert!(live.has_only_document_layouts());
            assert_eq!(live.pointers, old.pointers);
            assert_eq!(live.pointer_states(), old.pointer_states());
            assert!(!live.pointers[0].is_broken(live));
            assert_eq!(live.pointers[0].play_action_for_layer(page,size,button),classified.then_some(&action));
            assert_eq!(live.pointers[0].play_action_for_layer(page,Uuid::new_v4(),button),None);
            assert_eq!(std::fs::read(&path).unwrap(),bytes);
            let after=CanvasDocument::for_editor_layout(live,page,size).unwrap();
            assert_eq!(after.js,before.js);
            if cached {
                assert!(after.html.contains("data-desegnos-editor-label=\"Play trigger\""));
                let behaviour=&live.last_export.as_ref().unwrap().behaviours[&pointer.id];
                assert_eq!(behaviour.js,program);
                assert_eq!(behaviour.fingerprint,behaviour_fingerprint(live,&pointer));
                assert!(!after.js.is_empty());
                if let Some(browser)=std::env::var_os("DESEGNOS_TEST_CHROMIUM") {
                    let temp=directory.join("play-browser");
                    std::fs::create_dir_all(&temp).unwrap();
                    for (relative,data) in &after.assets {
                        let file=temp.join(relative);
                        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                        std::fs::write(file,data.as_slice()).unwrap();
                    }
                    std::fs::write(temp.join("index.css"),&after.css).unwrap();
                    std::fs::write(temp.join("behaviours.js"),&after.js).unwrap();
                    let probe=format!(r#"<script>window.addEventListener('load',()=>{{
                        const b=document.querySelector('[data-desegnos-id="{button}"]');
                        const t=document.querySelector('[data-desegnos-id="{box_id}"]');
                        const base=t.hidden; b.click(); const middle=t.hidden; b.click();
                        if(base===t.hidden && base!==middle)document.body.dataset.result='both-toggles';
                    }});</script>"#);
                    let html=after.html.replace("</body>",&format!("{probe}</body>"));
                    let file=temp.join("index.html");
                    std::fs::write(&file,html).unwrap();
                    let output=std::process::Command::new(browser).args([
                        "--headless","--disable-gpu","--disable-background-networking","--no-first-run",
                        "--virtual-time-budget=2000","--dump-dom",
                        &format!("--user-data-dir={}/profile",temp.display()),&format!("file://{}",file.display()),
                    ]).output().unwrap();
                    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
                    let output=String::from_utf8(output.stdout).unwrap();
                    assert!(output.contains("data-result=\"both-toggles\""),"{output}");
                    eprintln!("Chromium: saved Play program still toggles both ways after ordinary Open");
                }
            }
            let edited = live.clone();
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            workspace.save_snapshot(&edited, None).unwrap();
            drop(workspace);
            let reopened=ProjectDatabase::open(&path).unwrap().load().unwrap().project;
            assert!(reopened.has_only_document_layouts());
            assert_eq!(reopened.pointers, edited.pointers);
            assert_eq!(reopened.pointer_states(), edited.pointer_states());
            assert_eq!(reopened.last_export, edited.last_export);
            assert_eq!(CanvasDocument::for_editor_layout(&reopened,page,size).unwrap(), after);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn ordinary_authored_open_keeps_a_pinned_colour_editable_and_undoable() {
        use desegnos_core::{CanvasDocument, ColourStyle, Command, ElementKind, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut legacy) = file_open_fixture("ordinary-authored-pin");
        let page = legacy.home_page_id;
        let size = legacy.pages[0].base_size_id();
        let pin = Uuid::new_v4();
        let old = ColourStyle { id:pin, name:"Primary".into(), value:"#2564c6".into() };
        legacy.styles.colours.push(old.clone());
        let mut target = empty_element(ElementKind::Box, Rect { x:32.,y:36.,width:144.,height:96. });
        let layer = target.id;
        target.style.references.fill = Some(pin);
        target.style.fill = Some(old.value.clone());
        let css = format!("#box{{background-color:var(--colour-{pin});position:absolute;left:32px;top:36px;width:144px;height:96px}}");
        legacy.pages[0].sizes[0].legacy_elements_mut().push(target);
        legacy.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><div id="box" data-d="{layer}"></div></main>"#), css, js:String::new(),
        }.into()));
        let path = directory.join("Old pinned layer.desegnos");
        drop(ProjectDatabase::create(&path,&legacy,1).unwrap());
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path,false).unwrap();
        let render = |workspace: &Workspace| {
            let project = workspace.project().unwrap();
            assert!(project.has_only_document_layouts());
            let inspector = desegnos_core::document_layer_projection(project,page,size,layer).unwrap();
            assert_eq!(inspector.style.references.fill,Some(pin));
            CanvasDocument::for_editor_layout(project,page,size).unwrap()
        };
        let before = render(&workspace);
        assert!(before.css.contains(&format!("--colour-{pin}:#2564c6")));
        let revision = workspace.project().unwrap().revision;
        workspace.with_session(|session| session.execute(revision,Command::UpdateColourStyle {
            style: ColourStyle { value:"#cd3d42".into(), ..old },
        })).unwrap();
        let changed = render(&workspace);
        assert!(changed.css.contains(&format!("--colour-{pin}:#cd3d42")));
        assert_eq!(changed.html,before.html);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(render(&workspace),before);
        assert_eq!(std::fs::read(&path).unwrap(),bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ordinary_authored_open_can_discard_or_recover_pending_desktop_without_touching_phone() {
        use desegnos_core::{CanvasTemplate, Command, ElementKind, PageCode, Rect, empty_element};
        for recover in [false, true] {
            let (directory, mut workspace, _) = file_open_fixture("ordinary-authored-recovery");
            let path = directory.join("Legacy with pending work.desegnos");
            let mut legacy = Project::untitled("Legacy recovery".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
            let page = legacy.home_page_id;
            let desktop = legacy.pages[0].base_size_id();
            let phone = legacy.pages[0].sizes.last().unwrap().id;
            let mut button = empty_element(ElementKind::Button, Rect { x:32.,y:36.,width:144.,height:96. });
            button.text = "Saved Desktop".into();
            let id = button.id;
            let saved = PageCode {
                html: format!(r#"<main><button data-d="{id}" id="cta">Saved Desktop</button></main>"#),
                css: "#cta{position:absolute;left:32px;top:36px;width:144px;height:96px;background:#bd381c}".into(),
                js: "document.querySelector('#cta').onclick=()=>document.title='kept';".into(),
            };
            let phone_sentinel = PageCode {
                html:"<main>Phone sentinel</main>".into(),
                css:"body{background:#135c78}".into(), js:"window.phone='original';".into(),
            };
            let page_state = &mut legacy.pages[0];
            page_state.size_mut(desktop).unwrap().replace_file_code(Some(saved.clone().into()));
            page_state.size_mut(desktop).unwrap().legacy_elements_mut().push(button);
            page_state.size_mut(phone).unwrap().replace_file_code(Some(phone_sentinel.clone().into()));
            drop(ProjectDatabase::create(&path,&legacy,1).unwrap());
            workspace.open_path_with_document_conversion(&path,false,false).unwrap();
            let pending = PageCode {
                html: saved.html.replace("Saved Desktop","Pending Desktop"),
                css: saved.css.replace("#bd381c","#06b18a"),
                js: saved.js.clone(),
            };
            let revision = workspace.project().unwrap().revision;
            workspace.with_session(|session| session.execute(revision, Command::SetLayoutCode {
                page_id:page, size_id:desktop, code:pending.clone(),
            })).unwrap();
            workspace.flush_recovery();
            assert_eq!(workspace.file().unwrap().load().unwrap().project, legacy);
            drop(workspace);
            let bytes = std::fs::read(&path).unwrap();
            let mut workspace = fixture_workspace(directory.join("app")).unwrap();
            assert!(matches!(workspace.open_path(&path,false),
                Err(super::ProjectOpenError::Recovery { code:"pendingRecovery",.. })));
            assert_eq!(std::fs::read(&path).unwrap(),bytes);
            if recover {
                workspace.recover(Some(legacy.id)).unwrap();
            } else {
                workspace.open_path(&path,true).unwrap();
            }
            {
                let current = workspace.project().unwrap();
                assert!(current.has_only_document_layouts());
                let boundary = current.page(page).unwrap();
                assert_eq!(&**boundary.size(phone).unwrap().document_source().unwrap(), &phone_sentinel);
                let active = boundary.size(desktop).unwrap().document_source().unwrap();
                let expected = if recover { &pending } else { &saved };
                assert_eq!(active.css, expected.css);
                assert_eq!(active.js, saved.js);
                assert_eq!(active.layer_index().unwrap().get(id).unwrap().text,
                    if recover { "Pending Desktop" } else { "Saved Desktop" });
            }
            let loaded = workspace.file().unwrap().load().unwrap();
            assert_eq!(loaded.project,legacy);
            assert_eq!(std::fs::read(&path).unwrap(),bytes);
            if recover {
                let edited = workspace.project().unwrap().clone();
                workspace.save_snapshot(&edited,None).unwrap();
                drop(workspace);
                let mut workspace = fixture_workspace(directory.join("app")).unwrap();
                workspace.open_path(&path,false).unwrap();
                assert_eq!(workspace.project().unwrap(),&edited);
            } else {
                drop(workspace);
            }
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn ordinary_native_document_open_is_read_only_until_explicit_workspace_save() {
        let (directory, mut workspace, mut project) = file_open_fixture("document-candidate");
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let sample = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box, desegnos_core::Rect { x: 40., y: 50., width: 110., height: 80. },
        );
        project.pages[0].sizes[0].legacy_elements_mut().push(sample);
        let path = directory.join("Original.desegnos");
        let old = ProjectDatabase::create(&path, &project, 1).unwrap();
        let old_version = old.stamp().unwrap().version;
        drop(old);
        let bytes = std::fs::read(&path).unwrap();
        workspace.open_path(&path, false).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!workspace.view().dirty);
        let candidate = workspace.project().unwrap().clone();
        assert!(candidate.page(page).unwrap().size(size).unwrap().elements().is_empty());
        assert!(candidate.page(page).unwrap().size(size).unwrap().code().is_some());
        rename_for_file_test(&mut workspace, "Recovered document edit");
        let edited = workspace.project().unwrap().clone();
        workspace.flush_recovery();
        assert!(workspace.active.as_ref().unwrap().legacy.as_ref().unwrap().file.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(workspace);
        let mut recovered = fixture_workspace(directory.join("app")).unwrap();
        recovered.recover(Some(project.id)).unwrap();
        assert_eq!(recovered.project().unwrap(), &edited);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        recovered.save_snapshot(&edited, None).unwrap();
        drop(recovered);
        let reopened = ProjectDatabase::open(&path).unwrap();
        assert_eq!(reopened.load().unwrap().project, edited);
        assert_eq!(reopened.version_project(old_version).unwrap(), project);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn committed_first_document_save_recovers_if_workspace_cleanup_was_interrupted() {
        let (directory, mut workspace, mut project) = file_open_fixture("committed-document-save");
        project.pages[0].sizes[0].legacy_elements_mut().push(desegnos_core::empty_element(
            desegnos_core::ElementKind::Box, desegnos_core::Rect {
                x: 20., y: 30., width: 100., height: 90.,
            },
        ));
        let path = directory.join("Previous layout.desegnos");
        let original = ProjectDatabase::create(&path, &project, 1).unwrap();
        let original_version = original.stamp().unwrap().version;
        drop(original);
        workspace.open_path_with_document_conversion(&path, false, true).unwrap();
        rename_for_file_test(&mut workspace, "Committed, cleanup interrupted");
        workspace.flush_recovery();
        let committed = workspace.project().unwrap().clone();
        let sidecar = workspace.legacy_work_path(project.id);
        let open = workspace.active.as_ref().unwrap();
        let legacy = open.legacy.as_ref().unwrap();
        let destination = open.file.as_ref().unwrap();
        destination.save_checked_with_private_history(
            &committed, open.stamp.as_ref(), &[], None, 2,
            legacy.file.as_ref(), Some(&legacy.recovery.base_manifest),
        ).unwrap();
        drop(workspace);
        assert!(sidecar.exists());
        let bytes = std::fs::read(&path).unwrap();

        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover(Some(project.id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &committed);
        assert!(!workspace.view().dirty);
        assert!(!sidecar.exists());
        assert!(workspace.read_pointer(project.id).unwrap().legacy.is_none());
        assert_eq!(workspace.file().unwrap().version_project(original_version).unwrap(), project);
        drop(workspace);
        assert!(std::fs::read(&path).unwrap() == bytes, "recognizing an existing Save rewrote the file");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_different_saved_document_with_the_same_revision_does_not_consume_recovery() {
        let (directory, mut workspace, mut project) = file_open_fixture("document-save-race");
        project.pages[0].sizes[0].legacy_elements_mut().push(desegnos_core::empty_element(
            desegnos_core::ElementKind::Box, desegnos_core::Rect {
                x: 20., y: 30., width: 100., height: 90.,
            },
        ));
        let path = directory.join("Previous layout.desegnos");
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        workspace.open_path_with_document_conversion(&path, false, true).unwrap();
        rename_for_file_test(&mut workspace, "My pending layout");
        workspace.flush_recovery();
        let pending = workspace.project().unwrap().clone();
        let sidecar = workspace.legacy_work_path(project.id);
        drop(workspace);

        let mut other = pending.clone();
        other.name = "Another saved layout with the same revision".into();
        let destination = ProjectDatabase::open(&path).unwrap();
        destination.save(&other, &[], None, 2).unwrap();
        drop(destination);
        let bytes = std::fs::read(&path).unwrap();

        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        let error = workspace.recover(Some(project.id)).unwrap_err();
        assert!(error.contains("saved in another session"));
        assert!(sidecar.exists());
        assert_eq!(workspace.legacy_recovery_work(project.id).unwrap().unwrap().project, pending);
        assert!(std::fs::read(&path).unwrap() == bytes);
        assert!(workspace.read_pointer(project.id).unwrap().legacy.is_some());
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn document_candidate_recovers_a_previous_v15_autosave_before_converting_the_saved_head() {
        let (directory, mut workspace, mut project) = file_open_fixture("legacy-v15-recovery");
        let artwork = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box, desegnos_core::Rect {
                x: 15., y: 25., width: 180., height: 120.,
            },
        );
        let layer = artwork.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(artwork);
        let path = directory.join("Old layout.desegnos");
        let db = ProjectDatabase::create(&path, &project, 1).unwrap();
        let version = db.stamp().unwrap().version;
        assert!(db.load().unwrap().source_manifest.is_none());
        drop(db);
        workspace.open_path_with_document_conversion(&path, false, false).unwrap();
        rename_for_file_test(&mut workspace, "Pending v15 work");
        let pending = workspace.project().unwrap().clone();
        workspace.flush_recovery();
        drop(workspace);
        let bytes = std::fs::read(&path).unwrap();
        let expected = desegnos_core::prepare_document_projects(&pending).unwrap();
        assert!(expected.has_only_document_layouts());
        assert!(expected.pages[0].sizes[0].code().unwrap().layer_index().unwrap().get(layer).is_some());

        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        assert!(matches!(
            workspace.open_path_with_document_conversion(&path, false, true),
            Err(super::ProjectOpenError::Recovery { code: "pendingRecovery", .. }),
        ));
        workspace.recover(Some(project.id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &expected);
        assert!(workspace.view().dirty);
        drop(workspace);
        assert!(std::fs::read(&path).unwrap() == bytes);
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover_with_document_conversion(Some(project.id), true).unwrap();
        assert_eq!(workspace.project().unwrap(), &expected);
        workspace.save_snapshot(&expected, None).unwrap();
        assert_eq!(workspace.file().unwrap().version_project(version).unwrap(), project);
        assert_eq!(workspace.file().unwrap().load().unwrap().project, expected);
        assert!(workspace.file().unwrap().autosave_work().unwrap().is_none());
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn real_process_exit_during_first_document_save_never_leaves_a_half_migrated_project() {
        const CHILD: &str = "DESEGNOS_TEST_FIRST_SAVE_CRASH_DIRECTORY";
        const AFTER_COMMIT: &str = "DESEGNOS_TEST_FIRST_SAVE_AFTER_COMMIT";
        const NAME: &str = "First save crash fixture";
        if let Some(directory) = std::env::var_os(CHILD).map(std::path::PathBuf::from) {
            let path = directory.join("Original.desegnos");
            let mut workspace = fixture_workspace(directory.join("app")).unwrap();
            workspace.open_path_with_document_conversion(&path, false, true).unwrap();
            rename_for_file_test(&mut workspace, NAME);
            workspace.flush_recovery();
            if std::env::var_os(AFTER_COMMIT).is_some() {
                let open = workspace.active.as_ref().unwrap();
                let legacy = open.legacy.as_ref().unwrap();
                open.file.as_ref().unwrap().save_checked_with_private_history(
                    workspace.project().unwrap(), open.stamp.as_ref(), &[], None, 2,
                    legacy.file.as_ref(), Some(&legacy.recovery.base_manifest),
                ).unwrap();
            }
            std::fs::write(directory.join("crash-window-ready"), b"").unwrap();
            loop { std::thread::park(); }
        }

        for committed in [false, true] {
            let (directory, workspace, mut project) = file_open_fixture("document-save-process-exit");
            project.pages[0].sizes[0].legacy_elements_mut().push(desegnos_core::empty_element(
                desegnos_core::ElementKind::Box, desegnos_core::Rect {
                    x: 16., y: 35., width: 95., height: 85.,
                },
            ));
            let path = directory.join("Original.desegnos");
            let db = ProjectDatabase::create(&path, &project, 1).unwrap();
            let old_version = db.stamp().unwrap().version;
            drop((db, workspace));
            let old_bytes = std::fs::read(&path).unwrap();
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", "workspace::tests::real_process_exit_during_first_document_save_never_leaves_a_half_migrated_project"])
                .env(CHILD, &directory).env_remove(AFTER_COMMIT);
            if committed { command.env(AFTER_COMMIT, "1"); }
            let mut child = command.spawn().unwrap();
            let ready = directory.join("crash-window-ready");
            let wait_started = std::time::Instant::now();
            while !ready.exists() && child.try_wait().unwrap().is_none()
                && wait_started.elapsed() < std::time::Duration::from_secs(10)
            {
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            let _ = child.kill();
            let killed = child.wait().unwrap();
            assert!(ready.exists(), "the child never reached the {:?} commit boundary", committed);
            assert!(!killed.success());
            let crash_bytes = std::fs::read(&path).unwrap();
            if !committed { assert!(crash_bytes == old_bytes); }

            let mut workspace = fixture_workspace(directory.join("app")).unwrap();
            workspace.recover(Some(project.id)).unwrap();
            let recovered = workspace.project().unwrap().clone();
            assert_eq!(recovered.name, NAME);
            assert!(recovered.has_only_document_layouts());
            assert_eq!(workspace.view().dirty, !committed);
            assert!(std::fs::read(&path).unwrap() == crash_bytes);
            assert_eq!(workspace.file().unwrap().version_project(old_version).unwrap(), project);
            if !committed {
                workspace.save_snapshot(&recovered, None).unwrap();
            }
            drop(workspace);
            assert_eq!(ProjectDatabase::open(&path).unwrap().load().unwrap().project, recovered);
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn failed_conversion_checks_and_preserves_pending_recovery() {
        let (directory, mut workspace, mut project) = file_open_fixture("document-conversion-recovery");
        let placeholder = Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html: format!(r#"<main><template data-d="{placeholder}" data-desegnos-model></template></main>"#),
            css: String::new(),
            js: String::new(),
        }.into()));
        assert!(desegnos_core::prepare_document_projects(&project).is_err());
        let path = directory.join("Original.desegnos");
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        workspace.open_path(&path, false).unwrap();
        rename_for_file_test(&mut workspace, "Unsaved layout should survive");
        let pending = workspace.project().unwrap().clone();
        workspace.flush_recovery();
        drop(workspace);
        let before = std::fs::read(&path).unwrap();
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        assert!(matches!(
            workspace.open_path_with_document_conversion(&path, false, true),
            Err(super::ProjectOpenError::Recovery { code: "pendingRecovery", .. })
        ));
        assert!(workspace.open_path_with_document_conversion(&path, true, true).is_err());
        assert!(std::fs::read(&path).unwrap() == before, "failed migration changed the original database");
        let file = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        assert_eq!(file.autosave_work().unwrap().unwrap().project, pending);
        drop(file);
        workspace.recover(Some(project.id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &pending);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn paint_unsafe_metadata_conversion_keeps_old_saved_and_working_artwork() {
        use desegnos_core::{ElementKind, PageCode, Rect, empty_element};
        let (directory, mut workspace, mut project) = file_open_fixture("metadata-collision-recovery");
        let mut badge = empty_element(ElementKind::Box, Rect { x:12., y:10., width:80., height:20. });
        badge.visible = false;
        let size = &mut project.pages[0].sizes[0];
        size.replace_file_code(Some(PageCode {
            html: format!("<main><div id='still-hidden' data-d='{}' style='display:none'>Hidden badge</div><b>Label</b></main>",badge.id),
            css: "#still-hidden{display:none!important} b {background:#176aba} [data-d-visible='false'] + b {background:#e11b27} [data-desegnos-editor-visible='false'] + b {outline:1px solid orange}".into(),
            js: String::new(),
        }.into()));
        size.legacy_elements_mut().push(badge);
        let path = directory.join("Original.desegnos");
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        workspace.open_path(&path, false).unwrap();
        rename_for_file_test(&mut workspace, "Unsaved artwork");
        let pending = workspace.project().unwrap().clone();
        workspace.flush_recovery();
        drop(workspace);

        let before = std::fs::read(&path).unwrap();
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        let blocked = workspace.open_path_with_document_conversion(&path, true, true).unwrap_err();
        assert!(String::from(blocked).contains("editable visibility"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let stored = ProjectDatabase::open_preserving_checkpoint(&path).unwrap();
        assert_eq!(stored.load().unwrap().project, project);
        assert_eq!(stored.autosave_work().unwrap().unwrap().project, pending);
        drop(stored);
        workspace.recover(Some(project.id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &pending);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn recent_reopens_the_saved_session_with_its_undo_history() {
        let (directory, mut workspace, project) = file_open_fixture("recent");
        let path = directory.join("Original.desegnos");
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        workspace.open_file_tab(&path, false).unwrap();
        rename_for_file_test(&mut workspace, "Edited and saved");
        let edited = workspace.project().unwrap().clone();
        workspace.save_snapshot(&edited, None).unwrap();
        assert!(!workspace.view().dirty);
        assert!(workspace.view().can_undo);

        let reopened = super::open_recent(&mut workspace, &path, false).unwrap();
        assert!(reopened.can_undo);
        #[cfg(unix)]
        {
            let sym = directory.join("Symlink.desegnos");
            let hard = directory.join("Hardlink.desegnos");
            std::os::unix::fs::symlink(&path, &sym).unwrap();
            std::fs::hard_link(&path, &hard).unwrap();
            for alias in [sym, hard] {
                workspace.open_file_tab(&alias, false).unwrap();
                assert_eq!(workspace.file().unwrap().path(), path);
                assert!(workspace.view().can_undo);
            }
        }
        assert_eq!(workspace.file().unwrap().path(), path);
        assert_eq!(workspace.open_projects().len(), 1);
        assert_eq!(workspace.project().unwrap(), &edited);
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().name, project.name);
        assert_eq!(workspace.file().unwrap().load().unwrap().project, edited);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn document_workspace_rejects_legacy_heads_and_history_without_replacing_the_active_project() {
        let (directory, _, legacy) = file_open_fixture("document-only");
        let old_path = directory.join("Old.desegnos");
        let mut old_project = legacy.clone();
        old_project.id = Uuid::new_v4();
        let old_db = ProjectDatabase::create(&old_path, &old_project, 1).unwrap();
        old_project.name = "Recovered old project".into();
        old_project.revision += 1;
        old_db.autosave(&old_project, 2).unwrap();
        drop(old_db);
        let old_bytes = std::fs::read(&old_path).unwrap();

        let current_path = directory.join("Current.desegnos");
        let db = ProjectDatabase::create(&current_path, &legacy, 1).unwrap();
        let old_version = db.load().unwrap().version;
        db.create_branch("Document").unwrap();
        let document = desegnos_core::prepare_document_projects(&legacy).unwrap();
        db.save(&document, &["Document layout".into()], None, 2).unwrap();
        let document_version = db.load().unwrap().version;
        drop(db);

        let mut workspace = Workspace::from_directory(directory.join("app"), false).unwrap();
        workspace.write_pointer_with_legacy(old_project.id, &old_path, false, None).unwrap();
        workspace.open_path(&current_path, false).unwrap();
        assert_eq!(workspace.project().unwrap(), &document);
        let error = workspace.switch_alternative("Main").unwrap_err();
        assert!(error.contains(super::LEGACY_LAYOUT_ERROR), "{error}");
        let error = workspace.restore_version(old_version).unwrap_err();
        assert!(error.contains(super::LEGACY_LAYOUT_ERROR), "{error}");
        assert_eq!(workspace.file().unwrap().load().unwrap().version, document_version);
        let error = String::from(workspace.open_path(&old_path, true).unwrap_err());
        assert!(error.contains(super::LEGACY_LAYOUT_ERROR), "{error}");
        assert_eq!(workspace.project().unwrap(), &document);
        let error = workspace.recover(Some(old_project.id)).unwrap_err();
        assert!(error.contains(super::LEGACY_LAYOUT_ERROR), "{error}");
        assert_eq!(workspace.project().unwrap(), &document);
        assert_eq!(desegnos_storage::read_autosave(&old_path).unwrap().unwrap().project, old_project);
        assert_eq!(std::fs::read(&old_path).unwrap(), old_bytes);

        drop(workspace);
        let mut workspace = Workspace::from_directory(directory.join("app"), false).unwrap();
        let error = String::from(workspace.open_path(&old_path, true).unwrap_err());
        assert!(error.contains(super::LEGACY_LAYOUT_ERROR), "{error}");
        assert!(workspace.project().is_err());
        assert_eq!(std::fs::read(&old_path).unwrap(), old_bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn document_history_keeps_legacy_alternative_and_version_payloads_intact() {
        use desegnos_core::{CanvasDocument, prepare_document_projects};

        let (directory, mut workspace, _) = file_open_fixture("canonical-history");
        let path = directory.join("Legacy alternatives.desegnos");
        std::fs::write(
            &path, include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite"),
        ).unwrap();
        let db = ProjectDatabase::open(&path).unwrap();
        let original = db.load().unwrap();
        db.create_branch("Native").unwrap();
        db.save(&original.project, &["Saved native layout".into()], None, 2).unwrap();
        let native = db.load().unwrap();
        let native_anchor = db.saved_manifest_anchor(&db.stamp().unwrap()).unwrap();
        assert!(native.source_manifest.is_none());
        assert!(!native.project.has_only_document_layouts());
        db.create_branch("Canonical").unwrap();
        let canonical = prepare_document_projects(&original.project).unwrap();
        db.save(&canonical, &["Converted layout".into()], None, 3).unwrap();
        drop(db);

        workspace.open_path(&path, false).unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        workspace.restore_version(original.version).unwrap();
        let file = workspace.file().unwrap();
        assert!(file.load().unwrap().project.has_only_document_layouts());
        assert_eq!(file.version_project(original.version).unwrap(), original.project);
        workspace.with_session(Session::undo).unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        workspace.with_session(Session::redo).unwrap();

        workspace.switch_alternative("Native").unwrap();
        assert_eq!(workspace.file().unwrap().load().unwrap().version, native.version);
        let current = workspace.project().unwrap();
        assert!(current.has_only_document_layouts());
        assert_eq!(
            workspace.read_pointer(current.id).unwrap().legacy.unwrap().base_manifest,
            native_anchor,
        );
        for page in &native.project.pages {
            for layout in &page.sizes {
                let old = CanvasDocument::for_editor_layout(&native.project, page.id, layout.id).unwrap();
                let new = CanvasDocument::for_editor_layout(current, page.id, layout.id).unwrap();
                assert_eq!((old.js, old.assets), (new.js, new.assets));
            }
        }
        let id = current.id;
        rename_for_file_test(&mut workspace, "Unsaved canonical alternative edit");
        let upgraded = workspace.project().unwrap().clone();
        let disk_before_recovery = std::fs::read(&path).unwrap();
        workspace.flush_recovery();
        assert!(std::fs::read(&path).unwrap() == disk_before_recovery);
        drop(workspace);
        let disk_before_reopen = std::fs::read(&path).unwrap();
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        assert!(matches!(
            workspace.open_path(&path, false),
            Err(super::ProjectOpenError::Recovery { code: "pendingRecovery", .. })
        ));
        workspace.recover(Some(id)).unwrap();
        assert_eq!(workspace.project().unwrap(), &upgraded);
        let db = workspace.file().unwrap();
        assert_eq!(db.load().unwrap().version, native.version);
        assert_eq!(db.saved_manifest_anchor(&db.stamp().unwrap()).unwrap(), native_anchor);
        assert!(std::fs::read(&path).unwrap() == disk_before_reopen);
        workspace.save_snapshot(&upgraded, None).unwrap();
        assert!(workspace.file().unwrap().load().unwrap().project.has_only_document_layouts());
        assert_eq!(
            workspace.file().unwrap().version_project(native.version).unwrap(),
            native.project,
        );
        workspace.switch_alternative("Main").unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        assert_eq!(workspace.file().unwrap().load().unwrap().version, original.version);
        assert!(workspace.active.as_ref().unwrap().legacy.is_some());
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_layout_edits_recover_without_writing_the_original_until_save() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-layout-recovery-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Legacy.desegnos");
        let app_data = directory.join("app");
        let original = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
        std::fs::write(&path, original).unwrap();
        let mut workspace = fixture_workspace(app_data.clone()).unwrap();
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

        let mut workspace = fixture_workspace(app_data).unwrap();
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
        let original = include_bytes!("../../../tests/fixtures/layout-v14-pending-recovery.sqlite");
        std::fs::write(&path, original).unwrap();
        let db = ProjectDatabase::open(&path).unwrap();
        let pending = db.autosave_work().unwrap().unwrap();
        assert_eq!(pending.project.name, "Abandoned v14 edits");
        drop(db);

        let mut workspace = fixture_workspace(app_data.clone()).unwrap();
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

        let mut workspace = fixture_workspace(app_data).unwrap();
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
    fn switching_to_a_legacy_alternative_keeps_the_current_save_and_pointer_on_refusal() {
        let (directory, mut workspace, _) = file_open_fixture("legacy-alternative");
        let path = directory.join("Legacy alternatives.desegnos");
        std::fs::write(
            &path,
            include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite"),
        )
        .unwrap();
        let file = ProjectDatabase::open(&path).unwrap();
        let original = file.load().unwrap();
        file.create_branch("Upgraded").unwrap();
        let upgraded=desegnos_core::prepare_document_projects(&original.project).unwrap();
        file.save(&upgraded, &[], None, 2).unwrap();
        drop(file);

        workspace.open_file_tab(&path, false).unwrap();
        rename_for_file_test(&mut workspace, "Unsaved upgraded edits");
        workspace.active.as_mut().unwrap().flush_checkpoints().unwrap();
        let edited = workspace.project().unwrap().clone();
        let stamp = workspace.active.as_ref().unwrap().stamp.clone().unwrap();
        let pointer_path = workspace.pointer_path(edited.id);
        let prior_pointer = std::fs::read(&pointer_path).unwrap();
        let disk_before = std::fs::read(&path).unwrap();
        let other = directory.join("Unrelated.desegnos");
        workspace.write_pointer(edited.id, &other, false).unwrap();
        let changed_pointer = std::fs::read(&pointer_path).unwrap();

        let error = workspace.switch_alternative("Main").unwrap_err();
        assert!(error.contains("recovery record changed"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), disk_before);
        assert_eq!(std::fs::read(&pointer_path).unwrap(), changed_pointer);
        assert_eq!(workspace.file().unwrap().branch().unwrap(), "Upgraded");
        assert_eq!(workspace.file().unwrap().stamp().unwrap(), stamp);
        assert_eq!(workspace.project().unwrap(), &edited);
        assert!(workspace.view().dirty && workspace.view().can_undo);

        std::fs::write(pointer_path, prior_pointer).unwrap();
        workspace.switch_alternative("Main").unwrap();
        let file = workspace.file().unwrap();
        assert_eq!(file.load().unwrap().source_manifest, original.source_manifest);
        assert_eq!(
            workspace.read_pointer(edited.id).unwrap().legacy.unwrap().base_manifest,
            original.source_manifest.unwrap(),
        );
        let history = file.history().unwrap();
        let upgraded = history.branches.iter().find(|branch| branch.name == "Upgraded").unwrap();
        assert_eq!(file.version_project(upgraded.head).unwrap(), edited);
        assert!(!workspace.view().dirty);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn workspace_exposes_the_active_alternative_even_when_creation_reuses_the_session() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-draft-branch-{}", Uuid::new_v4()));
        let mut workspace = fixture_workspace(directory.clone()).unwrap();
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        let project = workspace.project().unwrap().clone();
        workspace
            .save_snapshot(&project, Some(directory.join("Alternatives.desegnos")))
            .unwrap();

        let main = workspace.view();
        assert_eq!(main.active_alternative.as_deref(), Some("Main"));
        let page = &project.pages[0];
        let lock = std::sync::Arc::new(desegnos_core::RequestLayerLock::new(page.id, page.base_size_id()));
        workspace.session_mut().unwrap().protect_request_layers(&lock);
        assert!(workspace.session().unwrap().check_restore_allowed().is_err());
        assert!(workspace.create_alternative("Staging").is_err());
        assert_eq!(workspace.view().active_alternative.as_deref(), Some("Main"));
        drop(lock);
        assert!(workspace.session().unwrap().check_restore_allowed().is_ok());
        workspace.create_alternative("Staging").unwrap();
        let staging = workspace.view();
        assert_eq!(staging.active_alternative.as_deref(), Some("Staging"));
        assert_eq!(staging.project, main.project);
        assert_eq!(
            staging.history.unwrap().session_id,
            main.history.as_ref().unwrap().session_id,
        );

        workspace.rename_alternative("Staging", "Review").unwrap();
        assert_eq!(workspace.view().active_alternative.as_deref(), Some("Review"));
        workspace.switch_alternative("Main").unwrap();
        let back = workspace.view();
        assert_eq!(back.active_alternative, main.active_alternative);
        assert_ne!(
            back.history.unwrap().session_id,
            main.history.unwrap().session_id,
        );
        assert_eq!(workspace.project().unwrap(), &project);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn conflicted_inline_edit_rejects_atomically_without_advancing_history() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-atomic-conflict-{}", Uuid::new_v4()));
        let mut workspace = fixture_workspace(directory.clone()).unwrap();
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        let page_id = workspace.project().unwrap().pages[0].id;
        let size_id = workspace.project().unwrap().pages[0].base_size_id();
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let base_code = desegnos_core::PageCode {
            html: format!(
                r#"<!doctype html><html><body><div data-d="{a}">A</div><div data-d="{b}">B</div></body></html>"#
            ),
            css: format!(
                "[data-d=\"{a}\"] {{ color: red; }}\n[data-d=\"{b}\"] {{ color: green; }}\n"
            ),
            js: String::new(),
        };
        workspace
            .with_session(|session| {
                let rev = session.project().revision;
                session.execute(
                    rev,
                    desegnos_core::Command::SetLayoutCode { page_id, size_id, code: base_code },
                )
            })
            .unwrap();
        let original = workspace.project().unwrap().clone();

        let ai_code = desegnos_core::PageCode {
            css: format!(
                "[data-d=\"{a}\"] {{ color: blue; }}\n[data-d=\"{b}\"] {{ color: purple; }}\n"
            ),
            ..original.page(page_id).unwrap().size(size_id).unwrap().code().unwrap().clone().into()
        };
        let _proposed = original
            .apply(
                original.revision,
                desegnos_core::Command::SetLayoutCode { page_id, size_id, code: ai_code },
            )
            .unwrap();

        let user_code = desegnos_core::PageCode {
            css: format!(
                "[data-d=\"{a}\"] {{ color: orange; }}\n[data-d=\"{b}\"] {{ color: green; }}\n"
            ),
            ..original.page(page_id).unwrap().size(size_id).unwrap().code().unwrap().clone().into()
        };
        workspace
            .with_session(|session| {
                let rev = session.project().revision;
                session.execute(
                    rev,
                    desegnos_core::Command::SetLayoutCode { page_id, size_id, code: user_code },
                )
            })
            .unwrap();
        let before_rev = workspace.project().unwrap().revision;
        let before_css = workspace
            .project()
            .unwrap()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code()
            .unwrap()
            .css
            .clone();

        let scope = workspace.inline_edit_scope().unwrap();
        let owner = workspace.request_owner().unwrap();
        let run_id = Uuid::new_v4();
        let batch = crate::doc_ops::DocOpBatch {
            precondition: crate::doc_ops::DocOpPrecondition {
                project_id: original.id,
                alternative_id: Some(owner),
                page_id,
                layout_id: size_id,
                base_revision: original.revision,
                run_id,
                required_targets: vec![a, b],
            },
            ops: vec![crate::doc_ops::DocOp::PatchCode {
                page_id,
                size_id,
                ops: vec![
                    crate::doc_ops::CodeSubOp::ReplaceText {
                        part: crate::doc_ops::CodePart::Css,
                        find: "color: red;".into(),
                        replace: "color: blue;".into(),
                    },
                    crate::doc_ops::CodeSubOp::ReplaceText {
                        part: crate::doc_ops::CodePart::Css,
                        find: "color: green;".into(),
                        replace: "color: purple;".into(),
                    },
                ],
                allowed_elements: None,
            }],
        };
        let outcome = workspace
            .commit_inline_edit_batch(&original, &batch, &scope, owner, run_id, None, &Default::default())
            .unwrap();
        assert!(!outcome.conflicts.is_empty(), "expected conflict on A");
        assert_eq!(outcome.revision, None, "conflicted batch must not apply");
        assert_eq!(workspace.project().unwrap().revision, before_rev);
        let after_css = &workspace
            .project()
            .unwrap()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code()
            .unwrap()
            .css;
        assert_eq!(after_css, &before_css, "B must stay green when batch conflicts");
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn ai_checkpoint_is_immediate_in_the_untitled_private_database() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-untitled-ai-{}", Uuid::new_v4()));
        let mut workspace = fixture_workspace(directory.clone()).unwrap();
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        let original = workspace.project().unwrap().clone();
        let page = &original.pages[0];
        let proposal = original.apply(original.revision, desegnos_core::Command::InsertElements {
            page_id: page.id, parent_id: None, size_id: Some(page.base_size_id()), index: 0,
            elements: vec![desegnos_core::empty_element(desegnos_core::ElementKind::Box,
                desegnos_core::Rect { x: 12., y: 20., width: 50., height: 50. })],
            picture_data_uri: None,
        }).unwrap();
        assert!(proposal.has_only_document_layouts());
        let scope = workspace.inline_edit_scope().unwrap();
        let owner = workspace.request_owner().unwrap();
        let run_id = Uuid::new_v4();
        let batch = crate::doc_ops::DocOpBatch {
            precondition: crate::doc_ops::DocOpPrecondition {
                project_id: original.id,
                alternative_id: Some(owner),
                page_id: page.id,
                layout_id: page.base_size_id(),
                base_revision: original.revision,
                run_id,
                required_targets: Vec::new(),
            },
            ops: vec![crate::doc_ops::DocOp::SetLayoutCode {
                page_id: page.id,
                size_id: page.base_size_id(),
                code: proposal.page(page.id).unwrap().size(page.base_size_id()).unwrap().code().unwrap().as_ref().clone(),
            }],
        };
        let result = workspace
            .commit_inline_edit_batch(&original, &batch, &scope, owner, run_id, None, &Default::default())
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
    fn a_parked_ai_completion_that_first_materializes_source_uses_private_recovery() {
        use desegnos_core::{ElementKind, Rect, empty_element};
        let (directory, mut workspace, mut original) = file_open_fixture("parked-document-completion");
        let size = original.pages[0].base_size_id();
        original.pages[0].sizes[0].legacy_elements_mut().push(empty_element(
            ElementKind::Box, Rect { x: 34., y: 28., width: 90., height: 60. },
        ));
        let path = directory.join("Legacy request owner.desegnos");
        drop(ProjectDatabase::create(&path, &original, 1).unwrap());
        let original_bytes = std::fs::read(&path).unwrap();
        workspace.open_path_with_layout_migration(&path, false, false, false).unwrap();
        let scope = workspace.inline_edit_scope().unwrap();
        let owner = workspace.request_owner().unwrap();
        assert!(workspace.active.as_ref().unwrap().legacy.is_none());
        let mut proposed = desegnos_core::prepare_document_projects(&original).unwrap();
        let layout = &mut proposed.pages[0].sizes[0];
        layout.code_mut().unwrap().css.push_str(" /* AI checked output */");
        let expected = layout.document_source().unwrap().clone();

        let other = Project::new("Other open file".into(),
            desegnos_core::Viewport { width: 800, height: 600 }, Appearance::Light).unwrap();
        let other_file = directory.join("Other.desegnos");
        drop(ProjectDatabase::create(&other_file, &other, 1).unwrap());
        workspace.open_file_tab(&other_file, false).unwrap();
        let run_id = Uuid::new_v4();
        let batch = crate::doc_ops::DocOpBatch {
            precondition: crate::doc_ops::DocOpPrecondition {
                project_id: original.id,
                alternative_id: Some(owner),
                page_id: original.pages[0].id,
                layout_id: size,
                base_revision: original.revision,
                run_id,
                required_targets: Vec::new(),
            },
            ops: vec![crate::doc_ops::DocOp::ApplyCommand {
                command: desegnos_core::Command::ReplaceLayoutArtwork {
                    page_id: original.pages[0].id,
                    size_id: size,
                    elements: Vec::new().into(),
                    code: Some(proposed.pages[0].sizes[0].code().unwrap().clone()),
                },
            }],
        };
        let result = workspace.commit_inline_edit_batch(&original, &batch, &scope, owner, run_id, None, &Default::default()).unwrap();
        assert!(result.revision.is_some());
        assert_eq!(workspace.project().unwrap().id, other.id);
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        let private = workspace.legacy_recovery_work(original.id).unwrap().unwrap();
        assert_eq!(private.project.pages[0].size(size).unwrap().document_source().unwrap(), &expected);

        workspace.switch_to(original.id).unwrap();
        assert!(workspace.project().unwrap().has_only_document_layouts());
        workspace.with_session(Session::undo).unwrap();
        assert_eq!(workspace.project().unwrap().pages, original.pages);
        workspace.with_session(Session::redo).unwrap();
        workspace.flush_recovery();
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        drop(workspace);
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.recover(Some(original.id)).unwrap();
        let recovered = workspace.project().unwrap();
        assert_eq!(recovered.pages[0].size(size).unwrap().document_source().unwrap(), &expected);
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn migrated_ai_checkpoint_does_not_write_the_v14_project() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-migrated-ai-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("Legacy.desegnos");
        let bytes = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
        std::fs::write(&path, bytes).unwrap();
        let app_directory = directory.join("app");
        let mut workspace = fixture_workspace(app_directory.clone()).unwrap();
        workspace.open_path(&path, false).unwrap();
        let disk=workspace.file().unwrap().load().unwrap();
        let original_version=disk.version;
        let original = workspace.project().unwrap().clone();
        assert!(original.has_only_document_layouts());
        let page=original.home_page_id;
        let layout=original.page(page).unwrap().base_size();
        let source=layout.document_source().unwrap();
        let index=source.layer_index().unwrap();
        let layer=index.document_order().iter().copied().find(|id| {
            index.get(*id).is_some_and(|entry| !entry.text.trim().is_empty()
                && matches!(entry.tag.as_str(),"p"|"h1"|"span"|"button"|"a") && entry.children.is_empty())
        }).expect("migrated v14 fixture has authored text");
        let before=desegnos_core::document_layer_projection(&original,page,layout.id,layer).unwrap();
        let proposal=original.apply(original.revision,desegnos_core::Command::UpdateElements {
            page_id:page,patches:vec![desegnos_core::ElementPatch { id:layer,size_id:Some(layout.id),
                text:Some(format!("{} AI",before.text)),..Default::default() }],
        }).unwrap();
        let scope = workspace.inline_edit_scope().unwrap();
        let owner = workspace.request_owner().unwrap();
        let run_id = Uuid::new_v4();
        let batch = crate::doc_ops::DocOpBatch {
            precondition: crate::doc_ops::DocOpPrecondition {
                project_id: original.id,
                alternative_id: Some(owner),
                page_id: page,
                layout_id: layout.id,
                base_revision: original.revision,
                run_id,
                required_targets: vec![layer],
            },
            ops: vec![crate::doc_ops::DocOp::SetLayoutCode {
                page_id: page,
                size_id: layout.id,
                code: proposal.page(page).unwrap().size(layout.id).unwrap().code().unwrap().as_ref().clone(),
            }],
        };
        let result = workspace
            .commit_inline_edit_batch(&original, &batch, &scope, owner, run_id, None, &Default::default())
            .unwrap();
        assert_eq!(result.revision, Some(original.revision + 1));
        let history = workspace.active.as_ref().unwrap().recovery_file().unwrap()
            .history().unwrap();
        assert_eq!(history.versions.len(), 2);
        assert_eq!(history.versions[0].label, "AI inline edit");
        assert_eq!(&std::fs::read(&path).unwrap(), bytes);
        let edited = workspace.project().unwrap().clone();
        drop(workspace);

        let mut workspace = fixture_workspace(app_directory).unwrap();
        workspace.recover(Some(original.id)).unwrap();
        assert_eq!(&std::fs::read(&path).unwrap(), bytes);
        workspace.save_snapshot(&edited, None).unwrap();
        let file = workspace.file().unwrap();
        assert_eq!(file.load().unwrap().project, edited);
        let history = file.history().unwrap();
        assert_eq!(history.versions.len(), 2);
        assert_eq!(history.versions[0].label, "AI inline edit");
        assert_eq!(history.versions[0].parent, Some(original_version));
        assert_eq!(file.version_project(original_version).unwrap(), disk.project);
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
        project.pages[0].sizes[0].legacy_elements_mut().push(layer);
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        workspace.open_path_with_document_conversion(&path, false, false).unwrap();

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
        let owner = workspace.request_owner().unwrap();
        let run_id = Uuid::new_v4();
        let layer_id = original.pages[0].sizes[0].elements()[0].id;
        let page_id = original.pages[0].id;
        let size_id = original.pages[0].base_size_id();
        let batch = crate::doc_ops::DocOpBatch {
            precondition: crate::doc_ops::DocOpPrecondition {
                project_id: original.id,
                alternative_id: Some(owner),
                page_id,
                layout_id: size_id,
                base_revision: original.revision,
                run_id,
                required_targets: Vec::new(),
            },
            ops: vec![crate::doc_ops::DocOp::ApplyCommand {
                command: desegnos_core::Command::UpdateElements {
                    page_id,
                    patches: vec![desegnos_core::ElementPatch {
                        id: layer_id,
                        size_id: Some(size_id),
                        text: Some("Request edit".into()),
                        ..Default::default()
                    }],
                },
            }],
        };
        workspace
            .commit_inline_edit_batch(&original, &batch, &scope, owner, run_id, None, &Default::default())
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
        assert_eq!(inline.pages[0].sizes[0].elements()[0].text, "Request edit");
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

        let mut workspace = fixture_workspace(directory.join("app")).unwrap();
        assert!(matches!(
            workspace.open_path(&path, false),
            Err(super::ProjectOpenError::Recovery { code: "pendingRecovery", project_id, .. })
                if project_id == project.id
        ));
        workspace.recover_with_document_conversion(Some(project.id), false).unwrap();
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

    #[test]
    fn untitled_autosave_runs_off_edit_path_and_flushes_cleanly() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command as ProcessCommand, Stdio};
        use std::time::{Duration, Instant};

        let directory =
            std::env::temp_dir().join(format!("desegnos-untitled-async-autosave-{}", Uuid::new_v4()));
        let mut workspace = fixture_workspace(directory.clone()).unwrap();
        workspace
            .create_untitled(Appearance::Light, desegnos_core::CanvasTemplate::Website)
            .unwrap();
        let id = workspace.project().unwrap().id;
        let untitled_path = workspace.untitled_path(id);

        let mut locker = ProcessCommand::new("python3")
            .arg("-c")
            .arg(
                "import sqlite3, sys\n\
                 conn = sqlite3.connect(sys.argv[1], isolation_level=None)\n\
                 conn.execute('BEGIN EXCLUSIVE')\n\
                 sys.stdout.write('LOCKED\\n')\n\
                 sys.stdout.flush()\n\
                 sys.stdin.read()\n\
                 conn.execute('ROLLBACK')\n\
                 conn.close()\n",
            )
            .arg(&untitled_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn python3 sqlite3 locker");
        let mut line = String::new();
        BufReader::new(locker.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "LOCKED");

        let start = Instant::now();
        rename_for_file_test(&mut workspace, "Edited while locked");
        let edit_elapsed = start.elapsed();
        assert!(
            edit_elapsed < Duration::from_millis(150),
            "untitled edit must not block on SQLite lock, took {edit_elapsed:?}"
        );

        drop(locker.stdin.take());
        assert!(locker.wait().unwrap().success());
        workspace
            .active
            .as_mut()
            .unwrap()
            .flush_checkpoints()
            .unwrap();
        let recovered = desegnos_storage::read_autosave(&untitled_path)
            .unwrap()
            .expect("background untitled autosave must persist recovery data");
        assert_eq!(recovered.project.name, "Edited while locked");
        assert_eq!(
            workspace.file().unwrap().history().unwrap().versions.len(),
            1,
            "manual untitled edits must not pollute named version history"
        );

        rename_for_file_test(&mut workspace, "Flushed on quit");
        workspace.flush_recovery();
        let recovered = desegnos_storage::read_autosave(&untitled_path)
            .unwrap()
            .expect("flush_recovery must persist latest untitled revision");
        assert_eq!(recovered.project.name, "Flushed on quit");

        let saved_project = workspace.project().unwrap().clone();
        let saved_path = directory.join("Saved.desegnos");
        workspace
            .save_snapshot(&saved_project, Some(saved_path.clone()))
            .unwrap();
        assert!(!untitled_path.exists());
        drop(workspace);
        assert_eq!(
            ProjectDatabase::open(&saved_path)
                .unwrap()
                .load()
                .unwrap()
                .project,
            saved_project
        );

        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn active_switch_guard_or_request_lock_refuses_branch_and_history_mutations() {
        let (directory, mut workspace, project) = file_open_fixture("des-243-guards");
        let saved_path = directory.join("Guarded.desegnos");
        ProjectDatabase::create(&saved_path, &project, 1_000).unwrap();
        workspace.open_file_tab(&saved_path, false).unwrap();
        let v1 = workspace.file().unwrap().history().unwrap().versions[0].id;
        workspace.create_alternative("Alt B").unwrap();
        workspace.switch_alternative("Main").unwrap();

        let guard = workspace.switch_guard.track(desegnos_ai::CancellationToken::new());
        assert!(workspace.switch_alternative("Alt B").is_err());
        assert!(workspace.create_alternative("Alt C").is_err());
        assert!(workspace.rename_alternative("Alt B", "Alt B2").is_err());
        assert!(workspace.delete_alternative("Alt B").is_err());
        assert!(workspace.restore_version(v1).is_err());
        assert_eq!(
            workspace.active.as_ref().unwrap().alternative.as_deref(),
            Some("Main")
        );
        drop(guard);

        let page_id = workspace.project().unwrap().home_page_id;
        let size_id = workspace.project().unwrap().pages[0].sizes[0].id;
        let lease = std::sync::Arc::new(desegnos_core::RequestLayerLock::new(page_id, size_id));
        workspace.session_mut().unwrap().protect_request_layers(&lease);
        assert!(workspace.switch_alternative("Alt B").is_err());
        assert!(workspace.create_alternative("Alt C").is_err());
        assert!(workspace.rename_alternative("Alt B", "Alt B2").is_err());
        assert!(workspace.delete_alternative("Alt B").is_err());
        assert!(workspace.restore_version(v1).is_err());
        assert_eq!(
            workspace.active.as_ref().unwrap().alternative.as_deref(),
            Some("Main")
        );
        drop(lease);

        workspace.switch_alternative("Alt B").unwrap();
        assert_eq!(
            workspace.active.as_ref().unwrap().alternative.as_deref(),
            Some("Alt B")
        );
        workspace.restore_version(v1).unwrap();
        assert!(workspace.active.as_ref().unwrap().checkpoints.is_none());

        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn des350_inflight_and_untitled_desktop_rpc_lifecycle_matrix() {
        let (directory, mut workspace, project) = file_open_fixture("des-350-lifecycle-matrix");

        let saved_path = directory.join("SavedA.desegnos");
        ProjectDatabase::create(&saved_path, &project, 1_000).unwrap();
        workspace.open_file_tab(&saved_path, false).unwrap();
        let saved_versions_before = workspace.file().unwrap().history().unwrap().versions.len();

        workspace
            .open_tab(|w| {
                w.create_untitled(
                    desegnos_core::Appearance::Light,
                    desegnos_core::CanvasTemplate::Website,
                )
            })
            .unwrap();
        assert!(workspace.active.as_ref().unwrap().untitled);
        assert!(workspace.saved_file().is_none(), "Untitled tab must have saved_file() == None");
        for err in [
            workspace.create_alternative("Alt X").unwrap_err(),
            workspace.rename_alternative("Main", "Renamed").unwrap_err(),
            workspace.delete_alternative("Main").unwrap_err(),
        ] {
            let msg = err.to_string();
            for forbidden in ["os error", "rusqlite", "\\\\?\\", "FromUtf8Error", "ZipError"] {
                assert!(!msg.contains(forbidden), "leaked internal error token {forbidden:?} in: {msg}");
            }
        }
        let guard = workspace.switch_guard.track(desegnos_ai::CancellationToken::new());
        let target_save_as = directory.join("SavedFromUntitled.desegnos");
        let snapshot = workspace.project().unwrap().clone();
        let blocked_err = workspace
            .save_snapshot_checked(&snapshot, Some(target_save_as.clone()), true, None)
            .err()
            .expect("Save As must fail while SwitchGuard is held");
        assert!(
            blocked_err.to_ascii_lowercase().contains("finish") || blocked_err.to_ascii_lowercase().contains("running") || blocked_err.to_ascii_lowercase().contains("request"),
            "Save As during active AI request must give an actionable message, got: {blocked_err}"
        );
        assert!(!target_save_as.exists(), "blocked Save As must not create partial file");
        drop(guard);

        workspace
            .save_snapshot_checked(&snapshot, Some(target_save_as.clone()), true, None)
            .unwrap();
        assert!(target_save_as.exists());
        assert!(!workspace.active.as_ref().unwrap().untitled);
        assert!(workspace.saved_file().is_some());

        let copy_path = directory.join("CopiedSnapshot.desegnos");
        let saved_before_copy = workspace.saved_file().unwrap().path().to_path_buf();
        let current_snapshot = workspace.project().unwrap().clone();
        workspace.save_copy(&current_snapshot, copy_path.clone()).unwrap();
        assert!(copy_path.exists());
        assert_eq!(workspace.saved_file().unwrap().path(), saved_before_copy.as_path());
        assert_eq!(
            ProjectDatabase::open(&copy_path).unwrap().load().unwrap().project.id,
            current_snapshot.id
        );

        let draft_page = workspace.project().unwrap().pages[0].id;
        let draft_size = workspace.project().unwrap().pages[0].sizes[0].id;
        let rev_before_stale_draft = workspace.project().unwrap().revision;
        let stale_draft_err = workspace
            .session_mut()
            .unwrap()
            .execute(
                rev_before_stale_draft,
                desegnos_core::Command::ApplyCodeDrafts {
                    layouts: vec![desegnos_core::LayoutCodeDraft {
                        page_id: draft_page,
                        size_id: draft_size,
                        html: None,
                        css: Some(desegnos_core::CodeDraft {
                            expected: "stale-base-does-not-match".into(),
                            text: ".card { color: #112233; }".into(),
                        }),
                        js: None,
                    }],
                },
            )
            .unwrap_err()
            .to_string();
        assert_eq!(workspace.project().unwrap().revision, rev_before_stale_draft);
        for forbidden in ["os error", "\\\\?\\", "rusqlite", "FromUtf8Error", "ZipError"] {
            assert!(
                !stale_draft_err.contains(forbidden),
                "stale code draft error leaked {forbidden:?}: {stale_draft_err}"
            );
        }

        let stripped = desegnos_storage::display_path(std::path::Path::new(r"\\?\C:\Users\demo\site.desegnos"));
        assert!(!stripped.contains(r"\\?\"), "display_path must strip verbatim prefix: {stripped}");
        let missing = directory.join("does-not-exist-350.desegnos");
        let open_err = match workspace.open_path(&missing, false).unwrap_err() {
            super::ProjectOpenError::Message(msg) => msg,
            other => panic!("expected Message for missing file, got {other:?}"),
        };
        for forbidden in ["os error", "\\\\?\\", "rusqlite"] {
            assert!(!open_err.contains(forbidden), "open_path error leaked {forbidden:?}: {open_err}");
        }

        for (name, bytes) in [
            ("document.pdf", b"%PDF-1.7\n\x00\xff\xfe\xfd".as_slice()),
            ("archive.zip", b"PK\x03\x04\x14\x00\xff\xfe".as_slice()),
        ] {
            let bin_path = directory.join(name);
            std::fs::write(&bin_path, bytes).unwrap();
            let bin_err = match workspace.open_path(&bin_path, false).unwrap_err() {
                super::ProjectOpenError::Message(msg) => msg,
                other => panic!("expected Message for binary {name}, got {other:?}"),
            };
            for forbidden in ["os error", "\\\\?\\", "rusqlite", "FromUtf8Error", "ZipError"] {
                assert!(
                    !bin_err.contains(forbidden),
                    "binary open_path({name}) leaked {forbidden:?}: {bin_err}"
                );
            }
        }

        let missing_log_err = crate::request_log::get(&workspace.directory, Uuid::new_v4(), Uuid::new_v4())
            .unwrap_err()
            .to_string();
        assert!(!missing_log_err.contains("os error"), "request_log::get leaked raw OS error: {missing_log_err}");

        let proj_id = workspace.project().unwrap().id;
        let owner_a = Uuid::new_v4();
        let owner_b = Uuid::new_v4();
        let req_id = Uuid::new_v4();
        let detail = crate::request_log::RequestDetail {
            project_id: proj_id,
            owner: Some(owner_a),
            request_id: req_id,
            source: crate::request_log::RequestSource::Inline,
            created_at: Some("2026-12-30T00:00:00Z".into()),
            status: "done".into(),
            summary: Some("Adjusted hero spacing".into()),
            error: None,
            conflicts: vec![],
            proposed_layouts: vec![],
            finish_reason: Some("stop".into()),
            variation_count: Some(1),
            variation_finish_reasons: vec![],
            page_id: None,
            size_id: None,
            area_rect: None,
            element_ids: vec![],
            pointer_ids: vec![],
            history: vec![],
            changes: None,
            generation_mode: Some(desegnos_core::GenerationMode::Global),
        };
        crate::request_log::save(&workspace.directory, &detail).unwrap();
        let loaded = crate::request_log::get(&workspace.directory, proj_id, req_id).unwrap();
        assert_eq!(loaded.summary.as_deref(), Some("Adjusted hero spacing"));
        assert!(loaded.check_owner(owner_a).is_ok());
        assert!(loaded.check_owner(owner_b).is_err());

        let import_dir = directory.join("import-snap");
        std::fs::create_dir_all(import_dir.join("assets")).unwrap();
        let img_file = import_dir.join("assets").join("logo.png");
        std::fs::write(&img_file, b"\x89PNG\r\n\x1a\n").unwrap();
        let outside_file = directory.join("secret.png");
        std::fs::write(&outside_file, b"secret").unwrap();
        let uri = crate::browser_capture::path_to_file_url(&img_file).expect("RFC 8089 file URI");
        assert!(uri.starts_with("file:///"), "URI must start with file:///: {uri}");
        assert!(!uri.contains(r"\\?\"), "URI must not contain Windows verbatim prefix: {uri}");

        let mut inline = crate::inline_edit::InlineEditState::default();
        inline.rebind_owner(proj_id, owner_a, owner_b, (owner_b, Some("Main".into())), None);

        drop(workspace);
        assert_eq!(
            ProjectDatabase::open(&saved_path).unwrap().history().unwrap().versions.len(),
            saved_versions_before
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn des366_refresh_recoveries_recovers_hot_journal_without_leaking_uuid() {
        let directory = std::env::temp_dir().join(format!("desegnos-des366-{}", Uuid::new_v4()));
        let untitled_dir = directory.join("untitled");
        std::fs::create_dir_all(&untitled_dir).unwrap();
        let mut proj = Project::new(
            "Recovered Untitled".into(),
            desegnos_core::Viewport { width: 1200, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let project_id = proj.id;
        let db_path = untitled_dir.join(format!("{project_id}.desegnos"));
        let db = ProjectDatabase::create(&db_path, &proj, 1).unwrap();
        proj.name = "Recovered After Crash".into();
        proj.revision += 1;
        db.autosave(&proj, 2).unwrap();
        drop(db);

        let journal_path = untitled_dir.join(format!("{project_id}.desegnos-journal"));
        let db_bytes = std::fs::read(&db_path).unwrap();
        let initial_pages = (db_bytes.len() / 4096) as u32;
        let page1 = &db_bytes[0..4096];
        let nonce: u32 = 0x1234_5678;
        let mut cksum = nonce;
        let mut offset = 4096usize - 200;
        while offset > 0 {
            cksum = cksum.wrapping_add(u32::from(page1[offset]));
            offset = offset.saturating_sub(200);
        }
        let mut hot_journal = vec![0u8; 512 + 4 + 4096 + 4];
        hot_journal[0..8].copy_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
        hot_journal[8..12].copy_from_slice(&1u32.to_be_bytes());
        hot_journal[12..16].copy_from_slice(&nonce.to_be_bytes());
        hot_journal[16..20].copy_from_slice(&initial_pages.to_be_bytes());
        hot_journal[20..24].copy_from_slice(&512u32.to_be_bytes());
        hot_journal[24..28].copy_from_slice(&4096u32.to_be_bytes());
        hot_journal[512..516].copy_from_slice(&1u32.to_be_bytes());
        hot_journal[516..516 + 4096].copy_from_slice(page1);
        hot_journal[516 + 4096..516 + 4096 + 4].copy_from_slice(&cksum.to_be_bytes());
        std::fs::write(&journal_path, &hot_journal).unwrap();
        assert!(journal_path.exists());
        super::write_session_pointer(&directory, project_id, &db_path, true, None).unwrap();

        let corrupt_id = Uuid::new_v4();
        let corrupt_path = untitled_dir.join(format!("{corrupt_id}.desegnos"));
        std::fs::write(&corrupt_path, b"not a sqlite file").unwrap();
        super::write_session_pointer(&directory, corrupt_id, &corrupt_path, true, None).unwrap();

        let workspace = Workspace::from_directory(directory.clone(), false).unwrap();
        let view = workspace.view();
        assert!(
            view.recoveries
                .iter()
                .any(|r| r.project_id == project_id && r.name == "Recovered After Crash"),
            "hot-journal untitled recovery must appear in recoveries list"
        );
        assert!(!journal_path.exists(), "hot journal must be rolled back");
        let err = view.recovery_error.as_deref().unwrap_or_default();
        assert!(
            !err.contains(&corrupt_id.to_string()),
            "recovery_error must not leak raw internal project UUID: {err}"
        );
        assert!(
            !err.contains("attempt to write a readonly database"),
            "recovery_error must not leak raw SQLite error text: {err}"
        );

        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn des401_open_project_automatically_stamps_missing_data_d_hooks_and_populates_layers() {
        let (directory, mut workspace, mut project) = file_open_fixture("des401-open-auto-hooks");
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: concat!(
                    "<!doctype html><html><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\">",
                    "<section id=\"section-bells\" class=\"story-page-bells\">",
                    "<div class=\"scene-hero-echo\" aria-hidden=\"true\"><img class=\"echo-logo\" src=\"assets/logo.svg\" alt=\"\"><div class=\"echo-tagline\">CREATIVITY UNBOUND</div></div>",
                    "<div class=\"canvas-zoom-frame\" aria-hidden=\"true\"></div>",
                    "</section>",
                    "</main></div></body></html>"
                )
                .into(),
                css: ".story-page-bells { position: relative; width: 1440px; height: 900px; }".into(),
                js: String::new(),
            }
            .into(),
        ));
        let path = directory.join("Unhooked Website.desegnos");
        drop(ProjectDatabase::create(&path, &project, 1).unwrap());
        let saved_disk_bytes = std::fs::read(&path).unwrap();

        workspace.open_file_tab(&path, false).unwrap();
        let view = workspace.view();
        assert!(!view.dirty, "freshly opened project with auto-stamped hooks must not show dirty");
        let opened = workspace.project().unwrap();
        let layers = desegnos_core::editor_layout_elements(opened, &opened.pages[0], size_id);
        fn count_all(nodes: &[desegnos_core::Element]) -> usize {
            nodes.iter().map(|n| 1 + count_all(&n.children)).sum()
        }
        // section#section-bells + div.scene-hero-echo + img.echo-logo + div.echo-tagline + div.canvas-zoom-frame = 5 layers!
        assert_eq!(
            count_all(&layers),
            5,
            "opening project must auto-assign data-d so all 5 elements appear in Layers: {layers:#?}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            saved_disk_bytes,
            "open_file_tab must preserve on-disk bytes until explicit Save"
        );
        let _ = page_id;
        drop(workspace);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
