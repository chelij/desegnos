use crate::commands::Command;
use crate::limits::MAX_UNDO_STEPS;
pub(crate) fn next_revision(revision: u64) -> Result<u64> {
    revision
        .checked_add(1)
        .ok_or_else(|| Error("Project revision limit reached.".into()))
}

use crate::dossier::HistoryTransition;
use crate::{
    Error, Result, generation::GenerationCandidate, model::ExportRecord, model::Project,
    requirements::RequirementsSnapshot, validation::ensure,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionHistory {
    pub session_id: uuid::Uuid,
    pub start: usize,
    pub position: usize,
    pub end: usize,
    pub version: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExecutionWork {
    pub project_clones: usize,
    pub changed_layers: usize,
}

/// A validated generation result bound to the originating session revision.
pub struct PreparedGeneration {
    session_id: uuid::Uuid,
    revision: u64,
    project: Project,
}

impl PreparedGeneration {
    pub fn project(&self) -> &Project { &self.project }
}

/// A validated editor command, held before its working store is chosen.
pub struct PreparedEditorEdit {
    session_id: uuid::Uuid,
    revision: u64,
    delta_page: Option<uuid::Uuid>,
    edit: PreparedEditorEditKind,
}

enum PreparedEditorEditKind {
    NoChange,
    Rename(String),
    Rects(LayoutRects, &'static str),
    Snapshot {
        candidate: Project,
        policy: crate::commands::CommandHistory,
        tagged_geometry: bool,
        reorders: Vec<crate::DocumentSiblingOrder>,
    },
}

impl PreparedEditorEdit {
    pub fn candidate(&self) -> Option<&Project> {
        match &self.edit {
            PreparedEditorEditKind::Snapshot { candidate, .. } => Some(candidate),
            _ => None,
        }
    }
}

impl Project {
    fn carry_metadata(&mut self, current: &Project, transition: HistoryTransition) {
        self.carry_generation_metadata(current, transition);
        self.last_export = current.last_export.clone();
        for pointer in &mut self.pointers {
            if let Some(live) = current.pointers.iter().find(|live| live.id == pointer.id) {
                pointer.wiring = live.wiring.clone();
            }
        }
    }
}

#[derive(Debug, Clone)]
enum HistoryStep {
    Snapshot(Box<Project>, Option<uuid::Uuid>),
    LayoutRects(LayoutRects),
}

/// A compact reversible edit of root rectangles in one layout.
#[derive(Debug, Clone)]
struct LayoutRects {
    page: uuid::Uuid,
    size: uuid::Uuid,
    roots: Vec<LayoutRect>,
}

#[derive(Debug, Clone, Copy)]
struct LayoutRect {
    index: usize,
    id: uuid::Uuid,
    before: crate::Rect,
    after: crate::Rect,
}

fn rect_bits(rect: crate::Rect) -> [u64; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(f64::to_bits)
}

#[derive(Debug, Default)]
struct LayoutRectsCache {
    pictures_clean_revision: Option<u64>,
    html_hooks: Option<CachedHtmlHooks>,
    #[cfg(test)]
    picture_scans: usize,
    #[cfg(test)]
    html_parses: usize,
}

impl LayoutRectsCache {
    fn clear(&mut self) {
        self.pictures_clean_revision = None;
        self.html_hooks = None;
    }

    fn advance_revision(&mut self, previous_revision: u64, next_revision: u64) {
        if self.pictures_clean_revision == Some(previous_revision) {
            self.pictures_clean_revision = Some(next_revision);
        }
        if let Some(hooks) = &mut self.html_hooks
            && hooks.revision == previous_revision
        {
            hooks.revision = next_revision;
        }
    }
}

#[derive(Debug)]
struct CachedHtmlHooks {
    page: uuid::Uuid,
    size: uuid::Uuid,
    revision: u64,
    authored_or_duplicate: std::collections::HashSet<uuid::Uuid>,
}

impl LayoutRects {
    fn plan(
        project: &Project,
        command: &Command,
        cache: &mut LayoutRectsCache,
    ) -> Option<Self> {
        use crate::{Element, SizingMode};
        use std::collections::{BTreeMap, BTreeSet};
        let (page, target, edits, move_index) =
            if let Some((page, patches)) = command.geometry_patches() {
                let [first, ..] = patches else { return None };
                if !patches.iter().all(crate::geometry_delta::rect_only_patch) {
                    return None;
                }
                let target = project
                    .edit_layout_id(page, first.size_id, [first.id])
                    .ok()?;
                (
                    page,
                    target,
                    patches
                        .iter()
                        .map(|patch| {
                            (
                                patch.id,
                                patch.size_id,
                                patch.rect.expect("rect only patch"),
                            )
                        })
                        .collect::<Vec<_>>(),
                    None,
                )
            } else if let Command::MoveElements { moves } = command {
                let [movement] = moves.as_slice() else {
                    return None;
                };
                if movement.to_parent_id.is_some() {
                    return None;
                }
                let page = movement.to_page_id;
                let target = project
                    .edit_layout_id(page, movement.size_id, [movement.id])
                    .ok()?;
                (
                    page,
                    target,
                    vec![(movement.id, movement.size_id, movement.rect)],
                    Some(movement.index),
                )
            } else {
                return None;
            };
        let size = project.page(page).ok()?.size(target)?;
        fn simple(element: &Element) -> bool {
            element.link.is_none()
                && element.style.sizing.width != SizingMode::Fit
                && element.style.sizing.height != SizingMode::Fit
                && element.children.iter().all(simple)
        }
        // The normal command may measure stored Fit geometry. Defer that to
        // the normal atomic path instead of assuming a rectangle is isolated.
        // Existing import identities/pictures may also need pruning.
        if !size.elements().iter().all(simple) {
            return None;
        }
        if cache.pictures_clean_revision != Some(project.revision) {
            if !project.pictures.is_empty() || project.imported_identity.is_some() {
                #[cfg(test)]
                {
                    cache.picture_scans += 1;
                }
                let used = project.referenced_picture_ids();
                if !project.pictures.keys().all(|id| used.contains(id))
                    || project.imported_identity.as_ref().is_some_and(|identity| {
                        identity
                            .assets
                            .iter()
                            .any(|asset| !used.contains(&asset.id))
                            || identity
                                .photos
                                .iter()
                                .any(|photo| !used.contains(&photo.id))
                    })
                {
                    return None;
                }
            }
            cache.pictures_clean_revision = Some(project.revision);
        }
        let wanted = edits.iter().map(|(id, _, _)| *id).collect::<BTreeSet<_>>();
        // The full command also moves authored DOM artwork and rejects duplicate
        // HTML hooks (including duplicate `<template data-desegnos-model>` hooks).
        if let Some(code) = size
            .code()
            .filter(|code| !code.html.trim().is_empty())
        {
            let hit = cache.html_hooks.as_ref().is_some_and(|hooks| {
                hooks.page == page && hooks.size == target && hooks.revision == project.revision
            });
            if !hit {
                #[cfg(test)]
                {
                    cache.html_parses += 1;
                }
                cache.html_hooks = Some(CachedHtmlHooks {
                    page,
                    size: target,
                    revision: project.revision,
                    authored_or_duplicate: collect_authored_or_duplicate_hooks(&code.html),
                });
            }
            if cache.html_hooks.as_ref().is_some_and(|hooks| {
                wanted
                    .iter()
                    .any(|id| hooks.authored_or_duplicate.contains(id))
            }) {
                return None;
            }
        }
        if wanted.len() != edits.len() {
            return None;
        }
        let slots = size
            .elements()
            .iter()
            .enumerate()
            .filter(|(_, element)| wanted.contains(&element.id))
            .map(|(index, element)| (element.id, (index, element)))
            .collect::<BTreeMap<_, _>>();
        let mut roots = Vec::with_capacity(edits.len());
        for (id, named, after) in edits {
            if named.is_some_and(|named| named != target) {
                return None;
            }
            let (index, element) = slots.get(&id).copied()?;
            if move_index.is_some_and(|expected| expected != index) {
                return None;
            }
            crate::elements::validate_element_rect(&after).ok()?;
            roots.push(LayoutRect {
                index,
                id,
                before: element.rect,
                after,
            });
        }
        roots.sort_unstable_by_key(|change| change.index);
        Some(Self {
            page,
            size: target,
            roots,
        })
    }

    fn apply(&self, project: &mut Project, forward: bool) -> Result<()> {
        let size = project
            .page(self.page)?
            .size(self.size)
            .ok_or_else(|| Error("The layout changed before this edit.".into()))?;
        for change in &self.roots {
            let expected = if forward { change.before } else { change.after };
            ensure(
                size.elements().get(change.index).is_some_and(|element| {
                    element.id == change.id && rect_bits(element.rect) == rect_bits(expected)
                }),
                "The layout or layer order changed before this history step.",
            )?;
        }
        let roots = project.edit_roots_mut(self.page, Some(self.size), [])?;
        for change in &self.roots {
            roots[change.index].rect = if forward { change.after } else { change.before };
        }
        Ok(())
    }

    fn delta(
        &self,
        project: &Project,
        previous_revision: u64,
        forward: bool,
    ) -> crate::GeometryDelta {
        crate::GeometryDelta::layout_rects(
            project.id,
            previous_revision,
            project.revision,
            self.page,
            self.size,
            self.roots
                .iter()
                .filter(|change| rect_bits(change.before) != rect_bits(change.after))
                .map(|change| {
                    (
                        change.index,
                        change.id,
                        if forward { change.after } else { change.before },
                    )
                }),
        )
    }
}

pub struct Session {
    project: Project,
    undo: Vec<HistoryStep>,
    history_entries: Vec<HistoryEntry>,
    redo: Vec<HistoryStep>,
    user_revision_floor: u64,
    history_id: uuid::Uuid,
    history_start: usize,
    history_version: u64,
    burst: Option<(crate::commands::HistoryBurst, std::time::Instant)>,
    version_labels: Vec<String>,
    checkpoint: Option<(u64, String)>,
    last_work: ExecutionWork,
    request_lock: std::sync::Weak<crate::RequestLayerLock>,
    layout_rects_cache: LayoutRectsCache,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryEntry {
    pub label: String,
    pub at: i64,
    pub position: usize,
}
impl HistoryEntry {
    fn new(label: &str, position: usize) -> Self {
        Self {
            label: label.into(),
            position,
            at: match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                Ok(duration) => duration.as_millis().min(i64::MAX as u128) as i64,
                Err(error) => -(error.duration().as_millis().min(i64::MAX as u128) as i64),
            },
        }
    }
}

impl Session {
    pub fn new(mut project: Project) -> Result<Self> {
        project.prune_picture_store()?;
        Self::adopt(project)
    }

    pub fn adopt(mut project: Project) -> Result<Self> {
        project.keep_one_request_per_layer();
        project.validate()?;
        let user_revision_floor = project.revision;
        Ok(Self {
            project,
            undo: vec![],
            history_entries: vec![HistoryEntry::new("Opened project", 0)],
            redo: vec![],
            user_revision_floor,
            history_id: uuid::Uuid::new_v4(),
            history_start: 0,
            history_version: user_revision_floor,
            burst: None,
            version_labels: vec![],
            checkpoint: None,
            last_work: ExecutionWork::default(),
            request_lock: std::sync::Weak::new(),
            layout_rects_cache: LayoutRectsCache::default(),
        })
    }
    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn protect_request_layers(&mut self, lock: &std::sync::Arc<crate::RequestLayerLock>) {
        self.request_lock = std::sync::Arc::downgrade(lock);
    }

    pub fn clear_request_layer_protection(&mut self) {
        self.request_lock = std::sync::Weak::new();
    }

    fn check_request_edit(&self, candidate: &Project) -> Result<()> {
        if let Some(lock) = self.request_lock.upgrade() {
            lock.check_project(&self.project, candidate)?;
        }
        Ok(())
    }

    fn check_request_rects(&self, change: &LayoutRects) -> Result<()> {
        if let Some(lock) = self.request_lock.upgrade()
            && let Some(size) = self.project.page(change.page)?.size(change.size)
        {
            lock.check_rects(change.page, change.size, change.roots.iter()
                .filter(|change| rect_bits(change.before) != rect_bits(change.after))
                .filter_map(|change| size.elements().get(change.index)))?;
        }
        Ok(())
    }
    pub fn last_work(&self) -> ExecutionWork {
        self.last_work
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn history(&self) -> SessionHistory {
        let position = self.history_start + self.undo.len();
        SessionHistory {
            session_id: self.history_id,
            start: self.history_start,
            position,
            end: position + self.redo.len(),
            version: self.history_version,
        }
    }

    pub fn history_entries(&self) -> &[HistoryEntry] {
        &self.history_entries
    }

    pub fn execute(&mut self, revision: u64, command: Command) -> Result<()> {
        self.execute_with_geometry_delta(revision, command, None)
            .map(|_| ())
    }

    pub fn execute_with_geometry_delta(
        &mut self,
        revision: u64,
        command: Command,
        delta_page: Option<uuid::Uuid>,
    ) -> Result<Option<crate::GeometryDelta>> {
        let prepared = self.prepare_editor_edit(revision, command, delta_page)?;
        self.commit_prepared_editor_edit(prepared)
    }

    pub fn prepare_editor_edit(
        &mut self,
        revision: u64,
        command: Command,
        delta_page: Option<uuid::Uuid>,
    ) -> Result<PreparedEditorEdit> {
        self.assert_revision(revision)?;
        self.last_work = ExecutionWork::default();
        let session_id = self.history_id;
        let revision = self.project.revision;
        let prepared = |edit| PreparedEditorEdit { session_id, revision, delta_page, edit };
        if let Command::RenameProject { name } = command {
            return Ok(prepared(PreparedEditorEditKind::Rename(name)));
        }
        let lock = self.request_lock.upgrade();
        if let Some(lock) = lock.as_ref() {
            lock.check_command(&self.project, &command)?;
        }
        let policy = command.history(&self.project);
        if policy.burst.is_none()
            && let Some(change) =
                LayoutRects::plan(&self.project, &command, &mut self.layout_rects_cache)
        {
            return Ok(prepared(PreparedEditorEditKind::Rects(change, policy.label)));
        }
        let tagged_geometry =
            policy.burst.is_none() && delta_page.is_some() && command.geometry_page() == delta_page;
        self.last_work.project_clones = 1;
        fn collect_reorders(command: &Command, out: &mut Vec<crate::DocumentSiblingOrder>) {
            match command {
                Command::ReorderDocumentLayers { orders } => out.extend(orders.iter().cloned()),
                Command::EditBatch { commands, .. } => {
                    for command in commands {
                        collect_reorders(command, out);
                    }
                }
                _ => {}
            }
        }
        let mut reorders = Vec::new();
        if lock.is_some() {
            collect_reorders(&command, &mut reorders);
        }
        let candidate = self.project.apply_in_scope(
            revision, command, true, lock.as_ref().map(|lease| lease.scope()),
        )?;
        if candidate.revision == revision {
            return Ok(prepared(PreparedEditorEditKind::NoChange));
        }
        self.check_request_edit(&candidate)?;
        Ok(prepared(PreparedEditorEditKind::Snapshot { candidate, policy, tagged_geometry, reorders }))
    }

    pub fn commit_prepared_editor_edit(
        &mut self,
        prepared: PreparedEditorEdit,
    ) -> Result<Option<crate::GeometryDelta>> {
        ensure(self.history_id == prepared.session_id && self.project.revision == prepared.revision,
            "The layout changed before this edit could be applied.")?;
        match prepared.edit {
            PreparedEditorEditKind::NoChange => Ok(None),
            PreparedEditorEditKind::Rename(name) => self.rename_project(prepared.revision, name).map(|_| None),
            PreparedEditorEditKind::Rects(change, label) =>
                self.execute_layout_rects(change, prepared.delta_page, label),
            PreparedEditorEditKind::Snapshot { candidate, policy, tagged_geometry, reorders } => {
                self.check_request_edit(&candidate)?;
                if let Some(lock) = self.request_lock.upgrade() {
                    lock.record_reorders(reorders);
                }
                let delta = prepared.delta_page
                    .and_then(|page| crate::GeometryDelta::between(page, &self.project, &candidate));
                if tagged_geometry && let Some(receipt) = delta.as_ref() {
                    self.commit_snapshot(candidate, policy.label, Some(receipt.page_id));
                } else {
                    self.commit_or_merge_at(
                        candidate, policy.burst, std::time::Instant::now(), policy.label,
                    );
                }
                Ok(delta)
            }
        }
    }

    fn execute_layout_rects(
        &mut self,
        change: LayoutRects,
        delta_page: Option<uuid::Uuid>,
        label: &str,
    ) -> Result<Option<crate::GeometryDelta>> {
        self.check_request_rects(&change)?;
        let previous_revision = self.project.revision;
        let revision = next_revision(previous_revision)?;
        change.apply(&mut self.project, true)?;
        self.project.revision = revision;
        let edited_indices: Vec<usize> = change.roots.iter().map(|r| r.index).collect();
        if let Err(error) =
            self.project
                .validate_layout_rects(change.page, change.size, &edited_indices)
        {
            self.project.revision = previous_revision;
            let _ = change.apply(&mut self.project, false);
            return Err(error);
        }
        self.layout_rects_cache
            .advance_revision(previous_revision, revision);
        let delta = (delta_page == Some(change.page))
            .then(|| change.delta(&self.project, previous_revision, true));
        self.last_work.changed_layers = change
            .roots
            .iter()
            .filter(|change| rect_bits(change.before) != rect_bits(change.after))
            .count();
        self.commit_step(HistoryStep::LayoutRects(change), label);
        Ok(delta)
    }

    pub fn apply_geometry_delta(&mut self, delta: crate::GeometryDelta) -> Result<()> {
        delta.apply(&mut self.project)?;
        self.layout_rects_cache.clear();
        self.set_user_floor(self.project.revision);
        Ok(())
    }

    pub fn checkpoint_label(&self) -> Option<&str> {
        self.checkpoint
            .as_ref()
            .filter(|(revision, _)| *revision == self.project.revision)
            .map(|(_, label)| label.as_str())
    }

    fn record_checkpoint(&mut self, label: &str) {
        self.checkpoint = Some((self.project.revision, label.into()));
    }

    pub fn take_version_labels(&mut self) -> Vec<String> {
        std::mem::take(&mut self.version_labels)
    }

    pub fn version_labels(&self) -> &[String] {
        &self.version_labels
    }

    pub fn record_behaviours(&mut self, mut record: ExportRecord) -> Result<()> {
        if let Some(mut previous) = self.project.last_export.clone() {
            previous.pointers.extend(record.pointers);
            previous.behaviours.extend(record.behaviours);
            if self.project.last_export.as_ref() == Some(&previous) {
                return Ok(());
            }
            record = previous;
        }
        self.record_export(record)
    }

    pub fn record_export(&mut self, record: ExportRecord) -> Result<()> {
        let candidate = self
            .project
            .apply(self.project.revision, Command::RecordExport { record })?;
        if candidate.revision == self.project.revision {
            return Ok(());
        }
        self.project = candidate;
        self.set_user_floor(self.project.revision);
        self.burst = None;
        Ok(())
    }

    pub fn record_generation(
        &mut self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        attempt_ordinal: usize,
    ) -> Result<()> {
        let next = self
            .project
            .record_generation(snapshot, candidate, attempt_ordinal)?;
        if next.revision == self.project.revision {
            return Ok(());
        }
        self.project = next;
        self.version_labels.push("AI filled frames".into());

        self.end_history_step();
        Ok(())
    }

    pub fn apply_generation(
        &mut self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        accepted_decision_indices: &[usize],
        generated_pictures: &std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        self.apply_generation_with_checkpoint(
            snapshot,
            candidate,
            accepted_decision_indices,
            generated_pictures,
            |_, _| Ok(()),
        )
    }

    pub fn apply_generation_with_checkpoint(
        &mut self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        accepted_decision_indices: &[usize],
        generated_pictures: &std::collections::BTreeMap<String, String>,
        checkpoint: impl FnOnce(&Project, &str) -> Result<()>,
    ) -> Result<()> {
        if let Some(prepared) = self.prepare_generation_artwork(
            snapshot, candidate, accepted_decision_indices, generated_pictures,
        )? {
            self.commit_prepared_generation(prepared, checkpoint)?;
        }
        Ok(())
    }

    /// Prepare once so the workspace can choose private recovery before
    /// an AI artifact upgrades the first legacy artboard.
    pub fn prepare_generation_artwork(
        &self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
        accepted_decision_indices: &[usize],
        generated_pictures: &std::collections::BTreeMap<String, String>,
    ) -> Result<Option<PreparedGeneration>> {
        let next = crate::generation_apply::apply_generation_output(
            &self.project,
            snapshot,
            candidate,
            accepted_decision_indices,
            generated_pictures,
        )?;
        if next.revision == self.project.revision {
            return Ok(None);
        }
        self.project.validate_document_artwork_transition(&next, self.project.has_only_document_layouts())?;
        self.check_request_edit(&next)?;
        Ok(Some(PreparedGeneration {
            session_id: self.history_id,
            revision: self.project.revision,
            project: next,
        }))
    }

    pub fn commit_prepared_generation(
        &mut self, prepared: PreparedGeneration,
        checkpoint: impl FnOnce(&Project, &str) -> Result<()>,
    ) -> Result<()> {
        ensure(self.history_id == prepared.session_id && self.project.revision == prepared.revision,
            "The project changed before generated artwork could be applied.")?;
        self.check_request_edit(&prepared.project)?;
        let label = "AI updated layers";
        checkpoint(&prepared.project, label)?;
        self.commit(prepared.project, label);
        Ok(())
    }

    pub fn commit_external_edit(
        &mut self,
        revision: u64,
        next: Project,
        label: &str,
    ) -> Result<()> {
        self.commit_external_edit_with_checkpoint(revision, next, label, |_, _| Ok(()))
    }

    pub fn commit_external_edit_with_checkpoint(
        &mut self,
        revision: u64,
        mut next: Project,
        label: &str,
        checkpoint: impl FnOnce(&Project, &str) -> Result<()>,
    ) -> Result<()> {
        self.assert_revision(revision)?;
        next.revision = next_revision(revision)?;
        self.project.validate_document_artwork_transition(&next, self.project.has_only_document_layouts())?;
        next.prune_picture_store()?;
        next.validate()?;
        self.check_request_edit(&next)?;
        // Do not announce a completed edit or mutate undo if checkpointing fails.
        checkpoint(&next, label)?;
        // A user command can be in flight while an external edit commits.
        let user_revision_floor = self.user_revision_floor;
        self.commit(next, label);
        self.user_revision_floor = user_revision_floor;
        self.burst = None;
        Ok(())
    }

    pub fn import_context(
        &mut self,
        revision: u64,
        context: crate::identity::ImportedContext,
    ) -> Result<()> {
        self.assert_revision(revision)?;
        let candidate = self
            .project
            .import_context(self.project.revision, context)?;
        if candidate.revision == self.project.revision {
            return Ok(());
        }
        self.check_request_edit(&candidate)?;
        self.commit(candidate, "Imported brand");
        Ok(())
    }

    fn commit_or_merge_at(
        &mut self,
        candidate: Project,
        key: Option<crate::commands::HistoryBurst>,
        now: std::time::Instant,
        label: &str,
    ) {
        let first_text = key.as_ref().is_some_and(|key| key.survives_focus_change());
        let continues = key.is_some()
            && !self.undo.is_empty()
            && self.burst.as_ref().is_some_and(|(current, at)| {
                Some(current) == key.as_ref()
                    && current
                        .pause()
                        .is_none_or(|pause| now.duration_since(*at) < pause)
            });
        if continues {
            self.set_user_floor(candidate.revision);
            self.project = candidate;
            self.record_checkpoint(label);
            self.redo.clear();
        } else {
            self.commit(candidate, label);
        }

        self.burst = if continues && first_text {
            None
        } else {
            key.map(|key| (key, now))
        };
    }

    pub fn apply_rename(&mut self, revision: u64, name: String) -> Result<()> {
        ensure(
            revision == next_revision(self.project.revision)?,
            "The project changed before the rename could be applied.",
        )?;
        self.project.name = name;
        self.project.revision = revision;
        self.user_revision_floor = revision;
        self.history_version = revision;
        Ok(())
    }

    pub fn rename_project(&mut self, revision: u64, name: String) -> Result<()> {
        self.assert_revision(revision)?;
        let next = next_revision(self.project.revision)?;
        let command = Command::RenameProject { name };
        let policy = command.history(&self.project);
        let Command::RenameProject { name } = command else {
            unreachable!("constructed above")
        };
        let name = name.trim();
        Project::validate_name(name)?;
        let mut candidate = self.project.clone();
        candidate.name = name.into();
        candidate.revision = next;
        self.commit_or_merge_at(
            candidate,
            policy.burst,
            std::time::Instant::now(),
            policy.label,
        );
        Ok(())
    }

    pub fn end_history_step(&mut self) {
        if !self
            .burst
            .as_ref()
            .is_some_and(|(key, _)| key.survives_focus_change())
        {
            self.burst = None;
        }
    }

    fn record_history_step(&mut self, label: &str) {
        self.burst = None;
        let position = self.history_start + self.undo.len() + 1;
        self.history_entries
            .retain(|entry| entry.position < position);
        self.history_entries
            .push(HistoryEntry::new(label, position));
        self.version_labels.push(label.to_owned());
    }

    fn trim_history(&mut self) {
        if self.undo.len() > MAX_UNDO_STEPS {
            self.undo.remove(0);
            self.history_start += 1;
            self.history_entries
                .retain(|entry| entry.position >= self.history_start);
        }
    }

    fn commit(&mut self, candidate: Project, label: &str) {
        self.commit_snapshot(candidate, label, None);
    }

    fn commit_snapshot(
        &mut self,
        candidate: Project,
        label: &str,
        geometry_page: Option<uuid::Uuid>,
    ) {
        self.record_history_step(label);
        self.set_user_floor(candidate.revision);
        self.undo.push(HistoryStep::Snapshot(
            Box::new(std::mem::replace(&mut self.project, candidate)),
            geometry_page,
        ));
        self.record_checkpoint(label);
        self.trim_history();
        self.redo.clear();
    }

    fn commit_step(&mut self, step: HistoryStep, label: &str) {
        self.record_history_step(label);
        self.set_user_floor(self.project.revision);
        self.record_checkpoint(label);
        self.undo.push(step);
        self.trim_history();
        self.redo.clear();
    }

    fn set_user_floor(&mut self, revision: u64) {
        self.user_revision_floor = revision;
        self.history_version = revision;
    }

    fn finish_history_move(&mut self, undo: bool, revision: u64) {
        self.burst = None;
        let label = if undo {
            "Undid a change"
        } else {
            "Redid a change"
        };
        self.version_labels.push(label.into());
        self.checkpoint = Some((revision, label.into()));
        self.user_revision_floor = revision;
    }

    fn move_history(&mut self, transition: HistoryTransition) -> Result<()> {
        self.move_history_inner(transition, false).map(|_| ())
    }

    fn move_history_with_geometry_delta(
        &mut self,
        transition: HistoryTransition,
    ) -> Result<Option<crate::GeometryDelta>> {
        self.move_history_inner(transition, true)
    }

    fn move_history_inner(
        &mut self,
        transition: HistoryTransition,
        include_delta: bool,
    ) -> Result<Option<crate::GeometryDelta>> {
        let undo = matches!(transition, HistoryTransition::Undo);
        let step = {
            let stack = if undo { &self.undo } else { &self.redo };
            stack.last().cloned().ok_or_else(|| {
                Error(
                    if undo {
                        "There is no edit to undo."
                    } else {
                        "There is no edit to redo."
                    }
                    .into(),
                )
            })?
        };
        let mut delta = None;
        let step = match step {
            HistoryStep::Snapshot(mut candidate, geometry_page) => {
                candidate.revision = next_revision(self.project.revision)?;
                candidate.carry_metadata(&self.project, transition);
                candidate.validate()?;
                self.check_request_edit(&candidate)?;
                if include_delta && let Some(page_id) = geometry_page {
                    delta = crate::GeometryDelta::between(page_id, &self.project, &candidate);
                }
                self.finish_history_move(undo, candidate.revision);
                std::mem::swap(&mut self.project, &mut *candidate);
                HistoryStep::Snapshot(candidate, geometry_page)
            }
            HistoryStep::LayoutRects(change) => {
                self.check_request_rects(&change)?;
                let previous_revision = self.project.revision;
                let revision = next_revision(previous_revision)?;
                let has_generation_metadata = self.project.latest_generation.is_some()
                    || !self.project.applied_job_ids.is_empty();
                if has_generation_metadata {
                    let mut candidate = self.project.clone();
                    candidate.revision = revision;
                    change.apply(&mut candidate, !undo)?;
                    candidate.carry_metadata(&self.project, transition);
                    candidate.validate()?;
                    self.project = candidate;
                } else {
                    change.apply(&mut self.project, !undo)?;
                    self.project.revision = revision;
                    let edited_indices: Vec<usize> =
                        change.roots.iter().map(|r| r.index).collect();
                    if let Err(error) =
                        self.project
                            .validate_layout_rects(change.page, change.size, &edited_indices)
                    {
                        self.project.revision = previous_revision;
                        let _ = change.apply(&mut self.project, undo);
                        return Err(error);
                    }
                }
                if include_delta && !has_generation_metadata {
                    delta = Some(change.delta(&self.project, previous_revision, !undo));
                }
                self.finish_history_move(undo, revision);
                HistoryStep::LayoutRects(change)
            }
        };
        if undo {
            self.undo.pop();
            self.redo.push(step);
        } else {
            self.redo.pop();
            self.undo.push(step);
        }
        Ok(delta)
    }

    pub fn undo(&mut self) -> Result<()> {
        self.move_history(HistoryTransition::Undo)
    }
    pub fn redo(&mut self) -> Result<()> {
        self.move_history(HistoryTransition::Redo)
    }
    pub fn undo_with_geometry_delta(&mut self) -> Result<Option<crate::GeometryDelta>> {
        self.move_history_with_geometry_delta(HistoryTransition::Undo)
    }
    pub fn redo_with_geometry_delta(&mut self) -> Result<Option<crate::GeometryDelta>> {
        self.move_history_with_geometry_delta(HistoryTransition::Redo)
    }

    pub fn restore(&mut self, project: Project) -> Result<()> {
        self.check_restore_allowed()?;
        let mut candidate = project;
        candidate.keep_one_request_per_layer();
        candidate.revision = crate::session::next_revision(self.project.revision)?;
        candidate.carry_metadata(&self.project, HistoryTransition::Restore);
        candidate.validate()?;
        self.commit(candidate, "Restored a version");
        Ok(())
    }

    /// A stored restore changes the file before installing its Session
    /// snapshot, so the caller must also check this before writing the file.
    pub fn check_restore_allowed(&self) -> Result<()> {
        ensure(
            self.request_lock.upgrade().is_none(),
            "Finish or cancel the AI request before restoring a version.",
        )
    }

    pub fn assert_revision(&self, revision: u64) -> Result<()> {
        ensure(
            revision >= self.user_revision_floor && revision <= self.project.revision,
            "The project changed before this operation could complete.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_history_entries_do_not_reserve_space_for_a_project() {
        use std::mem::size_of;

        assert!(size_of::<HistoryStep>() <= size_of::<LayoutRects>() + size_of::<usize>());
    }

    fn session() -> Session {
        Session::new(
            Project::new(
                "Steps".into(),
                crate::model::Viewport {
                    width: 800,
                    height: 600,
                },
                crate::model::Appearance::Light,
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn editor_creates_document_boundaries_even_beside_a_legacy_layout() {
        use crate::model::{BoundaryKind, LayoutArtwork, StoredPageSize};
        use uuid::Uuid;

        let mut editor = session();
        let page = editor.project.pages[0].clone();
        let legacy = page.base_size().clone();
        assert!(matches!(legacy.artwork(), LayoutArtwork::Compatibility { .. }));
        let new_blank = |label: &str, x: f64| StoredPageSize {
            id: Uuid::new_v4(),
            label: label.into(),
            width: 390,
            height: 844,
            kind: BoundaryKind::Page,
            x,
            y: 0.,
            elements: Default::default(),
            code: None,
        };
        let phone = new_blank("Phone", 950.);
        let phone_id = phone.id;
        editor.execute(editor.project.revision, Command::AddPageSize {
            page_id: page.id, size: phone.into(), moves: vec![], reference: vec![],
        }).unwrap();
        assert!(matches!(editor.project.pages[0].size(phone_id).unwrap().artwork(),
            LayoutArtwork::Document(_)));

        let secondary = new_blank("Desktop", 1500.);
        let secondary_id = secondary.id;
        editor.execute(editor.project.revision, Command::AddCanvasPage {
            name: "Secondary".into(), path: "/secondary".into(), size: secondary.into(),
            moves: vec![], reference: vec![],
        }).unwrap();
        let secondary_page = editor.project.pages.iter().find(|p| p.path == "/secondary").unwrap();
        assert!(matches!(secondary_page.size(secondary_id).unwrap().artwork(), LayoutArtwork::Document(_)));

        let mut drawn = page.clone();
        drawn.id = Uuid::new_v4();
        drawn.name = "Drawn".into();
        drawn.path = "/drawn".into();
        drawn.sizes = vec![new_blank("Desktop", 2000.).into()].into();
        let drawn_id = drawn.id;
        editor.execute(editor.project.revision, Command::CreateBoundary {
            page: drawn, after_page_id: None, moves: vec![], reference: vec![],
        }).unwrap();
        assert!(matches!(editor.project.page(drawn_id).unwrap().base_size().artwork(),
            LayoutArtwork::Document(_)));
        assert_eq!(editor.project.page(page.id).unwrap().base_size(), &legacy);
    }

    #[test]
    fn code_insertion_promotes_legacy_artwork_without_hiding_the_original_layer() {
        use crate::{ElementKind, Rect, empty_element};
        use uuid::Uuid;

        let mut editor = session();
        let page = editor.project.home_page_id;
        let size = editor.project.pages[0].base_size_id();
        let rect = Rect { x: 32., y: 21., width: 112., height: 33. };
        let mut original = empty_element(ElementKind::Text, rect);
        original.text = "Legacy text stays visible".into();
        let old_id = original.id;
        editor.execute(editor.project.revision, Command::InsertElements {
            page_id: page, parent_id: None, index: 0, elements: vec![original],
            picture_data_uri: None, size_id: Some(size),
        }).unwrap();
        let before = editor.project.page(page).unwrap().base_size().clone();
        assert!(before.code().is_none());

        let added = Uuid::new_v4();
        editor.execute(editor.project.revision, Command::InsertLayoutCodeElement {
            page_id: page, size_id: size, parent_id: None, element_id: added.to_string(),
            tag: "p".into(), text: "New authored text".into(),
            rect: Rect { x: 200., y: 32., ..rect },
        }).unwrap();
        let layout = editor.project.page(page).unwrap().base_size();
        let source = layout.document_source().expect("insert must promote eligible artwork");
        let index = source.layer_index().unwrap();
        assert!(index.get(old_id).is_some() && index.get(added).is_some());
        assert!(source.html.contains("Legacy text stays visible"));
        assert!(source.html.contains("New authored text"));
        assert!(layout.elements().is_empty());
        editor.undo().unwrap();
        assert_eq!(editor.project.page(page).unwrap().base_size(), &before);
    }

    #[test]
    fn prepared_generation_cannot_checkpoint_into_a_different_or_advanced_session() {
        let mut owner = session();
        let mut next = owner.project.clone();
        next.name = "Proposed generation".into();
        next.revision += 1;
        let prepared = || PreparedGeneration {
            session_id: owner.history_id,
            revision: owner.project.revision,
            project: next.clone(),
        };
        let mut other = Session::new(owner.project.clone()).unwrap();
        assert!(other.commit_prepared_generation(prepared(), |_, _| panic!("wrong session checkpoint")).is_err());
        let stale = prepared();
        owner.commit(next, "Intervening edit");
        assert!(owner.commit_prepared_generation(stale, |_, _| panic!("stale generation checkpoint")).is_err());
        assert_eq!(owner.project.name, "Proposed generation");
    }

    #[test]
    fn an_external_duplicate_document_hook_never_reaches_the_checkpoint() {
        let mut session = session();
        let before = session.project().clone();
        let mut proposed = before.clone();
        let id=uuid::Uuid::new_v4();
        proposed.pages[0].sizes[0].replace_file_code(Some(crate::PageCode {
            html: format!("<div data-d='{id}'></div><div data-d='{id}'></div>"),
            css:String::new(), js:String::new(),
        }.into()));
        assert!(session.commit_external_edit_with_checkpoint(before.revision, proposed, "Invalid", |_, _| {
            panic!("invalid document reached checkpoint")
        }).is_err());
        assert_eq!(session.project(), &before);
        assert!(!session.can_undo());
    }

    #[test]
    fn a_prepared_editor_edit_cannot_publish_after_another_edit() {
        let mut session = session();
        let rev = session.project().revision;
        let edit = session.prepare_editor_edit(rev, Command::RenameProject {
            name: "Old prepared edit".into(),
        }, None).unwrap();
        session.rename_project(rev, "Current project".into()).unwrap();
        let history = session.history();
        assert!(session.commit_prepared_editor_edit(edit).is_err());
        assert_eq!(session.project().name, "Current project");
        assert_eq!(session.history(), history);
    }

    #[test]
    fn editor_batch_is_atomic_after_later_edits_and_rolls_back_on_failure() {
        let mut session = session();
        let original = session.project().clone();
        let rename = |name: &str| Command::RenameProject { name: name.into() };
        let invalid = Command::DeletePage { page_id: uuid::Uuid::new_v4() };
        assert!(session.execute(original.revision, Command::EditBatch {
            commands: vec![rename("Must not publish"), invalid], nudge: false,
        }).is_err());
        assert_eq!(session.project(), &original);
        assert_eq!(session.history().position, 0);
        assert!(!session.can_undo());

        session.execute(original.revision, Command::EditBatch {
            commands: vec![
                rename("Batched name"),
                Command::SetGridSettings { settings: crate::GridSettings { spacing: 37., ..original.grid_settings.clone() } },
            ],
            nudge: false,
        }).unwrap();
        let batched = session.project().clone();
        assert_eq!(session.history().position, 1);
        assert_eq!(batched.name, "Batched name");
        assert_eq!(batched.grid_settings.spacing, 37.);
        session.rename_project(batched.revision, "Later edit".into()).unwrap();
        session.undo().unwrap();
        assert_eq!(session.project().name, batched.name);
        assert_eq!(session.project().grid_settings, batched.grid_settings);
        session.undo().unwrap();
        assert_eq!(session.project().name, original.name);
        assert_eq!(session.project().grid_settings, original.grid_settings);
        session.redo().unwrap();
        assert_eq!(session.project().name, batched.name);
        assert_eq!(session.project().grid_settings, batched.grid_settings);
        session.redo().unwrap();
        assert_eq!(session.project().name, "Later edit");
    }

    #[test]
    fn document_nudge_bursts_are_relative_and_split_after_pause() {
        use std::time::{Duration, Instant};
        let mut project = session().project().clone();
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let id = uuid::Uuid::new_v4();
        let code: crate::SharedPageCode = crate::PageCode {
            html: format!(r#"<main><div data-d="{id}">Shape</div></main>"#),
            css: format!(r#"[data-d="{id}"] {{position:absolute;left:10px;width:80px;height:60px}}"#),
            js: String::new(),
        }.into();
        project.pages[0].sizes[0].replace_file_code(Some(code.clone()));
        let mut session = Session::new(project).unwrap();
        let before = crate::Rect { x: 0., y: 0., width: 80., height: 60. };
        let nudge = || Command::EditBatch {
            commands: vec![Command::PlaceDocumentLayers {
                page_id: page, size_id: size,
                placements: vec![crate::DocumentPlacement { id, before, after: crate::Rect { x: 1., ..before } }],
            }],
            nudge: true,
        };
        let apply = |session: &mut Session, now| {
            let command = nudge();
            let policy = command.history(session.project());
            let candidate = session.project().apply(session.project().revision, command).unwrap();
            session.commit_or_merge_at(candidate, policy.burst, now, policy.label);
        };
        let start = Instant::now();
        for step in 0..10 {
            apply(&mut session, start + Duration::from_millis(step * 50));
        }
        assert_eq!(session.history().position, 1);
        let ten = session.project().pages[0].sizes[0].code().cloned();
        assert_ne!(ten.as_ref(), Some(&code));
        apply(&mut session, start + Duration::from_millis(1000));
        assert_eq!(session.history().position, 2);
        session.undo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0].code().cloned(), ten);
        session.undo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0].code(), Some(&code));
        session.redo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0].code().cloned(), ten);
    }

    fn renamed(session: &Session, name: &str) -> Project {
        session
            .project
            .apply(
                session.project.revision,
                Command::RenameProject { name: name.into() },
            )
            .unwrap()
    }

    fn key() -> Option<crate::commands::HistoryBurst> {
        Some(crate::commands::HistoryBurst::Edit("project-name".into()))
    }

    #[test]
    fn an_external_edit_preserves_a_user_command_already_in_flight() {
        let mut session = session();
        let revision = session.project().revision;
        let mut merged = session.project().clone();
        merged.show_grid = !merged.show_grid;
        let grid = merged.show_grid;
        session
            .commit_external_edit(revision, merged, "AI inline edit")
            .unwrap();

        session
            .execute(
                revision,
                Command::RenameProject {
                    name: "My edit".into(),
                },
            )
            .unwrap();
        assert!(session.project().show_grid == grid);
        assert_eq!(session.project().name, "My edit");
    }

    #[test]
    fn rejected_ai_checkpoint_changes_neither_project_nor_undo() {
        let mut session = session();
        let original = session.project().clone();
        let mut next = original.clone();
        next.show_grid = !next.show_grid;
        let rejected = session.commit_external_edit_with_checkpoint(
            original.revision,
            next,
            "AI inline edit",
            |candidate, label| {
                assert_eq!(candidate.revision, original.revision + 1);
                assert_eq!(label, "AI inline edit");
                Err(crate::Error("Checkpoint approval failed.".into()))
            },
        );
        assert!(rejected.is_err());
        assert_eq!(session.project(), &original);
        assert_eq!(session.history().position, 0);
        assert!(session.checkpoint_label().is_none());
        assert!(session.take_version_labels().is_empty());
    }

    #[test]
    fn history_labels_follow_native_steps_and_survive_save_undo_and_redo() {
        let mut session = session();
        session
            .execute(
                session.project().revision,
                Command::RenameProject { name: "One".into() },
            )
            .unwrap();
        session
            .execute(
                session.project().revision,
                Command::RenameProject { name: "Two".into() },
            )
            .unwrap();
        assert_eq!(
            session.history_entries().len(),
            2,
            "a burst has one authoritative label"
        );
        let first_label = session.history_entries()[1].label.clone();
        assert_eq!(session.checkpoint_label(), Some(first_label.as_str()));
        assert!(!first_label.is_empty());
        session.take_version_labels();
        session.undo().unwrap();
        assert_eq!(session.history().position, 0);
        assert_eq!(session.checkpoint_label(), Some("Undid a change"));
        assert_eq!(session.history_entries()[1].label, first_label);
        session.redo().unwrap();
        assert_eq!(session.history().position, 1);
        assert_eq!(session.checkpoint_label(), Some("Redid a change"));
        assert_eq!(session.history_entries()[1].label, first_label);
        session.undo().unwrap();
        session
            .execute(
                session.project().revision,
                Command::SetGrid { enabled: false },
            )
            .unwrap();
        assert_eq!(
            session.history_entries().len(),
            2,
            "a new edit replaces the abandoned redo label"
        );
        assert_ne!(session.history_entries()[1].label, first_label);
        assert!(!session.can_redo());
    }

    #[test]
    fn undo_restores_the_previous_canvas_placement() {
        let mut session = session();
        let page_id = session.project.home_page_id;
        let size_id = session.project().page(page_id).unwrap().base_size_id();
        let revision = session.project.revision;
        session
            .execute(
                revision,
                Command::SetCanvasLayout {
                    placements: vec![crate::model::CanvasPlacement {
                        page_id,
                        size_id,
                        x: 80.0,
                        y: 40.0,
                        kind: crate::model::BoundaryKind::Screen,
                    }],
                    reference: vec![],
                },
            )
            .unwrap();
        let placed = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .cloned()
            .unwrap();
        assert_eq!(placed.x, 80.0);
        assert_eq!(placed.y, 40.0);
        assert_eq!(placed.kind, crate::model::BoundaryKind::Screen);
        session.undo().unwrap();
        let undone = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .cloned()
            .unwrap();
        assert_eq!(undone.x, 0.0);
        assert_eq!(undone.kind, crate::model::BoundaryKind::Page);
        session.redo().unwrap();
        assert_eq!(
            session
                .project()
                .page(page_id)
                .unwrap()
                .size(size_id)
                .unwrap()
                .kind,
            crate::model::BoundaryKind::Screen
        );
    }

    #[test]
    fn reference_add_and_update_are_one_undo_step_each() {
        let mut session = session();
        let item = crate::model::ReferenceItem {
            id: uuid::Uuid::new_v4(),
            rect: crate::model::Rect {
                x: 40.0,
                y: -40.0,
                width: 200.0,
                height: 120.0,
            },
            kind: crate::model::ReferenceKind::Note {
                text: "reference".into(),
            },
        };
        let item_id = item.id;
        let position = session.history().position;
        session
            .execute(
                session.project().revision,
                Command::AddReferenceItem {
                    item,
                    picture_data_uri: None,
                },
            )
            .unwrap();
        assert_eq!(session.history().position, position + 1, "one history step");
        assert_eq!(session.project().reference.len(), 1);
        session.undo().unwrap();
        assert!(session.project().reference.is_empty());
        session.redo().unwrap();
        assert_eq!(session.project().reference.len(), 1);
        let position = session.history().position;
        session
            .execute(
                session.project().revision,
                Command::UpdateReferenceItem {
                    item_id,
                    rect: Some(crate::model::Rect {
                        x: 80.0,
                        y: -80.0,
                        width: 240.0,
                        height: 160.0,
                    }),
                    text: Some("edited reference".into()),
                    url: None,
                    title: None,
                    color: None,
                },
            )
            .unwrap();
        assert_eq!(session.history().position, position + 1, "one history step");
        assert_eq!(
            session.project().reference[0].kind,
            crate::model::ReferenceKind::Note {
                text: "edited reference".into()
            }
        );
        session.undo().unwrap();
        assert_eq!(
            session.project().reference[0].kind,
            crate::model::ReferenceKind::Note {
                text: "reference".into()
            }
        );
        assert_eq!(session.project().reference[0].rect.x, 40.0);
        let position = session.history().position;
        session
            .execute(
                session.project().revision,
                Command::RemoveReferenceItems { ids: vec![item_id] },
            )
            .unwrap();
        assert!(session.project().reference.is_empty());
        assert_eq!(session.history().position, position + 1, "one history step");
        session.undo().unwrap();
        assert_eq!(session.project().reference.len(), 1);
        assert_eq!(
            session.project().reference[0].kind,
            crate::model::ReferenceKind::Note {
                text: "reference".into()
            }
        );
    }

    #[test]
    fn rename_project_reuses_command_validation_and_history() {
        let mut fast = session();
        let original = fast.project.clone();
        for name in [
            "   ".to_string(),
            "x".repeat(crate::limits::MAX_NAME_CHARS + 1),
            "bad\0name".to_string(),
        ] {
            let expected = original
                .apply(
                    original.revision,
                    Command::RenameProject { name: name.clone() },
                )
                .unwrap_err();
            let actual = fast.rename_project(original.revision, name).unwrap_err();
            assert_eq!(actual.to_string(), expected.to_string());
            assert_eq!(fast.project(), &original);
            assert_eq!(fast.history().position, 0);
            assert!(!fast.can_undo());
        }

        fast.rename_project(original.revision, "  One  ".into())
            .unwrap();
        let mut ordinary = Session::new(original.clone()).unwrap();
        ordinary
            .execute(
                original.revision,
                Command::RenameProject {
                    name: "  One  ".into(),
                },
            )
            .unwrap();
        assert_eq!(fast.project(), ordinary.project());
        assert_eq!(fast.history().position, ordinary.history().position);
        assert_eq!(fast.project().name, "One");

        fast.undo().unwrap();
        assert_eq!(fast.project().name, original.name);
        fast.redo().unwrap();
        assert_eq!(fast.project().name, "One");
    }

    #[test]
    fn edits_under_the_step_gap_fold_into_one_history_step() {
        let mut session = session();
        let start = std::time::Instant::now();
        session.commit_or_merge_at(
            renamed(&session, "One"),
            key(),
            start,
            "Renamed the project",
        );
        session.commit_or_merge_at(
            renamed(&session, "Two"),
            key(),
            start + std::time::Duration::from_secs(5) - std::time::Duration::from_millis(1),
            "Renamed the project",
        );
        assert_eq!(
            session.history().position,
            1,
            "still the same history position"
        );
        assert_eq!(session.undo.len(), 1);
        assert_eq!(session.project.name, "Two");
    }

    #[test]
    fn edits_after_the_step_gap_start_a_new_history_step() {
        let mut session = session();
        let start = std::time::Instant::now();
        session.commit_or_merge_at(
            renamed(&session, "One"),
            key(),
            start,
            "Renamed the project",
        );
        let last = start + std::time::Duration::from_secs(4);
        session.commit_or_merge_at(renamed(&session, "Two"), key(), last, "Renamed the project");
        assert_eq!(session.history().position, 1);
        session.commit_or_merge_at(
            renamed(&session, "Three"),
            key(),
            last + std::time::Duration::from_secs(5) + std::time::Duration::from_millis(1),
            "Renamed the project",
        );
        assert_eq!(
            session.history().position,
            2,
            "a pause committed a new step"
        );
        assert_eq!(session.undo.len(), 2);
        session.undo().unwrap();
        assert_eq!(session.project.name, "Two");
    }

    #[test]
    fn apply_rename_patches_only_the_next_revision() {
        let mut mirror = session();
        let original = mirror.project.clone();
        let next = original.revision + 1;
        mirror.apply_rename(next, "Renamed".into()).unwrap();
        assert_eq!(mirror.project().name, "Renamed");
        assert_eq!(mirror.project().revision, next);
        assert_eq!(mirror.history().position, 0);
        assert!(!mirror.can_undo());

        let mut stale = Session::new(original.clone()).unwrap();
        assert!(stale.apply_rename(next + 1, "Stale".into()).is_err());
        assert_eq!(stale.project(), &original);
    }

    #[test]
    fn rapid_property_edits_coalesce_into_one_undo_step_per_property() {
        let mut session = session();
        let page_id = session.project().home_page_id;
        let mut text = crate::empty_element(
            crate::ElementKind::Text,
            crate::Rect {
                x: 10.,
                y: 10.,
                width: 200.,
                height: 40.,
            },
        );
        text.style.text_style.size = 24.0;
        text.style.text_style.letter_spacing = 0.0;
        let id = text.id;
        let rev = session.project().revision;
        session
            .execute(
                rev,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![text],
                    size_id: None,
                    picture_data_uri: None,
                },
            )
            .unwrap();
        let before_undo = session.undo.len();

        for size in [25.0, 26.0, 27.0, 28.0] {
            let rev = session.project().revision;
            let mut style = session.project().element(id).unwrap().1.style.clone();
            style.text_style.size = size;
            session
                .execute(
                    rev,
                    Command::UpdateElements {
                        page_id,
                        patches: vec![crate::ElementPatch {
                            id,
                            style: Some(style),
                            ..Default::default()
                        }],
                    },
                )
                .unwrap();
        }
        assert_eq!(
            session.undo.len(),
            before_undo + 1,
            "four rapid font size steps should merge into one undo entry"
        );

        let rev = session.project().revision;
        let mut style = session.project().element(id).unwrap().1.style.clone();
        style.text_style.letter_spacing = 2.0;
        session
            .execute(
                rev,
                Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id,
                        style: Some(style),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        assert_eq!(
            session.undo.len(),
            before_undo + 2,
            "editing a different property starts a new undo entry"
        );

        session.undo().unwrap();
        let elem = session.project().element(id).unwrap().1;
        assert_eq!(elem.style.text_style.letter_spacing, 0.0);
        assert_eq!(elem.style.text_style.size, 28.0);

        session.undo().unwrap();
        let elem = session.project().element(id).unwrap().1;
        assert_eq!(elem.style.text_style.size, 24.0);
    }

    #[test]
    fn consecutive_layout_modifier_actions_have_separate_undo_steps(){
        let mut session=session();
        let page_id=session.project().home_page_id;
        let size_id=session.project().page(page_id).unwrap().base_size_id();
        let id=uuid::Uuid::new_v4();
        let code=crate::PageCode{html:format!(r#"<main><div data-d="{id}" class="card"></div></main>"#),css:".card{width:50%;height:180px}".into(),js:String::new()};
        let command=|code|Command::EditBatch{commands:vec![Command::SetLayoutCode{page_id,size_id,code}],nudge:false};
        session.execute(session.project().revision,command(code.clone())).unwrap();
        let mut first=code.clone();
        crate::CascadeWriter::set_document_aspect_ratio(&mut first,id,1440.,crate::DocumentRatio::new(400.,180.).unwrap(),crate::RatioDriver::Width,None,None).unwrap();
        session.execute(session.project().revision,command(first.clone())).unwrap();
        let mut preset=first.clone();
        crate::CascadeWriter::set_document_aspect_ratio(&mut preset,id,1440.,crate::DocumentRatio::new(16.,9.).unwrap(),crate::RatioDriver::Width,None,None).unwrap();
        session.execute(session.project().revision,command(preset.clone())).unwrap();
        let mut removed=preset.clone();
        crate::CascadeWriter::remove_document_aspect_ratio(&mut removed,id,1440.,None).unwrap();
        session.execute(session.project().revision,command(removed.clone())).unwrap();
        assert_eq!(removed.css,code.css);
        session.undo().unwrap();
        assert_eq!(session.project().page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css,preset.css);
        session.undo().unwrap();
        assert_eq!(session.project().page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css,first.css);
        session.undo().unwrap();
        assert_eq!(session.project().page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css,code.css);
    }

    #[test]
    fn rapid_code_css_patches_coalesce_and_undo_restores_exact_prior_code() {
        let mut session = session();
        let page_id = session.project().home_page_id;
        let size_id = session.project().page(page_id).unwrap().base_size_id();
        let headline = uuid::Uuid::new_v4().to_string();
        let rev = session.project().revision;
        session
            .execute(
                rev,
                Command::InsertLayoutCodeElement {
                    page_id,
                    size_id,
                    parent_id: None,
                    element_id: headline.clone(),
                    tag: "h1".into(),
                    text: "Hello".into(),
                    rect: crate::Rect {
                        x: 20.,
                        y: 30.,
                        width: 300.,
                        height: 48.,
                    },
                },
            )
            .unwrap();
        let before_code = session
            .project()
            .page(page_id)
            .unwrap()
            .base_size()
            .code().map(|source| source.as_ref())
            .cloned()
            .unwrap();
        let before_undo = session.undo.len();

        for px in ["25px", "26px", "27px", "28px"] {
            let rev = session.project().revision;
            let mut decls = std::collections::BTreeMap::new();
            decls.insert("font-size".into(), Some(px.into()));
            session
                .execute(
                    rev,
                    Command::PatchLayoutCss {
                        page_id,
                        size_id,
                        selector_id: headline.clone(),
                        breakpoint_max_width: None,
                        declarations: decls,
                    },
                )
                .unwrap();
        }
        assert_eq!(
            session.undo.len(),
            before_undo + 1,
            "four rapid PatchLayoutCss font-size updates coalesce into one undo step"
        );
        let after_code = session
            .project()
            .page(page_id)
            .unwrap()
            .base_size()
            .code()
            .unwrap();
        assert_eq!(
            crate::read_managed_css(&after_code.css, &headline, None)
                .get("font-size")
                .map(String::as_str),
            Some("28px")
        );

        session.undo().unwrap();
        assert_eq!(
            session
                .project()
                .page(page_id)
                .unwrap()
                .base_size()
                .code().map(|source| source.as_ref()),
            Some(&before_code),
            "Ctrl+Z restores exact prior HTML/CSS bytes"
        );
    }

    fn independent_fixture() -> (Project, uuid::Uuid, [uuid::Uuid; 2], [uuid::Uuid; 2]) {
        let mut project = Project::untitled(
            "Independent web layouts".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page = &mut project.pages[0];
        page.sizes.remove(1); // Desktop and Phone.
        let page_id = page.id;
        let mut sizes = [uuid::Uuid::nil(); 2];
        let mut layers = sizes;
        for (i, size) in page.sizes.iter_mut().enumerate() {
            let element = crate::empty_element(
                crate::ElementKind::Box,
                crate::Rect {
                    x: i as f64 * 100.,
                    y: 40.,
                    width: 50.,
                    height: 60.,
                },
            );
            sizes[i] = size.id;
            layers[i] = element.id;
            size.replace_file_code(Some((crate::PageCode {
                html: format!("<main data-d=\"{}\">Layout {i}</main>", element.id),
                css: format!("[data-d=\"{}\"] {{ color: red; }}", element.id),
                js: format!("document.querySelector('[data-d=\"{}\"]');", element.id),
            }).into()));
            size.legacy_elements_mut().push(element);
        }
        project.validate().unwrap();
        (project, page_id, sizes, layers)
    }

    #[test]
    fn a_request_lock_preserves_authored_art_without_blocking_another_layer() {
        let (mut project, page, [desktop, _], [target, _]) = independent_fixture();
        let other = uuid::Uuid::new_v4();
        let code = project.pages[0].size_mut(desktop).unwrap().code_mut().unwrap();
        code.html.push_str(&format!("<aside data-d=\"{other}\">Other artwork</aside>"));
        let mut session = Session::adopt(project).unwrap();
        let lease = std::sync::Arc::new(crate::RequestLayerLock::new(page, desktop));
        assert_eq!(lease.add(session.project(), &[target]), vec![target]);
        session.protect_request_layers(&lease);
        let style = |id: uuid::Uuid| Command::PatchLayoutCss {
            page_id: page, size_id: desktop, selector_id: id.to_string(),
            breakpoint_max_width: None,
            declarations: [("color".into(), Some("blue".into()))].into(),
        };
        let before = session.project().clone();
        assert!(session.execute(before.revision, style(target)).is_err());
        assert_eq!(session.project(), &before);
        let prepared = session.prepare_editor_edit(before.revision, style(other), None).unwrap();
        assert!(prepared.candidate().unwrap().pages[0].size(desktop).unwrap().document_source().is_none());
        assert_eq!(session.project(), &before);
        session.commit_prepared_editor_edit(prepared).unwrap();
        assert!(session.project().pages[0].size(desktop).unwrap().document_source().is_none());
        session.undo().unwrap();
        assert_eq!(session.project().pages, before.pages);
        let mut raw = before.pages[0].size(desktop).unwrap().code().map(|source| source.as_ref()).cloned().unwrap();
        raw.css.push_str("main { opacity: 0; }");
        let command = Command::SetLayoutCode { page_id: page, size_id: desktop, code: raw };
        assert!(session.execute(session.project().revision, command.clone()).is_err());
        drop(lease);
        session.execute(session.project().revision, command).unwrap();
        let revision = session.project().revision;
        let prepared = session.prepare_editor_edit(revision, style(other), None).unwrap();
        assert!(prepared.candidate().unwrap().pages[0].size(desktop).unwrap().document_source().is_some());
        assert_eq!(session.project().revision, revision);
        session.commit_prepared_editor_edit(prepared).unwrap();
        assert!(session.project().pages[0].size(desktop).unwrap().document_source().is_some());
    }

    #[test]
    fn source_request_locks_dom_descendants_without_blocking_an_unrelated_root() {
        use crate::{Appearance, PageCode, Viewport};
        let mut project = Project::new("Scoped source request".into(),
            Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let root = uuid::Uuid::new_v4();
        let child = uuid::Uuid::new_v4();
        let unrelated = uuid::Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<main><section data-d="{root}"><span data-d="{child}">Protected</span></section><p data-d="{unrelated}">Outside</p></main>"#),
            ..Default::default()
        }.into()));
        let mut session = Session::new(project).unwrap();
        let lock = std::sync::Arc::new(crate::RequestLayerLock::new(page, size));
        assert_eq!(lock.add(session.project(), &[root]), vec![root]);
        session.protect_request_layers(&lock);
        let change = |id| Command::UpdateElements { page_id: page, patches: vec![crate::ElementPatch {
            id, size_id: Some(size), text: Some("Changed".into()), ..Default::default()
        }] };
        assert!(session.execute(0, change(child)).is_err());
        assert_eq!(session.project().revision, 0);
        assert_eq!(session.last_work().project_clones, 0);
        session.execute(0, change(unrelated)).unwrap();
        assert_eq!(crate::document_layer_projection(session.project(), page, size, unrelated).unwrap().text, "Changed");
        drop(lock);
        session.execute(session.project().revision, change(child)).unwrap();
        assert_eq!(crate::document_layer_projection(session.project(), page, size, child).unwrap().text, "Changed");
    }

    #[test]
    fn request_lock_rejects_locked_and_descendant_layer_commands_before_cloning_project() {
        let (mut project, page, [desktop, _], [hero, _]) = independent_fixture();
        let sibling = uuid::Uuid::new_v4();
        let mut sibling_el = project.element(hero).unwrap().1.clone();
        sibling_el.id = sibling;
        sibling_el.name = Some("Unlocked sibling".into());
        let locked_child = uuid::Uuid::new_v4();
        let group_id = uuid::Uuid::new_v4();
        let mut child_el = project.element(hero).unwrap().1.clone();
        child_el.id = locked_child;
        child_el.name = Some("Locked child".into());
        let mut group_el = project.element(hero).unwrap().1.clone();
        group_el.id = group_id;
        group_el.name = Some("Group G".into());
        group_el.kind = crate::ElementKind::Box;
        group_el.children = vec![child_el];
        let elements = project.pages[0].size_mut(desktop).unwrap().legacy_elements_mut();
        elements.push(sibling_el);
        elements.push(group_el);
        project.validate().unwrap();

        let mut session = Session::adopt(project).unwrap();
        let lease = std::sync::Arc::new(crate::RequestLayerLock::new(page, desktop));
        lease.add(session.project(), &[hero, locked_child]);
        session.protect_request_layers(&lease);

        let rev = session.project().revision;
        let locked_commands = vec![
            Command::RemoveElements { page_id: page, ids: vec![group_id] },
            Command::GroupElements { page_id: page, ids: vec![hero, sibling] },
            Command::UngroupElements { page_id: page, id: group_id },
            Command::ConvertLayoutLayer {
                page_id: page,
                size_id: desktop,
                id: hero,
                kind: crate::ElementKind::Box,
                image: None,
            },
            Command::UpdateElementSemantics {
                page_id: page,
                size_id: desktop,
                element_id: hero,
                html_tag: Some(Some("section".into())),
                alt_text: None,
                link_new_tab: None,
            },
            Command::ElementToReference {
                page_id: page,
                element_id: hero,
                rect: crate::Rect { x: 10., y: 10., width: 80., height: 40. },
                size_id: Some(desktop),
            },
            Command::RestoreAuthoredCut {
                page_id: page,
                size_id: desktop,
                initialize_empty_layout: false,
                logical_groups: Default::default(),
                dormant_layers: Default::default(),
                private_layer_metadata: Default::default(),
                html: crate::CodeDraft {
                    expected: String::new(),
                    text: format!(r#"<div data-d="{locked_child}">x</div>"#),
                },
                css: None,
                js: None,
                insertions: vec![],
                pictures: Default::default(),
            },
            Command::DeleteItems {
                elements: vec![(page, group_id)],
                reference_ids: vec![],
                pointer_ids: vec![],
                request_ids: vec![],
                page_ids: vec![],
                size_ids: vec![],
                linked_ids: vec![],
            },
        ];

        for cmd in locked_commands {
            let err = session.execute(rev, cmd).unwrap_err();
            assert!(
                err.to_string().contains("AI is editing this layer"),
                "expected LOCKED error, got {err}"
            );
            assert_eq!(session.project().revision, rev);
            assert_eq!(session.last_work().project_clones, 0);
        }

        // Sibling unlocked layer still succeeds while lock is held.
        session
            .execute(
                rev,
                Command::UpdateElementSemantics {
                    page_id: page,
                    size_id: desktop,
                    element_id: sibling,
                    html_tag: Some(Some("article".into())),
                    alt_text: None,
                    link_new_tab: None,
                },
            )
            .unwrap();
        assert!(session.project().revision > rev);
    }

    #[test]
    fn layout_geometry_receipt_is_local_atomic_and_reversible() {
        let (mut project, page, [desktop, phone], [hero, _]) = independent_fixture();
        // A model slot takes its geometry from the model; unlike an authored
        // DOM hook it can round-trip through a rectangle-only receipt.
        project.pages[0]
            .size_mut(desktop)
            .unwrap()
            .code_mut()
            .unwrap()
            .html =
            format!(r#"<main><template data-desegnos-model data-d="{hero}"></template></main>"#);
        let phone_bytes =
            serde_json::to_vec(project.page(page).unwrap().size(phone).unwrap()).unwrap();
        let bytes_at = |project: &Project, size| {
            serde_json::to_vec(project.page(page).unwrap().size(size).unwrap()).unwrap()
        };
        let prior = bytes_at(&project, desktop);
        let rect = crate::Rect {
            x: 30.,
            ..project.element(hero).unwrap().1.rect
        };
        let command = Command::UpdateElements {
            page_id: page,
            patches: vec![crate::ElementPatch {
                id: hero,
                size_id: Some(desktop),
                rect: Some(rect),
                ..Default::default()
            }],
        };
        let mut session = Session::new(project.clone()).unwrap();
        let full = project.apply(project.revision, command.clone()).unwrap();
        let delta = session
            .execute_with_geometry_delta(project.revision, command, Some(page))
            .unwrap()
            .unwrap();
        assert_eq!(session.project(), &full);
        assert_eq!(session.last_work().project_clones, 0);
        assert_eq!(session.history().position, 1);
        assert_eq!(delta.size_id, desktop);
        assert_eq!(bytes_at(session.project(), phone), phone_bytes);

        let mut wire = serde_json::to_value(&delta).unwrap();
        wire["sizeId"] = serde_json::to_value(phone).unwrap();
        let mut mirror = Session::new(project.clone()).unwrap();
        assert!(
            mirror
                .apply_geometry_delta(serde_json::from_value(wire).unwrap())
                .is_err()
        );
        assert_eq!(mirror.project(), &project);
        let wire = serde_json::to_vec(&delta).unwrap();
        mirror.apply_geometry_delta(delta).unwrap();
        assert_eq!(mirror.project(), session.project());
        assert!(
            mirror
                .apply_geometry_delta(serde_json::from_slice(&wire).unwrap())
                .is_err()
        );

        mirror
            .apply_geometry_delta(session.undo_with_geometry_delta().unwrap().unwrap())
            .unwrap();
        assert_eq!(bytes_at(session.project(), desktop), prior);
        assert_eq!(bytes_at(session.project(), phone), phone_bytes);
        assert_eq!(mirror.project(), session.project());
        mirror
            .apply_geometry_delta(session.redo_with_geometry_delta().unwrap().unwrap())
            .unwrap();
        assert_eq!(mirror.project(), session.project());
        assert_eq!(bytes_at(session.project(), phone), phone_bytes);
    }

    #[test]
    fn moving_authored_hook_requires_a_full_receipt_and_undo_restores_its_css() {
        let (project, page, [desktop, phone], [hero, _]) = independent_fixture();
        let command = Command::UpdateElements {
            page_id: page,
            patches: vec![crate::ElementPatch {
                id: hero,
                size_id: Some(desktop),
                rect: Some(crate::Rect {
                    x: 30.,
                    ..project.element(hero).unwrap().1.rect
                }),
                ..Default::default()
            }],
        };
        let mut session = Session::new(project.clone()).unwrap();
        let expected = project.apply(project.revision, command.clone()).unwrap();
        assert!(
            session
                .execute_with_geometry_delta(project.revision, command, Some(page))
                .unwrap()
                .is_none()
        );
        assert_eq!(session.project(), &expected);
        let before = project.page(page).unwrap();
        let after = session.project().page(page).unwrap();
        assert_eq!(after.size(phone), before.size(phone));
        let before_css = &before.size(desktop).unwrap().code().unwrap().css;
        let after_css = &after.size(desktop).unwrap().code().unwrap().css;
        assert!(
            (after_css.starts_with(before_css) || after_css.contains(&hero.to_string()))
                && (after_css.contains("translate:30px 0px")
                    || after_css.contains("translate: 30px 0px"))
        );
        session.undo().unwrap();
        assert_eq!(session.project().page(page).unwrap(), before);
        session.redo().unwrap();
        assert_eq!(
            session.project().page(page).unwrap(),
            expected.page(page).unwrap()
        );
    }

    #[test]
    fn layout_ownership_guards_structural_and_code_edits_and_duplication() {
        let (project, page, [desktop, phone], [hero, phone_hero]) = independent_fixture();
        let mut session = Session::new(project.clone()).unwrap();
        let execute =
            |session: &mut Session, command| session.execute(session.project().revision, command);
        let mobile = project.page(page).unwrap().size(phone).unwrap().clone();
        let edited = crate::empty_element(
            crate::ElementKind::Box,
            project.element(hero).unwrap().1.rect,
        );
        let added = edited.id;
        execute(
            &mut session,
            Command::InsertElements {
                page_id: page,
                size_id: Some(desktop),
                parent_id: None,
                index: 1,
                elements: vec![edited],
                picture_data_uri: None,
            },
        )
        .unwrap();
        let before = session.project().clone();
        assert!(
            execute(
                &mut session,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![
                        crate::ElementPatch {
                            id: added,
                            size_id: Some(desktop),
                            visible: Some(false),
                            ..Default::default()
                        },
                        crate::ElementPatch {
                            id: phone_hero,
                            size_id: Some(desktop),
                            visible: Some(false),
                            ..Default::default()
                        },
                    ]
                }
            )
            .is_err()
        );
        assert_eq!(session.project(), &before);
        assert!(
            execute(
                &mut session,
                Command::GroupElements {
                    page_id: page,
                    ids: vec![hero, phone_hero]
                }
            )
            .is_err()
        );
        assert!(
            execute(
                &mut session,
                Command::LinkElements {
                    ids: vec![hero, phone_hero],
                    source_id: Some(hero)
                }
            )
            .is_err()
        );
        assert_eq!(session.project(), &before);
        let added_rect = session.project().element(added).unwrap().1.rect;
        execute(
            &mut session,
            Command::MoveElements {
                moves: vec![crate::ElementMove {
                    id: added,
                    to_page_id: page,
                    to_parent_id: None,
                    size_id: Some(desktop),
                    index: 0,
                    rect: added_rect,
                }],
            },
        )
        .unwrap();
        let document = session.project().page(page).unwrap();
        assert_eq!(
            document
                .size(desktop)
                .unwrap()
                .elements()
                .iter()
                .map(|layer| layer.id)
                .collect::<Vec<_>>(),
            [added, hero]
        );
        assert_eq!(document.size(phone), Some(&mobile));
        execute(
            &mut session,
            Command::RemoveElements {
                page_id: page,
                ids: vec![added],
            },
        )
        .unwrap();
        let mut code = session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code().map(|source| source.as_ref())
            .cloned()
            .unwrap();
        code.css.push_str("p { display: block; }");
        execute(
            &mut session,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code,
            },
        )
        .unwrap();
        let mut target = session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .clone();
        target.id = uuid::Uuid::new_v4();
        target.label = "Copy".into();
        let id = target.id;
        let source_before = session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .clone();
        execute(
            &mut session,
            Command::DuplicatePageSize {
                page_id: page,
                source_size_id: desktop,
                size: target,
                moves: vec![],
                reference: vec![],
            },
        )
        .unwrap();
        let document = session.project().page(page).unwrap();
        assert_eq!(document.size(desktop), Some(&source_before));
        assert_eq!(document.size(phone), Some(&mobile));
        let duplicated = document.size(id).unwrap();
        assert!(source_before.document_source().is_some());
        assert!(duplicated.elements().is_empty());
        let index = duplicated.document_source().unwrap().layer_index().unwrap();
        let [copy_id] = index.roots() else { panic!("duplicated document should own one root") };
        let copy_id = *copy_id;
        assert_ne!(copy_id, hero);
        assert_ne!(copy_id, phone_hero);
        let duplication_code = duplicated.code().unwrap();
        for source in [
            &duplication_code.html,
            &duplication_code.css,
            &duplication_code.js,
        ] {
            assert!(source.contains(&copy_id.to_string()) && !source.contains(&hero.to_string()));
        }
        execute(
            &mut session,
            Command::RemoveElements {
                page_id: page,
                ids: vec![copy_id],
            },
        )
        .unwrap();
        assert_eq!(
            session.project().page(page).unwrap().size(desktop),
            Some(&source_before)
        );
        assert_eq!(
            session.project().page(page).unwrap().size(phone),
            Some(&mobile)
        );
    }

    #[test]
    fn a_deliberate_cross_layout_move_requires_the_destination_layout() {
        let (mut project, page, [desktop, phone], [hero, phone_hero]) = independent_fixture();
        *project.pages[0]
            .size_mut(desktop)
            .unwrap()
            .code_mut()
            .unwrap() = crate::PageCode {
            html: format!(
                r#"<main><template data-desegnos-model data-d="{hero}"></template></main>"#
            ),
            css: String::new(),
            js: String::new(),
        }
        .into();
        let mut session = Session::new(project.clone()).unwrap();
        let rect = project.element(hero).unwrap().1.rect;
        let command = |size_id| Command::MoveElements {
            moves: vec![crate::ElementMove {
                id: hero,
                to_page_id: page,
                to_parent_id: None,
                size_id,
                index: 1,
                rect,
            }],
        };
        let revision = session.project().revision;
        session.execute(revision, command(None)).unwrap();
        assert_eq!(
            session.project().element_with_size(hero).unwrap().1.id,
            desktop
        );
        let revision = session.project().revision;
        session.execute(revision, command(Some(phone))).unwrap();
        assert_eq!(
            session.project().element_with_size(hero).unwrap().1.id,
            phone
        );
        assert!(
            session
                .project()
                .page(page)
                .unwrap()
                .size(desktop)
                .unwrap()
                .elements()
                .is_empty()
        );
        assert_eq!(
            session
                .project()
                .element_with_size(phone_hero)
                .unwrap()
                .1
                .id,
            phone
        );
        let page_after = session.project().page(page).unwrap();
        assert!(
            !page_after
                .size(desktop)
                .unwrap()
                .code()
                .unwrap()
                .html
                .contains(&hero.to_string())
        );
        assert!(
            page_after
                .size(phone)
                .unwrap()
                .code()
                .unwrap()
                .html
                .contains(&hero.to_string())
        );
        session.undo().unwrap();
        assert_eq!(
            session.project().page(page).unwrap().sizes,
            project.page(page).unwrap().sizes
        );
    }

    #[test]
    fn moving_authored_markup_to_another_layout_refuses_without_mutation() {
        let (project, page, [_, phone], [hero, _]) = independent_fixture();
        let mut session = Session::new(project.clone()).unwrap();
        let error = session
            .execute(
                project.revision,
                Command::MoveElements {
                    moves: vec![crate::ElementMove {
                        id: hero,
                        to_page_id: page,
                        to_parent_id: None,
                        size_id: Some(phone),
                        index: 1,
                        rect: project.element(hero).unwrap().1.rect,
                    }],
                },
            )
            .unwrap_err();
        assert!(error.to_string().contains("authored markup or code"));
        assert_eq!(session.project(), &project);
        assert_eq!(session.history().position, 0);
    }

    #[test]
    fn duplicate_model_template_hooks_reject_on_compact_rect_edit_without_advancing_revision() {
        let mut project = Project::untitled(
            "DupHooks".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.page(page_id).unwrap().base_size_id();
        let el = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 20.0,
                y: 20.0,
                width: 100.0,
                height: 60.0,
            },
        );
        let id = el.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(el);
        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                "<div class=\"desegnos-page\">\
                 <template data-desegnos-model data-d=\"{id}\"></template>\
                 <template data-desegnos-model data-d=\"{id}\"></template>\
                 </div>"
            ),
            css: String::new(),
            js: String::new(),
        }).into()));

        let mut session = Session::new(project.clone()).unwrap();
        let start_rev = session.project().revision;
        let next_rect = crate::Rect {
            x: 80.0,
            y: 40.0,
            width: 100.0,
            height: 60.0,
        };
        let err = session
            .execute(
                start_rev,
                Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id,
                        size_id: Some(size_id),
                        rect: Some(next_rect),
                        ..Default::default()
                    }],
                },
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("more than one HTML element"),
            "expected duplicate hook error, got: {err}"
        );
        assert_eq!(session.project().revision, start_rev);
        assert_eq!(session.project(), &project);
    }

    #[test]
    fn layout_rects_drag_caches_picture_scan_and_html_hook_parse_across_frames() {
        let mut project = Project::new(
            "CachedDrag".into(),
            crate::Viewport {
                width: 1280,
                height: 720,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;

        let pic_id = uuid::Uuid::new_v4();
        let pic_data = crate::PictureData::from_bytes(
            "image/svg+xml",
            b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>".to_vec(),
        )
        .unwrap();
        project.pictures.insert(pic_id, pic_data);

        let mut img = crate::empty_element(
            crate::ElementKind::Image,
            crate::Rect {
                x: 20.0,
                y: 20.0,
                width: 100.0,
                height: 60.0,
            },
        );
        img.image = Some(pic_id);
        let id = img.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(img);
        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                "<main><template data-d=\"{id}\" {}></template></main>",
                crate::code_index::MODEL_SLOT
            ),
            css: String::new(),
            js: String::new(),
        }).into()));

        let mut session = Session::adopt(project).unwrap();
        for step in 1..=5 {
            let rev = session.project().revision;
            session
                .execute(
                    rev,
                    Command::UpdateElements {
                        page_id,
                        patches: vec![crate::ElementPatch {
                            id,
                            size_id: Some(size_id),
                            rect: Some(crate::Rect {
                                x: 20.0 + f64::from(step) * 10.0,
                                y: 20.0,
                                width: 100.0,
                                height: 60.0,
                            }),
                            ..Default::default()
                        }],
                    },
                )
                .unwrap();
            assert_eq!(session.last_work().project_clones, 0);
        }
        assert_eq!(session.layout_rects_cache.picture_scans, 1);
        assert_eq!(session.layout_rects_cache.html_parses, 1);
    }
}

fn collect_authored_or_duplicate_hooks(html: &str) -> std::collections::HashSet<uuid::Uuid> {
    let doc = dom_query::Document::from(html);
    let mut seen_model = std::collections::HashSet::new();
    let mut authored_or_duplicate = std::collections::HashSet::new();
    for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
        let is_model_slot = node.node_name().as_deref() == Some("template")
            && node.attr(crate::code_index::MODEL_SLOT).is_some();
        let mut matched = [None, None];
        let mut count = 0;
        for attr in ["data-d", "data-desegnos-id"] {
            if let Some(id) = node.attr(attr).and_then(|raw| uuid::Uuid::parse_str(&raw).ok())
                && !matched[..count].contains(&Some(id))
            {
                matched[count] = Some(id);
                count += 1;
            }
        }
        for id in matched.into_iter().take(count).flatten() {
            if !is_model_slot || !seen_model.insert(id) {
                authored_or_duplicate.insert(id);
            }
        }
    }
    authored_or_duplicate
}
