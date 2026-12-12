use super::*;
use super::actions::normalized;
use desegnos_core::{
    BoundaryKind, CanvasTemplate, ColourStyle, ElementKind, OutputType, Page, PageSize,
    PointerKind, PointerSource, PointerTarget, ReferenceKind,
};
use gpui_component::input::{Input, InputEvent};
use std::{collections::HashMap, ops::Range};

pub(super) fn layer_deletion(
    elements: Vec<(Uuid, Uuid)>,
    reference_ids: Vec<Uuid>,
    request_ids: Vec<Uuid>,
) -> Command {
    Command::DeleteItems {
        elements,
        reference_ids,
        pointer_ids: vec![],
        request_ids,
        page_ids: vec![],
        size_ids: vec![],
        linked_ids: vec![],
    }
}

fn layer_row_content(id: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .h(px(crate::theme::CONTROL_MD))
        .flex()
        .items_center()
        .gap(px(crate::theme::SPACE_3))
        .px(px(crate::theme::SPACE_3))
}

fn layer_fold_control(id: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(20.))
        .h(px(crate::theme::CONTROL_SM))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
}

const ROW_HEIGHT: f32 = 28.;
const LAYER_ROW_GAP: f32 = 1.;
const LAYER_ROW_PITCH: f32 = ROW_HEIGHT + LAYER_ROW_GAP;
const LAYER_VIRTUAL_THRESHOLD: usize = 32;

fn visible_layer_rows(count: usize, clip_top: f32, clip_bottom: f32) -> Range<usize> {
    if count == 0
        || clip_bottom <= 0.
        || clip_top >= count as f32 * LAYER_ROW_PITCH
        || clip_bottom <= clip_top
    {
        return 0..0;
    }
    let start = ((clip_top / LAYER_ROW_PITCH).floor() as usize).saturating_sub(1);
    let end = ((clip_bottom / LAYER_ROW_PITCH).ceil() as usize)
        .saturating_add(1)
        .min(count);
    start..end
}

type LayerRangeRenderer = Box<dyn Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

struct LayerRowsViewport {
    count: usize,
    reveal: Option<(usize, Rc<Cell<Option<Bounds<Pixels>>>>)>,
    render: LayerRangeRenderer,
}
impl IntoElement for LayerRowsViewport {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl gpui::Element for LayerRowsViewport {
    type RequestLayoutState = Vec<AnyElement>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // Reserve the existing row heights and gaps in the outer Layers scroller.
        // An inner scroll view would split scrolling and keyboard reveal across two lists.
        let height = (self.count as f32 * LAYER_ROW_PITCH - LAYER_ROW_GAP).max(0.);
        let layout = div()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .into_any_element()
            .request_layout(window, cx);
        (layout, Vec::new())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        items: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let clip = window.content_mask().bounds;
        let rows = visible_layer_rows(
            self.count,
            f32::from(clip.top() - bounds.top()),
            f32::from(clip.bottom() - bounds.top()),
        );
        let origin = |i| bounds.origin + point(px(0.), px(i as f32 * LAYER_ROW_PITCH));
        if let Some((index, reveal)) = &self.reveal {
            reveal.set(Some(Bounds::new(
                origin(*index),
                size(bounds.size.width, px(ROW_HEIGHT)),
            )));
        }
        if rows.is_empty() {
            return;
        }
        let available = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(px(ROW_HEIGHT)),
        );
        let start = rows.start;
        *items = (self.render)(rows, window, cx);
        for (index, item) in items.iter_mut().enumerate() {
            item.prepaint_as_root(origin(start + index), available, window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        items: &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for item in items {
            item.paint(window, cx);
        }
    }
}

const MENU_WIDTH: f32 = 200.;
const LAYER_MENU_ACTIONS: [&str; 11] = [
    "cut",
    "copy",
    "paste",
    "duplicate",
    "delete",
    "group",
    "ungroup",
    "forward",
    "backward",
    "renameLayer",
    "selectAll",
];
type SectionAdd = Option<(
    &'static str,
    &'static str,
    fn(&mut AppView, &mut Context<AppView>),
)>;

#[derive(Clone)]
struct LayerDrag {
    project: Uuid,
    targets: Vec<(Uuid, Uuid, Uuid)>,
}
impl Render for LayerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct LayerRow<'a> {
    element: &'a Element,
    parent: Option<Uuid>,
    index: usize,
    depth: usize,
    open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropAt {
    Before,
    After,
    Into,
}
impl DropAt {
    fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::After => "after",
            Self::Into => "into",
        }
    }
    fn parse(value: &str) -> Self {
        match value {
            "into" => Self::Into,
            "after" => Self::After,
            _ => Self::Before,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerNavRow {
    id: Uuid,
    has_children: bool,
    open: bool,
}

struct LayerNavigation {
    boundary: (Uuid, Uuid),
    collapsed: BTreeSet<Uuid>,
    rows: Vec<LayerNavRow>,
}

#[derive(Default)]
pub(super) struct LayerSearch {
    scope: Option<(Uuid, u64)>,
    query: String,
    misses: BTreeSet<(Uuid, Uuid)>,
    navigation: Option<LayerNavigation>,
}

impl LayerSearch {
    fn prepare(&mut self, session: &Session, query: &str) {
        let scope = Some((session.history().session_id, session.project().revision));
        if self.scope != scope || self.query != query {
            self.navigation = None;
        }
        if self.scope != scope || !query.contains(&self.query) {
            self.misses.clear();
        }
        self.scope = scope;
        if self.query != query {
            self.query.clear();
            self.query.push_str(query);
        }
    }

    fn has_navigation(&self, boundary: (Uuid, Uuid), collapsed: &BTreeSet<Uuid>) -> bool {
        self.navigation.as_ref().is_some_and(|navigation| {
            navigation.boundary == boundary && navigation.collapsed == *collapsed
        })
    }

    fn remember_navigation(
        &mut self,
        boundary: (Uuid, Uuid),
        collapsed: &BTreeSet<Uuid>,
        rows: &[LayerRow<'_>],
    ) {
        if !self.has_navigation(boundary, collapsed) {
            self.navigation = Some(LayerNavigation {
                boundary,
                collapsed: collapsed.clone(),
                rows: rows
                    .iter()
                    .map(|row| LayerNavRow {
                        id: row.element.id,
                        has_children: !row.element.children.is_empty(),
                        open: row.open,
                    })
                    .collect(),
            });
        }
    }

    fn elements(
        &mut self,
        project: &Project,
        page: &Page,
        size: Uuid,
        filter: bool,
    ) -> (Vec<Element>, Option<BTreeSet<Uuid>>) {
        let key = (page.id, size);
        if filter && self.misses.contains(&key) {
            return (Vec::new(), Some(BTreeSet::new()));
        }
        let elements = desegnos_core::resolve_for_size(project, page, size);
        let keep = filter.then(|| matching_ids(&elements, &self.query));
        if keep.as_ref().is_some_and(BTreeSet::is_empty) {
            self.misses.insert(key);
        }
        (elements, keep)
    }
}

fn matching_ids(elements: &[Element], needle: &str) -> BTreeSet<Uuid> {
    fn walk(element: &Element, inherited: bool, needle: &str, keep: &mut BTreeSet<Uuid>) -> bool {
        let matched = inherited
            || format!("{} {}", element.label(), element.name.as_deref().unwrap_or_default())
                .to_lowercase()
                .contains(needle);
        let mut below = false;
        for child in &element.children {
            if walk(child, matched, needle, keep) {
                below = true;
            }
        }
        if matched || below {
            keep.insert(element.id);
        }
        matched || below
    }
    let mut keep = BTreeSet::new();
    if needle.is_empty() {
        return keep;
    }
    for element in elements {
        walk(element, false, needle, &mut keep);
    }
    keep
}

fn flatten_layers<'a>(
    elements: &'a [Element],
    collapsed: &BTreeSet<Uuid>,
    keep: Option<&BTreeSet<Uuid>>,
) -> Vec<LayerRow<'a>> {
    fn visit<'a>(
        children: &'a [Element],
        parent: Option<Uuid>,
        depth: usize,
        collapsed: &BTreeSet<Uuid>,
        keep: Option<&BTreeSet<Uuid>>,
        rows: &mut Vec<LayerRow<'a>>,
    ) {
        for index in (0..children.len()).rev() {
            let element = &children[index];
            if keep.is_some_and(|keep| !keep.contains(&element.id)) {
                continue;
            }
            let open = keep.is_some() || !collapsed.contains(&element.id);
            rows.push(LayerRow {
                element,
                parent,
                index,
                depth,
                open,
            });
            if open && element.kind.holds_children() {
                visit(
                    &element.children,
                    Some(element.id),
                    depth + 1,
                    collapsed,
                    keep,
                    rows,
                );
            }
        }
    }
    let mut rows = vec![];
    visit(elements, None, 0, collapsed, keep, &mut rows);
    rows
}

fn boundary_rows<'a>(
    elements: &'a [Element],
    collapsed: &BTreeSet<Uuid>,
    keep: Option<&BTreeSet<Uuid>>,
    open: bool,
) -> Vec<LayerRow<'a>> {
    if open {
        flatten_layers(elements, collapsed, keep)
    } else {
        Vec::new()
    }
}

fn drop_position(can_contain: bool, offset: f32) -> DropAt {
    if can_contain && offset > 0.3 && offset < 0.7 {
        return DropAt::Into;
    }
    if offset < 0.5 {
        DropAt::Before
    } else {
        DropAt::After
    }
}

fn drop_marker_row(rows: &[LayerRow<'_>], target: usize, at: DropAt) -> usize {
    if at != DropAt::After {
        return target;
    }
    let depth = rows[target].depth;
    target + rows[target + 1..].iter().take_while(|row| row.depth > depth).count()
}

fn drop_target_at(
    id: Uuid,
    parent: Option<Uuid>,
    index: usize,
    child_count: usize,
    position: DropAt,
) -> (Option<Uuid>, usize) {
    match position {
        DropAt::Into => (Some(id), child_count),
        DropAt::Before => (parent, index + 1),
        DropAt::After => (parent, index),
    }
}

fn resolve_drop(
    source: (Uuid, Uuid, Uuid, Option<Uuid>, usize),
    target: (Uuid, Uuid, Option<Uuid>, usize),
) -> Option<(Option<Uuid>, usize)> {
    let (source_page, source_size, source_id, source_parent, source_index) = source;
    let (page, size, parent, index) = target;
    if source_page != page || source_size != size || Some(source_id) == parent {
        return None;
    }
    let index = if source_parent == parent && source_index < index {
        index - 1
    } else {
        index
    };
    Some((parent, index))
}

#[derive(Default)]
struct LayerIdentity {
    definition: Option<Uuid>,
    fixed: bool,
}

struct LayerSupport {
    identities: HashMap<Uuid, LayerIdentity>,
    behaviour: BTreeSet<(Uuid, Uuid)>,
}

struct LayerRowSupport<'a> {
    movable: bool,
    linked_name: Option<&'a str>,
    has_behaviour: bool,
}

impl LayerSupport {
    fn new(project: &Project) -> Self {
        fn actual<'a>(
            elements: &'a [Element],
            identities: &mut HashMap<Uuid, LayerIdentity>,
            links: &mut Vec<(Uuid, Uuid)>,
        ) {
            for element in elements {
                identities.entry(element.id).or_insert(LayerIdentity {
                    definition: element.link,
                    fixed: false,
                });
                if let Some(definition) = element.link {
                    links.push((element.id, definition));
                }
                actual(&element.children, identities, links);
            }
        }

        fn nested(
            root: Uuid,
            element: &Element,
            path: &mut Vec<usize>,
            identities: &mut HashMap<Uuid, LayerIdentity>,
        ) {
            for (index, child) in element.children.iter().enumerate() {
                path.push(index);
                identities
                    .entry(desegnos_core::nested_element_id(root, path))
                    .or_default()
                    .fixed = true;
                nested(root, child, path, identities);
                path.pop();
            }
        }

        let mut identities = HashMap::new();
        if !project.linked.is_empty() {
            let mut links = Vec::new();
            let mut path = Vec::new();
            for page in &project.pages {
                for layout in &page.sizes {
                    actual(&layout.elements, &mut identities, &mut links);
                }
                for (root, definition) in links.drain(..) {
                    if let Some(definition) = project.linked.get(&definition) {
                        nested(root, &definition.master, &mut path, &mut identities);
                    }
                }
            }
        }
        Self {
            identities,
            behaviour: behaviour_keys(project),
        }
    }

    fn row<'a>(&self, project: &'a Project, page: Uuid, id: Uuid) -> LayerRowSupport<'a> {
        let identity = self.identities.get(&id);
        LayerRowSupport {
            movable: !identity.is_some_and(|identity| identity.fixed),
            linked_name: identity
                .and_then(|identity| project.linked.get(&identity.definition?))
                .map(|definition| definition.name.as_str()),
            has_behaviour: self.behaviour.contains(&(page, id)),
        }
    }
}

fn behaviour_keys(project: &Project) -> BTreeSet<(Uuid, Uuid)> {
    let mut keys = BTreeSet::new();
    for pointer in &project.pointers {
        if pointer.kind != PointerKind::Change {
            continue;
        }
        let (PointerSource::Element { page_id, element_id, .. }, PointerTarget::Element { page_id: to_page, element_id: to_id, .. }) =
            (&pointer.from, &pointer.to)
        else {
            continue;
        };
        if page_id == to_page && element_id == to_id {
            keys.insert((*page_id, *element_id));
        }
    }
    keys
}

pub(super) fn boundary_label(page: &desegnos_core::Page, size: &PageSize) -> String {
    if page.sizes.len() > 1 {
        format!("{} · {}", page.name, size.label)
    } else {
        page.name.clone()
    }
}

fn project_kind(project: &Project) -> (&'static str, OutputType, BoundaryKind, (u32, u32)) {
    match project.template {
        CanvasTemplate::SlideDeck => ("Slide", OutputType::Slide, BoundaryKind::Screen, (1920, 1080)),
        CanvasTemplate::SocialImage => ("Image", OutputType::Image, BoundaryKind::Screen, (1080, 1080)),
        _ => ("Page", OutputType::Webpage, BoundaryKind::Page, (1440, 900)),
    }
}

pub(super) fn first_run_blank(project: &Project) -> bool {
    project.template == CanvasTemplate::Blank
        && project.pages.is_empty()
        && project.reference.is_empty()
        && project.pointers.is_empty()
        && project.requests.is_empty()
}

pub(super) fn next_boundary_name(project: &Project, prefix: &str) -> String {
    let numbers = project
        .pages
        .iter()
        .filter_map(|page| page.name.strip_prefix(&format!("{prefix} ")))
        .filter_map(|number| number.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("{prefix} {}", numbers + 1)
}

pub(super) fn new_page_path(project: &Project, name: &str) -> String {
    if project.pages.is_empty() {
        "/".into()
    } else {
        suggested_page_path(
            name,
            &project
                .pages
                .iter()
                .map(|page| page.path.clone())
                .collect::<Vec<_>>(),
        )
    }
}

pub(super) fn boundary_command(
    project: &Project,
    prefix: &str,
    output: OutputType,
    page_id: Uuid,
    size: PageSize,
) -> Command {
    let (moves, reference) = super::boundary_layout::place(project, Uuid::nil(), &size);
    let name = next_boundary_name(project, prefix);
    let path = new_page_path(project, &name);
    Command::CreateBoundary {
        page: desegnos_core::Page {
            id: page_id,
            name,
            path,
            included: true,
            output,
            sizes: vec![size],
            background: "#ffffff".into(),
            appearance: None,
            elements: vec![].into(),
            code: None,
        },
        after_page_id: None,
        moves,
        reference,
    }
}

pub(super) fn suggested_page_path(name: &str, paths: &[String]) -> String {
    const RESERVED: [&str; 20] = [
        "assets", "src", "node_modules", "con", "prn", "aux", "nul", "com1", "com2", "com3",
        "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4",
    ];
    let mut slug = String::new();
    let mut dash = false;
    for character in name.trim().to_lowercase().chars() {
        if character.is_alphanumeric() {
            slug.push(character);
            dash = false;
        } else if !slug.is_empty() && !dash {
            slug.push('-');
            dash = true;
        }
    }
    let mut slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        slug = "page".into();
    }
    if RESERVED.contains(&slug.as_str()) {
        slug.push_str("-page");
    }
    let base = format!("/{slug}");
    let mut path = base.clone();
    let mut suffix = 2;
    while paths
        .iter()
        .any(|existing| existing.to_lowercase() == path.to_lowercase())
    {
        path = format!("{base}-{suffix}");
        suffix += 1;
    }
    path
}

fn reference_label(item: &desegnos_core::ReferenceItem) -> String {
    reference_label_text(item).to_owned()
}

fn reference_label_text(item: &desegnos_core::ReferenceItem) -> &str {
    match &item.kind {
        ReferenceKind::Element { element, .. } => element
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| element.kind.label()),
        ReferenceKind::Note { text } => text
            .trim()
            .split('\n')
            .next()
            .filter(|line| !line.is_empty())
            .unwrap_or("Note"),
        ReferenceKind::Link { title, url } => {
            let title = title.trim();
            if title.is_empty() { url.trim() } else { title }
        }
        ReferenceKind::Image { name, .. } => {
            let name = name.trim();
            if name.is_empty() { "Picture" } else { name }
        }
        ReferenceKind::Swatch { color } => color,
    }
}

fn reference_rows(
    items: &[desegnos_core::ReferenceItem],
    query: &str,
    open: bool,
) -> Option<Vec<(Uuid, String, &'static str)>> {
    let matches = |item: &desegnos_core::ReferenceItem| query.is_empty() || reference_label_text(item).to_lowercase().contains(query);
    if !open {
        return items.iter().any(matches).then(Vec::new);
    }
    let mut items = items.iter().filter(|item| matches(item)).collect::<Vec<_>>();
    if items.is_empty() {
        return None;
    }
    items.sort_by(|first, second| {
        first
            .rect
            .y
            .partial_cmp(&second.rect.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                first
                    .rect
                    .x
                    .partial_cmp(&second.rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    Some(items.into_iter().map(|item| {
        (item.id, reference_label(item), reference_icon(item))
    }).collect())
}

fn reference_icon(item: &desegnos_core::ReferenceItem) -> &'static str {
    match item.kind {
        ReferenceKind::Link { .. } => "link",
        ReferenceKind::Swatch { .. } => "fill-color",
        ReferenceKind::Image { .. } => "image",
        _ => "note",
    }
}

fn boundary_icon(output: OutputType) -> &'static str {
    match output {
        OutputType::Slide => "rectangle",
        OutputType::Image => "image",
        OutputType::Webpage => "canvas",
    }
}

fn kind_icon(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Box => "rectangle",
        ElementKind::Group => "group",
        ElementKind::Text => "text",
        ElementKind::Ellipse => "ellipse",
        ElementKind::Line => "line",
        ElementKind::Image => "image",
        ElementKind::Button => "properties",
        ElementKind::Link => "link",
        ElementKind::Input { .. } => "properties",
        ElementKind::Textarea => "note",
        ElementKind::Select { .. } => "chevron-down",
        ElementKind::Checkbox => "check",
        ElementKind::Radio => "ellipse",
        ElementKind::Video => "video",
        ElementKind::Audio => "audio",
        ElementKind::Embed => "external",
        ElementKind::Code { .. } => "code",
    }
}

impl AppView {
    fn section_open(&self, key: &str) -> bool {
        super::CollapsedSections::open(&self.cache, "layers-collapsed", key)
    }
    fn toggle_layer_section(&mut self, key: &str, cx: &mut Context<Self>) {
        super::CollapsedSections::toggle(&mut self.cache, "layers-collapsed", key);
        cx.notify();
    }
    fn layer_section_header(
        &self,
        key: &'static str,
        title: &str,
        add: SectionAdd,
        cx: &Context<Self>,
    ) -> Div {
        let open = self.section_open(key);
        let t = crate::theme::tokens(cx);
        let mut head = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_1))
            .min_h(px(18.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .text_color(t.muted)
                    .child(title.to_owned()),
            );
        if let Some((id, label, action)) = add {
            head = head.child(
                crate::ui::section_add_button(id, label, false, cx)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        action(s, cx);
                        cx.notify();
                    })),
            );
        }
        head.child(
            div()
                .id(SharedString::from(format!("section-toggle-{key}")))
                .w(px(18.))
                .h(px(18.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.))
                .cursor_pointer()
                .hover(move |d| d.bg(t.surface_muted))
                .tooltip(crate::ui::tip(format!(
                    "{} {title}",
                    if open { "Collapse" } else { "Expand" }
                )))
                .child(if open {
                    icon("chevron-down", 12., t.muted)
                } else {
                    icon("chevron-right", 12., t.muted)
                })
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_layer_section(key, cx))),
        )
    }
    fn commit_input(
        &mut self,
        key: &str,
        label: &str,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        commit: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
    ) -> Div {
        let fresh = !self.fields.contains(key);
        let state = self
            .fields
            .state(key, value, FieldMode::Single, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, move |s, input, event, _, cx| {
                if matches!(event, InputEvent::Blur)
                    || matches!(event, InputEvent::PressEnter { secondary: false })
                {
                    commit(s, input.read(cx).value().to_string(), cx);
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        let mut node = div()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .w_full();
        if !label.is_empty() {
            node = node.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child(label.to_owned()),
            );
        }
        node.child(
            Input::new(&state)
                .small()
                .h(px(crate::theme::PROPS_FIELD))
                .w_full()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM)),
        )
    }
    fn row_toggle(
        &self,
        id: String,
        name: &'static str,
        size: f32,
        active: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let colour = if active { t.accent_ink } else { t.muted };
        let node = div()
            .id(SharedString::from(id))
            .w(px(22.))
            .h(px(22.))
            .min_h(px(22.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(rgba(0x00000000))
            .bg(rgba(0x00000000))
            .cursor_pointer()
            .text_color(colour)
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .child(icon(name, size, colour));
        node.on_click(cx.listener(move |s, _, _, cx| {
            action(s, cx);
            cx.stop_propagation();
            cx.notify();
        }))
    }
    fn item_section_body() -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pl(px(crate::theme::SPACE_5))
    }

    fn item_section(
        &mut self,
        key: &'static str,
        title: &'static str,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = self.section_open(key);
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header(key, title, None, cx));
        if open {
            section = section.child(body);
        }
        section
    }

    #[allow(clippy::too_many_arguments)]
    fn selectable_item_row(
        &mut self,
        item: CanvasItem,
        id: Uuid,
        kind: &'static str,
        label: String,
        icon_name: &'static str,
        colour: Rgba,
        picked: bool,
        outer_text_size: Option<f32>,
        outer_colour: Option<Rgba>,
        tooltip: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let mut row = div()
            .id(SharedString::from(format!("{kind}-{id}")))
            .flex()
            .items_center()
            .gap(px(1.))
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .rounded(px(crate::theme::RADIUS_SM));
        if let Some(size) = outer_text_size {
            row = row.text_size(px(size));
        }
        if let Some(colour) = outer_colour {
            row = row.text_color(colour);
        }
        row = row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                s.flush_properties(cx);
                s.select_item(item, false);
                s.open_layer_menu(e, window, cx);
            }),
        );
        if picked {
            row = row.bg(t.selected);
        }
        if let Some(overlay) = self.reveal_overlay(LayerReveal::Item(item)) {
            row = row.relative().child(overlay);
        }
        let mut content = layer_row_content(SharedString::from(format!("{kind}-row-{id}")))
            .when(picked, |d| d.bg(t.selected).border_color(t.accent))
            .when(!picked, move |d| d.hover(move |d| d.bg(t.surface_muted)))
            .child(icon(icon_name, 12., colour));
        if let Some(tooltip) = tooltip {
            content = content.tooltip(crate::ui::tip(tooltip));
        }
        content = content
            .child(div().truncate().child(label))
            .on_click(cx.listener(move |s, _, window, cx| {
                s.flush_properties(cx);
                s.select_item(item, false);
                window.focus(&s.focus);
                cx.notify();
            }));
        row.child(content)
    }
    fn layer_hit(&self, page: Uuid, size: Uuid, id: Uuid) -> Option<&Hit> {
        self.hits
            .iter()
            .find(|h| h.page == page && h.size == size && h.element.id == id)
    }
    fn commit_layer_name(
        &mut self,
        page: Uuid,
        size: Uuid,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let original = self
            .layer_hit(page, size, id)
            .map(|h| h.element.name.clone().unwrap_or_default())
            .unwrap_or_default();
        let name = name.trim().to_owned();
        if name == original.trim() {
            return;
        }
        self.execute(
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id,
                    name: Some((!name.is_empty()).then_some(name)),
                    size_id: Some(size),
                    ..Default::default()
                }],
            },
            cx,
        );
    }
    fn layers_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt
            || modifiers.control
            || modifiers.platform
            || self.cache.contains_key("layer-rename")
        {
            return;
        }
        let key = normalized(event.keystroke.key.as_str());
        if matches!(key.as_str(), "down" | "up" | "left" | "right")
            && (self.selected.is_some() || !self.additional.is_empty())
        {
            // Let the editor's nudge shortcuts handle the selected layers.
            return;
        }
        if !matches!(key.as_str(), "down" | "up" | "home" | "end" | "left" | "right") {
            return;
        }
        let Some((page_id, size_id)) = self.boundary else {
            return;
        };
        let query = self.fields.value("layers-search", cx).trim().to_lowercase();
        if query.is_empty() && !self.section_open(&format!("boundary:{size_id}")) {
            return;
        }
        self.layer_search.prepare(&self.session, &query);
        let boundary = (page_id, size_id);
        if !self.layer_search.has_navigation(boundary, &self.collapsed_layers) {
            let project = self.session.project();
            let Some(page) = project.page(page_id).ok() else {
                return;
            };
            let Some(size) = page.sizes.iter().find(|size| size.id == size_id) else {
                return;
            };
            let filter = !query.is_empty() && !boundary_label(page, size).to_lowercase().contains(&query);
            let (elements, keep) = self.layer_search.elements(project, page, size_id, filter);
            let rows = flatten_layers(&elements, &self.collapsed_layers, keep.as_ref());
            self.layer_search.remember_navigation(boundary, &self.collapsed_layers, &rows);
        }
        let Some(rows) = self.layer_search.navigation.as_ref().map(|navigation| &navigation.rows) else {
            return;
        };
        let Some(index) = self.layers_cursor.and_then(|id| rows.iter().position(|row| row.id == id)) else {
            return;
        };
        let row = rows[index];
        let last = rows.len().saturating_sub(1);
        let next = match key.as_str() {
            "down" => (index + 1).min(last),
            "up" => index.saturating_sub(1),
            "home" => 0,
            "end" => last,
            "right" if row.has_children && !row.open => {
                self.collapsed_layers.remove(&row.id);
                index
            }
            "left" if row.has_children && row.open => {
                self.collapsed_layers.insert(row.id);
                index
            }
            _ => return,
        };
        let id = rows[next].id;
        self.layers_cursor = Some(id);
        self.select_element(page_id, size_id, id, modifiers.shift, window, cx);
        cx.stop_propagation();
    }
    pub(super) fn select_element(
        &mut self,
        page: Uuid,
        size: Uuid,
        id: Uuid,
        additive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_properties(cx);
        let target = (page, id, size);
        if additive {
            if self.selected == Some(target) {
                self.selected = self.additional.pop_first();
            } else if !self.additional.remove(&target) {
                self.additional.insert(target);
            }
        } else {
            self.selected = Some(target);
            self.additional.clear();
            self.selected_items.clear();
        }
        self.boundary = Some((page, size));
        self.reference = None;
        self.pointer = None;
        window.focus(&self.layers_focus);
        cx.notify();
    }
    pub(super) fn add_boundary(&mut self, window: Option<&Window>, cx: &mut Context<Self>) {
        let project = self.session.project();
        let (prefix, output, kind, (mut width, mut height)) = project_kind(project);
        if let Some(size) = project
            .pages
            .iter()
            .find(|page| page.output == output)
            .and_then(|page| page.sizes.first())
        {
            width = size.width;
            height = size.height;
        }
        let (x, y) = project
            .pages
            .iter()
            .filter(|page| page.output == output)
            .flat_map(|page| page.sizes.iter())
            .max_by(|first, second| {
                (first.x + first.width as f64)
                    .partial_cmp(&(second.x + second.width as f64))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|size| (size.x + size.width as f64 + desegnos_core::TEMPLATE_GAP as f64, size.y))
            .unwrap_or((0., 0.));
        let size = PageSize {
            id: Uuid::new_v4(),
            label: desegnos_core::size_label(width).into(),
            width,
            height,
            kind,
            x,
            y,
            elements: Default::default(),
            code: None,
        };
        if let Some(window) = window {
            self.camera = self.fit_camera(
                window,
                Rect {
                    x: size.x,
                    y: size.y,
                    width: f64::from(size.width),
                    height: f64::from(size.height),
                },
            );
        }
        let command = boundary_command(project, prefix, output, Uuid::new_v4(), size);
        self.execute(command, cx);
    }
    pub(super) fn delete_boundary(&mut self, page: Uuid, size: Uuid, cx: &mut Context<Self>) {
        let Some(found) = self.session.project().page(page).ok().cloned() else {
            return;
        };
        let remove_size = if self.session.project().independent_layouts() {
            found.sizes.len() > 1
        } else {
            found.sizes.first().map(|first| first.id) != Some(size)
        };
        let (page_ids, size_ids) = if remove_size {
            (vec![], vec![(page, size)])
        } else {
            (vec![page], vec![])
        };
        self.execute(
            Command::DeleteItems {
                elements: vec![].into(),
                reference_ids: vec![],
                pointer_ids: vec![],
                request_ids: vec![],
                page_ids,
                size_ids,
                linked_ids: vec![],
            },
            cx,
        );
        if self.boundary == Some((page, size)) {
            self.boundary = None;
        }
        cx.notify();
    }
    fn drop_layer(&mut self, drag: &LayerDrag, target: Value, cx: &mut Context<Self>) {
        if drag.project != self.session.project().id {
            return;
        }
        let Some(page) = target["page"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else {
            return;
        };
        let Some(size) = target["size"].as_str().and_then(|id| Uuid::parse_str(id).ok()) else {
            return;
        };
        let parent = target["parent"].as_str().and_then(|id| Uuid::parse_str(id).ok());
        let index = target["index"].as_u64().unwrap_or_default() as usize;
        let mut moves = vec![];
        for source in &drag.targets {
            let Some(hit) = self
                .hits
                .iter()
                .find(|h| (h.page, h.element.id, h.size) == *source)
                .cloned()
            else {
                continue;
            };
            let Some((to_parent, to_index)) = resolve_drop(
                (hit.page, hit.size, hit.element.id, hit.parent, hit.index),
                (page, size, parent, index),
            ) else {
                continue;
            };
            let Some((x, y)) = parent
                .and_then(|id| {
                    self.hits
                        .iter()
                        .find(|h| h.page == page && h.size == size && h.element.id == id)
                        .map(|h| (h.rect.x, h.rect.y))
                })
                .or_else(|| {
                    self.session
                        .project()
                        .page(page)
                        .ok()
                        .and_then(|p| p.size(size))
                        .map(|s| (s.x, s.y))
                })
            else {
                continue;
            };
            moves.push(desegnos_core::ElementMove {
                id: hit.element.id,
                to_page_id: page,
                to_parent_id: to_parent,
                index: to_index + moves.len(),
                rect: Rect {
                    x: hit.rect.x - x,
                    y: hit.rect.y - y,
                    width: hit.rect.width,
                    height: hit.rect.height,
                },
                size_id: Some(size),
                all_sizes: self.edit_all_sizes,
            });
        }
        if !moves.is_empty() {
            self.execute(Command::MoveElements { moves }, cx);
        }
    }
    pub(super) fn render_layers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.layers_reveal_bounds.set(None);
        if !cx.has_active_drag() {
            self.cache.remove("layer-drop");
        }
        let focus = self.reveal_target();
        if focus != self.layers_selection {
            self.layers_selection = focus;
            self.layers_reveal = focus;
        }
        let query = self.fields.value("layers-search", cx).trim().to_lowercase();
        let mut tree = div()
            .id("layers-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.layers_scroll)
            .flex()
            .flex_col()
            .gap(px(1.));
        tree = tree.child(self.views_section(window, cx));
        tree = tree.child(
            self.boundary_sections(&query, window, cx)
                .track_focus(&self.layers_focus)
                .on_key_down(cx.listener(Self::layers_key)),
        );
        tree = tree.child(self.reference_section(&query, cx));
        tree = tree.child(self.linked_section(&query, cx));
        tree = tree.child(self.pointer_section(&query, cx));
        self.reveal_layers(window, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .px(px(crate::theme::SPACE_5))
            .pt(px(crate::theme::SPACE_5))
            .pb(px(crate::theme::SPACE_5))
            .child(tree)
            .child(self.layers_toolbar(window, cx))
    }

    fn layers_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = crate::theme::tokens(cx);
        let panel = self.cache.get("layers-toolbar-panel").and_then(Value::as_str);
        let adding = panel == Some("new");
        let searching = panel == Some("search");
        let button = |id, label, glyph: AnyElement| {
            crate::ui::dock_action(id, "", cx)
                .flex_1()
                .px(px(0.))
                .gap_0()
                .child(glyph)
                .tooltip(crate::ui::tip(label))
        };
        let symbol = |name| icon(name, crate::theme::ICON_MD, t.text).into_any_element();
        let new = button("layers-new", "New", symbol("plus"))
            .when(adding, |button| button.border_color(t.accent))
            .on_click(cx.listener(|s, _, window, cx| s.toggle_layers_toolbar("new", window, cx)));
        let delete = button("layers-delete", "Delete", symbol("trash"));
        let delete = if self.menu_action_enabled("delete") || self.boundary.is_some() {
            delete.on_click(cx.listener(|s, _, _, cx| s.delete_selection(cx)))
        } else {
            crate::ui::disabled(delete)
        };
        let duplicate = button("layers-duplicate", "Duplicate", symbol("copy"));
        let duplicate = if self.menu_action_enabled("duplicate") {
            duplicate.on_click(cx.listener(|s, _, window, cx| s.paste(true, window, cx)))
        } else {
            crate::ui::disabled(duplicate)
        };
        let magnifier = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let lens = Bounds::new(
                    bounds.origin + point(px(2.), px(2.)),
                    size(px(10.), px(10.)),
                );
                let mut ring = outline(lens, t.text, BorderStyle::default());
                ring.corner_radii = 5.0.into();
                ring.border_widths = 1.5.into();
                window.paint_quad(ring);

                let mut handle = PathBuilder::stroke(px(1.5));
                handle.move_to(bounds.origin + point(px(10.), px(10.)));
                handle.line_to(bounds.origin + point(px(14.), px(14.)));
                if let Ok(path) = handle.build() {
                    window.paint_path(path, t.text);
                }
            },
        )
        .size(px(crate::theme::ICON_MD))
        .flex_none();
        let search = button("layers-search-toggle", "Search", magnifier.into_any_element())
            .when(searching, |button| button.border_color(t.accent))
            .on_click(cx.listener(|s, _, window, cx| {
                s.toggle_layers_toolbar("search", window, cx);
            }));

        let mut footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(t.border_soft);
        if searching {
            let input = self
                .fields
                .state("layers-search", "", FieldMode::SingleClearing, window, cx);
            footer = footer.child(crate::ui::field_input(&input, cx));
        }
        if adding {
            let (prefix, _, _, _) = project_kind(self.session.project());
            footer = footer.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        crate::ui::dock_link_action(
                            "layers-add-boundary",
                            format!("Add {}", prefix.to_lowercase()),
                            cx,
                        )
                        .on_click(cx.listener(|s, _, window, cx| {
                            s.cache.remove("layers-toolbar-panel");
                            s.add_boundary(Some(window), cx);
                        })),
                    )
                    .child(
                        crate::ui::dock_link_action("layers-add-layer", "Insert layer…", cx)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.cache.remove("layers-toolbar-panel");
                                s.show_panel("insert", cx);
                            })),
                    ),
            );
        }
        footer.child(
            div()
                .flex()
                .gap(px(2.))
                .child(new)
                .child(delete)
                .child(duplicate)
                .child(search),
        )
    }

    fn toggle_layers_toolbar(
        &mut self,
        panel: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.cache.remove("layers-toolbar-panel");
        if old.as_ref().and_then(Value::as_str) == Some("search") {
            self.fields.reset("layers-search");
            window.focus(&self.layers_focus);
        }
        if old.as_ref().and_then(Value::as_str) != Some(panel) {
            self.cache.insert("layers-toolbar-panel".into(), json!(panel));
            if panel == "search" {
                let state = self
                    .fields
                    .state("layers-search", "", FieldMode::SingleClearing, window, cx);
                state.update(cx, |input, cx| {
                    input.set_placeholder("Search layers", window, cx)
                });
                cx.subscribe_in(&state, window, |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
                window.focus(&state.read(cx).focus_handle(cx));
            }
        }
        cx.notify();
    }

    fn reveal_target(&self) -> Option<LayerReveal> {
        if let Some((_, id, _)) = self.selected {
            Some(LayerReveal::Element(id))
        } else if let Some((_, size)) = self.boundary {
            Some(LayerReveal::Boundary(size))
        } else {
            self.selected_items
                .iter()
                .next()
                .copied()
                .map(LayerReveal::Item)
        }
    }
    fn reveal_overlay(&self, reveal: LayerReveal) -> Option<AnyElement> {
        if self.layers_reveal != Some(reveal) {
            return None;
        }
        let bounds = self.layers_reveal_bounds.clone();
        Some(
            gpui::canvas(
                move |painted: Bounds<Pixels>, _, _| bounds.set(Some(painted)),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element(),
        )
    }
    fn reveal_layers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layers_reveal.is_none() {
            return;
        }
        let bounds = self.layers_reveal_bounds.clone();
        let scroll = self.layers_scroll.clone();
        let view = cx.entity();
        window.on_next_frame(move |_, cx| {
            view.update(cx, |app, cx| {
                app.layers_reveal = None;
                let Some(row) = bounds.get() else {
                    return;
                };
                let viewport = scroll.bounds();
                let delta = if row.bottom() > viewport.bottom() {
                    row.bottom() - viewport.bottom()
                } else if row.top() < viewport.top() {
                    row.top() - viewport.top()
                } else {
                    return;
                };
                let offset = scroll.offset();
                scroll.set_offset(point(offset.x, offset.y - delta));
                cx.notify();
            });
        });
    }
    fn update_text_style(
        &mut self,
        id: Uuid,
        change: impl FnOnce(&mut desegnos_core::TextStyle),
        cx: &mut Context<Self>,
    ) {
        let Some(mut style) = self
            .session
            .project()
            .styles
            .text
            .iter()
            .find(|style| style.id == id)
            .cloned()
        else {
            return;
        };
        change(&mut style);
        self.execute(Command::UpdateTextStyle { style }, cx);
    }

    fn update_colour_style(
        &mut self,
        id: Uuid,
        change: impl FnOnce(&mut ColourStyle),
        cx: &mut Context<Self>,
    ) {
        let Some(mut style) = self
            .session
            .project()
            .styles
            .colours
            .iter()
            .find(|style| style.id == id)
            .cloned()
        else {
            return;
        };
        change(&mut style);
        self.execute(Command::UpdateColourStyle { style }, cx);
    }

    pub(super) fn styles_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        const SECTION: &str = "props-project-styles";
        if !self.property_section_open(SECTION) {
            return self.property_section(SECTION, "Styles", div(), cx);
        }

        let styles = self.session.project().styles.clone();
        let heading = |label, add| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::SPACE_2))
                .child(crate::ui::section_label(label, cx))
                .child(add)
        };
        let mut body = div().flex().flex_col().gap_2().w_full().child(heading(
            "Colours",
            crate::ui::dock_link_action("styles-add-colour", "Add colour", cx).on_click(
                cx.listener(|s, _, _, cx| {
                    let styles = &s.session.project().styles.colours;
                    let style = ColourStyle {
                        id: Uuid::new_v4(),
                        name: format!("Colour {}", styles.len() + 1),
                        value: desegnos_core::ElementTextStyle::default().color,
                    };
                    s.execute(Command::AddColourStyle { style }, cx);
                }),
            ),
        ));
        let text_heading = heading(
            "Text styles",
            crate::ui::dock_link_action("styles-add-text", "Add text style", cx).on_click(
                cx.listener(|s, _, _, cx| {
                    let styles = &s.session.project().styles.text;
                    let defaults = desegnos_core::ElementTextStyle::default();
                    let style = desegnos_core::TextStyle {
                        id: Uuid::new_v4(),
                        name: format!("Text {}", styles.len() + 1),
                        font_family: defaults.font_family,
                        size: defaults.size,
                        weight: defaults.weight,
                        line_height: defaults.line_height,
                        letter_spacing: defaults.letter_spacing,
                        italic: defaults.italic,
                    };
                    s.execute(Command::AddTextStyle { style }, cx);
                }),
            ),
        );
        for style in styles.colours {
            let id = style.id;
            let name = style.name.clone();
            let value = style.value.clone();
            let row = div()
                .flex()
                .flex_col()
                .gap_1()
                .w_full()
                .child(self.commit_input(
                    &format!("style-name-{id}"),
                    "",
                    name.clone(),
                    window,
                    cx,
                    move |s, name, cx| {
                        s.update_colour_style(id, |style| style.name = name.trim().to_owned(), cx);
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w_0().child(self.colour_field(
                            &format!("style-value-{id}"),
                            &format!("{name} colour"),
                            Some(value.as_str()),
                            false,
                            "#ffffff",
                            false,
                            "colour-style",
                            move |s: &mut AppView, value: Option<String>, cx| {
                                s.update_colour_style(
                                    id,
                                    |style| style.value = value.unwrap_or_default(),
                                    cx,
                                );
                            },
                            window,
                            cx,
                        )))
                        .child(self.row_toggle(
                            format!("delete-colour-{id}"),
                            "close", 13.,
                            false,
                            move |s, cx| {
                                s.execute(Command::RemoveColourStyle { id }, cx);
                            },
                            cx,
                        )),
                );
            body = body.child(row);
        }
        body = body.child(text_heading);
        for style in styles.text {
            let id = style.id;
            let name = style.name.clone();
            let key = format!("text-style-{id}");
            let open_style = self.section_open(&key);
            let t = crate::theme::tokens(cx);
            let head = div()
                .id(SharedString::from(format!("text-style-head-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_SM))
                .cursor_pointer()
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if open_style {
                            icon("chevron-down", 12., t.muted)
                        } else {
                            icon("chevron-right", 12., t.muted)
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.text)
                        .child(name.clone()),
                )
                .on_click(cx.listener({
                    let key = format!("text-style-{id}");
                    move |s, _, _, cx| s.toggle_layer_section(&key, cx)
                }));
            body = body.child(head);
            if open_style {
                let mut details = div().flex().flex_col().gap_1().w_full().pl_2();
                details = details.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .child(div().flex_1().min_w_0().child(self.commit_input(
                            &format!("text-style-name-{id}"),
                            "",
                            name,
                            window,
                            cx,
                            move |s, name, cx| {
                                s.update_text_style(
                                    id,
                                    |style| style.name = name.trim().to_owned(),
                                    cx,
                                );
                            },
                        )))
                        .child(self.row_toggle(
                            format!("delete-text-style-{id}"),
                            "close",
                            13.,
                            false,
                            move |s, cx| {
                                s.execute(Command::RemoveTextStyle { id }, cx);
                            },
                            cx,
                        )),
                );
                details = details.child(self.commit_input(
                    &format!("text-style-font-{id}"),
                    "Font family",
                    style.font_family.clone(),
                    window,
                    cx,
                    move |s, font, cx| {
                        s.update_text_style(id, |style| style.font_family = font, cx);
                    },
                ));
                let mut grid = div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(crate::theme::PROPS_ROW))
                    .w_full();
                for (field, prefix, value) in [
                    ("size", "S", style.size),
                    ("weight", "W", f64::from(style.weight)),
                    ("line-height", "LH", style.line_height),
                    ("letter-spacing", "LS", style.letter_spacing),
                ] {
                    grid = grid.child(self.field_number(
                        &format!("text-style-{field}-{id}"),
                        prefix,
                        None,
                        Some(value),
                        "",
                        move |s, text, cx| {
                            let Ok(value) = text.trim().parse::<f64>() else {
                                return;
                            };
                            s.update_text_style(
                                id,
                                move |style| match field {
                                    "size" => style.size = value,
                                    "weight" => style.weight = value as u16,
                                    "line-height" => style.line_height = value,
                                    _ => style.letter_spacing = value,
                                },
                                cx,
                            );
                        },
                        property_fields::FieldRule::number(None, None),
                        window,
                        cx,
                    ));
                }
                details = details.child(grid);
                let italic = style.italic;
                details = details.child(
                    crate::ui::check_row(format!("text-style-italic-{id}"), "Italic", italic, cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.update_text_style(id, |style| style.italic = !italic, cx);
                        })),
                );
                body = body.child(details);
            }
        }
        self.property_section(SECTION, "Styles", body, cx)
    }

    fn jump_to_view(&mut self, id: Uuid) {
        if let Some(view) = self
            .session
            .project()
            .views
            .iter()
            .find(|view| view.id == id)
            .cloned()
        {
            self.camera = [view.x + LEFT, view.y + TOP, view.zoom];
        }
    }
    fn views_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("views");
        let views = self.session.project().views.clone();
        let has_views = !views.is_empty();
        let t = crate::theme::tokens(cx);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pl(px(crate::theme::SPACE_5));
        for view in views {
            let id = view.id;
            let name = view.name.clone();
            let mut row = div()
                .id(SharedString::from(format!("view-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .rounded(px(crate::theme::RADIUS_SM))
                .hover(move |d| d.bg(t.surface_muted));
            if self
                .cache
                .get("view-rename")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                == Some(id)
            {
                let key = "view-rename-input";
                let fresh = !self.fields.contains(key);
                let state =
                    self.fields
                        .state(key, name.clone(), FieldMode::Single, window, cx);
                if fresh {
                    state.update(cx, |input, cx| input.focus(window, cx));
                    cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
                        if matches!(event, InputEvent::Blur)
                            || matches!(event, InputEvent::PressEnter { secondary: false })
                        {
                            let name = input.read(cx).value().trim().to_owned();
                            if !name.is_empty() {
                                s.rename_saved_view(id, name, cx);
                            }
                            s.cache.remove("view-rename");
                            s.fields.reset(key);
                            window.focus(&s.focus);
                            cx.notify();
                        }
                    })
                    .detach();
                }
                row = row.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(Input::new(&state).small()),
                );
            } else {
                row = row
                    .child(
                        layer_row_content(SharedString::from(format!("view-jump-{id}")))
                            .truncate()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .cursor_pointer()
                            .tooltip(crate::ui::tip(format!(
                                "Go to {name} · double-click to rename"
                            )))
                            .child(icon("canvas", 12., t.muted))
                            .child(name.clone())
                            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                                let double = matches!(e, ClickEvent::Mouse(mouse) if mouse.up.click_count >= 2);
                                if double {
                                    s.fields.reset("view-rename-input");
                                    s.cache.insert("view-rename".into(), json!(id));
                                } else {
                                    s.jump_to_view(id);
                                }
                                cx.notify();
                            })),
                    )
                    .child(self.row_toggle(
                        format!("view-delete-{id}"),
                        "trash", 13.,
                        false,
                        move |s, cx| s.execute(Command::RemoveNamedView { view_id: id }, cx),
                        cx,
                    )
                    .tooltip(crate::ui::tip("Delete view")))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            s.jump_to_view(id);
                            s.open_layer_menu(e, window, cx);
                        }),
                    );
            }
            body = body.child(row);
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2));
        section = section.child(self.layer_section_header(
            "views",
            "Views",
            Some(("layers-add-view", "Save the current view", |s, cx| {
                s.save_view("", cx)
            })),
            cx,
        ));
        if open && has_views {
            section = section.child(body);
        }
        section
    }
    fn select_layer_boundary(&mut self, page_id: Uuid, size_id: Uuid, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.select_boundary(page_id, size_id);
    }
    fn boundary_sections(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.layer_search.prepare(&self.session, query);
        let project = Rc::new(self.session.project().clone());
        let collapsed = Rc::new(self.collapsed_layers.clone());
        let mut support = None;
        let keep_all_rows = self.cache.contains_key("layer-rename") || cx.has_active_drag();
        let mut boundaries = vec![];
        for page in &project.pages {
            for size in &page.sizes {
                boundaries.push((page.id, size));
            }
        }
        boundaries.sort_by(|first, second| {
            first
                .1
                .y
                .partial_cmp(&second.1.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(
                    first
                        .1
                        .x
                        .partial_cmp(&second.1.x)
                        .unwrap_or(std::cmp::Ordering::Equal),
                )
                .then(first.1.id.cmp(&second.1.id))
        });
        let mut groups = div().flex().flex_col().gap_1().w_full();
        for (page_id, size) in boundaries {
            let Some(page) = project.page(page_id).ok() else {
                continue;
            };
            let name = boundary_label(page, &size);
            let section_key = format!("boundary:{}", size.id);
            let open = !query.is_empty() || self.section_open(&section_key);
            let filter = !query.is_empty() && !name.to_lowercase().contains(query);
            let (elements, keep) = if open {
                self.layer_search.elements(&project, page, size.id, filter)
            } else {
                (Vec::new(), None)
            };
            if let Some(keep) = &keep
                && keep.is_empty()
            {
                continue;
            }
            let rows = boundary_rows(&elements, &collapsed, keep.as_ref(), open);
            if open && self.boundary == Some((page_id, size.id)) {
                self.layer_search.remember_navigation((page_id, size.id), &collapsed, &rows);
            }
            let count = if open {
                elements.len()
            } else {
                size.elements.len()
            };
            let selected = self.boundary == Some((page_id, size.id))
                && !self.selected.is_some_and(|(page, _, layout)| (page, layout) == (page_id, size.id))
                && !self.additional.iter().any(|&(page, _, layout)| (page, layout) == (page_id, size.id));
            let theme = crate::theme::tokens(cx);
            let mut head = div()
                .id(SharedString::from(format!("boundary-{}", size.id)))
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_1))
                .rounded(px(crate::theme::RADIUS_SM));
            if selected {
                head = head
                    .bg(theme.selected)
                    .hover(move |d| d.bg(theme.selected));
            } else {
                head = head.hover(move |d| d.bg(theme.surface_muted));
            }
            if count == 0 {
                head = head.child(div().w(px(20.)).flex_shrink_0());
            } else {
                let key = format!("boundary:{}", size.id);
                head = head.child(
                    layer_fold_control(SharedString::from(format!("boundary-fold-{}", size.id)))
                        .hover(move |d| d.text_color(theme.text))
                        .child(if open {
                            icon("chevron-down", 12., theme.muted)
                        } else {
                            icon("chevron-right", 12., theme.muted)
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.toggle_layer_section(&key, cx);
                            cx.stop_propagation();
                        })),
                );
            }
            let size_id = size.id;
            let fallback_rect = size.rect();
            let label = layer_row_content(SharedString::from(format!("boundary-select-{size_id}")))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(rgba(0x00000000))
                .bg(rgba(0x00000000))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(theme.text)
                .cursor_pointer()
                .tooltip(crate::ui::tip(page.path.clone()))
                .when(selected, |d| {
                    d.bg(theme.selected).border_color(theme.accent)
                })
                .when(!selected, move |d| {
                    d.hover(move |d| d.bg(theme.surface_muted))
                })
                .child(icon(boundary_icon(page.output), 13., theme.muted))
                .child(div().truncate().child(name.clone()))
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    s.select_layer_boundary(page_id, size_id, cx);
                    if event.click_count() >= 2 {
                        let rect = s
                            .canvas_project()
                            .page(page_id)
                            .ok()
                            .and_then(|p| p.size(size_id))
                            .map(|sz| sz.rect())
                            .unwrap_or(fallback_rect);
                        s.camera = s.fit_camera(w, rect);
                        s.detail_motion = None;
                    }
                    w.focus(&s.focus);
                    cx.notify();
                }));
            head = head.child(label).child(self.row_toggle(
                format!("delete-boundary-{}", size.id),
                "trash", 13.,
                false,
                move |s, cx| s.delete_boundary(page_id, size_id, cx),
                cx,
            )
            .tooltip(crate::ui::tip("Delete boundary")));
            head = head.on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                s.drop_layer(
                    drag,
                    json!({"page": page_id, "size": size_id, "parent": null, "index": count}),
                    cx,
                );
            }));
            head = head.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    s.select_layer_boundary(page_id, size_id, cx);
                    s.open_layer_menu(e, window, cx);
                }),
            );
            if let Some(overlay) = self.reveal_overlay(LayerReveal::Boundary(size.id)) {
                head = head.relative().child(overlay);
            }
            let mut group = div()
                .id(SharedString::from(format!("boundary-group-{}", size.id)))
                .flex()
                .flex_col()
                .gap(px(LAYER_ROW_GAP))
                .w_full()
                .border_t_1()
                .border_color(crate::theme::tokens(cx).border_soft)
                .pt(px(crate::theme::SPACE_2));
            group = group.child(head);
            if open {
                let marker = self
                    .cache
                    .get("layer-drop")
                    .filter(|hint| hint["size"] == json!(size.id))
                    .and_then(|hint| {
                        let id = hint["element"].as_str().and_then(|id| Uuid::parse_str(id).ok())?;
                        let at = DropAt::parse(hint["at"].as_str()?);
                        let target = rows.iter().position(|row| row.element.id == id)?;
                        Some((drop_marker_row(&rows, target, at), at, rows[target].depth))
                    });
                let row_count = rows.len();
                let marker_at = move |index| {
                    marker
                        .filter(|(anchor, _, _)| *anchor == index)
                        .map(|(_, at, depth)| (at, depth))
                };
                if row_count > LAYER_VIRTUAL_THRESHOLD && !keep_all_rows {
                    let reveal = rows
                        .iter()
                        .position(|row| self.layers_reveal == Some(LayerReveal::Element(row.element.id)))
                        .map(|index| (index, self.layers_reveal_bounds.clone()));
                    let owner = cx.entity().downgrade();
                    let project = project.clone();
                    let collapsed = collapsed.clone();
                    let support = support
                        .get_or_insert_with(|| Rc::new(LayerSupport::new(&project)))
                        .clone();
                    group = group.child(LayerRowsViewport {
                        count: row_count,
                        reveal,
                        render: Box::new(move |range, window, cx| {
                            owner
                                .update(cx, |app, cx| {
                                    let rows = boundary_rows(&elements, &collapsed, keep.as_ref(), true);
                                    range
                                        .map(|index| {
                                            let row = &rows[index];
                                            app.element_row(
                                                page_id,
                                                size_id,
                                                row,
                                                support.row(&project, page_id, row.element.id),
                                                marker_at(index),
                                                window,
                                                cx,
                                            )
                                            .into_any_element()
                                        })
                                        .collect()
                                })
                                .unwrap_or_default()
                        }),
                    });
                } else {
                    for (index, row) in rows.iter().enumerate() {
                        let support = support
                            .get_or_insert_with(|| Rc::new(LayerSupport::new(&project)))
                            .row(&project, page_id, row.element.id);
                        group = group.child(self.element_row(
                            page_id,
                            size_id,
                            row,
                            support,
                            marker_at(index),
                            window,
                            cx,
                        ));
                    }
                }
            }
            groups = groups.child(group);
        }
        groups
    }
    fn layer_picked(&self, id: Uuid) -> bool {
        self.selected.is_some_and(|(_, element, _)| element == id)
            || self.additional.iter().any(|&(_, element, _)| element == id)
    }
    #[allow(clippy::too_many_arguments)]
    fn element_row(
        &mut self,
        page: Uuid,
        size: Uuid,
        row: &LayerRow<'_>,
        support: LayerRowSupport<'_>,
        marker: Option<(DropAt, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = row.element.id;
        let label = row.element.label();
        let linked = row.element.link.is_some();
        let LayerRowSupport {
            movable,
            linked_name,
            has_behaviour,
        } = support;
        let mut title = label.clone();
        if let Some(name) = linked_name {
            title = format!("{title} · linked as {name}");
        }
        if movable {
            title = format!("{title} · double-click to rename");
        }
        let target = (page, id, size);
        let picked = self.layer_picked(id);
        let renaming = self
            .cache
            .get("layer-rename")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            == Some(id);
        let t = crate::theme::tokens(cx);
        let mut line = div()
            .id(SharedString::from(format!("layer-{id}")))
            .h(px(ROW_HEIGHT))
            .min_h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap(px(1.))
            .pr(px(crate::theme::SPACE_2))
            .rounded(px(crate::theme::RADIUS_SM))
            .overflow_hidden()
            .tooltip(crate::ui::tip(title));
        if picked {
            line = line
                .bg(t.selected)
                .hover(move |d| d.bg(t.selected))
                .active(move |d| d.bg(t.selected));
        } else {
            line = line
                .hover(move |d| d.bg(t.surface_muted))
                .active(move |d| d.bg(t.surface_sunken));
        }
        if matches!(marker, Some((DropAt::Into, _))) {
            line = line.border_1().border_color(t.accent);
        }
        line = line.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, _, window, cx| {
                if renaming {
                    return;
                }
                s.layers_cursor = Some(id);
                window.focus(&s.layers_focus);
                cx.notify();
            }),
        );
        line = line.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                if !renaming && s.selected != Some(target) && !s.additional.contains(&target) {
                    s.selected = Some(target);
                    s.additional.clear();
                    s.selected_items.clear();
                    s.reference = None;
                    s.pointer = None;
                    s.boundary = Some((page, size));
                }
                s.open_layer_menu(e, window, cx);
            }),
        );
        if row.element.kind.holds_children() && !row.element.children.is_empty() {
            let collapsed = !row.open;
            line = line.child(
                layer_fold_control(SharedString::from(format!("layer-fold-{id}")))
                    .hover(move |d| d.text_color(t.text))
                    .child(if collapsed {
                        icon("chevron-right", 12., t.muted)
                    } else {
                        icon("chevron-down", 12., t.muted)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.collapsed_layers.remove(&id) {
                            s.collapsed_layers.insert(id);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        } else {
            line = line.child(div().w(px(20.)).flex_none());
        }
        if renaming {
            let key = "layer-rename-input";
            let fresh = !self.fields.contains(key);
            let state = self.fields.state(
                key,
                row.element.name.clone().unwrap_or_default(),
                FieldMode::Single,
                window,
                cx,
            );
            if fresh {
                state.update(cx, |input, cx| input.focus(window, cx));
                cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
                    if matches!(event, InputEvent::Blur)
                        || matches!(event, InputEvent::PressEnter { secondary: false })
                    {
                        let name = input.read(cx).value().to_string();
                        s.commit_layer_name(page, size, id, name, cx);
                        s.cache.remove("layer-rename");
                        s.fields.reset(key);
                        window.focus(&s.focus);
                        cx.notify();
                    }
                })
                .detach();
            }
            line = line.child(div().flex_1().min_w_0().child(Input::new(&state).small()));
        } else {
            let name = row.element.name.clone().unwrap_or_default();
            let mut select = div()
                .id(SharedString::from(format!("layer-select-{id}")))
                .flex_1()
                .min_w(px(0.))
                .h(px(24.))
                .min_h(px(24.))
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .cursor_pointer()
                .text_size(px(crate::theme::TEXT_XS))
                .child(if linked {
                    icon("linked-copies", 12., t.muted)
                } else {
                    icon(kind_icon(&row.element.kind), 12., t.muted)
                })
                .child(
                    div()
                        .truncate()
                        .text_color(if name.trim().is_empty() {
                            t.muted
                        } else {
                            t.text
                        })
                        .child(label.clone()),
                );
            if !row.element.visible {
                select = select.opacity(0.55);
            }
            line = line.child(
                select
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        let double =
                            matches!(e, ClickEvent::Mouse(mouse) if mouse.up.click_count >= 2);
                        if double && movable {
                            s.fields.reset("layer-rename-input");
                            s.cache.insert("layer-rename".into(), json!(id));
                            cx.notify();
                            return;
                        }
                        let additive = e.modifiers().shift
                            || e.modifiers().control
                            || e.modifiers().platform;
                        s.select_element(page, size, id, additive, w, cx);
                    })),
            );
        }
        if has_behaviour {
            line = line.child(
                div()
                    .id(SharedString::from(format!("layer-behaviour-{id}")))
                    .flex_none()
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(t.annotation)
                    .tooltip(crate::ui::tip("Has a behaviour"))
                    .child(icon("code", 12., t.annotation)),
            );
        }
        let locked = row.element.locked;
        let visible = row.element.visible;
        let group = SharedString::from(format!("layer-row-{size}-{id}"));
        line = line.group(group.clone());
        let focused = self.layers_cursor == Some(id) && self.layers_focus.is_focused(window);
        let locks = if locked || focused { 1. } else { 0. };
        let eyes = if !visible || focused { 1. } else { 0. };
        line = line.child(self.row_toggle(
            format!("layer-lock-{id}"),
            if locked { "lock" } else { "unlock" }, 13.,
            locked,
            move |s, cx| {
                let Some(hit) = s.layer_hit(page, size, id) else {
                    return;
                };
                let locked = !hit.element.locked;
                s.execute(
                    Command::UpdateElements {
                        page_id: page,
                        patches: vec![ElementPatch {
                            id,
                            locked: Some(locked),
                            size_id: Some(size),
                            ..Default::default()
                        }],
                    },
                    cx,
                );
            },
            cx,
        ).tooltip(crate::ui::tip(if locked { "Unlock" } else { "Lock" })).opacity(locks).group_hover(group.clone(), |d| d.opacity(1.)));
        line = line.child(self.row_toggle(
            format!("layer-eye-{id}"),
            if visible { "eye" } else { "eye-off" }, 13.,
            !visible,
            move |s, cx| {
                let Some(hit) = s.layer_hit(page, size, id) else {
                    return;
                };
                let visible = !hit.element.visible;
                s.execute(
                    Command::UpdateElements {
                        page_id: page,
                        patches: vec![ElementPatch {
                            id,
                            visible: Some(visible),
                            size_id: Some(size),
                            ..Default::default()
                        }],
                    },
                    cx,
                );
            },
            cx,
        ).tooltip(crate::ui::tip(if visible { "Hide" } else { "Show" })).opacity(eyes).group_hover(group.clone(), |d| d.opacity(1.)));
        line = line.child(self.row_toggle(
            format!("layer-delete-{id}"),
            "trash", 13.,
            false,
            move |s, cx| {
                s.execute(layer_deletion(vec![(page, id)], vec![], vec![]), cx);
            },
            cx,
        ).tooltip(crate::ui::tip("Delete layer")).opacity(if focused { 1. } else { 0. }).group_hover(group, |d| d.opacity(1.)));
        let payload = LayerDrag {
            project: self.session.project().id,
            targets: if picked {
                self.selection()
                    .iter()
                    .map(|hit| (hit.page, hit.element.id, hit.size))
                    .collect()
            } else {
                vec![target]
            },
        };
        let can_contain = row.element.kind.holds_children();
        let (parent, index, child_count) = (row.parent, row.index, row.element.children.len());
        let mut row_box = div().relative().pl(px((row.depth * 12) as f32)).w_full();
        if let Some(overlay) = self.reveal_overlay(LayerReveal::Element(id)) {
            row_box = row_box.relative().child(overlay);
        }
        if movable {
            line = line
                .cursor(CursorStyle::OpenHand)
                .on_drag(payload, |payload: &LayerDrag, _, _, cx| {
                    cx.new(|_| payload.clone())
                })
                .on_drag_move::<LayerDrag>(cx.listener(move |s, e: &DragMoveEvent<LayerDrag>, _, cx| {
                    let position = e.event.position;
                    let drag = e.drag(cx);
                    if drag.project != s.session.project().id
                        || !e.bounds.contains(&position)
                        || !s.layers_scroll.bounds().contains(&position)
                        || !drag.targets.iter().any(|&(p, source, sz)| p == page && sz == size && source != id)
                    {
                        if s.cache.get("layer-drop").is_some_and(|hint| {
                            hint["element"].as_str().and_then(|value| Uuid::parse_str(value).ok()) == Some(id)
                                && hint["size"].as_str().and_then(|value| Uuid::parse_str(value).ok()) == Some(size)
                        }) {
                            s.cache.remove("layer-drop");
                            cx.notify();
                        }
                        return;
                    }
                    let offset = f32::from(position.y - e.bounds.top())
                        / f32::from(e.bounds.size.height).max(1.);
                    let at = drop_position(can_contain, offset);
                    let (to_parent, to_index) = drop_target_at(id, parent, index, child_count, at);
                    let value = json!({
                        "page": page,
                        "size": size,
                        "element": id,
                        "parent": to_parent,
                        "index": to_index,
                        "at": at.name()
                    });
                    if s.cache.get("layer-drop") != Some(&value) {
                        s.cache.insert("layer-drop".into(), value);
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                    let Some(target) = s.cache.get("layer-drop").cloned() else {
                        return;
                    };
                    if target["element"] != json!(id) || target["size"] != json!(size) {
                        return;
                    }
                    s.cache.remove("layer-drop");
                    s.drop_layer(drag, target, cx);
                    cx.stop_propagation();
                }));
        }
        let mut row_box = row_box.child(line);
        if let Some((at, depth)) = marker.filter(|(at, _)| *at != DropAt::Into) {
            let divider = div()
                .absolute()
                .left(px((depth * 12) as f32))
                .right_0()
                .h(px(2.))
                .bg(t.accent);
            row_box = row_box.child(if at == DropAt::Before {
                divider.top_0()
            } else {
                divider.bottom_0()
            });
        }
        row_box
    }
    fn reference_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let Some(items) = reference_rows(
            &self.session.project().reference,
            query,
            self.section_open("reference"),
        ) else {
            return div();
        };
        let mut body = Self::item_section_body();
        for (id, label, icon_name) in items {
            let picked = self.reference == Some(id)
                || self.selected_items.contains(&CanvasItem::Reference(id));
            let row = self.selectable_item_row(
                CanvasItem::Reference(id),
                id,
                "reference",
                label,
                icon_name,
                crate::theme::tokens(cx).muted,
                picked,
                Some(crate::theme::TEXT_SM),
                None,
                None,
                cx,
            );
            body = body.child(
                row.child(self.row_toggle(
                    format!("delete-reference-{id}"),
                    "trash", 13.,
                    false,
                    move |s, cx| {
                        s.execute(layer_deletion(vec![], vec![id], vec![]), cx);
                    },
                    cx,
                ))
                .tooltip(crate::ui::tip("Delete reference item")),
            );
        }
        self.item_section("reference", "Reference", body, cx)
    }
    fn linked_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let mut linked = self
            .session
            .project()
            .linked
            .values()
            .cloned()
            .collect::<Vec<_>>();
        linked.sort_by(|first, second| first.name.cmp(&second.name));
        let linked = linked
            .into_iter()
            .filter(|definition| definition.name.to_lowercase().contains(query))
            .collect::<Vec<_>>();
        if linked.is_empty() {
            return div();
        }
        let mut body = Self::item_section_body();
        for definition in linked {
            let id = definition.id;
            let name = definition.name.clone();
            let t = crate::theme::tokens(cx);
            body = body.child(
                div()
                    .id(SharedString::from(format!("linked-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .h(px(crate::theme::CONTROL_MD))
                    .min_h(px(crate::theme::CONTROL_MD))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|s, e: &MouseDownEvent, window, cx| {
                            s.open_layer_menu(e, window, cx)
                        }),
                    )
                    .child(
                        layer_row_content(SharedString::from(format!("linked-row-{id}")))
                            .cursor_pointer()
                            .tooltip(crate::ui::tip(format!("Linked element {name}")))
                            .child(icon("linked-copies", 12., t.muted))
                            .child(div().truncate().child(name))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.cache.insert("linked-selection".into(), json!(id));
                                s.show_panel("linked", cx);
                            })),
                    )
                    .child(self.row_toggle(
                        format!("delete-linked-{id}"),
                        "trash", 13.,
                        false,
                        move |s, cx| {
                            s.execute(Command::RemoveLinkedDefinition { id }, cx);
                        },
                        cx,
                    )
                    .tooltip(crate::ui::tip("Delete linked element"))),
            );
        }
        self.item_section("linked", "Linked", body, cx)
    }
    fn pointer_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let pointers = self
            .session
            .project()
            .pointers
            .iter()
            .map(|pointer| {
                (
                    pointer.id,
                    self.pointer_label(pointer),
                    pointer.is_broken(self.session.project()),
                )
            })
            .filter(|(_, label, _)| label.to_lowercase().contains(query))
            .collect::<Vec<_>>();
        if pointers.is_empty() {
            return div();
        }
        let mut body = Self::item_section_body();
        for (id, label, broken) in pointers {
            let picked = self.pointer == Some(id)
                || self.selected_items.contains(&CanvasItem::Pointer(id));
            let t = crate::theme::tokens(cx);
            let colour = if broken { t.warning } else { t.muted };
            let row = self.selectable_item_row(
                CanvasItem::Pointer(id),
                id,
                "pointer",
                label.clone(),
                "arrow-right",
                colour,
                picked,
                Some(crate::theme::TEXT_XS),
                Some(colour),
                Some(label.into()),
                cx,
            );
            body = body.child(
                row.child(self.row_toggle(
                    format!("delete-pointer-{id}"),
                    "trash", 13.,
                    false,
                    move |s, cx| {
                        s.execute(
                            Command::DeleteItems {
                                elements: vec![].into(),
                                reference_ids: vec![],
                                pointer_ids: vec![id],
                                request_ids: vec![],
                                page_ids: vec![],
                                size_ids: vec![],
                                linked_ids: vec![],
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .tooltip(crate::ui::tip("Delete pointer")),
            );
        }
        self.item_section("pointers", "Pointers", body, cx)
    }
    fn pointer_label(&self, pointer: &desegnos_core::Pointer) -> String {
        let comment = pointer
            .comment
            .trim()
            .split('\n')
            .next()
            .unwrap_or_default();
        if !comment.is_empty() {
            return comment.to_owned();
        }
        format!(
            "{} → {}",
            self.endpoint_name(&pointer.from),
            self.endpoint_name(&pointer.to)
        )
    }
    pub(super) fn endpoint_name(&self, endpoint: &impl Endpoint) -> String {
        endpoint.name(self)
    }
    fn open_layer_menu(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.cache.contains_key("layer-menu") {
            self.layer_menu_return = window.focused(cx);
        }
        let cursor = LAYER_MENU_ACTIONS
            .iter()
            .position(|action| self.menu_action_enabled(action))
            .unwrap_or_default();
        self.cache.insert(
            "layer-menu".into(),
            json!({
                "x": f32::from(e.position.x),
                "y": f32::from(e.position.y),
                "cursor": cursor,
            }),
        );
        window.focus(&self.layer_menu_focus);
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn close_layer_menu(&mut self, window: &mut Window) {
        self.cache.remove("layer-menu");
        if let Some(handle) = self.layer_menu_return.take() {
            window.focus(&handle);
        }
    }
    fn layer_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cursor = self
            .cache
            .get("layer-menu")
            .and_then(|menu| menu["cursor"].as_u64())
            .unwrap_or_default() as usize;
        let Some((enabled, current)) = Self::menu_enabled(
            LAYER_MENU_ACTIONS.len(),
            |index| self.menu_action_enabled(&LAYER_MENU_ACTIONS[index]),
            |index| index == cursor,
        ) else {
            return;
        };
        let key = normalized(event.keystroke.key.as_str());
        if key == "escape" {
            self.close_layer_menu(window);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key == "enter" {
            let action = LAYER_MENU_ACTIONS[enabled[current]].to_owned();
            self.close_layer_menu(window);
            self.perform(&action, "", window, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(next) = Self::menu_move(enabled.len(), Some(current), &key) else {
            return;
        };
        let cursor = enabled[next];
        if let Some(menu) = self.cache.get_mut("layer-menu") {
            menu["cursor"] = json!(cursor);
        }
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn render_layer_menu(&self, window: &Window, cx: &Context<Self>) -> Div {
        let Some(menu) = self.cache.get("layer-menu") else {
            return div();
        };
        let items = 11.0f32;
        let size = window.viewport_size();
        let x = (menu["x"].as_f64().unwrap_or_default() as f32)
            .max(8.)
            .min(f32::from(size.width) - MENU_WIDTH - 8.);
        let y = (menu["y"].as_f64().unwrap_or_default() as f32)
            .max(8.)
            .min(f32::from(size.height) - (items * 28. + 16.) - 8.);
        let cursor = menu["cursor"].as_u64().unwrap_or_default();
        let mut panel = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_WIDTH))
            .py(px(crate::theme::SPACE_1))
            .rounded(px(crate::theme::RADIUS_MD))
            .bg(crate::theme::tokens(cx).surface_raised)
            .border_1()
            .border_color(crate::theme::tokens(cx).border)
            .shadow_lg()
            .track_focus(&self.layer_menu_focus)
            .on_key_down(cx.listener(Self::layer_menu_key))
            .on_mouse_down_out(cx.listener(|s, _, window, cx| {
                if s.cache.contains_key("layer-menu") {
                    s.close_layer_menu(window);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
        for (index, action) in LAYER_MENU_ACTIONS.iter().enumerate() {
            let enabled = self.menu_action_enabled(action);
            let (label, shortcut) = Self::action_binding(action).unwrap_or_else(|| (action.to_string(), String::new()));
            let mut row = div()
                .id(SharedString::from(format!("layer-menu-{action}")))
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(crate::theme::TEXT_SM))
                .child(div().flex_1().truncate().child(label))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(crate::theme::tokens(cx).muted)
                        .child(shortcut),
                );
            if enabled {
                row = row.cursor_pointer();
                if index as u64 == cursor {
                    row = row.bg(crate::theme::tokens(cx).selected);
                }
                row = row
                    .hover(move |d| d.bg(crate::theme::tokens(cx).surface_muted))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.close_layer_menu(w);
                        s.perform(action, "", w, cx);
                    }));
            } else {
                row = row.text_color(crate::theme::tokens(cx).faint);
            }
            panel = panel.child(row);
        }
        panel
    }
    fn menu_action_enabled(&self, action: &str) -> bool {
        let selection = self.selection();
        let items = !self.selected_items.is_empty() || self.reference.is_some();
        match action {
            "cut" | "copy" | "duplicate" => !selection.is_empty() || items,
            "paste" => self.cache.contains_key("clipboard"),
            "delete" => !selection.is_empty() || items || self.pointer.is_some(),
            "group" => {
                selection.len() >= 2
                    && selection
                        .iter()
                        .all(|hit| hit.page == selection[0].page)
            }
            "ungroup" => self.ungroup_target().is_some(),
            "forward" | "backward" => !selection.is_empty(),
            "renameLayer" => selection.len() == 1 || self.boundary.is_some(),
            "selectAll" => true,
            _ => false,
        }
    }
    pub(super) fn linked_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(id) = self
            .cache
            .get("linked-selection")
            .cloned()
            .and_then(|v| serde_json::from_value::<Uuid>(v).ok())
        else {
            return content;
        };
        let Some(definition) = self.session.project().linked.get(&id).cloned() else {
            return content;
        };
        let instances = self
            .hits
            .iter()
            .filter(|h| {
                self.session
                    .project()
                    .element(h.element.id)
                    .is_some_and(|(_, e)| e.link == Some(id))
            })
            .map(|h| h.element.id)
            .collect::<BTreeSet<_>>();
        content = content.child(self.fields.surface_input(
            &format!("linked-name-{id}"),
            "Name",
            definition.name.clone(),
            FieldMode::Single,
            window,
            cx,
        ));
        if let Some(instance) = instances.first().copied() {
            content = content.child(self.button(
                "rename-linked",
                "Rename linked element",
                move |s, _, cx| {
                    let name = s.fields.value(&format!("linked-name-{id}"), cx);
                    let Some((page, _)) = s.session.project().element(instance) else {
                        return;
                    };
                    s.execute(
                        Command::UpdateElements {
                            page_id: page.id,
                            patches: vec![ElementPatch {
                                id: instance,
                                linked_name: Some(Some(name)),
                                ..Default::default()
                            }],
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        let placed_instances = instances.clone();
        content = content
            .child(format!("{} copies", instances.len()))
            .child(self.button(
                "place-linked",
                "Place a copy",
                move |s, _, cx| {
                    let project = s.session.project();
                    let Some((page, size)) = s
                        .active_layout_in(project)
                        .map(|(page, layout)| (page.id, layout.id))
                    else {
                        return;
                    };
                    if project.independent_layouts() && !placed_instances.is_empty()
                        && !placed_instances.iter().all(|id| {
                            project.element_with_size(*id).is_some_and(|(p, layout, _)| {
                                (p.id, layout.id) == (page, size)
                            })
                        })
                    {
                        s.error = Some("Linked copies must stay in the same layout.".into());
                        cx.notify();
                        return;
                    }
                    let mut element = empty_element(
                        ElementKind::Box,
                        Rect {
                            x: 40.,
                            y: 40.,
                            ..definition.master.rect
                        },
                    );
                    element.link = Some(id);
                    element.name = Some(definition.name.clone());
                    let index = s
                        .session
                        .project()
                        .page(page)
                        .ok()
                        .and_then(|p| p.size(size))
                        .map_or(0, |layout| layout.elements.len());
                    s.execute(
                        Command::InsertElements {
                            page_id: page,
                            parent_id: None,
                            index,
                            elements: vec![element],
                            picture_data_uri: None,
                            size_id: Some(size),
                        },
                        cx,
                    );
                },
                cx,
            ));
        if instances.is_empty() {
            content = content.child(self.button(
                "remove-unused-linked",
                "Remove unused linked element",
                move |s, _, cx| {
                    s.execute(Command::RemoveLinkedDefinition { id }, cx);
                    s.panel = None;
                },
                cx,
            ));
        }
        content
    }
    pub(super) fn link_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        if let Some(first) = selection.first()
            && self.session.project().independent_layouts()
            && selection.iter().any(|hit| (first.page, first.size) != (hit.page, hit.size))
        {
            return content.child("Linked copies must stay in the same layout.");
        }
        content = content.child("Choose the content every linked copy will share.");
        for hit in selection {
            let source_id = hit.element.id;
            let ids = ids.clone();
            content = content.child(self.button(
                &format!("link-source-{source_id}"),
                &format!("Use {}", hit.element.label()),
                move |s, _, cx| {
                    s.execute(
                        Command::LinkElements {
                            ids: ids.clone(),
                            source_id: Some(source_id),
                        },
                        cx,
                    );
                    s.panel = None;
                },
                cx,
            ));
        }
        content
    }
}

pub(super) trait Endpoint {
    fn name(&self, app: &AppView) -> String;
}

impl Endpoint for PointerSource {
    fn name(&self, app: &AppView) -> String {
        match self {
            Self::Element {
                page_id,
                element_id,
                size_id,
            } => app
                .hits
                .iter()
                .find(|hit| {
                    hit.page == *page_id
                        && hit.element.id == *element_id
                        && size_id.is_none_or(|size| hit.size == size)
                })
                .map(|hit| hit.element.label())
                .unwrap_or_else(|| "Missing source".into()),
            Self::Boundary { page_id, .. } => app
                .session
                .project()
                .page(*page_id)
                .map(|page| page.name.clone())
                .unwrap_or_else(|_| "Missing source".into()),
        }
    }
}

impl Endpoint for PointerTarget {
    fn name(&self, app: &AppView) -> String {
        match self {
            Self::Element {
                page_id,
                element_id,
                size_id,
            } => app
                .hits
                .iter()
                .find(|hit| {
                    hit.page == *page_id
                        && hit.element.id == *element_id
                        && size_id.is_none_or(|size| hit.size == size)
                })
                .map(|hit| hit.element.label())
                .unwrap_or_else(|| "Missing target".into()),
            Self::Boundary { page_id, .. } => app
                .session
                .project()
                .page(*page_id)
                .map(|page| page.name.clone())
                .unwrap_or_else(|_| "Missing target".into()),
            Self::Reference { item_id } => app
                .session
                .project()
                .reference
                .iter()
                .find(|item| item.id == *item_id)
                .map(reference_label)
                .unwrap_or_else(|| "Missing target".into()),
            Self::Url { url } => url.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn virtual_layer_rows_cover_partial_rows_and_respect_scroll_edges() {
        use super::{visible_layer_rows, LAYER_ROW_PITCH};
        assert_eq!(visible_layer_rows(480, -290., -1.), 0..0);
        assert_eq!(visible_layer_rows(480, 480. * LAYER_ROW_PITCH, 99999.), 0..0);
        assert_eq!(visible_layer_rows(480, -3., 58.), 0..3);
        assert_eq!(visible_layer_rows(480, 290.5, 349.), 9..14);
        assert_eq!(visible_layer_rows(480, 479. * LAYER_ROW_PITCH, 99999.), 478..480);
    }

    use super::{
        DropAt, LayerRow, LayerSearch, boundary_rows, drop_marker_row, drop_position,
        drop_target_at, first_run_blank, flatten_layers, matching_ids, resolve_drop,
        suggested_page_path,
    };
    use desegnos_core::{
        Appearance, CanvasTemplate, Command, Element, ElementKind, ElementPatch, PendingRequest,
        Project, Rect, ReferenceItem, ReferenceKind, Session, Viewport, empty_element,
    };
    use std::collections::BTreeSet;
    use uuid::Uuid;

    fn element(id: Uuid, children: Vec<Element>) -> Element {
        let mut element = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
        );
        element.id = id;
        element.name = Some("Row".into());
        element.children = children;
        element
    }

    #[test]
    fn drop_position_splits_before_into_and_after() {
        assert_eq!(drop_position(true, 0.1), DropAt::Before);
        assert_eq!(drop_position(true, 0.5), DropAt::Into);
        assert_eq!(drop_position(true, 0.9), DropAt::After);
        assert_eq!(drop_position(false, 0.5), DropAt::After);
        assert_eq!(drop_position(false, 0.4), DropAt::Before);
    }

    #[test]
    fn drop_targets_use_model_indices_while_rows_show_reversed() {
        let parent = element(
            Uuid::new_v4(),
            vec![element(Uuid::new_v4(), vec![]), element(Uuid::new_v4(), vec![])],
        );
        let roots = [element(Uuid::new_v4(), vec![]), parent];
        let rows = flatten_layers(&roots, &BTreeSet::new(), None);
        let [top, child_top, child_bottom, bottom] = rows.as_slice() else {
            panic!("Expected reverse z-order including both children");
        };
        assert!(std::ptr::eq(top.element, &roots[1]));
        assert!(std::ptr::eq(child_top.element, &roots[1].children[1]));
        assert!(std::ptr::eq(child_bottom.element, &roots[1].children[0]));
        assert!(std::ptr::eq(bottom.element, &roots[0]));
        assert_eq!(top.depth, 0);
        assert_eq!(child_top.depth, 1);
        let target = |row: &LayerRow<'_>, position| {
            drop_target_at(row.element.id, row.parent, row.index, row.element.children.len(), position)
        };
        assert_eq!(target(top, DropAt::Before), (None, 2));
        assert_eq!(target(top, DropAt::After), (None, 1));
        assert_eq!(drop_marker_row(&rows, 0, DropAt::After), 2);
        assert_eq!(drop_marker_row(&rows, 0, DropAt::Before), 0);
        let collapsed = flatten_layers(&roots, &BTreeSet::from([top.element.id]), None);
        assert_eq!(drop_marker_row(&collapsed, 0, DropAt::After), 0);
        assert_eq!(target(top, DropAt::Into), (Some(top.element.id), 2));
        assert_eq!(target(child_top, DropAt::Before), (Some(top.element.id), 2));
        assert_eq!(target(child_bottom, DropAt::After), (Some(top.element.id), 0));
    }

    #[test]
    fn resolving_a_drop_rejects_the_same_official_parent_and_shifts_siblings() {
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let id = Uuid::new_v4();
        assert_eq!(
            resolve_drop((page, size, id, None, 0), (page, size, None, 2)),
            Some((None, 1))
        );
        assert_eq!(
            resolve_drop((page, size, id, None, 3), (page, size, None, 1)),
            Some((None, 1))
        );
        assert_eq!(
            resolve_drop((page, size, id, None, 0), (page, size, Some(id), 0)),
            None
        );
        assert_eq!(
            resolve_drop((page, size, id, None, 0), (page, Uuid::new_v4(), None, 0)),
            None
        );
    }

    #[test]
    fn flattening_lists_top_layers_first_and_hides_collapsed_children() {
        let child = element(Uuid::new_v4(), vec![]);
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let rows = flatten_layers(std::slice::from_ref(&parent), &BTreeSet::new(), None);
        assert_eq!(
            rows.iter().map(|row| row.element.id).collect::<Vec<_>>(),
            vec![parent.id, child.id]
        );
        assert_eq!(rows[1].depth, 1);
        let collapsed = BTreeSet::from([parent.id]);
        let rows = flatten_layers(std::slice::from_ref(&parent), &collapsed, None);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn support_matches_link_lookup_even_when_nested_id_shadows_a_later_root() {
        use super::LayerSupport;
        use desegnos_core::{LinkedDefinition, link_location, nested_element_id, resolve_for_size};

        let mut project = Project::new(
            "Support".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let id = Uuid::new_v4();
        let definition = Uuid::new_v4();
        let shadow = nested_element_id(id, &[0]);
        let deep = nested_element_id(id, &[0, 0]);
        let name = "Définition";
        project.linked.insert(definition, LinkedDefinition {
            id: definition,
            name: name.into(),
            master: element(Uuid::new_v4(), vec![
                element(Uuid::new_v4(), vec![element(Uuid::new_v4(), vec![])]),
            ]),
        });
        let mut instance = element(id, vec![]);
        instance.link = Some(definition);
        project.pages[0].sizes[0].elements = vec![instance.clone()].into();
        let mut later = project.pages[0].clone();
        later.id = Uuid::new_v4();
        let mut shadowing = element(shadow, vec![]);
        shadowing.link = Some(definition);
        later.sizes[0].id = Uuid::new_v4();
        later.sizes[0].elements = vec![shadowing].into();
        project.pages.push(later);

        for expected in [None, Some(name)] {
            let support = LayerSupport::new(&project);
            for page in &project.pages {
                let rows = resolve_for_size(&project, page, page.base_size_id());
                for row in flatten_layers(&rows, &BTreeSet::new(), None) {
                    let id = row.element.id;
                    let oracle = link_location(&project, id)
                        .filter(|location| location.path.is_empty())
                        .and_then(|location| project.linked.get(&location.definition))
                        .map(|definition| definition.name.as_str());
                    let row = support.row(&project, page.id, id);
                    assert_eq!(row.linked_name, oracle);
                    assert!(!row.has_behaviour);
                }
            }
            let page = project.pages.iter().find(|page| page.base_size().elements[0].id == id).unwrap().id;
            assert!(support.row(&project, page, id).movable);
            assert!(!support.row(&project, page, shadow).movable);
            assert!(!support.row(&project, page, deep).movable);
            assert_eq!(support.row(&project, page, shadow).linked_name, expected);
            project.pages.reverse();
        }
    }

    #[test]
    fn support_uses_current_snapshot_after_pointer_removal_undo_and_preview() {
        use super::LayerSupport;
        use desegnos_core::{Pointer, PointerKind, PointerSource, PointerTarget};

        let mut project = Project::new(
            "Support".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page = project.pages[0].id;
        let id = Uuid::new_v4();
        let pointer_id = Uuid::new_v4();
        project.pages[0].sizes[0].elements = vec![element(id, vec![])].into();
        let mut session = Session::adopt(project).unwrap();
        let has = |project: &Project| {
            let support = LayerSupport::new(project);
            assert!(!support.row(project, Uuid::nil(), id).has_behaviour);
            assert!(support.row(project, page, id).movable);
            support.row(project, page, id).has_behaviour
        };
        assert!(!has(session.project()));
        session.execute(session.project().revision, Command::AddPointer {
            pointer: Pointer {
                id: pointer_id,
                from: PointerSource::Element { page_id: page, element_id: id, size_id: None },
                to: PointerTarget::Element { page_id: page, element_id: id, size_id: None },
                kind: PointerKind::Change,
                comment: "Changes on hover".into(),
                wiring: None,
                play: None,
                play_comment: String::new(),
            },
        }).unwrap();
        assert!(has(session.project()));
        let mut preview = session.project().clone();
        preview.pointers.clear();
        assert_eq!(preview.revision, session.project().revision);
        assert!(!has(&preview));
        assert!(has(session.project()));
        session.execute(session.project().revision, Command::RemovePointers {
            ids: vec![pointer_id],
        }).unwrap();
        assert!(!has(session.project()));
        session.undo().unwrap();
        assert!(has(session.project()));
        session.redo().unwrap();
        assert!(!has(session.project()));
    }

    #[test]
    fn collapsed_boundary_counts_and_search_follow_their_layout() {
        let mut project = Project::new(
            "Layers".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page = &mut project.pages[0];
        let desktop = page.base_size_id();
        let mut heading = element(Uuid::new_v4(), vec![]);
        heading.name = Some("Desktop heading".into());
        page.sizes[0].elements = vec![heading.clone(), element(Uuid::new_v4(), vec![])].into();
        let mut mobile = super::super::boundary_layout::geometry(&page.sizes[0]);
        mobile.id = Uuid::new_v4();
        mobile.width = 360;
        let mobile_id = mobile.id;
        let mut action = element(Uuid::new_v4(), vec![]);
        action.name = Some("Mobile action".into());
        mobile.elements.push(action.clone());
        page.sizes.push(mobile);
        let session = Session::adopt(project).unwrap();
        let project = session.project();
        let page = &project.pages[0];
        let mut search = LayerSearch::default();
        search.prepare(&session, "mobile");
        let (desktop_rows, desktop_matches) = search.elements(project, page, desktop, true);
        assert_eq!(desktop_rows.len(), 2);
        assert!(desktop_matches.unwrap().is_empty());
        let (mobile_rows, mobile_matches) = search.elements(project, page, mobile_id, true);
        assert_eq!(mobile_rows.len(), 1);
        assert_eq!(mobile_matches.unwrap(), BTreeSet::from([action.id]));
        search.prepare(&session, "desktop");
        assert_eq!(search.elements(project, page, desktop, true).1.unwrap(), BTreeSet::from([heading.id]));
        assert!(search.elements(project, page, mobile_id, true).1.unwrap().is_empty());
    }

    #[test]
    fn collapsed_boundaries_skip_flattening_but_keep_search_rows() {
        let child = element(Uuid::new_v4(), vec![]);
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let elements = std::slice::from_ref(&parent);
        assert!(boundary_rows(elements, &BTreeSet::new(), None, false).is_empty());
        assert_eq!(boundary_rows(elements, &BTreeSet::new(), None, true).len(), 2);

        let keep = matching_ids(elements, "row");
        let collapsed = BTreeSet::from([parent.id]);
        let rows = boundary_rows(elements, &collapsed, Some(&keep), true);
        assert_eq!(
            rows.iter().map(|row| row.element.id).collect::<Vec<_>>(),
            vec![parent.id, child.id]
        );
        assert_eq!(elements.len(), 1);
    }

    #[test]
    fn searching_keeps_matches_their_parents_and_children() {
        let child = element(Uuid::new_v4(), vec![]);
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let keep = matching_ids(std::slice::from_ref(&parent), "row");
        assert!(keep.contains(&parent.id) && keep.contains(&child.id));
        let keep = matching_ids(std::slice::from_ref(&parent), "nothing");
        assert!(keep.is_empty());
    }

    fn search_in_session(search: &mut LayerSearch, session: &Session, query: &str) -> BTreeSet<Uuid> {
        search.prepare(session, query);
        let project = session.project();
        let page = &project.pages[0];
        search.elements(project, page, page.base_size_id(), !query.is_empty()).1.unwrap()
    }

    #[test]
    fn layer_search_invalidates_on_edit_and_same_revision_workspace_replacement() {
        let mut project = Project::new(
            "Search".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page_id = project.pages[0].id;
        let mut original = element(Uuid::new_v4(), vec![]);
        original.name = Some("München".into());
        project.pages[0].sizes[0].elements = vec![original.clone()].into();
        let mut session = Session::adopt(project).unwrap();
        let mut search = LayerSearch::default();
        assert_eq!(search_in_session(&mut search, &session, "münchen"), BTreeSet::from([original.id]));
        assert!(search.misses.is_empty());
        assert!(search_in_session(&mut search, &session, "new layer").is_empty());
        assert_eq!(search.misses.len(), 1);
        assert!(search_in_session(&mut search, &session, "brand new layer").is_empty());
        assert_eq!(search.misses.len(), 1);
        assert_eq!(search_in_session(&mut search, &session, "münchen"), BTreeSet::from([original.id]));
        assert!(search.misses.is_empty());

        session.execute(
            session.project().revision,
            Command::UpdateElements {
                page_id,
                patches: vec![ElementPatch { id: original.id, name: Some(Some("Tōkyō".into())), ..Default::default() }],
            },
        ).unwrap();
        assert!(search_in_session(&mut search, &session, "münchen").is_empty());
        assert_eq!(search_in_session(&mut search, &session, "tōkyō"), BTreeSet::from([original.id]));
        assert!(search_in_session(&mut search, &session, "new layer").is_empty());

        let mut added = element(Uuid::new_v4(), vec![]);
        added.name = Some("New layer".into());
        session.execute(session.project().revision, Command::InsertElements {
            page_id,
            parent_id: None,
            index: 1,
            elements: vec![added.clone()],
            picture_data_uri: None,
            size_id: None,
        }).unwrap();
        assert_eq!(search_in_session(&mut search, &session, "new layer"), BTreeSet::from([added.id]));
        session.undo().unwrap();
        assert!(search_in_session(&mut search, &session, "new layer").is_empty());
        session.redo().unwrap();
        assert_eq!(search_in_session(&mut search, &session, "new layer"), BTreeSet::from([added.id]));
        assert!(search_in_session(&mut search, &session, "ellipse").is_empty());

        let mut replaced = session.project().clone();
        original.kind = ElementKind::Ellipse;
        original.name = None;
        replaced.pages[0].sizes[0].elements = vec![original.clone()].into();
        let replacement = Session::adopt(replaced).unwrap();
        assert_eq!(replacement.project().id, session.project().id);
        assert_eq!(replacement.project().revision, session.project().revision);
        assert_eq!(search_in_session(&mut search, &replacement, "ellipse"), BTreeSet::from([original.id]));
        assert!(search_in_session(&mut search, &replacement, "tōkyō").is_empty());
        assert!(search_in_session(&mut search, &replacement, "new layer").is_empty());
        search.prepare(&replacement, "");
        assert!(search.misses.is_empty());
    }

    #[test]
    fn first_run_action_only_appears_on_an_empty_blank_canvas() {
        let mut blank = Project::blank("Untitled".into(), Appearance::Light).unwrap();
        assert!(first_run_blank(&blank));
        blank.reference.push(ReferenceItem {
            id: Uuid::new_v4(),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 100.,
            },
            kind: ReferenceKind::Note {
                text: "Reference only".into(),
            },
        });
        assert!(!first_run_blank(&blank));
        blank.reference.clear();
        blank.requests.push(PendingRequest {
            id: Uuid::new_v4(),
            text: "Make a landing page".into(),
            attachments: vec![],
            targets: vec![],
            area: None,
            requested_at: "2026-01-01T00:00:00Z".into(),
            boundary_retry_order: vec![],
        });
        assert!(!first_run_blank(&blank));
        blank.requests.clear();
        blank.pages = CanvasTemplate::SocialImage.pages();
        assert!(!first_run_blank(&blank));
        let mut other = Project::untitled(
            "Website".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        other.pages.clear();
        assert!(!first_run_blank(&other));
    }

    #[test]
    fn page_paths_avoid_duplicates_and_reserved_words() {
        let paths = vec!["/page-1".to_owned()];
        assert_eq!(suggested_page_path("Page 1", &paths), "/page-1-2");
        assert_eq!(suggested_page_path("Assets", &[]), "/assets-page");
        assert_eq!(suggested_page_path("  ", &[]), "/page");
    }
    #[test]
    fn navigation_reuses_exact_rows_only_in_their_boundary_and_search_scope() {
        let mut project = Project::new(
            "Navigation".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let boundary = (page_id, size_id);
        let mut child = element(Uuid::new_v4(), vec![]);
        child.name = Some("Nested target".into());
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let bottom = element(Uuid::new_v4(), vec![]);
        project.pages[0].sizes[0].elements = vec![bottom.clone(), parent.clone()].into();
        let mut session = Session::adopt(project).unwrap();
        let mut state = LayerSearch::default();
        let mut collapsed = BTreeSet::new();

        let project = session.project();
        let page = &project.pages[0];
        state.prepare(&session, "");
        let (elements, _) = state.elements(project, page, size_id, false);
        let rows = flatten_layers(&elements, &collapsed, None);
        state.remember_navigation(boundary, &collapsed, &rows);
        let navigation = state.navigation.as_ref().unwrap();
        let ids = |state: &LayerSearch| {
            state.navigation.as_ref().unwrap().rows.iter().map(|row| row.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&state), vec![parent.id, child.id, bottom.id]);
        assert!(navigation.rows[0].has_children && navigation.rows[0].open);
        let first = navigation.rows.as_ptr();
        state.prepare(&session, "");
        state.remember_navigation(boundary, &collapsed, &rows);
        assert_eq!(state.navigation.as_ref().unwrap().rows.as_ptr(), first);
        assert!(!state.has_navigation((page_id, Uuid::new_v4()), &collapsed));
        assert!(!state.has_navigation((Uuid::new_v4(), size_id), &collapsed));

        collapsed.insert(parent.id);
        assert!(!state.has_navigation(boundary, &collapsed));
        let rows = flatten_layers(&elements, &collapsed, None);
        state.remember_navigation(boundary, &collapsed, &rows);
        assert_eq!(ids(&state), vec![parent.id, bottom.id]);
        assert!(!state.navigation.as_ref().unwrap().rows[0].open);

        state.prepare(&session, "target");
        assert!(!state.has_navigation(boundary, &collapsed));
        let (elements, keep) = state.elements(project, page, size_id, true);
        let rows = flatten_layers(&elements, &collapsed, keep.as_ref());
        state.remember_navigation(boundary, &collapsed, &rows);
        assert_eq!(ids(&state), vec![parent.id, child.id]);
        assert!(state.navigation.as_ref().unwrap().rows[0].open);

        session.execute(session.project().revision, Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id: child.id, name: Some(Some("Renamed".into())), ..Default::default()
            }],
        }).unwrap();
        state.prepare(&session, "target");
        assert!(!state.has_navigation(boundary, &collapsed));

        let project = session.project();
        let page = &project.pages[0];
        let (elements, keep) = state.elements(project, page, size_id, true);
        let rows = flatten_layers(&elements, &collapsed, keep.as_ref());
        state.remember_navigation(boundary, &collapsed, &rows);
        assert!(ids(&state).is_empty());
        let replacement = Session::adopt(project.clone()).unwrap();
        state.prepare(&replacement, "target");
        assert!(!state.has_navigation(boundary, &collapsed));
        session.undo().unwrap();
        state.prepare(&session, "target");
        assert!(!state.has_navigation(boundary, &collapsed));
        let project = session.project();
        let (elements, keep) = state.elements(project, &project.pages[0], size_id, true);
        let rows = flatten_layers(&elements, &collapsed, keep.as_ref());
        assert_eq!(rows.iter().map(|row| row.element.id).collect::<Vec<_>>(), [parent.id, child.id]);
    }

    #[test]
    fn reference_rows_preserve_coordinates_ties_labels_and_updates() {
        let item = |x, y, kind| ReferenceItem {
            id: Uuid::new_v4(),
            rect: Rect { x, y, width: 20., height: 20. },
            kind,
        };
        let mut named = element(Uuid::new_v4(), vec![]);
        named.name = Some("  Other box  ".into());
        let mut items = vec![
            item(1., 5., ReferenceKind::Note { text: " Note one\nsecond line ".into() }),
            item(9., 0., ReferenceKind::Link { url: " https://example.test ".into(), title: " ".into() }),
            item(1., 5., ReferenceKind::Swatch { color: "#fefefe".into() }),
            item(1., 0., ReferenceKind::Image { picture: Uuid::new_v4(), name: "  ".into() }),
            item(0., 5., ReferenceKind::Element { element: Box::new(named), size: None }),
        ];
        let ids = items.iter().map(|item| item.id).collect::<Vec<_>>();
        let rows = super::reference_rows(&items, "", true).unwrap();
        assert_eq!(rows.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
            [ids[3], ids[1], ids[4], ids[0], ids[2]]);
        assert_eq!(rows.iter().map(|(_, label, icon)| (label.as_str(), *icon)).collect::<Vec<_>>(), [
            ("Picture", "image"), ("https://example.test", "link"), ("  Other box  ", "note"),
            ("Note one", "note"), ("#fefefe", "fill-color"),
        ]);
        assert_eq!(super::reference_rows(&items, "ote", true).unwrap()[0].0, ids[0]);
        assert!(super::reference_rows(&items, "second line", true).is_none());
        assert_eq!(super::reference_rows(&items, "ote", false), Some(Vec::new()));
        assert!(super::reference_rows(&items, "does not match", false).is_none());

        items[0].rect.y = -1.;
        items[0].kind = ReferenceKind::Link { url: "unused".into(), title: "  Renamed  ".into() };
        let rows = super::reference_rows(&items, "", true).unwrap();
        assert_eq!(rows[0], (ids[0], "Renamed".into(), "link"));
        items.remove(2);
        assert!(!super::reference_rows(&items, "", true).unwrap().iter().any(|(id, _, _)| *id == ids[2]));
    }

}
