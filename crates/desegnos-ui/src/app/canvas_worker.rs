use std::{
    collections::{BTreeMap, VecDeque},
    future::poll_fn,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    task::{Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use gpui::RenderImage;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_PIXELS: usize = 4_200_000;
const MAX_HEADER: usize = 64 * 1024;
const MAX_EVENTS: usize = 128;

pub(super) fn executable() -> Option<&'static Path> {
    static EXECUTABLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    EXECUTABLE
        .get_or_init(|| {
            if std::env::var_os("DESEGNOS_CANVAS_BACKEND").is_some_and(|value| value == "webkit") {
                return None;
            }
            if let Some(explicit) = std::env::var_os("DESEGNOS_CEF_WORKER") {
                return Some(PathBuf::from(explicit));
            }
            let app = std::env::current_exe().ok()?;
            let dir = app.parent()?;
            let worker = format!("desegnos-cef-worker{}", std::env::consts::EXE_SUFFIX);
            let candidates = if cfg!(target_os = "macos") {
                vec![
                    dir.join("cef/desegnos-cef-worker.app/Contents/MacOS/desegnos-cef-worker"),
                    dir.join(
                        "../Frameworks/desegnos-cef-worker.app/Contents/MacOS/desegnos-cef-worker",
                    ),
                ]
            } else {
                vec![
                    dir.join("cef").join(&worker),
                    dir.join("../lib/Desegnos/cef").join(&worker),
                    dir.join("../lib/desegnos/cef").join(&worker),
                ]
            };
            candidates.into_iter().find(|worker| worker.is_file())
        })
        .as_deref()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Viewport {
    pub width: u32,
    pub height: u32,
    pub dpr: f32,
}

impl Viewport {
    pub fn scale(self) -> f64 {
        f64::from(self.dpr)
    }
    pub(super) fn pixels(self) -> [usize; 2] {
        let scale = self.dpr;
        [
            (self.width as f32 * scale).ceil() as usize,
            (self.height as f32 * scale).ceil() as usize,
        ]
    }
    fn command(self, cmd: &str) -> Value {
        json!({ "cmd":cmd, "width":self.width, "height":self.height, "scale":self.scale() })
    }
}

pub(super) enum Event {
    Ready,
    Ipc(String),
    Error(String),
}

pub(super) struct Paint {
    pub generation: i32,
    pub dimensions: [usize; 2],
    pub image: Arc<RenderImage>,
}

#[derive(Default)]
struct Pending {
    events: VecDeque<Event>,
    frame: Option<Paint>,
    waker: Option<Waker>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct Inbox(Mutex<Pending>);

impl Inbox {
    fn update(&self, change: impl FnOnce(&mut Pending)) {
        let wake = if let Ok(mut queue) = self.0.lock() {
            change(&mut queue);
            queue.waker.take()
        } else {
            None
        };
        if let Some(wake) = wake {
            wake.wake();
        }
    }

    pub(super) async fn next(&self) -> Option<(VecDeque<Event>, Option<Paint>)> {
        poll_fn(|cx| {
            let Ok(mut queue) = self.0.lock() else {
                return Poll::Ready(None);
            };
            if !queue.events.is_empty() || queue.frame.is_some() {
                return Poll::Ready(Some((
                    std::mem::take(&mut queue.events),
                    queue.frame.take(),
                )));
            }
            if queue.closed {
                return Poll::Ready(None);
            }
            queue.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

#[derive(Default)]
struct FrameBuffer {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
}

impl FrameBuffer {
    fn update(
        &mut self,
        read: &mut impl Read,
        width: usize,
        height: usize,
        rects: &[[usize; 4]],
        bytes: usize,
    ) -> Result<()> {
        let pixels = width
            .checked_mul(height)
            .context("CEF image dimensions overflow")?;
        ensure!(
            width > 0 && height > 0 && pixels <= MAX_PIXELS && !rects.is_empty(),
            "Invalid CEF image dimensions"
        );
        let mut count = 0usize;
        for &[x, y, w, h] in rects {
            ensure!(
                w > 0 && h > 0 && x <= width && y <= height && w <= width - x && h <= height - y,
                "CEF dirty rectangle exceeds the image"
            );
            count = count
                .checked_add(w * h * 4)
                .context("CEF byte count overflow")?;
        }
        ensure!(
            count == bytes && count <= MAX_PIXELS * 4,
            "Invalid CEF paint payload size"
        );
        if (self.width, self.height) != (width, height) {
            ensure!(
                rects == [[0, 0, width, height]],
                "The first CEF paint must cover the full surface"
            );
            self.width = width;
            self.height = height;
            self.bgra.resize(pixels * 4, 0);
        }
        for &[x, y, w, h] in rects {
            for row in y..y + h {
                let offset = (row * width + x) * 4;
                read.read_exact(&mut self.bgra[offset..offset + w * 4])?;
            }
        }
        Ok(())
    }

    fn image(&self) -> Arc<RenderImage> {
        let pixels =
            image::RgbaImage::from_raw(self.width as u32, self.height as u32, self.bgra.clone())
                .expect("validated CEF image");
        Arc::new(RenderImage::new([image::Frame::new(pixels)]))
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum WireEvent {
    Ready,
    Ipc {
        message: String,
    },
    Error {
        message: String,
    },
    Paint {
        #[serde(default)]
        generation: i32,
        width: usize,
        height: usize,
        rects: Vec<[usize; 4]>,
        bytes: usize,
    },
}

fn read_events(stdout: impl Read, inbox: &Inbox) -> Result<()> {
    let mut read = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut frame = FrameBuffer::default();
    loop {
        line.clear();
        if (&mut read)
            .take(MAX_HEADER as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        ensure!(
            line.last() == Some(&b'\n'),
            "CEF protocol header exceeds limit"
        );
        let event = match serde_json::from_slice::<WireEvent>(&line)? {
            WireEvent::Paint {
                generation,
                width,
                height,
                rects,
                bytes,
            } => {
                frame.update(&mut read, width, height, &rects, bytes)?;
                let paint = Paint {
                    generation,
                    dimensions: [width, height],
                    image: frame.image(),
                };
                inbox.update(|queue| queue.frame = Some(paint));
                continue;
            }
            WireEvent::Ready => Event::Ready,
            WireEvent::Ipc { message } => Event::Ipc(message),
            WireEvent::Error { message } => Event::Error(message),
        };
        inbox.update(move |queue| {
            if queue.events.len() < MAX_EVENTS {
                queue.events.push_back(event);
            }
        });
    }
}

pub(super) struct Asset {
    pub path: String,
    pub mime: &'static str,
    pub bytes: Arc<Vec<u8>>,
}

enum CommandMessage {
    Json(Value),
    Files(Vec<Asset>),
}

struct Files {
    root: PathBuf,
    files: BTreeMap<String, (String, Arc<Vec<u8>>)>,
}

impl Files {
    fn update(&mut self, entries: Vec<Asset>) -> Result<Value> {
        let mut manifest = serde_json::Map::new();
        for Asset { path, mime, bytes } in entries {
            let name = if let Some((name, previous)) = self.files.get(&path)
                && (Arc::ptr_eq(previous, &bytes) || previous.as_slice() == bytes.as_slice())
            {
                name.clone()
            } else {
                let name = uuid::Uuid::new_v4().to_string();
                std::fs::write(self.root.join(&name), bytes.as_slice())?;
                self.files.insert(path.clone(), (name.clone(), bytes));
                name
            };
            manifest.insert(path, json!({ "file":name, "mime":mime }));
        }
        self.files.retain(|path, _| manifest.contains_key(path));
        Ok(json!({ "cmd":"files", "files":manifest }))
    }
}

pub(super) struct Worker {
    tx: mpsc::Sender<CommandMessage>,
    process: Option<WorkerProcess>,
}

struct WorkerProcess {
    child: Child,
    reader: thread::JoinHandle<()>,
    writer: thread::JoinHandle<()>,
    root: PathBuf,
}

impl Worker {
    pub(super) fn start(
        binary: &Path,
        viewport: Viewport,
        dark: bool,
        active: bool,
    ) -> Result<(Self, Arc<Inbox>)> {
        // Chromium also creates Unix sockets under TMPDIR. Leave room for its
        // socket name while keeping its temporary files inside the owned root.
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let root = std::env::temp_dir().join(format!("desegnos-osr-{}", &suffix[..16]));
        let mut dir = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&root)?;
        let mut command = Command::new(binary);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(target_os = "linux")]
        command
            .env("TMPDIR", &root)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET");
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = std::fs::remove_dir(&root);
                return Err(err.into());
            }
        };
        let stdout = child.stdout.take().expect("CEF stdout is piped");
        let mut stdin = child.stdin.take().expect("CEF stdin is piped");
        let (tx, rx) = mpsc::channel();
        let inbox = Arc::new(Inbox::default());
        let watcher = inbox.clone();
        let reader = thread::spawn(move || {
            let result = read_events(stdout, &watcher);
            watcher.update(|queue| {
                if let Err(err) = result {
                    queue.events.push_back(Event::Error(err.to_string()));
                }
                queue.closed = true;
            });
        });
        let writer = inbox.clone();
        let mut files = Files {
            root: root.clone(),
            files: BTreeMap::new(),
        };
        let writer = thread::spawn(move || {
            loop {
                let Ok(command) = rx.recv() else { break };
                let result = (|| -> Result<bool> {
                    let value = match command {
                        CommandMessage::Json(json) => json,
                        CommandMessage::Files(entries) => files.update(entries)?,
                    };
                    serde_json::to_writer(&mut stdin, &value)?;
                    stdin.write_all(b"\n")?;
                    stdin.flush()?;
                    Ok(value["cmd"] == "close")
                })();
                match result {
                    Ok(false) => {}
                    Ok(true) => break,
                    Err(error) => {
                        writer.update(|queue| {
                            queue.events.push_back(Event::Error(error.to_string()))
                        });
                        break;
                    }
                }
            }
        });
        let mut init = viewport.command("init");
        init["root"] = root.to_string_lossy().into_owned().into();
        init["csp"] = desegnos_core::CanvasDocument::CSP.into();
        init["dark"] = dark.into();
        init["active"] = active.into();
        let worker = Self {
            tx,
            process: Some(WorkerProcess {
                child,
                reader,
                writer,
                root,
            }),
        };
        worker.send(init);
        Ok((worker, inbox))
    }

    pub(super) fn send(&self, value: Value) {
        let _ = self.tx.send(CommandMessage::Json(value));
    }

    pub(super) fn files(&self, entries: Vec<Asset>) {
        let _ = self.tx.send(CommandMessage::Files(entries));
    }

    pub(super) fn set_active(&self, active: bool) {
        self.send(json!({"cmd":"activation","active":active}));
    }

    pub(super) fn place(&self, viewport: Viewport, placement: [f64; 5], generation: i32) {
        let mut command = viewport.command("viewport");
        command["placement"] = json!(placement);
        command["generation"] = generation.into();
        self.send(command);
    }
    pub(super) fn script(&self, source: String) {
        self.send(json!({"cmd":"script","source":source}));
    }
}

impl Worker {
    pub(super) fn close(&mut self) -> Option<thread::JoinHandle<()>> {
        let process = self.process.take()?;
        self.send(json!({"cmd":"close"}));
        Some(thread::spawn(move || process.reap()))
    }
}

impl WorkerProcess {
    fn reap(mut self) {
        let pid = self.child.id();
        let deadline = Instant::now() + Duration::from_secs(3);
        let exit = loop {
            match self.child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
                failure => {
                    match failure {
                        Err(error) => eprintln!("Could not wait for CEF browser {pid}: {error}"),
                        _ => eprintln!("CEF browser {pid} timed out during shutdown; terminating it"),
                    }
                    let _ = self.child.kill();
                    break self.child.wait();
                }
            }
        };
        match exit {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("CEF browser {pid} exited abnormally: {status}"),
            Err(error) => eprintln!("Could not reap CEF browser {pid}: {error}"),
        }
        // The last queued asset write and paint reader must release the profile
        // before it is deleted. Closing the process releases both pipes.
        let _ = self.writer.join();
        let _ = self.reader.join();
        if let Err(error) = std::fs::remove_dir_all(&self.root)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("Could not remove CEF browser {pid} profile: {error}");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cef_frame_deltas_preserve_pixels_outside_dirty_rects() {
        let mut frame = FrameBuffer::default();
        frame
            .update(&mut [1u8; 24].as_slice(), 3, 2, &[[0, 0, 3, 2]], 24)
            .unwrap();
        frame
            .update(&mut [6u8; 8].as_slice(), 3, 2, &[[1, 0, 1, 2]], 8)
            .unwrap();
        assert_eq!(&frame.bgra[..12], &[1, 1, 1, 1, 6, 6, 6, 6, 1, 1, 1, 1]);
        assert_eq!(&frame.bgra[..12], &frame.bgra[12..]);
        assert!(
            frame
                .update(&mut [].as_slice(), 3, 2, &[[2, 0, 2, 1]], 8)
                .is_err()
        );
        assert!(
            frame
                .update(&mut [].as_slice(), 4, 2, &[[0, 0, 1, 2]], 8)
                .is_err()
        );
    }
}
