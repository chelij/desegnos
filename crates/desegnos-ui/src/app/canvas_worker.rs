use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs::File,
    future::poll_fn,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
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
const MAX_HEADER: usize = 256 * 1024;
pub(super) const MAX_IPC_BYTES: usize = 1024 * 1024;
const MAX_EVENTS: usize = 128;
const PIPE_READ_BUFFER: usize = 256 * 1024;
const SHM_SLOTS: usize = 2;
const SHM_READ_BUFFER: usize = 4 * 1024 * 1024;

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

#[derive(Clone)]
pub(super) struct DirtyPatch {
    pub rect: [usize; 4],
    pub image: Arc<RenderImage>,
}

pub(super) enum PaintContent {
    Full(Arc<RenderImage>),
    Patches(Vec<DirtyPatch>),
}

pub(super) struct Paint {
    pub generation: i32,
    pub dimensions: [usize; 2],
    pub content: PaintContent,
}

struct PendingPatch {
    rect: [usize; 4],
    bgra: Vec<u8>,
}

enum PendingFrame {
    Full {
        generation: i32,
        width: usize,
        height: usize,
        bgra: Vec<u8>,
    },
    Patches {
        generation: i32,
        width: usize,
        height: usize,
        patches: Vec<PendingPatch>,
    },
}

impl PendingFrame {
    fn into_paint(self) -> Paint {
        match self {
            Self::Full {
                generation,
                width,
                height,
                bgra,
            } => {
                let pixels =
                    image::RgbaImage::from_raw(width as u32, height as u32, bgra)
                        .expect("validated CEF image");
                Paint {
                    generation,
                    dimensions: [width, height],
                    content: PaintContent::Full(Arc::new(RenderImage::new([image::Frame::new(
                        pixels,
                    )]))),
                }
            }
            Self::Patches {
                generation,
                width,
                height,
                patches,
            } => {
                let images = patches
                    .into_iter()
                    .map(|patch| {
                        let [_, _, w, h] = patch.rect;
                        let pixels = image::RgbaImage::from_raw(w as u32, h as u32, patch.bgra)
                            .expect("validated CEF dirty patch");
                        DirtyPatch {
                            rect: patch.rect,
                            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                        }
                    })
                    .collect();
                Paint {
                    generation,
                    dimensions: [width, height],
                    content: PaintContent::Patches(images),
                }
            }
        }
    }
}

struct PublishedFrame {
    width: usize,
    height: usize,
    base: Arc<RenderImage>,
    patches: Vec<DirtyPatch>,
}

impl PublishedFrame {
    fn append_patches(&mut self, incoming: &[DirtyPatch]) {
        for patch in incoming {
            let [nx, ny, nw, nh] = patch.rect;
            self.patches.retain(|old| {
                let [ox, oy, ow, oh] = old.rect;
                !(ox >= nx && oy >= ny && ox + ow <= nx + nw && oy + oh <= ny + nh)
            });
            self.patches.push(patch.clone());
        }
    }
}

#[derive(Default)]
struct Pending {
    events: VecDeque<Event>,
    frame: Option<PendingFrame>,
    published: Option<PublishedFrame>,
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

    fn reclaim_for(&self, frame: &mut FrameBuffer) {
        let Ok(mut queue) = self.0.lock() else {
            return;
        };
        if let Some(pending) = queue.frame.take() {
            frame.reclaim(pending);
        }
        if let Some(ref published) = queue.published
            && (frame.width, frame.height) == (published.width, published.height)
            && frame.staged.is_none()
        {
            frame.last = Some(Arc::clone(&published.base));
            frame.published_patches = published.patches.clone();
        }
    }

    pub(super) async fn next(&self) -> Option<(VecDeque<Event>, Option<Paint>)> {
        poll_fn(|cx| {
            let Ok(mut queue) = self.0.lock() else {
                return Poll::Ready(None);
            };
            if !queue.events.is_empty() || queue.frame.is_some() {
                let events = std::mem::take(&mut queue.events);
                let paint = queue.frame.take().map(|pending| {
                    let paint = pending.into_paint();
                    match &paint.content {
                        PaintContent::Full(image) => {
                            queue.published = Some(PublishedFrame {
                                width: paint.dimensions[0],
                                height: paint.dimensions[1],
                                base: Arc::clone(image),
                                patches: Vec::new(),
                            });
                        }
                        PaintContent::Patches(patches) => {
                            if let Some(published) = queue.published.as_mut()
                                && (published.width, published.height)
                                    == (paint.dimensions[0], paint.dimensions[1])
                            {
                                published.append_patches(patches);
                            }
                        }
                    }
                    paint
                });
                return Poll::Ready(Some((events, paint)));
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

const MAX_STAGED_PATCHES: usize = 16;

/// Converts CEF OSR premultiplied BGRA pixels to straight (unpremultiplied) BGRA
/// expected by GPUI's `RenderImage` (`PolychromeSprite` uses `SRC_ALPHA, INV_SRC_ALPHA`
/// across DirectX, Blade, and Metal). Returns `true` if any pixel has alpha < 255.
pub(super) fn unpremultiply_bgra_in_place(bgra: &mut [u8]) -> bool {
    let mut has_alpha = false;
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3];
        if a == 255 {
            continue;
        }
        has_alpha = true;
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else {
            let a32 = u32::from(a);
            let half = a32 / 2;
            px[0] = ((u32::from(px[0]) * 255 + half) / a32).min(255) as u8;
            px[1] = ((u32::from(px[1]) * 255 + half) / a32).min(255) as u8;
            px[2] = ((u32::from(px[2]) * 255 + half) / a32).min(255) as u8;
        }
    }
    has_alpha
}

fn blit_bgra_rect(dst: &mut [u8], width: usize, rect: [usize; 4], src: &[u8]) {
    let [px, py, pw, ph] = rect;
    let row_bytes = pw * 4;
    for row in 0..ph {
        let dst_off = ((py + row) * width + px) * 4;
        let src_off = row * row_bytes;
        dst[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
    }
}

#[derive(Default)]
struct FrameBuffer {
    width: usize,
    height: usize,
    has_alpha: bool,
    staged: Option<Vec<u8>>,
    staged_patches: Vec<PendingPatch>,
    last: Option<Arc<RenderImage>>,
    published_patches: Vec<DirtyPatch>,
}

impl FrameBuffer {
    fn reclaim(&mut self, pending: PendingFrame) {
        match pending {
            PendingFrame::Full {
                width,
                height,
                bgra,
                ..
            } => {
                if (self.width, self.height) == (width, height) {
                    self.staged = Some(bgra);
                    self.staged_patches.clear();
                }
            }
            PendingFrame::Patches {
                width,
                height,
                patches,
                ..
            } => {
                if (self.width, self.height) == (width, height) {
                    self.staged_patches = patches;
                }
            }
        }
    }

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
        let full_frame = rects == [[0, 0, width, height]];
        let total_bytes = pixels * 4;
        let mut incoming_patches: Option<Vec<PendingPatch>> = None;
        if (self.width, self.height) == (width, height)
            && self.staged.is_none()
            && !full_frame
            && !self.has_alpha
            && self.last.is_some()
        {
            let queued_bytes: usize = self.staged_patches.iter().map(|p| p.bgra.len()).sum();
            if self.published_patches.len() + self.staged_patches.len() + rects.len()
                <= MAX_STAGED_PATCHES
                && queued_bytes.saturating_add(bytes) * 2 < total_bytes
            {
                let mut patches = Vec::with_capacity(rects.len());
                let mut any_alpha = false;
                for &[x, y, w, h] in rects {
                    let mut patch = vec![0u8; w * h * 4];
                    read.read_exact(&mut patch)?;
                    any_alpha |= unpremultiply_bgra_in_place(&mut patch);
                    patches.push(PendingPatch {
                        rect: [x, y, w, h],
                        bgra: patch,
                    });
                }
                if !any_alpha {
                    self.staged_patches.extend(patches);
                    return Ok(());
                }
                // A translucent dirty rect cannot be alpha-blended on top of `base_image`
                // without double-compositing or leaving stale ghosts behind; fall through
                // to replace those pixels in a full CPU frame.
                self.has_alpha = true;
                incoming_patches = Some(patches);
            }
        }
        let mut bgra = if (self.width, self.height) != (width, height) {
            ensure!(
                full_frame,
                "The first CEF paint must cover the full surface"
            );
            self.last = None;
            self.published_patches.clear();
            self.staged_patches.clear();
            self.has_alpha = false;
            let mut buf = self.staged.take().unwrap_or_default();
            buf.resize(total_bytes, 0);
            buf
        } else if let Some(buf) = self.staged.take() {
            buf
        } else if full_frame {
            self.published_patches.clear();
            self.staged_patches.clear();
            self.has_alpha = false;
            vec![0u8; total_bytes]
        } else {
            let previous = self
                .last
                .as_ref()
                .and_then(|image| image.as_bytes(0))
                .filter(|raw| raw.len() == total_bytes)
                .context("Missing previous CEF frame for dirty rectangle update")?;
            let mut buf = previous.to_vec();
            for patch in self.published_patches.drain(..) {
                if let Some(bytes) = patch.image.as_bytes(0) {
                    blit_bgra_rect(&mut buf, width, patch.rect, bytes);
                }
            }
            for patch in self.staged_patches.drain(..) {
                blit_bgra_rect(&mut buf, width, patch.rect, &patch.bgra);
            }
            buf
        };
        if let Some(patches) = incoming_patches {
            for patch in patches {
                blit_bgra_rect(&mut bgra, width, patch.rect, &patch.bgra);
            }
        } else if full_frame {
            read.read_exact(&mut bgra)?;
            self.has_alpha = unpremultiply_bgra_in_place(&mut bgra);
        } else {
            for &[x, y, w, h] in rects {
                if x == 0 && w == width {
                    let start = y * width * 4;
                    let end = (y + h) * width * 4;
                    read.read_exact(&mut bgra[start..end])?;
                    self.has_alpha |= unpremultiply_bgra_in_place(&mut bgra[start..end]);
                } else {
                    let row_bytes = w * 4;
                    for row in y..y + h {
                        let offset = (row * width + x) * 4;
                        read.read_exact(&mut bgra[offset..offset + row_bytes])?;
                        self.has_alpha |=
                            unpremultiply_bgra_in_place(&mut bgra[offset..offset + row_bytes]);
                    }
                }
            }
        }
        self.width = width;
        self.height = height;
        self.staged = Some(bgra);
        self.last = None;
        Ok(())
    }

    fn take_pending(&mut self, generation: i32) -> PendingFrame {
        if let Some(bgra) = self.staged.take() {
            self.staged_patches.clear();
            PendingFrame::Full {
                generation,
                width: self.width,
                height: self.height,
                bgra,
            }
        } else {
            PendingFrame::Patches {
                generation,
                width: self.width,
                height: self.height,
                patches: std::mem::take(&mut self.staged_patches),
            }
        }
    }

    #[cfg(test)]
    fn take_image(&mut self) -> Arc<RenderImage> {
        if let Some(bgra) = self.staged.take() {
            let pixels = image::RgbaImage::from_raw(self.width as u32, self.height as u32, bgra)
                .expect("validated CEF image");
            let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
            self.last = Some(Arc::clone(&image));
            image
        } else {
            Arc::clone(self.last.as_ref().expect("CEF frame"))
        }
    }

    #[cfg(test)]
    fn pixels(&self) -> &[u8] {
        if let Some(bgra) = self.staged.as_deref() {
            bgra
        } else {
            self.last
                .as_ref()
                .and_then(|image| image.as_bytes(0))
                .unwrap_or(&[])
        }
    }
}

struct ShmSlots {
    root: PathBuf,
    files: [Option<BufReader<File>>; SHM_SLOTS],
}

impl ShmSlots {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: std::array::from_fn(|_| None),
        }
    }

    fn reader(&mut self, slot: usize) -> Result<&mut BufReader<File>> {
        ensure!(slot < SHM_SLOTS, "Invalid CEF shared-memory frame slot");
        if self.files[slot].is_none() {
            let path = self.root.join(format!(".frame-{slot}"));
            let file = File::open(&path)
                .with_context(|| format!("Could not open CEF frame slot {}", path.display()))?;
            self.files[slot] = Some(BufReader::with_capacity(SHM_READ_BUFFER, file));
        }
        let reader = self.files[slot].as_mut().expect("opened slot");
        reader.seek(SeekFrom::Start(0))?;
        Ok(reader)
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum WireEvent {
    Ready,
    Ipc {
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        bytes: Option<usize>,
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
        #[serde(default)]
        slot: Option<usize>,
    },
}

fn read_events(
    stdout: impl Read,
    inbox: &Inbox,
    root: PathBuf,
    ack: &mpsc::Sender<CommandMessage>,
) -> Result<()> {
    let mut read = BufReader::with_capacity(PIPE_READ_BUFFER, stdout);
    let mut line = Vec::new();
    let mut frame = FrameBuffer::default();
    let mut shm = ShmSlots::new(root);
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
                slot,
            } => {
                inbox.reclaim_for(&mut frame);
                if let Some(slot) = slot {
                    let source = shm.reader(slot)?;
                    let update = frame.update(source, width, height, &rects, bytes);
                    let _ = ack.send(CommandMessage::Json(
                        json!({"cmd":"frame_ack","slot":slot}),
                    ));
                    update?;
                } else {
                    frame.update(&mut read, width, height, &rects, bytes)?;
                }
                let pending = frame.take_pending(generation);
                inbox.update(|queue| queue.frame = Some(pending));
                continue;
            }
            WireEvent::Ready => Event::Ready,
            WireEvent::Ipc { message, bytes } => {
                if let Some(len) = bytes {
                    ensure!(len <= MAX_IPC_BYTES, "CEF IPC payload exceeds limit");
                    let mut payload = vec![0u8; len];
                    read.read_exact(&mut payload)?;
                    Event::Ipc(String::from_utf8(payload).context("Invalid UTF-8 in CEF IPC payload")?)
                } else {
                    Event::Ipc(message.unwrap_or_default())
                }
            }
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
    retired: Vec<String>,
}

impl Files {
    fn update(&mut self, entries: Vec<Asset>) -> Result<Value> {
        let mut manifest = serde_json::Map::new();
        let mut newly_retired = Vec::new();
        let mut active_names = HashSet::new();
        for Asset { path, mime, bytes } in entries {
            let name = if let Some((name, previous)) = self.files.get(&path)
                && (Arc::ptr_eq(previous, &bytes) || previous.as_slice() == bytes.as_slice())
            {
                name.clone()
            } else {
                let name = uuid::Uuid::new_v4().to_string();
                std::fs::write(self.root.join(&name), bytes.as_slice())?;
                if let Some((old_name, _)) = self.files.insert(path.clone(), (name.clone(), bytes))
                {
                    newly_retired.push(old_name);
                }
                name
            };
            active_names.insert(name.clone());
            manifest.insert(path, json!({ "file":name, "mime":mime }));
        }
        self.files.retain(|path, (old_name, _)| {
            let keep = manifest.contains_key(path);
            if !keep {
                newly_retired.push(old_name.clone());
            }
            keep
        });
        for stale in std::mem::replace(&mut self.retired, newly_retired) {
            if !active_names.contains(&stale) {
                let _ = std::fs::remove_file(self.root.join(&stale));
            }
        }
        Ok(json!({ "cmd":"files", "files":manifest }))
    }
}

pub(super) struct Worker {
    reduced_motion: Option<bool>,
    tx: mpsc::Sender<CommandMessage>,
    process: Option<WorkerProcess>,
}

struct WorkerProcess {
    child: Child,
    reader: thread::JoinHandle<()>,
    writer: thread::JoinHandle<()>,
    root: PathBuf,
}

fn browser_temp_root(temp: &Path, name: &str) -> PathBuf {
    let root = temp.join(name);
    #[cfg(target_os = "linux")]
    {
        // Leave room in Linux's 108-byte sun_path (including NUL) for
        // Chromium's own temporary directory name and SingletonSocket.
        const MAX_CEF_TEMP_ROOT_BYTES: usize = 48;
        if !root.is_absolute()
            || root.to_str().is_none()
            || root.as_os_str().len() > MAX_CEF_TEMP_ROOT_BYTES
        {
            return Path::new("/tmp").join(name);
        }
    }
    root
}

impl Worker {
    pub(super) fn start(
        binary: &Path,
        viewport: Viewport,
        dark: bool,
        active: bool,
    ) -> Result<(Self, Arc<Inbox>)> {
        Self::start_inner(
            binary,
            viewport,
            dark,
            active,
            desegnos_core::CanvasDocument::CSP,
            None,
        )
    }

    pub(super) fn start_preview(
        binary: &Path,
        viewport: Viewport,
        dark: bool,
        active: bool,
        preview_origin: &str,
        preview_token: &str,
    ) -> Result<(Self, Arc<Inbox>)> {
        let csp = format!(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; frame-src {preview_origin};"
        );
        Self::start_inner(
            binary,
            viewport,
            dark,
            active,
            &csp,
            Some((preview_origin, preview_token)),
        )
    }

    fn start_inner(
        binary: &Path,
        viewport: Viewport,
        dark: bool,
        active: bool,
        csp: &str,
        preview: Option<(&str, &str)>,
    ) -> Result<(Self, Arc<Inbox>)> {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let root = browser_temp_root(
            &std::env::temp_dir(),
            &format!("desegnos-osr-{}", &suffix[..16]),
        );
        let dir = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = std::fs::DirBuilder::new();
                builder.mode(0o700);
                builder
            }
            #[cfg(not(unix))]
            {
                std::fs::DirBuilder::new()
            }
        };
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
        let reader_root = root.clone();
        let reader_ack = tx.clone();
        let reader = thread::spawn(move || {
            let result = read_events(stdout, &watcher, reader_root, &reader_ack);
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
            retired: Vec::new(),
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
        init["csp"] = csp.into();
        init["dark"] = dark.into();
        init["active"] = active.into();
        let reduced_motion = crate::platform::reduced_motion_preference();
        init["reducedMotion"] = json!(reduced_motion);
        if let Some((origin, token)) = preview {
            init["previewOrigin"] = origin.into();
            init["previewToken"] = token.into();
        }
        #[cfg(unix)]
        {
            init["shm"] = true.into();
        }
        let worker = Self {
            reduced_motion,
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

    /// Only send changes, including a transition back to the platform default.
    pub(super) fn sync_reduced_motion(&mut self, preference: Option<bool>) {
        if self.reduced_motion != preference {
            self.reduced_motion = preference;
            self.send(json!({"cmd":"reduced_motion","reducedMotion":preference}));
        }
    }

    pub(super) fn set_active(&self, active: bool) {
        self.send(json!({"cmd":"activation","active":active}));
    }

    pub(super) fn resize(&self, viewport: Viewport) {
        self.send(viewport.command("viewport"));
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

    #[cfg(test)]
    pub(super) fn dummy() -> Self {
        let (tx, _rx) = mpsc::channel();
        Self { reduced_motion: None, tx, process: None }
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

    #[cfg(target_os = "linux")]
    #[test]
    fn chromium_socket_root_preserves_short_temp_path_but_bounds_utf8_bytes() {
        let name = "desegnos-osr-0123456789abcdef";
        let short = Path::new("/tmp/dgs-short");
        assert_eq!(browser_temp_root(short, name), short.join(name));

        // Short by character count, but long in the bytes used by sun_path.
        let unicode = Path::new("/tmp").join("界".repeat(7));
        assert_eq!(browser_temp_root(&unicode, name), Path::new("/tmp").join(name));
        assert_eq!(browser_temp_root(Path::new("relative"), name), Path::new("/tmp").join(name));
    }

    #[test]
    fn cef_frame_deltas_preserve_pixels_outside_dirty_rects() {
        let mut frame = FrameBuffer::default();
        let base: Vec<u8> = [1, 1, 1, 255].repeat(6);
        let delta: Vec<u8> = [6, 6, 6, 255].repeat(2);
        frame
            .update(&mut base.as_slice(), 3, 2, &[[0, 0, 3, 2]], 24)
            .unwrap();
        frame
            .update(&mut delta.as_slice(), 3, 2, &[[1, 0, 1, 2]], 8)
            .unwrap();
        assert_eq!(
            &frame.pixels()[..12],
            &[1, 1, 1, 255, 6, 6, 6, 255, 1, 1, 1, 255]
        );
        assert_eq!(&frame.pixels()[..12], &frame.pixels()[12..]);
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

    #[test]
    fn cef_frame_handoff_moves_full_frame_without_cloning_and_patches_after_publish() {
        let mut frame = FrameBuffer::default();
        let base: Vec<u8> = [2, 2, 2, 255].repeat(6);
        let patch_bytes: Vec<u8> = [9, 9, 9, 255].repeat(2);
        frame
            .update(&mut base.as_slice(), 3, 2, &[[0, 0, 3, 2]], 24)
            .unwrap();
        let staged_ptr = frame.staged.as_ref().unwrap().as_ptr();
        let first = frame.take_image();
        // Zero-clone handoff: RenderImage owns the exact allocation produced by update().
        assert_eq!(first.as_bytes(0).unwrap().as_ptr(), staged_ptr);
        assert!(frame.staged.is_none());

        // Dirty-rect update after publish emits a sub-rect patch without copying or re-uploading the full frame.
        frame
            .update(&mut patch_bytes.as_slice(), 3, 2, &[[1, 0, 1, 2]], 8)
            .unwrap();
        assert!(
            frame.staged.is_none(),
            "post-publication small opaque dirty rect must not allocate a full-frame buffer"
        );
        let paint = frame.take_pending(2).into_paint();
        assert_eq!(first.as_bytes(0).unwrap(), base.as_slice());
        match paint.content {
            PaintContent::Patches(patches) => {
                assert_eq!(patches.len(), 1);
                assert_eq!(patches[0].rect, [1, 0, 1, 2]);
                assert_eq!(patches[0].image.as_bytes(0).unwrap(), patch_bytes.as_slice());
            }
            PaintContent::Full(_) => panic!("expected dirty-rect patch, not full-frame upload"),
        }
    }

    #[test]
    fn published_dirty_patch_survives_subsequent_disjoint_full_fallback() {
        use std::future::Future as _;
        let poll_next = |inbox: &Inbox| {
            let mut fut = std::pin::pin!(inbox.next());
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(item) => item.unwrap().1.unwrap(),
                Poll::Pending => panic!("expected ready paint"),
            }
        };
        let inbox = Inbox::default();
        let mut frame = FrameBuffer::default();
        let base_bytes: Vec<u8> = [2, 2, 2, 255].repeat(16);
        let p1_bytes: Vec<u8> = vec![9, 9, 9, 255];
        let p2_bytes: Vec<u8> = [7, 7, 7, 255].repeat(8);

        // 1. Publish a 4x4 opaque base frame and keep the RenderImage held.
        frame
            .update(&mut base_bytes.as_slice(), 4, 4, &[[0, 0, 4, 4]], 64)
            .unwrap();
        let pending = frame.take_pending(1);
        inbox.update(|queue| queue.frame = Some(pending));
        let PaintContent::Full(held_base) = poll_next(&inbox).content else {
            panic!("expected Full base frame");
        };

        // 2. Publish a 1x1 opaque dirty patch at (0, 0) while base is still held.
        inbox.reclaim_for(&mut frame);
        frame
            .update(&mut p1_bytes.as_slice(), 4, 4, &[[0, 0, 1, 1]], 4)
            .unwrap();
        let pending = frame.take_pending(2);
        inbox.update(|queue| queue.frame = Some(pending));
        let PaintContent::Patches(patches) = poll_next(&inbox).content else {
            panic!("expected Patches for 1x1 opaque dirty rect");
        };
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].rect, [0, 0, 1, 1]);

        // 3. Submit a disjoint 4x2 dirty rect at (0, 2), hitting the 50% fallback.
        inbox.reclaim_for(&mut frame);
        frame
            .update(&mut p2_bytes.as_slice(), 4, 4, &[[0, 2, 4, 2]], 32)
            .unwrap();
        let pending = frame.take_pending(3);
        inbox.update(|queue| queue.frame = Some(pending));
        let PaintContent::Full(rebuilt) = poll_next(&inbox).content else {
            panic!("expected Full fallback frame for 50% dirty rect");
        };

        // Original held base image is untouched.
        assert_eq!(held_base.as_bytes(0).unwrap(), base_bytes.as_slice());
        let bytes = rebuilt.as_bytes(0).unwrap();
        // (0, 0) retains the published 1x1 patch (9), (1, 0) retains base (2), rows 2..4 have (7).
        assert_eq!(&bytes[0..4], &[9, 9, 9, 255]);
        assert_eq!(&bytes[4..8], &[2, 2, 2, 255]);
        assert_eq!(&bytes[32..64], p2_bytes.as_slice());
    }

    #[test]
    fn cef_read_events_coalesces_unconsumed_frames_and_acks_shm_slots() {
        let dir = std::env::temp_dir().join(format!(
            "desegnos-shm-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".frame-0"), [3, 3, 3, 255].repeat(6)).unwrap();
        std::fs::write(dir.join(".frame-1"), [7, 7, 7, 255].repeat(2)).unwrap();

        let stream = concat!(
            "{\"event\":\"paint\",\"generation\":1,\"width\":3,\"height\":2,\"rects\":[[0,0,3,2]],\"bytes\":24,\"slot\":0}\n",
            "{\"event\":\"paint\",\"generation\":2,\"width\":3,\"height\":2,\"rects\":[[1,0,1,2]],\"bytes\":8,\"slot\":1}\n",
        );
        let inbox = Inbox::default();
        let (tx, rx) = mpsc::channel();
        read_events(stream.as_bytes(), &inbox, dir.clone(), &tx).unwrap();

        let acks: Vec<Value> = rx
            .try_iter()
            .map(|msg| match msg {
                CommandMessage::Json(v) => v,
                CommandMessage::Files(_) => panic!("unexpected files command"),
            })
            .collect();
        assert_eq!(
            acks,
            vec![
                json!({"cmd":"frame_ack","slot":0}),
                json!({"cmd":"frame_ack","slot":1}),
            ]
        );

        let pending = inbox.0.lock().unwrap().frame.take().unwrap();
        let paint = pending.into_paint();
        assert_eq!(paint.generation, 2);
        let PaintContent::Full(image) = paint.content else {
            panic!("expected coalesced full frame");
        };
        assert_eq!(
            image.as_bytes(0).unwrap(),
            &[
                3, 3, 3, 255, 7, 7, 7, 255, 3, 3, 3, 255,
                3, 3, 3, 255, 7, 7, 7, 255, 3, 3, 3, 255,
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn des335_unpremultiplies_cef_bgra_and_replaces_translucent_dirty_rects() {
        // Reproduces DES-335: #f2e9cf = RGB(242, 233, 207) at 54% opacity (a = 138).
        // CEF OSR OnPaint emits premultiplied BGRA: [112, 126, 131, 138].
        let mut frame = FrameBuffer::default();
        let premul_bgra = [112u8, 126, 131, 138];
        let full_in = premul_bgra.repeat(4); // 2x2
        frame
            .update(&mut full_in.as_slice(), 2, 2, &[[0, 0, 2, 2]], 16)
            .unwrap();
        let first = frame.take_image();
        let first_px = &first.as_bytes(0).unwrap()[0..4];
        assert_eq!(
            first_px,
            &[207, 233, 242, 138],
            "CEF premultiplied BGRA must unpremultiply to exact straight BGRA for GPUI RenderImage"
        );
        // Simulate GPUI's SRC_ALPHA / INV_SRC_ALPHA blend over white (255, 255, 255):
        let a = f64::from(first_px[3]) / 255.0;
        let out_r = (a * f64::from(first_px[2]) + (1.0 - a) * 255.0).round() as u8;
        let out_g = (a * f64::from(first_px[1]) + (1.0 - a) * 255.0).round() as u8;
        let out_b = (a * f64::from(first_px[0]) + (1.0 - a) * 255.0).round() as u8;
        assert_eq!(
            (out_r, out_g, out_b),
            (248, 243, 229),
            "Compositing straight BGRA over white must match canvas RGB(248,243,229), not darkened (188,185,178)"
        );

        // Verify 0%, 25%, 50%, 75%, 100% alpha round-trip cleanly without dark double-multiplication.
        for (alpha_u8, r, g, b) in [
            (0u8, 0u8, 0u8, 0u8),
            (64, 242, 233, 207),
            (128, 242, 233, 207),
            (191, 242, 233, 207),
            (255, 242, 233, 207),
        ] {
            let pm = |c: u8| ((u32::from(c) * u32::from(alpha_u8) + 127) / 255) as u8;
            let mut px = [pm(b), pm(g), pm(r), alpha_u8];
            let has_alpha = unpremultiply_bgra_in_place(&mut px);
            assert_eq!(has_alpha, alpha_u8 < 255);
            if alpha_u8 == 0 {
                assert_eq!(px, [0, 0, 0, 0]);
            } else {
                assert!((i16::from(px[2]) - i16::from(r)).abs() <= 2);
                assert!((i16::from(px[1]) - i16::from(g)).abs() <= 2);
                assert!((i16::from(px[0]) - i16::from(b)).abs() <= 2);
                assert_eq!(px[3], alpha_u8);
            }
        }

        // Dirty-rect clearing pixel (0,0) to transparent [0,0,0,0] on a translucent frame
        // must replace pixels via PaintContent::Full (never alpha-blend a patch over stale pixels)
        // and must NOT double-unpremultiply untouched sibling pixels!
        frame
            .update(&mut [0u8, 0, 0, 0].as_slice(), 2, 2, &[[0, 0, 1, 1]], 4)
            .unwrap();
        let paint = frame.take_pending(2).into_paint();
        let PaintContent::Full(updated) = paint.content else {
            panic!("Translucent frame dirty rect must emit Full replacement, not alpha-blended Patches");
        };
        let bytes = updated.as_bytes(0).unwrap();
        assert_eq!(&bytes[0..4], &[0, 0, 0, 0], "Cleared pixel must become fully transparent");
        assert_eq!(
            &bytes[4..8],
            &[207, 233, 242, 138],
            "Untouched translucent pixel must not be unpremultiplied a second time"
        );
    }

    #[test]
    fn cef_warm_file_updates_prune_retired_assets_instead_of_accumulating() {
        let dir = std::env::temp_dir().join(format!(
            "desegnos-files-prune-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = Files {
            root: dir.clone(),
            files: BTreeMap::new(),
            retired: Vec::new(),
        };
        let unchanged = Arc::new(b"shared-bridge-script".to_vec());
        for step in 0..20usize {
            let entries = vec![
                Asset {
                    path: "/__editor_bridge__.js".into(),
                    mime: "text/javascript",
                    bytes: Arc::clone(&unchanged),
                },
                Asset {
                    path: format!("/page-{step}.html"),
                    mime: "text/html",
                    bytes: Arc::new(format!("<h1>Page {step}</h1>").into_bytes()),
                },
                Asset {
                    path: "/styles.css".into(),
                    mime: "text/css",
                    bytes: Arc::new(format!("body {{ opacity: 0.{step}; }}").into_bytes()),
                },
            ];
            files.update(entries).unwrap();
        }
        let disk_count = std::fs::read_dir(&dir).unwrap().count();
        // 3 active files + at most 2 retired files from the immediately preceding switch.
        assert!(
            disk_count <= 5,
            "expected bounded retained asset files, found {disk_count}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn length_prefixed_ipc_frames_handle_dense_payloads_and_reject_oversized() {
        let mut wire = Vec::new();
        let sizes = [58_000usize, 65_535, 65_537, 250_000];
        let mut expected = Vec::new();
        for &target_len in &sizes {
            let mut payload = String::from("{\"token\":\"t\",\"bounds\":{");
            let mut i = 0usize;
            while payload.len() < target_len {
                payload.push_str(&format!("\"id-{i}\":[{i},0,10,10],\"q\":\"a\\\"b\\n✓\","));
                i += 1;
            }
            payload.push_str("\"end\":true}}");
            let header = format!("{{\"event\":\"ipc\",\"bytes\":{}}}\n", payload.len());
            wire.extend_from_slice(header.as_bytes());
            wire.extend_from_slice(payload.as_bytes());
            expected.push(payload);
        }

        let inbox = Inbox::default();
        let (ack_tx, _ack_rx) = mpsc::channel();
        read_events(std::io::Cursor::new(wire), &inbox, PathBuf::new(), &ack_tx).unwrap();
        let received: Vec<String> = inbox
            .0
            .lock()
            .unwrap()
            .events
            .drain(..)
            .filter_map(|e| match e {
                Event::Ipc(msg) => Some(msg),
                _ => None,
            })
            .collect();
        assert_eq!(received.len(), expected.len());
        assert_eq!(received, expected);

        // Oversized (> MAX_IPC_BYTES) header is rejected cleanly.
        let oversized = format!("{{\"event\":\"ipc\",\"bytes\":{}}}\n", MAX_IPC_BYTES + 1);
        let err = read_events(
            std::io::Cursor::new(oversized.into_bytes()),
            &Inbox::default(),
            PathBuf::new(),
            &ack_tx,
        )
        .unwrap_err();
        assert!(err.to_string().contains("exceeds limit"), "{err}");
    }
}
