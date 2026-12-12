use crate::{
    backend::{Backend, Reply, ReplyValue},
    widgets::{FieldMode, Fields},
};
use desegnos_core::{
    Appearance, CanvasTemplate, Command, Element, ElementKind, ElementPatch, OutputType, Project,
    Rect, Session, empty_element,
};
use crate::icons::icon;
use gpui::{prelude::*, *};
use gpui_component::{
    Sizable as _, WindowExt as _,
};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
pub(super) struct CollapsedSections;

impl CollapsedSections {
    pub(super) fn open(cache: &BTreeMap<String, Value>, cache_key: &str, id: &str) -> bool {
        !cache
            .get(cache_key)
            .and_then(Value::as_array)
            .is_some_and(|keys| keys.iter().any(|value| value.as_str() == Some(id)))
    }

    pub(super) fn toggle(cache: &mut BTreeMap<String, Value>, cache_key: &str, id: &str) {
        let mut keys = cache
            .get(cache_key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        match keys.iter().position(|value| value.as_str() == Some(id)) {
            Some(index) => {
                keys.remove(index);
            }
            None => keys.push(json!(id)),
        }
        cache.insert(cache_key.into(), json!(keys));
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SettingsSection {
    #[default]
    General,
    Appearance,
    Ai,
    WebSearch,
}

impl SettingsSection {
    const ALL: [Self; 4] = [Self::General, Self::Appearance, Self::Ai, Self::WebSearch];

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Ai => "AI",
            Self::WebSearch => "Web Search",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Ai => "ai",
            Self::WebSearch => "web-search",
        }
    }
}

const LEFT: f64 = 0.;
const RIGHT: f64 = 264.;
const EMPTY_CAMERA_X: f64 = crate::theme::SPACE_4 as f64 + 44. + crate::theme::SPACE_3 as f64;
const TOP: f64 = crate::theme::APP_BAR_HEIGHT as f64;
const BOUNDARY_LABEL_HEIGHT: f64 = 22.;
const FIRST_PAGE_ACTION_WIDTH: f32 = 104.;
#[derive(Clone)]
struct Surface {
    page: Uuid,
    size: Uuid,
    rect: Rect,
    svg: Arc<str>,
    generation: u64,
}
impl Surface {
    fn new(
        key @ (page, size): (Uuid, Uuid),
        rect: Rect,
        svg: String,
        generation: u64,
        previous: &BTreeMap<(Uuid, Uuid), Surface>,
    ) -> Self {
        let (svg, generation) = match previous.get(&key) {
            Some(old) if old.svg.as_ref() == svg => (old.svg.clone(), old.generation),
            _ => (Arc::from(svg), generation),
        };
        Self {
            page,
            size,
            rect,
            svg,
            generation,
        }
    }
}

struct ElementHandle {
    id: Uuid,
    source: ElementSource,
}

enum ElementSource {
    Root {
        forest: Arc<Vec<Element>>,
        index: usize,
    },
    Shared {
        forest: Arc<Vec<Element>>,
        path: Arc<[usize]>,
    },
    Owned(Arc<Element>),
}

impl ElementHandle {
    fn shared(forest: Arc<Vec<Element>>, path: &[usize], id: Uuid) -> Self {
        let source = match path {
            [index] => ElementSource::Root {
                forest,
                index: *index,
            },
            _ => ElementSource::Shared {
                forest,
                path: Arc::from(path),
            },
        };
        Self { id, source }
    }

    fn owned(element: Element) -> Self {
        let id = element.id;
        Self {
            id,
            source: ElementSource::Owned(Arc::new(element)),
        }
    }

    fn clone_handle(&self) -> Self {
        Self {
            id: self.id,
            source: match &self.source {
                ElementSource::Root { forest, index } => ElementSource::Root {
                    forest: forest.clone(),
                    index: *index,
                },
                ElementSource::Shared { forest, path } => ElementSource::Shared {
                    forest: forest.clone(),
                    path: path.clone(),
                },
                ElementSource::Owned(element) => ElementSource::Owned(element.clone()),
            },
        }
    }
}

fn node_at<'a>(forest: &'a [Element], path: &[usize]) -> &'a Element {
    let (root, descendants) = path.split_first().expect("shared path is non-empty");
    let mut node = forest.get(*root).expect("shared root is valid");
    for index in descendants {
        node = node.children.get(*index).expect("shared path is valid");
    }
    node
}

impl std::ops::Deref for ElementHandle {
    type Target = Element;

    fn deref(&self) -> &Element {
        match &self.source {
            ElementSource::Root { forest, index } => {
                forest.get(*index).expect("shared root is valid")
            }
            ElementSource::Shared { forest, path } => node_at(forest, path),
            ElementSource::Owned(element) => element,
        }
    }
}

impl std::fmt::Debug for ElementHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::ops::Deref::deref(self).fmt(f)
    }
}

impl PartialEq for ElementHandle {
    fn eq(&self, other: &Self) -> bool {
        std::ops::Deref::deref(self) == std::ops::Deref::deref(other)
    }
}

struct Hit {
    page: Uuid,
    size: Uuid,
    element: ElementHandle,
    rect: Rect,
    parent: Option<Uuid>,
    index: usize,
    painted: bool,
    editable: bool,
    visual: Option<Box<desegnos_core::LayerAffine>>,
}

impl Clone for Hit {
    fn clone(&self) -> Self {
        Self {
            page: self.page,
            size: self.size,
            element: self.element.clone_handle(),
            rect: self.rect,
            parent: self.parent,
            index: self.index,
            painted: self.painted,
            editable: self.editable,
            visual: self.visual.clone(),
        }
    }
}

struct MinimapGeometry {
    project: Uuid,
    revision: u64,
    world: Option<Rect>,
}

impl MinimapGeometry {
    fn cached_for(&self, project: &Project, preview: bool) -> bool {
        !preview && self.project == project.id && self.revision == project.revision
    }
}
fn page_run<T>(items: &[T], in_page: impl Fn(&T) -> bool) -> Option<std::ops::Range<usize>> {
    let start = items.iter().position(&in_page)?;
    Some(start..start + items[start..].iter().take_while(|item| in_page(item)).count())
}
fn page_canvas_has_dependants(project: &Project, page: &desegnos_core::Page) -> bool {
    fn embeds(elements: &[Element], path: &str) -> bool {
        elements.iter().any(|e| {
            (e.kind == desegnos_core::ElementKind::Embed && e.url.as_deref() == Some(path))
                || embeds(&e.children, path)
        })
    }
    project.pages.iter().any(|other| {
        other.id != page.id && other.sizes.iter().any(|layout| embeds(&layout.elements, &page.path))
    })
        || project.linked.values().any(|definition| embeds(std::slice::from_ref(&definition.master), &page.path))
        || project.reference.iter().any(|item| {
            matches!(&item.kind, desegnos_core::ReferenceKind::Element { element, .. }
                if embeds(std::slice::from_ref(element.as_ref()), &page.path))
        })
}

fn page_uses_scaled_pictures(project: &Project, page: &desegnos_core::Page) -> bool {
    fn walk(elements: &[Element], project: &Project, visited: &mut BTreeSet<Uuid>) -> bool {
        elements.iter().any(|element| {
            element
                .image
                .is_some_and(|picture| project.picture_uri(picture).is_some())
                || element.kind == ElementKind::Embed
                    && element.url.as_deref().is_some_and(|path| {
                        project
                            .pages
                            .iter()
                            .find(|target| target.path == path)
                            .is_some_and(|target| {
                                visited.insert(target.id)
                                    && page_tree_uses_scaled_pictures(project, target, visited)
                            })
                    })
                || walk(&element.children, project, visited)
        })
    }
    fn page_tree_uses_scaled_pictures(
        project: &Project,
        page: &desegnos_core::Page,
        visited: &mut BTreeSet<Uuid>,
    ) -> bool {
        page.sizes.iter().any(|size| {
            walk(&desegnos_core::resolve_layout_elements(project, page, size.id), project, visited)
        })
    }
    let mut visited = BTreeSet::from([page.id]);
    page_tree_uses_scaled_pictures(project, page, &mut visited)
}

fn geometry_command_page(commands: &[Command]) -> Option<Uuid> {
    let mut page = None;
    for command in commands {
        let next = command.geometry_page()?;
        if page.is_some_and(|page| page != next) {
            return None;
        }
        page = Some(next);
    }
    page
}

fn page_local_preview(
    source: &Project,
    preview: &Project,
    page_id: Uuid,
    busy: bool,
) -> bool {
    if busy {
        return false;
    }
    if source.id != preview.id
        || source.pages.len() != preview.pages.len()
        || source.pages.iter().zip(&preview.pages).any(|(before, after)| before.id != after.id || before.id != page_id && before != after)
    {
        return false;
    }
    let Ok(page) = preview.page(page_id) else {
        return false;
    };
    if page_canvas_has_dependants(preview, page) {
        return false;
    }
    if source.imported_identity.is_some()
        || preview.imported_identity.is_some()
        || !source.linked.is_empty()
        || !preview.linked.is_empty()
        || !source.reference.is_empty()
        || !preview.reference.is_empty()
    {
        return false;
    }
    if page_uses_scaled_pictures(preview, page) {
        return false;
    }
    source.styles == preview.styles
}
#[derive(Clone)]
enum DragItem {
    Boundary(Uuid, desegnos_core::PageSize),
    Reference(desegnos_core::ReferenceItem),
    Draw(&'static str),
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CanvasItem {
    Reference(Uuid),
    Pointer(Uuid),
    Request(Uuid),
}
#[derive(Clone, Copy, PartialEq)]
enum LayerReveal {
    Element(Uuid),
    Boundary(Uuid),
    Item(CanvasItem),
}
struct Drag {
    modifiers: Modifiers,
    item: Option<DragItem>,
    points: Vec<desegnos_core::RequestPoint>,
    start: Point<Pixels>,
    camera: [f64; 3],
    origins: Vec<Hit>,
    copies: Vec<Hit>,
    references: Vec<desegnos_core::ReferenceItem>,
    toggle: Option<(Uuid, Uuid, Uuid)>,
    toggle_item: Option<CanvasItem>,
    resize: Option<(i8, i8)>,
    flow: Option<canvas_edit::FlowDrag>,
    browser: bool,
    marquee: bool,
    pan: bool,
    zoom: bool,
    dx: f64,
    dy: f64,
}
#[derive(Clone)]
struct RequestDraft {
    targets: Vec<desegnos_core::RequestTarget>,
    area: Option<desegnos_core::RequestArea>,
}
#[derive(Clone)]
struct TextDraft {
    page: Uuid,
    size: Uuid,
    origin: (f64, f64),
    rect: Rect,
    hugs: bool,
    field: String,
}
struct Pending {
    command: String,
    args: Value,
    project: Option<Uuid>,
    started: Instant,
    preview: Option<u64>,
    reply: Receiver<Reply>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeVariant {
    Info,
    Warning,
    Error,
}
#[derive(Clone)]
enum NoticeActionKind {
    AiSettings,
    GenerationReview,
    ChooseLocation,
    CopyLink(String),
    CopyCrashLink(String),
    ReportCrash,
    DismissCrash,
    Undo,
}
#[derive(Clone)]
struct NoticeAction {
    label: String,
    kind: NoticeActionKind,
    disabled: bool,
}
#[derive(Clone)]
struct Notice {
    id: u64,
    variant: NoticeVariant,
    title: Option<String>,
    message: String,
    action: Option<NoticeAction>,
    secondary: Option<NoticeAction>,
    undo: bool,
    show_dismiss: bool,
    priority: bool,
    details: Option<(String, String)>,
    created: Instant,
    leaving: Option<Instant>,
}
impl Notice {
    fn toast(&self) -> bool {
        matches!(self.variant, NoticeVariant::Info)
            && self.action.is_none()
            && self.secondary.is_none()
    }
    fn rank(&self) -> u8 {
        match self.variant {
            NoticeVariant::Error => 4,
            NoticeVariant::Warning => 3,
            NoticeVariant::Info if self.priority => 2,
            NoticeVariant::Info => 1,
        }
    }
}
#[derive(Clone)]
struct OpenFailure {
    message: String,
    url: String,
}
#[derive(Clone)]
enum Modal {
    Save,
    Quit,
    UpdateInstalled,
    CloseProject(String),
    Confirm {
        title: String,
        command: String,
        args: Value,
    },
}

struct WakeSignal {
    state: RefCell<WakeState>,
}

#[derive(Default)]
struct WakeState {
    awake: bool,
    waker: Option<std::task::Waker>,
}

impl WakeSignal {
    fn new() -> Self {
        Self {
            state: RefCell::new(WakeState::default()),
        }
    }
    fn signal(&self) {
        let mut state = self.state.borrow_mut();
        state.awake = true;
        if let Some(waker) = state.waker.take() {
            drop(state);
            waker.wake();
        }
    }
    fn poll(&self, cx: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        let mut state = self.state.borrow_mut();
        if state.awake {
            state.awake = false;
            return std::task::Poll::Ready(());
        }
        state.waker = Some(cx.waker().clone());
        std::task::Poll::Pending
    }
    async fn wait(&self, timer: Timer) {
        let mut timer = Box::pin(timer);
        std::future::poll_fn(|cx| {
            if std::future::Future::poll(timer.as_mut(), cx).is_ready() {
                return std::task::Poll::Ready(());
            }
            self.poll(cx)
        })
        .await;
        self.state.borrow_mut().waker = None;
    }
}

type TileKey = (Uuid, Uuid, i32, i32, i32);

pub(super) struct UserGuide {
    pub(super) id: Uuid,
    pub(super) horizontal: bool,
    pub(super) position: f64,
}

pub(super) struct EyedropperState {
    pub(super) key: String,
    pub(super) kind: &'static str,
    pub(super) commit: Rc<dyn Fn(&mut AppView, Option<String>, &mut Context<AppView>)>,
    pub(super) cursor: Option<Point<Pixels>>,
    pub(super) hex: Option<String>,
}

#[derive(Clone, Copy)]
enum DetailMotion {
    Zoom(Instant),
    Pan(Instant),
}

impl DetailMotion {
    const QUIET: Duration = Duration::from_millis(45);

    fn deadline(self) -> Instant {
        match self {
            Self::Zoom(deadline) | Self::Pan(deadline) => deadline,
        }
    }
}

struct CanvasTile {
    generation: u64,
    draft: bool,
    overview_revision: Option<u64>,
    image: Arc<RenderImage>,
}

pub struct AppView {
    session: Session,
    display_project: Option<Project>,
    preview_generation: u64,
    web_preview_css: Option<((Uuid, Uuid), String)>,
    hits: Vec<Hit>,
    hovered_layer: Option<(Uuid, Uuid, Uuid)>,
    canvas_bounds: Cell<(f64, f64, f64, f64)>,
    surfaces: Vec<Surface>,
    canvas_evicted: bool,
    tiles: BTreeMap<TileKey, CanvasTile>,
    tile_project: Option<Uuid>,
    painted_tile_level: Option<i32>,
    detail_motion: Option<DetailMotion>,
    detail_timer_armed: bool,
    tile_raster: canvas_tiles::TileRaster,
    drag_preview_queued: bool,
    drag_preview_page: Option<Uuid>,
    drag_dirty_rect: Option<(Uuid, Rect)>,
    drag_sprite: Option<canvas_tiles::DragSprite>,
    drag_sprite_epoch: u64,
    last_window_size: Option<(f64, f64)>,
    code: code_drawer::State,
    released_geometry_preview: Option<Uuid>,
    reference_preview_position: Option<Point<Pixels>>,
    tile_generation: u64,
    camera: [f64; 3],
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: BTreeSet<(Uuid, Uuid, Uuid)>,
    selected_items: BTreeSet<CanvasItem>,
    collapsed_layers: BTreeSet<Uuid>,
    layers_scroll: ScrollHandle,
    layer_search: layers::LayerSearch,
    layers_reveal: Option<LayerReveal>,
    layers_reveal_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    layers_selection: Option<LayerReveal>,
    layers_cursor: Option<Uuid>,
    layers_focus: FocusHandle,
    tool: &'static str,
    boundary_kind: &'static str,
    tool_menu: Option<(&'static str, f32)>,
    focus_text: bool,
    focus_name: bool,
    request_shape: &'static str,
    polygon_points: Vec<desegnos_core::RequestPoint>,
    request_cursor: Option<desegnos_core::RequestPoint>,
    paint_format: bool,
    eyedropper: Option<EyedropperState>,
    user_guides: Vec<UserGuide>,
    guide_drag: [Option<Uuid>; 2],
    show_rulers: bool,
    play: Option<play::Play>,
    hold_pan: bool,
    hold_zoom: bool,
    panels_hidden: bool,
    dock_layout: dock::Layout,
    dock_drag: Option<dock::Resize>,
    minimap_preference: &'static str,
    minimap_geometry: RefCell<Option<MinimapGeometry>>,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
    pointer_start: Option<desegnos_core::PointerSource>,
    drag: Option<Drag>,
    artwork_drag: Option<artwork_transform::ArtworkDrag>,
    focus: FocusHandle,
    first_page_focus: FocusHandle,
    start_focus: BTreeMap<String, FocusHandle>,
    web: Option<browser::BrowserView>,
    cef_canvas: canvas_pane::CefCanvas,
    import_web: Option<browser::BrowserView>,
    import_html: Option<String>,
    messages: Rc<RefCell<Vec<Value>>>,
    error: Option<String>,
    error_kind: Option<(String, String)>,
    error_seen: Option<String>,
    error_at: Instant,
    recovery_seen: Option<String>,
    recovery_at: Instant,
    open_failure: Option<OpenFailure>,
    crash_failure: Option<OpenFailure>,
    crash_details: bool,
    notice_hovered: bool,
    notices: Vec<Notice>,
    next_notice: u64,
    notice_fades: BTreeMap<u64, u64>,
    next_fade: u64,
    dismissed_recovery: BTreeSet<String>,
    pending_recovery: Option<(String, String)>,
    recovery_confirm: bool,
    start_discard: Option<Vec<String>>,
    palette_active: Option<String>,
    palette_opens: u64,
    palette_open: bool,
    recent_commands: Vec<String>,
    preview_epoch: u64,
    needs_fit: bool,
    backend: Backend,
    pending: Vec<Pending>,
    workspace: Value,
    cache: BTreeMap<String, Value>,
    export_folders: BTreeMap<String, String>,
    home: bool,
    panel: Option<&'static str>,
    floating: floating::FloatingPanels,
    settings_section: SettingsSection,
    menu_bounds: Rc<Cell<Bounds<Pixels>>>,
    menu_sub: Option<String>,
    menu_active: Option<String>,
    applied_interface_size: Option<u64>,
    menu_search: String,
    menu_search_at: Instant,
    menu_focus: FocusHandle,
    modal: Option<Modal>,
    save_conflict: Option<Value>,
    grid_draft: Option<grid::GridDraft>,
    fields: Fields,
    property_fields: property_fields::PropertyFields,
    native_queue: VecDeque<(String, Value, Option<Uuid>)>,
    native_busy: bool,
    last_poll: Instant,
    last_autosave: Instant,
    job_started: BTreeMap<Uuid, Instant>,
    wake: Rc<WakeSignal>,
    preview_url: Option<String>,
    preview_wait: Option<Instant>,
    preview_failed: bool,
    preview_page: Option<Uuid>,
    preview_revision: Option<u64>,
    import_images: BTreeMap<String, Arc<Image>>,
    asset_thumbnails: BTreeMap<Uuid, Option<Arc<Image>>>,
    reference_images: BTreeMap<Uuid, (Arc<str>, Option<Arc<Image>>)>,
    asset_loading: usize,
    inline_text: Option<(Uuid, Uuid, Uuid)>,
    text_draft: Option<TextDraft>,
    request_draft: Option<RequestDraft>,
    saved_request_drafts: BTreeMap<Uuid, BTreeMap<Uuid, requests::ElementRequestDraft>>,
    request_drafts_loaded: BTreeSet<Uuid>,
    open_element_request: Option<Uuid>,
    width_preview: Option<(Uuid, Uuid, u32)>,
    width_slider: Option<responsive::WidthSlider>,
    allow_close: bool,
    usage: usage::Usage,
    usage_flushed: Instant,
    grouping: bool,
    history_group: usize,
    redo_group: usize,
    context_menu: Option<Point<Pixels>>,
    context_handles: [FocusHandle; 11],
    context_search: (String, Option<Instant>),
    paste_choice: Option<paste::PasteChoice>,
    paste_default: Option<paste::PasteMode>,
    paste_count: usize,
    fill_picker: Option<Entity<gpui_component::color_picker::ColorPickerState>>,
    layer_field: Option<(Uuid, Uuid, Uuid)>,
    layer_menu_focus: FocusHandle,
    layer_menu_return: Option<FocusHandle>,
    layer_handles: [FocusHandle; 8],
    reference_handles: [FocusHandle; 4],
    brief_handles: [FocusHandle; 4],
    reference_resize: Option<(desegnos_core::ReferenceItem, i8, i8)>,
    minimap_drag: bool,
    grid_image: Rc<RefCell<Option<grid::GridImage>>>,
    slider_preview_queued: bool,
    canvas_pictures: BTreeMap<(Uuid, u32), Option<Arc<str>>>,
    canvas_picture_jobs: canvas_tiles::PictureJobs,
    canvas_picture_scale: Option<f64>,
}
fn default_export_path() -> Option<String> {
    dirs::document_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
        .map(|documents| documents.join("Desegnos").to_string_lossy().into_owned())
}

impl AppView {
    pub fn new(backend: Backend, applied_interface_size: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = Self {
            session: Session::new(Project::blank("Untitled".into(), Appearance::Light).unwrap())
                .unwrap(),
            display_project: None,
            preview_generation: 0,
            web_preview_css: None,
            hits: vec![],
            hovered_layer: None,
            canvas_bounds: Cell::default(),
            surfaces: vec![],
            canvas_evicted: true,
            tiles: BTreeMap::new(),
            tile_project: None,
            painted_tile_level: None,
            detail_motion: None,
            detail_timer_armed: false,
            tile_generation: 0,
            tile_raster: canvas_tiles::TileRaster::default(),
            drag_preview_queued: false,
            drag_preview_page: None,
            drag_dirty_rect: None,
            drag_sprite: None,
            drag_sprite_epoch: 0,
            last_window_size: None,
            code: Default::default(),
            released_geometry_preview: None,
            reference_preview_position: None,
            camera: [EMPTY_CAMERA_X, TOP, 1.],
            selected: None,
            additional: BTreeSet::new(),
            selected_items: BTreeSet::new(),
            collapsed_layers: BTreeSet::new(),
            layers_scroll: ScrollHandle::default(),
            layer_search: layers::LayerSearch::default(),
            layers_reveal: None,
            layers_reveal_bounds: Rc::default(),
            layers_selection: None,
            layers_cursor: None,
            layers_focus: cx.focus_handle(),
            tool: "select",
            boundary_kind: "page",
            tool_menu: None,
            focus_text: false,
            focus_name: false,
            request_shape: "pick",
            polygon_points: vec![],
            request_cursor: None,
            paint_format: false,
            eyedropper: None,
            user_guides: vec![],
            guide_drag: [None; 2],
            show_rulers: true,
            play: None,
            hold_pan: false,
            hold_zoom: false,
            panels_hidden: false,
            dock_layout: dock::Layout::default(),
            dock_drag: None,
            minimap_preference: "auto",
            minimap_geometry: RefCell::new(None),
            boundary: None,
            reference: None,
            pointer: None,
            pointer_start: None,
            drag: None,
            artwork_drag: None,
            focus: cx.focus_handle(),
            first_page_focus: cx.focus_handle().tab_stop(true),
            start_focus: BTreeMap::new(),
            web: None,
            cef_canvas: Default::default(),
            import_web: None,
            import_html: None,
            messages: Rc::default(),
            error: None,
            error_kind: None,
            error_seen: None,
            error_at: Instant::now(),
            recovery_seen: None,
            recovery_at: Instant::now(),
            open_failure: None,
            crash_failure: None,
            crash_details: false,
            notice_hovered: false,
            notices: vec![],
            next_notice: 0,
            notice_fades: BTreeMap::new(),
            next_fade: 0,
            dismissed_recovery: BTreeSet::new(),
            pending_recovery: None,
            recovery_confirm: false,
            start_discard: None,
            palette_active: None,
            palette_opens: 0,
            palette_open: false,
            recent_commands: vec![],
            preview_epoch: 0,
            needs_fit: true,
            backend,
            pending: vec![],
            workspace: json!({}),
            cache: BTreeMap::new(),
            export_folders: BTreeMap::new(),
            home: true,
            panel: None,
            floating: floating::FloatingPanels::default(),
            settings_section: SettingsSection::default(),
            menu_bounds: Rc::new(Cell::new(Bounds::default())),
            menu_sub: None,
            menu_active: None,
            applied_interface_size,
            menu_search: String::new(),
            menu_search_at: Instant::now(),
            menu_focus: cx.focus_handle(),
            modal: None,
            save_conflict: None,
            grid_draft: None,
            fields: Fields::default(),
            property_fields: property_fields::PropertyFields::default(),
            native_queue: VecDeque::new(),
            native_busy: false,
            last_poll: Instant::now(),
            last_autosave: Instant::now(),
            job_started: BTreeMap::new(),
            wake: Rc::new(WakeSignal::new()),
            preview_url: None,
            preview_wait: None,
            preview_failed: false,
            preview_page: None,
            preview_revision: None,
            import_images: BTreeMap::new(),
            asset_thumbnails: BTreeMap::new(),
            reference_images: BTreeMap::new(),
            asset_loading: 0,
            inline_text: None,
            text_draft: None,
            request_draft: None,
            saved_request_drafts: BTreeMap::new(),
            request_drafts_loaded: BTreeSet::new(),
            open_element_request: None,
            width_preview: None,
            width_slider: None,
            allow_close: false,
            usage: usage::Usage::default(),
            usage_flushed: Instant::now(),
            grouping: false,
            history_group: 0,
            redo_group: 0,
            context_menu: None,
            context_handles: std::array::from_fn(|_| cx.focus_handle()),
            context_search: (String::new(), None),
            paste_choice: None,
            paste_default: None,
            paste_count: 0,
            fill_picker: None,
            layer_field: None,
            layer_menu_focus: cx.focus_handle(),
            layer_menu_return: None,
            layer_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            reference_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            brief_handles: std::array::from_fn(|_| cx.focus_handle()),
            reference_resize: None,
            minimap_drag: false,
            grid_image: Rc::default(),
            slider_preview_queued: false,
            canvas_pictures: BTreeMap::new(),
            canvas_picture_jobs: canvas_tiles::PictureJobs::default(),
            canvas_picture_scale: None,
        };
        app.usage.start(usage::now_ms());
        AppView::bind_palette_edges(cx);
        window.focus(&app.focus);
        cx.observe_window_activation(window, |app, window, cx| {
            app.cef_canvas.set_active(window.is_window_active());
            app.refresh_code_focus(window, cx);
        })
        .detach();
        cx.on_app_quit(|app, _| {
            // The save/discard dialog can quit without closing the window first.
            app.cef_canvas.shutdown();
            std::future::ready(())
        })
        .detach();
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            entity
                .update(cx, |app, cx| {
                    if !app.allow_close {
                        app.flush_properties(cx);
                    }
                    app.flush_usage(cx);
                    if !app.allow_close
                        && (app.workspace["anyDirty"].as_bool().unwrap_or(false) || app.working())
                    {
                        app.cache.remove("identity-unavailable");
                        app.invoke("get_identity_analysis", json!({}), cx);
                        app.modal = Some(Modal::Quit);
                        cx.notify();
                        return false;
                    }
                    app.web = None;
                    app.cef_canvas.shutdown();
                    app.import_web = None;
                    crate::platform::sync_browser();
                    true
                })
                .unwrap_or(true)
        });
        let undo_entity = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            if !Self::is_history_shortcut(&event.keystroke) {
                return;
            }
            let handled = undo_entity
                .update(cx, |app, cx| {
                    !app.code_has_focus(window, cx)
                        && app.history_shortcut(event.keystroke.modifiers.shift, cx)
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        })
        .detach();
        let wake = app.wake.clone();
        cx.spawn_in(window, async move |entity, cx| {
            let mut browser_backlog = false;
            loop {
                let delay = entity
                    .update(cx, |app, _| {
                        if !app.pending.is_empty()
                            || app.native_busy
                            || app.web.is_some()
                            || app.import_web.is_some()
                            || app.preview_wait.is_some()
                            || app.working()
                            || app.cache.get("ai").is_some_and(|v| {
                                v["chatgpt"]["signIn"]["status"] == "awaitingBrowser"
                            })
                        {
                            Duration::from_millis(8)
                        } else {
                            Duration::from_millis(24)
                        }
                    })
                    .unwrap_or(Duration::from_millis(8));
                if browser_backlog {
                    // A GTK batch hit its budget. Yield before resuming the queue.
                    Timer::after(Duration::from_millis(1)).await;
                } else {
                    wake.wait(Timer::after(delay)).await;
                }
                browser_backlog = crate::platform::pump_browser();
                if entity
                    .update_in(cx, |app, _window, cx| {
                        let rows = app.messages.borrow_mut().drain(..).collect::<Vec<_>>();
                        for row in rows {
                            app.browser_message(row, cx);
                        }
                        app.poll(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        for name in [
            "get_workspace",
            "get_recent_projects",
            "get_app_settings",
            "get_project_location",
            "pending_crash_report",
            "list_canvas_fonts",
        ] {
            app.invoke(name, json!({}), cx);
        }
        app.invoke("get_ai_settings", json!({"refreshModels":false}), cx);
        app
    }
    fn execute(&mut self, command: Command, cx: &mut Context<Self>) {
        if let Command::RenameProject { name } = command {
            self.invoke(
                "rename_project",
                json!({"revision":self.session.project().revision,"name":name}),
                cx,
            );
            return;
        }
        let project = self.session.project();
        let mut args = json!({"revision":project.revision,"command":command});
        if command.geometry_page().is_some() {
            args["projectId"] = json!(project.id);
        }
        self.invoke("edit_project", args, cx);
    }
    fn open(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.invoke("open_project", json!({}), cx);
    }
    fn new_project(&mut self, template: CanvasTemplate, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.invoke(
            "new_untitled_project",
            json!({"template":template,"appearance":"light"}),
            cx,
        );
    }
    fn preview(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        if self.preview_open() {
            self.dismiss_preview(cx);
            return;
        }
        self.preview_epoch += 1;
        self.preview_failed = false;
        let p = self.session.project();
        let page = self
            .boundary
            .map(|v| v.0)
            .or_else(|| self.selected.map(|v| v.0))
            .or_else(|| {
                p.pages
                    .iter()
                    .find(|page| page.included && page.output == desegnos_core::OutputType::Webpage)
                    .map(|page| page.id)
            });
        let Some(page) = page else {
            self.error = Some("Select a web boundary to preview.".into());
            cx.notify();
            return;
        };
        self.preview_page = Some(page);
        let pages = vec![page];
        self.invoke(
            "prepare_export",
            json!({"projectId":p.id,"revision":p.revision,"pageIds":pages,"preview":true}),
            cx,
        );
    }
    fn preview_stale(&self) -> bool {
        self.preview_url.is_some()
            && self
                .preview_revision
                .is_some_and(|revision| revision != self.session.project().revision)
    }
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.preview_page else {
            return;
        };
        self.flush_properties(cx);
        self.preview_epoch += 1;
        self.preview_wait = None;
        self.preview_failed = false;
        self.web = None;
        self.preview_url = None;
        let p = self.session.project();
        self.invoke(
            "prepare_export",
            json!({"projectId":p.id,"revision":p.revision,"pageIds":vec![page],"preview":true}),
            cx,
        );
    }
    fn preview_pending(&self) -> bool {
        self.pending
            .iter()
            .any(|p| p.command == "prepare_export" && p.args["preview"] == true)
            || self
                .native_queue
                .iter()
                .any(|(name, args, _)| name == "prepare_export" && args["preview"] == true)
    }
    pub(super) fn preview_open(&self) -> bool {
        self.web.is_some() || self.preview_url.is_some() || self.preview_pending()
    }
    fn dismiss_preview(&mut self, cx: &mut Context<Self>) {
        self.floating.cancel();
        self.preview_epoch += 1;
        self.preview_wait = None;
        self.preview_failed = false;
        self.native_queue
            .retain(|(name, args, _)| !(name == "prepare_export" && args["preview"] == true));
        self.cache.remove("playing-preview");
        self.web = None;
        self.preview_url = None;
        self.invoke("close_preview", json!({}), cx);
        cx.notify();
    }
    fn preview_rect(&self, window: &Window) -> Rect {
        let viewport = window.viewport_size();
        let width = f64::from(viewport.width);
        let height = f64::from(viewport.height);
        let left = if self.panels_hidden {
            12.
        } else {
            f64::from(crate::theme::SPACE_4) + 44. + f64::from(crate::theme::SPACE_3) + 12.
        };
        let top = TOP + 12.;
        self.floating.rect("preview", Rect {
            x: left,
            y: top,
            width: width - self.right_inset(width) - 12. - left,
            height: height - f64::from(crate::theme::STATUS_BAR_HEIGHT) - 12. - top,
        }, window)
    }
    fn preview_bounds(&self, window: &Window) -> wry::Rect {
        const BAR: f64 = 36.;
        // Leave the GPUI resize handles outside the native child surface.
        const INSET: f64 = 8.;
        let rect = self.preview_rect(window);
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(rect.x + INSET, rect.y + BAR + 1.).into(),
            size: wry::dpi::LogicalSize::new(
                (rect.width - 2. * INSET).max(1.),
                (rect.height - BAR - INSET - 1.).max(1.),
            ).into(),
        }
    }
    fn canvas_project(&self) -> &Project {
        self.display_project
            .as_ref()
            .unwrap_or_else(|| self.session.project())
    }
    fn refresh(&mut self) {
        if self.home {
            return;
        }
        self.canvas_evicted = false;
        self.display_project = None;
        self.web_preview_css = None;
        self.drag_preview_page = None;
        self.drag_dirty_rect = None;
        self.released_geometry_preview = None;
        self.minimap_geometry.borrow_mut().take();
        let project = self
            .width_preview
            .and_then(|(page, size, width)| {
                responsive::preview(self.session.project(), page, size, width)
            })
            .unwrap_or_else(|| self.session.project().clone());
        self.refresh_canvas(&project);
        if self.width_preview.is_some() {
            self.preview_generation = self.preview_generation.wrapping_add(1).max(1);
            self.display_project = Some(project);
        }
    }
    fn refresh_geometry_page(&mut self, page_id: Uuid, size_id: Option<Uuid>) {
        let project = self.session.project();
        if self.play.is_some()
            || self.width_preview.is_some()
            || self.display_project.is_some()
            || project.imported_identity.is_some()
        {
            self.refresh();
            return;
        }
        let Some(page) = project.pages.iter().find(|page| page.id == page_id) else {
            self.refresh();
            return;
        };
        if page_canvas_has_dependants(project, page) || page_uses_scaled_pictures(project, page) {
            self.refresh();
            return;
        }
        let generation = self.tile_generation + 1;
        if let Some(replacement) = Self::rebuild_layouts(
            project, page_id, size_id, &self.surfaces, &self.hits, generation,
        ) {
            self.apply_page_rebuild(generation, replacement);
        } else {
            self.refresh();
        }
    }

    fn rebuild_page(
        project: &Project,
        page_id: Uuid,
        current_surfaces: &[Surface],
        current_hits: &[Hit],
        generation: u64,
    ) -> Option<(
        std::ops::Range<usize>,
        Vec<Surface>,
        std::ops::Range<usize>,
        Vec<Hit>,
    )> {
        Self::rebuild_layouts(project, page_id, None, current_surfaces, current_hits, generation)
    }

    fn rebuild_layouts(
        project: &Project,
        page_id: Uuid,
        size_id: Option<Uuid>,
        current_surfaces: &[Surface],
        current_hits: &[Hit],
        generation: u64,
    ) -> Option<(
        std::ops::Range<usize>,
        Vec<Surface>,
        std::ops::Range<usize>,
        Vec<Hit>,
    )> {
        let page = project.pages.iter().find(|page| page.id == page_id)?;
        let sizes = match size_id {
            Some(id) => std::slice::from_ref(page.size(id)?),
            None => page.sizes.as_slice(),
        };
        let surface_range = page_run(current_surfaces, |surface| {
            surface.page == page_id
                && !surface.size.is_nil()
                && size_id.is_none_or(|id| surface.size == id)
        })?;
        let hit_range = page_run(current_hits, |hit| {
            hit.page == page_id && size_id.is_none_or(|id| hit.size == id)
        })?;
        let previous: BTreeMap<(Uuid, Uuid), Surface> = current_surfaces[surface_range.clone()]
            .iter()
            .map(|surface| ((surface.page, surface.size), surface.clone()))
            .collect();
        let (mut surfaces, mut hits) = (Vec::new(), Vec::new());
        Self::build_layout_surfaces(
            project,
            page,
            sizes,
            &previous,
            generation,
            (&mut surfaces, &mut hits),
            |_| {},
        );
        if surfaces.len() != sizes.len() {
            return None;
        }
        Some((surface_range, surfaces, hit_range, hits))
    }

    fn apply_page_rebuild(
        &mut self,
        generation: u64,
        (surface_range, surfaces, hit_range, hits): (
            std::ops::Range<usize>,
            Vec<Surface>,
            std::ops::Range<usize>,
            Vec<Hit>,
        ),
    ) {
        self.tile_generation = generation;
        self.surfaces.splice(surface_range, surfaces);
        self.hits.splice(hit_range, hits);
    }

    fn refresh_page_in_place(&mut self, project: &Project, page_id: Uuid) -> bool {
        let generation = self.tile_generation + 1;
        let Some(replacement) =
            Self::rebuild_page(project, page_id, &self.surfaces, &self.hits, generation)
        else {
            return false;
        };
        self.apply_page_rebuild(generation, replacement);
        true
    }

    fn show_preview(&mut self, preview: Project, page: Option<Uuid>) {
        if self.home {
            return;
        }
        let in_place = page.is_some_and(|page| {
            (self.display_project.is_none() || self.drag_preview_page == Some(page))
                && self.refresh_page_in_place(&preview, page)
        });
        if !in_place {
            self.refresh_canvas(&preview);
        }
        self.drag_preview_page = page;
        self.preview_generation = self.preview_generation.wrapping_add(1).max(1);
        self.display_project = Some(preview);
    }

    fn preview_project(source: &Project, commands: Vec<Command>) -> Option<Project> {
        let mut commands = commands.into_iter();
        let mut project = source.apply(source.revision, commands.next()?).ok()?;
        for command in commands {
            project = project.apply(project.revision, command).ok()?;
        }
        Some(project)
    }

    fn refresh_canvas(&mut self, project: &Project) {
        let scaled = self.canvas_pictures_for(project);
        let canvas_project;
        let project = if scaled.is_empty() {
            project
        } else {
            canvas_project = {
                let mut copy = project.clone();
                for (id, uri) in scaled {
                    copy.pictures.insert(id, uri);
                }
                copy
            };
            &canvas_project
        };
        let mut hits = std::mem::take(&mut self.hits);
        hits.clear();
        self.reference_images.retain(|id, (source, _)| {
            project.pictures.get(id).is_some_and(|uri| Arc::ptr_eq(uri, source))
                && project.reference.iter().any(|item| {
                    matches!(&item.kind, desegnos_core::ReferenceKind::Image { picture, .. } if picture == id)
                })
        });
        self.tile_generation += 1;
        let previous = std::mem::take(&mut self.surfaces)
            .into_iter()
            .map(|surface| ((surface.page, surface.size), surface))
            .collect::<BTreeMap<_, _>>();
        let mut surfaces = Vec::with_capacity(previous.len());
        for page in &project.pages {
            Self::build_page_surfaces(
                project, page, &previous, self.tile_generation, (&mut surfaces, &mut hits),
                |elements| self.play_elements(project, page.id, elements),
            );
        }
        for item in &project.reference {
            if matches!(item.kind, desegnos_core::ReferenceKind::Element { .. })
                && let Ok(snapshot) = desegnos_core::reference_canvas_snapshot(project, item.id)
            {
                surfaces.push(Surface::new(
                    (item.id, Uuid::nil()),
                    item.rect,
                    snapshot.svg,
                    self.tile_generation,
                    &previous,
                ));
            }
        }
        self.surfaces = surfaces;
        self.hits = hits;
    }
    fn build_page_surfaces(
        project: &Project,
        page: &desegnos_core::Page,
        previous: &BTreeMap<(Uuid, Uuid), Surface>,
        generation: u64,
        output: (&mut Vec<Surface>, &mut Vec<Hit>),
        play_elements: impl FnMut(&mut [Element]),
    ) {
        Self::build_layout_surfaces(project, page, &page.sizes, previous, generation, output, play_elements);
    }

    fn build_layout_surfaces(
        project: &Project,
        page: &desegnos_core::Page,
        sizes: &[desegnos_core::PageSize],
        previous: &BTreeMap<(Uuid, Uuid), Surface>,
        generation: u64,
        (surfaces, hits): (&mut Vec<Surface>, &mut Vec<Hit>),
        mut play_elements: impl FnMut(&mut [Element]),
    ) {
        fn walk(
            elements: &[Element],
            forest: &Arc<Vec<Element>>,
            path: &mut Vec<usize>,
            page: Uuid,
            size: Uuid,
            origin: (f64, f64),
            ancestry: (Option<Uuid>, bool, bool, desegnos_core::LayerAffine),
            out: &mut Vec<Hit>,
        ) {
            for (index, e) in elements.iter().enumerate() {
                let painted = ancestry.1 && e.visible;
                let editable = ancestry.2 && !e.locked && painted;
                let rect = Rect {
                    x: origin.0 + e.rect.x,
                    y: origin.1 + e.rect.y,
                    ..e.rect
                };
                let visual = if e.rotation != 0. || e.style.flip_x || e.style.flip_y || e.style.artwork_transform.is_some() {
                    ancestry.3.compose(e.artwork_transform().about(artwork_transform::center(rect)))
                } else {
                    ancestry.3
                };
                path.push(index);
                out.push(Hit {
                    page,
                    size,
                    element: ElementHandle::shared(forest.clone(), path, e.id),
                    rect,
                    parent: ancestry.0,
                    index,
                    painted,
                    editable,
                    visual: (!visual.is_identity()).then(|| Box::new(visual)),
                });
                walk(
                    &e.children,
                    forest,
                    path,
                    page,
                    size,
                    (rect.x, rect.y),
                    (Some(e.id), painted, editable, visual),
                    out,
                );
                path.pop();
            }
        }
        for size in sizes {
            let mut elements = desegnos_core::resolve_layout_elements(project, page, size.id);
            play_elements(&mut elements);
            let forest = Arc::new(elements);
            let start = hits.len();
            walk(
                forest.as_slice(),
                &forest,
                &mut Vec::new(),
                page.id,
                size.id,
                (size.x, size.y),
                (None, true, true, desegnos_core::LayerAffine::IDENTITY),
                hits,
            );
            let Ok(snapshot) = desegnos_core::canvas_snapshot_for_elements_borrowed(
                project,
                page.id,
                size.id,
                forest.as_slice(),
            ) else {
                hits.truncate(start);
                continue;
            };
            surfaces.push(Surface::new(
                (page.id, size.id),
                size.rect(),
                snapshot.svg,
                generation,
                previous,
            ));
            for hit in &mut hits[start..] {
                if let Some(rect) = snapshot.bounds.get(&hit.element.id) {
                    hit.rect = Rect {
                        x: rect.x + size.x,
                        y: rect.y + size.y,
                        ..*rect
                    };
                }
            }
        }
    }

    fn canvas_picture_scale(&self) -> f64 {
        2f64.powi(self.camera[2].log2().ceil() as i32)
    }

    fn canvas_picture_widths(project: &Project) -> BTreeMap<Uuid, f64> {
        fn walk(elements: &[Element], widths: &mut BTreeMap<Uuid, f64>, instances: bool) {
            for element in elements {
                // A linked instance only changes position; its picture and width
                // come from the master, which is visited once below.
                if instances && element.link.is_some() {
                    continue;
                }
                if let Some(id) = element.image {
                    let entry = widths.entry(id).or_insert(0.);
                    *entry = entry.max(element.rect.width);
                }
                walk(&element.children, widths, instances);
            }
        }
        let mut widths = BTreeMap::new();
        for layout in project.pages.iter().flat_map(|page| &page.sizes) {
            walk(&layout.elements, &mut widths, true);
        }
        for item in &project.reference {
            if let desegnos_core::ReferenceKind::Element { element } = &item.kind {
                walk(std::slice::from_ref(element.as_ref()), &mut widths, false);
            }
        }
        for definition in project.linked.values() {
            walk(std::slice::from_ref(&definition.master), &mut widths, false);
        }
        widths
    }

    fn canvas_pictures_for(&mut self, project: &Project) -> BTreeMap<Uuid, Arc<str>> {
        let widths = Self::canvas_picture_widths(project);
        let scale = self.canvas_picture_scale();
        self.canvas_picture_scale = (!widths.is_empty()).then_some(scale);
        let mut scaled = BTreeMap::new();
        for (id, width) in widths {
            let bucket = ((width * scale).ceil() as u32)
                .max(64)
                .next_power_of_two()
                .min(4096);
            let key = (id, bucket);
            match self.canvas_pictures.get(&key) {
                Some(Some(uri)) => {
                    scaled.insert(id, uri.clone());
                }
                Some(None) => {}
                None => {
                    if project.picture_uri(id).is_some() {
                        self.canvas_picture_jobs.request(key);
                    } else {
                        self.canvas_pictures.insert(key, None);
                    }
                }
            }
        }
        scaled
    }

    fn scale_canvas_pictures(&mut self, cx: &mut Context<Self>) {
        let (epoch, jobs) = self.canvas_picture_jobs.start_pending();
        for key in jobs {
            let (id, bucket) = key;
            let Some(uri) = self.session.project().picture_uri(id) else {
                self.canvas_picture_jobs.finish(epoch, key, false);
                self.canvas_pictures.insert(key, None);
                continue;
            };
            cx.spawn(async move |app, cx| {
                let copy = cx
                    .background_executor()
                    .spawn(async move {
                        desegnos_core::scaled_to_width(&uri, bucket)
                            .ok()
                            .flatten()
                            .map(Arc::from)
                    })
                    .await;
                let _ = app.update(cx, |s, cx| {
                    let resized = copy.is_some();
                    if s.canvas_picture_jobs.finish(epoch, key, resized) {
                        s.canvas_pictures.insert(key, copy);
                        if resized {
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }

    fn hit(&self) -> Option<&Hit> {
        self.selected.and_then(|(p, e, s)| {
            self.hits
                .iter()
                .find(|h| h.page == p && h.element.id == e && h.size == s)
        })
    }
    fn fit(&mut self, window: &Window) {
        let mut x0 = f64::INFINITY;
        let mut y0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y1 = f64::NEG_INFINITY;
        for page in &self.session.project().pages {
            for s in &page.sizes {
                x0 = x0.min(s.x);
                y0 = y0.min(s.y);
                x1 = x1.max(s.x + s.width as f64);
                y1 = y1.max(s.y + s.height as f64);
            }
        }
        for item in &self.session.project().reference {
            x0 = x0.min(item.rect.x);
            y0 = y0.min(item.rect.y);
            x1 = x1.max(item.rect.x + item.rect.width);
            y1 = y1.max(item.rect.y + item.rect.height);
        }
        if x0.is_finite() {
            self.camera = self.fit_camera(
                window,
                Rect {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                },
            );
        } else {
            self.camera = [EMPTY_CAMERA_X, TOP, 1.];
        }
    }
    fn button(
        &self,
        id: &str,
        label: &str,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let disabled = match id {
            "generation" => {
                self.nothing_to_generate()
                    || self.pending.iter().any(|p| {
                        matches!(
                            p.command.as_str(),
                            "prepare_generation" | "start_generation" | "retry_generation"
                        )
                    })
                    || self.cache.get("generation").is_some_and(|v| {
                        matches!(v["status"].as_str(), Some("generating" | "applying"))
                    })
            }
            "undo" => self.workspace["canUndo"] != true || self.native_busy,
            "redo" => self.workspace["canRedo"] != true || self.native_busy,
            "start-generation" => self
                .pending
                .iter()
                .any(|p| matches!(p.command.as_str(), "start_generation" | "retry_generation")),
            "start-export" => self.pending.iter().any(|p| p.command == "start_export"),
            "rename-project-submit" => {
                self.fields.value("rename-project", cx).trim().is_empty()
                    || self
                        .pending
                        .iter()
                        .any(|p| p.command == "edit_project")
            }
            "read-website" => {
                self.fields.value("import-url", cx).trim().is_empty()
                    || self.working()
                    || self.reading_website()
            }
            "save-named" => {
                self.fields.value("save-name", cx).trim().is_empty()
                    || self
                        .pending
                        .iter()
                        .any(|p| p.command == "save_untitled_project")
            }
            _ => false,
        };
        let button = crate::ui::button(id.to_owned(), label.to_owned(), cx);
        if disabled {
            crate::ui::disabled(button)
        } else {
            button.on_click(cx.listener(move |s, _, w, cx| action(s, w, cx)))
        }
    }
}
impl AppView {
    fn active_shape(&self) -> &'static str {
        if matches!(self.tool, "rectangle" | "ellipse" | "line") {
            self.tool
        } else {
            match self
                .cache
                .get("remembered-shape")
                .and_then(Value::as_str)
            {
                Some("ellipse") => "ellipse",
                Some("line") => "line",
                _ => "rectangle",
            }
        }
    }

    fn shape_icon(shape: &str) -> &'static str {
        match shape {
            "ellipse" => "tool-ellipse",
            "line" => "tool-line",
            _ => "tool-rect",
        }
    }

    fn boundary_icon(&self) -> &'static str {
        match self.boundary_kind {
            "slide" => "rectangle",
            "image" => "image",
            _ => "canvas",
        }
    }

    fn request_icon(&self) -> &'static str {
        match self.request_shape {
            "rect" => "tool-rect",
            "ellipse" => "tool-ellipse",
            "polygon" => "tool-polygon",
            "freehand" => "tool-freehand",
            _ => "tool-pick",
        }
    }

    fn strip_button(&self, id: &'static str, icon_name: &str, active: bool, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        div()
            .id(id)
            .relative()
            .w(px(32.))
            .h(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(if active { t.accent } else { rgba(0x00000000) })
            .bg(if active { t.selected } else { rgba(0x00000000) })
            .text_color(t.text)
            .cursor_pointer()
            .hover(move |d| d.bg(if active { t.selected } else { t.surface_muted }))
            .active(move |d| d.bg(t.surface_sunken))
            .child(icon(icon_name, 16., t.text))
    }

    fn strip_flyout(&self, id: &'static str, icon_name: &str, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        div()
            .id(id)
            .absolute()
            .right(px(-3.))
            .bottom(px(-3.))
            .w(px(17.))
            .h(px(17.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(t.border_soft)
            .bg(t.surface_raised)
            .text_color(t.muted)
            .cursor_pointer()
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .child(icon(icon_name, 12., t.muted))
    }

    pub(super) fn render_tool_strip(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let shape = self.active_shape();
        let max_height = f64::from(window.viewport_size().height)
            - TOP
            - 20.
            - crate::theme::STATUS_BAR_HEIGHT as f64
            - 16.;
        let mut card = div()
            .id("tool-strip")
            .absolute()
            .left(px(20. + crate::theme::SPACE_4))
            .top(px(TOP as f32 + 20. + crate::theme::SPACE_4))
            .w(px(44.))
            .max_h(px(max_height as f32))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(crate::theme::SPACE_1))
            .pt(px(crate::theme::SPACE_2))
            .pb(px(crate::theme::SPACE_3))
            .border_1()
            .border_color(t.border)
            .rounded(px(crate::theme::RADIUS_XL))
            .bg(t.surface)
            .shadow(t.shadow_2())
            .overflow_y_scroll();
        card = card.child(
            self.strip_button("tool-select", "tool-select", self.tool == "select", cx)
                .tooltip(crate::ui::tip("Select · V"))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.set_tool("select");
                    cx.notify();
                })),
        );
        let boundary_top = TOP as f32 + crate::theme::SPACE_4 + crate::theme::SPACE_2 + 34.;
        card = card.child(
            div()
                .relative()
                .child(
                    self.strip_button(
                        "tool-boundary",
                        "tool-boundary",
                        self.tool == "boundary",
                        cx,
                    )
                    .tooltip(crate::ui::tip(format!(
                        "Boundary · B · {}",
                        match self.boundary_kind {
                            "slide" => "Slide",
                            "image" => "Image",
                            _ => "Page",
                        }
                    )))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.set_tool("boundary");
                        cx.notify();
                    })),
                )
                .child(
                    self.strip_flyout("tool-boundary-flyout", self.boundary_icon(), cx)
                        .tooltip(crate::ui::tip(format!(
                            "Boundary kind · {}",
                            match self.boundary_kind {
                                "slide" => "Slide",
                                "image" => "Image",
                                _ => "Page",
                            }
                        )))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.tool_menu = Some(("boundary", boundary_top));
                            cx.notify();
                        })),
                ),
        );
        let request_top = boundary_top + 34.;
        card = card.child(
            div()
                .relative()
                .child(
                    self.strip_button("tool-request", "tool-request", self.tool == "request", cx)
                        .tooltip(crate::ui::tip("Request · F"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.set_tool("request");
                            cx.notify();
                        })),
                )
                .child(
                    self.strip_flyout("tool-request-flyout", self.request_icon(), cx)
                        .tooltip(crate::ui::tip(format!(
                            "Request area shape · {}",
                            match self.request_shape {
                                "rect" => "Rectangle",
                                "ellipse" => "Ellipse",
                                "polygon" => "Polygon",
                                "freehand" => "Freehand",
                                _ => "Pick",
                            }
                        )))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.tool_menu = Some(("request", request_top));
                            cx.notify();
                        })),
                ),
        );
        card = card.child(
            self.strip_button("tool-text", "tool-text", self.tool == "text", cx)
                .tooltip(crate::ui::tip("Text · T"))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.set_tool("text");
                    cx.notify();
                })),
        );
        let shape_top = request_top + 34.;
        card = card.child(
            div()
                .relative()
                .child(
                    self.strip_button(
                        "tool-shape",
                        Self::shape_icon(shape),
                        matches!(self.tool, "rectangle" | "ellipse" | "line"),
                        cx,
                    )
                    .tooltip(crate::ui::tip(format!(
                        "{} · {}",
                        match shape {
                            "ellipse" => "Ellipse",
                            "line" => "Line",
                            _ => "Rectangle",
                        },
                        match shape {
                            "ellipse" => "O",
                            "line" => "L",
                            _ => "R",
                        }
                    )))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.set_tool(shape);
                        s.cache
                            .insert("remembered-shape".into(), json!(shape));
                        cx.notify();
                    })),
                )
                .child(
                    div()
                        .id("tool-shape-flyout")
                        .absolute()
                        .right(px(-3.))
                        .bottom(px(-3.))
                        .w(px(16.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_br(px(3.))
                        .border_1()
                        .border_color(t.border_soft)
                        .bg(t.surface_raised)
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.surface_muted))
                        .child(icon("tool-caret", 8., t.muted))
                        .tooltip(crate::ui::tip(format!(
                            "Shape tools · {}",
                            match shape {
                                "ellipse" => "Ellipse",
                                "line" => "Line",
                                _ => "Rectangle",
                            }
                        )))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.tool_menu = Some(("shape", shape_top));
                            cx.notify();
                        })),
                ),
        );
        card = card.child(
            self.strip_button("tool-image", "tool-image", false, cx)
                .tooltip(crate::ui::tip("Image · Ctrl+Shift+I"))
                .on_click(cx.listener(|s, _, _, cx| s.pick_image(cx))),
        );
        card = card.child(
            self.strip_button("tool-insert", "insert", self.panel == Some("insert"), cx)
                .tooltip(crate::ui::tip("Insert · Ctrl+I"))
                .on_click(cx.listener(|s, _, _, cx| s.show_panel("insert", cx))),
        );
        for (tool, id, name, title) in [
            ("pointer", "tool-pointer", "tool-pointer", "Pointer · P"),
            ("note", "tool-note", "tool-note", "Note · N"),
            ("pan", "tool-pan", "tool-pan", "Pan · H"),
        ] {
            card = card.child(
                self.strip_button(id, name, self.tool == tool, cx)
                    .tooltip(crate::ui::tip(title))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.set_tool(tool);
                        cx.notify();
                    })),
            );
        }
        card
    }

    fn menu_scrim(id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    }

    pub(super) fn render_tool_menu(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (kind, top) = self.tool_menu?;
        let t = crate::theme::tokens(cx);
        let mut popup = div()
            .id("tool-menu")
            .absolute()
            .left(px(58.))
            .top(px(top))
            .w(px(190.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(crate::theme::SPACE_2))
            .border_1()
            .border_color(t.border)
            .rounded(px(crate::theme::RADIUS_LG))
            .bg(t.surface_raised)
            .shadow(t.shadow_2())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let items: Vec<(&'static str, &'static str, bool)> = match kind {
            "boundary" => vec![
                ("page", "Page", self.boundary_kind == "page"),
                ("slide", "Slide", self.boundary_kind == "slide"),
                ("image", "Image", self.boundary_kind == "image"),
            ],
            "request" => vec![
                ("pick", "Pick", self.request_shape == "pick"),
                ("rect", "Rectangle", self.request_shape == "rect"),
                ("ellipse", "Ellipse", self.request_shape == "ellipse"),
                ("polygon", "Polygon", self.request_shape == "polygon"),
                ("freehand", "Freehand", self.request_shape == "freehand"),
            ],
            _ => vec![
                ("rectangle", "Rectangle", self.active_shape() == "rectangle"),
                ("ellipse", "Ellipse", self.active_shape() == "ellipse"),
                ("line", "Line", self.active_shape() == "line"),
            ],
        };
        for (value, label, checked) in items {
            let icon_name = match (kind, value) {
                ("boundary", "page") => "canvas",
                ("boundary", "slide") => "rectangle",
                ("boundary", "image") => "image",
                ("request", "pick") => "tool-pick",
                ("request", "rect") => "tool-rect",
                ("request", "ellipse") => "tool-ellipse",
                ("request", "polygon") => "tool-polygon",
                ("request", "freehand") => "tool-freehand",
                ("shape", "ellipse") => "tool-ellipse",
                ("shape", "line") => "tool-line",
                _ => "tool-rect",
            };
            let row = div()
                .id(SharedString::from(format!("tool-menu-{kind}-{value}")))
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(t.text)
                .cursor_pointer()
                .hover(move |d| d.bg(t.surface_muted))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(if checked {
                            icon("check", 14., t.accent).into_any_element()
                        } else {
                            div().w(px(14.)).h(px(14.)).into_any_element()
                        }),
                )
                .child(icon(icon_name, 14., t.text))
                .child(div().flex_1().min_w(px(0.)).truncate().child(label))
                .on_click(cx.listener(move |s, _, _, cx| {
                    match kind {
                        "boundary" => {
                            s.boundary_kind = match value {
                                "slide" => "slide",
                                "image" => "image",
                                _ => "page",
                            };
                            s.set_tool("boundary");
                        }
                        "request" => {
                            s.request_shape = match value {
                                "rect" => "rect",
                                "ellipse" => "ellipse",
                                "polygon" => "polygon",
                                "freehand" => "freehand",
                                _ => "pick",
                            };
                            s.set_tool("request");
                        }
                        _ => {
                            s.set_tool(match value {
                                "ellipse" => "ellipse",
                                "line" => "line",
                                _ => "rectangle",
                            });
                            s.cache.insert("remembered-shape".into(), json!(value));
                        }
                    }
                    s.tool_menu = None;
                    cx.notify();
                }));
            popup = popup.child(row);
        }
        Some(
            Self::menu_scrim("tool-menu-scrim")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.tool_menu = None;
                        cx.notify();
                    }),
                )
                .child(popup),
        )
    }

    fn canvas_cursor(&self) -> CursorStyle {
        if let Some(cursor) = self.artwork_drag_cursor() {
            return cursor;
        }
        if self.hold_pan || self.drag.as_ref().is_some_and(|d| d.pan) {
            return CursorStyle::ClosedHand;
        }
        if self.eyedropper.is_some() {
            return CursorStyle::Crosshair;
        }
        if self.paint_format {
            return CursorStyle::DragCopy;
        }
        match self.tool {
            "pan" => CursorStyle::OpenHand,
            "request" | "boundary" | "pointer" | "text" | "image" | "insert" | "rectangle"
            | "ellipse" | "line" => CursorStyle::Crosshair,
            _ => CursorStyle::Arrow,
        }
    }

    fn scroll_canvas(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(20.));
        if !f32::from(d.x).is_finite() || !f32::from(d.y).is_finite() {
            return;
        }
        self.cef_wheel(e);
        if e.modifiers.control {
            if view::zoom_camera_for_wheel(&mut self.camera, e.position, d.y) {
                self.detail_motion = Some(DetailMotion::Zoom(Instant::now() + DetailMotion::QUIET));
            }
        } else {
            self.pan_canvas(
                self.camera[0] + f64::from(d.x),
                self.camera[1] + f64::from(d.y),
            );
        }
        cx.notify();
    }
}
impl AppView {
    fn pan_canvas(&mut self, x: f64, y: f64) {
        if self.camera[..2] == [x, y] {
            return;
        }
        self.camera[..2].copy_from_slice(&[x, y]);
        self.detail_motion = (self.camera[2] > 1.)
            .then(|| DetailMotion::Pan(Instant::now() + DetailMotion::QUIET));
    }

    fn arm_detail_refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detail_timer_armed {
            return;
        }
        let Some(mut deadline) = self.detail_motion.map(DetailMotion::deadline) else {
            return;
        };
        self.detail_timer_armed = true;
        cx.spawn_in(window, async move |app, cx| {
            loop {
                Timer::after(deadline.saturating_duration_since(Instant::now())).await;
                let Ok(Some(next)) = app.update_in(cx, |s, window, cx| {
                    // Motion may have moved the deadline. Wait for quiet without a
                    // redundant foreground frame while a drag/wheel burst continues.
                    if let Some(next) = s.detail_motion.map(DetailMotion::deadline)
                        && next > Instant::now()
                    {
                        return Some(next);
                    }
                    s.detail_timer_armed = false;
                    window.refresh();
                    cx.notify();
                    None
                }) else {
                    break;
                };
                deadline = next;
            }
        })
        .detach();
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static FRAME_TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let profile = (*FRAME_TIMING.get_or_init(|| std::env::var_os("DESEGNOS_FRAME_TIMING").is_some())
            && self.drag.as_ref().is_some_and(|drag| drag.pan)).then(Instant::now);
        if !self.home
            && (window.focused(cx).is_none()
                || window
                    .focused(cx)
                    .is_some_and(|focused| self.start_focus.values().any(|h| *h == focused)))
        {
            window.focus(&self.focus);
        }
        let mode = match self
            .cache
            .get("get_app_settings")
            .and_then(|v| v["editorTheme"].as_str())
        {
            Some("light") => gpui_component::ThemeMode::Light,
            Some("dark") => gpui_component::ThemeMode::Dark,
            Some("system") => window.appearance().into(),
            _ => gpui_component::ThemeMode::Light,
        };
        if gpui_component::Theme::global(cx).mode != mode {
            gpui_component::Theme::change(mode, Some(window), cx);
            crate::theme::apply_fonts(cx);
            #[cfg(target_os = "linux")]
            browser::sync_gtk_color_scheme(mode == gpui_component::ThemeMode::Dark);
        }
        self.dock_layout.dock_width = self.dock_layout.dock_width.clamp(
            200.,
            (f64::from(window.viewport_size().width) - LEFT - 200.).clamp(200., 600.),
        );
        self.dock_layout.properties_height = self.dock_layout.properties_height.clamp(
            100.,
            (f64::from(window.viewport_size().height) - TOP - 160.).clamp(100., 800.),
        );
        let title = if self.home {
            "Desegnos".to_owned()
        } else {
            format!(
                "{}{} — Desegnos",
                self.session.project().name,
                if self.workspace["dirty"] == true {
                    " •"
                } else {
                    ""
                }
            )
        };
        if window.window_title() != title {
            window.set_window_title(&title);
        }
        if !self.home && self.canvas_evicted {
            self.refresh();
        }
        if self.needs_fit {
            self.fit(window);
            self.needs_fit = false;
        }
        let picture_refresh = self.canvas_picture_jobs.take_refresh();
        if !self.home
            && (picture_refresh
                || self
                    .canvas_picture_scale
                    .is_some_and(|used| used != self.canvas_picture_scale()))
        {
            let project = match &self.display_project {
                Some(project) => project.clone(),
                None => self.session.project().clone(),
            };
            self.refresh_canvas(&project);
        }
        if !self.home {
            self.scale_canvas_pictures(cx);
        }
        if self.presenting() {
            self.cef_canvas.hide();
            return self.render_presentation(window, cx).into_any_element();
        }
        #[cfg(target_os = "linux")]
        if self.preview_open() || self.import_web.is_some() {
            browser::sync_gtk_color_scheme(gpui_component::Theme::global(cx).mode
                == gpui_component::ThemeMode::Dark);
        }
        self.open_preview(window, cx);
        self.open_import_browser(window, cx);
        let width = f64::from(window.viewport_size().width);
        let height = f64::from(window.viewport_size().height);
        if self.home {
            self.last_window_size = Some((width, height));
            let had_canvas = !std::mem::replace(&mut self.canvas_evicted, true);
            if self.cef_canvas.close(window) || had_canvas {
                self.hits = Vec::new();
                self.surfaces = Vec::new();
                self.clear_drag_sprite(Some(window));
                if let Some(grid) = self.grid_image.borrow_mut().take() {
                    grid.retire(window);
                }
                self.display_project = None;
                self.drag_preview_page = None;
                self.drag_dirty_rect = None;
                self.minimap_geometry.borrow_mut().take();
                self.canvas_picture_jobs.reset();
                self.canvas_pictures.clear();
                self.canvas_picture_scale = None;
                self.tile_project = None;
                self.detail_motion = None;
                self.tile_raster.discard();
                for (_, tile) in std::mem::take(&mut self.tiles) {
                    let _ = window.drop_image(tile.image);
                }
                window.request_atlas_upload_trim();
                self.painted_tile_level = None;
                // Let the renderer retire the previous scene's image textures
                // even when Home has no further input or animation.
                window.on_next_frame(|window, _| {
                    window.refresh();
                    window.on_next_frame(|window, _| window.refresh());
                });
            }
            return self.render_home(window, cx).into_any_element();
        }
        if let Some((old_w, old_h)) = self.last_window_size
            && ((old_w - width).abs() > 0.5 || (old_h - height).abs() > 0.5)
            && self.play.is_none()
        {
            let old_box = self.surface_box_for(old_w, old_h);
            let new_box = self.surface_box_for(width, height);
            self.camera = view::scale_camera_for_resize(self.camera, old_box, new_box);
        }
        self.last_window_size = Some((width, height));
        if let Some(web) = &self.web {
            let _ = web.set_bounds(self.preview_bounds(window));
        }
        let mut root = div()
            .id("desegnos-editor")
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(chrome_color(0xf5f5f5, cx))
            .text_size(px(12.))
            .text_color(chrome_color(0x1e1e1e, cx))
            .font_family(crate::theme::FONT_UI)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up))
            .on_mouse_move(cx.listener(Self::movement))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| {
                    s.minimap_drag = false;
                    s.finish_dock_resize(cx);
                    s.settle_slider_preview(cx);
                    s.settle_scrub(window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| {
                    s.minimap_drag = false;
                    s.finish_dock_resize(cx);
                    s.settle_slider_preview(cx);
                    s.settle_scrub(window, cx);
                }),
            );
        let [x, y, z] = self.camera;
        let canvas_width = (width - LEFT - self.right_inset(width)).max(100.);
        let canvas_height = (height - TOP - 24.).max(100.);
        self.canvas_bounds
            .set((LEFT, TOP, LEFT + canvas_width, TOP + canvas_height));
        let canvas = div()
            .absolute()
            .left(px(LEFT as f32))
            .top(px(TOP as f32))
            .w(px(canvas_width as f32))
            .h(px(canvas_height as f32))
            .overflow_hidden()
            .cursor(self.canvas_cursor());
        let mut canvas = canvas
            .id("canvas-interaction")
            .on_drop::<ExternalPaths>(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                s.drop_files(paths.paths().to_vec(), w.mouse_position(), cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::context_click))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::up))
            .on_scroll_wheel(cx.listener(Self::scroll_canvas));
        let web_artwork = self.sync_cef_canvas(window, cx);
        self.sync_cef_code_highlights(web_artwork, window);
        if web_artwork.is_none() {
            canvas = canvas.child(self.render_grid());
        }
        if self.tool == "select"
            && !self.hold_pan
            && !self.hold_zoom
            && layers::first_run_blank(self.session.project())
        {
            let t = crate::theme::tokens(cx);
            let focused = self.first_page_focus.is_focused(window);
            let action = crate::ui::labeled_icon(
                "canvas-add-page",
                "plus",
                "Add page",
                false,
                cx,
            )
            .w(px(FIRST_PAGE_ACTION_WIDTH))
            .track_focus(&self.first_page_focus)
            .when(focused, move |d| d.border_2().border_color(t.focus))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if !event.is_held
                    && matches!(event.keystroke.key.as_str(), "enter" | "space" | " ")
                    && !modifiers.control
                    && !modifiers.platform
                    && !modifiers.alt
                    && !modifiers.shift
                {
                    cx.stop_propagation();
                    s.activate_add_page(window, cx);
                }
            }))
            .on_click(cx.listener(|s, _, window, cx| s.activate_add_page(window, cx)));
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(((canvas_width as f32 - FIRST_PAGE_ACTION_WIDTH) / 2.).max(0.)))
                    .top(px(((canvas_height as f32 - crate::theme::CONTROL_MD) / 2.).max(0.)))
                    .child(action),
            );
        }
        let layer_selection = self.selection();
        let mut active_element_boundaries: BTreeSet<(Uuid, Uuid)> = BTreeSet::new();
        if let Some(drag) = self.drag.as_ref().filter(|d| {
            !d.pan && !d.zoom && !d.marquee && d.dx.abs() + d.dy.abs() > 2.
        }) {
            if let Some(DragItem::Reference(item)) = &drag.item
                && drag.origins.is_empty()
            {
                let moved = Rect {
                    x: item.rect.x + drag.dx / drag.camera[2],
                    y: item.rect.y + drag.dy / drag.camera[2],
                    width: item.rect.width,
                    height: item.rect.height,
                };
                if let Some((page, size)) = self.boundary_for_rect(moved) {
                    active_element_boundaries.insert((page, size.id));
                }
            } else if drag.item.is_none() && !layer_selection.is_empty() {
                if let Some(bounds) = transform::bounds(&layer_selection)
                    && let Some((page, size)) = self.boundary_for_rect(bounds)
                {
                    active_element_boundaries.insert((page, size.id));
                }
            }
        } else {
            active_element_boundaries
                .extend(layer_selection.iter().map(|hit| (hit.page, hit.size)));
        }
        let mut accent_labels: BTreeSet<(Uuid, Uuid)> = self.boundary.into_iter().collect();
        accent_labels.extend(active_element_boundaries.iter().copied());
        let boundary_outline = if layer_selection.is_empty()
            && self.selected_items.is_empty()
            && self.reference.is_none()
            && self.pointer.is_none()
        {
            self.boundary
        } else {
            None
        };
        let t = crate::theme::tokens(cx);
        for p in &self.canvas_project().pages {
            for size in &p.sizes {
                let (page_id, drag_size) = (p.id, size.clone());
                let tint = if accent_labels.contains(&(p.id, size.id)) {
                    t.accent_ink
                } else {
                    t.muted
                };
                canvas = canvas
                    .child(
                        div()
                            .absolute()
                            .left(px((x - LEFT + size.x * z) as f32))
                            .top(px((y - TOP + size.y * z - BOUNDARY_LABEL_HEIGHT) as f32))
                            .text_color(tint)
                            .id(SharedString::from(format!("boundary-label-{}", size.id)))
                            .cursor_pointer()
                            .child(layers::boundary_label(p, size))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                    s.flush_properties(cx);
                                    s.boundary = Some((page_id, drag_size.id));
                                    s.selected = None;
                                    s.additional.clear();
                                    s.selected_items.clear();
                                    s.reference = None;
                                    s.pointer = None;
                                    w.focus(&s.focus);
                                    s.begin_item_drag(
                                        e,
                                        DragItem::Boundary(page_id, drag_size.clone()),
                                    );
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px((x - LEFT + size.x * z) as f32))
                            .top(px((y - TOP + size.y * z) as f32))
                            .w(px((size.width as f64 * z) as f32))
                            .h(px((size.height as f64 * z) as f32))
                            .bg(color(&p.background)),
                    );
            }
        }
        let tiles = self.visible_tiles(width, height, window, cx, web_artwork);
        let browser_images = self.cef_canvas.images();
        let mut foreground = None;
        if let Some(sprite) = &self.drag_sprite
            && let Some(img) = &sprite.image
        {
            let live_rect = if let Some(settled) = sprite.settled_rect {
                Some(settled)
            } else if let Some(drag) = &self.drag {
                let ((dx, dy), _) = self.drag_translation(drag);
                Some(if let Some(corner) = drag.resize {
                    let (after, _) =
                        self.drag_resize_rect(drag, sprite.origin_bounds, corner, dx, dy);
                    let sx = after.width / sprite.origin_bounds.width.max(1.);
                    let sy = after.height / sprite.origin_bounds.height.max(1.);
                    Rect {
                        x: after.x + (sprite.padded_bounds.x - sprite.origin_bounds.x) * sx,
                        y: after.y + (sprite.padded_bounds.y - sprite.origin_bounds.y) * sy,
                        width: (sprite.padded_bounds.width * sx).max(1.),
                        height: (sprite.padded_bounds.height * sy).max(1.),
                    }
                } else {
                    Rect {
                        x: sprite.padded_bounds.x + dx,
                        y: sprite.padded_bounds.y + dy,
                        width: sprite.padded_bounds.width,
                        height: sprite.padded_bounds.height,
                    }
                })
            } else {
                None
            };
            if let Some(live_rect) = live_rect {
                foreground = Some((img.clone(), live_rect));
            }
        }
        canvas = canvas.child(canvas_tiles::paint_canvas_layers(
            tiles, browser_images, foreground, [x - LEFT, y - TOP], z,
        ));
        if web_artwork.is_some() {
            canvas = canvas.child(self.render_grid());
        }
        let drop_target = self.drag.as_ref()
            .filter(|drag| !drag.pan && !drag.marquee && drag.item.is_none() && drag.resize.is_none()
                && drag.dx.abs() + drag.dy.abs() > 2.)
            .and_then(|drag| self.drag_target(drag))
            .map(|(page, size)| (page, size.id));
        for p in &self.canvas_project().pages {
            for size in &p.sizes {
                let selected = boundary_outline == Some((p.id, size.id));
                let (left, top) = (
                    (x - LEFT + size.x * z) as f32,
                    (y - TOP + size.y * z) as f32,
                );
                let (w, h) = (
                    (size.width as f64 * z) as f32,
                    (size.height as f64 * z) as f32,
                );
                let element_active = !selected && active_element_boundaries.contains(&(p.id, size.id));
                canvas = canvas.child(
                    div()
                        .absolute()
                        .left(px(left - 1.))
                        .top(px(top - 1.))
                        .w(px(w + 2.))
                        .h(px(h + 2.))
                        .border_1()
                        .border_color(if drop_target == Some((p.id, size.id)) {
                            rgb(0x0d99ff)
                        } else if element_active {
                            rgba(0x0d99ff8c)
                        } else {
                            chrome_color(0xe6e6e6, cx)
                        }),
                );
                if selected {
                    canvas = canvas.child(
                        div()
                            .absolute()
                            .left(px(left - 3.))
                            .top(px(top - 3.))
                            .w(px(w + 6.))
                            .h(px(h + 6.))
                            .border_1()
                            .border_color(rgb(0x0d99ff)),
                    );
                }
            }
        }
        if let Some(drag) = self.drag.as_ref().filter(|d| {
            !d.pan
                && !d.marquee
                && d.item.is_none()
                && d.dx.abs() + d.dy.abs() > 2.
        }) {
            let guides = self.drag_guides(drag);
            for (axis, coordinate) in guides.into_iter().enumerate() {
                if let Some(coordinate) = coordinate {
                    canvas = canvas.child(
                        div()
                            .absolute()
                            .left(px(if axis == 0 {
                                (x - LEFT + coordinate * z) as f32
                            } else {
                                0.
                            }))
                            .top(px(if axis == 1 {
                                (y - TOP + coordinate * z) as f32
                            } else {
                                0.
                            }))
                            .w(px(if axis == 0 { 1. } else { width as f32 }))
                            .h(px(if axis == 1 { 1. } else { height as f32 }))
                            .bg(rgb(0xf04a88)),
                    );
                }
            }
        }
        let layer_outline = |rect: Rect| {
            div()
                .absolute()
                .left(px((x - LEFT + rect.x * z) as f32))
                .top(px((y - TOP + rect.y * z) as f32))
                .w(px((rect.width * z) as f32))
                .h(px((rect.height * z) as f32))
                .border_1()
        };
        let accent = if gpui_component::Theme::global(cx).is_dark() {
            rgb(0xfcc34f)
        } else {
            rgb(0xad6300)
        };
        for rect in self.code_highlight_rects(window) {
            canvas = canvas.child(layer_outline(rect).border_color(accent).bg(Hsla::from(accent).alpha(0.15)));
        }
        let hovered = self.hovered_layer.and_then(|(page, element, size)| {
            self.hits
                .iter()
                .find(|h| h.page == page && h.element.id == element && h.size == size)
        });
        if self.play.is_none()
            && self.tool != "transform"
            && let Some(h) = hovered
        {
            canvas = canvas.child(layer_outline(h.rect).border_color(rgba(0x0d99ff8c)));
        }
        let outlines = self.selection();
        let items = self.selection_layer_count()
            + self
                .selected_items
                .iter()
                .filter(|item| matches!(item, CanvasItem::Reference(_) | CanvasItem::Pointer(_)))
                .count();
        if items <= 1 && self.tool != "transform" {
            for h in outlines {
                canvas = canvas.child(layer_outline(h.rect).border_color(rgb(0x0d99ff)));
            }
        }
        if let Some(editor) = self.inline_text_editor(window, cx) {
            canvas = canvas.child(editor);
        }
        if let Some(editor) = self.text_draft_editor(window, cx) {
            canvas = canvas.child(editor);
        }
        if let Some((left, top, width, height)) = self.zoom_rect() {
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .w(px(width as f32))
                    .h(px(height as f32))
                    .bg(rgba(0x0d99ff1a))
                    .border_1()
                    .border_dashed()
                    .border_color(rgb(0x0d99ff)),
            );
        }
        if let Some(d) = self.drag.as_ref().filter(|d| {
            d.marquee
                || matches!(d.item, Some(DragItem::Draw(tool)) if !matches!(tool,"request"|"line"))
        }) {
            let rect = if matches!(d.item, Some(DragItem::Draw("boundary"))) {
                self.boundary_draw_rect(d)
            } else {
                self.drawn(d)
            };
            let (left, top, width, height) = if d.marquee {
                (
                    f64::from(d.start.x) + d.dx.min(0.),
                    f64::from(d.start.y) + d.dy.min(0.),
                    d.dx.abs(),
                    d.dy.abs(),
                )
            } else {
                (
                    x + rect.x * z,
                    y + rect.y * z,
                    rect.width * z,
                    rect.height * z,
                )
            };
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px((left - LEFT) as f32))
                    .top(px((top - TOP) as f32))
                    .w(px(width as f32))
                    .h(px(height as f32))
                    .bg(rgba(0x0d99ff18))
                    .border_1()
                    .border_color(rgb(0x0d99ff)),
            );
        }
        if let Some(d) = self
            .drag
            .as_ref()
            .filter(|d| matches!(d.item, Some(DragItem::Draw("boundary"))))
        {
            let rect = self.drawn(d);
            let kind = match self.boundary_kind {
                "slide" => "Slide",
                "image" => "Image",
                _ => "Page",
            };
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px((x - LEFT + rect.x * z) as f32))
                    .top(px((y - TOP + rect.y * z - BOUNDARY_LABEL_HEIGHT) as f32))
                    .flex()
                    .items_baseline()
                    .gap(px(crate::theme::SPACE_2))
                    .text_color(t.accent_ink)
                    .child(kind)
                    .child(format!(
                        "{} × {}",
                        rect.width.round() as i64,
                        rect.height.round() as i64
                    )),
            );
        }
        if let Some(d) = self
            .drag
            .as_ref()
            .filter(|d| matches!(d.item, Some(DragItem::Draw("line"))))
        {
            let (rect, rotation) = self.drawn_line(d);
            let angle = rotation.to_radians();
            let (cx, cy) = (rect.x + rect.width / 2., rect.y);
            let from = point(
                px((x + (cx - angle.cos() * rect.width / 2.) * z) as f32),
                px((y + (cy - angle.sin() * rect.width / 2.) * z) as f32),
            );
            let to = point(
                px((x + (cx + angle.cos() * rect.width / 2.) * z) as f32),
                px((y + (cy + angle.sin() * rect.width / 2.) * z) as f32),
            );
            canvas = canvas.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let mut path = PathBuilder::stroke(px(2.));
                        path.move_to(from);
                        path.line_to(to);
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(0x0d99ff));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        canvas = canvas.child(self.render_canvas_items(window, cx));
        canvas = canvas.children(self.request_draft_editors(window, cx));
        if self.tool == "transform" {
            canvas = canvas.child(self.render_artwork_handles(cx));
            canvas = canvas.child(self.render_selection_bar(window, cx));
        } else {
            canvas = canvas.child(self.render_selection_chrome(window, cx));
        }
        if let Some(bar) = self.render_inline_edit_bar(window, cx) {
            canvas = canvas.child(bar);
        }
        if self.show_rulers && !self.presenting() {
            canvas = self.render_rulers_and_guides(canvas, canvas_width, canvas_height, cx);
        }
        if let Some(dropper) = &self.eyedropper
            && let Some(pos) = dropper.cursor
        {
            let t = crate::theme::tokens(cx);
            let hex = dropper.hex.as_deref().unwrap_or("—");
            let swatch_color = dropper
                .hex
                .as_deref()
                .and_then(|h| <Hsla as gpui_component::Colorize>::parse_hex(h).ok())
                .unwrap_or_else(|| t.surface_raised.into());
            let lx = (f64::from(pos.x) - LEFT + 16.).max(8.);
            let ly = (f64::from(pos.y) - TOP + 16.).max(8.);
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(lx as f32))
                    .top(px(ly as f32))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .shadow_md()
                    .child(
                        div()
                            .w(px(14.))
                            .h(px(14.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(t.border)
                            .bg(swatch_color),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text)
                            .child(hex.to_owned()),
                    ),
            );
        }
        root = root.child(canvas);
        if let Some(drawer) = self.render_code_drawer(window, cx) {
            root = root.child(drawer);
        }
        if self.preview_open() {
            let t = crate::theme::tokens(cx);
            let preview_rect = self.preview_rect(window);
            let failed = self.preview_failed;
            let loading = !failed && (self.web.is_none() || self.preview_wait.is_some());
            let detached = self.web.as_ref().is_some_and(|web| web.detached());
            let mut content = div().relative().flex_1().min_h(px(0.));
            if loading {
                content = content.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(crate::theme::TEXT_SM))
                        .text_color(t.muted)
                        .child("Loading…"),
                );
            }
            if failed {
                content = content.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(self.button(
                            "retry-preview",
                            "Retry",
                            |s, _, cx| s.refresh_preview(cx),
                            cx,
                        )),
                );
            }
            let status = div()
                .flex_1().min_w(px(0.)).truncate()
                .text_size(px(crate::theme::TEXT_XS))
                .font_weight(crate::theme::WEIGHT_MEDIUM)
                .child(if self.preview_stale() { "Preview · Out of date" } else { "Preview" });
            let mut bar = div()
                .h(px(36.)).flex_none()
                .flex().items_center().gap(px(crate::theme::SPACE_2))
                .px(px(crate::theme::SPACE_4))
                .border_b_1().border_color(t.border_soft).bg(t.surface_header)
                .child(status);
            if self.preview_stale() {
                bar = bar.child(self.button(
                    "refresh-preview",
                    "Refresh",
                    |s, _, cx| s.refresh_preview(cx),
                    cx,
                ).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()));
            }
            bar = bar.child(crate::ui::close_button("close-preview", cx)
                .tooltip(crate::ui::tip("Close preview (Esc)"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, _, cx| s.dismiss_preview(cx))));
            let controls = detached && !loading && !failed;
            let (id, rect) = if controls {
                ("preview-controls", self.floating.rect("preview-controls", Rect {
                    width: 460., height: 36., ..preview_rect
                }, window))
            } else {
                ("preview", preview_rect)
            };
            let bar = self.floating_header(bar, id, rect, cx);
            let frame = self.floating_card(
                id,
                rect,
                !controls,
                div().size_full().flex().flex_col().child(bar).when(!controls, |body| body.child(content)),
                cx,
            );
            root = root.child(frame);
        }
        root = root.child(self.render_header(window, cx));
        if !self.panels_hidden {
            root = root.child(self.render_tool_strip(window, cx));
            if let Some(menu) = self.render_tool_menu(cx) {
                root = root.child(menu);
            }
        }
        if !self.panels_hidden {
            root = root.child(self.render_dock(window, cx));
        } else {
            root = root.child(
                div()
                    .absolute()
                    .left(px(10.))
                    .top(px((TOP + 10.) as f32))
                    .child(
                        crate::ui::button("restore-panels", "Show panels", cx)
                            .shadow(crate::theme::tokens(cx).shadow_2())
                            .tooltip(crate::ui::tip("Show panels")),
                    ),
            );
        }
        if self.minimap_visible(window) {
            root = root.child(self.render_minimap(window, cx));
        }
        if let Some(pill) = self.render_play_pill(window, cx) {
            root = root.child(pill);
        }
        root = root.child(self.render_activity(width, cx));
        let mut root = root.child(self.render_status(cx));
        if let Some(menu) = self.render_context_menu(window, cx) {
            root = root.child(menu);
        }
        root = root.child(self.render_layer_menu(window, cx));
        let root = self.render_overlay(div().size_full().child(root), window, cx);
        let root = if let Some(cursor) = self.artwork_drag_cursor() {
            root.child(gpui::canvas(
                |_, _, _| (),
                move |_, _, window, _| window.set_window_cursor_style(cursor),
            ).absolute().size_0())
        } else {
            root
        };
        let root = root.children(profile.map(|start| {
            let zoom = self.camera[2];
            gpui::canvas(|_, _, _| (), move |_, _, _, _| {
                static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
                let now = Instant::now();
                eprintln!("desegnos-pan-paint {:.3} {:.3} {:.3}", zoom,
                    now.duration_since(*EPOCH.get_or_init(|| now)).as_secs_f64() * 1000.,
                    now.duration_since(start).as_secs_f64() * 1000.);
            }).absolute().size_0()
        }));
        root.into_any_element()
    }
}

fn color(value: &str) -> Hsla {
    desegnos_core::Rgba::parse(value)
        .map(|c| {
            rgba(
                (u32::from(c.r) << 24)
                    | (u32::from(c.g) << 16)
                    | (u32::from(c.b) << 8)
                    | (c.a * 255.).round() as u32,
            )
        })
        .unwrap_or(rgb(0x222222))
        .into()
}

fn new_text_size(output: OutputType) -> f64 {
    match output {
        OutputType::Webpage => 20.,
        OutputType::Slide => 48.,
        OutputType::Image => 40.,
    }
}

mod actions;
mod activity;
mod ai_models;
mod ai_panels;
mod assets;
mod boundary_layout;
mod browser;
mod canvas_edit;
mod canvas_items;
mod canvas_pane;
mod canvas_worker;
mod canvas_overlay;
mod canvas_tiles;
mod chrome;
mod clipboard;
pub(super) mod code_drawer;
mod code_targets;
mod dock;
mod files;
mod gestures;
mod grid;
mod identity_review;
mod imports;
mod inline_text;
mod insert;
mod layers;
mod number_expression;
mod palette;
mod floating;
mod panel_text;
mod panels;
mod paste;
mod play;
mod pointer_panel;
mod project_panels;
mod properties;
mod property_behaviour;
mod property_code;
mod property_colour;
mod property_fields;
mod property_font;
mod request_geometry;
mod request_markers;
mod requests;
mod responsive;
mod rules;
mod selection_edit;
mod selection_items;
mod start;
mod state;
mod style_guide;
mod styles;
mod transform;
mod artwork_transform;
mod usage;
mod view;

fn chrome_color(light: u32, cx: &App) -> Rgba {
    let t = crate::theme::tokens(cx);
    match light {
        0xffffff => t.surface,
        0xf5f5f5 => t.background,
        0xf0f0f0 => t.surface_muted,
        0xe6e6e6 | 0xe0e0e0 | 0xe9e9e9 => t.surface_sunken,
        0xd4d4d4 => t.border,
        0xd9d9d9 => t.border_soft,
        0xdbeefe => t.selected,
        0x999999 | 0xb3b3b3 => t.faint,
        0x666666 => t.muted,
        0x1e1e1e | 0x222222 => t.text,
        0x9a2424 => t.danger,
        0xffeeee => t.danger_tint,
        0x7a2fd6 => t.annotation,
        _ => rgb(light),
    }
}


#[cfg(test)]
mod preview_tests {
    use super::{
        AppView, Command, ElementKind, ElementPatch, Project, Rect, empty_element,
        geometry_command_page, page_local_preview,
    };
    use desegnos_core::{
        Appearance, CanvasTemplate, LinkedDefinition, ReferenceItem, ReferenceKind,
    };
    use std::{collections::BTreeMap, sync::Arc};
    use uuid::Uuid;

    #[test]
    fn picture_widths_use_independent_artwork_and_the_linked_master_not_instance_data() {
        let mut project = Project::untitled(
            "Picture widths".into(), desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::Website,
        ).unwrap();
        let picture = Uuid::new_v4();
        let stale = Uuid::new_v4();
        let another = Uuid::new_v4();
        let definition = Uuid::new_v4();
        let picture_element = |id, width| {
            let mut element = empty_element(ElementKind::Image, Rect {
                x: 0., y: 0., width, height: 200.,
            });
            element.image = Some(id);
            element
        };
        project.linked.insert(definition, desegnos_core::LinkedDefinition {
            id: definition,
            name: "Linked picture".into(),
            master: picture_element(picture, 860.),
        });
        let mut instance = picture_element(stale, 920.);
        instance.link = Some(definition);
        project.pages[0].sizes[0].elements.push(instance);
        project.pages[0].sizes[1].elements.push(picture_element(picture, 245.));
        project.pages[0].sizes[2].elements.push(picture_element(another, 320.));
        assert_eq!(
            AppView::canvas_picture_widths(&project),
            BTreeMap::from([(picture, 860.), (another, 320.)]),
        );
    }

    fn two_page_project() -> (Project, Vec<Uuid>) {
        let mut project =
            Project::untitled("Test".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let mut second = project.pages[0].clone();
        second.id = Uuid::new_v4();
        second.name = "Second".into();
        second.path = "/second".into();
        for size in &mut second.sizes {
            size.id = Uuid::new_v4();
        }
        project.pages.push(second);
        let page_ids = project.pages.iter().map(|page| page.id).collect::<Vec<_>>();
        for page_id in &page_ids {
            let size_id = project.page(*page_id).unwrap().base_size_id();
            project = project
                .apply(
                    project.revision,
                    Command::InsertElements {
                        page_id: *page_id,
                        parent_id: None,
                        index: 0,
                        elements: vec![empty_element(
                            ElementKind::Box,
                            Rect {
                                x: 10.,
                                y: 20.,
                                width: 33.,
                                height: 42.,
                            },
                        )],
                        picture_data_uri: None,
                        size_id: Some(size_id),
                    },
                )
                .unwrap();
        }
        (project, page_ids)
    }

    fn move_first_box(project: &Project, page_id: Uuid) -> Command {
        let element = &project.page(page_id).unwrap().base_size().elements[0];
        Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id: element.id,
                rect: Some(Rect { x: 90., ..element.rect }),
                ..ElementPatch::default()
            }],
        }
    }

    #[test]
    fn one_page_geometry_scope_is_eligible() {
        let (project, pages) = two_page_project();
        let first = move_first_box(&project, pages[0]);
        assert_eq!(
            geometry_command_page(std::slice::from_ref(&first)),
            Some(pages[0])
        );
        let preview = project.apply(project.revision, first.clone()).unwrap();
        assert!(page_local_preview(&project, &preview, pages[0], false));
        let mut also_changed = preview.clone();
        also_changed.pages[1].sizes[0].elements[0].rect.y += 1.;
        assert!(!page_local_preview(&project, &also_changed, pages[0], false));

        assert_eq!(geometry_command_page(&[first.clone(), first]), Some(pages[0]));

        let other = move_first_box(&project, pages[1]);
        assert_eq!(
            geometry_command_page(&[
                move_first_box(&project, pages[0]),
                other,
            ]),
            None
        );
        assert_eq!(
            geometry_command_page(&[Command::RenameProject {
                name: "Renamed".into()
            }]),
            None
        );
    }

    #[test]
    fn dependent_and_project_wide_inputs_keep_the_full_preview() {
        let (mut project, pages) = two_page_project();
        let mut embed = empty_element(
            ElementKind::Embed,
            Rect {
                x: 0.,
                y: 0.,
                width: 200.,
                height: 100.,
            },
        );
        embed.url = Some(project.page(pages[0]).unwrap().path.clone());
        project.pages[1].sizes[0].elements.push(embed);
        let command = move_first_box(&project, pages[0]);
        let preview = project.apply(project.revision, command).unwrap();
        assert!(!page_local_preview(&project, &preview, pages[0], false));
        assert!(super::page_canvas_has_dependants(
            &preview,
            preview.page(pages[0]).unwrap()
        ));

        let (mut linked, pages) = two_page_project();
        let id = Uuid::new_v4();
        linked.linked.insert(
            id,
            LinkedDefinition {
                id,
                name: "Shared".into(),
                master: empty_element(
                    ElementKind::Box,
                    Rect {
                        x: 0.,
                        y: 0.,
                        width: 20.,
                        height: 20.,
                    },
                ),
            },
        );
        let command = move_first_box(&linked, pages[0]);
        let preview = linked.apply(linked.revision, command).unwrap();
        assert!(!page_local_preview(&linked, &preview, pages[0], false));

        let (mut pictured_elsewhere, pages) = two_page_project();
        pictured_elsewhere
            .pictures
            .insert(Uuid::new_v4(), Arc::from("data:image/png;base64,AA=="));
        let command = move_first_box(&pictured_elsewhere, pages[0]);
        let preview = pictured_elsewhere
            .apply(pictured_elsewhere.revision, command)
            .unwrap();
        assert!(page_local_preview(
            &pictured_elsewhere,
            &preview,
            pages[0],
            false
        ));

        let (mut pictured_here, pages) = two_page_project();
        let picture = Uuid::new_v4();
        pictured_here
            .pictures
            .insert(picture, Arc::from("data:image/png;base64,AA=="));
        let mut image = empty_element(
            ElementKind::Image,
            Rect {
                x: 0.,
                y: 0.,
                width: 40.,
                height: 40.,
            },
        );
        image.image = Some(picture);
        pictured_here.pages[0].sizes[0].elements.push(image);
        let command = move_first_box(&pictured_here, pages[0]);
        let preview = pictured_here
            .apply(pictured_here.revision, command)
            .unwrap();
        assert!(!page_local_preview(
            &pictured_here,
            &preview,
            pages[0],
            false
        ));
        assert!(super::page_uses_scaled_pictures(
            &preview,
            preview.page(pages[0]).unwrap()
        ));
        assert!(!super::page_uses_scaled_pictures(
            &preview,
            preview.page(pages[1]).unwrap()
        ));

        let (mut embedded_picture, pages) = two_page_project();
        let picture = Uuid::new_v4();
        embedded_picture
            .pictures
            .insert(picture, Arc::from("data:image/png;base64,AA=="));
        let mut image = empty_element(
            ElementKind::Image,
            Rect {
                x: 0.,
                y: 0.,
                width: 40.,
                height: 40.,
            },
        );
        image.image = Some(picture);
        embedded_picture.pages[1].sizes[0].elements.push(image);
        let mut embed = empty_element(
            ElementKind::Embed,
            Rect {
                x: 0.,
                y: 0.,
                width: 200.,
                height: 100.,
            },
        );
        embed.url = Some(embedded_picture.page(pages[1]).unwrap().path.clone());
        embedded_picture.pages[0].sizes[0].elements.push(embed);
        let command = move_first_box(&embedded_picture, pages[0]);
        let preview = embedded_picture
            .apply(embedded_picture.revision, command)
            .unwrap();
        assert!(!page_local_preview(
            &embedded_picture,
            &preview,
            pages[0],
            false
        ));
        assert!(super::page_uses_scaled_pictures(
            &preview,
            preview.page(pages[0]).unwrap()
        ));

        let (mut referenced, pages) = two_page_project();
        referenced.reference.push(ReferenceItem {
            id: Uuid::new_v4(),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
            kind: ReferenceKind::Note {
                text: "note".into(),
            },
        });
        let command = move_first_box(&referenced, pages[0]);
        let preview = referenced.apply(referenced.revision, command).unwrap();
        assert!(!page_local_preview(&referenced, &preview, pages[0], false));

        let (plain, pages) = two_page_project();
        let command = move_first_box(&plain, pages[0]);
        let preview = plain.apply(plain.revision, command).unwrap();
        assert!(!page_local_preview(&plain, &preview, pages[0], true));
    }

    #[test]
    fn failed_preview_application_leaves_the_source_untouched() {
        let (project, pages) = two_page_project();
        let revision = project.revision;
        let missing = Command::UpdateElements {
            page_id: pages[0],
            patches: vec![ElementPatch {
                id: Uuid::new_v4(),
                rect: Some(Rect {
                    x: 1.,
                    y: 1.,
                    width: 1.,
                    height: 1.,
                }),
                ..ElementPatch::default()
            }],
        };
        assert!(AppView::preview_project(&project, vec![missing]).is_none());
        assert_eq!(project.revision, revision);
        assert_eq!(project.pages[0].sizes[0].elements[0].rect.x, 10.);
    }

    #[test]
    fn failed_snapshot_discards_only_new_hits() {
        let (project, _) = two_page_project();
        let page = &project.pages[0];
        let mut extra = page.clone();
        let mut invalid_size = extra.sizes[0].clone();
        invalid_size.id = Uuid::new_v4();
        extra.sizes.push(invalid_size);
        let (mut surfaces, mut hits) = (Vec::new(), Vec::new());
        let previous = BTreeMap::new();
        AppView::build_page_surfaces(&project, page, &previous, 1, (&mut surfaces, &mut hits), |_| {});
        let expected = hits.len();
        let expected_surfaces = surfaces.len();
        assert!(expected > 0);
        AppView::build_page_surfaces(&project, &extra, &previous, 1, (&mut surfaces, &mut hits), |_| {});
        assert_eq!(surfaces.len(), 2 * expected_surfaces);
        assert_eq!(hits.len(), 2 * expected);
        assert!(hits[..expected].iter().zip(&hits[expected..]).all(|(a, b)|
            a.element.id == b.element.id && a.size == b.size && a.rect == b.rect
                && a.painted == b.painted && a.editable == b.editable
        ));
    }

    #[test]
    fn nested_hits_share_full_resolved_subtrees_and_reset_copies() {
        let (mut project, _) = two_page_project();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let group = empty_element(
            ElementKind::Group,
            Rect {
                x: 2.,
                y: 3.,
                width: 80.,
                height: 60.,
            },
        );
        let group_id = group.id;
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 1,
                    elements: vec![group],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let child = empty_element(
            ElementKind::Box,
            Rect {
                x: 4.,
                y: 5.,
                width: 30.,
                height: 20.,
            },
        );
        let child_id = child.id;
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: Some(group_id),
                    index: 0,
                    elements: vec![child],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let grandchild = empty_element(
            ElementKind::Text,
            Rect {
                x: 6.,
                y: 7.,
                width: 10.,
                height: 8.,
            },
        );
        let grandchild_id = grandchild.id;
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: Some(child_id),
                    index: 0,
                    elements: vec![grandchild],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let page = project.page(page_id).unwrap();
        let (mut surfaces, mut hits) = (Vec::new(), Vec::new());
        AppView::build_page_surfaces(
            &project,
            page,
            &BTreeMap::new(),
            1,
            (&mut surfaces, &mut hits),
            |_| {},
        );
        let child_hit = hits
            .iter()
            .find(|hit| hit.element.id == child_id)
            .unwrap();
        assert_eq!(child_hit.parent, Some(group_id));
        assert_eq!(child_hit.index, 0);
        assert_eq!(child_hit.element.children.len(), 1);
        assert_eq!(child_hit.element.children[0].id, grandchild_id);
        let cloned = child_hit.element.clone();
        assert_eq!(cloned.id, child_id);
        assert_eq!(cloned.children.len(), 1);
        assert_eq!(cloned.children[0].id, grandchild_id);
        let mut copy = child_hit.clone();
        let mut cloned = (*copy.element).clone();
        super::transform::renew_copy(&mut cloned);
        copy.element = super::ElementHandle::owned(cloned);
        assert_ne!(copy.element.id, child_id);
        assert_eq!(copy.element.children.len(), 1);
        assert_ne!(copy.element.children[0].id, grandchild_id);
        assert_eq!(child_hit.element.id, child_id);
        assert_eq!(child_hit.element.children[0].id, grandchild_id);
        let group_hit = hits
            .iter()
            .find(|hit| hit.element.id == group_id)
            .unwrap();
        assert_eq!(group_hit.element.children.len(), 1);
        assert_eq!(group_hit.element.children[0].id, child_id);
        assert_eq!(group_hit.element.children[0].children[0].id, grandchild_id);
        let expected_hits = hits.len();
        let expected_surfaces = surfaces.len();
        let mut extra = page.clone();
        let mut invalid_size = extra.sizes[0].clone();
        invalid_size.id = Uuid::new_v4();
        extra.sizes.push(invalid_size);
        AppView::build_page_surfaces(
            &project,
            &extra,
            &BTreeMap::new(),
            2,
            (&mut surfaces, &mut hits),
            |_| {},
        );
        assert_eq!(surfaces.len(), 2 * expected_surfaces);
        assert_eq!(hits.len(), 2 * expected_hits);
        let reset_child = hits[expected_hits..]
            .iter()
            .find(|hit| hit.element.id == child_id)
            .unwrap();
        assert_eq!(reset_child.element.children[0].id, grandchild_id);
        assert_eq!(reset_child.parent, Some(group_id));
    }

    #[test]
    fn one_page_rebuild_matches_full_surfaces_and_hits() {
        let (project, pages) = two_page_project();
        let (mut surfaces, mut hits) = (Vec::new(), Vec::new());
        let empty = BTreeMap::new();
        for page in &project.pages {
            AppView::build_page_surfaces(
                &project,
                page,
                &empty,
                1,
                (&mut surfaces, &mut hits),
                |_| {},
            );
        }
        let other = surfaces
            .iter()
            .find(|surface| surface.page == pages[1])
            .unwrap()
            .clone();
        let old_hit = hits
            .iter()
            .find(|hit| hit.page == pages[0])
            .unwrap()
            .clone();

        let command = move_first_box(&project, pages[0]);
        let preview = project.apply(project.revision, command).unwrap();
        let (surface_range, new_surfaces, hit_range, new_hits) =
            AppView::rebuild_page(&preview, pages[0], &surfaces, &hits, 2).unwrap();

        let previous = surfaces
            .iter()
            .map(|surface| ((surface.page, surface.size), surface.clone()))
            .collect::<BTreeMap<_, _>>();
        let (mut full_surfaces, mut full_hits) = (Vec::new(), Vec::new());
        for page in &preview.pages {
            AppView::build_page_surfaces(
                &preview,
                page,
                &previous,
                2,
                (&mut full_surfaces, &mut full_hits),
                |_| {},
            );
        }

        surfaces.splice(surface_range, new_surfaces);
        hits.splice(hit_range, new_hits);
        assert_eq!(surfaces.len(), full_surfaces.len());
        for (a, b) in surfaces.iter().zip(&full_surfaces) {
            assert_eq!(
                (
                    a.page,
                    a.size,
                    a.rect,
                    a.svg.as_ref(),
                    a.generation
                ),
                (
                    b.page,
                    b.size,
                    b.rect,
                    b.svg.as_ref(),
                    b.generation
                )
            );
        }
        assert_eq!(hits.len(), full_hits.len());
        for (a, b) in hits.iter().zip(&full_hits) {
            assert_eq!(
                (
                    a.page,
                    a.size,
                    a.rect,
                    &a.element,
                    a.parent,
                    a.index,
                    a.painted,
                    a.editable
                ),
                (
                    b.page,
                    b.size,
                    b.rect,
                    &b.element,
                    b.parent,
                    b.index,
                    b.painted,
                    b.editable
                )
            );
        }

        let kept = surfaces
            .iter()
            .find(|surface| surface.page == pages[1])
            .unwrap();
        assert!(Arc::ptr_eq(&other.svg, &kept.svg));
        assert_eq!(other.generation, kept.generation);
        let moved = hits
            .iter()
            .find(|hit| hit.page == pages[0] && hit.element.id == old_hit.element.id)
            .unwrap();
        assert_eq!(moved.rect.x, old_hit.rect.x + 80.);
    }
}
