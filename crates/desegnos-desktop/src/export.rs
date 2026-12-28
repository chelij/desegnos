use crate::ai_access::{Connection, bound_account, resolve};
use crate::ai_job::{signed_out_notice, stopped_notice};
use crate::ai_settings::SettingsState;
use crate::chatgpt::ChatgptState;
use crate::local_site::LocalSite;
use crate::native_files::{LockExt, NativeResult, message, now};
use crate::workspace::{Workspace, WorkspaceState};
use desegnos_ai::{
    AuthenticationMethod, CancellationToken, ProviderId, ProviderResponse, TokenUsage,
};
use desegnos_core::{
    ExportBundle, ExportPlan, ExportPlanKind, ExportRecord, GenerationMode, Project, WebsiteExport,
    export_manifest, marked_pointer_code, pointer_fingerprints,
};
use desegnos_storage::{read_export_folder, write_export_into, write_export_named};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use crate::host::{AppHandle, State};
use uuid::Uuid;

type ExportState<'a> = State<'a, Mutex<ExportService>>;
type SiteState<'a> = State<'a, Mutex<LocalSite>>;

use desegnos_core::limits::MAX_EXPORT_CHECK_BYTES as MAX_CHECK_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum JobStatus {
    Prepared,
    Sending,
    Ready,
    Failed,
    Cancelled,
    Stale,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum ExportKind {
    Code,
    Comment,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportAttempt {
    ordinal: usize,
    status: String,
    usage: Option<TokenUsage>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPageView {
    page_id: Uuid,
    name: String,
    path: String,
    output: desegnos_core::OutputType,
    file: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportResultView {
    label: String,
    path: String,
    file_count: usize,
    page_count: usize,
    preview_url: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportJobView {
    job_id: Uuid,
    project_id: Uuid,
    base_revision: u64,
    kind: ExportKind,
    status: JobStatus,
    message: String,
    summary: String,
    estimate_usd: f64,
    usage: Option<TokenUsage>,
    attempts: Vec<ExportAttempt>,
    pages: Vec<ExportPageView>,
    size_count: usize,
    pointer_count: usize,
    reused_behaviour_count: usize,
    warnings: Vec<String>,
    result: Option<ExportResultView>,
    error: Option<String>,
    provider_error: Option<desegnos_ai::ProviderError>,
    provider: Option<ProviderId>,
}

struct ExportJob {
    view: ExportJobView,
    source: ExportSource,
    plan: ExportPlan,
    destination: Option<PathBuf>,
    preview: bool,
    background: bool,
    preview_folder: Option<PathBuf>,
    connection: Option<Connection>,
    mode: GenerationMode,
    pdf_mode: String,
    cancellation: CancellationToken,
}

#[derive(Clone)]
struct ExportSource {
    project_id: Uuid,
    revision: u64,
    working_version: (Uuid, Option<String>),
}

const STALE_EXPORT: &str = "The project or alternative changed. Prepare the export again.";
const CHANGED_DESIGN: &str = "The design changed. Prepare the export again.";

enum ExportFailure {
    Stale(&'static str),
    Failed(String),
}

impl From<String> for ExportFailure {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<&str> for ExportFailure {
    fn from(message: &str) -> Self {
        Self::Failed(message.into())
    }
}

impl From<ExportFailure> for String {
    fn from(failure: ExportFailure) -> Self {
        match failure {
            ExportFailure::Stale(message) => message.into(),
            ExportFailure::Failed(message) => message,
        }
    }
}

impl ExportSource {
    fn capture(workspace: &Workspace, project: &Project) -> NativeResult<Self> {
        Ok(Self {
            project_id: project.id,
            revision: project.revision,
            working_version: workspace.working_version()?,
        })
    }

    fn check<'a>(&self, workspace: &'a Workspace) -> Result<&'a Project, ExportFailure> {
        let project = workspace
            .project()
            .map_err(|_| ExportFailure::Stale(STALE_EXPORT))?;
        // Alternatives can share the same project ID, revision, and (on Create) session.
        if project.id != self.project_id || workspace.working_version()? != self.working_version {
            return Err(ExportFailure::Stale(STALE_EXPORT));
        }
        if project.revision != self.revision {
            return Err(ExportFailure::Stale(CHANGED_DESIGN));
        }
        Ok(project)
    }
}

impl ExportJobView {
    fn record_received(&mut self, usage: Option<TokenUsage>) {
        self.usage = usage;
        self.attempts.push(ExportAttempt {
            ordinal: self.attempts.len() + 1,
            status: "received".into(),
            usage,
        });
    }
}

impl ExportJob {
    fn authentication(&self) -> AuthenticationMethod {
        self.connection
            .as_ref()
            .map_or(AuthenticationMethod::ApiKey, |connection| {
                connection.authentication
            })
    }
}

fn read_accepted(directory: &Path) -> BTreeMap<Uuid, ExportRecord> {
    let path = directory.join("behaviours.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => {
            eprintln!("Could not read accepted export behaviours: {error}");
            return BTreeMap::new();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        let aside = directory.join("behaviours.unreadable");
        match fs::rename(&path, &aside) {
            Ok(()) => eprintln!(
                "Accepted export behaviours were unreadable ({error}); kept at {}",
                aside.display()
            ),
            Err(rename) => eprintln!(
                "Accepted export behaviours were unreadable ({error}) and could not be set aside: {rename}"
            ),
        }
        BTreeMap::new()
    })
}

pub struct ExportService {
    active: crate::ai_job::ActiveJobs,
    directory: PathBuf,
    jobs: BTreeMap<Uuid, ExportJob>,
    accepted: BTreeMap<Uuid, ExportRecord>,
}

impl ExportService {
    pub fn initialize(data: &Path, switch_guard: crate::ai_job::SwitchGuard) -> Self {
        let directory = data.join("exports");
        Self {
            active: crate::ai_job::ActiveJobs::new(switch_guard),
            accepted: BTreeMap::new(),
            directory,
            jobs: BTreeMap::new(),
        }
    }

    pub(crate) fn evict_closed_project(&mut self, project_id: Uuid) {
        self.accepted.remove(&project_id);
        self.jobs.retain(|_, job| {
            if job.view.project_id != project_id {
                return true;
            }
            job.cancellation.cancel();
            if job.preview && !job.background && let Some(folder) = &job.preview_folder {
                let _ = fs::remove_dir_all(folder);
            }
            false
        });
    }

    pub fn cancel_account(&mut self, account_id: Uuid) {
        for job in self.jobs.values_mut().filter(|job| {
            job.view.status == JobStatus::Sending
                && job
                    .connection
                    .as_ref()
                    .is_some_and(|connection| connection.account_id == Some(account_id))
        }) {
            job.cancellation.cancel();
            job.view.status = JobStatus::Cancelled;
            job.view.message = signed_out_notice(job.authentication());
        }
    }

    fn with_accepted(&self, mut project: Project) -> Project {
        let from_disk = (!self.accepted.contains_key(&project.id))
            .then(|| read_accepted(&self.directory).remove(&project.id)).flatten();
        if let Some(accepted) = self.accepted.get(&project.id).or(from_disk.as_ref()) {
            let fingerprints: BTreeMap<_, _> = project
                .pointers
                .iter()
                .map(|pointer| {
                    (
                        pointer.id,
                        desegnos_core::behaviour_fingerprint(&project, pointer),
                    )
                })
                .collect();
            let record = project.last_export.get_or_insert_with(|| accepted.clone());
            for (id, code) in &accepted.behaviours {
                let forgotten = !record.pointers.contains_key(id)
                    && record
                        .behaviours
                        .get(id)
                        .is_some_and(|old| old.accepted_revision >= code.accepted_revision);
                let matches = fingerprints.get(id) == Some(&code.fingerprint);
                if forgotten || !matches {
                    continue;
                }
                record.behaviours.insert(*id, code.clone());
                if let Some(pointer) = accepted.pointers.get(id) {
                    record.pointers.insert(*id, pointer.clone());
                }
            }
        }
        project
    }

    fn remember(&mut self, project: &Project, bundle: &ExportBundle) -> NativeResult<()> {
        let mut record = self
            .accepted
            .get(&project.id)
            .cloned()
            .or_else(|| project.last_export.clone())
            .unwrap_or_else(|| export_record(project, 0, Vec::new(), &ExportBundle::default()));
        let current: BTreeMap<_, _> = project
            .pointers
            .iter()
            .map(|pointer| {
                (
                    pointer.id,
                    desegnos_core::behaviour_fingerprint(project, pointer),
                )
            })
            .collect();
        record
            .behaviours
            .retain(|id, code| current.get(id) == Some(&code.fingerprint));
        record
            .pointers
            .retain(|id, _| record.behaviours.contains_key(id));
        record.behaviours.extend(bundle.behaviours.clone());
        record.pointers.extend(bundle.pointers.clone());
        // Only live projects are cached in memory. Merge with the persisted
        // records so evicting a closed project never erases its stored code.
        let mut persisted = read_accepted(&self.directory);
        persisted.insert(project.id, record.clone());
        fs::create_dir_all(&self.directory).map_err(message)?;
        let bytes = serde_json::to_vec(&persisted).map_err(message)?;
        let pending = self.directory.join("behaviours.pending");
        fs::write(&pending, bytes).map_err(message)?;
        fs::rename(pending, self.directory.join("behaviours.json")).map_err(message)?;
        self.accepted.insert(project.id, record);
        Ok(())
    }

    fn previews(&self) -> PathBuf {
        self.directory.join("previews")
    }

    fn prune_previews(&self, keep: Option<&Path>) {
        let Ok(entries) = fs::read_dir(self.previews()) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if keep.is_some_and(|keep| keep == path) {
                continue;
            }
            let _ = fs::remove_dir_all(path);
        }
    }

    fn new_preview_folder(&self) -> NativeResult<PathBuf> {
        let folder = self.previews().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&folder)
            .map_err(|error| format!("A temporary preview folder could not be created: {error}"))?;
        Ok(folder)
    }

    fn latest_for(&self, project_id: Uuid, source: &(Uuid, Option<String>)) -> Option<&ExportJob> {
        self.jobs
            .values()
            .filter(|job| job.view.project_id == project_id
                && &job.source.working_version == source && !job.preview && !job.background)
            .max_by_key(|job| job.view.base_revision)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickDestination {
    path: String,
}

fn create_default_destination(app: &AppHandle, path: &str) -> NativeResult<()> {
    let path = Path::new(path);
    let Ok(documents) = app.path().document_dir() else {
        return Ok(());
    };
    if path == documents.join("Desegnos") && !path.exists() {
        fs::create_dir_all(path)
            .map_err(|error| format!("The export folder could not be created: {error}"))?;
    }
    Ok(())
}

fn host_native_export_path(raw: &str, err_msg: &str) -> NativeResult<PathBuf> {
    let path = PathBuf::from(raw);
    if !desegnos_core::is_safe_host_absolute_dir(&path) {
        return Err(err_msg.into());
    }
    Ok(path)
}

fn trusted_destination(path: String) -> NativeResult<PathBuf> {
    let path = host_native_export_path(&path, "Choose an absolute destination folder.")?;
    let metadata = fs::symlink_metadata(&path)
        .map_err(|_| "Choose an existing destination folder.".to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("Choose a real folder rather than a symbolic link.".into());
    }
    path.canonicalize()
        .map_err(|error| format!("The destination folder could not be read: {error}"))
}

fn active_project(workspace: &WorkspaceState<'_>, project_id: Uuid) -> NativeResult<Project> {
    let workspace = workspace.locked();
    let project = workspace.project()?;
    if project.id != project_id {
        return Err("The active project changed.".into());
    }
    Ok(project.clone())
}

fn job_mut(service: &mut ExportService, job_id: Uuid) -> NativeResult<&mut ExportJob> {
    service
        .jobs
        .get_mut(&job_id)
        .ok_or_else(|| "This export is no longer available.".into())
}

pub async fn pick_export_destination(
    app: AppHandle,
) -> Result<Option<PickDestination>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let picked = crate::host::async_runtime::spawn_blocking(move || {
                crate::file_dialogs::picked(
                    app.dialog()
                        .file()
                        .set_title("Choose where to export")
                        .blocking_pick_folder(),
                )
            })
            .await
            .map_err(message)??;
            let Some(picked) = picked else {
                return Ok(None);
            };
            let path = picked.into_path().map_err(message)?;
            Ok(Some(PickDestination {
                path: path.to_string_lossy().into_owned(),
            }))
        })
        .await
}

fn page_views(plan: &ExportPlan) -> Vec<ExportPageView> {
    plan.pages
        .iter()
        .map(|page| ExportPageView {
            page_id: page.page_id,
            name: page.name.clone(),
            path: page.path.clone(),
            output: page.output,
            file: page.file.clone(),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub async fn prepare_export(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    ai: SettingsState<'_>,
    chatgpt: State<'_, ChatgptState>,
    service: ExportState<'_>,
    site: SiteState<'_>,
    project_id: Uuid,
    revision: u64,
    destination: Option<String>,
    page_ids: Option<Vec<Uuid>>,
    preview: bool,
    build_behaviours: Option<bool>,
    background: Option<bool>,
    pdf_mode: Option<String>,
) -> Result<ExportJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let (project, source) = {
                let workspace = workspace.locked();
                let project = workspace.project()?;
                if project.id != project_id || project.revision != revision {
                    return Err("The design changed. Export the current version again.".into());
                }
                (project.clone(), ExportSource::capture(&workspace, project)?)
            };
            let pdf_mode = normalize_pdf_mode(pdf_mode.as_deref());
            let background = background.unwrap_or(false);
            if background && !preview {
                return Err("Background code requires a preview page.".into());
            }
            let page_ids = page_ids.unwrap_or_default();
            let preview_page_id = if preview {
                if page_ids.len() != 1 {
                    return Err("Preview export prints one boundary at a time.".into());
                }
                let page = project
                    .pages
                    .iter()
                    .find(|page| page.id == page_ids[0])
                    .ok_or("This boundary no longer exists.")?;
                if !page.output.needs_ai() {
                    return Err("Preview shows pages.".into());
                }
                Some(page.id)
            } else {
                if !page_ids.is_empty() {
                    return Err("Export writes every included boundary.".into());
                }
                None
            };
            let export_page_ids = match preview_page_id {
                Some(chosen) if background => vec![chosen],
                Some(chosen) => desegnos_core::preview_page_ids(&project, chosen),
                None => page_ids.clone(),
            };
            if !preview {
                let mut workspace = workspace.locked();
                source.check(&workspace)?;
                workspace.head_version()?;
            }
            let job_id = Uuid::new_v4();
            let project = service.locked().with_accepted(project);
            let plan =
                desegnos_core::plan_export(&project, &export_page_ids, job_id).map_err(message)?;
            let preview_page = preview_page_id
                .and_then(|id| plan.pages.iter().find(|page| page.page_id == id))
                .map(|page| page.file.clone());
            let (destination_path, preview_folder) = if preview {
                let folder = {
                    let service = service.locked();
                    if background {
                        service.directory.clone()
                    } else {
                        service.prune_previews(None);
                        service.new_preview_folder()?
                    }
                };
                if !background {
                    site.locked().stop();
                }
                (folder.clone(), Some(folder))
            } else {
                let parent = destination.ok_or("Choose a destination folder before exporting.")?;
                create_default_destination(&app, &parent)?;
                (trusted_destination(parent)?, None)
            };
            let has_ai = plan.request_count > 0 && (!preview || build_behaviours.unwrap_or(false));
            let reused_behaviour_count =
                desegnos_core::reused_export_behaviour_count(&project, &plan);
            let mut view = ExportJobView {
                job_id,
                project_id,
                base_revision: project.revision,
                kind: ExportKind::Code,
                status: JobStatus::Prepared,
                message: if has_ai {
                    "Ready to generate behaviour. Sending uses your provider plan or credits."
                        .into()
                } else {
                    "Ready to write.".into()
                },
                summary: String::new(),
                estimate_usd: 0.0,
                usage: None,
                attempts: Vec::new(),
                pages: page_views(&plan),
                size_count: plan.pages.iter().map(|page| page.size_ids.len()).sum(),
                pointer_count: plan.pointers.len() + reused_behaviour_count,
                reused_behaviour_count,
                warnings: plan.warnings.clone(),
                result: None,
                error: None,
                provider_error: None,
                provider: None,
            };
            let connection = if has_ai {
                let connection = bound_connection(&ai, &chatgpt).await?;
                let snapshot = desegnos_core::plan_snapshot(&project, &plan);
                view.estimate_usd =
                    estimate_export(&ai, &plan, &snapshot, project.generation_mode)?;
                Some(connection)
            } else {
                let (rendered, warnings) =
                    render_static(&app, &project, &plan, preview, &pdf_mode)?;
                let mut bundle =
                    desegnos_core::direct_export_bundle_with_rendered(&project, &plan, rendered)
                        .map_err(message)?;
                bundle.warnings.extend(warnings);
                let written = commit(
                    &workspace,
                    &site,
                    &source,
                    &project,
                    &mut bundle,
                    &destination_path,
                    preview_folder.as_deref(),
                    preview,
                    preview_page.as_deref(),
                    background,
                )?;
                service.locked().remember(&project, &bundle)?;
                view.status = JobStatus::Ready;
                view.pointer_count = bundle.behaviours.len();
                view.reused_behaviour_count = bundle.behaviours.len();
                view.message = written.label.clone();
                view.summary = if bundle.behaviours.is_empty() {
                    "Rendered directly from the design.".into()
                } else {
                    String::new()
                };
                view.warnings.extend(bundle.warnings.iter().cloned());
                if plan.request_count > 0 {
                    view.warnings.push("Connect AI to build behaviours.".into());
                }
                view.result = Some(written);
                None
            };
            let mut service = service.locked();
            service.jobs.insert(
                job_id,
                ExportJob {
                    view: view.clone(),
                    source,
                    plan,
                    destination: Some(destination_path),
                    preview,
                    background,
                    preview_folder,
                    connection,
                    mode: project.generation_mode,
                    pdf_mode,
                    cancellation: CancellationToken::new(),
                },
            );
            Ok(view)
        })
        .await
}

async fn bound_connection(
    ai: &SettingsState<'_>,
    chatgpt: &ChatgptState,
) -> NativeResult<Connection> {
    let mut connection = ai.locked().connection();
    connection.account_id = bound_account(chatgpt, connection.authentication, "exporting").await?;
    Ok(connection)
}

fn estimate_export(
    ai: &SettingsState<'_>,
    plan: &ExportPlan,
    snapshot: &desegnos_core::RequirementsSnapshot,
    mode: GenerationMode,
) -> NativeResult<f64> {
    ai.locked()
        .export_estimate(plan, snapshot, mode)
        .map_err(message)
}

fn take_export_website(bundle: &mut ExportBundle) -> WebsiteExport {
    WebsiteExport {
        files: std::mem::take(&mut bundle.files),
        page_count: bundle.page_count(),
        warnings: bundle.warnings.clone(),
    }
}

fn export_record(
    project: &Project,
    version: i64,
    pages: Vec<desegnos_core::ExportedPage>,
    bundle: &ExportBundle,
) -> ExportRecord {
    ExportRecord {
        id: Uuid::new_v4(),
        project_id: project.id,
        version,
        destination: String::new(),
        exported_at: now(),
        pages,
        pointers: bundle.pointers.clone(),
        behaviours: bundle.behaviours.clone(),
    }
}

fn normalize_pdf_mode(raw: Option<&str>) -> String {
    match raw {
        Some("vector") => "vector".to_owned(),
        Some("text") => "text".to_owned(),
        Some("pixel") => "pixel".to_owned(),
        _ => "pixel".to_owned(),
    }
}

fn has_canonical_document_slides(project: &Project, plan: &ExportPlan) -> bool {
    plan.pages
        .iter()
        .filter(|page| page.output == desegnos_core::OutputType::Slide)
        .any(|page| {
            project
                .page(page.page_id)
                .ok()
                .and_then(|source| source.base_size().code())
                .is_some()
        })
}

fn missing_canonical_document_images<'a>(
    project: &Project,
    plan: &'a ExportPlan,
    files: &BTreeMap<String, Vec<u8>>,
) -> Vec<&'a str> {
    plan.pages
        .iter()
        .filter(|page| page.output == desegnos_core::OutputType::Image)
        .filter(|page| !files.contains_key(&page.file))
        .filter(|page| {
            project
                .page(page.page_id)
                .ok()
                .and_then(|source| source.base_size().code())
                .is_some()
        })
        .map(|page| page.file.as_str())
        .collect()
}

fn capture_failure_detail(warnings: &[String], file: &str) -> String {
    let prefix = format!("{file} used the built-in renderer");
    warnings
        .iter()
        .rev()
        .find(|warning| warning.starts_with(&prefix))
        .and_then(|warning| warning.strip_prefix(&prefix))
        .map(|tail| tail.trim_start_matches(['.', ':', ' ']).trim())
        .filter(|tail| !tail.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "Browser rendering did not return output.".to_owned())
}

fn render_static(
    app: &AppHandle,
    project: &Project,
    plan: &ExportPlan,
    preview: bool,
    pdf_mode: &str,
) -> Result<(BTreeMap<String, Vec<u8>>, Vec<String>), String> {
    if preview {
        return Ok((BTreeMap::new(), Vec::new()));
    }
    // Use bundled CEF for all PDF modes (Pixel, Vector, Text) and Social images
    // so ordinary canonical PageCode slides export with selectable vector text
    // and exact artwork without depending on an external Chrome/Edge install.
    // Affected slides with layered paint or print-sensitive CSS are rasterized
    // per slide with explicit disclosure while other slides remain vector.
    let (mut files, mut warnings) = crate::canvas_capture::render(app, project, plan, true);

    let slide_file = plan
        .pages
        .iter()
        .find(|page| page.output == desegnos_core::OutputType::Slide)
        .map(|page| page.file.clone());

    if let Some(ref file) = slide_file
        && !files.contains_key(file)
        && matches!(pdf_mode, "vector" | "text")
        && !crate::canvas_capture::deck_needs_layered_print(project, plan)
        && crate::browser_capture::find_headless_browser().is_some()
    {
        let (pdf_files, pdf_warnings) =
            crate::browser_capture::render_static(project, plan, true, false);
        if pdf_files.contains_key(file) {
            let prefix = format!("{file} used the built-in renderer");
            warnings.retain(|warning| !warning.starts_with(&prefix));
            files.extend(pdf_files);
            warnings.extend(pdf_warnings);
        }
    }

    // Never silently fall through to the legacy element-model built-in renderer
    // when canonical PageCode slides or images failed browser capture: doing so
    // drops all canonical artwork and reports a blank file as Ready.
    if let Some(ref file) = slide_file
        && !files.contains_key(file)
        && has_canonical_document_slides(project, plan)
    {
        let detail = capture_failure_detail(&warnings, file);
        return Err(format!(
            "Could not export {file}: browser PDF rendering failed ({detail})."
        ));
    }
    let missing_images = missing_canonical_document_images(project, plan, &files);
    if let Some(file) = missing_images.first() {
        let detail = capture_failure_detail(&warnings, file);
        return Err(format!(
            "Could not export {file}: browser image rendering failed ({detail})."
        ));
    }

    Ok((files, warnings))
}

#[allow(clippy::too_many_arguments)]
fn commit(
    workspace: &WorkspaceState<'_>,
    site: &SiteState<'_>,
    source: &ExportSource,
    project: &Project,
    bundle: &mut ExportBundle,
    destination: &Path,
    preview_folder: Option<&Path>,
    preview: bool,
    preview_page: Option<&str>,
    background: bool,
) -> Result<ExportResultView, ExportFailure> {
    // Hold ownership until the output and record are both published. A branch switch
    // must not occur between checking the source, writing files, and recording export.
    let mut workspace = workspace.locked();
    source.check(&workspace)?;
    if preview && !bundle.behaviours.is_empty() {
        let record = export_record(project, 0, Vec::new(), bundle);
        workspace.record_behaviours(record)?;
    }
    if background {
        return Ok(ExportResultView {
            label: "Behaviour written.".into(),
            path: String::new(),
            file_count: 0,
            page_count: bundle.page_count(),
            preview_url: None,
        });
    }
    let mut preview_file = String::new();
    let (path, file_count) = if preview {
        // Preview writes to an ephemeral temporary folder and does not mutate workspace
        // state after recording behaviours above; release the lock before disk I/O and serve.
        drop(workspace);
        let folder = preview_folder.ok_or("A preview needs its temporary folder.")?;
        let mut export = take_export_website(bundle);
        export.files.remove(desegnos_core::EXPORT_MANIFEST_FILE);
        for (name, bytes) in &mut export.files {
            if name.ends_with(".html") {
                inject_preview_controls(bytes);
            }
        }
        preview_file = preview_page
            .filter(|file| !file.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                export
                    .files
                    .keys()
                    .find(|file| file.ends_with(".html") && !file.contains('/'))
                    .cloned()
            })
            .unwrap_or_default();
        write_export_into(folder, &export, false).map_err(message)?;
        (folder.to_path_buf(), export.files.len())
    } else {
        let version = workspace.head_version()?;
        let mut record = export_record(project, version, bundle.pages.clone(), bundle);
        let export = take_export_website(bundle);
        let written = write_export_named(destination, &project.name, export, |path, export| {
            record.destination = path.to_string_lossy().into_owned();
            export.files.insert(
                desegnos_core::EXPORT_MANIFEST_FILE.into(),
                export_manifest(&record),
            );
            Ok(())
        })
        .map_err(message)?;
        workspace.record_export(record)?;
        drop(workspace);
        (written.path, written.file_count)
    };
    let preview_url = if preview {
        Some(
            site.locked()
                .serve(
                    &path,
                    desegnos_core::limits::MAX_LOCAL_PREVIEW_BYTES as usize,
                )
                .map_err(message)?
                + &preview_file,
        )
    } else {
        None
    };
    let label = if preview {
        "Preview is ready.".to_string()
    } else {
        format!(
            "Exported {} {}.",
            bundle.page_count(),
            if bundle.page_count() == 1 {
                "boundary"
            } else {
                "boundaries"
            }
        )
    };
    Ok(ExportResultView {
        label,
        path: path.to_string_lossy().into_owned(),
        file_count,
        page_count: bundle.page_count(),
        preview_url,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn start_export(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    ai: SettingsState<'_>,
    chatgpt: State<'_, ChatgptState>,
    service: ExportState<'_>,
    site: SiteState<'_>,
    job_id: Uuid,
) -> Result<ExportJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let (source, plan, connection, mode, cancellation) = {
                let mut service = service.locked();
                let service = &mut *service;
                let job = service
                    .jobs
                    .get_mut(&job_id)
                    .ok_or("This export is no longer available. Prepare it again.")?;
                if !matches!(
                    job.view.status,
                    JobStatus::Prepared | JobStatus::Failed | JobStatus::Cancelled
                ) {
                    return Err("Only a prepared or failed export can be sent.".into());
                }
                let connection = job
                    .connection
                    .clone()
                    .ok_or("This export has nothing to send.")?;
                job.view.status = JobStatus::Sending;
                job.view.error = None;
                job.view.provider_error = None;
                job.view.provider = Some(connection.provider);
                job.view.message = "Exporting…".into();
                job.cancellation = service.active.start(job_id, 0);
                (
                    job.source.clone(),
                    job.plan.clone(),
                    connection,
                    job.mode,
                    job.cancellation.clone(),
                )
            };
            let mut provider_error = None;
            let result: Result<_, ExportFailure> = async {
                // A stale prepared job must not even begin provider authentication.
                source.check(&workspace.locked())?;
                let access = resolve(&ai, &chatgpt, &connection, &cancellation)
                    .await
                    .map_err(|failure| {
                        provider_error = failure.provider_error.as_deref().cloned();
                        failure.message
                    })?;
                let snapshot = {
                    let workspace = workspace.locked();
                    desegnos_core::plan_snapshot(source.check(&workspace)?, &plan)
                };
                access
                    .check(&snapshot, mode, &plan.schema)
                    .map_err(message)?;
                access
                    .client
                    .generate(
                        desegnos_ai::GenerationRequest {
                            authentication: access.authentication,
                            snapshot: &snapshot,
                            mode,
                            schema: &plan.schema,
                            settings: &access.settings,
                            key: &access.key,
                            cancellation: &cancellation,
                        },
                        |_progress| {},
                    )
                    .await
                    .map_err(|error| {
                        provider_error = Some(error.clone());
                        message(error).into()
                    })
            }
            .await;
            if let Some(error) = provider_error
                && let Some(job) = service.locked().jobs.get_mut(&job_id)
            {
                job.view.provider_error = Some(error);
            }
            let finished = finish(&app, &workspace, &service, &site, &source, &plan, result);
            service.locked().active.remove(job_id);
            finished
        })
        .await
}

fn finish(
    app: &AppHandle,
    workspace: &WorkspaceState<'_>,
    service: &ExportState<'_>,
    site: &SiteState<'_>,
    source: &ExportSource,
    plan: &ExportPlan,
    result: Result<ProviderResponse, ExportFailure>,
) -> NativeResult<ExportJobView> {
    let job_id = plan.job_id;
    let (destination, preview, background, preview_folder, pdf_mode, cancellation) = {
        let guard = service.locked();
        let job = guard
            .jobs
            .get(&job_id)
            .ok_or("This export is no longer available.")?;
        (
            job.destination.clone(),
            job.preview,
            job.background,
            job.preview_folder.clone(),
            job.pdf_mode.clone(),
            job.cancellation.clone(),
        )
    };
    if cancellation.is_cancelled() {
        return record_cancelled(service, job_id);
    }
    let project = source.check(&workspace.locked()).cloned();
    let failure = match (project, result) {
        (_, Err(failure @ ExportFailure::Stale(_))) => failure,
        (Err(failure), response) => {
            return record_export_failure(service, job_id, failure, response.ok());
        }
        (Ok(_), Err(failure)) => failure,
        (Ok(project), Ok(response)) => {
            let applied = (|| {
                match &plan.kind {
                    ExportPlanKind::Comment { pointer_id } => {
                        apply_comment(
                            workspace,
                            source,
                            &project,
                            plan,
                            &response.text,
                            *pointer_id,
                        )?;
                    }
                    ExportPlanKind::Code => {
                        let project = service.locked().with_accepted(project);
                        let reply = desegnos_core::parse_export_reply(plan, &response.text)
                            .map_err(message)?;
                        let (rendered, warnings) =
                            render_static(app, &project, plan, preview, &pdf_mode)?;
                        let mut bundle = desegnos_core::ai_export_bundle_with_rendered(
                            &project, plan, &reply, rendered,
                        )
                        .map_err(message)?;
                        bundle.warnings.extend(warnings);
                        if cancellation.is_cancelled() {
                            return record_cancelled(service, job_id).map_err(ExportFailure::from);
                        }
                        let destination = destination
                            .as_deref()
                            .ok_or("This export has no destination folder.")?;
                        let written = commit(
                            workspace,
                            site,
                            source,
                            &project,
                            &mut bundle,
                            destination,
                            preview_folder.as_deref(),
                            preview,
                            None,
                            background,
                        )?;
                        service.locked().remember(&project, &bundle)?;
                        let mut guard = service.locked();
                        let job = job_mut(&mut guard, job_id)?;
                        job.view.pointer_count = bundle.behaviours.len();
                        job.view.summary = reply.summary;
                        job.view.warnings = bundle.warnings;
                        job.view.message = written.label.clone();
                        job.view.result = Some(written);
                    }
                }
                let mut guard = service.locked();
                let job = job_mut(&mut guard, job_id)?;
                job.view.record_received(response.usage);
                job.view.status = JobStatus::Ready;
                Ok(job.view.clone())
            })();
            return match applied {
                Ok(view) => Ok(view),
                Err(failure) => record_export_failure(service, job_id, failure, Some(response)),
            };
        }
    };
    record_export_failure(service, job_id, failure, None)
}

fn record_cancelled(service: &ExportState<'_>, job_id: Uuid) -> NativeResult<ExportJobView> {
    let mut guard = service.locked();
    let job = job_mut(&mut guard, job_id)?;
    job.view.status = JobStatus::Cancelled;
    job.view.message = stopped_notice(job.authentication());
    Ok(job.view.clone())
}

fn record_export_failure(
    service: &ExportState<'_>,
    job_id: Uuid,
    failure: ExportFailure,
    response: Option<ProviderResponse>,
) -> NativeResult<ExportJobView> {
    let mut guard = service.locked();
    let job = job_mut(&mut guard, job_id)?;
    if let Some(response) = response {
        job.view.record_received(response.usage);
    } else if matches!(failure, ExportFailure::Failed(_)) {
        job.view.attempts.push(ExportAttempt {
            ordinal: job.view.attempts.len() + 1,
            status: "failed".into(),
            usage: None,
        });
    }
    let (status, message) = match failure {
        ExportFailure::Stale(message) => {
            job.view.provider_error = None;
            (JobStatus::Stale, message.into())
        }
        ExportFailure::Failed(message) => (JobStatus::Failed, message),
    };
    job.view.status = status;
    job.view.error = Some(message.clone());
    job.view.message = message;
    Ok(job.view.clone())
}

fn apply_comment(
    workspace: &WorkspaceState<'_>,
    source: &ExportSource,
    project: &Project,
    plan: &ExportPlan,
    text: &str,
    pointer_id: Uuid,
) -> Result<String, ExportFailure> {
    let comment = desegnos_core::parse_comment_reply(plan, text).map_err(message)?;
    let record = project
        .last_export
        .as_ref()
        .filter(|record| !record.destination.is_empty())
        .ok_or("Export once before rewriting a pointer comment.")?;
    let path = host_native_export_path(
        &record.destination,
        "The previous export destination belongs to another operating system. Export to a local folder on this device first.",
    )?;
    let files = read_export_folder(&path, MAX_CHECK_BYTES).map_err(message)?;
    let fingerprint = pointer_fingerprints(&files)
        .get(&pointer_id)
        .cloned()
        .or_else(|| {
            record
                .pointers
                .get(&pointer_id)
                .map(|pointer| pointer.fingerprint.clone())
        })
        .ok_or("This pointer's code is no longer in the export folder.")?;
    let mut workspace = workspace.locked();
    source.check(&workspace)?;
    workspace
        .rewrite_pointer_comment(pointer_id, &comment, &fingerprint)
        .map_err(message)?;
    Ok(comment)
}

pub fn cancel_export(
    service: ExportState<'_>,
    job_id: Uuid,
) -> Result<ExportJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<ExportJobView> {
        let mut service = service.locked();
        let job = job_mut(&mut service, job_id)?;
        job.cancellation.cancel();
        if job.view.status == JobStatus::Sending {
            job.view.status = JobStatus::Cancelled;
            job.view.message = stopped_notice(job.authentication());
        }
        Ok(job.view.clone())
    })
}

pub fn get_export_job(
    workspace: WorkspaceState<'_>,
    service: ExportState<'_>,
    project_id: Uuid,
) -> Result<Option<ExportJobView>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<Option<ExportJobView>> {
        let workspace = workspace.locked();
        if !workspace.project().is_ok_and(|project| project.id == project_id) {
            return Ok(None);
        }
        let source = workspace.working_version()?;
        let service = service.locked();
        Ok(service.latest_for(project_id, &source).map(|job| job.view.clone()))
    })
}

fn inject_preview_controls(bytes: &mut Vec<u8>) {
    bytes.extend_from_slice(br#"<script>
addEventListener('keydown', event => {
  if (event.key === 'Escape') { event.preventDefault(); parent.postMessage('desegnos:preview-escape', '*'); }
}, true);
if (document.readyState === 'complete') parent.postMessage('desegnos:preview-ready', '*');
else addEventListener('load', () => parent.postMessage('desegnos:preview-ready', '*'), { once: true });
</script>"#);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportCheck {
    states: Vec<desegnos_core::PointerStateView>,
    last_export: Option<ExportRecord>,
    readable: bool,
}

pub fn recheck_export(
    workspace: WorkspaceState<'_>,
    project_id: Uuid,
) -> Result<ExportCheck, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<ExportCheck> {
        let project = active_project(&workspace, project_id)?;
        let Some(record) = project.last_export.clone() else {
            return Ok(ExportCheck {
                states: project.pointer_states(),
                last_export: None,
                readable: false,
            });
        };
        if record.destination.is_empty() {
            return Ok(ExportCheck {
                states: project.pointer_states(),
                last_export: Some(record),
                readable: false,
            });
        }
        let Ok(path) = host_native_export_path(&record.destination, "") else {
            // Historical export destination from another operating system:
            // preserve as read-only metadata without touching the local filesystem.
            return Ok(ExportCheck {
                states: project.pointer_states(),
                last_export: Some(record),
                readable: false,
            });
        };
        match read_export_folder(&path, MAX_CHECK_BYTES) {
            Ok(files) => Ok(ExportCheck {
                states: project.pointer_states_with_fingerprints(&pointer_fingerprints(&files)),
                last_export: Some(record),
                readable: true,
            }),
            Err(_) => Ok(ExportCheck {
                states: project.pointer_states(),
                last_export: Some(record),
                readable: false,
            }),
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn keep_pointer_code(
    workspace: WorkspaceState<'_>,
    ai: SettingsState<'_>,
    chatgpt: State<'_, ChatgptState>,
    service: ExportState<'_>,
    project_id: Uuid,
    pointer_id: Uuid,
) -> Result<ExportJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let (project, source) = {
                let workspace = workspace.locked();
                let project = workspace.project()?;
                if project.id != project_id {
                    return Err("The active project changed.".into());
                }
                (project.clone(), ExportSource::capture(&workspace, project)?)
            };
            let record = project
                .last_export
                .clone()
                .filter(|record| !record.destination.is_empty())
                .ok_or("Export once before rewriting a pointer comment.")?;
            let dest_path = host_native_export_path(
                &record.destination,
                "The previous export destination belongs to another operating system. Export to a local folder on this device first.",
            )?;
            let files = read_export_folder(&dest_path, MAX_CHECK_BYTES)
                .map_err(message)?;
            let marked = marked_pointer_code(&files, pointer_id);
            if marked.trim().is_empty() {
                return Err(
                "That pointer's code is no longer in the export folder. Keep the comment instead."
                    .into(),
            );
            }
            let job_id = Uuid::new_v4();
            let plan = desegnos_core::plan_comment(&project, pointer_id, &marked, job_id)
                .map_err(message)?;
            let connection = bound_connection(&ai, &chatgpt).await?;
            let snapshot = desegnos_core::plan_snapshot(&project, &plan);
            let estimate_usd = estimate_export(&ai, &plan, &snapshot, project.generation_mode)?;
            let view = ExportJobView {
                job_id,
                project_id,
                base_revision: project.revision,
                kind: ExportKind::Comment,
                status: JobStatus::Prepared,
                message:
                    "Ready to rewrite the comment. Sending uses your provider plan or credits."
                        .into(),
                summary: String::new(),
                estimate_usd,
                usage: None,
                attempts: Vec::new(),
                pages: Vec::new(),
                size_count: 0,
                pointer_count: 1,
                reused_behaviour_count: 0,
                warnings: Vec::new(),
                result: None,
                error: None,
                provider_error: None,
                provider: None,
            };
            let mut service = service.locked();
            service.jobs.insert(
                job_id,
                ExportJob {
                    view: view.clone(),
                    source,
                    plan,
                    destination: None,
                    preview: false,
                    background: false,
                    preview_folder: None,
                    connection: Some(connection),
                    mode: project.generation_mode,
                    pdf_mode: normalize_pdf_mode(None),
                    cancellation: CancellationToken::new(),
                },
            );
            Ok(view)
        })
        .await
}

pub fn close_preview(
    service: ExportState<'_>,
    site: SiteState<'_>,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<()> {
        site.locked().stop();
        service.locked().prune_previews(None);
        Ok(())
    })
}

pub fn open_export_folder(
    workspace: WorkspaceState<'_>,
    project_id: Uuid,
    path: String,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<()> {
        let record = {
            let workspace = workspace.locked();
            let project = workspace.project()?;
            if project.id != project_id {
                return Err("The active project changed.".into());
            }
            project
                .last_export
                .clone()
                .filter(|record| !record.destination.is_empty())
                .ok_or("Export before opening the result folder.")?
        };
        if record.destination != path {
            return Err("That folder is not this project's last export.".into());
        }
        let folder = host_native_export_path(
            &path,
            "The last export folder belongs to another operating system. Export to a local folder on this device first.",
        )?;
        if !folder.is_dir() {
            return Err("The last export folder is no longer there. Export again.".into());
        }
        crate::system_open::open(&folder).map_err(|_| {
            "Your export is safe, but its folder could not open. Open it in your file manager."
                .into()
        })
    })
}

pub fn open_in_browser(
    workspace: WorkspaceState<'_>,
    site: SiteState<'_>,
    project_id: Uuid,
) -> Result<String, crate::native_error::NativeFailure> {
    use crate::native_error::{NativeErrorKind, NativeFailure};
    let (url, target) = NativeErrorKind::Browser.run(|| -> NativeResult<(String, String)> {
        let project = active_project(&workspace, project_id)?;
        let record = project
            .last_export
            .clone()
            .filter(|record| !record.destination.is_empty())
            .ok_or("Export once before opening the result in a browser.")?;
        let path = host_native_export_path(
            &record.destination,
            "The last export folder belongs to another operating system. Export to a local folder on this device first.",
        )?;
        if !path.is_dir() {
            return Err("The last export folder is no longer there. Export again.".into());
        }
        let url = site
            .locked()
            .serve(
                &path,
                desegnos_core::limits::MAX_LOCAL_PREVIEW_BYTES as usize,
            )
            .map_err(message)?;
        let target = entry_url(&path, &url);
        Ok((url, target))
    })?;
    crate::system_open::open(&target).map_err(|_| {
        NativeFailure::from_serializable(
            serde_json::json!({
                "message": format!("The site is running at {url}, but no browser could open it."),
                "url": url,
            }),
            NativeErrorKind::Browser,
        )
    })?;
    Ok(target)
}

fn entry_url(folder: &Path, base: &str) -> String {
    if folder.join("index.html").is_file() {
        return base.to_owned();
    }
    if folder.join("slides.pdf").is_file() {
        return format!("{base}slides.pdf");
    }
    if let Ok(entries) = fs::read_dir(folder) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (name.ends_with(".html") || name.ends_with(".svg") || name.ends_with(".png"))
                    .then_some(name)
            })
            .collect();
        names.sort();
        if let Some(name) = names.into_iter().next() {
            return format!("{base}{name}");
        }
    }
    base.to_owned()
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_export.rs"));

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{
        Appearance, ExportBehaviour, ExportedPointer, Pointer, PointerKind, PointerSource,
        PointerTarget, Viewport, behaviour_fingerprint, plan_export,
    };

    #[test]
    fn restoring_export_status_ignores_newer_preview_jobs() {
        let project = Project::new(
            "Export".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut service = ExportService {
            active: crate::ai_job::ActiveJobs::new(Default::default()),
            directory: PathBuf::new(),
            jobs: BTreeMap::new(),
            accepted: BTreeMap::new(),
        };
        let mut export_id = Uuid::nil();
        for (revision, preview, background) in
            [(1, false, false), (2, true, false), (3, true, true)]
        {
            let job_id = Uuid::new_v4();
            if !preview {
                export_id = job_id;
            }
            let plan = plan_export(&project, &[], job_id).unwrap();
            service.jobs.insert(
                job_id,
                ExportJob {
                    view: ExportJobView {
                        job_id,
                        project_id: project.id,
                        base_revision: revision,
                        kind: ExportKind::Code,
                        status: JobStatus::Ready,
                        message: String::new(),
                        summary: String::new(),
                        estimate_usd: 0.0,
                        usage: None,
                        attempts: Vec::new(),
                        pages: Vec::new(),
                        size_count: 0,
                        pointer_count: 0,
                        reused_behaviour_count: 0,
                        warnings: Vec::new(),
                        result: None,
                        error: None,
                        provider_error: None,
                        provider: None,
                    },
                    source: ExportSource {
                        project_id: project.id,
                        revision,
                        working_version: (Uuid::nil(), None),
                    },
                    plan,
                    destination: None,
                    preview,
                    background,
                    preview_folder: None,
                    connection: None,
                    mode: project.generation_mode,
                    pdf_mode: normalize_pdf_mode(None),
                    cancellation: CancellationToken::new(),
                },
            );
        }
        assert_eq!(
            service.latest_for(project.id, &(Uuid::nil(), None)).unwrap().view.job_id,
            export_id
        );
        service.jobs.remove(&export_id);
        assert!(service.latest_for(project.id, &(Uuid::nil(), None)).is_none());
    }

    #[test]
    fn preview_controls_preserve_html_and_forward_editor_signals() {
        let mut page = b"<!doctype html><p>Preview</p>".to_vec();
        super::inject_preview_controls(&mut page);
        let html = String::from_utf8(page).unwrap();
        assert!(html.starts_with("<!doctype html><p>Preview</p>"));
        assert!(html.contains("desegnos:preview-escape"));
        assert!(html.contains("desegnos:preview-ready"));
        assert!(html.contains("}, true)"));
    }

    #[test]
    fn preview_acceptance_reuses_code_but_respects_keep_comment() {
        let mut project = Project::new(
            "Cache".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let pointer = Pointer {
            id: Uuid::new_v4(),
            kind: PointerKind::Change,
            from: PointerSource::Boundary {
                page_id,
                size_id: None,
            },
            to: PointerTarget::Boundary {
                page_id,
                size_id: None,
            },
            comment: "Toggle this page".into(),
            wiring: None,
            play: None,
            play_comment: String::new(),
        };
        let pointer_id = pointer.id;
        project.pointers.push(pointer.clone());
        let record = ExportRecord {
            id: Uuid::new_v4(),
            project_id: project.id,
            version: 1,
            destination: "/tmp/export".into(),
            exported_at: "now".into(),
            pages: vec![],
            pointers: BTreeMap::from([(
                pointer_id,
                ExportedPointer {
                    fingerprint: "a".repeat(64),
                    comment: pointer.comment.clone(),
                },
            )]),
            behaviours: BTreeMap::from([(
                pointer_id,
                ExportBehaviour {
                    accepted_revision: project.revision,
                    fingerprint: behaviour_fingerprint(&project, &pointer),
                    js: "console.log('accepted');".into(),
                },
            )]),
        };
        let mut service = ExportService {
            active: crate::ai_job::ActiveJobs::new(Default::default()),
            directory: PathBuf::new(),
            jobs: BTreeMap::new(),
            accepted: BTreeMap::from([(project.id, record.clone())]),
        };
        let prepared = service.with_accepted(project.clone());
        assert_eq!(
            plan_export(&prepared, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            0
        );
        project.last_export = Some(record);
        project
            .last_export
            .as_mut()
            .unwrap()
            .pointers
            .remove(&pointer_id);
        project.revision += 1;
        let forgotten = service.with_accepted(project.clone());
        assert_eq!(
            plan_export(&forgotten, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            1
        );
        service
            .accepted
            .get_mut(&project.id)
            .unwrap()
            .behaviours
            .get_mut(&pointer_id)
            .unwrap()
            .accepted_revision = project.revision;
        let accepted = service.with_accepted(project.clone());
        assert_eq!(
            plan_export(&accepted, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            0
        );
        project.revision += 1;
        let later_edit = service.with_accepted(project);
        assert_eq!(
            plan_export(&later_edit, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            0
        );
    }

    #[test]
    fn host_native_export_path_rejects_foreign_os_and_device_namespaces() {
        for bad in [
            "",
            "relative/path",
            r"\\.\C:\",
            r"\\./C:\fixture",
            r"\\./pipe\fixture",
            r"\\?/GLOBALROOT\fixture",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"\\.\pipe\docker_engine",
        ] {
            assert!(
                super::host_native_export_path(bad, "invalid").is_err(),
                "must reject device/invalid path: {bad}"
            );
        }
        #[cfg(windows)]
        {
            assert!(
                super::host_native_export_path("/Users/alice/site", "foreign").is_err(),
                "POSIX path must not be accepted as host-native on Windows"
            );
            for ok in [
                r"C:\Users\alice\site",
                "C:/Users/alice/My Site",
                r"\\?\C:\Users\alice\site",
                r"\\?\UNC\fictional-desegnos-fixture\share",
                r"\\?\UNC\fictional-desegnos-fixture\share\",
                r"\\?\UNC\fictional-desegnos-fixture\share\nested",
                r"\\fictional-desegnos-fixture\share",
                r"\\fictional-desegnos-fixture\share\",
                r"\\fictional-desegnos-fixture\share\nested",
            ] {
                assert!(
                    super::host_native_export_path(ok, "ok").is_ok(),
                    "expected valid Windows host-native export path: {ok}"
                );
            }
        }
        #[cfg(unix)]
        {
            assert!(
                super::host_native_export_path(r"C:\Users\alice\site", "foreign").is_err(),
                "Windows path must not be accepted as host-native on Unix"
            );
            assert!(
                super::host_native_export_path("/home/alice/site", "ok").is_ok()
            );
        }
    }

    #[test]
    fn des336_canonical_slide_and_image_fail_truthfully_when_browser_unavailable() {
        let deck = Project::untitled_document(
            "DES336 Failure Guard".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let page_ids: Vec<Uuid> = deck.pages.iter().map(|p| p.id).collect();
        let plan = desegnos_core::plan_export(&deck, &page_ids, Uuid::new_v4()).unwrap();
        assert!(super::has_canonical_document_slides(&deck, &plan));

        // Guard against falling through to blank legacy `slide_pdf` / `boundary_image`.
        let social = Project::untitled_document(
            "DES336 Image Guard".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SocialImage,
        )
        .unwrap();
        let social_ids: Vec<Uuid> = social.pages.iter().map(|p| p.id).collect();
        let social_plan = desegnos_core::plan_export(&social, &social_ids, Uuid::new_v4()).unwrap();
        assert_eq!(
            super::missing_canonical_document_images(&social, &social_plan, &BTreeMap::new()).len(),
            1
        );

        // Verify legacy element-only slides still remain eligible for legacy built-in fallback.
        let legacy_deck = Project::untitled(
            "Legacy Deck".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let legacy_ids: Vec<Uuid> = legacy_deck.pages.iter().map(|p| p.id).collect();
        let legacy_plan =
            desegnos_core::plan_export(&legacy_deck, &legacy_ids, Uuid::new_v4()).unwrap();
        assert!(!super::has_canonical_document_slides(&legacy_deck, &legacy_plan));

        let legacy_social = Project::untitled(
            "Legacy Social".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SocialImage,
        )
        .unwrap();
        let legacy_social_ids: Vec<Uuid> = legacy_social.pages.iter().map(|p| p.id).collect();
        let legacy_social_plan =
            desegnos_core::plan_export(&legacy_social, &legacy_social_ids, Uuid::new_v4()).unwrap();
        assert!(
            super::missing_canonical_document_images(
                &legacy_social,
                &legacy_social_plan,
                &BTreeMap::new()
            )
            .is_empty()
        );
    }
}
