use crate::{
    host::{AppHandle, Manager, State},
    native_files::{LockExt, NativeResult},
    workspace::WorkspaceState,
};
use desegnos_ai::TokenUsage;
use serde::Serialize;
use std::sync::Mutex;
use uuid::Uuid;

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

type InlineHistoryState<'a> = State<'a, Mutex<crate::inline_edit::InlineEditState>>;

pub fn list_generations(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    inline: InlineHistoryState<'_>,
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
        let mut history = GenerationHistory {
            jobs: Vec::new(),
            skipped: 0,
            truncated: false,
        };
        let data = app.state::<crate::data_location::DataDirectory>();
        let live = {
            let guard = inline.locked();
            guard.sweep_orphaned_variation_previews(data.path(), project_id);
            guard.history_record(project_id, owner)
        };
        let active = live
            .as_ref()
            .filter(|entry| entry.owner == Some(owner))
            .map(|entry| entry.request_id);
        let mut push = |mut record: crate::request_log::RequestDetail| {
            if record.owner.is_some_and(|record_owner| record_owner != owner) {
                return;
            }
            if record.reconcile(active) {
                let _ = crate::request_log::save(data.path(), &record);
            }
            let first_request = record
                .history
                .iter()
                .rev()
                .find(|turn| turn.role == "user")
                .map_or_else(String::new, |turn| turn.text.chars().take(160).collect());
            let scope_kind = record.scope_kind().to_owned();
            let page_id = record.page_id;
            let size_id = record.size_id;
            let element_ids = record.element_ids.clone();
            history
                .jobs
                .retain(|existing| existing.job_id != record.request_id);
            history.jobs.push(GenerationJobSummary {
                job_id: record.request_id,
                created_at: record.created_at,
                status: record.status,
                source: record.source,
                usage: None,
                first_request,
                summary: record
                    .error
                    .or(record.summary)
                    .unwrap_or_default()
                    .chars()
                    .take(300)
                    .collect(),
                scope_kind,
                page_id,
                size_id,
                element_ids,
            });
        };
        let missing = crate::request_log::for_each(data.path(), project_id, |record| {
            if Some(record.request_id) != active {
                push(record);
            }
        })?;
        if let Some(record) = live {
            push(record);
        }
        history.skipped += missing;
        history.jobs.sort_unstable_by_key(|entry| {
            let time = entry.created_at.as_deref().and_then(|date| {
                time::OffsetDateTime::parse(date, &time::format_description::well_known::Rfc3339)
                    .ok()
            });
            std::cmp::Reverse((time, entry.job_id))
        });
        Ok(history)
    })
}

pub fn get_request_history_entry(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    inline: InlineHistoryState<'_>,
    project_id: Uuid,
    request_id: Uuid,
    source: crate::request_log::RequestSource,
) -> Result<crate::request_log::RequestDetail, crate::native_error::NativeFailure> {
    use crate::request_log::{RequestDetail, RequestSource};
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
                if let Some(record) = inline
                    .locked()
                    .history_record_for(project_id, owner, request_id)
                {
                    record.check_owner(owner)?;
                    return Ok(record);
                }
                let data = app.state::<crate::data_location::DataDirectory>();
                inline
                    .locked()
                    .sweep_orphaned_variation_previews(data.path(), project_id);
                let mut record = crate::request_log::get(data.path(), project_id, request_id)?;
                record.check_owner(owner)?;
                if record.reconcile(None) {
                    let _ = crate::request_log::save(data.path(), &record);
                }
                Ok(record)
            }
        }
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Named RPC arguments are the existing wire contract"
)]
pub async fn reply_to_request_history_entry(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    inline: InlineHistoryState<'_>,
    settings: State<'_, Mutex<crate::ai_settings::AiSettingsStore>>,
    project_id: Uuid,
    request_id: Uuid,
    source: crate::request_log::RequestSource,
    prompt: String,
    generation_mode: Option<desegnos_core::GenerationMode>,
) -> Result<crate::inline_edit::InlineEditView, crate::native_error::NativeFailure> {
    reply_to_request_history_entry_with_options(
        app,
        workspace,
        inline,
        settings,
        project_id,
        request_id,
        source,
        prompt,
        generation_mode,
        None,
    )
    .await
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal extension of reply_to_request_history_entry with optional variation override"
)]
pub(crate) async fn reply_to_request_history_entry_with_options(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    inline: InlineHistoryState<'_>,
    settings: State<'_, Mutex<crate::ai_settings::AiSettingsStore>>,
    project_id: Uuid,
    request_id: Uuid,
    source: crate::request_log::RequestSource,
    prompt: String,
    generation_mode: Option<desegnos_core::GenerationMode>,
    variations: Option<u8>,
) -> Result<crate::inline_edit::InlineEditView, crate::native_error::NativeFailure> {
    use crate::native_error::NativeErrorKind;
    let mut record = get_request_history_entry(
        app.clone(),
        workspace.clone(),
        inline.clone(),
        project_id,
        request_id,
        source,
    )?;
    let (owner, scope) = NativeErrorKind::Command.run(|| -> NativeResult<_> {
        let ws = workspace.locked();
        let project = ws.project()?;
        if record.status == "working" || !record.history.iter().any(|turn| turn.role == "user") {
            return Err(
                "This request is still running or has no saved prompt to reply to.".into(),
            );
        }
        if project.id != project_id {
            return Err("The active project changed.".into());
        }
        let owner = ws.request_owner()?;
        record.check_owner(owner)?;
        if record.owner.is_none() {
            return Err(
                "This older request has no saved alternative. Start a new request on the current canvas."
                    .into(),
            );
        }
        let page = record
            .page_id
            .map(|id| {
                project.page(id).map_err(|_| {
                    "The original page was deleted. Start a new request on a current page."
                })
            })
            .transpose()?;
        if record
            .size_id
            .is_some_and(|id| page.and_then(|page| page.size(id)).is_none())
        {
            return Err(
                "The original target was deleted. Start a new request on the current canvas."
                    .into(),
            );
        }
        if let Some((page, size_id)) =
            page.zip(record.size_id).filter(|_| record.area_rect.is_some())
        {
            crate::inline_edit::keep_area_followup_targets(
                project,
                (page.id, size_id),
                &mut record.element_ids,
            );
        } else {
            if let Some(layout) = record.page_id.zip(record.size_id) {
                crate::inline_edit::remap_followup_targets(
                    project,
                    layout,
                    &mut record.element_ids,
                );
            }
            if record.element_ids.iter().any(|id| {
                crate::inline_edit::request_layer_owner(
                    project,
                    record.page_id,
                    record.size_id,
                    *id,
                )
                .is_none()
            }) {
                return Err(
                    "The original target was deleted or moved to a different layout. Start a new request on the current canvas."
                        .into(),
                );
            }
        }
        if record.pointer_ids.iter().any(|id| {
            project
                .pointers
                .iter()
                .find(|p| p.id == *id)
                .is_none_or(|p| p.is_broken(project))
        }) {
            return Err(
                "The original pointer target was deleted. Start a new request on the current canvas."
                    .into(),
            );
        }
        Ok((owner, ws.inline_edit_scope()?))
    })?;
    let effective_mode = generation_mode.or(record.generation_mode);
    let inherited_variations = variations
        .filter(|v| matches!(v, 1 | 3))
        .or_else(|| record.variation_count.filter(|v| matches!(v, 1 | 3)))
        .or_else(|| (record.variation_finish_reasons.len() == 3).then_some(3));
    let effective_variations = if effective_mode == Some(desegnos_core::GenerationMode::Global) {
        Some(1)
    } else {
        inherited_variations
    };
    let pointer_ids = (!record.pointer_ids.is_empty()).then_some(record.pointer_ids);
    let history = (!record.history.is_empty()).then_some(record.history);
    crate::inline_edit::start_inline_edit_with_id(
        app,
        workspace,
        settings,
        inline,
        project_id,
        record.page_id,
        record.size_id,
        record.area_rect,
        Some(record.element_ids),
        pointer_ids,
        prompt,
        history,
        None,
        Some(request_id),
        Some(scope),
        Some(owner),
        effective_mode,
        effective_variations,
    )
    .await
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_generation.rs"));

#[cfg(test)]
mod tests {
    use crate::request_log::RequestSource;

    #[test]
    fn request_source_accepts_only_inline() {
        assert_eq!(
            serde_json::from_str::<RequestSource>("\"inline\"").unwrap(),
            RequestSource::Inline
        );
        assert!(serde_json::from_str::<RequestSource>("\"generation\"").is_err());
    }
}
