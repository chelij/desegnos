use crate::{FileStamp, ProjectDatabase, io};
use desegnos_core::{Error, Project, Result};
use std::{
    collections::VecDeque,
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
    estimated_bytes: usize,
}

#[derive(Default)]
struct State {
    pending: VecDeque<Arc<Checkpoint>>,
    estimated_bytes: usize,
    persisted_revision: Option<u64>,
    retry: Option<(String, Instant)>,
    stopped: bool,
}

impl State {
    fn room_for(&self, estimated_bytes: usize) -> bool {
        self.pending.is_empty()
            || (self.pending.len() < MAX_CHECKPOINTS
                && self.estimated_bytes.saturating_add(estimated_bytes) <= SNAPSHOT_BUDGET)
    }

    fn status(&self) -> CheckpointStatus {
        CheckpointStatus {
            pending: !self.pending.is_empty(),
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

    fn ready(&self) -> Option<Arc<Checkpoint>> {
        let mut state = self.lock();
        loop {
            if state.stopped {
                return None;
            }
            if let Some(next) = &state.pending.front() {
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
                return Some(Arc::clone(next));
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
        let estimated_bytes = estimated_snapshot_bytes(project);
        self.wait(|state| state.room_for(estimated_bytes))
    }

    pub fn enqueue(
        &self,
        project: &Project,
        stamp: &FileStamp,
        label: &str,
        edited_at: i64,
    ) -> Result<()> {
        let estimated_bytes = estimated_snapshot_bytes(project);
        let mut state = self.wait_until(|state| state.room_for(estimated_bytes))?;
        state.pending.push_back(Arc::new(Checkpoint {
            project: project.clone(),
            stamp: stamp.clone(),
            label: label.into(),
            edited_at,
            estimated_bytes,
        }));
        state.estimated_bytes = state.estimated_bytes.saturating_add(estimated_bytes);
        self.shared.changed.notify_all();
        Ok(())
    }

    pub fn flush(&self) -> Result<()> {
        self.wait(|state| state.pending.is_empty())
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
    while let Some(job) = shared.ready() {
        let outcome = writer.checkpoint(&job.project, &job.stamp, &job.label, job.edited_at);
        let status = {
            let mut state = shared.lock();
            if state.stopped {
                return;
            }
            match outcome {
                Ok(()) => {
                    state.estimated_bytes -= job.estimated_bytes;
                    state.pending.pop_front();
                    state.persisted_revision = Some(job.project.revision);
                    state.retry = None;
                }
                Err(error) => {
                    let repeated = state
                        .retry
                        .as_ref()
                        .is_some_and(|(last, _)| last == &error.0);
                    state.retry = Some((error.0, Instant::now() + RETRY_INTERVAL));
                    if repeated {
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

fn estimated_snapshot_bytes(project: &Project) -> usize {
    let content = |roots: &desegnos_core::RootElements, code: &Option<desegnos_core::PageCode>| {
        roots.len().saturating_mul(2048)
            + code
                .as_ref()
                .map_or(0, |code| code.html.len() + code.css.len() + code.js.len())
    };
    let boundaries = project
        .pages
        .iter()
        .map(|page| {
            content(&page.elements, &page.code)
                + page
                    .sizes
                    .iter()
                    .map(|size| content(&size.elements, &size.code))
                    .sum::<usize>()
        })
        .sum::<usize>();
    let pictures = project
        .pictures
        .values()
        .map(|data| data.len())
        .sum::<usize>();
    boundaries.saturating_add(pictures).saturating_add(8192)
}
