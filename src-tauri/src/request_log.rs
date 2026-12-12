use crate::{
    inline_edit::{InlineEditView, InlineTurn},
    native_files::{
        NativeResult, SMALL_RECORD_BYTES, message, private_directory, read_json, regular_directory,
        write_json,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const DESCRIPTION: &str = "request history record";

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestSource {
    Inline,
    Generation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestDetail {
    pub(crate) project_id: Uuid,
    pub(crate) request_id: Uuid,
    pub(crate) source: RequestSource,
    pub(crate) created_at: Option<String>,
    pub(crate) status: String,
    pub(crate) summary: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) page_id: Option<Uuid>,
    pub(crate) size_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) area_rect: Option<desegnos_core::Rect>,
    pub(crate) element_ids: Vec<Uuid>,
    pub(crate) history: Vec<InlineTurn>,
}

impl RequestDetail {
    pub(crate) fn inline(view: &InlineEditView, targets: &[Uuid]) -> Self {
        Self {
            project_id: view.project_id,
            request_id: view.run_id,
            source: RequestSource::Inline,
            created_at: Some(view.created_at.clone()),
            status: view.status.clone(),
            summary: view.summary.clone(),
            error: view.error.clone(),
            page_id: view.page_id,
            size_id: view.size_id,
            area_rect: view.area_rect,
            element_ids: targets.to_vec(),
            history: view.history.clone(),
        }
    }

    pub(crate) fn reconcile(&mut self, active: Option<Uuid>) {
        if self.status == "working" && active != Some(self.request_id) {
            self.status = "interrupted".into();
            self.error = Some("Desegnos closed before this request finished.".into());
        }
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
    regular_directory(&dir, DESCRIPTION)?;
    read(&dir.join(format!("{id}.json")), project, id)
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

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FrozenTarget {
    pub(crate) page_id: Option<Uuid>,
    pub(crate) size_id: Option<Uuid>,
    pub(crate) element_id: Option<Uuid>,
}

#[derive(Deserialize)]
pub(crate) struct FrozenRequest {
    pub(crate) text: String,
    #[serde(default)]
    pub(crate) targets: Vec<FrozenTarget>,
    pub(crate) area: Option<FrozenArea>,
}

#[derive(Deserialize)]
pub(crate) struct FrozenArea {
    pub(crate) page: Option<Uuid>,
    pub(crate) size: Option<Uuid>,
}

pub(crate) fn frozen_requests(markdown: &str) -> Vec<FrozenRequest> {
    #[derive(Deserialize)]
    struct Packet {
        requests: Vec<FrozenRequest>,
    }
    let Some((_, text)) = markdown.split_once("\n## Boundaries and requests\n") else {
        return Vec::new();
    };
    let mut lines = text.split_inclusive('\n');
    for line in lines.by_ref() {
        let Some(fence) = line
            .trim_end()
            .strip_suffix("json")
            .filter(|s| s.len() >= 3 && s.bytes().all(|b| b == b'`'))
        else {
            continue;
        };
        let body: String = lines.take_while(|line| line.trim_end() != fence).collect();
        return serde_json::from_str::<Packet>(&body)
            .map(|p| p.requests)
            .unwrap_or_default();
    }
    Vec::new()
}
