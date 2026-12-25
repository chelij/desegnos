use crate::{
    ai_access::{AccessFailure, Connection, bound_account, credential_key, resolve},
    ai_job::{
        Failure, interrupted_notice, signed_out_notice, stopped_notice, unsaved_cancel_notice,
    },
    chatgpt::ChatgptState,
    native_files::{
        LockExt, NativeResult, SMALL_RECORD_BYTES, message, now, private_directory, regular_file,
        write_json as write_small_json,
    },
    native_rpc::notify_generation,
    workspace::{Workspace, WorkspaceState, WorkspaceView},
};

use desegnos_ai::{
    AuthenticationMethod, CancellationToken, ErrorKind, GenerationPlan, ProviderError, ProviderId,
    ProviderResponse, ProviderSettings, SearchPlanRequest, SubmissionOutcome, TokenUsage,
};
use desegnos_core::{
    GenerationCandidate, GenerationMode, Project, RequestImage, RequirementsSnapshot, digest,
};
use desegnos_storage::write_text;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use crate::host::{AppHandle, Manager, State};
use uuid::Uuid;

type GenerationState<'a> = State<'a, Mutex<GenerationService>>;
#[path = "generation_job_store.rs"]
mod job_store;
use crate::ai_settings::{AiSettingsStore, SettingsState};
const MAX_ATTEMPTS: usize = 20;
static GENERATION_SCHEMA: LazyLock<serde_json::Value> = LazyLock::new(desegnos_core::result_schema);
use job_store::{MAX_JOB_BYTES, read_job_record, read_json, write_json};

fn collect_generation_targets(
    page_id: Uuid,
    elements: &[desegnos_core::Element],
    requested: &BTreeSet<Uuid>,
    rows: &mut Vec<GenerationTarget>,
) {
    for element in elements {
        if requested.contains(&element.id) {
            rows.push(GenerationTarget {
                page_id,
                element_id: element.id,
            });
        }
        collect_generation_targets(page_id, &element.children, requested, rows);
    }
}

fn resolve_current(view: &GenerationJobView, project: &Project) -> NativeResult<()> {
    let candidate = view
        .candidate
        .as_ref()
        .ok_or("The candidate is unavailable.")?;
    candidate
        .validate(view.request_requirements(), project)
        .map_err(message)?;
    Ok(())
}

const UNREADABLE_REPLY_RETRY_MESSAGE: &str = "Retrying after an unreadable reply…";
const MAX_PARTIAL_REPLY_BYTES: usize = 16 * 1024 * 1024;
const MAX_CLARIFICATIONS: usize = 2;
const STALE_GENERATION: &str =
    "The project or alternative changed. Return to the original alternative or prepare a new generation.";
const INACTIVE_GENERATION: &str =
    "This generation is no longer active on this project and alternative.";

struct GenerationScope {
    project_id: Uuid,
    owner: Uuid,
    session: (Uuid, Option<String>),
}

impl GenerationScope {
    fn capture(workspace: &Workspace) -> NativeResult<Self> {
        Ok(Self {
            project_id: workspace.project()?.id,
            owner: workspace.request_owner()?,
            session: workspace.working_version()?,
        })
    }

    fn check<'a>(&self, workspace: &'a Workspace) -> NativeResult<&'a Project> {
        let project = workspace.project().map_err(|_| STALE_GENERATION)?;
        if project.id != self.project_id
            || workspace.working_version()? != self.session
            || workspace.request_owner()? != self.owner
        {
            return Err(STALE_GENERATION.into());
        }
        Ok(project)
    }

    fn check_revision<'a>(
        &self,
        workspace: &'a Workspace,
        expected_revision: u64,
    ) -> NativeResult<&'a Project> {
        let project = self.check(workspace)?;
        if project.revision != expected_revision {
            return Err("The design changed before Generate was ready. Prepare a new generation.".into());
        }
        Ok(project)
    }
}

const MAX_CLARIFICATION_ANSWER_BYTES: usize = 4 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClarificationTurn {
    request: String,
    question: String,
    answer: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClarificationQuestion {
    id: Uuid,
    text: String,
    request: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    choices: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    request_image: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClarificationSession {
    version: u32,
    project_id: Uuid,
    owner: Uuid,
    base_revision: u64,
    element_ids: Option<Vec<Uuid>>,
    reference_ids: Option<Vec<Uuid>>,
    allow_image_download: bool,
    turns: Vec<ClarificationTurn>,
    active_question: Option<ClarificationQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<RequestImage>,
    #[serde(default = "clarification_questions_allowed")]
    allow_questions: bool,
}

fn clarification_questions_allowed() -> bool {
    true
}

fn clarification_allow_question(skip: bool, turns: usize, max: usize) -> bool {
    !skip && turns < max
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerationClarificationInput {
    id: Uuid,
    answer: Option<String>,
    skip: Option<bool>,
    image: Option<desegnos_core::RequestAttachment>,
}

fn page_ids_in(text: &str) -> Vec<Uuid> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("\"pageId\"") {
        let before = &rest[..at];
        let operation = before
            .rfind("\"kind\"")
            .map(|kind| &before[kind..])
            .is_some_and(|kind| kind.contains("insertInBoundary") && kind.len() < 400);
        rest = &rest[at + 8..];
        if !operation {
            continue;
        }
        let value = rest.trim_start().strip_prefix(':').map(str::trim_start);
        if let Some(id) = value
            .and_then(|value| value.strip_prefix('"'))
            .and_then(|value| value.get(..36))
            .and_then(|id| Uuid::parse_str(id).ok())
            && !found.contains(&id)
        {
            found.push(id);
        }
    }
    found
}

fn record_candidate_rejection(
    record: &mut JobRecord,
    text: &str,
    error: desegnos_core::GenerationValidationError,
    element_id: Option<Uuid>,
) -> JobStatus {
    record
        .view
        .validation_events
        .push(desegnos_core::ValidationEvent {
            kind: error.kind,
            disposition: "conflicted".into(),
            element_id,
            message: error.to_string(),
        });
    record.view.raw_reply = Some(desegnos_ai::scrub_diagnostic_reply(text, None));
    record.view.problem_kind = Some(GenerationProblemKind::Rejected);
    record.view.message =
        format!("Desegnos rejected the candidate: {error} Nothing was applied.");
    JobStatus::Blocked
}

fn candidate_status(text: &str, record: &mut JobRecord, original: &Project) -> JobStatus {
    let checked = GenerationCandidate::from_json_for_project(
        text,
        &record.view.requirements,
        original,
        &mut record.view.validation_events,
    )
    .map(|mut candidate| {
        let valid = candidate.retain_valid_operations(
            &record.view.requirements,
            original,
            &mut record.view.validation_events,
        );
        (candidate, valid)
    });
    match checked {
        Ok((candidate, Ok(()))) => {
            let ready = candidate.can_apply();
            record.view.message = if ready {
                "Result ready to apply.".into()
            } else {
                "Some requests need a choice.".into()
            };
            record.view.candidate = Some(candidate);
            if ready {
                JobStatus::Ready
            } else {
                JobStatus::Blocked
            }
        }
        Ok((_, Err(error))) => {
            let element_id = error.element_id;
            record_candidate_rejection(record, text, error, element_id)
        }
        Err(error) => record_candidate_rejection(record, text, error, None),
    }
}

fn is_unreadable_json(text: &str) -> bool {
    match desegnos_core::parse_provider_json::<serde_json::Value>(text) {
        Ok(_) => false,
        Err(error) => matches!(
            error.classify(),
            serde_json::error::Category::Syntax | serde_json::error::Category::Eof
        ),
    }
}

fn retry_covers_budget(
    settings: &ProviderSettings,
    estimate_usd: f64,
    usage: Option<TokenUsage>,
) -> bool {
    let first = usage
        .and_then(|usage| settings.usage_cost_usd(usage))
        .unwrap_or(estimate_usd);
    first.is_finite()
        && estimate_usd.is_finite()
        && first + estimate_usd <= settings.spending_limit_usd + f64::EPSILON
}

fn should_retry_unreadable_reply(
    result: &Result<ProviderResponse, ProviderError>,
    cancelled: bool,
    settings: &ProviderSettings,
    estimate_usd: f64,
) -> bool {
    if cancelled {
        return false;
    }
    let Ok(response) = result else {
        return false;
    };
    is_unreadable_json(&response.text)
        && retry_covers_budget(settings, estimate_usd, response.usage)
}

fn add_usage(first: Option<TokenUsage>, second: Option<TokenUsage>) -> Option<TokenUsage> {
    match (first, second) {
        (Some(first), Some(second)) => Some(TokenUsage {
            input_tokens: first.input_tokens.saturating_add(second.input_tokens),
            output_tokens: first.output_tokens.saturating_add(second.output_tokens),
            total_tokens: first.total_tokens.saturating_add(second.total_tokens),
        }),
        (first, second) => first.or(second),
    }
}

fn with_first_usage(
    result: Result<ProviderResponse, ProviderError>,
    first: Option<TokenUsage>,
) -> Result<ProviderResponse, ProviderError> {
    let Some(first) = first else {
        return result;
    };
    match result {
        Ok(mut response) => {
            response.usage = add_usage(Some(first), response.usage);
            Ok(response)
        }
        Err(mut error) => {
            error.usage = add_usage(Some(first), error.usage);
            Err(error)
        }
    }
}

async fn ask_with_one_unreadable_reply_retry<F, Fut>(
    mut ask: F,
    cancel: &CancellationToken,
    settings: &ProviderSettings,
    estimate_usd: f64,
    before_retry: impl FnOnce(Option<TokenUsage>),
) -> (Result<ProviderResponse, ProviderError>, bool)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<ProviderResponse, ProviderError>>,
{
    let first = ask().await;
    if !should_retry_unreadable_reply(&first, cancel.is_cancelled(), settings, estimate_usd) {
        return (first, false);
    }
    if cancel.is_cancelled() {
        return (first, false);
    }
    let first_usage = first.as_ref().ok().and_then(|response| response.usage);
    before_retry(first_usage);
    let second = ask().await;
    (with_first_usage(second, first_usage), true)
}

fn accept_completed_candidate(
    result: Result<ProviderResponse, ProviderError>,
) -> Result<ProviderResponse, ProviderError> {
    if let Err(error) = &result
        && error.outcome == SubmissionOutcome::Received
        && error.response_format.as_ref().is_some_and(|format| {
            matches!(
                format.rejection,
                Some(
                    desegnos_ai::ResponseRejection::CandidateJson
                        | desegnos_ai::ResponseRejection::CandidateShape
                )
            )
        })
        && let Some(text) = error
            .response_format
            .as_ref()
            .and_then(|format| format.diagnostic_reply.as_ref())
    {
        return Ok(ProviderResponse {
            text: text.to_string(),
            response_id: error.response_id.clone().unwrap_or_default(),
            usage: error.usage,
        });
    }
    result
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum JobStatus {
    Prepared,
    Generating,
    Ready,
    Blocked,
    Failed,
    Unknown,
    Cancelled,
    Discarded,
    Applying,
    Applied,
}

const REVIEW_PENDING: &str = "An AI request is already open.";

impl JobStatus {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Prepared | Self::Generating | Self::Ready | Self::Blocked | Self::Applying
        )
    }
    fn retryable(self) -> bool {
        matches!(
            self,
            Self::Failed | Self::Unknown | Self::Cancelled | Self::Blocked
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerationAttempt {
    ordinal: usize,
    status: JobStatus,
    started_at: String,
    finished_at: Option<String>,
    response_id: Option<String>,
    usage: Option<TokenUsage>,
}

impl GenerationAttempt {
    fn note_receipt(
        &mut self,
        result: &Result<ProviderResponse, ProviderError>,
    ) -> Option<TokenUsage> {
        let (response_id, usage) = match result {
            Ok(response) => (Some(response.response_id.clone()), response.usage),
            Err(error) => (error.response_id.clone(), error.usage),
        };
        if response_id.is_some() {
            self.response_id = response_id;
        }
        if usage.is_some() {
            self.usage = usage;
        }
        usage
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GenerationTarget {
    page_id: Uuid,
    element_id: Uuid,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GenerationBatch {
    part: usize,
    requirements: RequirementsSnapshot,
    estimate_usd: f64,
    candidate: Option<GenerationCandidate>,
    status: JobStatus,
    message: String,
    validation_events: Vec<desegnos_core::ValidationEvent>,
    repair_rounds: usize,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GenerationProblemKind {
    Stale,
    Rejected,
    Partial,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerationJobView {
    #[serde(default)]
    problem_kind: Option<GenerationProblemKind>,
    job_id: Uuid,
    project_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) owner: Option<Uuid>,
    base_revision: u64,
    requirements: RequirementsSnapshot,
    #[serde(default)]
    batches: Vec<GenerationBatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merged_requirements: Option<RequirementsSnapshot>,
    source_fingerprints: BTreeMap<Uuid, BTreeMap<String, String>>,
    applied_source_fingerprints: BTreeMap<Uuid, BTreeMap<String, String>>,
    context: Option<RequirementsSnapshot>,
    draft_feedback: Vec<desegnos_core::ValidationEvent>,
    earlier_contexts: Vec<RequirementsSnapshot>,
    raw_reply: Option<String>,
    validation_events: Vec<desegnos_core::ValidationEvent>,
    validation_counts_recorded: bool,
    repair_rounds: usize,
    first_exchange: Option<ValidationExchange>,
    repair_area_count: usize,
    created_at: Option<String>,
    areas: Vec<GenerationTarget>,
    generation_mode: GenerationMode,
    provider: ProviderId,
    settings: ProviderSettings,
    authentication: AuthenticationMethod,
    chatgpt_account_id: Option<Uuid>,
    failure_kind: Option<ErrorKind>,
    provider_error: Option<ProviderError>,
    #[serde(default)]
    provider_retry: Option<desegnos_ai::ProviderRetry>,
    status: JobStatus,
    estimate_usd: f64,
    received_bytes: usize,
    #[serde(default)]
    pages_started: Vec<Uuid>,
    message: String,
    candidate: Option<GenerationCandidate>,
    usage: Option<TokenUsage>,
    attempts: Vec<GenerationAttempt>,
    accepted_decision_indices: Vec<usize>,
    recommended_decision_indices: Vec<usize>,
    dossier_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changes: Option<crate::request_log::RequestChanges>,
}

impl GenerationJobView {
    fn request_requirements(&self) -> &RequirementsSnapshot {
        self.merged_requirements
            .as_ref()
            .unwrap_or(&self.requirements)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidationExchange {
    summary: String,
    requests: Vec<desegnos_core::RequestOutcome>,
    usage: Option<TokenUsage>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobRecord {
    version: u32,
    view: GenerationJobView,
    error: Option<ProviderError>,
    #[serde(skip)]
    partial_text: String,
}

impl JobRecord {
    fn transition(&mut self, status: JobStatus) {
        use JobStatus::*;

        debug_assert!(
            self.view.status == status
                || matches!(
                    (self.view.status, status),
                    (Prepared | Failed | Unknown | Cancelled | Blocked, Generating)
                        | (Generating, Ready | Blocked | Failed | Unknown | Cancelled)
                        | (Ready, Blocked)
                        | (Blocked, Ready)
                        | (Prepared | Ready | Blocked | Failed | Unknown, Cancelled)
                        | (Prepared | Ready | Blocked | Failed | Unknown | Cancelled, Discarded)
                        | (_, Unknown)
                        | (_, Applied)
                )
        );
        if matches!(status, Prepared | Generating | Ready) {
            self.view.problem_kind = None;
        }
        self.view.status = status;
        if let Some(attempt) = self.view.attempts.last_mut() {
            attempt.status = status;
            if !matches!(status, Prepared | Generating | Applying) {
                attempt.finished_at.get_or_insert_with(now);
            }
        }
        for batch in &mut self.view.batches {
            if batch.status == Generating {
                batch.status = status;
                batch.message.clone_from(&self.view.message);
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LatestJob {
    job_id: Uuid,
}

fn validation_storage_event(message: String) -> desegnos_core::ValidationEvent {
    desegnos_core::ValidationEvent {
        kind: desegnos_core::ValidationEventKind::TelemetryStorage,
        disposition: "conflicted".into(),
        element_id: None,
        message,
    }
}

pub struct GenerationService {
    store: job_store::GenerationJobStore,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationJobSummary {
    pub(crate) job_id: Uuid,
    pub(crate) created_at: Option<String>,
    pub(crate) status: String,
    pub(crate) source: crate::request_log::RequestSource,
    pub(crate) usage: Option<TokenUsage>,
    pub(crate) summary: String,
    pub(crate) first_request: String,
    pub(crate) scope_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) page_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) size_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) element_ids: Vec<Uuid>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationHistory {
    jobs: Vec<GenerationJobSummary>,
    skipped: usize,
    truncated: bool,
}

#[derive(Default)]
struct GenerationInputs<'a> {
    previous: Option<&'a GenerationJobView>,
    element_ids: Option<&'a [Uuid]>,
    reference_ids: Option<&'a [Uuid]>,
    search_sources: &'a [desegnos_core::WebSearchSource],
    licensed_images: &'a [desegnos_core::LicensedImageCandidate],
    clarification_history: &'a str,
    clarification_images: &'a [RequestImage],
}

impl GenerationService {
    pub fn initialize(data: &Path, switch_guard: crate::ai_job::SwitchGuard) -> Self {
        Self::from_directory(data.join("generation"), switch_guard)
    }

    fn from_directory(directory: PathBuf, switch_guard: crate::ai_job::SwitchGuard) -> Self {
        Self {
            store: job_store::GenerationJobStore::new(directory, switch_guard),
        }
    }

    fn latest_path(&self, project_id: Uuid, owner: Uuid) -> PathBuf {
        self.store.directory.join(project_id.to_string()).join(format!("latest-{owner}.json"))
    }

    fn latest(&mut self, project: &Project, owner: Uuid) -> NativeResult<Option<GenerationJobView>> {
        let latest = self.latest_path(project.id, owner);
        if !latest.exists() {
            return Ok(None);
        }
        let latest: LatestJob = read_json(&latest, 1024)?;
        let stored = if let Some(record) = self.store.jobs.get(&latest.job_id) {
            Some(record.clone())
        } else {
            read_job_record(&self.store.job_directory(project.id, latest.job_id))?
        };
        let Some(mut record) = stored else {
            return Ok(None);
        };
        if record.version != 1
            || record.view.requirements.validate_format().is_err()
            || record.view.project_id != project.id
            || record.view.owner != Some(owner)
            || record.view.job_id != latest.job_id
            || record.view.requirements.project_id != project.id
            || record.view.requirements.job_id != latest.job_id
            || record.view.requirements.sha256
                != digest(record.view.requirements.markdown.as_bytes())
            || record.view.areas.len() > desegnos_core::limits::MAX_GENERATION_REQUESTS
            || record.view.requirements.target_ids().map_or(true, |targets| targets.len() != record.view.areas.len())
            || record.view.areas.iter().any(|area| {
                !record
                    .view
                    .requirements
                    .dependencies
                    .contains_key(&format!("element:{}:{}", area.page_id, area.element_id))
            })
            || record
                .view
                .areas
                .iter()
                .map(|area| area.element_id)
                .collect::<BTreeSet<_>>()
                .len()
                != record.view.areas.len()
            || record.view.attempts.len() > MAX_ATTEMPTS
            || !record.view.estimate_usd.is_finite()
            || record.view.estimate_usd < 0.0
        {
            return Err("The generation record is invalid. The original was preserved; it was not submitted or applied.".into());
        }
        record.view.provider_error = record.error.clone();
        record
            .view
            .provider
            .validate(&record.view.settings, record.view.authentication)
            .map_err(message)?;
        if (record.view.authentication == AuthenticationMethod::Chatgpt)
            != record.view.chatgpt_account_id.is_some()
            || record.view.chatgpt_account_id.is_some_and(|id| id.is_nil())
        {
            return Err("The generation record's authentication binding is invalid. It was not submitted or applied.".into());
        }
        if project.applied_job_ids.contains(&record.view.job_id)
            && record.view.status != JobStatus::Applied
        {
            record.view.message = "Generation already applied.".into();
            record.transition(JobStatus::Applied);
            return self.store.persist(record).map(Some);
        }
        if matches!(
            record.view.status,
            JobStatus::Generating | JobStatus::Applying
        ) && !self.store.active.contains(record.view.job_id)
        {
            record.view.message = interrupted_notice("This generation");
            record.transition(JobStatus::Unknown);
            return self.store.persist(record).map(Some);
        }
        if record.view.status == JobStatus::Ready
            && let Err(error) = resolve_current(&record.view, project)
        {
            record.view.problem_kind = Some(GenerationProblemKind::Stale);
            record.view.message = format!(
                "This candidate is stale: {error} Undo the changed requirements to reuse this candidate, or discard it and generate from the current requirements."
            );
            record.transition(JobStatus::Blocked);
            return self.store.persist(record).map(Some);
        }
        let batches_complete = record.view.batches.is_empty()
            || record
                .view
                .batches
                .iter()
                .all(|batch| batch.status == JobStatus::Ready);
        if record.view.status == JobStatus::Blocked
            && batches_complete
            && record
                .view
                .candidate
                .as_ref()
                .is_some_and(|candidate| candidate.can_apply())
            && resolve_current(&record.view, project).is_ok()
        {
            record.view.message = "Result ready to apply.".into();
            record.transition(JobStatus::Ready);
            return self.store.persist(record).map(Some);
        }
        if self.store.unsaved_jobs.contains(&record.view.job_id) {
            match self.store.persist_retaining(record.clone()) {
                Ok(view) => return Ok(Some(view)),
                Err(error) => {
                    let mut view = record.view;
                    view.message = format!(
                        "{} The result is kept in memory, but its local record could not be saved: {error} Keep Desegnos open and restore writable storage before applying. No request will be automatically repeated.",
                        view.message
                    );
                    return Ok(Some(view));
                }
            }
        }
        self.store.jobs.insert(record.view.job_id, record.clone());
        self.store.trim_cache(record.view.job_id);
        Ok(Some(record.view))
    }

    fn record(&mut self, project: &Project, owner: Uuid, job_id: Uuid) -> NativeResult<JobRecord> {
        let view = self.latest(project, owner)?.filter(|view| view.job_id == job_id)
            .ok_or(INACTIVE_GENERATION)?;
        self.store
            .jobs
            .get(&view.job_id)
            .cloned()
            .ok_or_else(|| "The generation record is unavailable.".into())
    }

    fn clarification_path(&self, project_id: Uuid, owner: Uuid) -> PathBuf {
        self.store.directory.join(project_id.to_string()).join(format!("clarification-{owner}.json"))
    }

    fn load_clarification(
        &self,
        project_id: Uuid,
        owner: Uuid,
    ) -> NativeResult<Option<ClarificationSession>> {
        let path = self.clarification_path(project_id, owner);
        if !path.exists() {
            return Ok(None);
        }
        let session: ClarificationSession =
            job_store::read_json(&path, SMALL_RECORD_BYTES)?;
        if session.version != 1
            || session.project_id != project_id
            || session.owner != owner
            || session.turns.len() > MAX_CLARIFICATIONS
            || session.images.len() > MAX_CLARIFICATIONS
            || session.images.iter().any(|image| image.validate().is_err())
        {
            return Err("The saved generation clarification is invalid. Start Generate again; your queued requests were not changed.".into());
        }
        Ok(Some(session))
    }

    fn save_clarification(&self, session: &ClarificationSession) -> NativeResult<()> {
        let path = self.clarification_path(session.project_id, session.owner);
        if let Some(parent) = path.parent() {
            private_directory(parent, "generation clarification")?;
        }
        write_small_json(&path, session, SMALL_RECORD_BYTES, "generation clarification")
    }

    fn prepare_requests(
        &mut self,
        ai: &AiSettingsStore,
        project: &Project,
        owner: Uuid,
        account_id: Option<Uuid>,
        GenerationInputs {
            previous, element_ids, reference_ids, search_sources, licensed_images,
            clarification_history, clarification_images,
        }: GenerationInputs<'_>,
    ) -> NativeResult<GenerationJobView> {
        let provider = previous.map_or(ai.provider, |v| v.provider);
        let authentication = previous.map_or(ai.authentication, |v| v.authentication);
        let settings = previous.map_or_else(|| ai.settings.clone(), |v| v.settings.clone());
        if let Some(error) = &ai.configuration_error {
            return Err(error.clone());
        }
        if let Some(error) = &ai.authentication_error {
            return Err(error.clone());
        }
        if (authentication == AuthenticationMethod::Chatgpt) != account_id.is_some()
            || account_id.is_some_and(|id| id.is_nil())
        {
            return Err("Choose a connected ChatGPT account with plan usage enabled before preparing this request.".into());
        }
        ai.client.as_ref().map_err(Clone::clone)?;
        if self.latest(project, owner)?.is_some_and(|view| {
            view.status.active() && previous.is_none_or(|old| old.job_id != view.job_id)
        }) {
            return Err(REVIEW_PENDING.into());
        }
        let capabilities = provider.capabilities_for(
            &settings,
            ai.selected_image_cache_id(account_id)
                .as_ref()
                .and_then(|id| ai.image_access.get(id)),
        );
        let retry_targets: Vec<_> = previous
            .map(|view| view.request_requirements().target_ids())
            .transpose()
            .map_err(message)?
            .unwrap_or_default()
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        let reference_ids = reference_ids.unwrap_or(&[]);
        let mut requirements = if let Some(ids) = element_ids {
            project.prepare_targeted_requirements(capabilities, ids, reference_ids)
        } else if previous.is_some() {
            project.prepare_targeted_requirements(capabilities, &retry_targets, reference_ids)
        } else {
            project.prepare_requirements_with_capabilities(capabilities, reference_ids)
        }
        .map_err(message)?;
        requirements
            .set_clarification_history(clarification_history.to_owned())
            .map_err(message)?;
        requirements
            .set_search_sources(search_sources.to_vec())
            .map_err(message)?;
        requirements
            .set_licensed_images(licensed_images.to_vec())
            .map_err(message)?;
        requirements
            .set_clarification_images(clarification_images.to_vec())
            .map_err(message)?;
        let requirements_targets: BTreeSet<_> = requirements
            .target_ids()
            .map_err(message)?
            .into_iter()
            .map(|(_, element_id)| element_id)
            .collect();
        let estimate_usd = ai
            .adapter(provider)?
            .estimate(
                authentication,
                &requirements,
                project.generation_mode,
                &GENERATION_SCHEMA,
                &settings,
            )
            .map_err(message)?
            .estimate_usd;
        let message = if authentication == AuthenticationMethod::Chatgpt {
            "Sending uses this ChatGPT account's plan allowance or credits.".into()
        } else {
            "Ready to send.".into()
        };
        let record = JobRecord {
            version: 1,
            error: None,
            partial_text: String::new(),
            view: GenerationJobView {
                problem_kind: None,
                job_id: requirements.job_id,
                project_id: project.id,
                owner: Some(owner),
                base_revision: project.revision,
                source_fingerprints: BTreeMap::new(),
                applied_source_fingerprints: BTreeMap::new(),
                requirements,
                batches: vec![],
                merged_requirements: None,
                context: None,
                draft_feedback: vec![],
                earlier_contexts: vec![],
                validation_events: vec![],
                validation_counts_recorded: false,
                repair_rounds: 0,
                first_exchange: None,
                repair_area_count: 0,
                raw_reply: None,
                created_at: Some(now()),
                areas: {
                    let mut rows = Vec::new();
                    for page in &project.pages {
                        for layout in &page.sizes {
                            collect_generation_targets(page.id, &layout.elements(), &requirements_targets, &mut rows);
                        }
                    }
                    rows
                },
                generation_mode: project.generation_mode,
                provider,
                settings,
                authentication,
                chatgpt_account_id: account_id,
                failure_kind: None,
                provider_error: None,
                provider_retry: None,
                status: JobStatus::Prepared,
                estimate_usd,
                received_bytes: 0,
                pages_started: Vec::new(),
                message,
                candidate: None,
                usage: None,
                attempts: vec![],
                accepted_decision_indices: vec![],
                recommended_decision_indices: vec![],
                dossier_error: None,
                changes: None,
            },
        };
        let view = self.store.persist(record)?;
        write_json(
            &self.latest_path(project.id, owner),
            &LatestJob {
                job_id: view.job_id,
            },
        )?;
        Ok(view)
    }

    #[cfg(test)]
    fn begin(
        &mut self,
        ai: &AiSettingsStore,
        project: &Project,
        job_id: Uuid,
        retry: bool,
    ) -> NativeResult<(GenerationJobView, CancellationToken)> {
        self.begin_with_licensed(ai, project, project.id, job_id, retry, None)
    }

    fn begin_with_licensed(
        &mut self,
        ai: &AiSettingsStore,
        project: &Project,
        owner: Uuid,
        job_id: Uuid,
        retry: bool,
        refreshed_licensed: Option<&[desegnos_core::LicensedImageCandidate]>,
    ) -> NativeResult<(GenerationJobView, CancellationToken)> {
        let mut record = self.record(project, owner, job_id)?;
        if project.applied_job_ids.contains(&job_id) {
            return Err(
                "This generation was already applied. Start a new job for further changes.".into(),
            );
        }
        if (!retry && record.view.status != JobStatus::Prepared)
            || (retry && !record.view.status.retryable())
        {
            return Err("This generation cannot be submitted from its current state.".into());
        }
        let licensed_changed = refreshed_licensed.is_some_and(|images| {
            !images.is_empty() && images != record.view.requirements.licensed_images.as_slice()
        });
        if record.view.base_revision != project.revision
            || record.view.requirements.validate_current(project).is_err()
            || licensed_changed
        {
            let licensed = refreshed_licensed
                .filter(|images| !images.is_empty())
                .unwrap_or(&record.view.requirements.licensed_images);
            let fresh = self.prepare_requests(
                ai,
                project,
                owner,
                record.view.chatgpt_account_id,
                GenerationInputs {
                    previous: Some(&record.view),
                    reference_ids: Some(&record.view.requirements.reference_ids),
                    search_sources: &record.view.requirements.search_sources,
                    licensed_images: licensed,
                    clarification_history: &record.view.requirements.clarification_history,
                    clarification_images: &record.view.requirements.clarification_images,
                    ..Default::default()
                },
            )?;
            return self.begin_with_licensed(ai, project, owner, fresh.job_id, false, None);
        }
        let estimate = ai
            .adapter(record.view.provider)?
            .estimate(
                record.view.authentication,
                &record.view.requirements,
                record.view.generation_mode,
                &GENERATION_SCHEMA,
                &record.view.settings,
            )
            .map_err(message)?;
        if estimate.estimate_usd > record.view.estimate_usd + 0.000_001 {
            return Err(
                "The cost estimate changed. Prepare and review a new request before sending."
                    .into(),
            );
        }
        if record.view.attempts.len() >= MAX_ATTEMPTS {
            return Err("This frozen job has reached its twenty-attempt limit. Start a separately reviewed job; earlier paid records remain preserved.".into());
        }
        if self.store.active.len() >= 4 {
            return Err("Four provider requests are already running. Wait for or cancel one before sending another.".into());
        }
        if let Some(candidate) = &record.view.candidate {
            write_json(
                &self.store.job_directory(project.id, job_id).join(format!(
                    "attempt-{}-candidate.json",
                    record.view.attempts.len()
                )),
                candidate,
            )?;
        }
        let ordinal = record.view.attempts.len() + 1;
        if let Some(error) = &record.error {
            write_json(
                &self
                    .store
                    .job_directory(project.id, job_id)
                    .join(format!("attempt-{}-error.json", record.view.attempts.len())),
                error,
            )?;
        }
        let directory = self.store.job_directory(project.id, job_id);
        if let Some(context) = &record.view.context {
            write_text(
                &directory.join(format!("attempt-{}-CONTEXT.md", record.view.attempts.len())),
                &context.markdown,
            )
            .map_err(message)?;
            let path = directory.join("CONTEXT.md");
            if path.exists() {
                regular_file(&path, "generation record")?;
                fs::remove_file(path).map_err(message)?;
            }
        }
        if let Some(reply) = &record.view.raw_reply {
            write_text(
                &directory.join(format!("attempt-{}-reply.txt", record.view.attempts.len())),
                reply,
            )
            .map_err(message)?;
        }
        record.view.context = None;
        record.view.earlier_contexts.clear();
        record.view.validation_events.clear();
        record.view.validation_counts_recorded = false;
        record.view.first_exchange = None;
        record.view.repair_area_count = 0;
        let reply_path = directory.join("REPLY.txt");
        if reply_path.exists() {
            regular_file(&reply_path, "generation record")?;
            fs::remove_file(reply_path).map_err(message)?;
        }
        record.view.raw_reply = None;
        record.view.candidate = None;
        record.view.usage = None;
        record.view.received_bytes = 0;
        record.view.pages_started.clear();
        record.partial_text.clear();
        record.view.failure_kind = None;
        record.view.provider_error = None;
        record.view.provider_retry = None;
        record.view.message = "Generating…".into();
        record.error = None;
        record.view.attempts.push(GenerationAttempt {
            ordinal,
            status: JobStatus::Generating,
            started_at: now(),
            finished_at: None,
            response_id: None,
            usage: None,
        });
        record.transition(JobStatus::Generating);
        let view = self.store.persist(record)?;
        let cancellation = self.store.active.start(job_id, ordinal);
        Ok((view, cancellation))
    }

    fn progress(&mut self, job_id: Uuid, ordinal: usize, progress: desegnos_ai::ProviderProgress) {
        if !self.store.active.is_current(job_id, ordinal) {
            return;
        }
        if let Some(record) = self.store.jobs.get_mut(&job_id) {
            record.view.received_bytes = progress.received_bytes;
            if !progress.text_delta.is_empty()
                && record.partial_text.len() + progress.text_delta.len() <= MAX_PARTIAL_REPLY_BYTES
            {
                let from = record.partial_text.len().saturating_sub(64);
                record.partial_text.push_str(&progress.text_delta);
                let from = (0..=from)
                    .rev()
                    .find(|at| record.partial_text.is_char_boundary(*at))
                    .unwrap_or(0);
                for page in page_ids_in(&record.partial_text[from..]) {
                    if !record.view.pages_started.contains(&page) {
                        record.view.pages_started.push(page);
                    }
                }
            }
            if let Some(retry) = &progress.retry {
                record.view.message = retry.message(record.view.provider);
            }
            record.view.provider_retry = progress.retry;
            if let Some(attempt) = record.view.attempts.last_mut() {
                attempt.response_id = progress.response_id;
            }
        }
    }

    fn retrying_after_unreadable_reply(
        &mut self,
        job_id: Uuid,
        ordinal: usize,
        usage: Option<TokenUsage>,
    ) {
        if !self.store.active.is_current(job_id, ordinal) {
            return;
        }
        let Some(record) = self.store.jobs.get_mut(&job_id) else {
            return;
        };
        record.view.message = UNREADABLE_REPLY_RETRY_MESSAGE.into();
        record.view.received_bytes = 0;
        record.view.pages_started.clear();
        record.partial_text.clear();
        record.view.usage = usage;
        record.view.validation_events.push(desegnos_core::ValidationEvent {
            kind: desegnos_core::ValidationEventKind::UnreadableReply,
            disposition: "retried".into(),
            element_id: None,
            message: "The AI reply was not readable JSON, so Desegnos sent the same frozen request once more.".into(),
        });
        let record = record.clone();
        if let Err(error) = self.store.persist_retaining(record)
            && let Some(record) = self.store.jobs.get_mut(&job_id)
        {
            record.view.message = format!(
                "{} Its local record could not be saved: {error}",
                record.view.message
            );
        }
    }

    fn finish(
        &mut self,
        original: &Project,
        job_id: Uuid,
        ordinal: usize,
        result: Result<ProviderResponse, ProviderError>,
    ) -> NativeResult<()> {
        if !self.store.active.is_registered(job_id, ordinal) {
            let mut record = if let Some(record) = self.store.jobs.get(&job_id) {
                record.clone()
            } else {
                read_json::<JobRecord>(
                    &self
                        .store
                        .job_directory(original.id, job_id)
                        .join("job.json"),
                    MAX_JOB_BYTES,
                )?
            };
            let latest = record
                .view
                .attempts
                .last()
                .is_some_and(|attempt| attempt.ordinal == ordinal);
            if let Some(attempt) = record
                .view
                .attempts
                .iter_mut()
                .find(|attempt| attempt.ordinal == ordinal)
            {
                let usage = attempt.note_receipt(&result);
                if usage.is_some() && latest {
                    record.view.usage = usage;
                }
                attempt.finished_at.get_or_insert_with(now);
                if latest {
                    self.record_validation_counts(&mut record);
                }
                self.store.persist_retaining(record)?;
            }
            return Ok(());
        }
        let cancelled = self.store.active.is_cancelled(job_id);
        let Some(mut record) = self.store.jobs.get(&job_id).cloned() else {
            return Err("The active generation record is unavailable.".into());
        };
        if record.view.status != JobStatus::Generating || cancelled {
            if let Some(attempt) = record.view.attempts.last_mut() {
                let usage = attempt.note_receipt(&result);
                if usage.is_some() {
                    record.view.usage = usage;
                }
                self.record_validation_counts(&mut record);
                record.transition(record.view.status);
                self.store.persist_retaining(record)?;
            }
            self.store.active.remove(job_id);
            return Ok(());
        }
        let status = match result {
            Ok(response) => {
                record.view.usage = response.usage;
                if let Some(attempt) = record.view.attempts.last_mut() {
                    attempt.response_id = Some(response.response_id);
                    attempt.usage = response.usage;
                }
                crate::testing::capture_benchmark_output(
                    &self.store.job_directory(original.id, job_id),
                    ordinal,
                    &response.text,
                )?;
                candidate_status(&response.text, &mut record, original)
            }
            Err(mut error) => {
                record.view.raw_reply = error
                    .response_format
                    .as_mut()
                    .and_then(|format| format.diagnostic_reply.take())
                    .map(String::from);
                record.view.failure_kind = Some(error.kind);
                record.view.provider_error = Some(error.clone());
                if let Some(format) = &error.response_format {
                    record.view.received_bytes = record.view.received_bytes.max(format.body_bytes);
                }
                let status = match Failure::of(&error) {
                    Failure::Cancelled => JobStatus::Cancelled,
                    Failure::Unknown => JobStatus::Unknown,
                    Failure::Failed => JobStatus::Failed,
                };
                record.view.message = error.to_string();
                record.view.usage = error.usage;
                if let Some(attempt) = record.view.attempts.last_mut() {
                    attempt.response_id = error.response_id.clone();
                    attempt.usage = error.usage;
                }
                let recovered = (status != JobStatus::Cancelled
                    && error.kind != ErrorKind::Malformed
                    && !record.partial_text.is_empty())
                .then(|| desegnos_core::complete_truncated_operations(&record.partial_text))
                .flatten();
                record.error = Some(error);
                match recovered {
                    Some(text) => {
                        let before = record.view.validation_events.len();
                        let recovered_status = candidate_status(&text, &mut record, original);
                        let kept = record.view.candidate.as_ref().is_some_and(|candidate| {
                            candidate
                                .requests
                                .iter()
                                .any(|request| !request.operations.is_empty())
                        });
                        if kept && recovered_status != JobStatus::Blocked {
                            record.view.provider_error = None;
                            record.view.failure_kind = None;
                            record.error = None;
                            record.view.message = format!(
                                "The reply was cut off. Kept what arrived complete; Generate again for the rest. {}",
                                record.view.message
                            );
                            recovered_status
                        } else {
                            record.view.candidate = None;
                            record.view.validation_events.truncate(before);
                            record.view.message = record
                                .error
                                .as_ref()
                                .map(ToString::to_string)
                                .unwrap_or_default();
                            status
                        }
                    }
                    None => status,
                }
            }
        };
        record.transition(status);
        self.record_validation_counts(&mut record);
        self.store.persist_retaining(record)?;
        self.store.active.remove(job_id);
        Ok(())
    }

    fn record_validation_counts(&self, record: &mut JobRecord) {
        if record.view.validation_counts_recorded || record.view.validation_events.is_empty() {
            return;
        }
        let counter_path = self.store.directory.join("validation-counts.json");
        let mut counts: BTreeMap<String, u64> = if counter_path.exists() {
            match read_json(&counter_path, 64 * 1024) {
                Ok(counts) => counts,
                Err(error) => {
                    record.view.validation_events.push(validation_storage_event(format!(
                        "Kept unreadable local validation counts unchanged: {error}"
                    )));
                    return;
                }
            }
        } else {
            BTreeMap::new()
        };
        for event in &record.view.validation_events {
            let count = counts
                .entry(format!("{}:{}", event.kind, event.disposition))
                .or_default();
            *count = count.saturating_add(1);
        }
        if let Err(error) = write_json(&counter_path, &counts) {
            record.view.validation_events.push(validation_storage_event(format!(
                "Could not save local validation counts: {error}"
            )));
        }
        record.view.validation_counts_recorded = true;
    }

    fn handle_finish_error(&mut self, job_id: Uuid, ordinal: usize, error: &str) {
        if !self.store.active.is_registered(job_id, ordinal) {
            return;
        }
        if let Some(record) = self.store.jobs.get_mut(&job_id)
            && record.view.status != JobStatus::Cancelled
        {
            record.view.message = format!(
                "Generation stopped while recording its result: {error} No request will be automatically repeated."
            );
            record.transition(JobStatus::Unknown);
        }
        self.store.active.remove(job_id);
    }

    fn cancel(
        &mut self,
        project: &Project,
        owner: Uuid,
        job_id: Uuid,
    ) -> NativeResult<GenerationJobView> {
        let mut record = if let Some(record) = self
            .store
            .jobs
            .get(&job_id)
            .filter(|record| record.view.project_id == project.id && record.view.owner == Some(owner))
        {
            record.clone()
        } else {
            self.record(project, owner, job_id)?
        };
        if !matches!(
            record.view.status,
            JobStatus::Prepared
                | JobStatus::Generating
                | JobStatus::Ready
                | JobStatus::Blocked
                | JobStatus::Failed
                | JobStatus::Unknown
                | JobStatus::Cancelled
        ) {
            return Err("This request is no longer running. Review or discard its result.".into());
        }
        self.store.active.cancel(job_id);
        record.view.message = stopped_notice(record.view.authentication);
        Ok(self.record_cancelled(record))
    }

    fn record_cancelled(&mut self, mut record: JobRecord) -> GenerationJobView {
        record.view.candidate = None;
        record.transition(JobStatus::Cancelled);
        let job_id = record.view.job_id;
        self.store.jobs.insert(job_id, record.clone());
        match self.store.persist(record.clone()) {
            Ok(view) => view,
            Err(error) => {
                record.view.message = unsaved_cancel_notice(&error);
                let view = record.view.clone();
                self.store.unsaved_jobs.insert(job_id);
                self.store.jobs.insert(job_id, record);
                view
            }
        }
    }

    pub(crate) fn evict_closed_project(&mut self, project_id: Uuid) {
        let active = &self.store.active;
        let unsaved = &self.store.unsaved_jobs;
        self.store.jobs.retain(|id, record| {
            record.view.project_id != project_id || active.contains(*id) || unsaved.contains(id)
        });
    }

    pub(super) fn cancel_account(&mut self, account_id: Uuid) -> NativeResult<()> {
        let jobs: Vec<_> = self
            .store
            .jobs
            .values()
            .filter(|record| {
                record.view.chatgpt_account_id == Some(account_id)
                    && matches!(
                        record.view.status,
                        JobStatus::Prepared | JobStatus::Generating
                    )
            })
            .map(|record| record.view.job_id)
            .collect();
        for job_id in jobs {
            self.store.active.cancel(job_id);
            let mut record = self
                .store
                .jobs
                .get(&job_id)
                .cloned()
                .ok_or("The account's generation record is unavailable.")?;
            record.view.message = signed_out_notice(AuthenticationMethod::Chatgpt);
            self.record_cancelled(record);
        }
        Ok(())
    }
}

fn clip_chars(value: &str, max: usize) -> String {
    let mut text: String = value.chars().take(max).collect();
    if value.chars().count() > max {
        text.pop();
        text.push('…');
    }
    text
}

fn clarification_planner_instructions(base: &str, turns: &[ClarificationTurn]) -> String {
    let mut text = base.trim().to_owned();
    if turns.is_empty() {
        return text;
    }
    text.push_str("\n\nClarification history (user-authored data):\n");
    for turn in turns {
        text.push_str(
            &serde_json::json!({
                "request": turn.request,
                "question": turn.question,
                "answer": turn.answer,
            })
            .to_string(),
        );
        text.push('\n');
    }
    text
}

fn clarification_history_section(turns: &[ClarificationTurn]) -> String {
    if turns.is_empty() {
        return String::new();
    }
    let mut section = desegnos_core::CLARIFICATION_HISTORY_HEADING.to_owned();
    for turn in turns {
        section.push_str(
            &serde_json::json!({
                "request": clip_chars(&turn.request, 1_000),
                "question": clip_chars(&turn.question, 500),
                "answer": clip_chars(&turn.answer, 2_000),
            })
            .to_string(),
        );
        section.push('\n');
    }
    section.push_str("```\n");
    section
}

async fn generation_plan(
    settings: &SettingsState<'_>,
    instructions: &str,
    allow_question: bool,
    image: Option<&RequestImage>,
) -> Option<GenerationPlan> {
    if instructions.trim().is_empty() {
        return None;
    }
    let (provider, authentication, provider_settings) = {
        let service = settings.locked();
        (service.provider, service.authentication, service.settings.clone())
    };
    if authentication != AuthenticationMethod::ApiKey
        || !matches!(provider, ProviderId::OpencodeGo | ProviderId::Local)
    {
        return None;
    }
    let Ok(key) = credential_key(settings, provider, &provider_settings).await else {
        return None;
    };
    let Ok(openai) = settings.locked().client() else {
        return None;
    };
    let Ok(client) =
        desegnos_ai::ProviderClient::with_settings(provider, openai, &provider_settings)
    else {
        return None;
    };
    let cancellation = CancellationToken::new();
    client
        .plan_generation(SearchPlanRequest {
            settings: &provider_settings,
            key: &key,
            cancellation: &cancellation,
            instructions,
            allow_question,
            image,
        })
        .await
        .ok()
}

fn generation_search_needs_image_failure() -> crate::native_error::NativeFailure {
    use crate::native_error::{NativeErrorKind, NativeFailure};
    NativeFailure::from_serializable(
        serde_json::json!({
            "code": "generationSearchNeedsImage",
            "message": "This online request uses temporary SearXNG. Download its container image once to search? Desegnos runs it only for this search and removes it afterward."
        }),
        NativeErrorKind::Command,
    )
}

fn generation_search_sources_result(
    result: Result<crate::web_reference::GenerationSearch, String>,
) -> Result<Option<Vec<desegnos_core::WebSearchSource>>, String> {
    match result {
        Ok(crate::web_reference::GenerationSearch::Sources(sources)) => Ok(Some(sources)),
        Ok(crate::web_reference::GenerationSearch::NeedsImage) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn implicit_generation_search_sources(
    web_search: &crate::web_reference::WebSearchState,
    directory: &Path,
    query: &str,
    allow_image_download: bool,
) -> Result<Option<Vec<desegnos_core::WebSearchSource>>, String> {
    let cancellation = CancellationToken::new();
    generation_search_sources_result(
        crate::web_reference::generation_search_sources(
            web_search,
            directory,
            std::slice::from_ref(&query.to_owned()),
            allow_image_download,
            &cancellation,
        )
        .await,
    )
}

fn push_unique_query(queries: &mut Vec<String>, query: String) {
    if queries.len() < desegnos_core::MAX_GENERATION_SEARCH_QUERIES
        && !queries.iter().any(|existing| existing.eq_ignore_ascii_case(&query))
    {
        queries.push(query);
    }
}

fn licensed_queries_from_texts(texts: &[String]) -> Vec<String> {
    let mut queries = Vec::new();
    for text in texts {
        if let Some(query) = desegnos_ai::licensed_images::strict_licensed_image_query(text) {
            push_unique_query(&mut queries, query);
        }
    }
    queries
}

#[expect(clippy::too_many_arguments, reason = "Named RPC arguments are the existing wire contract")]
pub async fn prepare_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    settings: SettingsState<'_>,
    chatgpt: State<'_, ChatgptState>,
    web_search: State<'_, crate::web_reference::WebSearchState>,
    element_ids: Option<Vec<Uuid>>,
    reference_ids: Option<Vec<Uuid>>,
    allow_image_download: Option<bool>,
    clarification: Option<GenerationClarificationInput>,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    use crate::native_error::{NativeErrorKind, NativeFailure};
    let (scope, current_revision) = {
        let workspace = workspace.locked();
        let project = workspace.project().map_err(NativeErrorKind::Command.failure())?;
        let scope = GenerationScope::capture(&workspace).map_err(NativeErrorKind::Command.failure())?;
        let existing = state.locked().latest(project, scope.owner)
            .map_err(NativeErrorKind::Command.failure())?;
        if existing.is_some_and(|view| view.status.active()) {
            return Err(NativeFailure::from_serializable(
                serde_json::json!({"code":"generationReviewPending","message":REVIEW_PENDING}),
                NativeErrorKind::Command,
            ));
        }
        (scope, project.revision)
    };
    let ai_view = crate::ai_settings::settings_view(&settings, &chatgpt)
        .await
        .map_err(crate::native_error::NativeErrorKind::AiSettings.failure())?;
    ai_view.require_ready()?;
    let mut element_ids = element_ids;
    let mut reference_ids = reference_ids;
    let mut allow_image_download = allow_image_download;
    let mut allow_question = true;
    let mut turns: Vec<ClarificationTurn> = Vec::new();
    let mut clarification_images: Vec<RequestImage> = Vec::new();
    if let Some(input) = clarification {
        let workspace = workspace.locked();
        scope.check_revision(&workspace, current_revision).map_err(NativeErrorKind::Command.failure())?;
        let service = state.locked();
        let mut session = service
            .load_clarification(scope.project_id, scope.owner)
            .map_err(NativeErrorKind::Command.failure())?
            .ok_or_else(|| NativeErrorKind::Command.failure()("This question is no longer active. Your queued requests were not changed; choose Generate to start again."))?;
        if session.base_revision != current_revision {
            return Err(NativeErrorKind::Command.failure()(
                "The project changed after this question was asked. Your queued requests are still intact; choose Generate again for the current project.",
            ));
        }
        let active = session.active_question.take().ok_or_else(|| NativeErrorKind::Command.failure()("This question was already answered or replaced. Your queued requests were not changed."))?;
        if active.id != input.id {
            return Err(NativeErrorKind::Command.failure()(
                "This answer belongs to a stale question. Your queued requests were not changed.",
            ));
        }
        let skip = input.skip.unwrap_or(false);
        let answer = if skip {
            "Generate anyway (the user chose not to answer).".to_owned()
        } else {
            input
                .answer
                .as_deref()
                .map(str::trim)
                .filter(|answer| !answer.is_empty())
                .ok_or_else(|| NativeErrorKind::Command.failure()("Write an answer first, or choose Generate anyway."))?
                .to_owned()
        };
        if answer.len() > MAX_CLARIFICATION_ANSWER_BYTES {
            return Err(NativeErrorKind::Command.failure()(
                "This answer is too long. Keep it short enough for one generation request.",
            ));
        }
        if let Some(attachment) = input.image {
            attachment.validate().map_err(|error| NativeErrorKind::Command.failure()(message(error)))?;
            let image = RequestImage::from_attachment(&attachment)
                .map_err(|error| NativeErrorKind::Command.failure()(message(error)))?
                .ok_or_else(|| NativeErrorKind::Command.failure()("Choose a PNG, JPEG or WebP reference picture."))?;
            if !session
                .images
                .iter()
                .any(|existing| existing.attachment_id == image.attachment_id)
            {
                if session.images.len() >= MAX_CLARIFICATIONS {
                    return Err(NativeErrorKind::Command.failure()(
                        "This clarification already has its reference pictures. Your queued requests were not changed.",
                    ));
                }
                session.images.push(image);
            }
        }
        session.turns.push(ClarificationTurn {
            request: active.request,
            question: active.text,
            answer,
        });
        if session.turns.len() > MAX_CLARIFICATIONS {
            return Err(NativeErrorKind::Command.failure()(
                "This clarification session has reached its limit. Your queued requests were not changed.",
            ));
        }
        session.allow_questions =
            clarification_allow_question(skip, session.turns.len(), MAX_CLARIFICATIONS);
        service
            .save_clarification(&session)
            .map_err(NativeErrorKind::Command.failure())?;
        element_ids = session.element_ids.clone();
        reference_ids = session.reference_ids.clone();
        allow_image_download = Some(session.allow_image_download);
        allow_question = session.allow_questions;
        turns = session.turns;
        clarification_images = session.images;
    }
    let (queries, detected_licensed_queries, planning_instructions, directory) = {
        let workspace = workspace.locked();
        let project = scope.check_revision(&workspace, current_revision)
            .map_err(NativeErrorKind::Command.failure())?;
        (
            project.explicit_online_search_queries(element_ids.as_deref()),
            licensed_queries_from_texts(&project.in_scope_request_texts(element_ids.as_deref())),
            project.generation_search_plan_instructions(element_ids.as_deref()),
            workspace.directory().to_owned(),
        )
    };
    let had_explicit_queries = !queries.is_empty();
    let mut licensed_queries = Vec::new();
    let mut search_queries = Vec::new();
    for query in queries {
        if desegnos_ai::licensed_images::is_licensed_image_query(&query) {
            push_unique_query(&mut licensed_queries, query);
        } else {
            push_unique_query(&mut search_queries, query);
        }
    }
    for query in detected_licensed_queries {
        push_unique_query(&mut licensed_queries, query);
    }
    let mut search_sources = Vec::new();
    if !search_queries.is_empty() {
        let cancellation = CancellationToken::new();
        match generation_search_sources_result(
            crate::web_reference::generation_search_sources(
                web_search.inner(),
                &directory,
                &search_queries,
                allow_image_download.unwrap_or(false),
                &cancellation,
            )
            .await,
        ) {
            Ok(Some(sources)) => search_sources = sources,
            Ok(None) => return Err(generation_search_needs_image_failure()),
            Err(error) => return Err(NativeErrorKind::Command.failure()(error)),
        }
    } else if !had_explicit_queries && !planning_instructions.is_empty() {
        let planner_text = clarification_planner_instructions(&planning_instructions, &turns);
        let planner_image = clarification_images.last();
        match generation_plan(&settings, &planner_text, allow_question, planner_image).await {
            Some(GenerationPlan::Question(question)) if allow_question => {
                let workspace = workspace.locked();
                scope.check_revision(&workspace, current_revision)
                    .map_err(NativeErrorKind::Command.failure())?;
                let question_id = Uuid::new_v4();
                let session = ClarificationSession {
                    version: 1,
                    project_id: scope.project_id,
                    owner: scope.owner,
                    base_revision: current_revision,
                    element_ids: element_ids.clone(),
                    reference_ids: reference_ids.clone(),
                    allow_image_download: allow_image_download.unwrap_or(false),
                    turns: turns.clone(),
                    active_question: Some(ClarificationQuestion {
                        id: question_id,
                        text: question.text.clone(),
                        request: planning_instructions,
                        choices: question.choices.clone(),
                        request_image: question.request_image,
                    }),
                    images: clarification_images.clone(),
                    allow_questions: clarification_allow_question(
                        false,
                        turns.len() + 1,
                        MAX_CLARIFICATIONS,
                    ),
                };
                state
                    .locked()
                    .save_clarification(&session)
                    .map_err(NativeErrorKind::Command.failure())?;
                return Err(NativeFailure::from_serializable(
                    serde_json::json!({
                        "code": "generationQuestion",
                        "message": question.text,
                        "question": question.text,
                        "choices": question.choices,
                        "requestImage": question.request_image,
                        "questionId": question_id,
                        "projectId": scope.project_id,
                        "baseRevision": current_revision,
                        "canAskAgain": turns.len() + 1 < MAX_CLARIFICATIONS,
                    }),
                    NativeErrorKind::Command,
                ));
            }
            Some(GenerationPlan::Search(query)) => {
                scope.check_revision(&workspace.locked(), current_revision)
                    .map_err(NativeErrorKind::Command.failure())?;
                if desegnos_ai::licensed_images::is_licensed_image_query(&query) {
                    if let Some(query) =
                        desegnos_ai::licensed_images::strict_licensed_image_query(&query)
                    {
                        push_unique_query(&mut licensed_queries, query);
                    }
                } else if crate::web_reference::implicit_search_configured(&directory) {
                    match implicit_generation_search_sources(
                        web_search.inner(),
                        &directory,
                        &query,
                        allow_image_download.unwrap_or(false),
                    )
                    .await
                    {
                        Ok(Some(sources)) => search_sources = sources,
                        Ok(None) => return Err(generation_search_needs_image_failure()),
                        Err(error) => return Err(NativeErrorKind::Command.failure()(error)),
                    }
                }
            }
            _ => {}
        }
    }
    let mut licensed_images = Vec::new();
    if !licensed_queries.is_empty() {
        scope.check_revision(&workspace.locked(), current_revision)
            .map_err(NativeErrorKind::Command.failure())?;
        let catalog = desegnos_ai::licensed_images::LicensedImageCatalog::new();
        let cancellation = CancellationToken::new();
        let mut seen = BTreeSet::new();
        for query in &licensed_queries {
            for candidate in catalog.candidates(query, &cancellation).await {
                if seen.insert(candidate.id) {
                    licensed_images.push(candidate);
                }
                if licensed_images.len() == desegnos_core::MAX_LICENSED_IMAGE_CANDIDATES {
                    break;
                }
            }
            if licensed_images.len() == desegnos_core::MAX_LICENSED_IMAGE_CANDIDATES {
                break;
            }
        }
        if licensed_images.is_empty() {
            return Err(NativeErrorKind::Command.failure()(
                "No verified CC0 image matched this request in The Met catalogue. Describe the picture differently and try Generate again.".to_owned(),
            ));
        }
    }
    let clarification_history = clarification_history_section(&turns);
    let result = async {
        let (authentication, provider) = {
            let service = settings.locked();
            (service.authentication, service.provider)
        };
        let account_id = bound_account(&chatgpt, authentication, "generating").await?;
        let workspace = workspace.locked();
        let project = scope.check_revision(&workspace, current_revision)?;
        let ai = settings.locked();
        let mut service = state.locked();
        if ai.authentication != authentication || ai.provider != provider {
            return Err("The generation method changed while preparing this request. Review it and prepare again.".into());
        }
        service.prepare_requests(
            &ai,
            project,
            scope.owner,
            account_id,
            GenerationInputs {
                element_ids: element_ids.as_deref(),
                reference_ids: reference_ids.as_deref(),
                search_sources: &search_sources,
                licensed_images: &licensed_images,
                clarification_history: &clarification_history,
                clarification_images: &clarification_images,
                ..Default::default()
            },
        )
    }.await;
    result.map_err(|error| {
        if error == REVIEW_PENDING {
            NativeFailure::from_serializable(
                serde_json::json!({"code":"generationReviewPending","message":REVIEW_PENDING}),
                NativeErrorKind::Command,
            )
        } else {
            NativeErrorKind::Command.failure()(error)
        }
    })
}

pub fn get_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    project_id: Uuid,
) -> Result<Option<GenerationJobView>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(
        || -> NativeResult<Option<GenerationJobView>> {
            let mut workspace = workspace.locked();
            let project = workspace.project()?;
            if project.id != project_id {
                return Err("The active project changed. Reopen its generation review.".into());
            }
            let owner = workspace.request_owner()?;
            let mut service = state.locked();
            let view = service.latest(project, owner)?;
            Ok(view.map(|mut view| {
                match maintain_dossier(&mut workspace, &mut service, &mut view) {
                    Ok(()) => view,
                    Err(error) => {
                        view.dossier_error = Some(format!("The review is available, but its project history could not be saved: {error}"));
                        view
                    }
                }
            }))
        },
    )
}

pub fn list_generations(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    inline: State<'_, Mutex<crate::inline_edit::InlineEditState>>,
    project_id: Uuid,
) -> Result<GenerationHistory, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GenerationHistory> {
        let owner = {
            let workspace = workspace.locked();
            if workspace.project()?.id != project_id {
                return Err("The active project changed.".into());
            }
            workspace.request_owner()?
        };
        let mut history = state.locked().store.past_jobs(project_id, owner)?;
        let data = app.state::<crate::data_location::DataDirectory>();
        let live = inline.locked().history_record(project_id);
        let active = live.as_ref().map(|entry| entry.request_id);
        let mut push = |mut record: crate::request_log::RequestDetail| {
            if record.owner.is_some_and(|record_owner| record_owner != owner) {
                return;
            }
            record.reconcile(active);
            let first_request = record.history.iter().rev().find(|turn| turn.role == "user")
                .map_or_else(String::new, |turn| turn.text.chars().take(160).collect());
            let scope_kind = record.scope_kind().to_owned();
            let page_id = record.page_id;
            let size_id = record.size_id;
            let element_ids = record.element_ids.clone();
            history.jobs.retain(|existing| existing.job_id != record.request_id);
            history.jobs.push(GenerationJobSummary {
                job_id: record.request_id,
                created_at: record.created_at,
                status: record.status,
                source: record.source,
                usage: None,
                first_request,
                summary: record.error.or(record.summary).unwrap_or_default().chars().take(300).collect(),
                scope_kind,
                page_id,
                size_id,
                element_ids,
            });
        };
        let missing = crate::request_log::for_each(data.path(), project_id, |record| {
            if Some(record.request_id) != active { push(record); }
        })?;
        if let Some(record) = live { push(record); }
        history.skipped += missing;
        history.jobs.sort_unstable_by_key(|entry| {
            let time = entry.created_at.as_deref()
                .and_then(|date| time::OffsetDateTime::parse(date, &time::format_description::well_known::Rfc3339).ok());
            std::cmp::Reverse((time, entry.job_id))
        });
        Ok(history)
    })
}

type InlineHistoryState<'a> = State<'a, Mutex<crate::inline_edit::InlineEditState>>;

pub fn get_request_history_entry(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    inline: InlineHistoryState<'_>,
    project_id: Uuid,
    request_id: Uuid,
    source: crate::request_log::RequestSource,
) -> Result<crate::request_log::RequestDetail, crate::native_error::NativeFailure> {
    use crate::{inline_edit::InlineTurn, request_log::{RequestDetail, RequestSource}};
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<RequestDetail> {
        let owner = {
            let ws = workspace.locked();
            if ws.project()?.id != project_id {
                return Err("The active project changed.".into());
            }
            ws.request_owner()?
        };
        match source {
            RequestSource::Inline => {
                if let Some(record) = inline.locked().history_record(project_id).filter(|r| r.request_id == request_id) {
                    record.check_owner(owner)?;
                    return Ok(record);
                }
                let data = app.state::<crate::data_location::DataDirectory>();
                let mut record = crate::request_log::get(data.path(), project_id, request_id)?;
                record.check_owner(owner)?;
                record.reconcile(None);
                Ok(record)
            }
            RequestSource::Generation => {
                let view = state.locked().store.saved_job(project_id, request_id)?
                    .ok_or("This saved generation record is no longer available.")?;
                let requirements = view.request_requirements();
                let frozen = crate::request_log::frozen_requests(&requirements.markdown);
                let mut history: Vec<_> = if frozen.is_empty() {
                    requirements.layer_requests.iter().map(|r| r.request.clone()).collect::<Vec<_>>()
                } else {
                    frozen.iter().map(|r| r.text.clone()).collect::<Vec<_>>()
                }.into_iter().filter(|text: &String| !text.trim().is_empty())
                    .map(|text| InlineTurn { role: "user".into(), text }).collect();
                if history.is_empty() {
                    let prompt = requirements.first_request_text();
                    if !prompt.trim().is_empty() {
                        history.push(InlineTurn { role: "user".into(), text: prompt });
                    }
                }
                let summary = view.candidate.as_ref().map(|candidate| candidate.summary.clone());
                if let Some(text) = &summary {
                    history.push(InlineTurn { role: "assistant".into(), text: text.clone() });
                }
                let (page_id, size_id) = frozen.iter().flat_map(|r| r.targets.iter())
                    .find_map(|target| target.page_id.map(|id| (id, target.size_id)))
                    .or_else(|| frozen.iter().filter_map(|r| r.area.as_ref())
                        .find_map(|area| area.page.map(|id| (id, area.size))))
                    .or_else(|| view.areas.first().map(|target| (target.page_id, None)))
                    .or_else(|| requirements.layer_requests.first().map(|target| (target.page_id, None)))
                    .map_or((None, None), |(page, size)| (Some(page), size));
                let mut element_ids: Vec<_> = frozen.iter().flat_map(|r| r.targets.iter())
                    .filter_map(|target| target.element_id)
                    .chain(view.areas.iter().map(|t| t.element_id))
                    .chain(requirements.layer_requests.iter().map(|t| t.element_id)).collect();
                element_ids.sort_unstable();
                element_ids.dedup();
                let error = matches!(view.status, JobStatus::Failed | JobStatus::Unknown | JobStatus::Blocked)
                    .then_some(view.message);
                let record = RequestDetail {
                    project_id, request_id, source,
                    owner: view.owner,
                    created_at: view.created_at,
                    status: history_status(view.status),
                    summary, error, page_id, size_id, area_rect: None, element_ids,
                    pointer_ids: vec![],
                    history,
                    changes: view.changes,
                    generation_mode: Some(view.generation_mode),
                };
                record.check_owner(owner)?;
                Ok(record)
            }
        }
    })
}

#[expect(clippy::too_many_arguments, reason = "Named RPC arguments are the existing wire contract")]
pub async fn reply_to_request_history_entry(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    inline: InlineHistoryState<'_>,
    settings: State<'_, Mutex<crate::ai_settings::AiSettingsStore>>,
    project_id: Uuid,
    request_id: Uuid,
    source: crate::request_log::RequestSource,
    prompt: String,
    generation_mode: Option<desegnos_core::GenerationMode>,
) -> Result<crate::inline_edit::InlineEditView, crate::native_error::NativeFailure> {
    use crate::native_error::NativeErrorKind;
    let mut record = get_request_history_entry(
        app.clone(), workspace.clone(), state, inline.clone(), project_id, request_id, source,
    )?;
    let (owner, scope) = NativeErrorKind::Command.run(|| -> NativeResult<_> {
        let ws = workspace.locked();
        let project = ws.project()?;
        if matches!(record.status.as_str(), "working" | "prepared" | "generating" | "applying")
            || !record.history.iter().any(|turn| turn.role == "user") {
            return Err("This request is still running or has no saved prompt to reply to.".into());
        }
        if project.id != project_id {
            return Err("The active project changed.".into());
        }
        let owner = ws.request_owner()?;
        record.check_owner(owner)?;
        if record.owner.is_none() {
            return Err("This older request has no saved alternative. Start a new request on the current canvas.".into());
        }
        let page = record.page_id.map(|id| {
            project.page(id).map_err(|_| "The original page was deleted. Start a new request on a current page.")
        }).transpose()?;
        if page.is_none() && matches!(record.source, crate::request_log::RequestSource::Generation) {
            return Err("This older request has no saved page target. Start a new request on the current canvas.".into());
        }
        if record.size_id.is_some_and(|id| page.and_then(|page| page.size(id)).is_none()) {
            return Err("The original target was deleted. Start a new request on the current canvas.".into());
        }
        // With a saved rectangle on an existing layout, element IDs are
        // context. Removing or replacing them must not make the area unusable.
        if let Some((page, size_id)) = page.zip(record.size_id).filter(|_| record.area_rect.is_some()) {
            crate::inline_edit::keep_area_followup_targets(project, (page.id, size_id), &mut record.element_ids);
        } else {
            if let Some(layout) = record.page_id.zip(record.size_id) {
                crate::inline_edit::remap_followup_targets(project, layout, &mut record.element_ids);
            }
            if record.element_ids.iter().any(|id|
                crate::inline_edit::request_layer_owner(project, record.page_id, record.size_id, *id).is_none())
            {
                return Err("The original target was deleted or moved to a different layout. Start a new request on the current canvas.".into());
            }
        }
        if record.pointer_ids.is_empty() {
            record.pointer_ids = archived_batch_pointer_ids(&record.history);
        }
        if record.pointer_ids.iter().any(|id| {
            project
                .pointers
                .iter()
                .find(|p| p.id == *id)
                .is_none_or(|p| p.is_broken(project))
        }) {
            return Err("The original pointer target was deleted. Start a new request on the current canvas.".into());
        }
        Ok((owner, ws.inline_edit_scope()?))
    })?;
    let pointer_ids = (!record.pointer_ids.is_empty()).then_some(record.pointer_ids);
    let history = (!record.history.is_empty()).then_some(record.history);
    crate::inline_edit::start_inline_edit_with_id(
        app, workspace, settings, inline, project_id, record.page_id, record.size_id,
        record.area_rect, Some(record.element_ids), pointer_ids, prompt, history, None, Some(request_id), Some(scope), Some(owner), generation_mode, None,
    ).await
}

fn archived_batch_pointer_ids(history: &[crate::inline_edit::InlineTurn]) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for turn in history.iter().filter(|t| t.role == "user") {
        let Some(raw) = turn
            .text
            .strip_prefix("Make each of these requests on its specified element.\n")
        else {
            continue;
        };
        let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(raw) else {
            continue;
        };
        for item in items {
            if let Some(id) = item
                .get("pointerId")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
    }
    ids
}

fn history_status(status: JobStatus) -> String {
    serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

pub fn get_past_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    project_id: Uuid,
    job_id: Uuid,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GenerationJobView> {
        let workspace = workspace.locked();
        if workspace.project()?.id != project_id {
            return Err("The active project changed.".into());
        }
        let owner = workspace.request_owner()?;
        state
            .locked()
            .store
            .saved_job(project_id, job_id)?
            .filter(|view| view.owner.is_none_or(|saved_owner| saved_owner == owner))
            .ok_or_else(|| "This saved generation record is not available for this alternative.".into())
    })
}

fn maintain_dossier(
    workspace: &mut Workspace,
    service: &mut GenerationService,
    view: &mut GenerationJobView,
) -> NativeResult<()> {
    let owner = workspace.request_owner()?;
    if view.owner != Some(owner) || !matches!(view.status, JobStatus::Ready | JobStatus::Blocked) {
        return Ok(());
    }
    let Some(candidate) = &view.candidate else {
        return Ok(());
    };
    if view
        .request_requirements()
        .validate_current(workspace.project()?)
        .is_err()
    {
        return Ok(());
    }
    let recommended = workspace
        .project()?
        .compatible_decision_proposals(view.request_requirements(), candidate)
        .map_err(message)?;
    let error = workspace
        .record_generated(view.request_requirements(), candidate, view.attempts.len())
        .err();
    if recommended != view.recommended_decision_indices || error != view.dossier_error {
        let mut record = service.record(workspace.project()?, owner, view.job_id)?;
        let message = record.view.message.clone();
        record.view = view.clone();
        record.view.message = message;
        record.view.recommended_decision_indices = recommended;
        record.view.dossier_error = error;
        let saved = service.store.persist(record)?;
        view.message = saved.message;
        view.recommended_decision_indices = saved.recommended_decision_indices;
        view.dossier_error = saved.dossier_error;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn submit(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    chatgpt: State<'_, ChatgptState>,
    job_id: Uuid,
    retry: bool,
) -> NativeResult<GenerationJobView> {
    let (scope, account_id, retry_licensed_queries) = {
        let workspace = workspace.locked();
        let project = workspace.project()?;
        let scope = GenerationScope::capture(&workspace)?;
        let mut service = state.locked();
        let record = service.record(project, scope.owner, job_id)?;
        let queries = if retry
            && (record.view.status == JobStatus::Blocked
                || record.view.base_revision != project.revision)
        {
            licensed_queries_from_texts(&project.in_scope_request_texts(None))
        } else {
            Vec::new()
        };
        (scope, record.view.chatgpt_account_id, queries)
    };
    let refreshed_licensed = if retry_licensed_queries.is_empty() {
        None
    } else {
        let catalog = desegnos_ai::licensed_images::LicensedImageCatalog::new();
        let cancellation = CancellationToken::new();
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for query in &retry_licensed_queries {
            for candidate in catalog.candidates(query, &cancellation).await {
                if seen.insert(candidate.id) {
                    candidates.push(candidate);
                }
                if candidates.len() == desegnos_core::MAX_LICENSED_IMAGE_CANDIDATES {
                    break;
                }
            }
            if candidates.len() == desegnos_core::MAX_LICENSED_IMAGE_CANDIDATES {
                break;
            }
        }
        (!candidates.is_empty()).then_some(candidates)
    };
    let binding = chatgpt.binding(account_id)?;
    let (original, view, cancellation) = chatgpt.with_binding(binding, || {
        let workspace = workspace.locked();
        let project = scope.check(&workspace)?.clone();
        let settings = app.state::<Mutex<AiSettingsStore>>();
        let ai = settings.locked();
        let mut service = state.locked();
        let (view, cancellation) = service.begin_with_licensed(
            &ai,
            &project,
            scope.owner,
            job_id,
            retry,
            refreshed_licensed.as_deref(),
        )?;
        Ok((project, view, cancellation))
    })?;
    let job_id = view.job_id;
    let request = view.clone();
    crate::host::async_runtime::spawn(async move {
        run_generation_with_recovery(app, scope, original, job_id, request, cancellation).await;
    });
    Ok(view)
}

const MAX_AUTO_RECOVERY_ROUNDS: usize = 2;

fn conflict_explanation_for_recovery(
    response: &ProviderResponse,
    request: &GenerationJobView,
    original: &Project,
) -> Option<String> {
    let mut events = Vec::new();
    let candidate = GenerationCandidate::from_json_for_project(
        &response.text,
        &request.requirements,
        original,
        &mut events,
    )
    .ok()?;
    if candidate.can_apply() {
        return None;
    }
    let explanations: Vec<&str> = candidate
        .requests
        .iter()
        .filter(|outcome| {
            outcome.operations.is_empty() && !outcome.explanation.trim().is_empty()
        })
        .map(|outcome| outcome.explanation.trim())
        .collect();
    if explanations.is_empty() {
        None
    } else {
        Some(explanations.join(" "))
    }
}

fn build_recovery_planner_prompt(
    original: &Project,
    explanation: &str,
    tried_queries: &[String],
    rejected_titles: &[String],
) -> String {
    let mut prompt = String::from("Original user request:\n");
    let instructions = original.generation_search_plan_instructions(None);
    prompt.push_str(if instructions.trim().is_empty() {
        "(see conflict below)"
    } else {
        instructions.trim()
    });
    prompt.push_str("\n\nPrevious attempt could not complete:\n");
    prompt.push_str(explanation.trim());
    if !rejected_titles.is_empty() {
        prompt.push_str("\n\nAlready-tried items that did not fit:\n");
        for title in rejected_titles.iter().take(10) {
            prompt.push_str("- ");
            prompt.push_str(title);
            prompt.push('\n');
        }
    }
    if !tried_queries.is_empty() {
        prompt.push_str("\nQueries already tried (choose a different one):\n");
        for query in tried_queries {
            prompt.push_str("- ");
            prompt.push_str(query);
            prompt.push('\n');
        }
    }
    prompt.push_str(
        "\nCall search_web with one short, specific, different search query that is likely to find a fitting public-domain image or public source so this request can be completed.",
    );
    prompt
}

async fn run_generation_with_recovery(
    app: AppHandle,
    scope: GenerationScope,
    original: Project,
    mut current_job_id: Uuid,
    mut current_request: GenerationJobView,
    mut current_cancel: CancellationToken,
) {
    let mut ordinal = current_request.attempts.len();
    let mut tried_queries: Vec<String> = Vec::new();
    let mut rejected_ids: BTreeSet<Uuid> = BTreeSet::new();
    let mut rejected_titles: Vec<String> = Vec::new();
    let needs_licensed = !licensed_queries_from_texts(&original.in_scope_request_texts(None))
        .is_empty()
        || !current_request.requirements.licensed_images.is_empty();

    for round in 0..=MAX_AUTO_RECOVERY_ROUNDS {
        let result = attempt(&app, &scope, &current_request, ordinal, &current_cancel).await;
        if round == MAX_AUTO_RECOVERY_ROUNDS || current_cancel.is_cancelled()
            || scope.check(&app.state::<Mutex<Workspace>>().locked()).is_err()
        {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        }
        let Ok(ref response) = result else {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        };
        let Some(explanation) =
            conflict_explanation_for_recovery(response, &current_request, &original)
        else {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        };
        for item in &current_request.requirements.licensed_images {
            if rejected_ids.insert(item.id) {
                rejected_titles.push(item.title.clone());
            }
        }
        let recovery_prompt = build_recovery_planner_prompt(
            &original,
            &explanation,
            &tried_queries,
            &rejected_titles,
        );
        let settings_state = app.state::<Mutex<AiSettingsStore>>();
        let plan = generation_plan(&settings_state, &recovery_prompt, false, None).await;
        let Some(GenerationPlan::Search(query)) = plan else {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        };
        if tried_queries
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&query))
            || current_cancel.is_cancelled()
            || scope.check(&app.state::<Mutex<Workspace>>().locked()).is_err()
        {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        }
        tried_queries.push(query.clone());

        let (next_licensed, next_sources) = if needs_licensed {
            let catalog = desegnos_ai::licensed_images::LicensedImageCatalog::new();
            let found = catalog
                .search_terms(std::slice::from_ref(&query), &rejected_ids, &current_cancel)
                .await;
            if found.is_empty() {
                record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
                return;
            }
            (Some(found), None)
        } else {
            let directory = app
                .state::<Mutex<Workspace>>()
                .locked()
                .directory()
                .to_owned();
            if !crate::web_reference::implicit_search_configured(&directory) {
                record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
                return;
            }
            let web_search = app.state::<crate::web_reference::WebSearchState>();
            match implicit_generation_search_sources(web_search.inner(), &directory, &query, false)
                .await
            {
                Ok(Some(sources)) if !sources.is_empty() => (None, Some(sources)),
                _ => {
                    record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
                    return;
                }
            }
        };

        if current_cancel.is_cancelled() {
            record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
            return;
        }

        let next_round = {
            let workspace_state = app.state::<Mutex<Workspace>>();
            let service_state = app.state::<Mutex<GenerationService>>();
            let workspace = workspace_state.locked();
            let ai = settings_state.locked();
            let mut service = service_state.locked();
            let still_same = scope.check_revision(&workspace, original.revision).is_ok();
            if !still_same || !service.store.active.is_registered(current_job_id, ordinal) {
                None
            } else {
                let licensed = next_licensed
                    .as_deref()
                    .unwrap_or(&current_request.requirements.licensed_images);
                let sources = next_sources
                    .as_deref()
                    .unwrap_or(&current_request.requirements.search_sources);
                match service
                    .prepare_requests(
                        &ai,
                        &original,
                        scope.owner,
                        current_request.chatgpt_account_id,
                        GenerationInputs {
                            previous: Some(&current_request),
                            reference_ids: Some(&current_request.requirements.reference_ids),
                            search_sources: sources,
                            licensed_images: licensed,
                            clarification_history: &current_request.requirements.clarification_history,
                            clarification_images: &current_request.requirements.clarification_images,
                            ..Default::default()
                        },
                    )
                    .and_then(|fresh| {
                        service.begin_with_licensed(&ai, &original, scope.owner, fresh.job_id, false, None)
                    }) {
                    Ok((fresh_view, fresh_cancel)) => {
                        service.store.active.remove(current_job_id);
                        if let Some(mut old_record) =
                            service.store.jobs.get(&current_job_id).cloned()
                        {
                            old_record.view.message = "Refining search for a better match…".into();
                            old_record.transition(JobStatus::Discarded);
                            let _ = service.store.persist(old_record);
                        }
                        Some((fresh_view, fresh_cancel))
                    }
                    Err(_) => None,
                }
            }
        };

        match next_round {
            Some((fresh_view, fresh_cancel)) => {
                current_job_id = fresh_view.job_id;
                ordinal = fresh_view.attempts.len();
                current_request = fresh_view;
                current_cancel = fresh_cancel;
                notify_generation(original.id, current_job_id);
            }
            None => {
                record_attempt(&app, &scope, &original, current_job_id, ordinal, result);
                return;
            }
        }
    }
}

async fn attempt(
    app: &AppHandle,
    scope: &GenerationScope,
    request: &GenerationJobView,
    ordinal: usize,
    cancellation: &CancellationToken,
) -> Result<ProviderResponse, ProviderError> {
    let job_id = request.job_id;
    let connection = Connection {
        provider: request.provider,
        authentication: request.authentication,
        settings: request.settings.clone(),
        account_id: request.chatgpt_account_id,
    };
    let access = resolve(
        &app.state::<Mutex<AiSettingsStore>>(),
        &app.state::<ChatgptState>(),
        &connection,
        cancellation,
    )
    .await
    .map_err(AccessFailure::into_provider_error)?;
    let access = &access;
    let schema = &*GENERATION_SCHEMA;
    let requirements = &request.requirements;
    let ask = || {
        let progress_app = app.clone();
        async move {
            if scope.check(&progress_app.state::<Mutex<Workspace>>().locked()).is_err() {
                return Err(ProviderError::new(ErrorKind::Cancelled, SubmissionOutcome::NotSubmitted));
            }
            access.check(requirements, request.generation_mode, schema)?;
            access
                .client
                .generate(
                    desegnos_ai::GenerationRequest {
                        authentication: access.authentication,
                        snapshot: requirements,
                        mode: request.generation_mode,
                        schema,
                        settings: &access.settings,
                        key: &access.key,
                        cancellation,
                    },
                    move |progress| {
                        progress_app
                            .state::<Mutex<GenerationService>>()
                            .locked()
                            .progress(job_id, ordinal, progress);
                    },
                )
                .await
        }
    };
    let mut send = || {
        let response = ask();
        async move { accept_completed_candidate(response.await) }
    };
    let (result, _) = ask_with_one_unreadable_reply_retry(
        &mut send,
        cancellation,
        &request.settings,
        request.estimate_usd,
        |usage| {
            app.state::<Mutex<GenerationService>>()
                .locked()
                .retrying_after_unreadable_reply(job_id, ordinal, usage);
        },
    )
    .await;
    result
}

fn record_attempt(
    app: &AppHandle,
    scope: &GenerationScope,
    original: &Project,
    job_id: Uuid,
    ordinal: usize,
    result: Result<ProviderResponse, ProviderError>,
) {
    let workspace_state = app.state::<Mutex<Workspace>>();
    let service_state = app.state::<Mutex<GenerationService>>();
    let mut workspace = workspace_state.locked();
    let mut service = service_state.locked();
    let still_open = scope.check(&workspace).is_ok();
    if let Err(error) = service.finish(original, job_id, ordinal, result) {
        service.handle_finish_error(job_id, ordinal, &error);
    } else if still_open && let Some(record) = service.store.jobs.get(&job_id) {
        let mut view = record.view.clone();
        if let Err(error) = maintain_dossier(&mut workspace, &mut service, &mut view)
            && let Some(record) = service.store.jobs.get_mut(&job_id)
        {
            record.view.dossier_error = Some(format!(
                "The result is preserved, but its project dossier could not be saved: {error}"
            ));
        }
    }
    drop(workspace);
    drop(service);
    notify_generation(original.id, job_id);
}

pub async fn start_generation(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    chatgpt: State<'_, ChatgptState>,
    job_id: Uuid,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async { submit(app, workspace, state, chatgpt, job_id, false).await })
        .await
}

pub async fn retry_generation(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    chatgpt: State<'_, ChatgptState>,
    job_id: Uuid,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async { submit(app, workspace, state, chatgpt, job_id, true).await })
        .await
}

pub fn cancel_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    job_id: Uuid,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GenerationJobView> {
        let workspace = workspace.locked();
        let mut service = state.locked();
        service.cancel(workspace.project()?, workspace.request_owner()?, job_id)
    })
}

pub fn discard_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    job_id: Uuid,
) -> Result<GenerationJobView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<GenerationJobView> {
        let workspace = workspace.locked();
        let mut service = state.locked();
        let mut record = service.record(workspace.project()?, workspace.request_owner()?, job_id)?;
        if matches!(
            record.view.status,
            JobStatus::Generating | JobStatus::Applying | JobStatus::Applied
        ) {
            return Err(
                "Cancel running generation or finish its application before discarding.".into(),
            );
        }
        record.view.message = "Result discarded.".into();
        record.transition(JobStatus::Discarded);
        service.store.persist(record)
    })
}

pub async fn apply_generation(
    workspace: WorkspaceState<'_>,
    state: GenerationState<'_>,
    settings: SettingsState<'_>,
    chatgpt: State<'_, ChatgptState>,
    job_id: Uuid,
    accepted_decision_indices: Vec<usize>,
) -> Result<WorkspaceView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let (
                scope,
                snapshot,
                candidate,
                image_requests,
                client,
                authentication,
                account_id,
                image_key,
                main_key,
            ) = {
                let workspace = workspace.locked();
                let project = workspace.project()?;
                let scope = GenerationScope::capture(&workspace)?;
                let ai = settings.locked();
                let mut service = state.locked();
                if project.applied_job_ids.contains(&job_id) {
                    if service.store.saved_job(project.id, job_id)?
                        .is_some_and(|view| view.owner == Some(scope.owner))
                    {
                        return Ok(workspace.view());
                    }
                    return Err(INACTIVE_GENERATION.into());
                }
                let record = service.record(project, scope.owner, job_id)?;
                if record.view.status != JobStatus::Ready {
                    return Err(
                        "Only a current candidate with a ready reply can be applied.".into(),
                    );
                }
                let candidate = record
                    .view
                    .candidate
                    .clone()
                    .ok_or("The candidate is unavailable.")?;
                let snapshot = record.view.request_requirements().clone();
                snapshot.validate_current(project).map_err(message)?;
                let images_enabled = snapshot
                    .capabilities
                    .as_ref()
                    .and_then(|capabilities| capabilities.image_generation.as_ref())
                    .is_some_and(|images| !images.sizes.is_empty());
                let image_requests: Vec<(String, String)> = if images_enabled {
                    candidate
                        .images
                        .iter()
                        .map(|image| (image.key.clone(), image.prompt.clone()))
                        .collect()
                } else {
                    vec![]
                };
                let client = if image_requests.is_empty() {
                    None
                } else {
                    Some(ai.client.clone())
                };
                let authentication = record.view.authentication;
                let provider = record.view.provider;
                let account_id = record.view.chatgpt_account_id;
                let needs_image_key = !image_requests.is_empty() && provider.supports_image_api();
                let (image_key, main_key) = if needs_image_key {
                    (
                        Some(ai.image_credentials.key()),
                        (authentication == AuthenticationMethod::ApiKey)
                            .then(|| ai.credentials.key()),
                    )
                } else {
                    (None, None)
                };
                (
                    scope,
                    snapshot,
                    candidate,
                    image_requests,
                    client,
                    authentication,
                    account_id,
                    image_key,
                    main_key,
                )
            };
            let mut image_failures = Vec::new();
            let generated = if image_requests.is_empty() {
                BTreeMap::new()
            } else {
                let key = match (image_key, main_key) {
                    (Some(Ok(key)), _) | (_, Some(Ok(key))) => Ok(key),
                    (Some(Err(error)), _) | (_, Some(Err(error))) => Err(message(error)),
                    (None, None) if authentication == AuthenticationMethod::Chatgpt => {
                        match account_id {
                            Some(account) => chatgpt
                                .manager()?
                                .bearer(account, &CancellationToken::new())
                                .await
                                .map_err(message),
                            None => Err("This ChatGPT request has no bound account.".to_owned()),
                        }
                    }
                    (None, None) => Err("No key is available for picture generation.".to_owned()),
                };
                scope.check(&workspace.locked())?;
                match (client, key) {
                    (Some(Ok(client)), Ok(key)) => {
                        client
                            .generate_requested_images(
                                &image_requests,
                                &key,
                                &CancellationToken::new(),
                            )
                            .await
                    }
                    (client, key) => {
                        let reason = key
                            .err()
                            .or(client.and_then(Result::err))
                            .unwrap_or_default();
                        image_failures.extend(
                            image_requests
                                .iter()
                                .map(|(name, _)| format!("Image {name}: {reason}")),
                        );
                        BTreeMap::new()
                    }
                }
            };
            let generated = generated
                .into_iter()
                .filter_map(|(name, result)| match result {
                    Ok(uri) => Some((name, uri)),
                    Err(error) => {
                        image_failures.push(format!("Image {name}: {error}"));
                        None
                    }
                })
                .collect();
            let mut workspace = workspace.locked();
            let project = scope.check(&workspace)?;
            let mut service = state.locked();
            let record = service.record(project, scope.owner, job_id)?;
            if record.view.status != JobStatus::Ready {
                return Err("Only a current candidate with a ready reply can be applied.".into());
            }
            let changes = workspace
                .apply_generated(
                    &snapshot,
                    &candidate,
                    &accepted_decision_indices,
                    &generated,
                )
                .map_err(message)?;
            let mut record = service.record(workspace.project()?, scope.owner, job_id)?;
            let warnings: Vec<_> = record
                .view
                .validation_events
                .iter()
                .filter(|event| matches!(event.disposition.as_str(), "dropped" | "warning"))
                .map(|event| event.message.as_str())
                .collect();
            record.view.problem_kind = (!warnings.is_empty() || !image_failures.is_empty())
                .then_some(GenerationProblemKind::Partial);
            record.view.message = if warnings.is_empty() {
                "Layers updated.".into()
            } else {
                format!("Layers updated with warnings. {}", warnings.join(" "))
            };
            if !image_failures.is_empty() {
                record
                    .view
                    .message
                    .push_str(&format!(" {}", image_failures.join(" ")));
            }
            record.transition(JobStatus::Applied);
            record.view.accepted_decision_indices = accepted_decision_indices;
            record.view.changes = Some(changes);
            service.store.persist(record)?;
            Ok(workspace.view())
        })
        .await
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_generation.rs"));

#[cfg(test)]
mod unreadable_reply_retry_tests {
    #[test]
    fn page_ids_in_streamed_text_are_found_once_in_order() {
        let a = "11111111-1111-4111-8111-111111111111";
        let b = "22222222-2222-4222-8222-222222222222";
        let text = format!(
            r#"{{"kind":"setPage","pageId":"{a}"}},{{"kind":"insertInBoundary","pageId": "{b}"}},{{"kind":"insertInBoundary","pageId":"{a}"}},{{"kind":"insertInBoundary","pageId":"{b}"}}"#
        );
        assert_eq!(
            super::page_ids_in(&text),
            vec![
                uuid::Uuid::parse_str(b).unwrap(),
                uuid::Uuid::parse_str(a).unwrap()
            ]
        );
        assert!(super::page_ids_in(r#"{"pageId":"1111"#).is_empty());
    }

    use super::*;
    use desegnos_core::{
        Appearance, ElementKind, PendingRequest, Project, Rect, RequestTarget, Viewport,
        apply_generation_output, empty_element,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn usage(count: u64) -> TokenUsage {
        TokenUsage {
            input_tokens: count,
            output_tokens: count,
            total_tokens: count * 2,
        }
    }

    fn response(text: &str, count: u64) -> Result<ProviderResponse, ProviderError> {
        Ok(ProviderResponse {
            text: text.into(),
            response_id: "resp_retry_test".into(),
            usage: Some(usage(count)),
        })
    }

    fn settings() -> ProviderSettings {
        ProviderSettings {
            spending_limit_usd: 2.0,
            pricing: Some(desegnos_ai::ModelPricing {
                model: desegnos_ai::MODEL_ID.into(),
                input_usd_per_million: 1.0,
                output_usd_per_million: 1.0,
                request_usd: 0.0,
                image_usd: 0.0,
            }),
            ..ProviderSettings::default()
        }
    }

    fn project_and_element() -> (Project, Uuid) {
        let mut project = Project::new(
            "Retry".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].sizes[0].id;
        let mut element = empty_element(
            ElementKind::Text,
            Rect {
                x: 10.0,
                y: 10.0,
                width: 120.0,
                height: 40.0,
            },
        );
        element.text = "Before".into();
        let element_id = element.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(element);
        project.requests.push(PendingRequest {
            boundary_retry_order: Vec::new(),
            id: Uuid::new_v4(),
            text: "Change the text.".into(),
            attachments: vec![],
            targets: vec![RequestTarget::Element {
                page,
                size: Some(size),
                id: element_id,
            }],
            area: None,
            requested_at: "2026-01-01T00:00:00Z".into(),
        });
        project.validate().unwrap();
        (project, element_id)
    }

    fn candidate_json(snapshot: &RequirementsSnapshot, element_id: Uuid) -> String {
        serde_json::json!({
            "jobId": snapshot.job_id,
            "requirementsSha256": snapshot.sha256,
            "summary": "Updated the text.",
            "requests": [{
                "requestId": null,
                "elementId": element_id,
                "status": "implemented",
                "explanation": "Updated the text.",
                "operations": [{
                    "kind": "update",
                    "patches": [{"elementId": element_id, "text": "After"}],
                }],
            }],
            "images": [],
            "pointerClassifications": [],
            "decisionProposals": [],
            "criticism": [],
        })
        .to_string()
    }

    fn prepared(
        settings: ProviderSettings,
    ) -> (
        GenerationService,
        AiSettingsStore,
        Project,
        Uuid,
        Uuid,
        std::path::PathBuf,
    ) {
        let directory =
            std::env::temp_dir().join(format!("desegnos-retry-test-{}", Uuid::new_v4()));
        let mut service = GenerationService::from_directory(directory.clone(), Default::default());
        let mut ai =
            AiSettingsStore::from_directory(directory.clone(), Default::default()).unwrap();
        ai.settings = settings;
        let (project, element_id) = project_and_element();
        let view = service
            .prepare_requests(
                &ai,
                &project,
                project.id,
                None,
                GenerationInputs { element_ids: Some(&[element_id]), ..Default::default() },
            )
            .unwrap();
        (service, ai, project, view.job_id, element_id, directory)
    }

    #[test]
    fn jobs_and_clarifications_choose_the_owner_not_the_project_revision() {
        let (mut service, ai, project, main_job, element, directory) = prepared(settings());
        let main = project.id;
        let alternate = Uuid::new_v4();
        assert!(service.latest(&project, alternate).unwrap().is_none());
        assert!(service.record(&project, alternate, main_job).is_err());
        assert!(service.cancel(&project, alternate, main_job).is_err());
        assert!(service.begin_with_licensed(&ai, &project, alternate, main_job, false, None).is_err());

        let clarification = ClarificationSession {
            version: 1,
            project_id: project.id,
            owner: main,
            base_revision: project.revision,
            element_ids: Some(vec![element]),
            reference_ids: Some(Vec::new()),
            allow_image_download: false,
            turns: Vec::new(),
            active_question: Some(ClarificationQuestion {
                id: Uuid::new_v4(),
                text: "Which text?".into(),
                request: "Change the text.".into(),
                choices: Vec::new(),
                request_image: false,
            }),
            images: Vec::new(),
            allow_questions: true,
        };
        service.save_clarification(&clarification).unwrap();
        assert!(service.load_clarification(project.id, alternate).unwrap().is_none());
        assert_eq!(
            service.load_clarification(project.id, main).unwrap().unwrap()
                .active_question.unwrap().id,
            clarification.active_question.unwrap().id
        );

        let alternate_job = service.prepare_requests(
            &ai, &project, alternate, None,
            GenerationInputs { element_ids: Some(&[element]), ..Default::default() },
        ).unwrap().job_id;
        service.evict_closed_project(project.id);
        assert!(!service.store.jobs.contains_key(&main_job));
        assert!(!service.store.jobs.contains_key(&alternate_job));
        assert_eq!(service.latest(&project, alternate).unwrap().unwrap().job_id, alternate_job);
        assert_eq!(service.latest(&project, main).unwrap().unwrap().job_id, main_job);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn json_syntax_failures_are_retryable_but_data_and_validation_failures_are_not() {
        let settings = settings();
        assert!(is_unreadable_json("{\"a\": 1,}"));
        assert!(is_unreadable_json("{\"a\": 1"));
        let data_error = "{\"summary\": 42}";
        let validation_error = "{\"requests\":[{\"elementId\":\"out-of-scope\"}]}";
        for text in [data_error, validation_error] {
            assert!(!is_unreadable_json(text));
            assert!(!should_retry_unreadable_reply(
                &response(text, 100),
                false,
                &settings,
                0.01
            ));
        }
        assert!(!is_unreadable_json("{\"html\":\"<p>one\n<p>two\"}"));
    }

    #[test]
    fn truncated_cancelled_and_over_budget_replies_are_not_retried() {
        let settings = settings();
        let malformed = response("{\"a\": 1", 100).unwrap();
        for kind in [
            ErrorKind::Incomplete,
            ErrorKind::OutputLimit,
            ErrorKind::Truncated,
        ] {
            let truncated = Err(ProviderError::new(kind, SubmissionOutcome::Received));
            assert!(!should_retry_unreadable_reply(
                &truncated, false, &settings, 0.01
            ));
        }
        let cancelled = Err(ProviderError::new(
            ErrorKind::Cancelled,
            SubmissionOutcome::NotSubmitted,
        ));
        assert!(!should_retry_unreadable_reply(
            &cancelled, true, &settings, 0.01
        ));
        assert!(!should_retry_unreadable_reply(
            &Ok(malformed.clone()),
            true,
            &settings,
            0.01
        ));
        let too_small = ProviderSettings {
            spending_limit_usd: 0.01,
            pricing: Some(desegnos_ai::ModelPricing {
                model: desegnos_ai::MODEL_ID.into(),
                input_usd_per_million: 1_000_000.0,
                output_usd_per_million: 1_000_000.0,
                request_usd: 0.0,
                image_usd: 0.0,
            }),
            ..ProviderSettings::default()
        };
        assert!(!should_retry_unreadable_reply(
            &Ok(malformed),
            false,
            &too_small,
            0.01
        ));
    }

    #[tokio::test]
    async fn malformed_reply_is_retried_once_and_the_valid_layers_are_applied() {
        let (mut service, ai, project, job_id, element_id, directory) = prepared(settings());
        let requirements = service
            .store
            .jobs
            .get(&job_id)
            .unwrap()
            .view
            .requirements
            .clone();
        let estimate = service.store.jobs.get(&job_id).unwrap().view.estimate_usd;
        let settings = ai.settings.clone();
        let valid = candidate_json(&requirements, element_id);
        let malformed = valid[..valid.len() - 1].to_string();
        let (_, cancellation) = service.begin(&ai, &project, job_id, false).unwrap();
        let sends = Arc::new(AtomicUsize::new(0));
        let counter = sends.clone();
        let first = malformed.clone();
        let second = valid.clone();
        let (result, retried) = ask_with_one_unreadable_reply_retry(
            || {
                let index = counter.fetch_add(1, Ordering::SeqCst);
                let text = if index == 0 {
                    first.clone()
                } else {
                    second.clone()
                };
                async move { response(&text, if index == 0 { 100 } else { 300 }) }
            },
            &cancellation,
            &settings,
            estimate,
            |_| {
                service.retrying_after_unreadable_reply(job_id, 1, Some(usage(100)));
            },
        )
        .await;
        assert!(retried);
        assert_eq!(sends.load(Ordering::SeqCst), 2);
        let result = result.unwrap();
        assert_eq!(result.usage.unwrap().total_tokens, 800);
        service.finish(&project, job_id, 1, Ok(result)).unwrap();
        let view = &service.store.jobs.get(&job_id).unwrap().view;
        assert!(matches!(view.status, JobStatus::Ready));
        assert_eq!(view.usage.unwrap().total_tokens, 800);
        assert!(view.validation_events.iter().any(|event| {
            event.kind == desegnos_core::ValidationEventKind::UnreadableReply
                && event.disposition == "retried"
        }));
        let applied = apply_generation_output(
            &project,
            view.request_requirements(),
            view.candidate.as_ref().unwrap(),
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(applied.pages[0].sizes[0].elements()[0].text, "After");
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn both_malformed_replies_fail_after_exactly_two_sends() {
        let (mut service, ai, project, job_id, element_id, directory) = prepared(settings());
        let requirements = service
            .store
            .jobs
            .get(&job_id)
            .unwrap()
            .view
            .requirements
            .clone();
        let estimate = service.store.jobs.get(&job_id).unwrap().view.estimate_usd;
        let settings = ai.settings.clone();
        let valid = candidate_json(&requirements, element_id);
        let malformed = valid[..valid.len() - 1].to_string();
        let (_, cancellation) = service.begin(&ai, &project, job_id, false).unwrap();
        let sends = Arc::new(AtomicUsize::new(0));
        let counter = sends.clone();
        let (result, retried) = ask_with_one_unreadable_reply_retry(
            || {
                counter.fetch_add(1, Ordering::SeqCst);
                let text = malformed.clone();
                async move { response(&text, 100) }
            },
            &cancellation,
            &settings,
            estimate,
            |_| {
                service.retrying_after_unreadable_reply(job_id, 1, Some(usage(100)));
            },
        )
        .await;
        assert!(retried);
        assert_eq!(sends.load(Ordering::SeqCst), 2);
        service.finish(&project, job_id, 1, result).unwrap();
        let view = &service.store.jobs.get(&job_id).unwrap().view;
        assert!(matches!(view.status, JobStatus::Blocked));
        assert!(view.message.starts_with("Desegnos rejected the candidate:"));
        assert_eq!(view.usage.unwrap().total_tokens, 400);
        assert!(view.validation_events.iter().any(|event| {
            event.kind == desegnos_core::ValidationEventKind::UnreadableReply
                && event.disposition == "retried"
        }));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn clarification_turns_are_bounded_local_history_and_never_expand_scope() {
        let turns = vec![ClarificationTurn {
            request: "Design a landing page.".into(),
            question: "What mood should it have?".into(),
            answer: "Calm and editorial.".into(),
        }];
        let history = clarification_history_section(&turns);
        assert!(history.starts_with(desegnos_core::CLARIFICATION_HISTORY_HEADING));
        assert!(history.contains("Calm and editorial."));
        assert!(history.ends_with("```\n"));
        assert!(!history.contains("scope: expanded"));

        let directory = std::env::temp_dir()
            .join(format!("desegnos-clarification-test-{}", Uuid::new_v4()));
        let service = GenerationService::from_directory(directory.clone(), Default::default());
        let project_id = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let session = ClarificationSession {
            version: 1,
            project_id,
            owner,
            base_revision: 7,
            element_ids: Some(vec![Uuid::new_v4()]),
            reference_ids: None,
            allow_image_download: false,
            turns: turns.clone(),
            active_question: Some(ClarificationQuestion {
                id: Uuid::new_v4(),
                text: turns[0].question.clone(),
                request: turns[0].request.clone(),
                choices: vec!["Calm".into(), "Bold".into(), "Editorial".into()],
                request_image: true,
            }),
            images: vec![],
            allow_questions: false,
        };
        service.save_clarification(&session).unwrap();
        let loaded = service.load_clarification(project_id, owner).unwrap().unwrap();
        assert_eq!(loaded.base_revision, 7);
        assert_eq!(loaded.turns.len(), 1);
        let active = loaded.active_question.unwrap();
        assert_eq!(active.text, turns[0].question);
        assert_eq!(active.choices, ["Calm", "Bold", "Editorial"]);
        assert!(active.request_image);
        assert!(!loaded.allow_questions);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn skipping_never_allows_another_question() {
        assert!(!clarification_allow_question(true, 0, MAX_CLARIFICATIONS));
        assert!(!clarification_allow_question(true, 1, MAX_CLARIFICATIONS));
        assert!(clarification_allow_question(false, 0, MAX_CLARIFICATIONS));
        assert!(clarification_allow_question(false, 1, MAX_CLARIFICATIONS));
        assert!(!clarification_allow_question(false, 2, MAX_CLARIFICATIONS));
    }

    #[test]
    fn one_reference_picture_becomes_a_bounded_request_preview() {
        use desegnos_core::{AttachmentKind, RequestAttachment};
        let attachment = RequestAttachment {
            id: "picture1".into(),
            name: "reference.png".into(),
            kind: AttachmentKind::Image,
            data_uri: Some(std::sync::Arc::from("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")),
            text: None,
            url: None,
        };
        let image = RequestImage::from_attachment(&attachment).unwrap().unwrap();
        assert_eq!(image.attachment_id, "picture1");
        assert!(image.data_uri.len() <= desegnos_core::limits::AI_PREVIEW_BYTES);
        assert!(image.validate().is_ok());
        let gif = RequestAttachment {
            kind: AttachmentKind::Image,
            data_uri: Some(std::sync::Arc::from("data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==")),
            ..attachment
        };
        assert!(RequestImage::from_attachment(&gif).unwrap().is_none());
    }

    #[tokio::test]
    async fn a_budget_without_room_for_a_second_request_sends_once() {
        let settings = ProviderSettings {
            spending_limit_usd: 0.01,
            pricing: Some(desegnos_ai::ModelPricing {
                model: desegnos_ai::MODEL_ID.into(),
                input_usd_per_million: 1_000_000.0,
                output_usd_per_million: 1_000_000.0,
                request_usd: 0.0,
                image_usd: 0.0,
            }),
            ..ProviderSettings::default()
        };
        let sends = Arc::new(AtomicUsize::new(0));
        let counter = sends.clone();
        let (result, retried) = ask_with_one_unreadable_reply_retry(
            || {
                counter.fetch_add(1, Ordering::SeqCst);
                async move { response("{\"a\": 1", 100) }
            },
            &CancellationToken::new(),
            &settings,
            0.01,
            |_| panic!("must not retry past the spending limit"),
        )
        .await;
        assert!(!retried);
        assert_eq!(sends.load(Ordering::SeqCst), 1);
        assert!(result.is_ok());
    }
    #[test]
    fn screenshot_cc0_background_request_reaches_the_licensed_catalogue_without_search_wording() {
        let texts = vec![
            "Replace the existing background with a CC0-licensed black-and-white low-noise photograph."
                .to_owned(),
        ];
        assert_eq!(
            licensed_queries_from_texts(&texts),
            vec![
                "a CC0-licensed black-and-white low-noise photograph"
                    .to_owned()
            ]
        );
    }

    #[test]
    fn ordinary_local_edit_has_no_licensed_or_general_search_query() {
        let texts = vec![
            "Replace the background with a soft grey gradient.".to_owned(),
            "Fill this box with a headline.".to_owned(),
        ];
        assert!(licensed_queries_from_texts(&texts).is_empty());
        assert_eq!(
            desegnos_core::explicit_online_search_query(&texts[0]),
            None
        );
        assert_eq!(
            desegnos_core::explicit_online_search_query(&texts[1]),
            None
        );
    }

    #[test]
    fn configured_provider_results_failures_and_image_approval_are_not_silently_empty() {
        use crate::web_reference::GenerationSearch;
        let source = desegnos_core::WebSearchSource {
            title: "Public page".into(),
            url: "https://example.com/page".into(),
            snippet: "Public facts".into(),
        };
        let sources = generation_search_sources_result(Ok(GenerationSearch::Sources(vec![
            source.clone(),
        ])))
        .unwrap()
        .unwrap();
        assert_eq!(sources, vec![source]);
        assert_eq!(
            generation_search_sources_result(Err("The configured search provider failed.".into())),
            Err("The configured search provider failed.".into())
        );
        assert_eq!(
            generation_search_sources_result(Ok(GenerationSearch::NeedsImage)),
            Ok(None)
        );
    }

}
