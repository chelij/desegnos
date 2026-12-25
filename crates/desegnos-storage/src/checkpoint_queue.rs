use crate::{FileStamp, ProjectDatabase, io};
use desegnos_core::{Error, Project, Result};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const MAX_CHECKPOINTS: usize = 3;
const SNAPSHOT_BUDGET: usize = 32 * 1024 * 1024;
const RETRY_INTERVAL: Duration = Duration::from_millis(400);

struct Checkpoint {
    project: Project,
    stamp: FileStamp,
    label: String,
    edited_at: i64,
    base_bytes: usize,
}

struct Autosave {
    project: Project,
    edited_at: i64,
    base_bytes: usize,
}

enum WorkItem {
    Checkpoint(Arc<Checkpoint>),
    Autosave(Arc<Autosave>),
}

#[derive(Default)]
struct State {
    pending: VecDeque<Arc<Checkpoint>>,
    pending_autosave: Option<Arc<Autosave>>,
    in_flight_autosave: bool,
    persisted_revision: Option<u64>,
    retry: Option<(String, Instant)>,
    stopped: bool,
}

impl State {
    fn queued_bytes_with(&self, candidate: Option<(&Project, usize)>) -> usize {
        let mut total = self
            .pending
            .iter()
            .fold(0usize, |acc, job| acc.saturating_add(job.base_bytes));
        let mut seen_pictures = HashSet::<(usize, usize)>::new();
        for job in &self.pending {
            for picture in job.project.pictures.values() {
                if seen_pictures.insert(picture_payload_key(picture)) {
                    total = total.saturating_add(picture_retained_bytes(picture));
                }
            }
        }
        if let Some(autosave) = &self.pending_autosave {
            total = total.saturating_add(autosave.base_bytes);
            for picture in autosave.project.pictures.values() {
                if seen_pictures.insert(picture_payload_key(picture)) {
                    total = total.saturating_add(picture_retained_bytes(picture));
                }
            }
        }
        if let Some((project, base_bytes)) = candidate {
            total = total.saturating_add(base_bytes);
            for picture in project.pictures.values() {
                if seen_pictures.insert(picture_payload_key(picture)) {
                    total = total.saturating_add(picture_retained_bytes(picture));
                }
            }
        }
        total
    }

    fn room_for(&self, project: &Project, base_bytes: usize) -> bool {
        self.pending.is_empty()
            || (self.pending.len() < MAX_CHECKPOINTS
                && self.queued_bytes_with(Some((project, base_bytes))) <= SNAPSHOT_BUDGET)
    }

    fn status(&self) -> CheckpointStatus {
        CheckpointStatus {
            pending: !self.pending.is_empty()
                || self.pending_autosave.is_some()
                || self.in_flight_autosave,
            persisted_revision: self.persisted_revision,
            error: self.retry.as_ref().map(|(error, _)| error.clone()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CheckpointStatus {
    pub pending: bool,
    pub persisted_revision: Option<u64>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(|error| error.into_inner())
    }

    fn ready(&self) -> Option<WorkItem> {
        let mut state = self.lock();
        loop {
            if state.stopped {
                return None;
            }
            if !state.pending.is_empty() || state.pending_autosave.is_some() {
                if let Some((_, retry_at)) = &state.retry {
                    let delay = retry_at.saturating_duration_since(Instant::now());
                    if !delay.is_zero() {
                        let (next_state, _) = self
                            .changed
                            .wait_timeout(state, delay)
                            .unwrap_or_else(|error| error.into_inner());
                        state = next_state;
                        continue;
                    }
                }
                if let Some(next) = state.pending.front() {
                    return Some(WorkItem::Checkpoint(Arc::clone(next)));
                }
                if let Some(autosave) = state.pending_autosave.take() {
                    state.in_flight_autosave = true;
                    return Some(WorkItem::Autosave(autosave));
                }
            }
            state = self.wait(state);
        }
    }
}

pub struct CheckpointQueue {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl CheckpointQueue {
    pub fn start(
        database: &ProjectDatabase,
        notify: impl Fn(CheckpointStatus) + Send + 'static,
    ) -> Result<Self> {
        let writer = database.checkpoint_writer()?;
        let shared = Arc::new(Shared::default());
        let thread_shared = Arc::clone(&shared);
        let worker = std::thread::Builder::new()
            .name("project-checkpoints".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(writer, &thread_shared, &notify)
                }));
                if outcome.is_err() {
                    let status = {
                        let mut state = thread_shared.lock();
                        state.stopped = true;
                        state.retry =
                            Some(("The project history writer stopped.".into(), Instant::now()));
                        thread_shared.changed.notify_all();
                        state.status()
                    };
                    notify(status);
                }
            })
            .map_err(io)?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn status(&self) -> CheckpointStatus {
        self.shared.lock().status()
    }

    pub fn wait_for_room(&self, project: &Project) -> Result<()> {
        let base_bytes = estimated_base_bytes(project);
        self.wait(|state| state.room_for(project, base_bytes))
    }

    pub fn enqueue(
        &self,
        project: &Project,
        stamp: &FileStamp,
        label: &str,
        edited_at: i64,
    ) -> Result<()> {
        let base_bytes = estimated_base_bytes(project);
        let mut state = self.wait_until(|state| state.room_for(project, base_bytes))?;
        state.pending.push_back(Arc::new(Checkpoint {
            project: project.clone(),
            stamp: stamp.clone(),
            label: label.into(),
            edited_at,
            base_bytes,
        }));
        self.shared.changed.notify_all();
        Ok(())
    }

    pub fn enqueue_autosave(&self, project: &Project, edited_at: i64) -> Result<()> {
        let base_bytes = estimated_base_bytes(project);
        let mut state = self.shared.lock();
        if state.stopped {
            return Err(Error("The project history writer stopped.".into()));
        }
        state.pending_autosave = Some(Arc::new(Autosave {
            project: project.clone(),
            edited_at,
            base_bytes,
        }));
        self.shared.changed.notify_all();
        Ok(())
    }

    pub fn flush(&self) -> Result<()> {
        self.wait(|state| {
            state.pending.is_empty()
                && state.pending_autosave.is_none()
                && !state.in_flight_autosave
        })
    }

    pub fn discard(mut self) {
        self.stop();
    }

    fn wait(&self, ready: impl Fn(&State) -> bool) -> Result<()> {
        self.wait_until(ready).map(drop)
    }

    fn wait_until(&self, ready: impl Fn(&State) -> bool) -> Result<MutexGuard<'_, State>> {
        let mut state = self.shared.lock();
        loop {
            if state.stopped {
                return Err(Error("The project history writer stopped.".into()));
            }
            if let Some((error, _)) = &state.retry {
                return Err(Error(error.clone()));
            }
            if ready(&state) {
                return Ok(state);
            }
            state = self.shared.wait(state);
        }
    }

    fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.shared.lock().stopped = true;
            self.shared.changed.notify_all();
            let _ = worker.join();
        }
    }
}

impl Drop for CheckpointQueue {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.flush();
            self.stop();
        }
    }
}

fn run(writer: ProjectDatabase, shared: &Shared, notify: impl Fn(CheckpointStatus)) {
    while let Some(item) = shared.ready() {
        let (outcome, revision, failed_autosave) = match item {
            WorkItem::Checkpoint(job) => {
                let outcome =
                    writer.checkpoint(&job.project, &job.stamp, &job.label, job.edited_at);
                (outcome, job.project.revision, None)
            }
            WorkItem::Autosave(job) => {
                let outcome = writer.autosave(&job.project, job.edited_at);
                let revision = job.project.revision;
                (outcome, revision, Some(job))
            }
        };
        let status = {
            let mut state = shared.lock();
            if failed_autosave.is_some() {
                state.in_flight_autosave = false;
            }
            if state.stopped {
                return;
            }
            match outcome {
                Ok(()) => {
                    if failed_autosave.is_none() {
                        state.pending.pop_front();
                    }
                    state.persisted_revision = Some(revision);
                    state.retry = None;
                }
                Err(error) => {
                    if let Some(job) = failed_autosave
                        && state.pending_autosave.is_none()
                    {
                        state.pending_autosave = Some(job);
                    }
                    let repeated = state
                        .retry
                        .as_ref()
                        .is_some_and(|(last, _)| last == &error.0);
                    state.retry = Some((error.0, Instant::now() + RETRY_INTERVAL));
                    if repeated {
                        shared.changed.notify_all();
                        continue;
                    }
                }
            }
            shared.changed.notify_all();
            state.status()
        };
        notify(status);
    }
}

fn picture_payload_key(picture: &desegnos_core::PictureData) -> (usize, usize) {
    (picture.bytes().as_ptr() as usize, picture.byte_len())
}

fn picture_retained_bytes(picture: &desegnos_core::PictureData) -> usize {
    picture
        .byte_len()
        .saturating_add(picture.retained_data_uri_len())
}

fn estimated_base_bytes(project: &Project) -> usize {
    let source_bytes = |code: &desegnos_core::SharedPageCode| code.html.len() + code.css.len() + code.js.len();
    let boundaries = project
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .map(|size| match size.artwork() {
            desegnos_core::LayoutArtwork::Document(code) => source_bytes(code),
            desegnos_core::LayoutArtwork::Compatibility{roots,code} =>
                roots.len().saturating_mul(2048) + code.map_or(0,source_bytes),
        })
        .sum::<usize>();
    let picture_entries = project.pictures.len().saturating_mul(64);
    boundaries
        .saturating_add(picture_entries)
        .saturating_add(8192)
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, Viewport};
    use uuid::Uuid;

    fn gif_picture(size_bytes: usize, fill: u8) -> desegnos_core::PictureData {
        let mut raw_gif = b"GIF89a\x01\x00\x01\x00".to_vec();
        raw_gif.resize(size_bytes.saturating_sub(1), fill);
        raw_gif.push(b';');
        desegnos_core::PictureData::from_bytes("image/gif", raw_gif).unwrap()
    }

    fn push_pending(state: &mut State, project: Project) {
        let base_bytes = estimated_base_bytes(&project);
        let stamp = FileStamp {
            project_id: project.id,
            version: 1,
        };
        state.pending.push_back(Arc::new(Checkpoint {
            project,
            stamp,
            label: "Edit".into(),
            edited_at: 1,
            base_bytes,
        }));
    }

    #[test]
    fn shared_picture_bytes_are_counted_once_across_queued_snapshots() {
        let mut project = Project::new(
            "Photos".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let huge_pic = gif_picture(15 * 1024 * 1024, 0);
        project.pictures.insert(Uuid::new_v4(), huge_pic.clone());
        project.pictures.insert(Uuid::new_v4(), huge_pic);

        let mut state = State::default();
        let base = estimated_base_bytes(&project);
        assert!(state.room_for(&project, base));
        push_pending(&mut state, project.clone());

        // Cloned snapshots share the same Arc<[u8]> payload, so 3 queued
        // snapshots only count the 15 MiB payload once and fit within 32 MiB.
        assert!(state.room_for(&project, base));
        push_pending(&mut state, project.clone());
        assert!(state.room_for(&project, base));
        let total = state.queued_bytes_with(Some((&project, base)));
        assert!(
            total >= 15 * 1024 * 1024 && total <= SNAPSHOT_BUDGET,
            "expected shared 15 MiB payload counted once within {SNAPSHOT_BUDGET} bytes, got {total}"
        );
    }

    #[test]
    fn distinct_picture_payloads_enforce_snapshot_budget() {
        let mut first = Project::new(
            "Photos".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        first
            .pictures
            .insert(Uuid::new_v4(), gif_picture(20 * 1024 * 1024, 1));

        let mut second = first.clone();
        second.pictures.clear();
        second
            .pictures
            .insert(Uuid::new_v4(), gif_picture(20 * 1024 * 1024, 2));

        let mut state = State::default();
        assert!(state.room_for(&first, estimated_base_bytes(&first)));
        push_pending(&mut state, first);

        // Second snapshot carries a distinct 20 MiB Arc<[u8]> payload; combined
        // 40 MiB exceeds the 32 MiB budget until the first snapshot drains.
        let second_base = estimated_base_bytes(&second);
        assert!(
            !state.room_for(&second, second_base),
            "distinct 20 MiB + 20 MiB payloads must exceed the {SNAPSHOT_BUDGET}-byte budget"
        );
        state.pending.pop_front();
        assert!(state.room_for(&second, second_base));
    }

    #[test]
    fn retained_lazy_data_uri_bytes_are_counted_and_deduplicated_in_snapshot_budget() {
        let mut first = Project::new(
            "Photos".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let first_pic = gif_picture(12 * 1024 * 1024, 3);
        first.pictures.insert(Uuid::new_v4(), first_pic.clone());
        first.pictures.insert(Uuid::new_v4(), first_pic.clone());

        let mut state = State::default();
        let base = estimated_base_bytes(&first);
        push_pending(&mut state, first.clone());

        let before = state.queued_bytes_with(Some((&first, base)));
        assert_eq!(first_pic.retained_data_uri_len(), 0);

        // Encoding a Base64 data URI on demand must not permanently retain it in RAM.
        let data_uri_len = first_pic.data_uri().len();
        assert!(data_uri_len > 0);
        assert_eq!(first_pic.retained_data_uri_len(), 0);

        let after = state.queued_bytes_with(Some((&first, base)));
        assert_eq!(after, before);

        // A second distinct 12 MiB picture stays at 24 MiB total (fitting within the
        // 32 MiB budget) even after encoding its data URI on demand.
        let mut second = first.clone();
        second.pictures.clear();
        let second_pic = gif_picture(12 * 1024 * 1024, 4);
        let _ = second_pic.data_uri();
        assert_eq!(second_pic.retained_data_uri_len(), 0);
        second.pictures.insert(Uuid::new_v4(), second_pic);
        let second_base = estimated_base_bytes(&second);
        assert!(
            state.room_for(&second, second_base),
            "on-demand data_uri must not permanently retain base64 bytes against the {SNAPSHOT_BUDGET}-byte budget"
        );
    }
}
