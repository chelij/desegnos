use super::*;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};

type SurfaceBatch = (u64, Arc<str>, Vec<(TileKey, Rect)>);
type PendingTile = (TileKey, u64, Arc<str>, Rect);
const OVERVIEW_LEVEL: i32 = i32::MIN;
const MAX_CACHED_TILE_SVG_BYTES: usize = 16 * 1024 * 1024;
const TILE_MARGIN_BYTES: usize = 4 * 1024 * 1024;
const TILE_MARGIN_COUNT: usize = 8;

const MAX_CACHED_INTERIOR_SVG_BYTES: usize = 4 * 1024 * 1024;

type InteriorTrees = (resvg::usvg::Tree, resvg::usvg::Tree);

struct ParsedTileArtwork {
    source: std::sync::Weak<str>,
    tree: resvg::usvg::Tree,
    interior: OnceCell<Option<InteriorTrees>>,
}

struct GuardedSource<'a> {
    svg: &'a str,
    cache: Option<&'a OnceCell<Option<InteriorTrees>>>,
}

fn canvas_svg_scheme(svg: &str) -> Option<(&str, &str)> {
    let (scheme, artwork) = svg.strip_prefix("<!--desegnos-appearance:")?.split_once("-->")?;
    matches!(scheme, "light" | "dark").then_some((scheme, artwork))
}

fn parse_tile_artwork(svg: &str) -> Option<resvg::usvg::Tree> {
    use resvg::usvg::{ImageHrefResolver, Options, Tree};
    let mut options = Options::default();
    if let Some((scheme, _)) = canvas_svg_scheme(svg) {
        let default = ImageHrefResolver::default_data_resolver();
        options.image_href_resolver.resolve_data = Box::new(move |mime, bytes, options| {
            let bytes = if mime == "image/svg+xml" {
                desegnos_core::svg_for_scheme(&bytes, scheme).map(Arc::new).unwrap_or(bytes)
            } else {
                bytes
            };
            default(mime, bytes, options)
        });
    }
    Tree::from_str(svg, &options).ok()
}

fn cached_tile_artwork<'a>(
    cache: &'a mut Option<ParsedTileArtwork>,
    svg: &Arc<str>,
) -> Option<&'a ParsedTileArtwork> {
    let source = Arc::downgrade(svg);
    if cache.as_ref().is_none_or(|entry| !entry.source.ptr_eq(&source)) {
        *cache = parse_tile_artwork(svg).map(|tree| ParsedTileArtwork {
            source,
            tree,
            interior: OnceCell::new(),
        });
    }
    cache.as_ref()
}


fn overview_scale(surface: Rect) -> f64 {
    (1440. / surface.width.max(surface.height).max(1.)).min(1.)
}

fn has_current_overview(tile: Option<&CanvasTile>, revision: u64) -> bool {
    tile.is_some_and(|tile| tile.overview_revision == Some(revision))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RasterRequest {
    project: Uuid,
    level: i32,
    draft: bool,
    interactive: bool,
    versions: Vec<((Uuid, Uuid), u64)>,
}

#[derive(Default)]
pub(super) struct TileRaster {
    epoch: Arc<AtomicU64>,
    active: Option<(u64, RasterRequest)>,
    queued: Option<RasterRequest>,
    focus: Option<(u64, TileKey)>,
    artwork: Option<ParsedTileArtwork>,
    margin: Vec<TileKey>,
}

impl TileRaster {
    pub(super) fn discard(&mut self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.active = None;
        self.queued = None;
        self.focus = None;
        self.artwork = None;
        self.margin.clear();
    }

    fn start(&mut self, request: RasterRequest) -> Option<(u64, Arc<AtomicU64>)> {
        if let Some((active_epoch, active)) = &self.active {
            if active == &request {
                if self.queued.take().is_some() {
                    self.epoch.store(*active_epoch, Ordering::SeqCst);
                }
                return None;
            }
            if self.queued.as_ref() != Some(&request) {
                let keep_running_interactive = active.interactive
                    && request.interactive
                    && active.project == request.project
                    && active.level == request.level;
                self.queued = Some(request);
                if !keep_running_interactive {
                    self.epoch.fetch_add(1, Ordering::SeqCst);
                }
            }
            return None;
        }
        self.queued = None;
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.active = Some((epoch, request));
        Some((epoch, self.epoch.clone()))
    }

    fn is_active(&self, epoch: u64) -> bool {
        self.active.as_ref().is_some_and(|(active, _)| *active == epoch)
    }

    fn finish(&mut self, epoch: u64) -> bool {
        let active_epoch = match self.active.as_ref() {
            Some((active_epoch, _)) if *active_epoch == epoch => *active_epoch,
            _ => return false,
        };
        self.active = None;
        self.focus = None;
        self.epoch.load(Ordering::SeqCst) == active_epoch
    }

    fn take_queued(&mut self) -> Option<RasterRequest> {
        self.queued.take()
    }
}

type TileCompletion = (TileKey, CanvasTile);

#[derive(Default)]
struct FocusReply(std::sync::Mutex<(Option<Option<TileCompletion>>, Option<std::task::Waker>)>);

impl FocusReply {
    fn publish(&self, tile: Option<TileCompletion>) {
        let mut state = self.0.lock().expect("focus reply");
        state.0 = Some(tile);
        if let Some(waker) = state.1.take() {
            drop(state);
            waker.wake();
        }
    }

    async fn receive(&self) -> Option<TileCompletion> {
        std::future::poll_fn(|cx| {
            let mut state = self.0.lock().expect("focus reply");
            if let Some(tile) = state.0.take() {
                std::task::Poll::Ready(tile)
            } else {
                state.1 = Some(cx.waker().clone());
                std::task::Poll::Pending
            }
        })
        .await
    }
}

struct FocusPublisher(Option<Arc<FocusReply>>);

impl Drop for FocusPublisher {
    fn drop(&mut self) {
        if let Some(reply) = self.0.take() {
            reply.publish(None);
        }
    }
}

fn contains_point(bounds: Rect, x: f64, y: f64) -> bool {
    x >= bounds.x && x < bounds.x + bounds.width && y >= bounds.y && y < bounds.y + bounds.height
}

fn tile_in_current_generation(
    tile_generation: u64,
    overview_revision: Option<u64>,
    revision: u64,
    current_generation: u64,
) -> bool {
    match overview_revision {
        Some(tile_revision) => tile_revision == revision,
        None => tile_generation == current_generation,
    }
}

fn tile_matches_camera(key: &TileKey, overview_revision: Option<u64>, current_level: i32) -> bool {
    overview_revision.is_some() || key.2 == current_level
}

fn should_paint_overview(
    detail_complete: bool,
    overview_allowed: bool,
    overview_ready: bool,
) -> bool {
    !detail_complete && overview_allowed && overview_ready
}

fn should_defer_detail(
    now: Instant,
    motion: Option<DetailMotion>,
    overview_allowed: bool,
    overview_ready: bool,
) -> bool {
    motion.is_some_and(|motion| now < motion.deadline()) && overview_allowed && overview_ready
}

fn tile_supersedes(previous: Option<&CanvasTile>, tile: &CanvasTile, overview: bool) -> bool {
    previous.is_none_or(|previous| {
        previous.generation < tile.generation
            || (previous.generation == tile.generation
                && if overview {
                    previous.overview_revision != tile.overview_revision
                } else {
                    previous.draft && !tile.draft
                })
    })
}

type PictureKey = (Uuid, u32);

#[derive(Default)]
pub(super) struct PictureJobs {
    pending: BTreeSet<PictureKey>,
    running: BTreeSet<PictureKey>,
    wanted: BTreeMap<Uuid, u32>,
    epoch: u64,
    refresh: bool,
}

impl PictureJobs {
    pub(super) fn request(&mut self, key: PictureKey) {
        self.wanted.insert(key.0, key.1);
        self.pending
            .retain(|pending| pending.0 != key.0 || *pending == key);
        if !self.running.contains(&key) {
            self.pending.insert(key);
        }
    }

    pub(super) fn start_pending(&mut self) -> (u64, BTreeSet<PictureKey>) {
        let pending = std::mem::take(&mut self.pending);
        self.running.extend(pending.iter().copied());
        (self.epoch, pending)
    }

    pub(super) fn finish(&mut self, epoch: u64, key: PictureKey, resized: bool) -> bool {
        if epoch != self.epoch || !self.running.remove(&key) {
            return false;
        }
        let wanted = self.wanted.get(&key.0) == Some(&key.1);
        self.refresh |= resized && wanted;
        true
    }

    pub(super) fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.refresh)
    }

    pub(super) fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch.wrapping_add(1),
            ..Self::default()
        };
    }
}

pub(super) struct BrowserImage {
    pub image: Arc<RenderImage>,
    pub patches: Vec<super::canvas_worker::DirtyPatch>,
    pub dimensions: [usize; 2],
    pub artwork: Rect,
    pub crop: Rect,
}

pub(super) fn paint_canvas_layers(
    tiles: Vec<(Arc<RenderImage>, Rect)>,
    browser_images: [Option<BrowserImage>; 2],
    foreground: Option<(Arc<RenderImage>, Rect)>,
    offset: [f64; 2],
    zoom: f64,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = f64::from(window.scale_factor());
            let x = f64::from(bounds.origin.x) + offset[0];
            let y = f64::from(bounds.origin.y) + offset[1];
            let paint_tile = |window: &mut Window, image, rect: Rect| {
                let Some((left, width)) = tile_axis(x, rect.x, rect.width, zoom, scale) else {
                    return;
                };
                let Some((top, height)) = tile_axis(y, rect.y, rect.height, zoom, scale) else {
                    return;
                };
                let target = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
                let _ = window.paint_image(target, Corners::default(), image, 0, false);
            };
            for (image, rect) in tiles {
                paint_tile(window, image, rect);
            }
            for browser in browser_images.into_iter().flatten() {
                let rect = browser.crop;
                let Some((left, width)) = browser_axis(x, rect.x, rect.width, zoom, scale) else {
                    continue;
                };
                let Some((top, height)) = browser_axis(y, rect.y, rect.height, zoom, scale) else {
                    continue;
                };
                let target = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
                let clip = browser.artwork;
                let clip = Bounds::new(
                    point(px((x + clip.x * zoom) as f32), px((y + clip.y * zoom) as f32)),
                    size(px((clip.width * zoom) as f32), px((clip.height * zoom) as f32)),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                    let _ = window.paint_image(target, Corners::default(), browser.image, 0, false);
                    let [fw, fh] = browser.dimensions;
                    if fw > 0 && fh > 0 {
                        for patch in browser.patches {
                            let [px_i, py_i, pw_i, ph_i] = patch.rect;
                            if pw_i == 0 || ph_i == 0 {
                                continue;
                            }
                            let patch_rect = Rect {
                                x: rect.x + rect.width * (px_i as f64 / fw as f64),
                                y: rect.y + rect.height * (py_i as f64 / fh as f64),
                                width: rect.width * (pw_i as f64 / fw as f64),
                                height: rect.height * (ph_i as f64 / fh as f64),
                            };
                            let (pl, pw) =
                                browser_patch_axis(x, patch_rect.x, patch_rect.width, zoom, scale);
                            let (pt, ph) =
                                browser_patch_axis(y, patch_rect.y, patch_rect.height, zoom, scale);
                            let patch_target =
                                Bounds::new(point(px(pl), px(pt)), size(px(pw), px(ph)));
                            let _ = window.paint_image(
                                patch_target,
                                Corners::default(),
                                patch.image,
                                0,
                                false,
                            );
                        }
                    }
                });
            }
            if let Some((image, rect)) = foreground {
                paint_tile(window, image, rect);
            }
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .size_full()
}

fn browser_axis(origin: f64, start: f64, extent: f64, zoom: f64, scale: f64) -> Option<(f32, f32)> {
    let edge = |v: f64| ((origin + v * zoom) * scale).round();
    let first = edge(start);
    let last = edge(start + extent);
    // GPUI floors the origin and ceils the size after converting back to
    // device pixels. Tiny interior offsets only protect those two roundings.
    (last > first).then(|| (((first + 0.125) / scale) as f32,
                             ((last - first - 0.001) / scale) as f32))
}

fn browser_patch_axis(origin: f64, start: f64, extent: f64, zoom: f64, scale: f64) -> (f32, f32) {
    let edge = |v: f64| ((origin + v * zoom) * scale).round();
    let first = edge(start);
    let last = edge(start + extent).max(first + 1.);
    (((first + 0.125) / scale) as f32, ((last - first - 0.001) / scale) as f32)
}

fn tile_axis(origin: f64, start: f64, extent: f64, zoom: f64, scale: f64) -> Option<(f32, f32)> {
    let edge = |v: f64| ((origin + v * zoom) * scale).round();
    let first = edge(start);
    let last = edge(start + extent);
    (last > first).then(|| {
        (
            ((first + 0.25) / scale) as f32,
            ((last - first - 0.25) / scale) as f32,
        )
    })
}

fn tile_bounds(surface: Rect, edge: f64, col: i32, row: i32) -> Rect {
    let x = f64::from(col) * edge;
    let y = f64::from(row) * edge;
    Rect {
        x: surface.x + x,
        y: surface.y + y,
        width: edge.min(surface.width - x),
        height: edge.min(surface.height - y),
    }
}

fn margin_surface<'a>(
    surfaces: &'a [Surface],
    tile: &CanvasTile,
    &(page, size, tile_level, ..): &TileKey,
    level: i32,
) -> Option<&'a Surface> {
    if tile_level != level || tile.draft || tile.overview_revision.is_some() {
        return None;
    }
    surfaces.iter().find(|surface| {
        surface.page == page && surface.size == size && surface.generation == tile.generation
    })
}

fn take_margin_bytes(budget: &mut usize, image: &RenderImage) -> bool {
    let Some(bytes) = image.as_bytes(0) else {
        return false;
    };
    let Some(remaining) = budget.checked_sub(bytes.len()) else {
        return false;
    };
    *budget = remaining;
    true
}

fn sample_bgra(image: &RenderImage, rect: Rect, x: f64, y: f64) -> Option<[u8; 4]> {
    if !contains_point(rect, x, y) {
        return None;
    }
    let bytes = image.as_bytes(0)?;
    let size = image.size(0);
    let w = usize::try_from(size.width.0).ok()?;
    let h = usize::try_from(size.height.0).ok()?;
    let px = (((x - rect.x) / rect.width * w as f64) as usize).min(w.checked_sub(1)?);
    let py = (((y - rect.y) / rect.height * h as f64) as usize).min(h.checked_sub(1)?);
    let offset = py.checked_mul(w)?.checked_add(px)?.checked_mul(4)?;
    bytes.get(offset..)?.first_chunk().copied()
}

fn bgra_hex([b, g, r, _]: [u8; 4]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn sample_browser_hex(frames: [Option<BrowserImage>; 2], x: f64, y: f64) -> Option<String> {
    // Sample in reverse paint order: the high-density crop sits above the
    // overview, and neither contributes pixels outside the artboard clip.
    frames.into_iter().rev().flatten().find_map(|frame| {
        if !contains_point(frame.artwork, x, y) {
            return None;
        }
        let sample = {
            let [fw, fh] = frame.dimensions;
            let from_patch = if fw > 0 && fh > 0 {
                frame.patches.iter().rev().find_map(|patch| {
                    let [px_i, py_i, pw_i, ph_i] = patch.rect;
                    let patch_rect = Rect {
                        x: frame.crop.x + frame.crop.width * (px_i as f64 / fw as f64),
                        y: frame.crop.y + frame.crop.height * (py_i as f64 / fh as f64),
                        width: frame.crop.width * (pw_i as f64 / fw as f64),
                        height: frame.crop.height * (ph_i as f64 / fh as f64),
                    };
                    sample_bgra(&patch.image, patch_rect, x, y)
                })
            } else {
                None
            };
            from_patch.or_else(|| sample_bgra(&frame.image, frame.crop, x, y))
        };
        let [b, g, r, a] = sample?;
        match a {
            0 => None,
            255 => Some(bgra_hex([b, g, r, a])),
            _ => {
                let channel = |c| ((u16::from(c) * 255) / u16::from(a)).min(255) as u8;
                Some(bgra_hex([channel(b), channel(g), channel(r), a]))
            }
        }
    })
}

impl AppView {
    pub(super) fn sample_canvas_hex(&self, position: Point<Pixels>) -> Option<String> {
        let (x, y) = super::transform::camera_world(self.camera, position);
        if let Some(hex) = sample_browser_hex(self.cef_canvas.images(), x, y) {
            return Some(hex);
        }
        let surface = self.surfaces.iter().find(|s| contains_point(s.rect, x, y))?;
        let mut best: Option<(i32, Rect, &Arc<RenderImage>)> = None;
        for (key, tile) in &self.tiles {
            if key.0 != surface.page || key.1 != surface.size || tile.generation != surface.generation
            {
                continue;
            }
            let rect = if key.2 == OVERVIEW_LEVEL {
                surface.rect
            } else {
                let edge = 512. / 2_f64.powi(key.2);
                tile_bounds(surface.rect, edge, key.3, key.4)
            };
            if !contains_point(rect, x, y) {
                continue;
            }
            if best.is_none_or(|(lvl, _, _)| key.2 > lvl) {
                best = Some((key.2, rect, &tile.image));
            }
        }
        if let Some((_, rect, image)) = best
            && let Some(pixel) = sample_bgra(image, rect, x, y)
            && pixel[3] != 0
        {
            return Some(bgra_hex(pixel));
        }
        let page = self.session.project().page(surface.page).ok()?;
        super::property_colour::colour_hex(&page.background)
    }

    fn tiles_intersect(bounds: Rect, [left, top, right, bottom]: [f64; 4]) -> bool {
        bounds.width > 0.
            && bounds.height > 0.
            && bounds.x < right
            && bounds.y < bottom
            && left < bounds.x + bounds.width
            && top < bounds.y + bounds.height
    }

    pub(super) fn visible_tiles(
        &mut self,
        width: f64,
        height: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
        web_artwork: Option<(Uuid, Uuid)>,
    ) -> Vec<(Arc<RenderImage>, Rect)> {
        self.visible_tiles_in(
            Rect {
                x: LEFT,
                y: TOP,
                width: (width - LEFT - self.right_inset(width)).max(1.),
                height: (height - TOP - 24.).max(1.),
            },
            window,
            cx,
            web_artwork,
        )
    }
    pub(super) fn visible_tiles_in(
        &mut self,
        viewport: Rect,
        window: &mut Window,
        cx: &mut Context<Self>,
        web_artwork: Option<(Uuid, Uuid)>,
    ) -> Vec<(Arc<RenderImage>, Rect)> {
        let [x, y, zoom] = self.camera;
        let level = zoom.log2().ceil() as i32;
        let scale = 2f64.powi(level);
        let edge = 512. / scale;
        let draft = self.property_fields.slider_preview().is_some();
        let interactive = draft || self.has_drag_preview();
        let project = self.session.project().id;
        let revision = self.session.project().revision;
        let can_use_overview = !self.presenting() && self.display_project.is_none() && !draft;
        if self.tile_project != Some(project) {
            for (_, tile) in std::mem::take(&mut self.tiles) {
                let _ = window.drop_image(tile.image);
            }
            self.tile_project = Some(project);
            self.painted_tile_level = None;
        }
        let mut margin = std::mem::take(&mut self.tile_raster.margin);
        for key in margin.drain(..) {
            let valid = can_use_overview
                && self.tiles.get(&key).is_some_and(|tile| {
                    margin_surface(&self.surfaces, tile, &key, level).is_some()
                });
            if !valid && let Some(tile) = self.tiles.remove(&key) {
                let _ = window.drop_image(tile.image);
            }
        }
        let fallback = self.painted_tile_level.filter(|old| *old != level);
        let mut using_fallback = false;
        let mut visible = BTreeSet::new();
        let mut result = vec![];
        let mut pending = vec![];
        let mut dropped = vec![];
        let mut deferred_detail = false;
        let mut focus_index = None;
        let pointer = window.mouse_position();
        let (mx, my) = (f64::from(pointer.x), f64::from(pointer.y));
        let focus_allowed = level >= 1
            && matches!(self.detail_motion, Some(DetailMotion::Zoom(deadline))
                if Instant::now().saturating_duration_since(deadline) <= Duration::from_millis(90))
            && contains_point(viewport, mx, my);
        let active_focus = self
            .tile_raster
            .focus
            .filter(|(epoch, _)| self.tile_raster.epoch.load(Ordering::SeqCst) == *epoch)
            .map(|(_, key)| key);
        for surface in &self.surfaces {
            let covered_by_web = web_artwork == Some((surface.page, surface.size));
            if self.presenting()
                && self
                    .play
                    .as_ref()
                    .is_some_and(|p| surface.page != p.boundary || surface.size != p.size)
            {
                continue;
            }
            let r = surface.rect;
            let left = ((viewport.x - x) / zoom - r.x).max(0.);
            let top = ((viewport.y - y) / zoom - r.y).max(0.);
            let right = ((viewport.x + viewport.width - x) / zoom - r.x).min(r.width);
            let bottom = ((viewport.y + viewport.height - y) / zoom - r.y).min(r.height);
            if left >= right || top >= bottom || covered_by_web {
                continue;
            }
            let overview_key = (surface.page, surface.size, OVERVIEW_LEVEL, 0, 0);
            let overview_ready = has_current_overview(self.tiles.get(&overview_key), revision);
            let defer_detail = should_defer_detail(
                Instant::now(),
                self.detail_motion,
                can_use_overview,
                overview_ready,
            );
            visible.insert(overview_key);
            if can_use_overview && !overview_ready {
                pending.push((
                    overview_key,
                    surface.generation,
                    surface.svg.clone(),
                    Rect {
                        x: 0.,
                        y: 0.,
                        width: r.width,
                        height: r.height,
                    },
                ));
            }
            let mut found_all = true;
            let start = result.len();
            let mut early_detail = None;
            for row in (top / edge).floor() as i32..(bottom / edge).ceil() as i32 {
                for col in (left / edge).floor() as i32..(right / edge).ceil() as i32 {
                    let key = (surface.page, surface.size, level, col, row);
                    visible.insert(key);
                    let tx = col as f64 * edge;
                    let ty = row as f64 * edge;
                    let w = edge.min(r.width - tx);
                    let h = edge.min(r.height - ty);
                    let bounds = Rect {
                        x: tx,
                        y: ty,
                        width: w,
                        height: h,
                    };
                    let dirty_skip = self.has_drag_preview()
                        && self.drag_dirty_rect.is_some_and(|(dirty_page, dirty_world)| {
                            dirty_page == surface.page
                                && self.tiles.get(&key).is_some_and(|tile| !tile.draft)
                                && !Self::tiles_intersect(
                                    Rect {
                                        x: r.x + bounds.x,
                                        y: r.y + bounds.y,
                                        width: bounds.width,
                                        height: bounds.height,
                                    },
                                    [
                                        dirty_world.x,
                                        dirty_world.y,
                                        dirty_world.x + dirty_world.width,
                                        dirty_world.y + dirty_world.height,
                                    ],
                                )
                        });
                    if !dirty_skip
                        && self.tiles.get(&key).is_none_or(|tile| {
                            tile.generation != surface.generation || (tile.draft && !draft)
                        })
                    {
                        if defer_detail {
                            deferred_detail = true;
                        } else {
                            if focus_allowed
                                && can_use_overview
                                && overview_ready
                                && contains_point(
                                    bounds,
                                    (mx - x) / zoom - r.x,
                                    (my - y) / zoom - r.y,
                                )
                            {
                                focus_index = Some(pending.len());
                            }
                            pending.push((key, surface.generation, surface.svg.clone(), bounds));
                        }
                    }
                    if let Some(tile) = self.tiles.get(&key) {
                        let draw = (tile.image.clone(), tile_bounds(r, edge, col, row));
                        if active_focus == Some(key) && tile.generation == surface.generation {
                            early_detail = Some(draw.clone());
                        }
                        result.push(draw);
                    } else {
                        found_all = false;
                    }
                }
            }
            let sharper_fallback = if !found_all
                && let Some(old) = fallback
                && 2_f64.powi(old) > overview_scale(r)
            {
                let old_edge = 512. / 2_f64.powi(old);
                let previous = self
                    .tiles
                    .range(
                        (surface.page, surface.size, old, i32::MIN, i32::MIN)
                            ..=(surface.page, surface.size, old, i32::MAX, i32::MAX),
                    )
                    .filter_map(|(key @ &(_, _, _, col, row), tile)| {
                        if tile.generation != surface.generation || tile.draft {
                            return None;
                        }
                        let bounds = tile_bounds(r, old_edge, col, row);
                        Self::tiles_intersect(
                            bounds,
                            [r.x + left, r.y + top, r.x + right, r.y + bottom],
                        )
                        .then_some((*key, tile.image.clone(), bounds))
                    })
                    .collect::<Vec<_>>();
                let expected = ((right / old_edge).ceil() as i32 - (left / old_edge).floor() as i32).max(0) as usize
                    * ((bottom / old_edge).ceil() as i32 - (top / old_edge).floor() as i32).max(0) as usize;
                (expected > 0 && previous.len() >= expected).then_some(previous)
            } else {
                None
            };
            if let Some(previous) = sharper_fallback {
                using_fallback = true;
                result.truncate(start);
                for (key, image, bounds) in previous {
                    visible.insert(key);
                    result.push((image, bounds));
                }
                if let Some(detail) = early_detail {
                    result.push(detail);
                }
            } else if should_paint_overview(found_all, can_use_overview, overview_ready) {
                result.truncate(start);
                result.push((self.tiles[&overview_key].image.clone(), r));
                if let Some(detail) = early_detail {
                    result.push(detail);
                }
            } else if !found_all && let Some(old) = fallback {
                let old_edge = 512. / 2_f64.powi(old);
                let previous = self
                    .tiles
                    .range(
                        (surface.page, surface.size, old, i32::MIN, i32::MIN)
                            ..=(surface.page, surface.size, old, i32::MAX, i32::MAX),
                    )
                    .filter_map(|(key @ &(_, _, _, col, row), tile)| {
                        let bounds = tile_bounds(r, old_edge, col, row);
                        Self::tiles_intersect(
                            bounds,
                            [r.x + left, r.y + top, r.x + right, r.y + bottom],
                        )
                        .then_some((*key, tile.image.clone(), bounds))
                    })
                    .collect::<Vec<_>>();
                if !previous.is_empty() {
                    using_fallback = true;
                    result.truncate(start);
                    for (key, image, bounds) in previous {
                        visible.insert(key);
                        result.push((image, bounds));
                    }
                }
            }
        }
        if deferred_detail {
            self.arm_detail_refresh(window, cx);
        }
        if !using_fallback {
            self.painted_tile_level = Some(level);
        }
        let nearby = [
            (viewport.x - x) / zoom - edge,
            (viewport.y - y) / zoom - edge,
            (viewport.x + viewport.width - x) / zoom + edge,
            (viewport.y + viewport.height - y) / zoom + edge,
        ];
        let mut budget = TILE_MARGIN_BYTES;
        self.tiles.retain(|key, tile| {
            if visible.contains(key) {
                return true;
            }
            if can_use_overview
                && budget != 0
                && margin.len() < TILE_MARGIN_COUNT
                && let Some(surface) = margin_surface(&self.surfaces, tile, key, level)
                && Self::tiles_intersect(tile_bounds(surface.rect, edge, key.3, key.4), nearby)
                && take_margin_bytes(&mut budget, &tile.image)
            {
                margin.push(*key);
                return true;
            }
            dropped.push(tile.image.clone());
            false
        });
        self.tile_raster.margin = margin;
        for image in dropped {
            let _ = window.drop_image(image);
        }
        if !pending.is_empty() {
            let raster_scale = if draft { scale * 0.5 } else { scale };
            let versions = self
                .surfaces
                .iter()
                .map(|surface| ((surface.page, surface.size), surface.generation))
                .collect();
            let request = RasterRequest {
                project,
                level,
                draft,
                interactive,
                versions,
            };
            if let Some((epoch, token)) = self.tile_raster.start(request.clone()) {
                let focus = focus_index.filter(|_| pending.len() > 1).map(|index| {
                    pending.swap(0, index);
                    pending[0].0
                });
                self.render_tiles(
                    pending,
                    focus,
                    draft,
                    raster_scale,
                    request,
                    epoch,
                    token,
                    window,
                    cx,
                );
            }
        }
        result
    }

    fn has_drag_preview(&self) -> bool {
        self.display_project.is_some()
            && (self.drag.is_some()
                || self.reference_resize.is_some()
                || self.property_fields.slider_preview().is_some())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tiles(
        &mut self,
        pending: Vec<PendingTile>,
        focus: Option<TileKey>,
        draft: bool,
        scale: f64,
        request: RasterRequest,
        epoch: u64,
        token: Arc<AtomicU64>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let revision = self.session.project().revision;
        let early = focus.map(|_| Arc::new(FocusReply::default()));
        let background_reply = early.clone();
        let mut artwork = self.tile_raster.artwork.take();
        let task = cx.background_spawn(async move {
            let mut early = FocusPublisher(background_reply);
            let is_current = || token.load(Ordering::SeqCst) == epoch;
            let mut grouped: Vec<SurfaceBatch> = Vec::new();
            for (key, generation, svg, bounds) in pending {
                match grouped
                    .iter_mut()
                    .find(|(_, existing, _)| Arc::ptr_eq(existing, &svg))
                {
                    Some((_, _, tiles)) => tiles.push((key, bounds)),
                    None => grouped.push((generation, svg, vec![(key, bounds)])),
                }
            }
            let mut tiles = Vec::new();
            for (index, (generation, svg, batch)) in grouped.into_iter().enumerate() {
                if !is_current() {
                    break;
                }
                let uncached;
                let (tree, interior) =
                    if index == 0 && !draft && svg.len() <= MAX_CACHED_TILE_SVG_BYTES {
                        let cached = cached_tile_artwork(&mut artwork, &svg);
                        (
                            cached.map(|entry| &entry.tree),
                            cached
                                .filter(|_| svg.len() <= MAX_CACHED_INTERIOR_SVG_BYTES)
                                .map(|entry| &entry.interior),
                        )
                    } else {
                        uncached = parse_tile_artwork(&svg);
                        (uncached.as_ref(), None)
                    };
                let (overviews, detail): (Vec<_>, Vec<_>) = batch
                    .into_iter()
                    .partition(|(key, _)| key.2 == OVERVIEW_LEVEL);
                for overview in overviews {
                    let low_scale = overview_scale(overview.1);
                    if !is_current() {
                        break;
                    }
                    raster_parsed_tiles_emitting(
                        tree, None, &[overview], low_scale, is_current, |key, image| {
                            tiles.push((key, CanvasTile {
                                generation,
                                draft: false,
                                overview_revision: Some(revision),
                                image,
                            }));
                        },
                    );
                }
                raster_parsed_tiles_emitting(
                    tree,
                    (!draft).then_some(GuardedSource {
                        svg: &svg,
                        cache: interior,
                    }),
                    &detail,
                    scale,
                    is_current,
                    |key, image| {
                        let tile = CanvasTile {
                            generation,
                            draft,
                            overview_revision: None,
                            image,
                        };
                        if focus == Some(key)
                            && let Some(reply) = early.0.take()
                        {
                            if is_current() && opaque_tile(&tile.image) {
                                reply.publish(Some((
                                    key,
                                    CanvasTile {
                                        image: tile.image.clone(),
                                        ..tile
                                    },
                                )));
                            } else {
                                reply.publish(None);
                            }
                        }
                        tiles.push((key, tile));
                    },
                );
            }
            (tiles, artwork)
        });
        cx.spawn_in(window, async move |app, cx| {
            if let Some(early) = early
                && let Some((key, tile)) = early.receive().await
            {
                let _ = app.update_in(cx, |s, window, cx| {
                    let (page, size, level, ..) = key;
                    let overview = (page, size, OVERVIEW_LEVEL, 0, 0);
                    if s.tile_raster.epoch.load(Ordering::SeqCst) != epoch
                        || s.session.project().id != request.project
                        || s.camera[2].log2().ceil() as i32 != level
                        || s.display_project.is_some()
                        || s.presenting()
                        || !has_current_overview(
                            s.tiles.get(&overview),
                            s.session.project().revision,
                        )
                        || !s.surfaces.iter().any(|surface| {
                            surface.page == page
                                && surface.size == size
                                && surface.generation == tile.generation
                        })
                        || !tile_supersedes(s.tiles.get(&key), &tile, false)
                    {
                        return;
                    }
                    s.tile_raster.focus = Some((epoch, key));
                    if let Some(previous) = s.tiles.insert(key, tile) {
                        let _ = window.drop_image(previous.image);
                    }
                    window.refresh();
                    cx.notify();
                });
            }
            let (tiles, artwork) = task.await;
            let _ = app.update_in(cx, |s, window, cx| {
                // An abandoned Home raster must not consume reopened work.
                if !s.tile_raster.is_active(epoch) {
                    return;
                }
                if s.session.project().id == request.project {
                    s.tile_raster.artwork = artwork.filter(|entry| {
                        entry.source.upgrade().is_some_and(|source| {
                            s.surfaces.iter().any(|surface| Arc::ptr_eq(&surface.svg, &source))
                        })
                    });
                }
                let current = s.tile_raster.finish(epoch);
                let queued = s.tile_raster.take_queued();
                let revision = s.session.project().revision;
                let current_level = s.camera[2].log2().ceil() as i32;
                if current && s.session.project().id == request.project {
                    let has_preview = s.has_drag_preview();
                    let versions: BTreeMap<_, _> = s
                        .surfaces
                        .iter()
                        .map(|surface| ((surface.page, surface.size), surface.generation))
                        .collect();
                    for (key, tile) in tiles {
                        let (page, size, ..) = key;
                        let Some(generation) = versions.get(&(page, size)) else {
                            continue;
                        };
                        if !tile_matches_camera(&key, tile.overview_revision, current_level) {
                            continue;
                        }
                        if !tile_in_current_generation(
                            tile.generation,
                            tile.overview_revision,
                            revision,
                            *generation,
                        ) && !(tile.overview_revision.is_none() && has_preview)
                        {
                            continue;
                        }
                        if !tile_supersedes(
                            s.tiles.get(&key),
                            &tile,
                            key.2 == OVERVIEW_LEVEL,
                        ) {
                            continue;
                        }
                        if let Some(previous) = s.tiles.insert(key, tile) {
                            let _ = window.drop_image(previous.image);
                        }
                    }
                    let edit_in_flight = s.native_busy
                        || s.pending.iter().any(|p| {
                            p.command == "edit_project" || p.command == "edit_project_delta"
                        })
                        || s.native_queue.iter().any(|(cmd, ..)| {
                            cmd == "edit_project" || cmd == "edit_project_delta"
                        });
                    if s.drag.is_none()
                        && !edit_in_flight
                        && s.drag_sprite
                            .as_ref()
                            .is_some_and(|sprite| sprite.settled_rect.is_some())
                    {
                        s.clear_drag_sprite(Some(window));
                    }
                }
                if current || queued.is_some() {
                    window.refresh();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
fn raster_surface_tiles(
    svg: &str,
    batch: &[(TileKey, Rect)],
    scale: f64,
) -> Vec<(TileKey, Arc<RenderImage>)> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok();
    raster_parsed_tiles(tree.as_ref(), batch, scale)
}

#[cfg(test)]
fn raster_parsed_tiles_legacy(
    tree: Option<&resvg::usvg::Tree>,
    batch: &[(TileKey, Rect)],
    scale: f64,
) -> Vec<(TileKey, Arc<RenderImage>)> {
    if batch.is_empty() {
        return Vec::new();
    }
    let blank = || {
        Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    };
    let Some(tree) = tree else {
        return batch.iter().map(|(key, _)| (*key, blank())).collect();
    };
    let mut left = batch
        .iter()
        .map(|(_, bounds)| bounds.x * scale)
        .fold(f64::INFINITY, f64::min);
    let mut top = batch
        .iter()
        .map(|(_, bounds)| bounds.y * scale)
        .fold(f64::INFINITY, f64::min);
    let mut right = batch
        .iter()
        .map(|(_, bounds)| (bounds.x + bounds.width) * scale)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut bottom = batch
        .iter()
        .map(|(_, bounds)| (bounds.y + bounds.height) * scale)
        .fold(f64::NEG_INFINITY, f64::max);
    // resvg clamps isolated/filtered layer sub-pixmaps to [-2*w, 3*w] × [-2*h, 3*h]
    // around the target pixmap. Narrow edge tiles panned into view can fall outside
    // that window and erase filtered/semi-transparent layers; expand the batch
    // pixmap when needed so the full page fits inside resvg's max_bbox.
    let full_w = f64::from(tree.size().width()) * scale;
    let full_h = f64::from(tree.size().height()) * scale;
    let min_w = (left / 2.0).max((full_w - left) / 3.0).ceil();
    let min_h = (top / 2.0).max((full_h - top) / 3.0).ceil();
    if right - left < min_w {
        let extra = min_w - (right - left);
        let shift_left = extra.min(left);
        left -= shift_left;
        right += (extra - shift_left).max(0.0);
    }
    if bottom - top < min_h {
        let extra = min_h - (bottom - top);
        let shift_top = extra.min(top);
        top -= shift_top;
        bottom += (extra - shift_top).max(0.0);
    }
    let width = (right - left).ceil().max(1.) as u32;
    let height = (bottom - top).ceil().max(1.) as u32;
    let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(width, height) else {
        return batch.iter().map(|(key, _)| (*key, blank())).collect();
    };
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::from_row(
            scale as f32,
            0.,
            0.,
            scale as f32,
            -left as f32,
            -top as f32,
        ),
        &mut pixmap.as_mut(),
    );
    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if pixel[3] > 0 && pixel[3] < 255 {
            let alpha = f32::from(pixel[3]) / 255.;
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) / alpha).round().min(255.) as u8;
            }
        }
    }
    batch
        .iter()
        .map(|(key, bounds)| {
            let x = (((bounds.x * scale - left).round().max(0.)) as usize).min(width as usize - 1);
            let y = (((bounds.y * scale - top).round().max(0.)) as usize).min(height as usize - 1);
            let w = ((bounds.width * scale).round().max(1.) as usize).min(width as usize - x);
            let h = ((bounds.height * scale).round().max(1.) as usize).min(height as usize - y);
            let mut buffer = image::RgbaImage::new(w as u32, h as u32);
            let pixels: &mut [u8] = &mut buffer;
            for row in 0..h {
                let source = ((y + row) * width as usize + x) * 4;
                let target = row * w * 4;
                pixels[target..target + w * 4].copy_from_slice(&data[source..source + w * 4]);
            }
            (
                *key,
                Arc::new(RenderImage::new([image::Frame::new(buffer)])),
            )
        })
        .collect()
}

#[cfg(test)]
fn raster_parsed_tiles(
    tree: Option<&resvg::usvg::Tree>,
    batch: &[(TileKey, Rect)],
    scale: f64,
) -> Vec<(TileKey, Arc<RenderImage>)> {
    let mut tiles = Vec::with_capacity(batch.len());
    raster_parsed_tiles_emitting(tree, None, batch, scale, || true, |key, image| {
        tiles.push((key, image));
    });
    tiles
}

fn interior_parts(svg: &str, tree: &resvg::usvg::Tree) -> Option<(String, String)> {
    let svg = canvas_svg_scheme(svg).map_or(svg, |(_, artwork)| artwork);
    let size = tree.size();
    let close = svg.find('>')? + 1;
    let prefix = &svg[..close];
    if prefix
        != format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {:.0} {:.0}\">",
            size.width(),
            size.height(),
            size.width(),
            size.height()
        )
    {
        return None;
    }
    let (defs, rest) = svg[close..].split_once("</defs>")?;
    let defs_inner = defs.strip_prefix("<defs>")?;
    let clip = format!(
        "<clipPath id=\"clip0\" clipPathUnits=\"userSpaceOnUse\"><rect x=\"0.000\" y=\"0.000\" width=\"{:.3}\" height=\"{:.3}\"/></clipPath>",
        f64::from(size.width()),
        f64::from(size.height())
    );
    if !defs_inner.starts_with(&clip) || defs_inner.matches("id=\"clip0\"").count() != 1 {
        return None;
    }
    let defs_rest = &defs_inner[clip.len()..];
    if defs_rest.contains("<filter") || defs_rest.contains("<mask") {
        return None;
    }
    let at = rest.find("<g clip-path=\"url(#clip0)\">")?;
    let paper = &rest[..at];
    let fill = paper
        .strip_prefix("<rect width=\"100%\" height=\"100%\" fill=\"")?
        .strip_suffix("\"/>")?;
    if fill.is_empty() || fill.contains(['<', '>', '"']) || fill.contains("url(") {
        return None;
    }
    let body = rest[at..]
        .strip_prefix("<g clip-path=\"url(#clip0)\">")?
        .strip_suffix("</g></svg>")?;
    if body.contains("transform=")
        || body.contains("filter=")
        || body.contains("mask=")
        || body.contains("mix-blend-mode")
        || body.contains("isolation")
        || body.contains("style=")
        || body.contains("<svg")
        || body.contains("image/svg+xml")
        || body.contains("url(#clip0)")
    {
        return None;
    }
    Some((
        format!("{prefix}{paper}</svg>"),
        format!("{prefix}{defs}</defs>{body}</svg>"),
    ))
}

fn parse_interior(svg: &str, tree: &resvg::usvg::Tree) -> Option<InteriorTrees> {
    let (paper, art) = interior_parts(svg, tree)?;
    Some((parse_tile_artwork(&paper)?, parse_tile_artwork(&art)?))
}

fn render_guarded_interior(
    source: GuardedSource<'_>,
    tree: &resvg::usvg::Tree,
    transform: resvg::tiny_skia::Transform,
    pixmap: &mut resvg::tiny_skia::Pixmap,
    scale: f64,
    left: f64,
    top: f64,
) -> bool {
    if scale != 2.0 && scale != 4.0 {
        return false;
    }
    if left.fract() != 0.0 || top.fract() != 0.0 {
        return false;
    }
    let full_width = f64::from(tree.size().width()) * scale;
    let full_height = f64::from(tree.size().height()) * scale;
    let right = left + f64::from(pixmap.width());
    let bottom = top + f64::from(pixmap.height());
    if left < 2.0 || top < 2.0 || right > full_width - 2.0 || bottom > full_height - 2.0 {
        return false;
    }
    let uncached;
    let parsed = if let Some(cache) = source.cache {
        cache.get_or_init(|| parse_interior(source.svg, tree))
    } else {
        uncached = parse_interior(source.svg, tree);
        &uncached
    };
    let Some((paper, art)) = parsed else {
        return false;
    };
    let Some(mut artwork) = resvg::tiny_skia::Pixmap::new(pixmap.width(), pixmap.height()) else {
        return false;
    };
    resvg::render(paper, transform, &mut pixmap.as_mut());
    resvg::render(art, transform, &mut artwork.as_mut());
    pixmap.draw_pixmap(
        0,
        0,
        artwork.as_ref(),
        &resvg::tiny_skia::PixmapPaint::default(),
        resvg::tiny_skia::Transform::identity(),
        None,
    );
    true
}

fn opaque_tile(image: &RenderImage) -> bool {
    image
        .as_bytes(0)
        .is_some_and(|bytes| bytes.iter().skip(3).step_by(4).all(|alpha| *alpha == 255))
}

fn raster_parsed_tiles_emitting(
    tree: Option<&resvg::usvg::Tree>,
    source: Option<GuardedSource<'_>>,
    batch: &[(TileKey, Rect)],
    scale: f64,
    is_current: impl Fn() -> bool,
    mut emit: impl FnMut(TileKey, Arc<RenderImage>),
) {
    if batch.is_empty() || !is_current() {
        return;
    }
    let blank = || {
        Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]))
    };
    let Some(tree) = tree else {
        for (key, _) in batch {
            if !is_current() {
                break;
            }
            emit(*key, blank());
        }
        return;
    };
    let mut left = batch
        .iter()
        .map(|(_, bounds)| bounds.x * scale)
        .fold(f64::INFINITY, f64::min);
    let mut top = batch
        .iter()
        .map(|(_, bounds)| bounds.y * scale)
        .fold(f64::INFINITY, f64::min);
    let mut right = batch
        .iter()
        .map(|(_, bounds)| (bounds.x + bounds.width) * scale)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut bottom = batch
        .iter()
        .map(|(_, bounds)| (bounds.y + bounds.height) * scale)
        .fold(f64::NEG_INFINITY, f64::max);
    // resvg clamps isolated/filtered layer sub-pixmaps to [-2*w, 3*w] × [-2*h, 3*h]
    // around the target pixmap. Narrow edge tiles panned into view can fall outside
    // that window and erase filtered/semi-transparent layers; expand the batch
    // pixmap when needed so the full page fits inside resvg's max_bbox.
    let full_w = f64::from(tree.size().width()) * scale;
    let full_h = f64::from(tree.size().height()) * scale;
    let min_w = (left / 2.0).max((full_w - left) / 3.0).ceil();
    let min_h = (top / 2.0).max((full_h - top) / 3.0).ceil();
    if right - left < min_w {
        let extra = min_w - (right - left);
        let shift_left = extra.min(left);
        left -= shift_left;
        right += (extra - shift_left).max(0.0);
    }
    if bottom - top < min_h {
        let extra = min_h - (bottom - top);
        let shift_top = extra.min(top);
        top -= shift_top;
        bottom += (extra - shift_top).max(0.0);
    }
    let width = (right - left).ceil().max(1.) as u32;
    let height = (bottom - top).ceil().max(1.) as u32;
    if !is_current() {
        return;
    }
    let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(width, height) else {
        for (key, _) in batch {
            if !is_current() {
                break;
            }
            emit(*key, blank());
        }
        return;
    };
    let transform = resvg::tiny_skia::Transform::from_row(
        scale as f32,
        0.,
        0.,
        scale as f32,
        -left as f32,
        -top as f32,
    );
    if !is_current() {
        return;
    }
    if !source.is_some_and(|source| {
        render_guarded_interior(source, tree, transform, &mut pixmap, scale, left, top)
    }) {
        resvg::render(tree, transform, &mut pixmap.as_mut());
    }
    let data = pixmap.data();
    for (key, bounds) in batch {
        if !is_current() {
            break;
        }
        let x = (((bounds.x * scale - left).round().max(0.)) as usize).min(width as usize - 1);
        let y = (((bounds.y * scale - top).round().max(0.)) as usize).min(height as usize - 1);
        let w = ((bounds.width * scale).round().max(1.) as usize).min(width as usize - x);
        let h = ((bounds.height * scale).round().max(1.) as usize).min(height as usize - y);
        let mut buffer = image::RgbaImage::new(w as u32, h as u32);
        let pixels: &mut [u8] = &mut buffer;
        for row in 0..h {
            let source = ((y + row) * width as usize + x) * 4;
            let target = row * w * 4;
            for (source, pixel) in data[source..source + w * 4]
                .as_chunks::<4>().0.iter()
                .zip(pixels[target..target + w * 4].as_chunks_mut::<4>().0.iter_mut())
            {
                pixel[0] = source[2];
                pixel[1] = source[1];
                pixel[2] = source[0];
                pixel[3] = source[3];
                if pixel[3] > 0 && pixel[3] < 255 {
                    let alpha = f32::from(pixel[3]) / 255.;
                    for channel in &mut pixel[..3] {
                        *channel = (f32::from(*channel) / alpha).round().min(255.) as u8;
                    }
                }
            }
        }
        emit(
            *key,
            Arc::new(RenderImage::new([image::Frame::new(buffer)])),
        );
    }
}

pub(super) struct DragSprite {
    pub(super) artboard: (Uuid, Uuid),
    pub(super) origin_bounds: Rect,
    pub(super) padded_bounds: Rect,
    pub(super) image: Option<Arc<RenderImage>>,
    pub(super) alt: bool,
    pub(super) settled_rect: Option<Rect>,
}

pub(super) fn raster_svg_region(svg: &str, region: Rect, scale: f64) -> Option<Arc<RenderImage>> {
    let tree = parse_tile_artwork(svg)?;
    let max_dim = 2048.0;
    let eff_scale = scale
        .min(max_dim / region.width.max(1.))
        .min(max_dim / region.height.max(1.))
        .max(0.25);
    let w = (region.width * eff_scale).ceil().max(1.) as u32;
    let h = (region.height * eff_scale).ceil().max(1.) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let transform = resvg::tiny_skia::Transform::from_row(
        eff_scale as f32,
        0.,
        0.,
        eff_scale as f32,
        -(region.x * eff_scale) as f32,
        -(region.y * eff_scale) as f32,
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let data = pixmap.data();
    let mut buffer = image::RgbaImage::new(w, h);
    let pixels: &mut [u8] = &mut buffer;
    for (source, pixel) in data.as_chunks::<4>().0.iter().zip(pixels.as_chunks_mut::<4>().0.iter_mut()) {
        pixel[0] = source[2];
        pixel[1] = source[1];
        pixel[2] = source[0];
        pixel[3] = source[3];
        if pixel[3] > 0 && pixel[3] < 255 {
            let alpha = f32::from(pixel[3]) / 255.;
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) / alpha).round().min(255.) as u8;
            }
        }
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::{
        AppView, Arc, BTreeMap, BrowserImage, PictureJobs, Rect, RenderImage, Surface, Uuid,
        raster_surface_tiles, sample_browser_hex, tile_axis, tile_supersedes,
    };

    #[test]
    fn eyedropper_samples_crop_at_its_world_offset_then_falls_back_to_the_overview() {
        let artwork = Rect {
            x: 20., y: 30., width: 4., height: 4.,
        };
        let crop = Rect {
            x: 23.5, y: 32., width: 1., height: 0.5,
        };
        let frame = |width, bytes, crop| BrowserImage {
            artwork,
            crop,
            patches: Vec::new(),
            dimensions: [width as usize, 1],
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::from_raw(width, 1, bytes).unwrap(),
            )])),
        };
        let sample = |x, y| {
            sample_browser_hex(
                [
                    Some(frame(1, vec![30, 20, 10, 255], artwork)),
                    Some(frame(
                        4,
                        vec![68, 34, 17, 255, 15, 220, 55, 255, 8, 7, 6, 255, 9, 9, 9, 255],
                        crop,
                    )),
                ],
                x,
                y,
            )
        };
        assert_eq!(sample(23.6, 32.25).as_deref(), Some("#112244"));
        assert_eq!(sample(23.8, 32.25).as_deref(), Some("#37dc0f"));
        assert_eq!(sample(23.8, 32.5).as_deref(), Some("#0a141e"));
        assert_eq!(sample(24.1, 32.25), None, "Clip the crop to the artboard");
    }

    #[test]
    fn margin_rejects_stale_draft_and_other_level_tiles_and_caps_rgba_bytes() {
        let page = Uuid::nil();
        let size = Uuid::from_u128(1);
        let key = (page, size, 1, 0, 0);
        let rect = Rect { x: 0., y: 0., width: 256., height: 256. };
        let svg = Arc::<str>::from(
            "<svg xmlns='http://www.w3.org/2000/svg' width='256' height='256'><rect width='256' height='256' fill='red'/></svg>",
        );
        let surfaces = [Surface { page, size, rect, svg: svg.clone(), generation: 10 }];
        let image = raster_surface_tiles(&svg, &[(key, rect)], 2.).pop().unwrap().1;
        let mut tile = super::CanvasTile { image, generation: 10, draft: false, overview_revision: None };
        assert!(super::margin_surface(&surfaces, &tile, &key, 1).is_some());
        assert!(super::margin_surface(&surfaces, &tile, &key, 2).is_none());
        assert!(super::margin_surface(&[], &tile, &key, 1).is_none());
        tile.generation = 9;
        assert!(super::margin_surface(&surfaces, &tile, &key, 1).is_none());
        tile.generation = 10;
        tile.draft = true;
        assert!(super::margin_surface(&surfaces, &tile, &key, 1).is_none());
        tile.draft = false;
        tile.overview_revision = Some(10);
        assert!(super::margin_surface(&surfaces, &tile, &key, 1).is_none());
        assert_eq!(tile.image.as_bytes(0).unwrap().len(), 512 * 512 * 4);
        let mut budget = super::TILE_MARGIN_BYTES;
        for _ in 0..4 {
            assert!(super::take_margin_bytes(&mut budget, &tile.image));
        }
        assert_eq!(budget, 0);
        assert!(!super::take_margin_bytes(&mut budget, &tile.image));
    }

    #[test]
    fn revoked_raster_emits_no_more_crops_and_a_fresh_run_finishes() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="64"><rect width="128" height="64" fill="blue" fill-opacity=".6"/></svg>"#;
        let tree = super::parse_tile_artwork(svg).unwrap();
        let batch = [0, 1].map(|x| {
            ((Uuid::nil(), Uuid::nil(), 3, x, 0), Rect {
                x: f64::from(x) * 64., y: 0., width: 64., height: 64.,
            })
        });
        let current = std::cell::Cell::new(false);
        let mut done = Vec::new();
        super::raster_parsed_tiles_emitting(Some(&tree), None, &batch, 1., || current.get(), |_, _| {
            panic!("revoked work published a crop");
        });
        current.set(true);
        super::raster_parsed_tiles_emitting(Some(&tree), None, &batch, 1., || current.get(), |key, image| {
            done.push((key, image));
            current.set(false);
        });
        assert_eq!(done.len(), 1);
        let fresh = super::raster_parsed_tiles(Some(&tree), &batch, 1.);
        assert_eq!(fresh.len(), 2);
        assert_eq!(done[0].0, fresh[0].0);
        assert_eq!(done[0].1.as_bytes(0), fresh[0].1.as_bytes(0));
    }

    #[test]
    fn focus_reveal_uses_exact_full_batch_pixels_and_requires_opaque_artwork() {
        let id = Uuid::nil();
        let mut batch = vec![
            ((id, id, 1, 0, 0), Rect { x: 0., y: 0., width: 8., height: 8. }),
            ((id, id, 1, 1, 0), Rect { x: 8., y: 0., width: 8., height: 8. }),
        ];
        assert!(super::contains_point(batch[0].1, 7.99, 3.));
        assert!(!super::contains_point(batch[0].1, 8., 3.));
        assert!(super::contains_point(batch[1].1, 8., 3.));

        for (paper, opaque) in [("<rect width='16' height='8' fill='white'/>", true), ("", false)] {
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='16' height='8'>{paper}<rect x='4' width='8' height='6' fill='red' opacity='.4'/></svg>");
            let normal = raster_surface_tiles(&svg, &batch, 2.);
            batch.swap(0, 1);
            let focus = raster_surface_tiles(&svg, &batch, 2.);
            assert_eq!(focus[0].0, normal[1].0);
            assert_eq!(super::opaque_tile(&focus[0].1), opaque);
            assert_eq!(focus[0].1.as_bytes(0), normal[1].1.as_bytes(0));
            assert_eq!(focus[1].1.as_bytes(0), normal[0].1.as_bytes(0));
            batch.swap(0, 1);
        }
    }

    #[test]
    fn guarded_detail_matches_clipped_artwork_across_a_page_edge_and_pan() {
        use desegnos_core::{
            Appearance, CanvasTemplate, ElementKind, Project, canvas_snapshot, empty_element,
        };
        use resvg::{tiny_skia as sk, usvg};

        let mut project = Project::untitled(
            "Tile parity".to_owned(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        let page = &mut project.pages[0];
        for i in 0..8 {
            let mut layer = empty_element(
                ElementKind::Box,
                Rect {
                    x: f64::from(i) * 6.25,
                    y: 33.125 + f64::from(i),
                    width: 95.875,
                    height: 66.25,
                },
            );
            layer.style.fill = Some(if i % 2 == 0 { "#f43178" } else { "#374890" }.into());
            layer.style.opacity = 0.59;
            layer.style.radius = 6.125;
            page.sizes[0].elements.push(layer);
        }
        for rotated in [false, true] {
            let page = &mut project.pages[0];
            if rotated {
                page.sizes[0].elements[0].rotation = 19.731;
            }
            let (page, size) = (page.id, page.sizes[0].id);
            let svg = canvas_snapshot(&project, page, size).unwrap().svg;
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            let interior = std::cell::OnceCell::new();
            for (scale, left, top, allowed) in [
                (4., 0., 128., false),
                (4., 256., 128., !rotated),
                (4., 264., 128., !rotated),
                (4., 264.5, 128., false),
                (2., 128., 64., !rotated),
                (1., 64., 32., false),
            ] {
                let tx = sk::Transform::from_row(scale, 0., 0., scale, -left, -top);
                let mut actual = sk::Pixmap::new(256, 256).unwrap();
                assert_eq!(
                    super::render_guarded_interior(
                        super::GuardedSource {
                            svg: &svg,
                            cache: Some(&interior),
                        },
                        &tree,
                        tx,
                        &mut actual,
                        scale.into(),
                        left.into(),
                        top.into()
                    ),
                    allowed
                );
                if left == 0. {
                    assert!(interior.get().is_none());
                } else {
                    assert_eq!(interior.get().is_some_and(Option::is_some), !rotated);
                }
                if allowed {
                    let mut expected = sk::Pixmap::new(256, 256).unwrap();
                    resvg::render(&tree, tx, &mut expected.as_mut());
                    assert!(actual.data() == expected.data());
                } else {
                    assert!(actual.data().iter().all(|&byte| byte == 0));
                }
            }
        }
    }

    #[test]
    fn overview_covers_a_full_page_until_every_detail_tile_is_ready() {
        let surface = Rect {
            x: 0.,
            y: 0.,
            width: 1440.,
            height: 900.,
        };
        let scale = super::overview_scale(surface);
        assert_eq!(surface.width * scale, 1440.);
        assert_eq!(surface.height * scale, 900.);

        assert!(super::should_paint_overview(false, true, true));
        assert!(!super::should_paint_overview(true, true, true));
        assert!(!super::should_paint_overview(false, false, true));
        assert!(!super::should_paint_overview(false, true, false));
    }

    #[test]
    fn detail_deferral_requires_a_live_deadline_and_a_ready_overview() {
        use std::time::{Duration, Instant};

        let now = Instant::now();
        use super::DetailMotion;

        let deadline = now + DetailMotion::QUIET;
        let expired = Some(DetailMotion::Pan(now - Duration::from_millis(1)));
        for motion in [DetailMotion::Zoom(deadline), DetailMotion::Pan(deadline)] {
            let live = Some(motion);
            assert!(super::should_defer_detail(now, live, true, true));
            assert!(!super::should_defer_detail(now, live, false, true));
            assert!(!super::should_defer_detail(now, live, true, false));
        }
        assert!(!super::should_defer_detail(now, expired, true, true));
        assert!(!super::should_defer_detail(now, None, true, true));
    }

    #[test]
    fn revision_bump_replaces_same_generation_overview_and_keeps_detail() {
        use super::{
            CanvasTile, OVERVIEW_LEVEL, RenderImage, has_current_overview,
            tile_in_current_generation, tile_matches_camera,
        };
        use std::sync::Arc;

        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let generation = 7;
        let old_revision = 4;
        let new_revision = 5;
        let image = || {
            Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(1, 1),
            )]))
        };
        let overview_key = (page, size, OVERVIEW_LEVEL, 0, 0);
        let detail_key = (page, size, 1, 0, 0);
        let old_overview = CanvasTile {
            generation,
            draft: false,
            overview_revision: Some(old_revision),
            image: image(),
        };
        let detail = CanvasTile {
            generation,
            draft: false,
            overview_revision: None,
            image: image(),
        };
        let replacement = CanvasTile {
            generation,
            draft: false,
            overview_revision: Some(new_revision),
            image: image(),
        };

        assert!(!has_current_overview(Some(&old_overview), new_revision));
        assert!(tile_matches_camera(&overview_key, old_overview.overview_revision, 1));
        assert!(tile_in_current_generation(
            detail.generation,
            detail.overview_revision,
            new_revision,
            generation,
        ));
        assert!(tile_supersedes(
            Some(&old_overview),
            &replacement,
            overview_key.2 == OVERVIEW_LEVEL,
        ));
        assert!(tile_in_current_generation(
            replacement.generation,
            replacement.overview_revision,
            new_revision,
            generation,
        ));
        assert!(!tile_supersedes(
            Some(&detail),
            &detail,
            detail_key.2 == OVERVIEW_LEVEL,
        ));
    }

    #[test]
    fn editing_one_surface_keeps_other_rasters_but_shared_changes_invalidate_them() {
        let ids = [
            (Uuid::new_v4(), Uuid::new_v4()),
            (Uuid::new_v4(), Uuid::new_v4()),
        ];
        let rect = Rect {
            x: 5.,
            y: 12.,
            width: 800.,
            height: 700.,
        };
        let empty = BTreeMap::new();
        let previous = BTreeMap::from([
            (
                ids[0],
                Surface::new(ids[0], rect, "<svg>A</svg>".into(), 1, &empty),
            ),
            (
                ids[1],
                Surface::new(ids[1], rect, "<svg>B</svg>".into(), 1, &empty),
            ),
        ]);
        let a = Surface::new(ids[0], rect, "<svg>A changed</svg>".into(), 2, &previous);
        let moved = Rect { x: 500., ..rect };
        let b = Surface::new(ids[1], moved, "<svg>B</svg>".into(), 2, &previous);
        assert_eq!(a.generation, 2);
        assert_eq!(b.generation, 1);
        assert_eq!(b.rect, moved);
        assert!(Arc::ptr_eq(&b.svg, &previous[&ids[1]].svg));
        let changed = Surface::new(ids[1], moved, "<svg>B restyled</svg>".into(), 3, &previous);
        assert_eq!(changed.generation, 3);
    }

    #[test]
    fn compact_geometry_redraw_replaces_only_the_requested_layout() {
        use desegnos_core::{Appearance, CanvasTemplate, Command, ElementKind, ElementPatch, Project, empty_element};

        let mut project = Project::untitled("Layouts".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let page = &mut project.pages[0];
        let page_id = page.id;
        for (index, size) in page.sizes.iter_mut().enumerate() {
            size.elements.push(empty_element(ElementKind::Box, Rect {
                x: 12., y: 31. + index as f64, width: 82., height: 43.,
            }));
        }
        let selected = &page.sizes[1];
        let size_id = selected.id;
        let id = selected.elements[0].id;
        let (mut surfaces, mut hits) = (vec![], vec![]);
        let empty = BTreeMap::new();
        AppView::build_layout_surfaces(&project, &project.pages[0], &project.pages[0].sizes, &empty, 1, (&mut surfaces, &mut hits), |_| {});
        let siblings = [surfaces[0].svg.clone(), surfaces[2].svg.clone()];
        let edited = project.apply(project.revision, Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id, size_id: Some(size_id),
                rect: Some(Rect { x: 149., ..project.pages[0].sizes[1].elements[0].rect }),
                ..Default::default()
            }],
        }).unwrap();
        let super::super::CanvasSplice { surface_range, surfaces: replacements, hit_range, hits: updated_hits } =
            AppView::rebuild_layouts(&edited, page_id, Some(size_id), &surfaces, &hits, 2).unwrap();
        assert_eq!(surface_range, 1..2);
        assert_eq!(hit_range, 1..2);
        assert_eq!(updated_hits[0].element.id, id);
        let (mut full_surfaces, mut full_hits) = (vec![], vec![]);
        AppView::build_layout_surfaces(
            &edited, &edited.pages[0], &edited.pages[0].sizes, &empty, 2, (&mut full_surfaces, &mut full_hits), |_| {},
        );
        surfaces.splice(surface_range, replacements);
        hits.splice(hit_range, updated_hits);
        assert!(Arc::ptr_eq(&surfaces[0].svg, &siblings[0]));
        assert!(Arc::ptr_eq(&surfaces[2].svg, &siblings[1]));
        assert_eq!(surfaces[1].svg, full_surfaces[1].svg);
        assert_eq!(hits[1].rect, full_hits[1].rect);
    }

    #[test]
    fn rebuilding_a_page_matches_full_surfaces_and_hit_order() {
        use super::{AppView, page_run};
        use desegnos_core::{Appearance, CanvasTemplate, Command, ElementKind, ElementPatch, Project, empty_element};

        let mut project = Project::untitled("Test".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let mut second = project.pages[0].clone();
        second.id = Uuid::new_v4();
        second.name = "Second".into();
        second.path = "/second".into();
        for size in &mut second.sizes { size.id = Uuid::new_v4(); }
        project.pages.push(second);
        let page_ids: Vec<_> = project.pages.iter().map(|p| p.id).collect();
        for page_id in &page_ids {
            let size_id = project.page(*page_id).unwrap().base_size_id();
            project = project.apply(project.revision, Command::InsertElements {
                page_id: *page_id,
                parent_id: None,
                index: 0,
                elements: vec![empty_element(ElementKind::Box, Rect {
                    x: 10., y: 20., width: 33., height: 42.,
                })],
                picture_data_uri: None,
                size_id: Some(size_id),
            }).unwrap();
        }
        let changed_page = page_ids[0];
        let mut before = (vec![], vec![]);
        let empty = BTreeMap::new();
        for page in &project.pages {
            AppView::build_layout_surfaces(&project, page, &page.sizes, &empty, 1, (&mut before.0, &mut before.1), |_| {});
        }
        let original_other = before.0.iter().find(|s| s.page == page_ids[1]).unwrap().svg.clone();
        let element = &project.pages[0].sizes[0].elements[0];
        let edit = project.apply(project.revision, Command::UpdateElements {
            page_id: changed_page,
            patches: vec![ElementPatch {
                id: element.id,
                rect: Some(Rect { x: 90., ..element.rect }),
                ..ElementPatch::default()
            }],
        }).unwrap();
        assert!(!super::page_canvas_has_dependants(&project, &project.pages[0]));
        // A linked page is a dependency only on the artwork at the embed width.
        // Wide embeds pick Desktop, while narrow embeds keep using independent Phone artwork.
        for (width, changes) in [(1440., true), (200., false)] {
            let mut with_embed = project.clone();
            let mut embed = empty_element(ElementKind::Embed, Rect {
                x: 0., y: 0., width, height: 450.,
            });
            embed.url = Some(project.pages[0].path.clone());
            with_embed.pages[1].sizes[0].elements.push(embed);
            assert!(super::page_canvas_has_dependants(&with_embed, &with_embed.pages[0]));
            let embedded_before = desegnos_core::canvas_snapshot(
                &with_embed, page_ids[1], with_embed.pages[1].base_size_id(),
            ).unwrap();
            with_embed.pages[0] = edit.pages[0].clone();
            let embedded_after = desegnos_core::canvas_snapshot(
                &with_embed, page_ids[1], with_embed.pages[1].base_size_id(),
            ).unwrap();
            assert_eq!(embedded_before.svg != embedded_after.svg, changes, "embed width {width}");
        }
        assert_eq!(edit.pages[1], project.pages[1]);
        let surface_range = page_run(&before.0, |s| s.page == changed_page).unwrap();
        let hit_range = page_run(&before.1, |h| h.page == changed_page).unwrap();
        let previous = before.0.iter().map(|s| ((s.page, s.size), s.clone())).collect();
        let mut changed = (vec![], vec![]);
        AppView::build_layout_surfaces(&edit, &edit.pages[0], &edit.pages[0].sizes, &previous, 2, (&mut changed.0, &mut changed.1), |_| {});
        before.0.splice(surface_range, changed.0);
        before.1.splice(hit_range, changed.1);
        let mut full = (vec![], vec![]);
        for page in &edit.pages {
            AppView::build_layout_surfaces(&edit, page, &page.sizes, &previous, 2, (&mut full.0, &mut full.1), |_| {});
        }
        assert_eq!(before.0.len(), full.0.len());
        for (a, b) in before.0.iter().zip(&full.0) {
            assert_eq!((a.page, a.size, a.rect, a.svg.as_ref(), a.generation),
                       (b.page, b.size, b.rect, b.svg.as_ref(), b.generation));
        }
        assert_eq!(before.1.len(), full.1.len());
        for (a, b) in before.1.iter().zip(&full.1) {
            assert_eq!((a.page, a.size, a.rect, &a.element, a.parent, a.index, a.painted, a.editable),
                       (b.page, b.size, b.rect, &b.element, b.parent, b.index, b.painted, b.editable));
        }
        assert!(before.0.iter().any(|s| s.page == page_ids[1] && Arc::ptr_eq(&s.svg, &original_other)));
    }

    #[test]
    fn picture_jobs_deduplicate_in_flight_work_and_ignore_old_sessions() {
        let key = (Uuid::new_v4(), 1024);
        let other = (Uuid::new_v4(), 2048);
        let mut jobs = PictureJobs::default();
        jobs.request(key);
        jobs.request(key);
        let (old, pending) = jobs.start_pending();
        assert_eq!(pending.into_iter().collect::<Vec<_>>(), [key]);
        jobs.request(key);
        assert!(jobs.start_pending().1.is_empty());

        jobs.reset();
        jobs.request(key);
        jobs.request(other);
        let (epoch, pending) = jobs.start_pending();
        assert_eq!(pending.len(), 2);
        assert!(!jobs.finish(old, key, true));
        assert!(!jobs.take_refresh());
        assert!(jobs.finish(epoch, key, true));
        assert!(jobs.finish(epoch, other, true));
        assert!(jobs.take_refresh());
        assert!(!jobs.take_refresh());
        assert!(!jobs.finish(epoch, key, true));

        let picture = Uuid::new_v4();
        let small = (picture, 512);
        let large = (picture, 2048);
        let mut jobs = PictureJobs::default();
        jobs.request(small);
        let (epoch, pending) = jobs.start_pending();
        assert_eq!(pending.into_iter().collect::<Vec<_>>(), [small]);
        jobs.request(large);
        let (_, pending) = jobs.start_pending();
        assert_eq!(pending.into_iter().collect::<Vec<_>>(), [large]);
        assert!(jobs.finish(epoch, small, true));
        assert!(!jobs.take_refresh());
        assert!(jobs.finish(epoch, large, true));
        assert!(jobs.take_refresh());
    }

    #[test]
    fn rapid_zoom_revisits_supersede_stale_rasters_and_only_paint_current_generations() {
        use super::{
            CanvasTile, OVERVIEW_LEVEL, RasterRequest, RenderImage, TileRaster,
            has_current_overview, tile_in_current_generation, tile_matches_camera,
        };
        use std::sync::atomic::Ordering;

        let project = Uuid::new_v4();
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let request = |level| RasterRequest {
            project,
            level,
            draft: false,
            interactive: false,
            versions: vec![((page, size), 7)],
        };

        let mut raster = TileRaster::default();
        let (a_epoch, a_token) = raster.start(request(3)).unwrap();
        assert!(raster.start(request(1)).is_none());
        assert_ne!(a_token.load(Ordering::SeqCst), a_epoch);
        assert!(raster.start(request(3)).is_none());
        assert_eq!(a_token.load(Ordering::SeqCst), a_epoch);
        assert!(raster.take_queued().is_none());
        assert!(raster.finish(a_epoch));

        let (a_epoch, a_token) = raster.start(request(3)).unwrap();
        assert!(raster.start(request(1)).is_none());
        assert!(raster.start(request(0)).is_none());
        assert!(a_token.load(Ordering::SeqCst) > a_epoch);
        assert!(!raster.finish(a_epoch));
        assert_eq!(raster.take_queued(), Some(request(0)));
        let (new_epoch, _) = raster.start(request(0)).unwrap();
        assert!(new_epoch > a_epoch);
        assert!(!raster.finish(a_epoch));
        assert!(raster.finish(new_epoch));

        let (closing_epoch, _) = raster.start(request(1)).unwrap();
        raster.discard();
        let (reopened_epoch, _) = raster.start(request(1)).unwrap();
        assert!(raster.start(request(2)).is_none());
        assert!(!raster.is_active(closing_epoch));
        assert!(raster.is_active(reopened_epoch));
        assert_eq!(raster.take_queued(), Some(request(2)));

        let detail_3 = (page, size, 3, 0, 0);
        let detail_1 = (page, size, 1, 0, 0);
        assert!(!tile_matches_camera(&detail_3, None, 1));
        assert!(tile_matches_camera(&detail_1, None, 1));
        assert!(tile_matches_camera(&detail_3, None, 3));
        assert!(tile_matches_camera(
            &(page, size, OVERVIEW_LEVEL, 0, 0),
            Some(4),
            1
        ));

        assert!(tile_in_current_generation(7, None, 4, 7));
        assert!(!tile_in_current_generation(6, None, 4, 7));
        assert!(tile_in_current_generation(7, Some(4), 4, 7));
        assert!(tile_in_current_generation(6, Some(4), 4, 7));
        assert!(!tile_in_current_generation(6, Some(3), 4, 7));

        let overview = CanvasTile {
            generation: 7,
            draft: false,
            overview_revision: Some(4),
            image: std::sync::Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
        };
        assert!(has_current_overview(Some(&overview), 4));
        assert!(!has_current_overview(Some(&overview), 5));
        assert!(!has_current_overview(None, 4));
    }

    #[test]
    fn cropped_picture_tiles_match_full_raster_across_zoom_buckets() {
        let mut picture = image::RgbaImage::new(192, 144);
        for (x, y, pixel) in picture.enumerate_pixels_mut() {
            let dx = (x as f32 - 94.) / 87.;
            let dy = (y as f32 - 69.) / 65.;
            let a = if dx * dx + dy * dy < 1. { 192 } else { 0 };
            *pixel = image::Rgba([x as u8, y as u8, 220, a]);
        }
        let mut encoded = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let uri = desegnos_core::limits::image_data_uri("image/png", encoded.get_ref());
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="740" height="661"><image x="24" y="19" width="700" height="620" preserveAspectRatio="none" xlink:href="{uri}"/></svg>"#
        );
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let entire = Rect {
            x: 0.,
            y: 0.,
            width: 740.,
            height: 661.,
        };
        for level in 0..=2 {
            let scale = 2_f64.powi(level);
            let edge = 512. / scale;
            let full = raster_surface_tiles(&svg, &[((page, size, level, 0, 0), entire)], scale);
            let full = full[0].1.as_bytes(0).unwrap();
            let stride = (entire.width * scale) as usize * 4;
            assert!(full.iter().skip(3).step_by(4).any(|&alpha| alpha > 0));
            let first = if level > 0 { 1 } else { 0 };
            let mut batch = Vec::new();
            for row in first..(entire.height / edge).ceil() as i32 {
                for col in first..(entire.width / edge).ceil() as i32 {
                    batch.push((
                        (page, size, level, col, row),
                        super::tile_bounds(entire, edge, col, row),
                    ));
                }
            }
            for ((key, tile), (_, rect)) in
                raster_surface_tiles(&svg, &batch, scale).iter().zip(&batch)
            {
                let width = (rect.width * scale) as usize * 4;
                let height = (rect.height * scale) as usize;
                let x = (rect.x * scale) as usize * 4;
                let y = (rect.y * scale) as usize;
                let bytes = tile.as_bytes(0).unwrap();
                assert_eq!(bytes.len(), width * height);
                for (row, pixels) in bytes.chunks_exact(width).enumerate() {
                    let offset = (y + row) * stride + x;
                    let expected = &full[offset..offset + width];
                    for (col, (actual, expected)) in pixels
                        .as_chunks::<4>().0.iter()
                        .zip(expected.as_chunks::<4>().0.iter())
                        .enumerate()
                    {
                        let premultiplied_delta = |channel: usize| {
                            let blend =
                                |p: &[u8]| (u16::from(p[channel]) * u16::from(p[3]) + 127) / 255;
                            blend(actual).abs_diff(blend(expected))
                        };
                        assert!(
                            actual[3].abs_diff(expected[3]) <= 2
                                && (0..3).all(|channel| premultiplied_delta(channel) <= 2),
                            "raster mismatch at tile {key:?}, row {row}, col {col}: {actual:?} != {expected:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn fused_conversion_matches_legacy_whole_pixmap_pass_byte_for_byte() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="517.3" height="389.7"><rect x="20.3" y="18.7" width="287.4" height="231.9" fill="#20a0e0" opacity="0.62"/><circle cx="341.7" cy="122.3" r="103.4" fill="#ff3300" fill-opacity="0.37"/><rect x="201.3" y="17.9" width="238.7" height="181.1" fill="#22cc66" opacity="0.81"/><path d="M 11.2 360.4 L 188.8 201.7 L 349.9 372.1 Z" fill="#7733ff" fill-opacity="0.5"/><rect x="411.3" y="277.9" width="87.7" height="61.1" fill="#00aa88"/></svg>"##;
        let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok();
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let batch = [
            ((page, size, 2, 0, 0), Rect { x: 0., y: 0., width: 517.3, height: 389.7 }),
            ((page, size, 2, 1, 0), Rect { x: 13.7, y: 21.2, width: 123.4, height: 97.6 }),
            ((page, size, 2, 1, 1), Rect { x: 199.9, y: 80.1, width: 250.2, height: 179.3 }),
            ((page, size, 2, 2, 2), Rect { x: 371.3, y: 301.7, width: 140.8, height: 85.4 }),
        ];
        for scale in [0.73_f64, 1.37, 2.53] {
            let legacy = super::raster_parsed_tiles_legacy(tree.as_ref(), &batch, scale);
            let fused = super::raster_parsed_tiles(tree.as_ref(), &batch, scale);
            assert_eq!(fused.len(), legacy.len());
            let mut alpha_classes = [false; 3];
            for ((fused_key, fused), (legacy_key, legacy)) in fused.iter().zip(&legacy) {
                assert_eq!(fused_key, legacy_key);
                let fused = fused.as_bytes(0).unwrap();
                let legacy = legacy.as_bytes(0).unwrap();
                assert_eq!(fused, legacy);
                for pixel in legacy.as_chunks::<4>().0 {
                    alpha_classes[match pixel[3] {
                        0 => 0,
                        255 => 1,
                        _ => 2,
                    }] = true;
                }
            }
            assert!(alpha_classes.into_iter().all(|seen| seen));
        }
    }

    #[test]
    fn neighboring_tiles_share_device_edges_at_fractional_zoom_and_dpi() {
        for scale in [1.0_f32, 1.25, 1.33, 1.5, 2.0] {
            for zoom in [0.35_f64, 0.973, 1.0, 1.27, 1.99, 2.0, 2.01, 2.53, 4.0] {
                let tile_edge = 512.0 / 2.0_f64.powf(zoom.log2().ceil());
                let origin = -82.33;
                let axis = |start, extent| {
                    let (first, width) =
                        tile_axis(origin, start, extent, zoom, f64::from(scale)).unwrap();
                    let first = (first * scale).floor() as i32;
                    (first, first + (width * scale).ceil() as i32)
                };
                let a = axis(0.0, tile_edge);
                let b = axis(tile_edge, tile_edge);
                let c = axis(tile_edge * 2.0, 47.5);
                assert_eq!(a.1, b.0, "{scale} DPI, {zoom} zoom");
                assert_eq!(b.1, c.0, "{scale} DPI, {zoom} zoom, partial last tile");
            }
        }
    }
}

#[cfg(test)]
mod parsed_artwork_tests {
    use super::{cached_tile_artwork, parse_tile_artwork};
    use std::sync::Arc;
    use resvg::tiny_skia::{Pixmap, Transform};

    #[test]
    fn parsed_artwork_keeps_exact_pixels_across_zoom_and_rejects_changed_sources() {
        let red: Arc<str> = Arc::from(
            "<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64'><rect width='64' height='64' fill='red'/></svg>",
        );
        let green: Arc<str> = Arc::from(red.replace("red", "green"));
        let same_red_bytes: Arc<str> = Arc::from(red.as_ref());
        let mut cache = None;
        let mut previous: Option<&Arc<str>> = None;
        for source in [&red, &red, &same_red_bytes, &green, &red] {
            let direct = parse_tile_artwork(source).unwrap();
            let cached = cached_tile_artwork(&mut cache, source).unwrap();
            assert_eq!(
                cached.interior.get().is_some(),
                previous.is_some_and(|prior| Arc::ptr_eq(prior, source))
            );
            cached.interior.get_or_init(|| None);
            previous = Some(source);
            for scale in [0.5, 1.0, 2.0, 4.0] {
                let mut expected = Pixmap::new(64, 64).unwrap();
                let mut actual = Pixmap::new(64, 64).unwrap();
                let transform = Transform::from_scale(scale, scale);
                resvg::render(&direct, transform, &mut expected.as_mut());
                resvg::render(&cached.tree, transform, &mut actual.as_mut());
                assert_eq!(actual.data(), expected.data());
            }
            assert!(cache.as_ref().unwrap().source.ptr_eq(&Arc::downgrade(source)));
        }
        let invalid: Arc<str> = Arc::from("not svg");
        assert!(cached_tile_artwork(&mut cache, &invalid).is_none());
        assert!(cache.is_none());
    }

    #[test]
    fn one_pixel_caret_blink_patch_never_rounds_away_at_fractional_zoom() {
        let (_, width) = super::browser_patch_axis(100.6, 50.0, 0.85, 0.5, 1.0);
        assert!(width > 0.5, "1px CEF caret patch must stay at least 1 device pixel wide");
    }
}
