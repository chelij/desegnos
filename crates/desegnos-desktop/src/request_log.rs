#[path = "request_changes.rs"]
mod changes;
pub(crate) use changes::RequestChanges;

use crate::{
    inline_edit::{InlineEditView, InlineTurn},
    native_files::{
        NativeResult, SMALL_RECORD_BYTES, lock_for_update, message, private_directory, read_json,
        regular_directory, write_json,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const DESCRIPTION: &str = "request history record";
const OWNERS: &str = "request owners";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnerKey {
    path: Option<PathBuf>,
    alternative: Option<String>,
}

impl OwnerKey {
    pub(crate) fn untitled() -> Self {
        Self { path: None, alternative: None }
    }

    pub(crate) fn saved(path: &Path, alternative: &str) -> Self {
        Self { path: Some(path.to_owned()), alternative: Some(alternative.to_owned()) }
    }
}

#[derive(Serialize, Deserialize)]
struct Ownership {
    key: OwnerKey,
    id: Uuid,
}

fn owners<T>(
    data: &Path,
    project: Uuid,
    update: impl FnOnce(&mut Vec<Ownership>) -> (T, bool),
) -> NativeResult<T> {
    let dir = data.join("request-owners");
    private_directory(&dir, OWNERS)?;
    let path = dir.join(format!("{project}.json"));
    let _lock = lock_for_update(&path.with_extension("lock"), OWNERS)?;
    let mut rows = if path.exists() {
        read_json(&path, SMALL_RECORD_BYTES, OWNERS)?
    } else {
        Vec::new()
    };
    let (result, changed) = update(&mut rows);
    if changed {
        write_json(&path, &rows, SMALL_RECORD_BYTES, OWNERS)?;
    }
    Ok(result)
}

pub(crate) fn owner(data: &Path, project: Uuid, key: OwnerKey) -> NativeResult<Uuid> {
    owners(data, project, |rows| {
        if let Some(row) = rows.iter().find(|row| row.key == key) {
            (row.id, false)
        } else {
            let id = Uuid::new_v4();
            rows.push(Ownership { key, id });
            (id, true)
        }
    })
}

pub(crate) fn move_owner(
    data: &Path,
    project: Uuid,
    from: Option<OwnerKey>,
    to: OwnerKey,
) -> NativeResult<Uuid> {
    owners(data, project, |rows| {
        let id = from
            .as_ref()
            .and_then(|from| rows.iter().find(|row| &row.key == from))
            .map_or_else(Uuid::new_v4, |row| row.id);
        rows.retain(|row| row.key != to && from.as_ref() != Some(&row.key));
        rows.push(Ownership { key: to, id });
        (id, true)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestSource {
    Inline,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestDetail {
    pub(crate) project_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<Uuid>,
    pub(crate) request_id: Uuid,
    pub(crate) source: RequestSource,
    pub(crate) created_at: Option<String>,
    pub(crate) status: String,
    pub(crate) summary: Option<String>,
    pub(crate) error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) conflicts: Vec<crate::doc_ops::Conflict>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) proposed_layouts: Vec<crate::inline_edit::ProposedLayoutCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) finish_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) variation_count: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) variation_finish_reasons: Vec<Option<String>>,
    pub(crate) page_id: Option<Uuid>,
    pub(crate) size_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) area_rect: Option<desegnos_core::Rect>,
    pub(crate) element_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pointer_ids: Vec<Uuid>,
    pub(crate) history: Vec<InlineTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) changes: Option<RequestChanges>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) generation_mode: Option<desegnos_core::GenerationMode>,
}

impl RequestDetail {
    pub(crate) fn scope_kind(&self) -> &'static str {
        if self.generation_mode == Some(desegnos_core::GenerationMode::Global) {
            "project"
        } else if !self.element_ids.is_empty() {
            "element"
        } else if self.page_id.is_some() {
            "page"
        } else {
            "project"
        }
    }

    pub(crate) fn check_owner(&self, owner: Uuid) -> NativeResult<()> {
        if self.owner.is_some_and(|saved| saved != owner) {
            return Err("This request belongs to another project file or alternative. Switch back to continue it.".into());
        }
        Ok(())
    }

    pub(crate) fn inline(view: &InlineEditView, targets: &[Uuid], changes: Option<RequestChanges>) -> Self {
        Self {
            project_id: view.project_id,
            owner: Some(view.owner),
            request_id: view.thread_id,
            source: RequestSource::Inline,
            created_at: Some(view.created_at.clone()),
            status: view.status.clone(),
            summary: view.summary.clone(),
            error: view.error.clone(),
            conflicts: view.conflicts.to_vec(),
            proposed_layouts: view.proposed_layouts.clone(),
            finish_reason: view.finish_reason.clone(),
            variation_count: Some(view.variation_count),
            variation_finish_reasons: view
                .variations
                .iter()
                .map(|variation| variation.finish_reason.clone())
                .collect(),
            page_id: view.page_id,
            size_id: view.size_id,
            area_rect: view.area_rect,
            element_ids: targets.to_vec(),
            pointer_ids: view.pointer_ids.clone(),
            history: view.history.clone(),
            changes,
            generation_mode: Some(view.generation_mode),
        }
    }

    pub(crate) fn reconcile(&mut self, active: Option<Uuid>) -> bool {
        if self.status == "working" && active != Some(self.request_id) {
            self.status = "interrupted".into();
            self.error = Some("Desegnos closed before this request finished.".into());
            return true;
        }
        if self.status == "variations" && active != Some(self.request_id) {
            self.status = "cancelled".into();
            self.summary = Some("Variations ended when the session closed.".into());
            return true;
        }
        false
    }
}

fn directory(data: &Path, project: Uuid) -> PathBuf {
    data.join("generation")
        .join(project.to_string())
        .join("inline-requests")
}

pub(crate) fn save(data: &Path, record: &RequestDetail) -> NativeResult<()> {
    let directory = directory(data, record.project_id);
    for parent in [
        data.join("generation"),
        data.join("generation").join(record.project_id.to_string()),
        directory.clone(),
    ] {
        private_directory(&parent, DESCRIPTION)?;
    }
    write_json(
        &directory.join(format!("{}.json", record.request_id)),
        record,
        SMALL_RECORD_BYTES,
        DESCRIPTION,
    )
}

fn read(path: &Path, project: Uuid, id: Uuid) -> NativeResult<RequestDetail> {
    let r: RequestDetail = read_json(path, SMALL_RECORD_BYTES, DESCRIPTION)?;
    if r.project_id != project || r.request_id != id || !matches!(r.source, RequestSource::Inline) {
        return Err("The saved request does not belong to this project.".into());
    }
    Ok(r)
}

pub(crate) fn get(data: &Path, project: Uuid, id: Uuid) -> NativeResult<RequestDetail> {
    let dir = directory(data, project);
    if !dir.exists() {
        return Err(
            "This request record could not be found in Request History. Return to the list to refresh."
                .into(),
        );
    }
    regular_directory(&dir, DESCRIPTION)?;
    let path = dir.join(format!("{id}.json"));
    if !path.exists() {
        return Err(
            "This request record could not be found in Request History. Return to the list to refresh."
                .into(),
        );
    }
    read(&path, project, id)
}

pub(crate) fn find_thread(
    data: &Path,
    project: Uuid,
    owner: Uuid,
    page_id: Option<Uuid>,
    size_id: Option<Uuid>,
    area_rect: Option<desegnos_core::Rect>,
    element_ids: &[Uuid],
    mode: desegnos_core::GenerationMode,
) -> Option<RequestDetail> {
    let mut target_sorted = element_ids.to_vec();
    target_sorted.sort_unstable();
    target_sorted.dedup();
    let want_kind = if mode == desegnos_core::GenerationMode::Global {
        "project"
    } else if !target_sorted.is_empty() {
        "element"
    } else if page_id.is_some() {
        "page"
    } else {
        "project"
    };
    let mut best: Option<RequestDetail> = None;
    let _ = for_each(data, project, |record| {
        if record.owner != Some(owner) || record.scope_kind() != want_kind {
            return;
        }
        let matches = record.area_rect == area_rect
            && match want_kind {
                "element" => {
                    let mut rec_ids = record.element_ids.clone();
                    rec_ids.sort_unstable();
                    rec_ids.dedup();
                    rec_ids == target_sorted
                        && record.page_id == page_id
                        && record.size_id == size_id
                }
                "page" => record.page_id == page_id && record.size_id == size_id,
                _ => true,
            };
        if !matches {
            return;
        }
        let newer = best.as_ref().is_none_or(|prev| {
            record.created_at.as_deref().unwrap_or_default()
                >= prev.created_at.as_deref().unwrap_or_default()
        });
        if newer {
            best = Some(record);
        }
    });
    best
}

pub(crate) fn for_each(
    data: &Path,
    project: Uuid,
    mut add: impl FnMut(RequestDetail),
) -> NativeResult<usize> {
    let dir = directory(data, project);
    if !dir.exists() {
        return Ok(0);
    }
    regular_directory(&dir, DESCRIPTION)?;
    let mut skipped = 0;
    for entry in fs::read_dir(dir).map_err(message)? {
        let entry = entry.map_err(message)?;
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|name| Uuid::parse_str(name).ok())
        else {
            continue;
        };
        match read(&entry.path(), project, id) {
            Ok(record) => add(record),
            Err(_) => skipped += 1,
        }
    }
    Ok(skipped)
}
