use crate::{
    backend::{Backend, Reply, ReplyValue},
    widgets::FieldMode,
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
    Mcp,
}

impl SettingsSection {
    const ALL: [Self; 5] = [Self::General, Self::Appearance, Self::Ai, Self::WebSearch, Self::Mcp];

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Ai => "AI",
            Self::WebSearch => "Web Search",
            Self::Mcp => "MCP",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Ai => "ai",
            Self::WebSearch => "web-search",
            Self::Mcp => "mcp",
        }
    }
}

const LEFT: f64 = 0.;
const RIGHT: f64 = 264.;
const EMPTY_CAMERA_X: f64 = crate::theme::SPACE_4 as f64 + 44. + crate::theme::SPACE_3 as f64;
const TOP: f64 = crate::theme::APP_BAR_HEIGHT as f64;
const BOUNDARY_LABEL_HEIGHT: f64 = 22.;
const FIRST_PAGE_ACTION_WIDTH: f32 = 104.;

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
    visual: Option<Box<desegnos_core::ArtworkTransform>>,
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
fn page_canvas_has_dependants(project: &Project, page: &desegnos_core::Page) -> bool {
    fn embeds(elements: &[Element], path: &str) -> bool {
        elements.iter().any(|e| {
            (e.kind == desegnos_core::ElementKind::Embed && e.url.as_deref() == Some(path))
                || embeds(&e.children, path)
        })
    }
    project.pages.iter().any(|other| {
        other.id != page.id && other.sizes.iter().any(|layout| {
            embeds(&layout.elements(), &page.path)
                || layout.code().is_some_and(|code| {
                    code.layer_index().map_or(true, |index| index.embeds_page(page))
                })
        })
    })
        || project.linked.values().any(|definition| embeds(std::slice::from_ref(&definition.master), &page.path))
        || project.reference.iter().any(|item| {
            matches!(&item.kind, desegnos_core::ReferenceKind::Element { element, .. }
                if embeds(std::slice::from_ref(element.as_ref()), &page.path))
        })
}

#[cfg(test)]
fn page_uses_scaled_pictures(project: &Project, page: &desegnos_core::Page) -> bool {
    fn walk(elements: &[Element], project: &Project, visited: &mut BTreeSet<Uuid>) -> bool {
        elements.iter().any(|element| {
            element
                .image
                .is_some_and(|picture| project.has_picture(picture))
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
    if source.imported_identity != preview.imported_identity
        || !source.linked.is_empty()
        || !preview.linked.is_empty()
        || !source.reference.is_empty()
        || !preview.reference.is_empty()
    {
        return false;
    }
    source.styles == preview.styles
}
#[derive(Clone)]
enum DragItem {
    Boundary(Uuid, desegnos_core::PageSize),
    Reference(desegnos_core::ReferenceItem),
    Draw(&'static str),
    DeepLayoutPick(Box<canvas_pane::DeepLayoutPick>),
    StackReorder(Box<property_stack::StackReorder>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CanvasItem {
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
struct RootDragCopyRehome {
    plan: desegnos_core::DocumentDragCopyPlan,
    origins: Vec<(Uuid, scene_quad::SceneQuad)>,
    origin_shifts: Vec<(Uuid, (f64, f64))>,
    layout_origin: (f64, f64),
}

enum DocumentDragCopy {
    Pending { revision: u64 },
    Prepared {
        plan: desegnos_core::DocumentDragCopyPlan,
        origins: Vec<(Uuid, scene_quad::SceneQuad)>,
        direct_shifts: Option<(Vec<(Uuid, (f64, f64))>, (f64, f64))>,
        lazy_root_rehome: std::cell::OnceCell<Option<RootDragCopyRehome>>,
    },
    Unsupported(String),
}

struct Drag {
    modifiers: Modifiers,
    item: Option<DragItem>,
    points: Vec<desegnos_core::RequestPoint>,
    start: Point<Pixels>,
    camera: [f64; 3],
    origins: Vec<Hit>,
    document_quads: BTreeMap<(Uuid, Uuid, Uuid), scene_quad::SceneQuad>,
    spacing_rects: Vec<Rect>,
    document_hidden_bases: BTreeMap<(Uuid, Uuid, Uuid), [f64; 4]>,
    document_group_drop_bounds: BTreeMap<(Uuid, Uuid, Uuid), Rect>,
    copies: Vec<Hit>,
    document_copy: Option<Box<DocumentDragCopy>>,
    references: Vec<desegnos_core::ReferenceItem>,
    toggle: Option<(Uuid, Uuid, Uuid)>,
    toggle_item: Option<CanvasItem>,
    click_select: Option<(Uuid, Uuid, Uuid)>,
    resize: Option<(i8, i8)>,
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
#[derive(Clone, Copy)]
struct JobTiming {
    project: Uuid,
    started: Instant,
}

struct Pending {
    command: String,
    args: Value,
    project: Option<Uuid>,
    workspace_scope: Option<state::WorkspaceReplyScope>,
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
    DiscardCodeDrafts {
        project: Uuid,
        session: Value,
        command: String,
        args: Value,
    },
    Confirm {
        title: String,
        command: String,
        args: Value,
    },
}

type EyedropperCommit = Rc<dyn Fn(&mut AppView, Option<String>, &mut Context<AppView>)>;

pub(super) struct GuideEdit {
    token: Uuid,
    guides: Vec<desegnos_core::RulerGuide>,
}

pub(super) struct EyedropperState {
    pub(super) key: String,
    pub(super) kind: &'static str,
    pub(super) commit: EyedropperCommit,
    pub(super) cursor: Option<Point<Pixels>>,
}

#[derive(Clone, Copy)]
enum DetailMotion {
    Zoom(Instant),
    Pan(Instant),
}

impl DetailMotion {
    const QUIET: Duration = Duration::from_millis(45);
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TabWorkspaceState {
    pub show_rulers: bool,
    pub show_guides: bool,
    pub canvas_paused: bool,
    pub camera: [f64; 3],
    pub needs_fit: bool,
    pub selected: Option<(Uuid, Uuid, Uuid)>,
    pub additional: BTreeSet<(Uuid, Uuid, Uuid)>,
    pub selected_items: BTreeSet<CanvasItem>,
    pub boundary: Option<(Uuid, Uuid)>,
    pub reference: Option<Uuid>,
    pub pointer: Option<Uuid>,
    pub collapsed_layers: BTreeSet<Uuid>,
}

impl Default for TabWorkspaceState {
    fn default() -> Self {
        Self {
            show_rulers: true,
            show_guides: true,
            canvas_paused: false,
            camera: [EMPTY_CAMERA_X, TOP, 1.],
            needs_fit: true,
            selected: None,
            additional: BTreeSet::new(),
            selected_items: BTreeSet::new(),
            boundary: None,
            reference: None,
            pointer: None,
            collapsed_layers: BTreeSet::new(),
        }
    }
}

pub struct AppView {
    session: Session,
    display_project: Option<Project>,
    preview_generation: u64,
    web_preview_css: Option<((Uuid, Uuid), String)>,
    web_tint_preview: Vec<((Uuid, Uuid), canvas_overlay::TintPreview)>,
    hits: Vec<Hit>,
    hit_index: std::collections::HashMap<(Uuid, Uuid, Uuid), usize>,
    hovered_layer: Option<(Uuid, Uuid, Uuid)>,
    canvas_bounds: Cell<(f64, f64, f64, f64)>,
    custom_cursor_painted: Rc<Cell<bool>>,
    selection_bar_bounds: Cell<Option<(f64, f64, f64, f64)>>,
    layer_field_bounds: Cell<Option<(f64, f64, f64, f64)>>,
    transform_bar_hidden_for: Option<BTreeSet<(Uuid, Uuid, Uuid)>>,
    canvas_evicted: bool,
    detail_motion: Option<DetailMotion>,
    drag_preview_queued: bool,
    drag_preview_page: Option<Uuid>,
    last_window_size: Option<(f64, f64)>,
    code: code_drawer::State,
    released_geometry_preview: Option<Uuid>,
    released_selection: Option<canvas_edit::ReleasedSelection>,
    reference_preview_position: Option<Point<Pixels>>,
    camera: [f64; 3],
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: BTreeSet<(Uuid, Uuid, Uuid)>,
    selected_items: BTreeSet<CanvasItem>,
    collapsed_layers: BTreeSet<Uuid>,
    layers_scroll: ScrollHandle,
    properties_scroll: ScrollHandle,
    asset_scroll: ScrollHandle,
    font_picker_scroll: ScrollHandle,
    project_tabs_scroll: ScrollHandle,
    last_scrolled_project_tab: std::cell::RefCell<Option<(String, usize, i32, i32)>>,
    narrow_dock_expanded: bool,
    layer_search: layers::LayerSearch,
    layers_reveal: Option<LayerReveal>,
    layers_reveal_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    layers_selection: Option<LayerReveal>,
    active_layer_drag: Option<layers::LayerDrag>,
    layers_cursor: Option<Uuid>,
    layers_focus: FocusHandle,
    tool: &'static str,
    boundary_kind: &'static str,
    tool_strip_scroll: ScrollHandle,
    focus_text: bool,
    focus_name: bool,
    request_shape: &'static str,
    polygon_points: Vec<desegnos_core::RequestPoint>,
    polygon_redo: Vec<desegnos_core::RequestPoint>,
    history_trigger_focus: Option<FocusHandle>,
    history_trigger_local: bool,
    nudge_interrupted: bool,
    history_reveal: Option<Rect>,
    vector_edit: Option<vector_draw::VectorEditMode>,
    request_cursor: Option<desegnos_core::RequestPoint>,
    request_variations: u8,
    variation_previews: BTreeMap<String, Option<Arc<Image>>>,
    paint_format: bool,
    eyedropper: Option<EyedropperState>,
    colour_hover_preview: bool,
    pending_extracted_styles: Option<desegnos_core::ExtractedStyles>,
    guide_edit: Option<GuideEdit>,
    guide_hover: Option<bool>,
    show_rulers: bool,
    show_guides: bool,
    tab_workspaces: BTreeMap<Uuid, TabWorkspaceState>,
    play: Option<play::Play>,
    hold_pan: bool,
    hold_zoom: bool,
    panels_hidden: bool,
    dock_layout: dock::Layout,
    minimap_preference: &'static str,
    minimap_geometry: RefCell<Option<MinimapGeometry>>,
    boundary: Option<(Uuid, Uuid)>,
    selected_boundary: Option<(Uuid, Uuid)>,
    additional_boundaries: BTreeSet<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
    pointer_start: Option<desegnos_core::PointerSource>,
    input_router: input_router::InputRouter,
    image_crop: Option<input_router::ImageCropSession>,
    artwork_mode: artwork_transform::Mode,
    artwork_hover: Option<artwork_transform::Pointer>,
    focus: FocusHandle,
    first_page_focus: FocusHandle,
    behaviour_menu_focus: FocusHandle,
    start_focus: BTreeMap<String, FocusHandle>,
    cef_canvas: canvas_pane::CefCanvas,
    canvas_paused: bool,
    import_worker: Option<(Uuid, canvas_worker::Worker)>,
    import_html: Option<(String, String)>,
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
    fields: property_fields::FormFields,
    position_anchor: properties::PositionAnchor,
    position_anchor_focus: FocusHandle,
    native_queue: VecDeque<(String, Value, Option<Uuid>)>,
    native_busy: bool,
    last_poll: Instant,
    last_autosave: Instant,
    job_started: BTreeMap<Uuid, JobTiming>,
    preview_url: Option<String>,
    preview_wait: Option<Instant>,
    preview_failed: bool,
    preview_page: Option<Uuid>,
    preview_revision: Option<u64>,
    preview_cef: Option<preview_cef::PreviewCef>,
    preview_retiring: Vec<std::thread::JoinHandle<()>>,
    import_images: BTreeMap<String, Arc<Image>>,
    asset_thumbnails: BTreeMap<Uuid, Option<Arc<Image>>>,
    reference_images: BTreeMap<Uuid, (desegnos_core::PictureData, Option<Arc<Image>>)>,
    asset_loading: usize,
    inline_text: Option<(Uuid, Uuid, Uuid)>,
    inline_rich_expected: Option<String>,
    inline_deferred_native: Option<(String,Value,Uuid)>,
    inline_deferred_mode: Option<(&'static str, Uuid)>,
    deferred_mode_after_edit: Option<(&'static str, Uuid)>,
    inline_format: Option<inline_text::InlineFormat>,
    inline_format_panel: Option<inline_text::InlineFormatPanel>,
    text_draft: Option<TextDraft>,
    request_draft: Option<RequestDraft>,
    request_draft_attachments: BTreeMap<String, Vec<requests::DraftComposerAttachment>>,
    open_request_composer_bounds: Rc<RefCell<Vec<(String, Bounds<Pixels>)>>>,
    inline_chat_scroll: (gpui::ScrollHandle, Option<(Uuid, usize)>),
    suspended_requests: BTreeMap<requests::RequestDraftOwner, requests::SuspendedRequest>,
    saved_request_drafts: BTreeMap<Uuid, BTreeMap<requests::ElementDraftKey, requests::ElementRequestDraft>>,
    request_drafts_loaded: BTreeSet<Uuid>,
    width_preview: Option<(Uuid, Uuid, u32)>,
    allow_close: bool,
    usage: usage::Usage,
    usage_flushed: Instant,
    context_handles: [FocusHandle; 11],
    context_search: (String, Option<Instant>),
    paste_default: Option<paste::PasteMode>,
    paste_count: usize,
    fill_picker: Option<Entity<gpui_component::color_picker::ColorPickerState>>,
    layer_field: Option<(Uuid, Uuid, Uuid)>,
    layer_menu_focus: FocusHandle,
    layer_menu_return: Option<FocusHandle>,
    layer_handles: [FocusHandle; 8],
    reference_handles: [FocusHandle; 4],
    brief_handles: [FocusHandle; 4],
    grid_image: Rc<RefCell<Option<grid::GridImage>>>,
    slider_preview_queued: bool,
}
fn default_export_path() -> Option<String> {
    dirs::document_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
        .map(|documents| documents.join("Desegnos").to_string_lossy().into_owned())
}

impl AppView {
    fn home_session() -> Session {
        Session::new(Project::blank("Untitled".into(), Appearance::Light).unwrap()).unwrap()
    }

    pub fn new(backend: Backend, applied_interface_size: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = Self {
            session: Self::home_session(),
            display_project: None,
            preview_generation: 0,
            web_preview_css: None,
            web_tint_preview: vec![],
            hits: vec![],
            hit_index: std::collections::HashMap::new(),
            hovered_layer: None,
            canvas_bounds: Cell::default(),
            custom_cursor_painted: Rc::new(Cell::new(false)),
            selection_bar_bounds: Cell::new(None),
            layer_field_bounds: Cell::new(None),
            transform_bar_hidden_for: None,
            canvas_evicted: true,
            detail_motion: None,
            drag_preview_queued: false,
            drag_preview_page: None,
            last_window_size: None,
            code: Default::default(),
            released_geometry_preview: None,
            released_selection: None,
            reference_preview_position: None,
            camera: [EMPTY_CAMERA_X, TOP, 1.],
            selected: None,
            additional: BTreeSet::new(),
            selected_items: BTreeSet::new(),
            collapsed_layers: BTreeSet::new(),
            layers_scroll: ScrollHandle::default(),
            properties_scroll: ScrollHandle::default(),
            asset_scroll: ScrollHandle::default(),
            font_picker_scroll: ScrollHandle::default(),
            project_tabs_scroll: ScrollHandle::default(),
            last_scrolled_project_tab: std::cell::RefCell::new(None),
            narrow_dock_expanded: false,
            layer_search: layers::LayerSearch::default(),
            layers_reveal: None,
            layers_reveal_bounds: Rc::default(),
            layers_selection: None,
            active_layer_drag: None,
            layers_cursor: None,
            layers_focus: cx.focus_handle(),
            tool: "select",
            boundary_kind: "page",
            tool_strip_scroll: ScrollHandle::default(),
            focus_text: false,
            focus_name: false,
            request_shape: "pick",
            polygon_points: vec![],
            polygon_redo: vec![],
            history_trigger_focus: None,
            history_trigger_local: false,
            nudge_interrupted: true,
            history_reveal: None,
            vector_edit: None,
            request_cursor: None,
            request_variations: 1,
            variation_previews: BTreeMap::new(),
            paint_format: false,
            eyedropper: None,
            colour_hover_preview: false,
            pending_extracted_styles: None,
            guide_edit: None,
            guide_hover: None,
            show_rulers: true,
            show_guides: true,
            tab_workspaces: BTreeMap::new(),
            play: None,
            hold_pan: false,
            hold_zoom: false,
            panels_hidden: false,
            dock_layout: dock::Layout::default(),
            minimap_preference: "auto",
            minimap_geometry: RefCell::new(None),
            boundary: None,
            selected_boundary: None,
            additional_boundaries: BTreeSet::new(),
            reference: None,
            pointer: None,
            pointer_start: None,
            input_router: input_router::InputRouter::default(),
            image_crop: None,
            artwork_mode: Default::default(),
            artwork_hover: None,
            focus: cx.focus_handle(),
            first_page_focus: cx.focus_handle().tab_stop(true),
            behaviour_menu_focus: cx.focus_handle(),
            start_focus: BTreeMap::new(),
            cef_canvas: Default::default(),
            canvas_paused: false,
            import_worker: None,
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
            menu_focus: cx.focus_handle().tab_stop(true),
            modal: None,
            save_conflict: None,
            grid_draft: None,
            fields: property_fields::FormFields::default(),
            position_anchor: Default::default(),
            position_anchor_focus: cx.focus_handle().tab_stop(true),
            native_queue: VecDeque::new(),
            native_busy: false,
            last_poll: Instant::now(),
            last_autosave: Instant::now(),
            job_started: BTreeMap::new(),
            preview_url: None,
            preview_wait: None,
            preview_failed: false,
            preview_page: None,
            preview_revision: None,
            preview_cef: None,
            preview_retiring: Vec::new(),
            import_images: BTreeMap::new(),
            asset_thumbnails: BTreeMap::new(),
            reference_images: BTreeMap::new(),
            asset_loading: 0,
            inline_text: None,
            inline_rich_expected: None,
            inline_deferred_native: None,
            inline_deferred_mode: None,
            deferred_mode_after_edit: None,
            inline_format: None,
            inline_format_panel: None,
            text_draft: None,
            request_draft: None,
            request_draft_attachments: BTreeMap::new(),
            open_request_composer_bounds: Rc::default(),
            inline_chat_scroll: Default::default(),
            suspended_requests: BTreeMap::new(),
            saved_request_drafts: BTreeMap::new(),
            request_drafts_loaded: BTreeSet::new(),
            width_preview: None,
            allow_close: false,
            usage: usage::Usage::default(),
            usage_flushed: Instant::now(),
            context_handles: std::array::from_fn(|_| cx.focus_handle()),
            context_search: (String::new(), None),
            paste_default: None,
            paste_count: 0,
            fill_picker: None,
            layer_field: None,
            layer_menu_focus: cx.focus_handle(),
            layer_menu_return: None,
            layer_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            reference_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            brief_handles: std::array::from_fn(|_| cx.focus_handle()),
            grid_image: Rc::default(),
            slider_preview_queued: false,
        };
        app.usage.start(usage::now_ms());
        AppView::bind_palette_edges(cx);
        window.focus(&app.focus);
        cx.on_blur(&app.focus,window,|app,_,cx|{app.clear_camera_holds(cx);app.cef_cancel_play_input();}).detach();
        cx.observe_window_activation(window, |app, window, cx| {
            if !window.is_window_active() {
                app.clear_camera_holds(cx);
                app.cancel_active_gesture(window, cx);
            }
            app.cef_canvas.set_active(window.is_window_active());
            if let Some(preview) = &app.preview_cef {
                preview.worker.set_active(window.is_window_active());
            }
            app.refresh_code_focus(window, cx);
        })
        .detach();
        cx.on_app_quit(|app, _| {
            app.shutdown_preview_cef();
            app.cef_canvas.shutdown();
            std::future::ready(())
        })
        .detach();
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            entity
                .update(cx, |app, cx| {
                    if !app.allow_close {
                        app.flush_properties(cx);
                    }
                    app.flush_usage(cx);
                    if !app.allow_close
                        && (app.workspace["anyDirty"].as_bool().unwrap_or(false)
                            || app.code.has_drafts(None)
                            || app.working())
                    {
                        app.cache.remove("identity-unavailable");
                        app.invoke("get_identity_analysis", json!({}), cx);
                        app.modal = Some(Modal::Quit);
                        window.focus(&app.focus);
                        cx.notify();
                        return false;
                    }
                    app.shutdown_preview_cef();
                    app.cef_canvas.shutdown();
                    app.import_worker = None;
                    crate::platform::sync_browser();
                    true
                })
                .unwrap_or(true)
        });
        let undo_entity = cx.entity().downgrade();
        cx.intercept_keystrokes(move |event, window, cx| {
            let preview_tab = undo_entity
                .update(cx, |app, _| {
                    let mods = event.keystroke.modifiers;
                    if app.play.is_some()&&app.focus.is_focused(window)
                        && event.keystroke.key.eq_ignore_ascii_case("tab")
                        && !mods.control&&!mods.alt&&!mods.platform
                    {
                        app.cef_key(&event.keystroke,false,window);
                        return true;
                    }
                    if app.preview_has_focus(window)
                        && event.keystroke.key.eq_ignore_ascii_case("tab")
                        && !mods.control
                        && !mods.alt
                        && !mods.platform
                    {
                        if let Some(p) = &app.preview_cef {
                            p.send_key(&event.keystroke, false, window.capslock().on);
                        }
                        return true;
                    }
                    false
                })
                .unwrap_or(false);
            if preview_tab {
                cx.stop_propagation();
                return;
            }
            let code_completion = undo_entity.update(cx,|app,cx|
                app.code_completion_key(&event.keystroke,window,cx)).unwrap_or(false);
            if code_completion{cx.stop_propagation();return;}
            let composer_tab = undo_entity
                .update(cx, |app, cx| {
                    let mods = event.keystroke.modifiers;
                    if event.keystroke.key.eq_ignore_ascii_case("tab")
                        && !mods.control
                        && !mods.alt
                        && !mods.platform
                        && !mods.function
                        && app.fields.cycle_composer_focus(mods.shift, window)
                    {
                        cx.notify();
                        return true;
                    }
                    false
                })
                .unwrap_or(false);
            if composer_tab {
                cx.stop_propagation();
                return;
            }
            if let Some(action)=["nextProject","previousProject","preferences","toggleCode"].into_iter().find(|a|actions::action_matches(a,&event.keystroke)){
                let handled=undo_entity.update(cx,|app,cx|{
                    if app.play.is_some()&&matches!(action,"toggleCode"|"preferences"){return false}
                    if app.preview_has_focus(window)||app.modal.is_some()||app.choosing_file()||app.input_router.has_active_gesture()
                        ||!app.input_router.overlays.is_empty(){return false}
                    if action=="toggleCode"&&(app.home||app.workspace["project"].is_null()){return false}
                    app.perform(action,"",window,cx)
                }).unwrap_or(false);
                if handled{cx.stop_propagation();return;}
            }
            let Some(redo) = Self::history_shortcut_kind(&event.keystroke) else {
                return;
            };
            let handled = undo_entity
                .update(cx, |app, cx| {
                    app.route_history(redo, true, window, cx)
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        })
        .detach();
        let wake = app.backend.wake_signal();
        cx.spawn_in(window, async move |entity, cx| {
            let mut browser_backlog = false;
            loop {
                let delay = entity
                    .update(cx, |app, _| {
                        if app.import_worker.is_some()
                            || app.preview_wait.is_some()
                            || app.working()
                            || app.cache.get("ai").is_some_and(|v| {
                                v["chatgpt"]["signIn"]["status"] == "awaitingBrowser"
                            })
                        {
                            Duration::from_millis(8)
                        } else if !app.pending.is_empty()
                            || !app.notices.is_empty()
                        {
                            Duration::from_millis(100)
                        } else {
                            Duration::from_millis(500)
                        }
                    })
                    .unwrap_or(Duration::from_millis(500));
                if browser_backlog {
                    Timer::after(Duration::from_millis(1)).await;
                } else {
                    wake.wait(Timer::after(delay)).await;
                }
                browser_backlog = crate::platform::pump_browser();
                if entity
                    .update_in(cx, |app, window, cx| {
                        let rows = app.messages.borrow_mut().drain(..).collect::<Vec<_>>();
                        for row in rows {
                            app.browser_message(row, cx);
                        }
                        let reduced = crate::platform::reduced_motion_preference();
                        if let Some(preview) = &mut app.preview_cef {
                            preview.worker.sync_reduced_motion(reduced);
                        }
                        app.cef_canvas.sync_reduced_motion(reduced);
                        app.poll_with_window(Some(window), cx);
                        app.flush_deferred_mode_after_edit(window, cx);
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
            "get_mcp_settings",
            "get_project_location",
            "pending_crash_report",
            "list_canvas_fonts",
        ] {
            app.invoke(name, json!({}), cx);
        }
        app.invoke("get_ai_settings", json!({"refreshModels":false}), cx);
        app
    }
    pub(crate) fn open_startup_projects(
        &mut self,
        paths: &[std::path::PathBuf],
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            self.invoke(
                "open_project",
                json!({"folder": false, "path": path.to_string_lossy()}),
                cx,
            );
        }
    }
    fn execute(&mut self, command: Command, cx: &mut Context<Self>) {
        self.execute_with_release(command, None, cx);
    }
    fn execute_with_release(
        &mut self,
        command: Command,
        release: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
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
        if command.geometry_page().is_some() || matches!(command,Command::MoveDocumentToReference { .. }|Command::SetAppearOnScroll{..}) {
            args["projectId"] = json!(project.id);
        }
        if let Some(release) = release {
            args["_selectionRelease"] = json!(release);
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
        if self.preview_open() {
            self.dismiss_preview(cx);
            return;
        }
        if self.cef_inline_editing() {
            self.inline_deferred_mode = Some(("preview", self.session.project().id));
            self.commit_inline_text(cx);
            return;
        }
        if self.code.has_conflict_for(self.session.project().id, None) {
            self.error = Some("Resolve the Code conflict before opening Preview.".into());
            cx.notify();
            return;
        }
        self.flush_properties(cx);
        if self.has_pending_edit_project() {
            self.deferred_mode_after_edit = Some(("preview", self.session.project().id));
            return;
        }
        self.prepare_mode_or_tool_transition(cx);
        if self.project_find_open() {
            self.cache.insert("project-find-open".into(), json!(false));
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
        if self.code.has_conflict_for(self.session.project().id, None) {
            self.error = Some("Resolve the Code conflict before refreshing Preview.".into());
            cx.notify();
            return;
        }
        self.flush_properties(cx);
        self.preview_epoch += 1;
        self.preview_wait = None;
        self.preview_failed = false;
        self.close_preview_cef();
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
        self.preview_cef.is_some()
            || self.preview_url.is_some()
            || self.preview_pending()
    }
    fn dismiss_preview(&mut self, cx: &mut Context<Self>) {
        if self.input_router.floating_panel_drag().is_some() {
            self.input_router.take_gesture();
        }
        self.preview_epoch += 1;
        self.preview_wait = None;
        self.preview_failed = false;
        self.native_queue
            .retain(|(name, args, _)| !(name == "prepare_export" && args["preview"] == true));
        self.cache.remove("playing-preview");
        self.close_preview_cef();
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
        self.reset_tint_preview();
        self.drag_preview_page = None;
        self.released_geometry_preview = None;
        self.minimap_geometry.borrow_mut().take();
        let preview = self.width_preview.and_then(|(page, size, width)| {
            responsive::preview(self.session.project(), page, size, width)
        });
        if let Some(project) = preview {
            self.refresh_canvas(&project);
            self.preview_generation = self.preview_generation.wrapping_add(1).max(1);
            self.display_project = Some(project);
        } else {
            self.refresh_canvas_current();
        }
        self.sync_interaction_state_preview();
    }

    pub(super) fn sync_interaction_state_preview(&mut self) {
        self.web_preview_css = None;
        self.reset_tint_preview();
        self.update_interaction_state_preview();
    }

    fn refresh_measured_state_preview(&mut self) {
        if !self.colour_hover_preview && !self.preview_open() && self.play.is_none() && self.width_preview.is_none() {
            self.update_interaction_state_preview();
        }
    }

    fn update_interaction_state_preview(&mut self) {
        let state = self.interaction_state();
        if state == "default" {
            return;
        }
        let hits = self.selection();
        let Some(first) = hits.first() else {
            return;
        };
        let page_id = first.page;
        let size_id = first.size;
        let targets: Vec<Uuid> = hits
            .iter()
            .filter(|h| h.page == page_id && h.size == size_id)
            .map(|h| h.element.id)
            .collect();
        let Some((size_width, code)) = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .and_then(|s| Some((f64::from(s.width), s.code()?)))
        else {
            return;
        };
        self.web_preview_css = self.interaction_preview_css(
            page_id, size_id, &code.html,
            &code.css,
            &targets,
            state,
            size_width,
        );
    }

    fn refresh_geometry_page(&mut self, _page_id: Uuid, _size_id: Option<Uuid>) {
        self.refresh();
    }

    fn rebuild_hit_index(&mut self) {
        self.hit_index.clear();
        self.hit_index.reserve(self.hits.len());
        for (idx, hit) in self.hits.iter().enumerate() {
            self.hit_index.insert((hit.page, hit.element.id, hit.size), idx);
        }
    }

    fn show_preview(&mut self, preview: Project, page: Option<Uuid>) {
        if self.home {
            return;
        }
        if self.display_project.is_none() && self.width_preview.is_none() && self.play.is_none() {
            let project = self.session.project();
            self.cef_canvas.capture_property_preview_inspection(project.id, project.revision);
        }
        self.refresh_canvas(&preview);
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

    fn build_layout_hits(
        project: &Project,
        page: &desegnos_core::Page,
        sizes: &[desegnos_core::PageSize],
        hits: &mut Vec<Hit>,
        mut play_elements: impl FnMut(&mut [Element]),
    ) {
        for size in sizes {
            let mut elements = desegnos_core::editor_layout_elements(project, page, size.id);
            play_elements(&mut elements);
            let forest = Arc::new(elements);
            let start = hits.len();
            Self::collect_layout_hits(&forest, page.id, size, hits);
            let bounds = desegnos_core::canvas_layout_bounds(
                project,
                page,
                size,
                forest.as_slice(),
            );
            Self::apply_layout_hit_bounds(&mut hits[start..], size, &bounds);
        }
    }

    fn refresh_canvas_current(&mut self) {
        let project = self.display_project.as_ref().unwrap_or_else(|| self.session.project());
        self.reference_images.retain(|id, (source, _)| {
            project
                .pictures
                .get(id)
                .is_some_and(|pic| pic.ptr_eq(source))
                && project.reference.iter().any(|item| {
                    matches!(&item.kind, desegnos_core::ReferenceKind::Image { picture, .. } if picture == id)
                })
        });
        let playing = self.play.is_some();
        let mut next_hits = Vec::new();
        for page in &project.pages {
            Self::build_layout_hits(project, page, &page.sizes, &mut next_hits, |elements| {
                if playing {
                    self.play_elements(project, page.id, elements);
                }
            });
        }
        self.cef_canvas.apply_cached_live_bounds(&mut next_hits);
        self.hits = next_hits;
        self.rebuild_hit_index();
    }

    fn refresh_canvas(&mut self, project: &Project) {
        self.reference_images.retain(|id, (source, _)| {
            project
                .pictures
                .get(id)
                .is_some_and(|pic| pic.ptr_eq(source))
                && project.reference.iter().any(|item| {
                    matches!(&item.kind, desegnos_core::ReferenceKind::Image { picture, .. } if picture == id)
                })
        });
        let playing = self.play.is_some();
        let mut next_hits = Vec::new();
        for page in &project.pages {
            Self::build_layout_hits(project, page, &page.sizes, &mut next_hits, |elements| {
                if playing {
                    self.play_elements(project, page.id, elements);
                }
            });
        }
        self.cef_canvas.apply_cached_live_bounds(&mut next_hits);
        self.hits = next_hits;
        self.rebuild_hit_index();
    }

    fn collect_layout_hits(
        forest: &Arc<Vec<Element>>,
        page: Uuid,
        size: &desegnos_core::PageSize,
        hits: &mut Vec<Hit>,
    ) {
        fn walk(
            elements: &[Element],
            forest: &Arc<Vec<Element>>,
            path: &mut Vec<usize>,
            artboard: (Uuid, Uuid),
            origin: (f64, f64),
            ancestry: (Option<Uuid>, bool, bool, desegnos_core::ArtworkTransform),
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
                    page: artboard.0,
                    size: artboard.1,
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
                    artboard,
                    (rect.x, rect.y),
                    (Some(e.id), painted, editable, visual),
                    out,
                );
                path.pop();
            }
        }
        walk(
            forest,
            forest,
            &mut Vec::new(),
            (page, size.id),
            (size.x, size.y),
            (None, true, true, desegnos_core::ArtworkTransform::IDENTITY),
            hits,
        );
    }

    fn apply_layout_hit_bounds(
        hits: &mut [Hit],
        size: &desegnos_core::PageSize,
        bounds: &BTreeMap<Uuid, Rect>,
    ) {
        for hit in hits {
            if let Some(rect) = bounds.get(&hit.element.id) {
                hit.rect = Rect {
                    x: rect.x + size.x,
                    y: rect.y + size.y,
                    ..*rect
                };
            }
        }
    }

    fn hit(&self) -> Option<&Hit> {
        let key = self.selected?;
        self.hit_index
            .get(&key)
            .and_then(|&idx| self.hits.get(idx))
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
            "undo" => self.workspace["canUndo"] != true || self.native_busy,
            "redo" => self.workspace["canRedo"] != true || self.native_busy,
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
            .focusable()
            .tab_stop(true)
            .focus(move |s| s.border_color(t.accent))
            .hover(move |d| d.bg(if active { t.selected } else { t.surface_muted }))
            .active(move |d| d.bg(t.surface_sunken))
            .child(icon(icon_name, 16., t.text))
    }

    fn strip_flyout(&self, id: &'static str, icon_name: &str, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let group = SharedString::from(format!("flyout-{id}"));
        div()
            .id(id)
            .group(group.clone())
            .occlude()
            .absolute()
            .right(px(0.))
            .bottom(px(0.))
            .w(px(14.))
            .h(px(14.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(3.))
            .border_1()
            .border_color(t.border_soft)
            .bg(t.surface_raised)
            .text_color(t.muted)
            .cursor_pointer()
            .focusable()
            .tab_stop(true)
            .focus(move |s| s.border_color(t.accent))
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(icon(icon_name, 10., t.muted).group_hover(group, move |d| d.text_color(t.text)))
    }

    pub(super) fn render_tool_strip(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let shape = self.active_shape();
        let inset = tool_strip_inset(self.show_rulers);
        let max_height = f64::from(window.viewport_size().height)
            - TOP
            - f64::from(inset - crate::theme::SPACE_4)
            - crate::theme::STATUS_BAR_HEIGHT as f64
            - 16.;
        let mut card = div()
            .id("tool-strip")
            .occlude()
            .cursor(CursorStyle::Arrow)
            .absolute()
            .left(px(inset))
            .top(px(TOP as f32 + inset))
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
            .overflow_y_scroll()
            .track_scroll(&self.tool_strip_scroll)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        card = card.child(
            self.strip_button("tool-select", "tool-select", self.tool == "select", cx)
                .tooltip(crate::ui::tip(actions::action_tooltip("selectTool","Select")))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.prepare_mode_or_tool_transition(cx);
                    s.set_tool("select");
                    cx.notify();
                })),
        );
        let boundary_top = crate::theme::SPACE_2 + 34.;
        card = card.child(
            div()
                .relative()
                .w(px(32.))
                .h(px(32.))
                .child(
                    self.strip_button(
                        "tool-boundary",
                        "tool-boundary",
                        self.tool == "boundary",
                        cx,
                    )
                    .tooltip(crate::ui::tip(format!(
                        "Boundary · {} · {}",
                        actions::shortcut_label("boundaryTool"),
                        match self.boundary_kind {
                            "slide" => "Slide",
                            "image" => "Image",
                            _ => "Page",
                        }
                    )))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.prepare_mode_or_tool_transition(cx);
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
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, _, _| {
                                if s.input_router.overlays.tool_menu().is_some_and(|(g, _)| g == "boundary") {
                                    s.cache.insert("suppress-tool-flyout".into(), json!("boundary"));
                                }
                            }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.cache.remove("suppress-tool-flyout").as_ref().and_then(Value::as_str) == Some("boundary") {
                                s.input_router.overlays.close_tool_menu();
                            } else {
                                s.input_router.overlays.push(
                                    input_router::OverlaySurface::ToolMenu {
                                        group: "boundary",
                                        top: boundary_top,
                                    },
                                );
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                ),
        );
        let request_top = boundary_top + 34.;
        card = card.child(
            div()
                .relative()
                .w(px(32.))
                .h(px(32.))
                .child(
                    self.strip_button("tool-request", "tool-request", self.tool == "request", cx)
                        .tooltip(crate::ui::tip(actions::action_tooltip("requestTool","Request")))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.prepare_mode_or_tool_transition(cx);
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
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, _, _| {
                                if s.input_router.overlays.tool_menu().is_some_and(|(g, _)| g == "request") {
                                    s.cache.insert("suppress-tool-flyout".into(), json!("request"));
                                }
                            }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.cache.remove("suppress-tool-flyout").as_ref().and_then(Value::as_str) == Some("request") {
                                s.input_router.overlays.close_tool_menu();
                            } else {
                                s.input_router.overlays.push(
                                    input_router::OverlaySurface::ToolMenu {
                                        group: "request",
                                        top: request_top,
                                    },
                                );
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                ),
        );
        card = card.child(
            self.strip_button("tool-text", "tool-text", self.tool == "text", cx)
                .tooltip(crate::ui::tip(actions::action_tooltip("textTool","Text")))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.prepare_mode_or_tool_transition(cx);
                    s.set_tool("text");
                    cx.notify();
                })),
        );
        let shape_top = request_top + 68.;
        card = card.child(
            div()
                .relative()
                .w(px(32.))
                .h(px(32.))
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
                        actions::shortcut_label(match shape {
                            "ellipse"=>"ellipseTool","line"=>"lineTool",_=>"rectTool"
                        })
                    )))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.prepare_mode_or_tool_transition(cx);
                        s.set_tool(shape);
                        s.cache
                            .insert("remembered-shape".into(), json!(shape));
                        cx.notify();
                    })),
                )
                .child(
                    self.strip_flyout("tool-shape-flyout", "tool-caret", cx)
                        .tooltip(crate::ui::tip(format!(
                            "Shape tools · {}",
                            match shape {
                                "ellipse" => "Ellipse",
                                "line" => "Line",
                                _ => "Rectangle",
                            }
                        )))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, _, _| {
                                if s.input_router.overlays.tool_menu().is_some_and(|(g, _)| g == "shape") {
                                    s.cache.insert("suppress-tool-flyout".into(), json!("shape"));
                                }
                            }),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.cache.remove("suppress-tool-flyout").as_ref().and_then(Value::as_str) == Some("shape") {
                                s.input_router.overlays.close_tool_menu();
                            } else {
                                s.input_router.overlays.push(
                                    input_router::OverlaySurface::ToolMenu {
                                        group: "shape",
                                        top: shape_top,
                                    },
                                );
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                ),
        );
        card = card.child(
            self.strip_button("tool-pen", "tool-pen", self.tool == "pen", cx)
                .tooltip(crate::ui::tip(actions::action_tooltip("penTool","Pen")))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.begin_pen_tool(cx);
                })),
        );
        card = card.child(
            self.strip_button("tool-points", "tool-points", self.tool == "points", cx)
                .tooltip(crate::ui::tip(actions::action_tooltip("pointEditorTool","Point editor")))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.begin_point_editor_tool(cx);
                })),
        );
        let image_shortcut = actions::shortcut_label("imageTool");
        let image_tip = if image_shortcut.is_empty() {
            "Image".into()
        } else {
            format!("Image · {image_shortcut}")
        };
        card = card.child(
            self.strip_button("tool-image", "tool-image", false, cx)
                .tooltip(crate::ui::tip(image_tip))
                .on_click(cx.listener(|s, _, _, cx| s.pick_image(cx))),
        );
        let insert_shortcut = actions::shortcut_label("insert");
        let insert_tip = if insert_shortcut.is_empty() {
            "Insert".into()
        } else {
            format!("Insert · {insert_shortcut}")
        };
        card = card.child(
            self.strip_button("tool-insert", "insert", self.panel == Some("insert"), cx)
                .tooltip(crate::ui::tip(insert_tip))
                .on_click(cx.listener(|s, _, _, cx| s.toggle_panel("insert", cx))),
        );
        for (tool,id,name,action,title) in [
            ("pointer","tool-pointer","tool-pointer","pointerTool","Pointer"),
            ("note","tool-note","tool-note","noteTool","Note"),
            ("pan","tool-pan","tool-pan","panTool","Pan"),
        ] {
            card = card.child(
                self.strip_button(id, name, self.tool == tool, cx)
                    .tooltip(crate::ui::tip(actions::action_tooltip(action,title)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.prepare_mode_or_tool_transition(cx);
                        s.set_tool(tool);
                        cx.notify();
                    })),
            );
        }
        card
    }

    pub(super) fn render_tool_menu(&self, window: &Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (kind, base_top) = self.input_router.overlays.tool_menu()?;
        let t = crate::theme::tokens(cx);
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
        let menu_height = items.len() as f32 * (crate::theme::CONTROL_MD + 1.)
            + crate::theme::SPACE_2 * 2.
            + 2.;
        let top = tool_flyout_top(
            TOP as f32 + tool_strip_inset(self.show_rulers) + base_top,
            f32::from(self.tool_strip_scroll.offset().y),
            menu_height,
            f32::from(window.viewport_size().height),
        );
        let mut popup = div()
            .id("tool-menu")
            .occlude()
            .cursor(CursorStyle::Arrow)
            .absolute()
            .left(px(tool_flyout_left(self.show_rulers)))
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
                .border_1()
                .border_color(rgba(0x00000000))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(t.text)
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(t.accent))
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
                    s.prepare_mode_or_tool_transition(cx);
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
                    s.input_router.overlays.close_tool_menu();
                    cx.notify();
                }));
            popup = popup.child(row);
        }
        let (c_left, c_top, c_right, c_bottom) = self.canvas_bounds.get();
        let canvas_shield = div()
            .id("tool-menu-scrim")
            .absolute()
            .left(px(c_left as f32))
            .top(px(c_top as f32))
            .w(px((c_right - c_left).max(0.) as f32))
            .h(px((c_bottom - c_top).max(0.) as f32))
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.input_router.overlays.close_tool_menu();
                    cx.notify();
                }),
            )
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let popup = popup.on_mouse_down_out(cx.listener(|s, _, _, cx| {
            if s.input_router.overlays.tool_menu().is_some() {
                s.input_router.overlays.close_tool_menu();
                cx.notify();
            }
        }));
        Some(
            div()
                .id("tool-menu-layer")
                .absolute()
                .inset_0()
                .size_full()
                .child(canvas_shield)
                .child(popup),
        )
    }

    fn custom_tool_cursor_active(&self) -> bool {
        if self.presenting()
            || self.modal.is_some()
            || self.input_router.overlays.canvas_context_menu().is_some()
            || self.input_router.overlays.tool_menu().is_some()
            || self.hold_pan
            || self.hold_zoom
            || self.input_router.has_active_gesture()
        {
            return false;
        }
        self.eyedropper.is_some()
            || matches!(
                self.tool,
                "rectangle" | "ellipse" | "line" | "boundary" | "request" | "pointer" | "note" | "insert"
            )
    }

    fn active_custom_canvas_cursor(&self) -> Option<CustomCanvasCursor> {
        if self.artwork_drag_pointer().is_some()
            || self.input_router.has_active_gesture()
            || self.canvas_cursor() != CursorStyle::None
        {
            return None;
        }
        if let Some(icon) = self.cursor_tool_icon() {
            return Some(CustomCanvasCursor::ToolIcon(icon));
        }
        if let Some(artwork_transform::Pointer::Rotate(angle)) = self.artwork_hover {
            return Some(CustomCanvasCursor::Rotate(angle));
        }
        None
    }

    fn canvas_cursor(&self) -> CursorStyle {
        self.resolve_canvas_cursor()
    }

    pub(super) fn cursor_tool_icon(&self) -> Option<&'static str> {
        if !self.custom_tool_cursor_active() {
            return None;
        }
        if self.eyedropper.is_some() {
            return Some("eyedropper");
        }
        match self.tool {
            "rectangle" => Some("tool-rect"),
            "insert" => Some("plus"),
            "ellipse" => Some("tool-ellipse"),
            "line" => Some("tool-line"),
            "boundary" => Some("tool-boundary"),
            "request" => Some(self.request_icon()),
            "pointer" => Some("tool-pointer"),
            "note" => Some("tool-note"),
            _ => None,
        }
    }

    fn scroll_canvas(&mut self, e: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let d = e.delta.pixel_delta(px(20.));
        if !f32::from(d.x).is_finite() || !f32::from(d.y).is_finite() {
            return;
        }
        if self.cef_wheel(e){cx.stop_propagation();return;}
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
        self.refresh_active_drag_after_camera_change(window, cx);
        cx.notify();
    }
}
impl AppView {
    fn pan_canvas(&mut self, x: f64, y: f64) {
        if self.camera[..2] == [x, y] {
            return;
        }
        self.camera[..2].copy_from_slice(&[x, y]);
        self.detail_motion = Some(DetailMotion::Pan(Instant::now() + DetailMotion::QUIET));
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_deferred_mode_after_edit(window, cx);
        self.fields.composer_rings.clear();
        self.open_request_composer_bounds.borrow_mut().clear();
        if self.request_draft.is_none() {
            self.request_draft_attachments.remove("request-draft");
        }
        if let Some(bounds) = self.history_reveal.take() {
            let (left, top, width, height) = self.surface_box(window);
            let [pan_x, pan_y, zoom] = self.camera;
            let (x, y) = (pan_x + (bounds.x + bounds.width / 2.) * zoom, pan_y + (bounds.y + bounds.height / 2.) * zoom);
            if !(left..=left + width).contains(&x) || !(top..=top + height).contains(&y) {
                self.camera = self.fit_camera(window, bounds);
                self.needs_fit = false;
            }
        }
        if self.fields.slider_released.is_some() && !self.properties_busy() {
            self.fields.slider_released = None;
        }
        static FRAME_TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let profile = (*FRAME_TIMING.get_or_init(|| std::env::var_os("DESEGNOS_FRAME_TIMING").is_some())
            && self.input_router.canvas_drag().is_some_and(|drag| drag.pan)).then(Instant::now);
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
                if self.workspace["dirty"] == true
                    || self.code.has_drafts(Some(self.session.project().id))
                {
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
        if self.presenting() {
            return self.render_presentation(window, cx).into_any_element();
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
                self.hit_index.clear();
                if let Some(grid) = self.grid_image.borrow_mut().take() {
                    grid.retire(window);
                }
                self.display_project = None;
                self.drag_preview_page = None;
                self.minimap_geometry.borrow_mut().take();
                self.detail_motion = None;
                window.request_atlas_upload_trim();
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
        self.sync_preview_cef_size(window);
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
            .capture_key_up(cx.listener(Self::release_camera_hold))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_mouse_move(cx.listener(|s,e,w,cx|{
                if s.play.is_some(){s.cef_cancel_play_pointer();}else{s.movement(e,w,cx);}
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.input_router.is_minimap_pan() {
                        s.input_router.take_gesture();
                        cx.notify();
                    }
                    s.finish_dock_resize(cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.input_router.is_minimap_pan() {
                        s.input_router.take_gesture();
                        cx.notify();
                    }
                    s.finish_dock_resize(cx);
                }),
            );
        root = root.child(self.input_router_capture(cx));
        let [x, y, z] = self.camera;
        let canvas_width = (width - LEFT - self.right_inset(width)).max(100.);
        let canvas_height = (height - TOP - 24.).max(100.);
        self.canvas_bounds
            .set((LEFT, TOP, LEFT + canvas_width, TOP + canvas_height));
        self.selection_bar_bounds.set(None);
        self.layer_field_bounds.set(None);
        self.custom_cursor_painted.set(false);
        let canvas_cursor = self.canvas_cursor();
        let canvas_surface_hitbox: Rc<RefCell<Option<Hitbox>>> = Rc::new(RefCell::new(None));
        let surface_hitbox_slot = canvas_surface_hitbox.clone();
        let canvas = div()
            .absolute()
            .left(px(LEFT as f32))
            .top(px(TOP as f32))
            .w(px(canvas_width as f32))
            .h(px(canvas_height as f32))
            .overflow_hidden();
        let mut canvas = canvas
            .id("canvas-interaction")
            .on_mouse_move(cx.listener(|s,e,w,cx|{
                if s.play.is_some(){s.movement(e,w,cx);cx.stop_propagation();}
            }))
            .on_drop::<ExternalPaths>(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                s.drop_files(paths.paths().to_vec(), w.mouse_position(), cx)
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::context_click))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::up_out))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::up_out))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::up_out))
            .on_scroll_wheel(cx.listener(Self::scroll_canvas))
            .child(
                gpui::canvas(
                    move |bounds, window, _| {
                        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                        *surface_hitbox_slot.borrow_mut() = Some(hitbox.clone());
                        hitbox
                    },
                    move |_, hitbox, window, _| {
                        window.set_cursor_style(canvas_cursor, &hitbox);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        let web_artwork = self.sync_cef_canvas(window, cx);
        self.sync_cef_code_highlights(web_artwork, window);
        self.sync_cef_inspected_styles(web_artwork);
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
            .occlude()
            .w(px(FIRST_PAGE_ACTION_WIDTH))
            .track_focus(&self.first_page_focus)
            .when(focused, move |d| d.border_2().border_color(t.focus))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        let mut spacing_guide = None;
        if let Some(drag) = self.input_router.canvas_drag().filter(|d| {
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
            } else if drag.item.is_none()
                && let Some(bounds) = transform::bounds(&layer_selection)
                && let Some((page, size)) = self.boundary_for_rect(bounds)
            {
                active_element_boundaries.insert((page, size.id));
            }
        } else {
            active_element_boundaries
                .extend(layer_selection.iter().map(|hit| (hit.page, hit.size)));
        }
        let mut accent_labels: BTreeSet<(Uuid, Uuid)> = self.boundary.into_iter().collect();
        accent_labels.extend(self.additional_boundaries.iter().copied());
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
                if self.play.as_ref().is_some_and(|play|(play.boundary,play.size)!=(p.id,size.id)){continue;}
                let (page_id, drag_size) = (p.id, boundary_layout::geometry(size));
                let tint = if accent_labels.contains(&(p.id, size.id)) {
                    t.accent_ink
                } else {
                    t.muted
                };
                if self.play.is_none() {
                    canvas = canvas.child(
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
                                    if e.modifiers.shift {
                                        s.select_boundary_additive(page_id, drag_size.id);
                                        w.focus(&s.focus);
                                    } else {
                                        s.select_boundary(page_id, drag_size.id);
                                        w.focus(&s.focus);
                                        s.begin_item_drag(
                                            e,
                                            DragItem::Boundary(page_id, drag_size.clone()),
                                        );
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    );
                }
                canvas = canvas.child(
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
        let cached_overviews = if self.play.is_some(){Vec::new()}else{self.cef_canvas.cached_overview_images(self.canvas_project())};
        let browser_images = self.cef_canvas.images();
        canvas = canvas.child(canvas_pane::paint_browser_layers(
            cached_overviews, browser_images, [x - LEFT, y - TOP], z,
        ));
        canvas = canvas.child(self.render_grid());
        let drop_target = self.input_router.canvas_drag()
            .filter(|drag| !drag.pan && !drag.marquee && drag.item.is_none() && drag.resize.is_none()
                && drag.dx.abs() + drag.dy.abs() > 2.)
            .and_then(|drag| self.drag_target(drag))
            .map(|(page, size)| (page, size.id));
        let t = crate::theme::tokens(cx);
        for p in &self.canvas_project().pages {
            for size in &p.sizes {
                if self.play.as_ref().is_some_and(|play|(play.boundary,play.size)!=(p.id,size.id)){continue;}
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
                            t.canvas_selection
                        } else if element_active {
                            t.canvas_hover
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
                            .border_color(t.canvas_selection),
                    );
                }
            }
        }
        if let Some(drag)=self.input_router.canvas_drag()
            && drag.dx.abs()+drag.dy.abs()>2.
            && let Some(DragItem::StackReorder(plan))=&drag.item
            && let Some((a,b))=plan.line(((f64::from(drag.start.x)+drag.dx-drag.camera[0])/drag.camera[2],(f64::from(drag.start.y)+drag.dy-drag.camera[1])/drag.camera[2]))
        {
            let from=point(px((x+a.0*z)as f32),px((y+a.1*z)as f32));
            let to=point(px((x+b.0*z)as f32),px((y+b.1*z)as f32));
            let ink=t.canvas_selection;
            canvas=canvas.child(gpui::canvas(|_,_,_|{},move|_,_,window,_|{
                let mut path=PathBuilder::stroke(px(3.));
                path.move_to(from);path.line_to(to);
                if let Ok(path)=path.build(){window.paint_path(path,ink);}
            }).absolute().inset_0());
        }
        if let Some(drag) = self.input_router.canvas_drag().filter(|d| {
            !d.pan
                && !d.marquee
                && d.item.is_none()
                && d.dx.abs() + d.dy.abs() > 2.
        }) {
            let (guides, spacing) = if drag.resize.is_none() {
                let result = self.drag_snap_result(drag);
                (result.guides, result.spacing)
            } else { (self.drag_guides(drag), None) };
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
            spacing_guide = spacing;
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
        let hover_target = self.input_router.overlays.canvas_context_menu().and_then(|menu| menu.stack.as_ref())
            .map_or(self.hovered_layer, |stack| stack.cursor.and_then(|i| stack.candidates.get(i)).copied());
        let hovered = hover_target.and_then(|(page, element, size)| {
            self.hits
                .iter()
                .find(|h| h.page == page && h.element.id == element && h.size == size)
        });
        let outlines = self.selection();
        if self.play.is_none()
            && self.input_router.canvas_drag().is_none()
            && self.tool != "transform"
            && let Some(h) = hovered
            && !self.cef_canvas.is_hidden_in_dom((h.page, h.size), h.element.id)
            && !outlines.iter().any(|selection| selection.element.id == h.element.id)
        {
            let quad = self.scene_quad_for(h);
            let [tl, tr, _br, bl] = quad.corners;
            let axis_aligned = (tr.1 - tl.1).abs() < 1e-3 && (bl.0 - tl.0).abs() < 1e-3;
            if axis_aligned {
                canvas = canvas.child(layer_outline(quad.aabb()).border_color(t.canvas_hover));
            } else {
                let hover_color = t.canvas_hover;
                let pts = quad.corners.map(|(wx, wy)| {
                    (x - LEFT + wx * z, y - TOP + wy * z)
                });
                canvas = canvas.child(
                    gpui::canvas(
                        move |_, _, _| pts,
                        move |bounds, pts, window, _| {
                            let mut path = PathBuilder::stroke(px(1.5));
                            let origin = |idx: usize| {
                                point(
                                    bounds.origin.x + px(pts[idx].0 as f32),
                                    bounds.origin.y + px(pts[idx].1 as f32),
                                )
                            };
                            path.move_to(origin(0));
                            path.line_to(origin(1));
                            path.line_to(origin(2));
                            path.line_to(origin(3));
                            path.close();
                            if let Ok(built) = path.build() {
                                window.paint_path(built, hover_color);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
            }
        }
        let items = self.selection_layer_count()
            + self
                .selected_items
                .iter()
                .filter(|item| matches!(item, CanvasItem::Reference(_) | CanvasItem::Pointer(_)))
                .count();
        if items <= 1 && self.tool != "transform" {
            for h in outlines {
                if !h.editable
                    && !self.cef_canvas.is_hidden_in_dom((h.page, h.size), h.element.id)
                {
                    canvas = canvas.child(layer_outline(h.rect).border_color(t.canvas_selection));
                }
            }
        }
        if let Some(editor) = self.inline_text_editor(window, cx) {
            canvas = canvas.child(editor);
        }
        if let Some(bar) = self.inline_format_bar(window,cx) { canvas=canvas.child(bar); }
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
                    .bg(t.canvas_selection_fill)
                    .border_1()
                    .border_dashed()
                    .border_color(t.canvas_selection),
            );
        }
        if let Some(d) = self.input_router.canvas_drag().filter(|d| {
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
            let parametric=matches!(d.item,Some(DragItem::Draw("insert"))).then(||self.cache.get("insert-kind").and_then(Value::as_str)).flatten()
                .and_then(|kind|match kind{"polygon"=>Some(desegnos_core::ParametricKind::Polygon),"star"=>Some(desegnos_core::ParametricKind::Star),_=>None});
            if let Some(kind)=parametric && let Ok(path)=transform::parametric_draw_intent(kind,rect,d,false).path(){
                let ink=t.canvas_selection;let fill=t.canvas_selection_fill;
                canvas=canvas.child(gpui::canvas(|_,_,_|{},move|bounds,_,window,_|{
                    let outline=|builder:&mut gpui::PathBuilder|{
                        for (i,node) in path.nodes.iter().enumerate(){
                            let p=point(bounds.left()+bounds.size.width*node.x as f32,bounds.top()+bounds.size.height*node.y as f32);
                            if i==0{builder.move_to(p);}else{builder.line_to(p);}
                        }
                        if let Some(first)=path.nodes.first(){builder.line_to(point(bounds.left()+bounds.size.width*first.x as f32,bounds.top()+bounds.size.height*first.y as f32));}
                    };
                    let mut shape=gpui::PathBuilder::fill();outline(&mut shape);
                    if let Ok(p)=shape.build(){window.paint_path(p,fill);}
                    let mut edge=gpui::PathBuilder::stroke(px(1.0));outline(&mut edge);
                    if let Ok(p)=edge.build(){window.paint_path(p,ink);}
                }).absolute().left(px((left-LEFT) as f32)).top(px((top-TOP) as f32)).w(px(width as f32)).h(px(height as f32)));
            }else{
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px((left - LEFT) as f32))
                    .top(px((top - TOP) as f32))
                    .w(px(width as f32))
                    .h(px(height as f32))
                    .bg(t.canvas_selection_fill)
                    .border_1()
                    .border_color(t.canvas_selection),
            );
            }
        }
        if let Some(d) = self
            .input_router
            .canvas_drag()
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
            .input_router
            .canvas_drag()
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
                            window.paint_path(path, t.canvas_selection);
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        }
        if self.play.is_none() {
            canvas = canvas.child(self.render_canvas_items(window, cx));
            canvas = canvas.children(self.render_request_outline(cx));
            if self.tool == "transform" {
                canvas = canvas.child(self.render_artwork_handles(cx));
                canvas = canvas.child(self.render_artwork_mode_bar(window, cx));
            } else {
                canvas = canvas.child(self.render_selection_chrome(window, cx));
            }
            if let Some(guide) = spacing_guide {
                let horizontal = guide.axis == 0;
                let axis_origin = if horizontal { x - LEFT } else { y - TOP };
                let cross_origin = if horizontal { y - TOP } else { x - LEFT };
                let edge_start = (cross_origin + guide.cross_extent.0 * z) as f32;
                let edge_end = (cross_origin + guide.cross_extent.1 * z) as f32;
                let centers_close = ((guide.spans[0].0 + guide.spans[0].1
                    - guide.spans[1].0 - guide.spans[1].1) * 0.5 * z).abs()
                    < if horizontal { 56. } else { 20. };
                let cross_limit = if horizontal { height as f32 } else { width as f32 };
                let axis_limit = if horizontal { width as f32 } else { height as f32 };
                let label_depth = if horizontal { 21. } else { 58. };
                let stack_step = if horizontal { 20. } else { 54. };
                let depth = 12. + label_depth + if centers_close { stack_step } else { 0. };
                let before = edge_start >= depth;
                let after = cross_limit - edge_end >= depth;
                let label_before = before || !after && edge_start >= cross_limit - edge_end;
                let cross = if before {
                    edge_start - 10.
                } else if after {
                    edge_end + 10.
                } else {
                    ((cross_origin + guide.cross * z) as f32)
                        .clamp(0., cross_limit.max(0.))
                };
                let pink = rgb(0xf04a88);
                for (index, (a,b)) in guide.spans.into_iter().enumerate() {
                    let start = (axis_origin + a * z) as f32;
                    let end = (axis_origin + b * z) as f32;
                    if end < 0. || start > axis_limit { continue; }
                    let midpoint = (start + end) * 0.5;
                    let (left, top, w, h) = if horizontal {
                        (start, cross, (end-start).max(1.), 1.)
                    } else {
                        (cross, start, 1., (end-start).max(1.))
                    };
                    canvas = canvas.child(div().absolute().left(px(left)).top(px(top))
                        .w(px(w)).h(px(h)).bg(pink));
                    for edge in [start,end] {
                        let (left,top,w,h) = if horizontal {
                            (edge,cross-4.,1.,9.)
                        } else {
                            (cross-4.,edge,9.,1.)
                        };
                        canvas = canvas.child(div().absolute().left(px(left)).top(px(top))
                            .w(px(w)).h(px(h)).bg(pink));
                    }
                    let value = b-a;
                    let label = if (value-value.round()).abs() < 0.005 {
                        format!("{value:.0} px")
                    } else { format!("{value:.1} px") };
                    let alternate = if centers_close && index == 1 { stack_step } else { 0. };
                    let label_cross = if label_before {
                        cross-label_depth-alternate
                    } else { cross+6.+alternate };
                    let (left,top) = if horizontal {
                        ((midpoint-26.).clamp(0., (width as f32-52.).max(0.)), label_cross.clamp(0., (height as f32-18.).max(0.)))
                    } else {
                        (label_cross.clamp(0., (width as f32-52.).max(0.)), (midpoint-9.).clamp(0., (height as f32-18.).max(0.)))
                    };
                    canvas = canvas.child(div().absolute().left(px(left)).top(px(top))
                        .min_w(px(52.)).h(px(18.)).flex().items_center().justify_center()
                        .rounded(px(3.)).bg(pink).text_color(rgb(0x200b18))
                        .text_size(px(10.)).child(label));
                }
            }
            self.sync_vector_edit_from_project();
            if let Some(overlay) = self.render_vector_edit_overlay(cx) {
                canvas = canvas.child(overlay);
            }
            canvas = canvas.children(self.render_inline_variation_frames(window, cx));
            canvas = canvas.children(self.request_draft_editors(window, cx));
            if let Some(bar) = self.render_inline_edit_bar(window, cx) {
                canvas = canvas.child(bar);
            }
        }
        if let Some(custom_cursor) = self.active_custom_canvas_cursor() {
            let pos = window.mouse_position();
            let (left, top, right, bottom) = self.canvas_bounds.get();
            let mx = f64::from(pos.x);
            let my = f64::from(pos.y);
            if (left..right).contains(&mx) && (top..bottom).contains(&my) {
                let overlay_el: AnyElement = match custom_cursor {
                    CustomCanvasCursor::Rotate(angle) => {
                        let local = pos - point(px(LEFT as f32), px(TOP as f32));
                        artwork_transform::rotation_pointer(local, angle).into_any_element()
                    }
                    CustomCanvasCursor::ToolIcon(tool_icon) => {
                        let lx = (mx - LEFT) as f32;
                        let ly = (my - TOP) as f32;
                        let hotspot = gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let cx = bounds.origin.x + px(9.);
                                let cy = bounds.origin.y + px(9.);
                                for (w, color) in [(3.0, rgb(0xffffff)), (1.2, rgb(0x111111))] {
                                    let mut h = PathBuilder::stroke(px(w));
                                    h.move_to(point(cx - px(7.), cy));
                                    h.line_to(point(cx + px(7.), cy));
                                    if let Ok(path) = h.build() {
                                        window.paint_path(path, color);
                                    }
                                    let mut v = PathBuilder::stroke(px(w));
                                    v.move_to(point(cx, cy - px(7.)));
                                    v.line_to(point(cx, cy + px(7.)));
                                    if let Ok(path) = v.build() {
                                        window.paint_path(path, color);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .left(px(lx - 9.))
                        .top(px(ly - 9.))
                        .w(px(18.))
                        .h(px(18.));
                        div()
                            .absolute()
                            .inset_0()
                            .size_full()
                            .child(hotspot)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(lx + 5.))
                                    .top(px(ly + 5.))
                                    .child(icon(tool_icon, 13., rgb(0xffffff))),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(lx + 4.))
                                    .top(px(ly + 4.))
                                    .child(icon(tool_icon, 13., rgb(0x111111))),
                            )
                            .into_any_element()
                    }
                };
                canvas = canvas.child(HoveredHitboxOverlay::new(
                    canvas_surface_hitbox.clone(),
                    self.custom_cursor_painted.clone(),
                    overlay_el,
                ));
            }
        }
        if (self.show_rulers || self.show_guides) && !self.presenting() {
            canvas = self.render_rulers_and_guides(canvas, canvas_width, canvas_height, cx);
        }
        if let Some(dropper) = &self.eyedropper
            && let Some(pos) = dropper.cursor
        {
            let t = crate::theme::tokens(cx);
            let sampled = self.sample_canvas_hex(pos);
            let hex = sampled.as_deref().unwrap_or("—");
            let swatch_color = sampled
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
            let loading = !failed
                && (self.preview_cef.is_none() || self.preview_wait.is_some());
            let detached = false;
            let mut content = div().relative().flex_1().min_h(px(0.));
            if !failed
                && !loading
                && let Some(cef_surface) = self.render_cef_preview_surface(preview_rect, cx)
            {
                content = content.child(cef_surface);
            }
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
                .child(if self.preview_stale() { "Preview (out of date)" } else { "Preview" });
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
            bar = bar.child(crate::ui::close_button_with_tip("close-preview", "Close preview (Esc)", cx)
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
            if let Some(menu) = self.render_tool_menu(window, cx) {
                root = root.child(menu);
            }
        }
        if !self.panels_hidden {
            root = root.child(self.render_dock(window, cx));
        } else {
            let inset = tool_strip_inset(self.show_rulers);
            root = root.child(
                div()
                    .id("restore-panels-float")
                    .absolute()
                    .left(px(inset))
                    .top(px(TOP as f32 + inset))
                    .occlude()
                    .cursor(CursorStyle::Arrow)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        crate::ui::button("restore-panels", "Show panels", cx)
                            .shadow(crate::theme::tokens(cx).shadow_2())
                            .tooltip(crate::ui::tip(actions::action_tooltip(
                                "hidePanels",
                                "Show panels",
                            )))
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.panels_hidden = false;
                                window.focus(&s.focus);
                                cx.notify();
                            })),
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
        let root = if let Some(pointer) = self.artwork_drag_pointer() {
            let root = root.child(gpui::canvas(
                |_, _, _| (),
                move |_, _, window, _| window.set_window_cursor_style(pointer.native()),
            ).absolute().size_0());
            if let artwork_transform::Pointer::Rotate(angle) = pointer {
                self.custom_cursor_painted.set(true);
                root.child(artwork_transform::rotation_pointer(window.mouse_position(), angle))
            } else {
                root
            }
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

#[derive(Clone, Copy)]
enum CustomCanvasCursor {
    ToolIcon(&'static str),
    Rotate(f64),
}

struct HoveredHitboxOverlay {
    hitbox: Rc<RefCell<Option<Hitbox>>>,
    painted: Rc<Cell<bool>>,
    child: AnyElement,
}

impl HoveredHitboxOverlay {
    fn new(
        hitbox: Rc<RefCell<Option<Hitbox>>>,
        painted: Rc<Cell<bool>>,
        child: AnyElement,
    ) -> Self {
        Self {
            hitbox,
            painted,
            child,
        }
    }
}

impl IntoElement for HoveredHitboxOverlay {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl gpui::Element for HoveredHitboxOverlay {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.hitbox.borrow().as_ref().is_some_and(|h| h.is_hovered(window)) {
            self.painted.set(true);
            self.child.paint(window, cx);
        }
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
mod logo_library;
mod boundary_layout;
mod canvas_edit;
mod canvas_items;
mod canvas_pane;
mod preview_cef;
mod canvas_worker;
mod canvas_overlay;
mod chrome;
mod clipboard;
pub(super) mod code_drawer;
mod code_targets;
mod dock;
mod files;
mod gestures;
mod input_router;
mod undo_router;
mod scene_quad;
mod snap_solver;
mod grid;
mod identity_review;
mod mcp_bridge;
mod imports;
mod inline_text;
mod insert;
mod vector_draw;
mod vector_boolean;
mod starter_blocks;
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
mod property_typography;
mod property_grid;
mod property_stack;
mod property_ratio;
mod property_pivot;
mod property_photo;
mod property_fill_overlay;
mod property_mask;
#[cfg(test)]
mod headless_harness;
mod property_stroke;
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

fn tool_strip_inset(show_rulers: bool) -> f32 {
    crate::theme::SPACE_4 + if show_rulers { 20. } else { 0. }
}

fn tool_flyout_left(show_rulers: bool) -> f32 {
    tool_strip_inset(show_rulers) + 44. + crate::theme::SPACE_3
}

fn tool_flyout_top(
    base_top: f32,
    scroll_offset_y: f32,
    menu_height: f32,
    viewport_height: f32,
) -> f32 {
    let min_top = TOP as f32 + 8.;
    let max_top =
        (viewport_height - menu_height - crate::theme::STATUS_BAR_HEIGHT - 8.).max(min_top);
    (base_top + scroll_offset_y).clamp(min_top, max_top)
}

fn chrome_color(light: u32, cx: &App) -> Rgba {
    let t = crate::theme::tokens(cx);
    match light {
        0xffffff => t.surface,
        0xf5f5f5 => t.background,
        0xf0f0f0 => t.surface_muted,
        0xe6e6e6 | 0xe0e0e0 | 0xe9e9e9 => t.surface_sunken,
        0xd4d4d4 => t.border,
        0xd9d9d9 => t.border_soft,
        0x999999 | 0xb3b3b3 => t.faint,
        0x666666 => t.muted,
        0x1e1e1e | 0x222222 => t.text,
        0x9a2424 => t.danger,
        0xffeeee => t.danger_tint,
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
    use uuid::Uuid;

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
        let element = &project.page(page_id).unwrap().base_size().elements()[0];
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
        also_changed.pages[1].sizes[0].legacy_elements_mut()[0].rect.y += 1.;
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
    fn source_only_untagged_embed_keeps_dependent_canvas_fresh() {
        let (mut project, pages) = two_page_project();
        let target = project.page(pages[0]).unwrap().clone();
        let path = desegnos_core::page_file(&target);
        let parent = &mut project.pages.iter_mut().find(|page| page.id == pages[1]).unwrap().sizes[0];
        parent.replace_legacy_elements(Default::default());
        parent.replace_file_code(Some(desegnos_core::PageCode {
            html: format!(r#"<iframe src="./{path}?from=preview#artwork"></iframe>"#),
            css: String::new(),
            js: String::new(),
        }.into()));
        assert!(super::page_canvas_has_dependants(&project, &target));
        let command = move_first_box(&project, target.id);
        let preview = project.apply(project.revision, command).unwrap();
        assert!(!page_local_preview(&project, &preview, target.id, false));
        let parent = &mut project.pages.iter_mut().find(|page| page.id == pages[1]).unwrap().sizes[0];
        parent.code_mut().unwrap().html = format!(r#"<iframe src="https://example.invalid/{path}"></iframe><!-- <iframe src="{path}"></iframe> -->"#);
        assert!(!super::page_canvas_has_dependants(&project, &target));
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
        project.pages[1].sizes[0].legacy_elements_mut().push(embed);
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

        let sample_gif = || {
            desegnos_core::PictureData::from_bytes("image/gif", b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec()).unwrap()
        };
        let (mut pictured_elsewhere, pages) = two_page_project();
        pictured_elsewhere
            .pictures
            .insert(Uuid::new_v4(), sample_gif());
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
            .insert(picture, sample_gif());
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
        pictured_here.pages[0].sizes[0].legacy_elements_mut().push(image);
        let command = move_first_box(&pictured_here, pages[0]);
        let preview = pictured_here
            .apply(pictured_here.revision, command)
            .unwrap();
        assert!(page_local_preview(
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
            .insert(picture, sample_gif());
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
        embedded_picture.pages[1].sizes[0].legacy_elements_mut().push(image);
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
        embedded_picture.pages[0].sizes[0].legacy_elements_mut().push(embed);
        let command = move_first_box(&embedded_picture, pages[0]);
        let preview = embedded_picture
            .apply(embedded_picture.revision, command)
            .unwrap();
        assert!(page_local_preview(
            &embedded_picture,
            &preview,
            pages[0],
            false
        ));
        assert!(super::page_uses_scaled_pictures(
            &preview,
            preview.page(pages[0]).unwrap()
        ));

        let (mut with_identity, pages) = two_page_project();
        with_identity.imported_identity = Some(desegnos_core::ImportedIdentity {
            source_name: "brand.zip".into(),
            source_sha256: "b".repeat(64),
            summary: "Brand".into(),
            assets: vec![],
            photos: vec![],
            content: vec![],
            pages: vec![],
        });
        let command = move_first_box(&with_identity, pages[0]);
        let preview = with_identity
            .apply(with_identity.revision, command)
            .unwrap();
        assert!(page_local_preview(
            &with_identity,
            &preview,
            pages[0],
            false
        ));
        let mut changed_identity = preview.clone();
        changed_identity.imported_identity.as_mut().unwrap().summary = "Changed".into();
        assert!(!page_local_preview(
            &with_identity,
            &changed_identity,
            pages[0],
            false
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
        assert_eq!(project.pages[0].sizes[0].elements()[0].rect.x, 10.);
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
        let mut hits = Vec::new();
        AppView::build_layout_hits(&project, page, &page.sizes, &mut hits, |_| {});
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
    }

    #[test]
    fn stack_hit_bounds_update_without_building_svg_surfaces() {
        let mut project = Project::untitled(
            "Stack Gap CEF".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].x = 0.;
        project.pages[0].sizes[0].y = 0.;
        let size_id = project.pages[0].sizes[0].id;

        let mut stack = empty_element(
            ElementKind::Box,
            Rect {
                x: 20.,
                y: 20.,
                width: 300.,
                height: 100.,
            },
        );
        stack.layout = desegnos_core::ElementLayout::Stack {
            direction: desegnos_core::StackDirection::Row,
            gap: 8.,
            padding: 0.,
            align: desegnos_core::StackAlign::Start,
            justify: desegnos_core::StackJustify::Start,
            wrap: false,
        };
        let stack_id = stack.id;
        let child1 = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.,
                y: 0.,
                width: 90.,
                height: 50.,
            },
        );
        let child2 = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.,
                y: 0.,
                width: 90.,
                height: 50.,
            },
        );
        let child2_id = child2.id;
        stack.children = vec![child1, child2];
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![stack],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();

        let mut hits = Vec::new();
        AppView::build_layout_hits(&project, &project.pages[0], &project.pages[0].sizes, &mut hits, |_| {});
        let initial_x = hits
            .iter()
            .find(|h| h.element.id == child2_id)
            .unwrap()
            .rect
            .x;
        assert_eq!(initial_x, 118.);

        let edited = project
            .apply(
                project.revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![desegnos_core::ElementPatch {
                        id: stack_id,
                        layout: Some(desegnos_core::ElementLayout::Stack {
                            direction: desegnos_core::StackDirection::Row,
                            gap: 16.,
                            padding: 0.,
                            align: desegnos_core::StackAlign::Start,
                            justify: desegnos_core::StackJustify::Start,
                            wrap: false,
                        }),
                        ..desegnos_core::ElementPatch::default()
                    }],
                },
            )
            .unwrap();
        let mut edited_hits = Vec::new();
        AppView::build_layout_hits(&edited, &edited.pages[0], &edited.pages[0].sizes, &mut edited_hits, |_| {});
        let updated_x = edited_hits
            .iter()
            .find(|h| h.element.id == child2_id)
            .unwrap()
            .rect
            .x;
        assert_eq!(updated_x, 126.);
    }

    #[test]
    fn tool_flyout_top_tracks_scroll_offset_and_clamps_to_viewport() {
        let base_top =
            super::TOP as f32 + 20. + crate::theme::SPACE_4 + crate::theme::SPACE_2 + 136.;
        let menu_height = 97.;
        let min_top = super::TOP as f32 + 8.;

        assert_eq!(
            super::tool_flyout_top(base_top, 0., menu_height, 900.),
            base_top
        );

        assert_eq!(
            super::tool_flyout_top(base_top, -64., menu_height, 900.),
            base_top - 64.
        );

        assert_eq!(
            super::tool_flyout_top(base_top, -500., menu_height, 900.),
            min_top
        );

        let short_viewport = 260.;
        let expected_max =
            (short_viewport - menu_height - crate::theme::STATUS_BAR_HEIGHT - 8.).max(min_top);
        assert_eq!(
            super::tool_flyout_top(base_top, 0., menu_height, short_viewport),
            expected_max
        );
    }
}
