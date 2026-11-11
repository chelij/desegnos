//! Native Desegnos frontend. The existing native service owns project changes.
use crate::{
    backend::Backend,
    widgets::{FieldMode, Fields},
};
use desegnos_core::{
    Appearance, CanvasTemplate, Command, Element, ElementKind, ElementPatch, Project, Rect,
    Session, empty_element,
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
const LEFT: f64 = 48.;
const RIGHT: f64 = 264.;
const TOP: f64 = 84.;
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
    BoundaryResize(Uuid, desegnos_core::PageSize),
    Reference(desegnos_core::ReferenceItem),
    RequestArea(Uuid, desegnos_core::RequestArea),
    RequestResize(Uuid, desegnos_core::RequestArea, (i8, i8)),
    Draw(&'static str),
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CanvasItem {
    Reference(Uuid),
    Pointer(Uuid),
    Request(Uuid),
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
    reference_copies: Vec<desegnos_core::ReferenceItem>,
    toggle: Option<(Uuid, Uuid, Uuid)>,
    toggle_item: Option<CanvasItem>,
    resize: Option<(i8, i8)>,
    marquee: bool,
    pan: bool,
    zoom: bool,
    dx: f64,
    dy: f64,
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
    RenameProject,
    SaveConflict(Value),
    Quit,
    UpdateInstalled,
    CloseProject(String),
    GenerationReview,
    ExportReview,
    Confirm {
        title: String,
        command: String,
        args: Value,
    },
}
pub struct AppView {
    session: Session,
    display_project: Option<Project>,
    hits: Vec<Hit>,
    surfaces: Vec<Surface>,
    tiles: BTreeMap<(Uuid, Uuid, i32, i32, i32), Arc<Image>>,
    camera: [f64; 3],
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: BTreeSet<(Uuid, Uuid, Uuid)>,
    selected_items: BTreeSet<CanvasItem>,
    collapsed_layers: BTreeSet<Uuid>,
    tool: &'static str,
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
    minimap: bool,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
    pointer_start: Option<desegnos_core::PointerSource>,
    drag: Option<Drag>,
    focus: FocusHandle,
    web: Option<wry::WebView>,
    import_web: Option<wry::WebView>,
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
    dismissed_recovery: BTreeSet<String>,
    palette_active: Option<String>,
    recent_commands: Vec<String>,
    preview_epoch: u64,
    needs_fit: bool,
    backend: Backend,
    pending: Vec<Pending>,
    workspace: Value,
    cache: BTreeMap<String, Value>,
    home: bool,
    panel: Option<&'static str>,
    modal: Option<Modal>,
    fields: Fields,
    property_fields: property_fields::PropertyFields,
    native_queue: VecDeque<(String, Value, Option<Uuid>)>,
    native_busy: bool,
    last_poll: Instant,
    last_autosave: Instant,
    job_started: BTreeMap<Uuid, Instant>,
    preview_url: Option<String>,
    preview_wait: Option<Instant>,
    import_images: BTreeMap<String, Arc<Image>>,
    asset_thumbnails: BTreeMap<Uuid, Option<Arc<Image>>>,
    asset_loading: usize,
    inline_text: Option<(Uuid, Uuid, Uuid)>,
    width_preview: Option<(Uuid, Uuid, u32)>,
    width_slider: Option<responsive::WidthSlider>,
    allow_close: bool,
    usage: usage::Usage,
    usage_flushed: Instant,
    grouping: bool,
    history_group: usize,
    redo_group: usize,
    context_menu: Option<Point<Pixels>>,
    fill_picker: Option<Entity<gpui_component::color_picker::ColorPickerState>>,
    zoom_slider: Option<Entity<gpui_component::slider::SliderState>>,
    layer_field: Option<(Uuid, Uuid, Uuid)>,
    layer_handles: [FocusHandle; 4],
    reference_handles: [FocusHandle; 4],
    reference_resize: Option<(desegnos_core::ReferenceItem, i8, i8)>,
    minimap_drag: bool,
}
impl AppView {
    pub fn new(backend: Backend, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = Self {
            session: Session::new(Project::blank("Untitled".into(), Appearance::Light).unwrap())
                .unwrap(),
            display_project: None,
            hits: vec![],
            surfaces: vec![],
            tiles: BTreeMap::new(),
            camera: [80., 100., 0.5],
            selected: None,
            additional: BTreeSet::new(),
            selected_items: BTreeSet::new(),
            collapsed_layers: BTreeSet::new(),
            tool: "select",
            edit_all_sizes: false,
            focus_text: false,
            focus_name: false,
            request_shape: "rect",
            polygon_points: vec![],
            request_cursor: None,
            paint_format: false,
            play: None,
            hold_pan: false,
            hold_zoom: false,
            panels_hidden: false,
            dock_layout: dock::Layout::default(),
            dock_drag: None,
            minimap: false,
            boundary: None,
            reference: None,
            pointer: None,
            pointer_start: None,
            drag: None,
            focus: cx.focus_handle(),
            web: None,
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
            dismissed_recovery: BTreeSet::new(),
            palette_active: None,
            recent_commands: vec![],
            preview_epoch: 0,
            needs_fit: true,
            backend,
            pending: vec![],
            workspace: json!({}),
            cache: BTreeMap::new(),
            home: true,
            panel: None,
            modal: None,
            fields: Fields::default(),
            property_fields: property_fields::PropertyFields::default(),
            native_queue: VecDeque::new(),
            native_busy: false,
            last_poll: Instant::now(),
            last_autosave: Instant::now(),
            job_started: BTreeMap::new(),
            preview_url: None,
            preview_wait: None,
            import_images: BTreeMap::new(),
            asset_thumbnails: BTreeMap::new(),
            asset_loading: 0,
            inline_text: None,
            width_preview: None,
            width_slider: None,
            allow_close: false,
            usage: usage::Usage::default(),
            usage_flushed: Instant::now(),
            grouping: false,
            history_group: 0,
            redo_group: 0,
            context_menu: None,
            fill_picker: None,
            zoom_slider: None,
            layer_field: None,
            layer_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            reference_handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            reference_resize: None,
            minimap_drag: false,
        };
        app.usage.start(usage::now_ms());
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
                        app.modal = Some(Modal::Quit);
                        cx.notify();
                        return false;
                    }
                    app.web = None;
                    app.import_web = None;
                    crate::platform::sync_browser();
                    true
                })
                .unwrap_or(true)
        });
        cx.spawn(async move |entity, cx| {
            loop {
                Timer::after(Duration::from_millis(8)).await;
                crate::platform::pump_browser();
                if entity
                    .update(cx, |app, cx| {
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
        let pages = vec![page];
        self.invoke(
            "prepare_export",
            json!({"projectId":p.id,"revision":p.revision,"pageIds":pages,"preview":true}),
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
        self.native_queue
            .retain(|(name, args, _)| !(name == "prepare_export" && args["preview"] == true));
        self.cache.remove("playing-preview");
        self.web = None;
        self.preview_url = None;
        self.invoke("close_preview", json!({}), cx);
        cx.notify();
    }
    fn preview_bounds(&self, window: &Window) -> wry::Rect {
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(LEFT + 16., TOP + 48.).into(),
            size: wry::dpi::LogicalSize::new(
                (f64::from(window.viewport_size().width) - LEFT - self.right_inset() - 32.)
                    .max(100.),
                (f64::from(window.viewport_size().height) - TOP - 88.).max(100.),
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
        self.tiles.clear();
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
        for page in &self.session.project().pages {
            for s in &page.sizes {
                x0 = x0.min(s.x);
                y0 = y0.min(s.y);
                x1 = x1.max(s.x + s.width as f64);
                y1 = y1.max(s.y + s.height as f64);
            }
        }
        if x0.is_finite() {
            let w = (f64::from(window.viewport_size().width) - LEFT - self.right_inset() - 96.)
                .max(100.);
            let h = (f64::from(window.viewport_size().height) - TOP - 100.).max(100.);
            let z = (w / (x1 - x0)).min(h / (y1 - y0)).min(1.);
            self.camera = [LEFT + 48. - x0 * z, TOP + 56. - y0 * z, z];
        }
    }
    fn button(
        &self,
        id: &str,
        label: &str,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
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
            _ => false,
        };
        Button::new(SharedString::from(id.to_owned()))
            .disabled(disabled)
            .label(label.to_owned())
            .ghost()
            .small()
            .on_click(cx.listener(move |s, _, w, cx| action(s, w, cx)))
    }
}
impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = match self
            .cache
            .get("get_app_settings")
            .and_then(|v| v["editorTheme"].as_str())
        {
            Some("light") => gpui_component::ThemeMode::Light,
            Some("dark") => gpui_component::ThemeMode::Dark,
            _ => window.appearance().into(),
        };
        if gpui_component::Theme::global(cx).mode != mode {
            gpui_component::Theme::change(mode, Some(window), cx);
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
            return self.render_presentation(window, cx).into_any_element();
        }
        self.open_preview(window, cx);
        self.open_import_browser(window, cx);
        if self.home {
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
            .font_family("Liberation Sans")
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
                cx.listener(|s, _, _, cx| {
                    s.minimap_drag = false;
                    s.finish_dock_resize(cx)
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.minimap_drag = false;
                    s.finish_dock_resize(cx)
                }),
            );
        let [x, y, z] = self.camera;
        let canvas = div()
            .absolute()
            .left(px(LEFT as f32))
            .top(px(TOP as f32))
            .w(px((width - LEFT - self.right_inset()).max(100.) as f32))
            .h(px((height - TOP - 24.).max(100.) as f32))
            .overflow_hidden();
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
            .on_scroll_wheel(cx.listener(|s, e: &ScrollWheelEvent, _, cx| {
                let d = e.delta.pixel_delta(px(20.));
                if e.modifiers.control {
                    let before = s.camera[2];
                    let after = (before * (f64::from(d.y) * 0.002).exp()).clamp(0.001, 4.);
                    s.camera[0] = f64::from(e.position.x)
                        - (f64::from(e.position.x) - s.camera[0]) * after / before;
                    s.camera[1] = f64::from(e.position.y)
                        - (f64::from(e.position.y) - s.camera[1]) * after / before;
                    s.camera[2] = after;
                } else {
                    s.camera[0] += f64::from(d.x);
                    s.camera[1] += f64::from(d.y);
                }
                cx.notify();
            }));
        for p in &self.canvas_project().pages {
            for size in &p.sizes {
                let (page_id, drag_size) = (p.id, size.clone());
                canvas = canvas
                    .child(
                        div()
                            .absolute()
                            .left(px((x - LEFT + size.x * z) as f32))
                            .top(px((y - TOP + size.y * z - 22.) as f32))
                            .text_color(chrome_color(0x666666, cx))
                            .id(SharedString::from(format!("boundary-label-{}", size.id)))
                            .cursor_pointer()
                            .child(format!("{} · {}", p.name, size.label))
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
                            .bg(color(&p.background))
                            .border_1()
                            .border_color(chrome_color(0xe6e6e6, cx)),
                    );
            }
        }
        if let Some((page, size)) = self.boundary
            && let Some(boundary) = self
                .canvas_project()
                .page(page)
                .ok()
                .and_then(|p| p.size(size))
        {
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px((x - LEFT + boundary.x * z) as f32))
                    .top(px((y - TOP + boundary.y * z) as f32))
                    .w(px((boundary.width as f64 * z) as f32))
                    .h(px((boundary.height as f64 * z) as f32))
                    .border_1()
                    .border_color(rgb(0x0d99ff)),
            );
            canvas = canvas.child(
                div()
                    .absolute()
                    .left(px(
                        (x - LEFT + (boundary.x + boundary.width as f64) * z - 4.) as f32,
                    ))
                    .top(px(
                        (y - TOP + (boundary.y + boundary.height as f64) * z - 4.) as f32,
                    ))
                    .w(px(8.))
                    .h(px(8.))
                    .bg(chrome_color(0xffffff, cx))
                    .border_1()
                    .border_color(rgb(0x0d99ff)),
            );
        }
        for (image, rect) in self.visible_tiles(width, height) {
            canvas = canvas.child(
                img(image)
                    .absolute()
                    .left(px((x - LEFT + rect.x * z) as f32))
                    .top(px((y - TOP + rect.y * z) as f32))
                    .w(px((rect.width * z) as f32))
                    .h(px((rect.height * z) as f32)),
            );
        }
        canvas = canvas.child(self.render_grid());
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
        for h in self.selection() {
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
        if let Some(editor) = self.inline_text_editor(window, cx) {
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
                    .border_color(rgb(0x0d99ff)),
            );
        }
        if let Some(d) = self.drag.as_ref().filter(|d| {
            d.marquee
                || matches!(d.item, Some(DragItem::Draw(tool)) if !matches!(tool,"request"|"line"))
        }) {
            let rect = transform::drawn(d);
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
            .filter(|d| matches!(d.item, Some(DragItem::Draw("line"))))
        {
            let (rect, rotation) = transform::drawn_line(d);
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
        root = root.child(canvas);
        if self.web.is_some() {
            root = root.child(
                div()
                    .absolute()
                    .left(px((LEFT + 16.) as f32))
                    .top(px((TOP + 10.) as f32))
                    .flex()
                    .gap_2()
                    .child(self.button(
                        "reload-preview",
                        "Reload",
                        |s, _, cx| {
                            if let Some(web) = &s.web
                                && let Err(error) = web.reload()
                            {
                                s.error = Some(error.to_string());
                                cx.notify();
                            }
                        },
                        cx,
                    ))
                    .child(self.button(
                        "preview-in-browser",
                        "Open in browser",
                        |s, _, cx| {
                            if let Some(url) = s.preview_url.clone() {
                                s.invoke("open_preview_link", json!({"url":url}), cx);
                            }
                        },
                        cx,
                    )),
            );
        }
        root = root.child(self.render_header(cx));
        let mut tools = div()
            .absolute()
            .left_0()
            .top(px(TOP as f32))
            .bottom(px(24.))
            .w(px(LEFT as f32))
            .bg(chrome_color(0xf0f0f0, cx))
            .border_r_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_3();
        for (tool, label) in [
            ("select", "V"),
            ("boundary", "B"),
            ("request", "F"),
            ("text", "T"),
            ("rectangle", "R"),
            ("ellipse", "O"),
            ("line", "L"),
            ("pointer", "P"),
            ("note", "N"),
            ("image", "Img"),
            ("insert", "+"),
            ("pan", "H"),
        ] {
            tools = tools.child(
                div()
                    .id(tool)
                    .w(px(32.))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .bg(chrome_color(
                        if self.tool == tool {
                            0xdbeefe
                        } else {
                            0xf0f0f0
                        },
                        cx,
                    ))
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if tool == "insert" {
                            s.show_panel("insert", cx);
                            return;
                        }
                        if tool == "image" {
                            s.pick_image(cx);
                            return;
                        }
                        s.tool = tool;
                        cx.notify();
                    })),
            );
        }
        tools = tools
            .child(div().flex_1())
            .child(self.button(
                "toggle-dock",
                "Panels",
                |s, _, cx| {
                    s.panels_hidden = !s.panels_hidden;
                    cx.notify();
                },
                cx,
            ))
            .child(self.button(
                "fit",
                "Fit",
                |s, w, cx| {
                    s.fit(w);
                    cx.notify();
                },
                cx,
            ));
        root = root.child(tools);
        if !self.panels_hidden {
            root = root.child(self.render_dock(window, cx));
        } else {
            root = root.child(
                div()
                    .absolute()
                    .right(px(12.))
                    .top(px((TOP + 12.) as f32))
                    .child(self.button(
                        "restore-panels",
                        "Show panels",
                        |s, _, cx| {
                            s.panels_hidden = false;
                            cx.notify();
                        },
                        cx,
                    )),
            );
        }
        if self.minimap {
            root = root.child(self.render_minimap(window, cx));
        }
        root = root.child(self.render_activity(cx));
        let mut root = root.child(self.render_status(window, cx));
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

mod actions;
mod activity;
mod ai_models;
mod ai_panels;
mod assets;
mod boundary_layout;
mod canvas_edit;
mod canvas_items;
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
mod state;
mod style_guide;
mod styles;
mod transform;
mod usage;
mod view;

/// The neutral editor palette follows appearance; project artwork retains its own colours.
fn chrome_color(light: u32, cx: &App) -> Rgba {
    if !gpui_component::Theme::global(cx).is_dark() {
        return rgb(light);
    }
    rgb(match light {
        0xffffff => 0x242424,
        0xf5f5f5 => 0x181818,
        0xf0f0f0 => 0x303030,
        0xe6e6e6 | 0xe0e0e0 | 0xe9e9e9 => 0x383838,
        0xd4d4d4 => 0x484848,
        0xdbeefe => 0x24465c,
        0x999999 => 0xa0a0a0,
        0x666666 => 0xb0b0b0,
        0x1e1e1e | 0x222222 => 0xeeeeee,
        0x9a2424 => 0xff9999,
        0xffeeee => 0x482727,
        _ => light,
    })
}
