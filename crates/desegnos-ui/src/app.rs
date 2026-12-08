//! Native Desegnos frontend. The existing native service owns project changes.
use crate::{
    backend::Backend,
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
const LEFT: f64 = 0.;
const RIGHT: f64 = 264.;
/// The reference app's canvas starts after the tool strip's 8px margin, 44px card and 6px
/// gap, so a blank canvas opens with the world origin clear of the floating card.
const EMPTY_CAMERA_X: f64 = crate::theme::SPACE_4 as f64 + 44. + crate::theme::SPACE_3 as f64;
const TOP: f64 = crate::theme::APP_BAR_HEIGHT as f64;
/// A boundary's label sits in screen pixels above its top-left corner, one box this tall.
const BOUNDARY_LABEL_HEIGHT: f64 = 22.;
/// The first-page canvas action keeps a stable size, so centring it needs no second layout.
const FIRST_PAGE_ACTION_WIDTH: f32 = 104.;
#[derive(Clone)]
struct Surface {
    page: Uuid,
    size: Uuid,
    rect: Rect,
    svg: Arc<str>,
}
#[derive(Clone)]
struct Hit {
    page: Uuid,
    size: Uuid,
    element: Element,
    rect: Rect,
    parent: Option<Uuid>,
    index: usize,
    painted: bool,
    editable: bool,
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
/// The Layers tree row a selection made on the canvas should bring into view.
#[derive(Clone, Copy, PartialEq)]
enum LayerReveal {
    Element(Uuid),
    /// A page boundary, by its page size.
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
/// The request tool's inline draft: what it targets and the area drawn for it.
#[derive(Clone)]
struct RequestDraft {
    targets: Vec<desegnos_core::RequestTarget>,
    area: Option<desegnos_core::RequestArea>,
}
/// Text typed on the canvas; it becomes a layer, sized to its text, when committed.
#[derive(Clone)]
struct TextDraft {
    page: Uuid,
    size: Uuid,
    /// The boundary's origin, so the draft's world box becomes element-local on commit.
    origin: (f64, f64),
    /// The click point, or the dragged box, in world coordinates.
    rect: Rect,
    /// A click hugs its text horizontally; a dragged box keeps the width it was drawn at.
    hugs: bool,
    /// The Input holding the typed text.
    field: String,
}
struct Pending {
    command: String,
    args: Value,
    project: Option<Uuid>,
    started: Instant,
    preview: Option<u64>,
    reply: Receiver<Result<Value, Value>>,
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
    /// When a toast's 4 s ran out: it fades out from here, then the row is dropped.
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

/// One rasterised piece of a boundary: generation, page, size, resolution level and tile
/// position, so a zoom or a changed surface retires its tiles.
type TileKey = (u64, Uuid, Uuid, i32, i32, i32);

pub struct AppView {
    session: Session,
    display_project: Option<Project>,
    hits: Vec<Hit>,
    /// The root layer under the pointer, which the canvas outlines at half strength as React's
    /// `:hover` rule does.
    hovered_layer: Option<(Uuid, Uuid, Uuid)>,
    /// The canvas bounds from the last frame, so a pointer over the panels clears the hover.
    canvas_bounds: Cell<(f64, f64, f64, f64)>,
    surfaces: Vec<Surface>,
    tiles: BTreeMap<TileKey, Arc<RenderImage>>,
    /// Bumped whenever the surfaces change, so stale tiles fall out of the map and their
    /// textures are freed instead of accumulating.
    tile_generation: u64,
    camera: [f64; 3],
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: BTreeSet<(Uuid, Uuid, Uuid)>,
    selected_items: BTreeSet<CanvasItem>,
    collapsed_layers: BTreeSet<Uuid>,
    /// The Layers tree's scroll, so a selection made elsewhere can bring its row into view.
    layers_scroll: ScrollHandle,
    /// The row the tree still owes a scroll reveal, and where that row painted this frame.
    layers_reveal: Option<LayerReveal>,
    layers_reveal_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The layers selection as of the tree's last frame, so a change can ask for a reveal.
    layers_selection: Option<LayerReveal>,
    /// The layer row keyboard navigation moves from, as React's focused row does.
    layers_cursor: Option<Uuid>,
    /// Focus for the layer rows, so their arrow keys are handled before the editor's.
    layers_focus: FocusHandle,
    tool: &'static str,
    boundary_kind: &'static str,
    tool_menu: Option<(&'static str, f32)>,
    edit_all_sizes: bool,
    focus_text: bool,
    focus_name: bool,
    request_shape: &'static str,
    polygon_points: Vec<desegnos_core::RequestPoint>,
    request_cursor: Option<desegnos_core::RequestPoint>,
    paint_format: bool,
    play: Option<play::Play>,
    hold_pan: bool,
    hold_zoom: bool,
    panels_hidden: bool,
    dock_layout: dock::Layout,
    dock_drag: Option<dock::Resize>,
    minimap_preference: &'static str,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
    pointer_start: Option<desegnos_core::PointerSource>,
    drag: Option<Drag>,
    focus: FocusHandle,
    /// The empty Blank canvas's first-page action, reachable with Tab before it is clicked.
    first_page_focus: FocusHandle,
    /// The Home page's keyboard focus handles, by control, so Tab keeps its place.
    start_focus: BTreeMap<String, FocusHandle>,
    web: Option<browser::BrowserView>,
    #[cfg(target_os = "linux")]
    canvas_web: canvas_pane::CanvasState,
    #[cfg(target_os = "linux")]
    canvas_guides: canvas_overlay::Guides,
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
    /// The raise each notice's entrance fade is keyed by: a notice keeps its fade while it stays
    /// up and gets a new one when it is raised again after being cleared.
    notice_fades: BTreeMap<u64, u64>,
    next_fade: u64,
    dismissed_recovery: BTreeSet<String>,
    /// Opening a project that holds unsaved work from an earlier session, as React's recovery
    /// banner shows: the project id and file path it offers to recover or replace.
    pending_recovery: Option<(String, String)>,
    /// The recovery banner's "Discard recovered changes?" step.
    recovery_confirm: bool,
    /// The start page's "Discard recovered changes?" step: the recovery rows it would
    /// discard, one for a row's own confirmation or all of them for the bulk action.
    start_discard: Option<Vec<String>>,
    palette_active: Option<String>,
    /// The open each palette entrance fade is keyed by: it advances on every open.
    palette_opens: u64,
    palette_open: bool,
    recent_commands: Vec<String>,
    preview_epoch: u64,
    needs_fit: bool,
    backend: Backend,
    pending: Vec<Pending>,
    workspace: Value,
    cache: BTreeMap<String, Value>,
    /// The export folder chosen for each project, by project id, from the app settings;
    /// a project without one exports to Documents/Desegnos.
    export_folders: BTreeMap<String, String>,
    home: bool,
    panel: Option<&'static str>,
    /// The Menu button's painted bounds, so its dropdown lands under it.
    menu_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The painted width of the menu panel, so a submenu opens past its right edge.
    menu_width: Rc<Cell<Pixels>>,
    /// The menu's open submenu, by entry id.
    menu_sub: Option<String>,
    /// The keyboard-highlighted row in the menu level on screen.
    menu_active: Option<String>,
    /// The type-ahead text and when its last key arrived, so a pause starts a new search.
    menu_search: String,
    menu_search_at: Instant,
    /// The Menu button, which takes the keyboard when the menu opens or closes.
    menu_focus: FocusHandle,
    modal: Option<Modal>,
    /// The save the backend is waiting on: React's save-conflict notice, shown in the banner
    /// place rather than a dialog (`src/SaveConflict.tsx`).
    save_conflict: Option<Value>,
    /// The grid settings form's draft: every control edits it, and only `Save grid settings`
    /// writes it to the project. Reset whenever the surface opens.
    grid_draft: Option<grid::GridDraft>,
    fields: Fields,
    property_fields: property_fields::PropertyFields,
    native_queue: VecDeque<(String, Value, Option<Uuid>)>,
    native_busy: bool,
    last_poll: Instant,
    last_autosave: Instant,
    job_started: BTreeMap<Uuid, Instant>,
    preview_url: Option<String>,
    preview_wait: Option<Instant>,
    /// The open preview timed out, so its page stays hidden under a Retry button.
    preview_failed: bool,
    /// The page the open preview rendered and the project revision it was generated from,
    /// so the bar can say when the project has moved past it and regenerate it.
    preview_page: Option<Uuid>,
    preview_revision: Option<u64>,
    import_images: BTreeMap<String, Arc<Image>>,
    asset_thumbnails: BTreeMap<Uuid, Option<Arc<Image>>>,
    asset_loading: usize,
    inline_text: Option<(Uuid, Uuid, Uuid)>,
    text_draft: Option<TextDraft>,
    request_draft: Option<RequestDraft>,
    width_preview: Option<(Uuid, Uuid, u32)>,
    width_slider: Option<responsive::WidthSlider>,
    allow_close: bool,
    usage: usage::Usage,
    usage_flushed: Instant,
    grouping: bool,
    history_group: usize,
    redo_group: usize,
    context_menu: Option<Point<Pixels>>,
    /// The context menu's entries, one focus handle each, in the reference menu's order.
    context_handles: [FocusHandle; 11],
    /// The letters typed so far in the context menu, with the time of the last one.
    context_search: (String, Option<Instant>),
    /// The inline linked-or-independent choice Ctrl+Shift+V opens at the pointer.
    paste_choice: Option<paste::PasteChoice>,
    /// The saved plain-paste choice, loaded from the app settings; unset means Unlinked.
    paste_default: Option<paste::PasteMode>,
    /// How many pastes have followed the last copy; each one steps the copies 16px further.
    paste_count: usize,
    fill_picker: Option<Entity<gpui_component::color_picker::ColorPickerState>>,
    layer_field: Option<(Uuid, Uuid, Uuid)>,
    /// The layer context menu's own focus, so its keys come before the tree's.
    layer_menu_focus: FocusHandle,
    /// What held the keyboard when the layer menu opened, restored when it closes.
    layer_menu_return: Option<FocusHandle>,
    layer_handles: [FocusHandle; 8],
    reference_handles: [FocusHandle; 4],
    brief_handles: [FocusHandle; 4],
    reference_resize: Option<(desegnos_core::ReferenceItem, i8, i8)>,
    minimap_drag: bool,
    /// The canvas dot grid's bitmap, rebuilt only when its size, step or colour changes.
    grid_image: Rc<RefCell<Option<grid::GridImage>>>,
}
/// The export panel fills in Documents/Desegnos for a project with no remembered folder, as the
/// Tauri app did, so the first export needs no folder choice. Without a configured Documents
/// directory it falls back to ~/Documents.
fn default_export_path() -> Option<String> {
    dirs::document_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Documents")))
        .map(|documents| documents.join("Desegnos").to_string_lossy().into_owned())
}

impl AppView {
    pub fn new(backend: Backend, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = Self {
            session: Session::new(Project::blank("Untitled".into(), Appearance::Light).unwrap())
                .unwrap(),
            display_project: None,
            hits: vec![],
            hovered_layer: None,
            canvas_bounds: Cell::default(),
            surfaces: vec![],
            tiles: BTreeMap::new(),
            tile_generation: 0,
            // A blank project has nothing to frame: 100%, with the world origin where the
            // React canvas begins, clear of the tool strip.
            camera: [EMPTY_CAMERA_X, TOP, 1.],
            selected: None,
            additional: BTreeSet::new(),
            selected_items: BTreeSet::new(),
            collapsed_layers: BTreeSet::new(),
            layers_scroll: ScrollHandle::default(),
            layers_reveal: None,
            layers_reveal_bounds: Rc::default(),
            layers_selection: None,
            layers_cursor: None,
            layers_focus: cx.focus_handle(),
            tool: "select",
            boundary_kind: "page",
            tool_menu: None,
            edit_all_sizes: false,
            focus_text: false,
            focus_name: false,
            request_shape: "pick",
            polygon_points: vec![],
            request_cursor: None,
            paint_format: false,
            play: None,
            hold_pan: false,
            hold_zoom: false,
            panels_hidden: false,
            dock_layout: dock::Layout::default(),
            dock_drag: None,
            minimap_preference: "auto",
            boundary: None,
            reference: None,
            pointer: None,
            pointer_start: None,
            drag: None,
            focus: cx.focus_handle(),
            first_page_focus: cx.focus_handle().tab_stop(true),
            start_focus: BTreeMap::new(),
            web: None,
            #[cfg(target_os = "linux")]
            canvas_web: Default::default(),
            #[cfg(target_os = "linux")]
            canvas_guides: Default::default(),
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
            menu_bounds: Rc::new(Cell::new(Bounds::default())),
            menu_width: Rc::new(Cell::new(px(220.))),
            menu_sub: None,
            menu_active: None,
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
            preview_url: None,
            preview_wait: None,
            preview_failed: false,
            preview_page: None,
            preview_revision: None,
            import_images: BTreeMap::new(),
            asset_thumbnails: BTreeMap::new(),
            asset_loading: 0,
            inline_text: None,
            text_draft: None,
            request_draft: None,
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
        };
        app.usage.start(usage::now_ms());
        AppView::bind_palette_edges(cx);
        window.focus(&app.focus);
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
                    #[cfg(target_os = "linux")]
                    {
                        app.canvas_web = Default::default();
                    }
                    app.import_web = None;
                    crate::platform::sync_browser();
                    true
                })
                .unwrap_or(true)
        });
        cx.spawn_in(window, async move |entity, cx| {
            loop {
                Timer::after(Duration::from_millis(8)).await;
                crate::platform::pump_browser();
                if entity
                    .update_in(cx, |app, _window, cx| {
                        #[cfg(target_os = "linux")]
                        app.handle_canvas_browser(_window, cx);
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
        self.invoke(
            "edit_project",
            json!({"revision":self.session.project().revision,"command":command}),
            cx,
        );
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
    /// The open preview was generated before the project's latest revision.
    fn preview_stale(&self) -> bool {
        self.preview_url.is_some()
            && self
                .preview_revision
                .is_some_and(|revision| revision != self.session.project().revision)
    }
    /// Regenerates the open preview in place, keeping a playing preview playing.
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
        // A later prepare_export reply belongs to the dismissed request and must not reopen it.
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
    /// The overlay's window edges, as `.preview-overlay { inset: 12px }` sits inside the
    /// reference app's canvas, which starts after the tool strip's 8px, 44px and 6px.
    fn preview_overlay(&self, window: &Window) -> (f64, f64, f64, f64) {
        let left = if self.panels_hidden {
            12.
        } else {
            f64::from(crate::theme::SPACE_4) + 44. + f64::from(crate::theme::SPACE_3) + 12.
        };
        (
            left,
            TOP + 12.,
            f64::from(window.viewport_size().width) - self.right_inset() - 12.,
            f64::from(window.viewport_size().height)
                - f64::from(crate::theme::STATUS_BAR_HEIGHT)
                - 12.,
        )
    }
    /// The native preview page fills the overlay's content area, inside its border and
    /// below its bar: 3px padding, a 28px control and a 1px rule.
    fn preview_bounds(&self, window: &Window) -> wry::Rect {
        const BAR: f64 = crate::theme::CONTROL_MD as f64 + 7.;
        let (left, top, right, bottom) = self.preview_overlay(window);
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(left + 1., top + BAR + 1.).into(),
            size: wry::dpi::LogicalSize::new(
                (right - left - 2.).max(100.),
                (bottom - top - BAR - 2.).max(100.),
            )
            .into(),
        }
    }
    fn canvas_project(&self) -> &Project {
        self.display_project
            .as_ref()
            .unwrap_or_else(|| self.session.project())
    }
    fn refresh(&mut self) {
        self.display_project = None;
        let project = self
            .width_preview
            .and_then(|(page, size, width)| {
                responsive::preview(self.session.project(), page, size, width)
            })
            .unwrap_or_else(|| self.session.project().clone());
        self.refresh_canvas(&project);
        if self.width_preview.is_some() {
            self.display_project = Some(project);
        }
    }
    fn refresh_canvas(&mut self, project: &Project) {
        self.hits.clear();
        // The repaint drops the old generation's tiles, and their GPU textures, itself.
        self.tile_generation += 1;
        self.surfaces.clear();
        fn walk(
            elements: &[Element],
            page: Uuid,
            size: Uuid,
            origin: (f64, f64),
            ancestry: (usize, Option<Uuid>, bool, bool),
            out: &mut Vec<Hit>,
        ) {
            for (index, e) in elements.iter().enumerate() {
                let painted = ancestry.2 && e.visible;
                let editable = ancestry.3 && !e.locked && painted;
                let rect = Rect {
                    x: origin.0 + e.rect.x,
                    y: origin.1 + e.rect.y,
                    ..e.rect
                };
                out.push(Hit {
                    page,
                    size,
                    element: e.clone(),
                    rect,
                    parent: ancestry.1,
                    index,
                    painted,
                    editable,
                });
                walk(
                    &e.children,
                    page,
                    size,
                    (rect.x, rect.y),
                    (ancestry.0 + 1, Some(e.id), painted, editable),
                    out,
                );
            }
        }
        for page in &project.pages {
            for size in &page.sizes {
                let mut elements = desegnos_core::resolve_for_size(project, page, size.id);
                self.play_elements(project, page.id, &mut elements);
                if let Ok(snapshot) = desegnos_core::canvas_snapshot_for_elements(
                    project,
                    page.id,
                    size.id,
                    elements.clone(),
                ) {
                    self.surfaces.push(Surface {
                        page: page.id,
                        size: size.id,
                        rect: Rect {
                            x: size.x,
                            y: size.y,
                            width: size.width as f64,
                            height: size.height as f64,
                        },
                        svg: Arc::from(snapshot.svg),
                    });
                    let start = self.hits.len();
                    walk(
                        &elements,
                        page.id,
                        size.id,
                        (size.x, size.y),
                        (0, None, true, true),
                        &mut self.hits,
                    );
                    for hit in &mut self.hits[start..] {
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
        }
        for item in &project.reference {
            if matches!(item.kind, desegnos_core::ReferenceKind::Element { .. })
                && let Ok(snapshot) = desegnos_core::reference_canvas_snapshot(project, item.id)
            {
                self.surfaces.push(Surface {
                    page: item.id,
                    size: Uuid::nil(),
                    rect: item.rect,
                    svg: Arc::from(snapshot.svg),
                });
            }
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
        // React frames its boundary rows and every reference item, not the pages alone.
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
            // Nothing to frame: the React canvas starts every empty project at 100%.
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
                !(self.workspace["canGenerateFromBrief"] == true
                    || self
                        .session
                        .project()
                        .requests
                        .iter()
                        .any(|r| !r.text.trim().is_empty()))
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

    /// The floating tool card from `src/EditorTools.tsx`.
    pub(super) fn render_tool_strip(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let shape = self.active_shape();
        let max_height = f64::from(window.viewport_size().height)
            - TOP
            - crate::theme::STATUS_BAR_HEIGHT as f64
            - 16.;
        let mut card = div()
            .id("tool-strip")
            .absolute()
            .left(px(crate::theme::SPACE_4))
            .top(px(TOP as f32 + crate::theme::SPACE_4))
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

    /// The shape, boundary and request flyouts, anchored to their tool slot.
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
            div()
                .id("tool-menu-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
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

    /// The canvas cursor for the active tool, held keys and drag, following the reference
    /// app's `.project-canvas` rules: panning and Space win over every armed tool.
    fn canvas_cursor(&self) -> CursorStyle {
        if self.hold_pan || self.drag.as_ref().is_some_and(|d| d.pan) {
            return CursorStyle::ClosedHand;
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
        if e.modifiers.control {
            let before = self.camera[2];
            let after = (before * (f64::from(d.y) * 0.002).exp()).clamp(0.001, 4.);
            self.camera[0] = f64::from(e.position.x)
                - (f64::from(e.position.x) - self.camera[0]) * after / before;
            self.camera[1] = f64::from(e.position.y)
                - (f64::from(e.position.y) - self.camera[1]) * after / before;
            self.camera[2] = after;
        } else {
            self.camera[0] += f64::from(d.x);
            self.camera[1] += f64::from(d.y);
        }
        cx.notify();
    }
}
impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A Home control that opened a project leaves with the start page; the keyboard goes
        // to the editor, as the page does in React once the pressed button is gone.
        if !self.home
            && window
                .focused(cx)
                .is_some_and(|focused| self.start_focus.values().any(|h| *h == focused))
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
            // The saved preference arrives with the first workspace reply; until then the
            // editor opens light, as the reference app's initial state does.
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
        if self.needs_fit {
            self.fit(window);
            self.needs_fit = false;
        }
        if self.presenting() {
            #[cfg(target_os = "linux")]
            self.canvas_web.hide();
            return self.render_presentation(window, cx).into_any_element();
        }
        self.open_preview(window, cx);
        self.open_import_browser(window, cx);
        if self.home {
            #[cfg(target_os = "linux")]
            self.canvas_web.hide();
            return self.render_home(window, cx).into_any_element();
        }
        if let Some(web) = &self.web {
            let _ = web.set_bounds(self.preview_bounds(window));
        }
        let width = f64::from(window.viewport_size().width);
        let height = f64::from(window.viewport_size().height);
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.context_menu.take().is_some() {
                        cx.notify();
                    }
                }),
            )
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
        let canvas_width = (width - LEFT - self.right_inset()).max(100.);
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
        // The dot bed sits under every boundary and layer, as the reference app's canvas
        // background does; painted last it dotted the layers themselves.
        canvas = canvas.child(self.render_grid());
        // A fresh Blank canvas has no boundary to draw into, so offer the Layers panel's Add
        // page action here too. It disappears as soon as the project has a page or any other
        // canvas content, and never covers a drawing click or a held pan/zoom.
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
                // Enter and Space activate the focused action, but held repeats and modifier
                // combinations belong to the app's shortcuts.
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
        // React tints a boundary's label with the accent while the boundary is focused or one
        // of its layers is selected, and leaves it grey otherwise.
        let mut accent_labels: BTreeSet<(Uuid, Uuid)> = self.boundary.into_iter().collect();
        accent_labels.extend(self.selection().iter().map(|hit| (hit.page, hit.size)));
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
        #[cfg(target_os = "linux")]
        let web_artwork = self.sync_canvas_pane(window, cx);
        #[cfg(not(target_os = "linux"))]
        let web_artwork = None;
        for (image, rect) in self.visible_tiles(width, height, window, web_artwork) {
            canvas = canvas.child(
                img(image)
                    .absolute()
                    .left(px((x - LEFT + rect.x * z) as f32))
                    .top(px((y - TOP + rect.y * z) as f32))
                    .w(px((rect.width * z) as f32))
                    .h(px((rect.height * z) as f32)),
            );
        }
        let owning_boundary = self.drag.as_ref()
            .filter(|drag| drag.browser && !drag.pan && !drag.marquee && drag.item.is_none()
                && drag.resize.is_none() && drag.dx.abs() + drag.dy.abs() > 2.)
            .and_then(|drag| self.drag_target(drag))
            .map(|(page, size)| (page, size.id));
        // Each page boundary's outline paints over its content tiles; below them a cached tile
        // hid the edge, so a page smaller than one tile looked borderless.
        for p in &self.canvas_project().pages {
            for size in &p.sizes {
                let selected = owning_boundary.or(self.boundary) == Some((p.id, size.id));
                let (left, top) = (
                    (x - LEFT + size.x * z) as f32,
                    (y - TOP + size.y * z) as f32,
                );
                let (w, h) = (
                    (size.width as f64 * z) as f32,
                    (size.height as f64 * z) as f32,
                );
                // React strokes the page edge with a 1px outside shadow, so it sits just
                // outside the page rectangle. A border paints inside its box, so the box is
                // grown by 1px on every side to put the stroke where React's shadow is.
                canvas = canvas.child(
                    div()
                        .absolute()
                        .left(px(left - 1.))
                        .top(px(top - 1.))
                        .w(px(w + 2.))
                        .h(px(h + 2.))
                        .border_1()
                        .border_color(chrome_color(0xe6e6e6, cx)),
                );
                // React's selected ring is a 1px outline offset 2px outside the page, in
                // screen pixels, so the accent never covers page content. A border paints
                // inside its box, so the box spans offset plus width: 3px to 2px outside.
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
                && d.resize.is_none()
                && d.dx.abs() + d.dy.abs() > 2.
        }) {
            let (_, guides) = self.drag_translation(drag);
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
        // React outlines the layer under the pointer at half strength, so the press target
        // reads without looking selected. Only a boundary's root layers answer, as React's
        // direct-child selector has it, and never while playing.
        let hovered = self.hovered_layer.and_then(|(page, element, size)| {
            self.hits
                .iter()
                .find(|h| h.page == page && h.element.id == element && h.size == size)
        });
        if self.play.is_none()
            && let Some(h) = hovered
        {
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px((x - LEFT + h.rect.x * z) as f32))
                    .top(px((y - TOP + h.rect.y * z) as f32))
                    .w(px((h.rect.width * z) as f32))
                    .h(px((h.rect.height * z) as f32))
                    .border_1()
                    .border_color(rgba(0x0d99ff8c)),
            );
        }
        // React outlines a sole canvas item; a multi-selection shows only the union box and
        // its handles, counting reference items and pointers as well as layers.
        let outlines = self.selection();
        let items = self.selection_layer_count()
            + self
                .selected_items
                .iter()
                .filter(|item| matches!(item, CanvasItem::Reference(_) | CanvasItem::Pointer(_)))
                .count();
        if items <= 1 {
            for h in outlines {
                canvas = canvas.child(
                    div()
                        .absolute()
                        .left(px((x - LEFT + h.rect.x * z) as f32))
                        .top(px((y - TOP + h.rect.y * z) as f32))
                        .w(px((h.rect.width * z) as f32))
                        .h(px((h.rect.height * z) as f32))
                        .border_1()
                        .border_color(rgb(0x0d99ff)),
                );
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
        // A boundary being drawn is labelled with its kind and live size, as React's draft
        // label is.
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
        canvas = canvas
            .child(self.render_canvas_items(window, cx))
            .child(self.render_requests(cx))
            .child(self.render_selection_chrome(window, cx));
        if let Some(editor) = self.request_draft_editor(window, cx) {
            canvas = canvas.child(editor);
        }
        root = root.child(canvas);
        if self.preview_open() {
            let t = crate::theme::tokens(cx);
            let (left, top, right, bottom) = self.preview_overlay(window);
            // The frame only shows once the page reports ready, as React hides its iframe
            // until then and offers Retry if that never happens.
            let failed = self.preview_failed;
            let loading = !failed && (self.web.is_none() || self.preview_wait.is_some());
            // A Wayland preview is a separate native top-level window. Only its controls bar
            // belongs to the editor; painting the full overlay would leave a blank panel
            // underneath the detached window.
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
            let mut bar = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .px(px(crate::theme::SPACE_2))
                .py(px(3.))
                .border_b_1()
                .border_color(t.border_soft)
                .bg(t.surface)
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .child("Preview"),
                );
            if self.preview_stale() {
                bar = bar.child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.warning)
                        .child("Preview is out of date"),
                );
            }
            bar = bar.child(div().flex_1());
            if self.preview_stale() {
                bar = bar.child(self.button(
                    "refresh-preview",
                    "Refresh",
                    |s, _, cx| s.refresh_preview(cx),
                    cx,
                ));
            }
            bar = bar.child(self.button(
                "close-preview",
                "Close (Esc)",
                |s, _, cx| s.dismiss_preview(cx),
                cx,
            ));
            let frame = if detached && !loading && !failed {
                div()
                    .absolute()
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .w(px(460.))
                    .overflow_hidden()
                    .rounded(px(crate::theme::RADIUS_LG))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .shadow(t.shadow_2())
                    .child(bar)
            } else {
                div()
                    .absolute()
                    .left(px(left as f32))
                    .top(px(top as f32))
                    .right(px((width - right) as f32))
                    .bottom(px((height - bottom) as f32))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(px(crate::theme::RADIUS_LG))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .shadow(t.shadow_2())
                    .child(bar)
                    .child(content)
            };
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
        root = root.child(self.render_activity(cx));
        let mut root = root.child(self.render_status(cx));
        if let Some(menu) = self.render_context_menu(window, cx) {
            root = root.child(menu);
        }
        root = root.child(self.render_layer_menu(window, cx));
        // History and Export live in the dock, so the floating panel surface stays closed for
        // them while every other panel still opens over the canvas.
        let dock_panel = self
            .panel
            .filter(|panel| matches!(*panel, "history" | "export"));
        if dock_panel.is_some() {
            self.panel = None;
        }
        let root = self.render_overlay(div().size_full().child(root), window, cx);
        if dock_panel.is_some() {
            self.panel = dock_panel;
        }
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

/// The text size a new text layer starts with, by what its boundary ships as: the React canvas
/// gives a webpage 20, a slide 48, and an image 40, from the Text tool or the Insert panel.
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
#[cfg(target_os = "linux")]
mod canvas_document;
#[cfg(target_os = "linux")]
mod canvas_pane;
#[cfg(target_os = "linux")]
mod canvas_overlay;
mod canvas_tiles;
mod chrome;
mod clipboard;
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
mod property_request;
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
mod usage;
mod view;

/// The neutral editor palette follows appearance; project artwork retains its own colours.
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

