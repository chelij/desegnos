use super::{GenerationHistory, GenerationJobSummary, GenerationJobView, JobRecord, JobStatus};
use crate::{
    ai_job::{ActiveJobs, SwitchGuard},
    native_files::{
        self, NativeResult, message, private_directory, read_bytes, regular_directory, regular_file,
    },
};
use desegnos_core::digest;
use desegnos_storage::write_text;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
pub(super) const MAX_JOB_BYTES: u64 = 768 * 1024 * 1024;
const MAX_CACHED_JOBS: usize = 16;

const RECORD: &str = "generation record";

pub(super) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path, limit: u64) -> NativeResult<T> {
    native_files::read_json(path, limit, RECORD)
}

pub(super) fn write_json(path: &Path, value: &impl Serialize) -> NativeResult<()> {
    native_files::write_json(path, value, MAX_JOB_BYTES, RECORD)
}

const MAX_SIDECAR_BYTES: u64 = desegnos_core::limits::MAX_REQUIREMENTS_BYTES as u64;
const REQUIREMENTS_TOO_LARGE: &str =
    "The frozen requirements file exceeds its limit. The original was preserved.";
const REQUIREMENTS_CHANGED: &str =
    "The frozen requirements file changed on disk. The existing record was preserved.";
const CONTEXT_CHANGED: &str =
    "The saved follow-up context changed. The original was preserved.";

fn unchanged_sidecar(path: &Path, text: &str, too_large: &str, changed: &str) -> NativeResult<()> {
    if !path.exists() {
        return write_text(path, text).map_err(message);
    }
    regular_file(path, RECORD)?;
    if fs::metadata(path).map_err(message)?.len() > MAX_SIDECAR_BYTES {
        return Err(too_large.into());
    }
    if read_bytes(path, MAX_SIDECAR_BYTES, RECORD).map_err(message)? != text.as_bytes() {
        return Err(changed.into());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestHistoryIndex {
    format: u8,
    entries: History,
}

type History = Vec<desegnos_core::EarlierRequest>;

fn write_history_index(path: &Path, mut entries: History) -> NativeResult<History> {
    desegnos_core::compact_request_history(&mut entries);
    let index = RequestHistoryIndex {
        format: desegnos_core::CURRENT_REQUIREMENTS_FORMAT,
        entries,
    };
    write_json(path, &index)?;
    Ok(index.entries)
}

const SUMMARY_VERSION: u32 = 1;
const MAX_SUMMARY_BYTES: u64 = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JobSummaryRecord {
    version: u32,
    format: u8,
    project_id: Uuid,
    job_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<Uuid>,
    created_at: Option<String>,
    status: String,
    usage: Option<desegnos_ai::TokenUsage>,
    first_request: String,
    summary: String,
}

impl JobSummaryRecord {
    fn into_summary(self) -> GenerationJobSummary {
        GenerationJobSummary {
            job_id: self.job_id,
            created_at: self.created_at,
            status: self.status,
            source: crate::request_log::RequestSource::Generation,
            usage: self.usage,
            first_request: self.first_request,
            summary: self.summary,
            scope_kind: "project".into(),
            page_id: None,
            size_id: None,
            element_ids: Vec::new(),
        }
    }
}

fn job_summary_record(view: &GenerationJobView, directory: &Path) -> JobSummaryRecord {
    let first_request = view
        .requirements
        .layer_requests
        .first()
        .map(|r| r.request.clone())
        .or_else(|| {
            crate::request_log::frozen_requests(&view.requirements.markdown)
                .into_iter()
                .next()
                .map(|r| r.text)
        })
        .unwrap_or_else(|| view.requirements.first_request_text());
    let created_at = view
        .created_at
        .clone()
        .or_else(|| {
            view.attempts
                .first()
                .map(|attempt| attempt.started_at.clone())
        })
        .or_else(|| {
            fs::metadata(directory.join("job.json"))
                .ok()?
                .modified()
                .ok()
                .and_then(|time| OffsetDateTime::from(time).format(&Rfc3339).ok())
        });
    JobSummaryRecord {
        version: SUMMARY_VERSION,
        format: desegnos_core::CURRENT_REQUIREMENTS_FORMAT,
        project_id: view.project_id,
        job_id: view.job_id,
        owner: view.owner,
        created_at,
        status: super::history_status(view.status),
        usage: view.usage,
        first_request: first_request.chars().take(160).collect(),
        summary: view
            .candidate
            .as_ref()
            .map_or(view.message.as_str(), |candidate| candidate.summary.as_str())
            .chars()
            .take(300)
            .collect(),
    }
}

fn write_summary_record(directory: &Path, summary: &JobSummaryRecord) -> NativeResult<()> {
    native_files::write_json(
        &directory.join("summary.json"),
        summary,
        MAX_SUMMARY_BYTES,
        RECORD,
    )
}

fn read_summary_record(
    directory: &Path,
    project_id: Uuid,
    job_id: Uuid,
) -> Option<JobSummaryRecord> {
    let path = directory.join("summary.json");
    if !path.exists() {
        return None;
    }
    let summary: JobSummaryRecord = read_json(&path, MAX_SUMMARY_BYTES).ok()?;
    if summary.version != SUMMARY_VERSION
        || summary.format != desegnos_core::CURRENT_REQUIREMENTS_FORMAT
        || summary.project_id != project_id
        || summary.job_id != job_id
    {
        return None;
    }
    Some(summary)
}

fn valid_job_record(record: &JobRecord, project_id: Uuid, job_id: Uuid) -> bool {
    let view = &record.view;
    record.version == 1
        && view.requirements.validate_format().is_ok()
        && view.project_id == project_id
        && view.job_id == job_id
        && view.requirements.project_id == project_id
        && view.requirements.job_id == job_id
        && view.requirements.markdown.len() <= desegnos_core::limits::MAX_REQUIREMENTS_BYTES
        && view.requirements.sha256 == digest(view.requirements.markdown.as_bytes())
}

pub(super) fn read_job_record(directory: &Path) -> NativeResult<Option<JobRecord>> {
    let path = directory.join("job.json");
    if !path.exists() {
        return Ok(None);
    }
    let bytes = read_bytes(&path, MAX_JOB_BYTES, RECORD)?;
    let heading = desegnos_core::current_requirements_heading();
    match serde_json::from_slice::<JobRecord>(&bytes) {
        Ok(record) => {
            if !record.view.requirements.markdown.starts_with(&heading) {
                return Ok(None);
            }
            Ok(Some(record))
        }
        Err(_) => {
            let is_current_format = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|value| {
                    value
                        .get("view")?
                        .get("requirements")?
                        .get("markdown")?
                        .as_str()
                        .map(|markdown| markdown.starts_with(&heading))
                })
                .unwrap_or(false);
            if is_current_format {
                Err(
                    "A generation record is damaged. The original was preserved; it was not submitted or applied."
                        .into(),
                )
            } else {
                Ok(None)
            }
        }
    }
}

pub(super) struct GenerationJobStore {
    pub(super) directory: PathBuf,
    pub(super) jobs: BTreeMap<Uuid, JobRecord>,
    pub(super) unsaved_jobs: BTreeSet<Uuid>,
    pub(super) active: ActiveJobs,
}

impl GenerationJobStore {
    pub(super) fn new(directory: PathBuf, switch_guard: SwitchGuard) -> Self {
        Self {
            directory,
            jobs: BTreeMap::new(),
            unsaved_jobs: BTreeSet::new(),
            active: ActiveJobs::new(switch_guard),
        }
    }
    pub(super) fn job_directory(&self, project_id: Uuid, job_id: Uuid) -> PathBuf {
        self.directory
            .join(project_id.to_string())
            .join(job_id.to_string())
    }

    pub(super) fn persist(&mut self, record: JobRecord) -> NativeResult<GenerationJobView> {
        let directory = self.job_directory(record.view.project_id, record.view.job_id);
        private_directory(&directory, RECORD)?;
        let primary = record
            .view
            .batches
            .first()
            .map_or(&record.view.requirements, |batch| &batch.requirements);
        unchanged_sidecar(
            &directory.join("REQUIREMENTS.md"),
            &primary.markdown,
            REQUIREMENTS_TOO_LARGE,
            REQUIREMENTS_CHANGED,
        )?;
        if let Some(context) = &record.view.context {
            if context.markdown.len() > desegnos_core::limits::MAX_REQUIREMENTS_BYTES
                || context.sha256 != digest(context.markdown.as_bytes())
                || context.job_id != record.view.job_id
                || !context
                    .markdown
                    .starts_with(&record.view.requirements.markdown)
            {
                return Err("The follow-up context is invalid.".into());
            }
            unchanged_sidecar(
                &directory.join("CONTEXT.md"),
                &context.markdown,
                CONTEXT_CHANGED,
                CONTEXT_CHANGED,
            )?;
        }
        if let Some(reply) = &record.view.raw_reply {
            if reply.len() > 64 * 1024 {
                return Err("The failed reply exceeds its diagnostic limit.".into());
            }
            write_text(&directory.join("REPLY.txt"), reply).map_err(message)?;
        }
        write_json(&directory.join("job.json"), &record)?;
        let summary = job_summary_record(&record.view, &directory);
        write_summary_record(&directory, &summary)?;
        if let Some(owner) = record.view.owner
            && self.history_path(record.view.project_id, owner).exists()
        {
            let mut entries = self.saved_history(record.view.project_id, owner)?;
            entries.retain(|r| {
                r.project_id == record.view.project_id && r.job_id != record.view.job_id
            });
            entries.extend(self.history_entries(&record.view));
            write_history_index(&self.history_path(record.view.project_id, owner), entries)?;
        }
        let view = record.view.clone();
        self.unsaved_jobs.remove(&view.job_id);
        self.jobs.insert(view.job_id, record);
        self.trim_cache(view.job_id);
        Ok(view)
    }

    pub(super) fn saved_job(
        &self,
        project_id: Uuid,
        job_id: Uuid,
    ) -> NativeResult<Option<GenerationJobView>> {
        let record = if let Some(record) = self.jobs.get(&job_id) {
            Some(record.clone())
        } else {
            read_job_record(&self.job_directory(project_id, job_id))?
        };
        let Some(record) = record else {
            return Ok(None);
        };
        if !valid_job_record(&record, project_id, job_id) {
            return Err("The saved generation record is invalid.".into());
        }
        Ok(Some(record.view))
    }

    fn history_path(&self, project_id: Uuid, owner: Uuid) -> PathBuf {
        self.directory
            .join(project_id.to_string())
            .join(format!("request-history-{owner}.json"))
    }

    fn saved_history(
        &self,
        project_id: Uuid,
        owner: Uuid,
    ) -> NativeResult<Vec<desegnos_core::EarlierRequest>> {
        let path = self.history_path(project_id, owner);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let bytes = read_bytes(&path, MAX_JOB_BYTES, RECORD)?;
        let Ok(index) = serde_json::from_slice::<RequestHistoryIndex>(&bytes) else {
            return Ok(Vec::new());
        };
        if index.format != desegnos_core::CURRENT_REQUIREMENTS_FORMAT {
            return Ok(Vec::new());
        }
        Ok(index.entries)
    }

    pub(super) fn history_entries(
        &self,
        view: &GenerationJobView,
    ) -> Vec<desegnos_core::EarlierRequest> {
        let created = view
            .created_at
            .as_deref()
            .or_else(|| view.attempts.first().map(|a| a.started_at.as_str()))
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .map(|t| t.unix_timestamp())
            .or_else(|| {
                fs::metadata(
                    self.job_directory(view.project_id, view.job_id)
                        .join("job.json"),
                )
                .ok()?
                .modified()
                .ok()
                .map(|t| OffsetDateTime::from(t).unix_timestamp())
            })
            .unwrap_or(0);
        let outcome = match view.status {
            JobStatus::Applied => desegnos_core::RequestHistoryOutcome::Applied,
            JobStatus::Discarded
                if view.failure_kind.is_some() || view.provider_error.is_some() =>
            {
                desegnos_core::RequestHistoryOutcome::Failed
            }
            JobStatus::Discarded => desegnos_core::RequestHistoryOutcome::RejectedByUser,
            JobStatus::Failed | JobStatus::Unknown | JobStatus::Cancelled => {
                desegnos_core::RequestHistoryOutcome::Failed
            }
            _ => desegnos_core::RequestHistoryOutcome::Drafted,
        };
        let mut entries = desegnos_core::earlier_requests(
            view.request_requirements(),
            created,
            outcome,
            view.candidate
                .as_ref()
                .map(|c| c.summary.as_str())
                .or_else(|| view.first_exchange.as_ref().map(|e| e.summary.as_str()))
                .filter(|summary| !summary.trim().is_empty())
                .unwrap_or("No AI summary recorded."),
            view.candidate
                .as_ref()
                .map_or(&[], |c| c.requests.as_slice()),
        );
        for entry in &mut entries {
            if view.candidate.as_ref().map_or(
                matches!(view.status, JobStatus::Blocked | JobStatus::Discarded)
                    && view.failure_kind.is_none(),
                |c| {
                    c.requests.iter().any(|r| {
                        r.element_id == Some(entry.element_id)
                            && r.status == desegnos_core::RequestStatus::Conflict
                    })
                },
            ) && let Some(event) = view
                .validation_events
                .iter()
                .rev()
                .find(|e| e.disposition == "conflicted" && e.element_id == Some(entry.element_id))
                .or_else(|| {
                    view.validation_events
                        .iter()
                        .rev()
                        .find(|e| e.disposition == "conflicted" && e.element_id.is_none())
                })
            {
                desegnos_core::record_validation_rejection(
                    entry,
                    match event.kind {
                        desegnos_core::ValidationEventKind::Element => {
                            desegnos_core::RejectionKind::OutsideFrame
                        }
                        desegnos_core::ValidationEventKind::Pointer => {
                            desegnos_core::RejectionKind::Pointer
                        }
                        desegnos_core::ValidationEventKind::Image => {
                            desegnos_core::RejectionKind::Image
                        }
                        _ => desegnos_core::RejectionKind::Other,
                    },
                    &event.message,
                );
            }
        }
        entries
    }

    pub(super) fn past_jobs(&self, project_id: Uuid, owner: Uuid) -> NativeResult<GenerationHistory> {
        let directory = self.directory.join(project_id.to_string());
        if !directory.exists() {
            return Ok(GenerationHistory {
                jobs: vec![],
                skipped: 0,
                truncated: false,
            });
        }
        regular_directory(&directory, RECORD)?;
        let mut jobs = Vec::new();
        let mut skipped = 0;
        let mut count = 0;
        for entry in fs::read_dir(&directory).map_err(message)? {
            let entry = entry.map_err(message)?;
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| Uuid::parse_str(name).ok())
            else {
                continue;
            };
            count += 1;
            if count > 4096 {
                break;
            }
            let job_dir = entry.path();
            let summary = if let Some(record) = self.jobs.get(&id) {
                if valid_job_record(record, project_id, id) {
                    Some(job_summary_record(&record.view, &job_dir))
                } else {
                    None
                }
            } else if let Some(summary) = read_summary_record(&job_dir, project_id, id) {
                Some(summary)
            } else {
                match self.saved_job(project_id, id) {
                    Ok(Some(view)) => {
                        let summary = job_summary_record(&view, &job_dir);
                        let _ = write_summary_record(&job_dir, &summary);
                        Some(summary)
                    }
                    Ok(None) | Err(_) => None,
                }
            };
            match summary {
                Some(summary) if summary.owner.is_none_or(|saved_owner| saved_owner == owner) => {
                    jobs.push(summary.into_summary());
                }
                Some(_) => {}
                None => skipped += 1,
            }
        }
        let truncated = count > 4096;
        Ok(GenerationHistory {
            jobs,
            skipped,
            truncated,
        })
    }

    pub(super) fn persist_retaining(
        &mut self,
        record: JobRecord,
    ) -> NativeResult<GenerationJobView> {
        match self.persist(record.clone()) {
            Ok(view) => Ok(view),
            Err(error) => {
                self.unsaved_jobs.insert(record.view.job_id);
                self.jobs.insert(record.view.job_id, record);
                Err(error)
            }
        }
    }

    pub(super) fn trim_cache(&mut self, protected_job_id: Uuid) {
        while self.jobs.len() > MAX_CACHED_JOBS {
            let expired = self
                .jobs
                .keys()
                .find(|id| {
                    **id != protected_job_id
                        && !self.active.contains(**id)
                        && !self.unsaved_jobs.contains(id)
                })
                .copied();
            let Some(expired) = expired else {
                break;
            };
            self.jobs.remove(&expired);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job(
        project_id: Uuid,
        job_id: Uuid,
        owner: Uuid,
        request: &str,
        message: &str,
    ) -> JobRecord {
        let markdown = format!("{}\n\nRequest: {request}\n", desegnos_core::current_requirements_heading());
        let sha256 = digest(markdown.as_bytes());
        JobRecord {
            version: 1,
            error: None,
            partial_text: String::new(),
            view: GenerationJobView {
                problem_kind: None,
                job_id,
                project_id,
                owner: Some(owner),
                base_revision: 1,
                requirements: desegnos_core::RequirementsSnapshot {
                    job_id,
                    project_id,
                    base_revision: 1,
                    markdown,
                    sha256,
                    request_count: 1,
                    page_count: 1,
                    dependencies: BTreeMap::new(),
                    dossier_context: None,
                    request_history: String::new(),
                    clarification_history: String::new(),
                    search_sources: Vec::new(),
                    licensed_images: Vec::new(),
                    capabilities: None,
                    reference_ids: Vec::new(),
                    images: Vec::new(),
                    clarification_images: Vec::new(),
                    layer_requests: vec![desegnos_core::FrozenLayerRequest {
                        page_id: Uuid::new_v4(),
                        element_id: Uuid::new_v4(),
                        rect: desegnos_core::Rect {
                            x: 0.0,
                            y: 0.0,
                            width: 100.0,
                            height: 40.0,
                        },
                        request: request.into(),
                    }],
                },
                batches: Vec::new(),
                merged_requirements: None,
                source_fingerprints: BTreeMap::new(),
                applied_source_fingerprints: BTreeMap::new(),
                context: None,
                draft_feedback: Vec::new(),
                earlier_contexts: Vec::new(),
                raw_reply: None,
                validation_events: Vec::new(),
                validation_counts_recorded: false,
                repair_rounds: 0,
                first_exchange: None,
                repair_area_count: 0,
                created_at: Some("2026-12-15T10:00:00Z".into()),
                areas: Vec::new(),
                generation_mode: desegnos_core::GenerationMode::Element,
                provider: desegnos_ai::ProviderId::Openai,
                settings: desegnos_ai::ProviderSettings::default(),
                authentication: desegnos_ai::AuthenticationMethod::ApiKey,
                chatgpt_account_id: None,
                failure_kind: None,
                provider_error: None,
                provider_retry: None,
                status: JobStatus::Applied,
                estimate_usd: 0.01,
                received_bytes: 0,
                pages_started: Vec::new(),
                message: message.into(),
                candidate: None,
                usage: Some(desegnos_ai::TokenUsage {
                    input_tokens: 120,
                    output_tokens: 45,
                    total_tokens: 165,
                }),
                attempts: Vec::new(),
                accepted_decision_indices: Vec::new(),
                recommended_decision_indices: Vec::new(),
                dossier_error: None,
                changes: None,
            },
        }
    }

    #[test]
    fn summary_index_is_written_read_without_job_json_and_backfilled() {
        let directory = std::env::temp_dir().join(format!("desegnos-summary-test-{}", Uuid::new_v4()));
        let project_id = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let job_a = Uuid::new_v4();
        let job_b = Uuid::new_v4();

        let mut store = GenerationJobStore::new(directory.clone(), Default::default());
        store
            .persist(sample_job(project_id, job_a, owner, "Make hero bold", "Applied hero update."))
            .unwrap();
        let job_a_dir = store.job_directory(project_id, job_a);
        assert!(job_a_dir.join("summary.json").exists());

        // Overwrite job.json with invalid JSON so past_jobs must rely strictly on summary.json.
        fs::write(job_a_dir.join("job.json"), b"{corrupted").unwrap();

        let cold_store = GenerationJobStore::new(directory.clone(), Default::default());
        let history = cold_store.past_jobs(project_id, owner).unwrap();
        assert_eq!(history.skipped, 0);
        assert_eq!(history.jobs.len(), 1);
        assert_eq!(history.jobs[0].job_id, job_a);
        assert_eq!(history.jobs[0].status, "applied");
        assert_eq!(history.jobs[0].first_request, "Make hero bold");
        assert_eq!(history.jobs[0].summary, "Applied hero update.");
        assert_eq!(history.jobs[0].created_at.as_deref(), Some("2026-12-15T10:00:00Z"));
        assert_eq!(history.jobs[0].usage.map(|u| u.total_tokens), Some(165));

        // Persist a second job and remove summary.json to simulate a legacy job directory.
        store
            .persist(sample_job(project_id, job_b, owner, "Add footer links", "Footer updated."))
            .unwrap();
        let job_b_dir = store.job_directory(project_id, job_b);
        fs::remove_file(job_b_dir.join("summary.json")).unwrap();
        assert!(!job_b_dir.join("summary.json").exists());

        let backfill_store = GenerationJobStore::new(directory.clone(), Default::default());
        let history = backfill_store.past_jobs(project_id, owner).unwrap();
        assert_eq!(history.skipped, 0);
        assert_eq!(history.jobs.len(), 2);
        assert!(job_b_dir.join("summary.json").exists());

        // Confirm the lazily backfilled summary.json now serves past_jobs without touching job.json.
        fs::write(job_b_dir.join("job.json"), b"{corrupted").unwrap();
        let verify_store = GenerationJobStore::new(directory.clone(), Default::default());
        let history = verify_store.past_jobs(project_id, owner).unwrap();
        assert_eq!(history.skipped, 0);
        assert_eq!(history.jobs.len(), 2);
        let summary_b = history.jobs.iter().find(|job| job.job_id == job_b).unwrap();
        assert_eq!(summary_b.first_request, "Add footer links");
        assert_eq!(summary_b.summary, "Footer updated.");

        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn read_job_record_handles_current_legacy_and_damaged_files() {
        let directory = std::env::temp_dir().join(format!("desegnos-read-job-test-{}", Uuid::new_v4()));
        let project_id = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let job_id = Uuid::new_v4();

        let mut store = GenerationJobStore::new(directory.clone(), Default::default());
        store
            .persist(sample_job(project_id, job_id, owner, "Check read", "Done."))
            .unwrap();
        let job_dir = store.job_directory(project_id, job_id);

        let loaded = read_job_record(&job_dir).unwrap().unwrap();
        assert_eq!(loaded.view.job_id, job_id);

        let legacy_dir = directory.join("legacy");
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(
            legacy_dir.join("job.json"),
            r##"{"version":1,"view":{"requirements":{"markdown":"# Desegnos Generation Requirements (format 1)"},"legacyField":true}}"##,
        )
        .unwrap();
        assert!(read_job_record(&legacy_dir).unwrap().is_none());

        let damaged_dir = directory.join("damaged");
        fs::create_dir_all(&damaged_dir).unwrap();
        let damaged = serde_json::json!({
            "version": 1,
            "view": {
                "requirements": {
                    "markdown": desegnos_core::current_requirements_heading(),
                }
            }
        });
        fs::write(damaged_dir.join("job.json"), damaged.to_string()).unwrap();
        let err = read_job_record(&damaged_dir).err().unwrap();
        assert!(err.contains("damaged"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&directory);
    }
}
