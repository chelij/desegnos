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
    pub responsive_layouts: usize,
    pub changed_layers: usize,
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
    Snapshot(Project, Option<uuid::Uuid>),
    Change(crate::journal::ReversibleChange),
    Responsive(crate::journal::ResponsiveChange),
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
        })
    }
    pub fn project(&self) -> &Project {
        &self.project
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
        self.execute_with_geometry_delta(revision, command, None).map(|_| ())
    }

    pub fn execute_with_geometry_delta(
        &mut self,
        revision: u64,
        command: Command,
        delta_page: Option<uuid::Uuid>,
    ) -> Result<Option<crate::GeometryDelta>> {
        self.assert_revision(revision)?;
        self.last_work = ExecutionWork::default();
        let command = match command {
            Command::RenameProject { name } => {
                return self.rename_project(revision, name).map(|_| None);
            }
            command => command,
        };
        let policy = command.history(&self.project);
        if policy.burst.is_none()
            && let Some(change) = crate::journal::ReversibleChange::plan(&self.project, &command)
        {
            return self.execute_reversible(change, delta_page, policy.label);
        }
        if policy.burst.is_none()
            && let Some(plan) = crate::journal::ResponsivePlan::plan(&self.project, &command)
        {
            return self.execute_responsive(plan, delta_page, policy.label);
        }
        let tagged_geometry = policy.burst.is_none()
            && delta_page.is_some()
            && command.geometry_page() == delta_page;
        self.last_work.project_clones = 1;
        let candidate = self.project.apply(self.project.revision, command)?;
        if candidate.revision == self.project.revision {
            return Ok(None);
        }
        let delta = delta_page
            .and_then(|page| crate::GeometryDelta::between(page, &self.project, &candidate));
        if tagged_geometry && let Some(receipt) = delta.as_ref().filter(|delta| delta.is_dense()) {
            self.commit_snapshot(candidate, policy.label, Some(receipt.page_id));
        } else {
            self.commit_or_merge_at(
                candidate,
                policy.burst,
                std::time::Instant::now(),
                policy.label,
            );
        }
        Ok(delta)
    }

    fn execute_reversible(
        &mut self,
        change: crate::journal::ReversibleChange,
        delta_page: Option<uuid::Uuid>,
        label: &str,
    ) -> Result<Option<crate::GeometryDelta>> {
        let previous_revision = self.project.revision;
        let revision = next_revision(previous_revision)?;
        change.apply(&mut self.project, true)?;
        self.project.revision = revision;
        if let Err(error) = self.project.validate() {
            self.project.revision = previous_revision;
            let _ = change.apply(&mut self.project, false);
            return Err(error);
        }
        let delta = (delta_page == Some(change.page_id)).then(|| {
            let index = change.changes_geometry().then_some(change.index);
            crate::GeometryDelta::single(
                self.project.id,
                previous_revision,
                revision,
                change.page_id,
                index,
                change.after.clone(),
            )
        });
        self.last_work.changed_layers = usize::from(change.changes_geometry());
        self.commit_step(HistoryStep::Change(change), label);
        Ok(delta)
    }

    fn execute_responsive(
        &mut self,
        plan: crate::journal::ResponsivePlan,
        delta_page: Option<uuid::Uuid>,
        label: &str,
    ) -> Result<Option<crate::GeometryDelta>> {
        let previous_revision = self.project.revision;
        let revision = next_revision(previous_revision)?;
        let (change, delta) =
            plan.commit(&mut self.project, previous_revision, revision, delta_page)?;
        self.last_work.responsive_layouts = change.layouts();
        self.last_work.changed_layers = change.changed_layers();
        self.commit_step(HistoryStep::Responsive(change), label);
        Ok(delta)
    }

    pub fn apply_geometry_delta(&mut self, delta: crate::GeometryDelta) -> Result<()> {
        delta.apply(&mut self.project)?;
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
        let next = crate::generation_apply::apply_generation_output(
            &self.project,
            snapshot,
            candidate,
            accepted_decision_indices,
            generated_pictures,
        )?;
        if next.revision == self.project.revision {
            return Ok(());
        }

        self.commit(next, "AI updated layers");
        Ok(())
    }

    pub fn commit_external_edit(
        &mut self,
        revision: u64,
        mut next: Project,
        label: &str,
    ) -> Result<()> {
        self.assert_revision(revision)?;
        next.revision = next_revision(revision)?;
        next.prune_picture_store()?;
        next.validate()?;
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
        dense_page: Option<uuid::Uuid>,
    ) {
        self.record_history_step(label);
        self.set_user_floor(candidate.revision);
        self.undo.push(HistoryStep::Snapshot(
            std::mem::replace(&mut self.project, candidate),
            dense_page,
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
        let apply_step = |step: &HistoryStep, project: &mut Project, forward: bool| match step {
            HistoryStep::Change(change) => change.apply(project, forward),
            HistoryStep::Responsive(change) => change.apply(project, forward),
            HistoryStep::Snapshot(..) => unreachable!("snapshot steps do not use the journal path"),
        };
        let mut delta = None;
        let step = match step {
            HistoryStep::Snapshot(mut candidate, dense_page) => {
                candidate.revision = next_revision(self.project.revision)?;
                candidate.carry_metadata(&self.project, transition);
                candidate.validate()?;
                if include_delta
                    && let Some(page_id) = dense_page
                {
                    delta = crate::GeometryDelta::between(page_id, &self.project, &candidate)
                        .filter(crate::GeometryDelta::is_dense);
                }
                self.finish_history_move(undo, candidate.revision);
                let previous = std::mem::replace(&mut self.project, candidate);
                HistoryStep::Snapshot(previous, dense_page)
            }
            step @ (HistoryStep::Change(_) | HistoryStep::Responsive(_)) => {
                let previous_revision = self.project.revision;
                let revision = next_revision(previous_revision)?;
                let has_generation_metadata = self.project.latest_generation.is_some()
                    || !self.project.applied_job_ids.is_empty();
                if has_generation_metadata {
                    let mut candidate = self.project.clone();
                    candidate.revision = revision;
                    apply_step(&step, &mut candidate, !undo)?;
                    candidate.carry_metadata(&self.project, transition);
                    candidate.validate()?;
                    self.project = candidate;
                } else {
                    apply_step(&step, &mut self.project, !undo)?;
                    self.project.revision = revision;
                    if let Err(error) = self.project.validate() {
                        self.project.revision = previous_revision;
                        let _ = apply_step(&step, &mut self.project, undo);
                        return Err(error);
                    }
                }
                if include_delta && !has_generation_metadata {
                    delta = match &step {
                        HistoryStep::Change(change) => Some(crate::GeometryDelta::single(
                            self.project.id,
                            previous_revision,
                            revision,
                            change.page_id,
                            change.changes_geometry().then_some(change.index),
                            if undo {
                                change.before.clone()
                            } else {
                                change.after.clone()
                            },
                        )),
                        HistoryStep::Responsive(change) => {
                            let page_elements = self
                                .project
                                .page(change.page_id())
                                .map_or(0, |page| page.elements.len());
                            let limit = (page_elements / 4).clamp(1, 64);
                            change.geometry_delta(
                                self.project.id,
                                previous_revision,
                                revision,
                                !undo,
                                limit,
                            )
                        }
                        HistoryStep::Snapshot(..) => None,
                    };
                }
                self.finish_history_move(undo, revision);
                step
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
        let mut candidate = project;
        candidate.keep_one_request_per_layer();
        candidate.revision = crate::session::next_revision(self.project.revision)?;
        candidate.carry_metadata(&self.project, HistoryTransition::Restore);
        candidate.validate()?;
        self.commit(candidate, "Restored a version");
        Ok(())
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
        session.commit_external_edit(revision, merged, "AI inline edit").unwrap();

        session.execute(revision, Command::RenameProject { name: "My edit".into() }).unwrap();
        assert!(session.project().show_grid == grid);
        assert_eq!(session.project().name, "My edit");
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
                Command::RenameProject { name: "  One  ".into() },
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
            let mut style = session.project().page(page_id).unwrap().elements[0]
                .style
                .clone();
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
        let mut style = session.project().page(page_id).unwrap().elements[0]
            .style
            .clone();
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
        let elem = &session.project().page(page_id).unwrap().elements[0];
        assert_eq!(elem.style.text_style.letter_spacing, 0.0);
        assert_eq!(elem.style.text_style.size, 28.0);

        session.undo().unwrap();
        let elem = &session.project().page(page_id).unwrap().elements[0];
        assert_eq!(elem.style.text_style.size, 24.0);
    }

    #[test]
    fn rapid_code_css_patches_coalesce_and_undo_restores_exact_prior_code() {
        let mut session = session();
        let page_id = session.project().home_page_id;
        let rev = session.project().revision;
        session
            .execute(
                rev,
                Command::InsertCodeElement {
                    page_id,
                    parent_id: None,
                    element_id: "headline".into(),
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
        let before_code = session.project().page(page_id).unwrap().code.clone().unwrap();
        let before_undo = session.undo.len();

        for px in ["25px", "26px", "27px", "28px"] {
            let rev = session.project().revision;
            let mut decls = std::collections::BTreeMap::new();
            decls.insert("font-size".into(), Some(px.into()));
            session
                .execute(
                    rev,
                    Command::PatchPageCss {
                        page_id,
                        selector_id: "headline".into(),
                        breakpoint_max_width: None,
                        declarations: decls,
                    },
                )
                .unwrap();
        }
        assert_eq!(
            session.undo.len(),
            before_undo + 1,
            "four rapid PatchPageCss font-size updates coalesce into one undo step"
        );
        let after_code = session.project().page(page_id).unwrap().code.as_ref().unwrap();
        assert_eq!(
            crate::read_managed_css(&after_code.css, "headline", None)
                .get("font-size")
                .map(String::as_str),
            Some("28px")
        );

        session.undo().unwrap();
        assert_eq!(
            session.project().page(page_id).unwrap().code.as_ref(),
            Some(&before_code),
            "Ctrl+Z restores exact prior HTML/CSS bytes"
        );
    }
}
