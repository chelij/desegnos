use super::*;
use super::actions::normalized;
use desegnos_core::{
    BoundaryKind, CanvasTemplate, ColourStyle, ElementKind, OutputType, Page, PageSize,
    PointerKind, PointerSource, PointerTarget, ReferenceKind,
};
use gpui_component::input::{Input, InputEvent};
use std::{collections::HashMap, ops::Range};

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

struct RevealRow {
    index: usize,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

struct LayerRowsViewport {
    count: usize,
    reveal: Option<RevealRow>,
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
        if let Some(row) = &self.reveal {
            row.bounds.set(Some(Bounds::new(
                origin(row.index),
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

const MENU_WIDTH: f32 = crate::ui::CONTEXT_MENU_WIDTH;

fn layer_range_selection(
    ordered_ids: &[Uuid],
    anchor: Option<Uuid>,
    clicked: Uuid,
) -> Option<Vec<Uuid>> {
    let anchor = anchor?;
    let a = ordered_ids.iter().position(|&id| id == anchor)?;
    let b = ordered_ids.iter().position(|&id| id == clicked)?;
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    Some(ordered_ids[start..=end].to_vec())
}
const LAYER_MENU_ACTIONS: [&str; 12] = [
    "cut",
    "copy",
    "paste",
    "duplicate",
    "delete",
    "group",
    "ungroup",
    "wrapInStack",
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
pub(super) struct LayerDrag {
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct CachedLayerRow {
    id: Uuid,
    label: String,
    name: String,
    icon_name: &'static str,
    linked: bool,
    holds_children: bool,
    child_count: usize,
    locked: bool,
    visible: bool,
    parent: Option<Uuid>,
    index: usize,
    depth: usize,
    open: bool,
}

impl From<&LayerRow<'_>> for CachedLayerRow {
    fn from(row: &LayerRow<'_>) -> Self {
        Self {
            id: row.element.id,
            label: row.element.label(),
            name: row.element.name.clone().unwrap_or_default(),
            icon_name: kind_icon(&row.element.kind),
            linked: row.element.link.is_some(),
            holds_children: !row.element.meta.document_icon && row.element.kind.holds_children(),
            child_count: row.element.children.len(),
            locked: row.element.locked,
            visible: row.element.visible,
            parent: row.parent,
            index: row.index,
            depth: row.depth,
            open: row.open,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerProjectScope {
    session_id: Uuid,
    project_id: Uuid,
    revision: u64,
    history_position: usize,
}

impl LayerProjectScope {
    fn from_session(session: &Session) -> Self {
        Self {
            session_id: session.history().session_id,
            project_id: session.project().id,
            revision: session.project().revision,
            history_position: session.history().position,
        }
    }
}

fn boundary_root_count(size: &PageSize) -> usize {
    let Some(source) = size.document_source() else { return size.elements().len() };
    let live = source.layer_index().map_or(0, |index|
        index.roots().iter().filter(|&&id| index.editor_parent(id).is_none()).count());
    live + source.dormant_layers().values().filter(|layer| layer.parent.is_none()).count()
}

struct CachedBoundary {
    page_id: Uuid,
    size_id: Uuid,
    name: String,
    name_lower: String,
    page_path: String,
    output: OutputType,
    fallback_rect: Rect,
    stored_element_count: usize,
}

#[derive(Clone)]
struct CachedBoundaryRows {
    top_level_count: usize,
    has_matches: bool,
    rows: Rc<Vec<CachedLayerRow>>,
}

#[derive(Default)]
struct LayerPanelCache {
    scope: Option<LayerProjectScope>,
    boundaries: Option<Rc<Vec<CachedBoundary>>>,
    support: Option<Rc<LayerSupport>>,
    query: String,
    collapsed: BTreeSet<Uuid>,
    boundary_rows: HashMap<(Uuid, Uuid, bool), CachedBoundaryRows>,
    #[cfg(test)]
    boundaries_builds: usize,
    #[cfg(test)]
    support_builds: usize,
    #[cfg(test)]
    rows_builds: usize,
}

impl LayerPanelCache {
    fn prepare(&mut self, scope: LayerProjectScope, query: &str, collapsed: &BTreeSet<Uuid>) {
        if self.scope != Some(scope) {
            self.scope = Some(scope);
            self.boundaries = None;
            self.support = None;
            self.boundary_rows.clear();
        }
        if self.query != query {
            self.query.clear();
            self.query.push_str(query);
            self.boundary_rows.clear();
        }
        if self.collapsed != *collapsed {
            self.collapsed.clear();
            self.collapsed.extend(collapsed.iter().copied());
            self.boundary_rows.clear();
        }
    }

    fn boundaries(&mut self, project: &Project) -> Rc<Vec<CachedBoundary>> {
        if let Some(boundaries) = &self.boundaries {
            return Rc::clone(boundaries);
        }
        let mut sorted = Vec::new();
        for page in &project.pages {
            for size in &page.sizes {
                sorted.push((page, size));
            }
        }
        sorted.sort_by(|first, second| {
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
        let built = Rc::new(
            sorted
                .into_iter()
                .map(|(page, size)| {
                    let name = boundary_label(page, size);
                    let name_lower = name.to_lowercase();
                    CachedBoundary {
                        page_id: page.id,
                        size_id: size.id,
                        name,
                        name_lower,
                        page_path: page.path.clone(),
                        output: page.output,
                        fallback_rect: size.rect(),
                        stored_element_count: boundary_root_count(size),
                    }
                })
                .collect(),
        );
        self.boundaries = Some(Rc::clone(&built));
        #[cfg(test)]
        {
            self.boundaries_builds += 1;
        }
        built
    }

    fn support(&mut self, project: &Project) -> Rc<LayerSupport> {
        if let Some(support) = &self.support {
            return Rc::clone(support);
        }
        let built = Rc::new(LayerSupport::new(project));
        self.support = Some(Rc::clone(&built));
        #[cfg(test)]
        {
            self.support_builds += 1;
        }
        built
    }

    fn boundary_rows(
        &mut self,
        project: &Project,
        search: &mut LayerSearch,
        page_id: Uuid,
        size_id: Uuid,
        filter: bool,
        collapsed: &BTreeSet<Uuid>,
    ) -> CachedBoundaryRows {
        let key = (page_id, size_id, filter);
        if let Some(cached) = self.boundary_rows.get(&key) {
            return cached.clone();
        }
        let Some(page) = project.page(page_id).ok() else {
            return CachedBoundaryRows {
                top_level_count: 0,
                has_matches: !filter,
                rows: Rc::new(Vec::new()),
            };
        };
        let (elements, keep) = search.elements(project, page, size_id, filter);
        let has_matches = !keep.as_ref().is_some_and(BTreeSet::is_empty);
        let rows = if has_matches {
            flatten_layers(&elements, collapsed, keep.as_ref())
                .iter()
                .map(CachedLayerRow::from)
                .collect()
        } else {
            Vec::new()
        };
        let built = CachedBoundaryRows {
            top_level_count: elements.len(),
            has_matches,
            rows: Rc::new(rows),
        };
        self.boundary_rows.insert(key, built.clone());
        #[cfg(test)]
        {
            self.rows_builds += 1;
        }
        built
    }
}

thread_local! {
    static LAYER_PANEL_CACHE: std::cell::RefCell<LayerPanelCache> =
        std::cell::RefCell::new(LayerPanelCache::default());
}

fn prepare_layer_cache(scope: LayerProjectScope, query: &str, collapsed: &BTreeSet<Uuid>) {
    LAYER_PANEL_CACHE.with(|cache| cache.borrow_mut().prepare(scope, query, collapsed));
}

fn cached_layer_boundaries(project: &Project) -> Rc<Vec<CachedBoundary>> {
    LAYER_PANEL_CACHE.with(|cache| cache.borrow_mut().boundaries(project))
}

fn cached_layer_support(project: &Project) -> Rc<LayerSupport> {
    LAYER_PANEL_CACHE.with(|cache| cache.borrow_mut().support(project))
}

fn cached_boundary_rows(
    project: &Project,
    search: &mut LayerSearch,
    page_id: Uuid,
    size_id: Uuid,
    filter: bool,
    collapsed: &BTreeSet<Uuid>,
) -> CachedBoundaryRows {
    LAYER_PANEL_CACHE.with(|cache| {
        cache
            .borrow_mut()
            .boundary_rows(project, search, page_id, size_id, filter, collapsed)
    })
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

    fn remember_navigation_cached(
        &mut self,
        boundary: (Uuid, Uuid),
        collapsed: &BTreeSet<Uuid>,
        rows: &[CachedLayerRow],
    ) {
        if !self.has_navigation(boundary, collapsed) {
            self.navigation = Some(LayerNavigation {
                boundary,
                collapsed: collapsed.clone(),
                rows: rows
                    .iter()
                    .map(|row| LayerNavRow {
                        id: row.id,
                        has_children: row.child_count > 0,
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
        let elements = desegnos_core::editor_layout_elements(project, page, size);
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
            if open && !element.meta.document_icon && element.kind.holds_children() {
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

fn drop_marker_row(rows: &[CachedLayerRow], target: usize, at: DropAt) -> usize {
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
    linked_names: HashMap<Uuid, String>,
    behaviour: BTreeSet<(Uuid, Uuid)>,
}

struct LayerRowSupport<'a> {
    movable: bool,
    linked_name: Option<&'a str>,
    has_behaviour: bool,
}

impl LayerSupport {
    fn new(project: &Project) -> Self {
        fn actual(
            elements: &[Element],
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
        let mut linked_names = HashMap::new();
        if !project.linked.is_empty() {
            for (&id, definition) in &project.linked {
                linked_names.insert(id, definition.name.clone());
            }
            let mut links = Vec::new();
            let mut path = Vec::new();
            for page in &project.pages {
                for layout in &page.sizes {
                    let Some(source) = layout.document_source() else {
                        actual(&layout.elements(), &mut identities, &mut links);
                        continue;
                    };
                    if let Ok(index) = desegnos_core::DocumentComponentIndex::for_layout(project, page.id, layout.id)
                        && let Ok(layer_index) = source.layer_index()
                    {
                        for &layer in layer_index.document_order() {
                            if let Some(instance) = index.instance(layer) {
                                identities.entry(layer).or_insert(LayerIdentity {
                                    definition: Some(instance.definition), fixed: false,
                                });
                            } else if index.binding(layer).is_some() {
                                identities.entry(layer).or_default().fixed = true;
                            }
                        }
                    }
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
            linked_names,
            behaviour: behaviour_keys(project),
        }
    }

    fn row(&self, page: Uuid, id: Uuid) -> LayerRowSupport<'_> {
        let identity = self.identities.get(&id);
        LayerRowSupport {
            movable: !identity.is_some_and(|identity| identity.fixed),
            linked_name: identity
                .and_then(|identity| self.linked_names.get(&identity.definition?))
                .map(String::as_str),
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
    mut size: PageSize,
) -> Command {
    if size.elements().is_empty() && size.code().is_none() {
        size = desegnos_core::PageSize::new_document(
            size.id, size.label, size.width, size.height, size.kind, size.x, size.y,
        );
    }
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
            sizes: vec![size].into(),
            background: "#ffffff".into(),
            appearance: None,
        },
        after_page_id: None,
        moves,
        reference,
    }
}

pub(super) fn suggested_page_path(name: &str, paths: &[String]) -> String {
    desegnos_core::suggested_page_path(name, paths)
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
        ElementKind::Path { .. } => "line",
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
        query: &str,
        body: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let open = !query.is_empty() || self.section_open(key);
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
            .cursor_pointer()
            .when(picked, |d| d.bg(t.selected).border_color(t.accent))
            .when(!picked, move |d| d.hover(move |d| d.bg(t.surface_muted)))
            .child(icon(icon_name, 12., colour));
        let tip_text = tooltip.unwrap_or_else(|| SharedString::from(label.clone()));
        content = content.tooltip(crate::ui::tip(tip_text));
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
        if !matches!(key.as_str(), "down" | "up" | "home" | "end" | "left" | "right") {
            return;
        }
        let Some((page_id, size_id)) = self.boundary.or_else(|| self.selected.map(|(p, _, s)| (p, s))) else {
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
        let cursor = self.layers_cursor.or_else(|| self.selected.map(|(_, id, _)| id));
        let Some(index) = cursor.and_then(|id| rows.iter().position(|row| row.id == id)) else {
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
    fn cancel_layer_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cache.remove("layer-rename").is_some() {
            self.fields.reset("layer-rename-input");
            window.focus(&self.layers_focus);
            cx.notify();
        }
    }
    fn layer_select_anchor(&self, page: Uuid, size: Uuid) -> Option<Uuid> {
        self.cache
            .get("layer-select-anchor")
            .and_then(|value| {
                let p = value["page"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                let sz = value["size"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                let id = value["id"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                (p == page && sz == size).then_some(id)
            })
            .or_else(|| {
                self.selected
                    .filter(|(p, _, sz)| *p == page && *sz == size)
                    .map(|(_, id, _)| id)
            })
    }
    pub(super) fn set_layer_select_anchor(&mut self, page: Uuid, size: Uuid, id: Uuid) {
        self.cache.insert(
            "layer-select-anchor".into(),
            json!({ "page": page, "size": size, "id": id }),
        );
    }
    fn visible_boundary_row_ids(&mut self, page_id: Uuid, size_id: Uuid, cx: &App) -> Vec<Uuid> {
        let query = self.fields.value("layers-search", cx).trim().to_lowercase();
        self.layer_search.prepare(&self.session, &query);
        let boundary = (page_id, size_id);
        if self.layer_search.has_navigation(boundary, &self.collapsed_layers)
            && let Some(navigation) = self.layer_search.navigation.as_ref()
        {
            return navigation.rows.iter().map(|row| row.id).collect();
        }
        let project = self.session.project();
        let Ok(page) = project.page(page_id) else {
            return Vec::new();
        };
        let Some(size) = page.sizes.iter().find(|size| size.id == size_id) else {
            return Vec::new();
        };
        let filter =
            !query.is_empty() && !boundary_label(page, size).to_lowercase().contains(&query);
        let (elements, keep) = self.layer_search.elements(project, page, size_id, filter);
        let rows = flatten_layers(&elements, &self.collapsed_layers, keep.as_ref());
        self.layer_search
            .remember_navigation(boundary, &self.collapsed_layers, &rows);
        rows.into_iter().map(|row| row.element.id).collect()
    }
    pub(super) fn select_layer_range(
        &mut self,
        page: Uuid,
        size: Uuid,
        clicked: Uuid,
        additive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.defer_inline_exit(super::canvas_pane::InlineExitAction::Layer{page,size,id:clicked,additive,range:true},cx){return;}
        let anchor = self.layer_select_anchor(page, size);
        let ordered = self.visible_boundary_row_ids(page, size, cx);
        let Some(range) = layer_range_selection(&ordered, anchor, clicked) else {
            self.set_layer_select_anchor(page, size, clicked);
            self.select_element(page, size, clicked, additive, window, cx);
            return;
        };
        self.flush_properties(cx);
        if !additive {
            self.selected = None;
            self.additional.clear();
            self.selected_items.clear();
        }
        let primary = (page, clicked, size);
        if let Some(prev) = self.selected
            && prev != primary
        {
            self.additional.insert(prev);
        }
        self.selected = Some(primary);
        self.additional.remove(&primary);
        for row_id in range {
            let target = (page, row_id, size);
            if target != primary {
                self.additional.insert(target);
            }
        }
        self.boundary = Some((page, size));
        self.reference = None;
        self.pointer = None;
        window.focus(&self.layers_focus);
        cx.notify();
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
        if self.defer_inline_exit(super::canvas_pane::InlineExitAction::Layer{page,size,id,additive,range:false},cx){return;}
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
        let size = desegnos_core::PageSize::new_document(
            Uuid::new_v4(), desegnos_core::size_label(width).into(), width, height, kind, x, y,
        );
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
        self.delete_boundaries(&[(page, size)], cx);
    }
    pub(super) fn delete_boundaries(&mut self, boundaries: &[(Uuid, Uuid)], cx: &mut Context<Self>) {
        let project = self.session.project();
        let mut by_page: BTreeMap<Uuid, BTreeSet<Uuid>> = BTreeMap::new();
        for &(page, size) in boundaries {
            if let Ok(found) = project.page(page)
                && found.size(size).is_some()
            {
                by_page.entry(page).or_default().insert(size);
            }
        }
        if by_page.is_empty() {
            return;
        }
        let mut page_ids = Vec::new();
        let mut size_ids = Vec::new();
        for (page, sizes) in by_page {
            let total = project.page(page).map_or(0, |p| p.sizes.len());
            if sizes.len() >= total {
                page_ids.push(page);
            } else {
                for size in sizes {
                    size_ids.push((page, size));
                }
            }
        }
        self.execute(
            Command::DeleteItems {
                elements: vec![],
                reference_ids: vec![],
                pointer_ids: vec![],
                request_ids: vec![],
                page_ids,
                size_ids,
                linked_ids: vec![],
            },
            cx,
        );
        self.additional_boundaries.clear();
        self.selected_boundary = None;
        if let Some((page, size)) = self.boundary
            && boundaries.contains(&(page, size))
        {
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
        if let Some(code) = self.session.project().page(page).ok().and_then(|owner| owner.size(size))
            .and_then(|layout| layout.document_source())
        {
            let Ok(layers) = code.layer_index() else { return };
            let moving: BTreeSet<_> = drag.targets.iter()
                .filter_map(|&(p, id, s)| (p == page && s == size).then_some(id)).collect();
            if moving.is_empty() { return; }
            if moving.len() != drag.targets.len() {
                self.error = Some("Drop these layers within the same layout.".into());
                cx.notify();
                return;
            }
            if let Some(group_id) = parent
                && let Some(logical_children) = layers.logical_members(group_id)
            {
                let dom_parent = layers.get(group_id).and_then(|entry| entry.dom_parent);
                let dom_before = match dom_parent {
                    Some(id) => match layers.get(id) {
                        Some(entry) => entry.children.clone(),
                        None => return,
                    },
                    None => layers.roots().to_vec(),
                };
                if !moving.iter().all(|id| logical_children.contains(id)) {
                    let ordered_moving: Vec<Uuid> = drag
                        .targets
                        .iter()
                        .filter_map(|&(p, id, s)| (p == page && s == size).then_some(id))
                        .collect();
                    let need_reparent = !ordered_moving.iter().all(|id| {
                        layers.get(*id).is_some_and(|e| e.dom_parent == dom_parent)
                    });
                    if need_reparent {
                        let hits: Vec<_> = self
                            .hits
                            .iter()
                            .filter(|hit| {
                                hit.page == page
                                    && hit.size == size
                                    && moving.contains(&hit.element.id)
                            })
                            .cloned()
                            .collect();
                        let stack_or_grid = dom_parent.and_then(|id| layers.get(id)).is_some_and(|entry| {
                            self.session.project().page(page).ok().and_then(|owner| owner.size(size)).is_some_and(|layout|
                                desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                                    code, entry.id, "display", f64::from(layout.width),
                                ).is_some_and(|value| matches!(value.trim(), "flex" | "inline-flex" | "grid" | "inline-grid")))
                        });
                        let rects = if stack_or_grid {
                            self.document_group_rects(&hits, None)
                        } else {
                            self.document_group_rects(&hits, dom_parent)
                        };
                        let Some(rects) = rects.filter(|rects| rects.len() == moving.len()) else {
                            self.error = Some(
                                "Drop visible layers with measured bounds into this Group.".into(),
                            );
                            cx.notify();
                            return;
                        };
                        let dom_before_physical: Vec<Uuid> = dom_before
                            .iter()
                            .copied()
                            .filter(|id| layers.get(*id).is_some_and(|e| !e.virtual_group))
                            .collect();
                        self.execute(
                            Command::EditBatch {
                                commands: vec![
                                    Command::StructureDocumentLayers {
                                        page_id: page,
                                        size_id: size,
                                        edit: desegnos_core::DocumentStructure::Reparent {
                                            parent: dom_parent,
                                            before: dom_before_physical,
                                            next: None,
                                            rects,
                                        },
                                    },
                                    Command::StructureDocumentLayers {
                                        page_id: page,
                                        size_id: size,
                                        edit: desegnos_core::DocumentStructure::AttachLogicalMembers {
                                            group_id,
                                            members: ordered_moving,
                                            index: Some(index),
                                        },
                                    },
                                ],
                                nudge: false,
                            },
                            cx,
                        );
                    } else {
                        self.execute(
                            Command::StructureDocumentLayers {
                                page_id: page,
                                size_id: size,
                                edit: desegnos_core::DocumentStructure::AttachLogicalMembers {
                                    group_id,
                                    members: ordered_moving,
                                    index: Some(index),
                                },
                            },
                            cx,
                        );
                    }
                    self.collapsed_layers.remove(&group_id);
                    return;
                }
                let at = index.min(logical_children.len());
                let removed_before = logical_children[..at]
                    .iter()
                    .filter(|id| moving.contains(*id))
                    .count();
                let mut logical_after: Vec<_> = logical_children
                    .iter()
                    .copied()
                    .filter(|id| !moving.contains(id))
                    .collect();
                let insert_logical = at.saturating_sub(removed_before).min(logical_after.len());
                let moved_logical: Vec<_> = logical_children
                    .iter()
                    .copied()
                    .filter(|id| moving.contains(id))
                    .collect();
                let next_stationary = logical_after.get(insert_logical).copied();
                let prev_stationary = insert_logical
                    .checked_sub(1)
                    .and_then(|idx| logical_after.get(idx).copied());
                logical_after.splice(insert_logical..insert_logical, moved_logical);
                if logical_after == logical_children {
                    return;
                }
                let mut dom_moving = moving.clone();
                for &id in &moving {
                    if code.logical_groups().contains_key(&id)
                        && let Ok(sub) = layers.editor_subtree(&[id])
                    {
                        for member in sub {
                            if dom_before.contains(&member) {
                                dom_moving.insert(member);
                            }
                        }
                    }
                }
                let mut dom_after: Vec<_> = dom_before
                    .iter()
                    .copied()
                    .filter(|id| !dom_moving.contains(id))
                    .collect();
                let dom_insert = if let Some(anchor) = next_stationary {
                    let anchor_set = if code.logical_groups().contains_key(&anchor) {
                        layers.editor_subtree(&[anchor]).unwrap_or_default()
                    } else {
                        BTreeSet::from([anchor])
                    };
                    dom_after
                        .iter()
                        .position(|id| anchor_set.contains(id))
                        .unwrap_or(dom_after.len())
                } else if let Some(anchor) = prev_stationary {
                    let anchor_set = if code.logical_groups().contains_key(&anchor) {
                        layers.editor_subtree(&[anchor]).unwrap_or_default()
                    } else {
                        BTreeSet::from([anchor])
                    };
                    dom_after
                        .iter()
                        .rposition(|id| anchor_set.contains(id))
                        .map_or(dom_after.len(), |idx| idx + 1)
                } else {
                    dom_after.len()
                };
                dom_after.splice(
                    dom_insert..dom_insert,
                    dom_before.iter().copied().filter(|id| dom_moving.contains(id)),
                );
                if dom_after != dom_before {
                    self.execute(
                        Command::ReorderDocumentLayers {
                            orders: vec![desegnos_core::DocumentSiblingOrder {
                                page_id: page,
                                size_id: size,
                                parent: dom_parent,
                                before: dom_before,
                                after: dom_after,
                                moving: dom_moving.into_iter().collect(),
                            }],
                        },
                        cx,
                    );
                }
                return;
            }
            let before = match parent {
                Some(id) => match layers.get(id) {
                    Some(parent) => parent.children.clone(),
                    None => return,
                },
                None => layers.roots().to_vec(),
            };
            let detaching_logical = moving.iter().any(|&id| {
                layers
                    .editor_parent(id)
                    .is_some_and(|ep| layers.logical_members(ep).is_some() && Some(ep) != parent)
            });
            if detaching_logical && moving.iter().all(|id| before.contains(id)) {
                let after = resolve_editor_drop_order(
                    &layers,
                    parent,
                    &before,
                    index,
                    &moving,
                    &moving,
                );
                let detach_cmd = Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: desegnos_core::DocumentStructure::DetachLogicalMembers {
                        members: moving.iter().copied().collect(),
                    },
                };
                if after != before {
                    let reorder_cmd = Command::ReorderDocumentLayers {
                        orders: vec![desegnos_core::DocumentSiblingOrder {
                            page_id: page,
                            size_id: size,
                            parent,
                            before,
                            after,
                            moving: moving.into_iter().collect(),
                        }],
                    };
                    self.execute(
                        Command::EditBatch {
                            commands: vec![reorder_cmd, detach_cmd],
                            nudge: false,
                        },
                        cx,
                    );
                } else {
                    self.execute(detach_cmd, cx);
                }
                return;
            }
            if !moving.iter().all(|id| before.contains(id)) {
                let mut physical_moving: BTreeSet<Uuid> = BTreeSet::new();
                for &id in &moving {
                    if layers.get(id).is_some_and(|e| e.virtual_group) {
                        if let Ok(sub) = layers.editor_subtree(&[id]) {
                            let phys: BTreeSet<Uuid> = sub
                                .into_iter()
                                .filter(|mid| layers.get(*mid).is_some_and(|e| !e.virtual_group))
                                .collect();
                            for &mid in &phys {
                                let parent_in_phys = layers
                                    .get(mid)
                                    .and_then(|e| e.parent)
                                    .is_some_and(|pid| phys.contains(&pid));
                                if !parent_in_phys {
                                    physical_moving.insert(mid);
                                }
                            }
                        }
                    } else {
                        physical_moving.insert(id);
                    }
                }
                let hits: Vec<_> = self.hits.iter()
                    .filter(|hit| hit.page == page && hit.size == size && physical_moving.contains(&hit.element.id))
                    .cloned().collect();
                let stack_or_grid = parent.and_then(|id| layers.get(id)).is_some_and(|entry| {
                    self.session.project().page(page).ok().and_then(|owner| owner.size(size)).is_some_and(|layout|
                        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                            code, entry.id, "display", f64::from(layout.width),
                        ).is_some_and(|value| matches!(value.trim(), "flex" | "inline-flex" | "grid" | "inline-grid")))
                });
                let rects = if stack_or_grid {
                    self.document_group_rects(&hits, None)
                } else {
                    self.document_group_rects(&hits, parent)
                };
                let Some(rects) = rects.filter(|rects| !rects.is_empty() && rects.len() == physical_moving.len())
                else {
                    self.error = Some("Drop visible layers into a Group or Stack.".into());
                    cx.notify();
                    return;
                };
                let physical_before: Vec<Uuid> = before
                    .iter()
                    .copied()
                    .filter(|id| layers.get(*id).is_some_and(|e| !e.virtual_group))
                    .collect();
                let editor_siblings: Vec<Uuid> = before
                    .iter()
                    .copied()
                    .filter(|&id| layers.editor_parent(id) == parent)
                    .collect();
                let next = editor_siblings
                    .iter()
                    .skip(index)
                    .find(|id| !moving.contains(id) && !physical_moving.contains(id))
                    .copied()
                    .and_then(|id| {
                        if layers.get(id).is_some_and(|e| e.virtual_group) {
                            let members = layers.editor_subtree(&[id]).ok()?;
                            physical_before
                                .iter()
                                .copied()
                                .find(|child| members.contains(child) && !physical_moving.contains(child))
                        } else {
                            Some(id)
                        }
                    });
                self.execute(Command::StructureDocumentLayers {
                    page_id: page, size_id: size,
                    edit: desegnos_core::DocumentStructure::Reparent {
                        parent,
                        before: physical_before,
                        next,
                        rects,
                    },
                }, cx);
                return;
            }
            let mut dom_moving = moving.clone();
            for &id in &moving {
                if code.logical_groups().contains_key(&id)
                    && let Ok(sub) = layers.editor_subtree(&[id])
                {
                    for member in sub {
                        if before.contains(&member) {
                            dom_moving.insert(member);
                        }
                    }
                }
            }
            let after = resolve_editor_drop_order(
                &layers,
                parent,
                &before,
                index,
                &moving,
                &dom_moving,
            );
            if after != before {
                self.execute(Command::ReorderDocumentLayers { orders: vec![
                    desegnos_core::DocumentSiblingOrder {
                        page_id: page, size_id: size, parent, before, after,
                        moving: dom_moving.into_iter().collect(),
                    },
                ] }, cx);
            }
            return;
        }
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
            let Some((_, stored)) = self.session.project().element(hit.element.id) else {
                continue;
            };
            let sibling = hit.parent == to_parent;
            let rect = if sibling {
                stored.rect
            } else {
                let Some((x, y)) = parent.and_then(|id| {
                    self.hits.iter()
                        .find(|h| h.page == page && h.size == size && h.element.id == id)
                        .map(|h| {
                            let r = self.effective_hit_rect(h);
                            (r.x, r.y)
                        })
                }).or_else(|| {
                    self.session.project().page(page).ok()
                        .and_then(|p| p.size(size)).map(|s| (s.x, s.y))
                }) else {
                    continue;
                };
                let hr = self.effective_hit_rect(&hit);
                Rect { x: hr.x - x, y: hr.y - y, width: hr.width, height: hr.height }
            };
            moves.push((sibling.then_some(hit.index), desegnos_core::ElementMove {
                id: hit.element.id,
                to_page_id: page,
                to_parent_id: to_parent,
                index: to_index + moves.len(),
                rect,
                size_id: Some(size),
            }));
        }
        if !moves.is_empty() {
            if moves.iter().all(|(index, _)| index.is_some()) {
                moves.sort_unstable_by_key(|(index, _)| *index);
                let removed_before = moves.iter().filter(|(source, _)| source.is_some_and(|i| i < index)).count();
                let target = index.saturating_sub(removed_before);
                for (i, (_, movement)) in moves.iter_mut().enumerate() {
                    movement.index = target + i;
                }
                if moves.iter().all(|(source, movement)| *source == Some(movement.index)) {
                    return;
                }
            }
            self.execute(Command::MoveElements {
                moves: moves.into_iter().map(|(_, movement)| movement).collect(),
            }, cx);
        }
    }
    pub(super) fn complete_layer_drag_drop(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.active_layer_drag.take() else {
            return false;
        };
        let target = self.cache.remove("layer-drop");
        cx.stop_active_drag(window);
        if let Some(target) = target {
            self.drop_layer(&drag, target, cx);
            cx.notify();
            return true;
        }
        cx.notify();
        false
    }
    pub(super) fn render_layers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.layers_reveal_bounds.set(None);
        if !cx.has_active_drag() {
            self.cache.remove("layer-drop");
            self.active_layer_drag = None;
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
        let (views_div, has_views) = self.views_section(&query, window, cx);
        if query.is_empty() || has_views {
            tree = tree.child(views_div);
        }
        let (boundaries, has_boundaries) = self.boundary_sections(&query, window, cx);
        let references = self.reference_section(&query, cx);
        let linked = self.linked_section(&query, cx);
        let pointers = self.pointer_section(&query, cx);
        let show_empty = layers_search_is_empty(
            &query,
            has_boundaries,
            has_views,
            references.is_some(),
            linked.is_some(),
            pointers.is_some(),
        );
        tree = tree.child(
            boundaries
                .track_focus(&self.layers_focus)
                .on_key_down(cx.listener(Self::layers_key)),
        );
        if let Some(section) = references {
            tree = tree.child(section);
        }
        if let Some(section) = linked {
            tree = tree.child(section);
        }
        if let Some(section) = pointers {
            tree = tree.child(section);
        }
        if show_empty {
            tree = tree.child(
                div()
                    .id("layers-search-empty")
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_4))
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child("No matching layers."),
            );
        }
        let active_slide = self
            .boundary
            .or_else(|| self.selected.map(|(page, _, size)| (page, size)))
            .and_then(|(page_id, _)| self.session.project().page(page_id).ok())
            .or_else(|| {
                let pages = &self.session.project().pages;
                (!pages.is_empty() && pages.iter().all(|p| p.output == OutputType::Slide))
                    .then(|| pages.first())
                    .flatten()
            })
            .filter(|page| page.output == OutputType::Slide)
            .map(|page| page.id);
        if let Some(slide_page_id) = active_slide {
            tree = tree.child(self.slide_deck_section(slide_page_id, window, cx));
        }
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
        let panel = self.input_router.overlays.layers_toolbar();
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
            duplicate.on_click(cx.listener(|s, _, window, cx| {
                s.perform("duplicate", "", window, cx);
            }))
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
                            s.input_router.overlays.take_layers_toolbar();
                            s.add_boundary(Some(window), cx);
                        })),
                    )
                    .child(
                        crate::ui::dock_link_action("layers-add-layer", "Insert layer", cx)
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.input_router.overlays.take_layers_toolbar();
                                s.insert_empty_layer(Some(window), cx);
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

    pub(super) fn insert_empty_layer(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.flush_properties(cx);
        let Some((page_id, size_id)) = self.boundary_target(|project| project.pages.first()) else {
            self.set_notice("Add or select a boundary before inserting a layer.", true, cx);
            return;
        };
        if self.request_locks_page(page_id) {
            self.set_notice(
                "Wait for the active AI request on this page to finish before inserting a layer.",
                true,
                cx,
            );
            return;
        }
        let project = self.session.project();
        let Ok(page) = project.page(page_id) else {
            self.set_notice("Add or select a boundary before inserting a layer.", true, cx);
            return;
        };
        let Some(layout) = page.size(size_id) else {
            self.set_notice("Add or select a boundary before inserting a layer.", true, cx);
            return;
        };
        let mut parent_id = None;
        let mut attach_logical_group: Option<Uuid> = None;
        let mut ancestors_to_expand = Vec::new();
        if self.additional.is_empty()
            && let Some((sel_page, sel_id, sel_size)) = self.selected
            && sel_page == page_id
            && sel_size == size_id
        {
            if self.request_locks_layer(page_id, size_id, sel_id) {
                self.set_notice(
                    "Wait for the active AI request on this layer to finish.",
                    true,
                    cx,
                );
                return;
            }
            if let Some(code) = layout.document_source()
                && let Ok(index) = code.layer_index()
            {
                if index.locked_by_ancestry(sel_id) {
                    self.set_notice("Unlock this layer before inserting inside it.", true, cx);
                    return;
                }
                let is_component = desegnos_core::DocumentComponentIndex::from_code(project, code)
                    .ok()
                    .is_some_and(|components| components.binding(sel_id).is_some());
                if code.logical_groups().contains_key(&sel_id) && !is_component {
                    parent_id = index.get(sel_id).and_then(|entry| entry.dom_parent);
                    attach_logical_group = Some(sel_id);
                    let mut cursor = Some(sel_id);
                    while let Some(id) = cursor {
                        ancestors_to_expand.push(id);
                        cursor = index.editor_parent(id);
                    }
                } else {
                    let is_container = self
                        .hit_for_target((page_id, sel_id, size_id))
                        .is_some_and(|hit| {
                            !hit.element.meta.document_icon && hit.element.kind.holds_children()
                        });
                    if is_container && !is_component {
                        parent_id = Some(sel_id);
                        let mut cursor = Some(sel_id);
                        while let Some(id) = cursor {
                            ancestors_to_expand.push(id);
                            cursor = index.editor_parent(id);
                        }
                    }
                }
            }
        }
        let rect = if parent_id.is_some() {
            Rect {
                x: 0.0,
                y: 0.0,
                width: 160.0,
                height: 96.0,
            }
        } else {
            Rect {
                x: 40.0,
                y: 40.0,
                width: (f64::from(layout.width) * 0.25).clamp(120.0, 240.0),
                height: 120.0,
            }
        };
        let mut element = empty_element(ElementKind::Box, rect);
        element.style.fill = None;
        let new_id = element.id;
        let index = super::canvas_items::canvas_insertion_index(layout, parent_id);
        for ancestor in ancestors_to_expand {
            self.collapsed_layers.remove(&ancestor);
        }
        let insert_cmd = Command::InsertElements {
            page_id,
            parent_id,
            index,
            elements: vec![element],
            picture_data_uri: None,
            size_id: Some(size_id),
        };
        let command = if let Some(group_id) = attach_logical_group {
            Command::EditBatch {
                commands: vec![
                    insert_cmd,
                    Command::StructureDocumentLayers {
                        page_id,
                        size_id,
                        edit: desegnos_core::DocumentStructure::AttachLogicalMembers {
                            group_id,
                            members: vec![new_id],
                            index: None,
                        },
                    },
                ],
                nudge: false,
            }
        } else {
            insert_cmd
        };
        if self.execute_edit_commands(vec![command], cx) {
            self.set_selected_element((page_id, new_id, size_id));
            self.boundary = Some((page_id, size_id));
            if let Some(window) = window {
                window.focus(&self.layers_focus);
            }
            cx.notify();
        }
    }

    fn toggle_layers_toolbar(
        &mut self,
        panel: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.input_router.overlays.take_layers_toolbar();
        if old == Some("search") {
            self.fields.reset("layers-search");
            window.focus(&self.layers_focus);
        }
        if old != Some(panel) {
            self.input_router
                .overlays
                .push(super::input_router::OverlaySurface::LayersToolbar(panel));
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
    pub(super) fn update_colour_style(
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
    fn views_section(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> (Div, bool) {
        let open = !query.is_empty() || self.section_open("views");
        let views: Vec<_> = self
            .session
            .project()
            .views
            .iter()
            .filter(|view| query.is_empty() || view.name.to_lowercase().contains(query))
            .cloned()
            .collect();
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
                            if s.cache.remove("view-rename").is_none() {
                                return;
                            }
                            let name = input.read(cx).value().trim().to_owned();
                            if !name.is_empty() {
                                s.rename_saved_view(id, name, cx);
                            }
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
                        .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                            if e.keystroke.key.eq_ignore_ascii_case("escape") {
                                s.cache.remove("view-rename");
                                s.fields.reset("view-rename-input");
                                window.focus(&s.focus);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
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
                        cx.listener(move |s, _e: &MouseDownEvent, _window, cx| {
                            s.jump_to_view(id);
                            cx.stop_propagation();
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
        (section, has_views)
    }
    pub(super) fn select_layer_boundary(&mut self, page_id: Uuid, size_id: Uuid, cx: &mut Context<Self>) {
        self.select_layer_boundary_with_modifiers(page_id, size_id, false, cx);
    }
    pub(super) fn select_layer_boundary_with_modifiers(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        if self.defer_inline_exit(super::canvas_pane::InlineExitAction::Boundary{page:page_id,size:size_id},cx){return;}
        self.flush_properties(cx);
        if additive {
            self.select_boundary_additive(page_id, size_id);
        } else {
            self.select_boundary(page_id, size_id);
        }
    }
    fn boundary_sections(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> (Div, bool) {
        self.layer_search.prepare(&self.session, query);
        let scope = LayerProjectScope::from_session(&self.session);
        prepare_layer_cache(scope, query, &self.collapsed_layers);
        let boundaries = cached_layer_boundaries(self.session.project());
        let mut support: Option<Rc<LayerSupport>> = None;
        let keep_all_rows = self.cache.contains_key("layer-rename") || cx.has_active_drag();
        let mut groups = div().flex().flex_col().gap_1().w_full();
        let mut matched_boundaries = 0usize;
        for boundary in boundaries.iter() {
            let page_id = boundary.page_id;
            let size_id = boundary.size_id;
            let section_key = format!("boundary:{size_id}");
            let open = !query.is_empty() || self.section_open(&section_key);
            let filter = !query.is_empty() && !boundary.name_lower.contains(query);
            let cached = if open {
                Some(cached_boundary_rows(
                    self.session.project(),
                    &mut self.layer_search,
                    page_id,
                    size_id,
                    filter,
                    &self.collapsed_layers,
                ))
            } else {
                None
            };
            if let Some(cached) = &cached
                && !cached.has_matches
            {
                continue;
            }
            if let Some(cached) = &cached
                && self.boundary == Some((page_id, size_id))
            {
                self.layer_search.remember_navigation_cached(
                    (page_id, size_id),
                    &self.collapsed_layers,
                    &cached.rows,
                );
            }
            let count = match &cached {
                Some(cached) => cached.top_level_count,
                None => boundary.stored_element_count,
            };
            let selected = (self.boundary == Some((page_id, size_id))
                || self.additional_boundaries.contains(&(page_id, size_id)))
                && !self.selected.is_some_and(|(page, _, layout)| (page, layout) == (page_id, size_id))
                && !self.additional.iter().any(|&(page, _, layout)| (page, layout) == (page_id, size_id));
            let theme = crate::theme::tokens(cx);
            let mut head = div()
                .id(SharedString::from(format!("boundary-{size_id}")))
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
                let key = format!("boundary:{size_id}");
                head = head.child(
                    layer_fold_control(SharedString::from(format!("boundary-fold-{size_id}")))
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
            let fallback_rect = boundary.fallback_rect;
            let renaming_boundary = self
                .cache
                .get("boundary-rename")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                == Some(page_id);
            if renaming_boundary {
                let key = "boundary-rename-input";
                let fresh = !self.fields.contains(key);
                let state = self.fields.state(
                    key,
                    &boundary.name,
                    FieldMode::Single,
                    window,
                    cx,
                );
                if fresh {
                    state.update(cx, |input, cx| input.focus(window, cx));
                    cx.subscribe_in(&state, window, move |s, _, event, window, cx| {
                        if matches!(
                            event,
                            gpui_component::input::InputEvent::PressEnter { .. }
                                | gpui_component::input::InputEvent::Blur
                        ) {
                            let next_name = s.fields.value(key, cx);
                            let trimmed = next_name.trim();
                            s.cache.remove("boundary-rename");
                            if !trimmed.is_empty()
                                && let Ok(page) = s.session.project().page(page_id).cloned()
                                && trimmed != page.name
                            {
                                s.execute(
                                    Command::UpdatePage {
                                        page_id,
                                        name: trimmed.to_owned(),
                                        path: page.path,
                                        background: page.background,
                                        included: page.included,
                                    },
                                    cx,
                                );
                            }
                            window.focus(&s.layers_focus);
                            cx.notify();
                        }
                    })
                    .detach();
                }
                head = head.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                            if normalized(event.keystroke.key.as_str()) == "escape" {
                                s.cache.remove("boundary-rename");
                                window.focus(&s.layers_focus);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(Input::new(&state).small()),
                );
            } else {
                let label = layer_row_content(SharedString::from(format!("boundary-select-{size_id}")))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .bg(rgba(0x00000000))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .tooltip(crate::ui::tip(boundary.page_path.clone()))
                    .when(selected, |d| {
                        d.bg(theme.selected).border_color(theme.accent)
                    })
                    .when(!selected, move |d| {
                        d.hover(move |d| d.bg(theme.surface_muted))
                    })
                    .child(icon(boundary_icon(boundary.output), 13., theme.muted))
                    .child(div().truncate().child(boundary.name.clone()))
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        s.select_layer_boundary_with_modifiers(
                            page_id,
                            size_id,
                            event.modifiers().shift,
                            cx,
                        );
                        if event.click_count() >= 2 && !event.modifiers().shift {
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
                head = head.child(label);
            }
            let head_drop_highlight = self.cache.get("layer-drop").is_some_and(|hint| {
                hint.get("boundary") == Some(&json!(size_id))
                    && hint.get("size") == Some(&json!(size_id))
            });
            if head_drop_highlight {
                head = head.border_1().border_color(theme.accent);
            }
            head = head
                .on_drag_move::<LayerDrag>(cx.listener(move |s, e: &DragMoveEvent<LayerDrag>, _, cx| {
                    let position = e.event.position;
                    let drag = e.drag(cx);
                    if drag.project == s.session.project().id && s.active_layer_drag.is_none() {
                        s.active_layer_drag = Some(drag.clone());
                    }
                    let within_y = position.y >= e.bounds.top() - px(LAYER_ROW_GAP * 0.5)
                        && position.y <= e.bounds.bottom() + px(LAYER_ROW_GAP * 0.5);
                    let within_x =
                        position.x >= e.bounds.left() && position.x <= e.bounds.right();
                    if drag.project != s.session.project().id
                        || !(within_x && within_y)
                        || !s.layers_scroll.bounds().contains(&position)
                        || !drag.targets.iter().any(|&(p, _, sz)| p == page_id && sz == size_id)
                    {
                        if s.cache.get("layer-drop").is_some_and(|hint| {
                            hint.get("boundary") == Some(&json!(size_id))
                                && hint.get("size") == Some(&json!(size_id))
                        }) {
                            s.cache.remove("layer-drop");
                            cx.notify();
                        }
                        return;
                    }
                    s.active_layer_drag = Some(drag.clone());
                    let value = json!({
                        "page": page_id,
                        "size": size_id,
                        "boundary": size_id,
                        "parent": null,
                        "index": count,
                        "at": "into"
                    });
                    if s.cache.get("layer-drop") != Some(&value) {
                        s.cache.insert("layer-drop".into(), value);
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                    s.active_layer_drag = None;
                    s.cache.remove("layer-drop");
                    s.drop_layer(
                        drag,
                        json!({"page": page_id, "size": size_id, "parent": null, "index": count}),
                        cx,
                    );
                }));
            head = head.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    if s.defer_inline_exit(super::canvas_pane::InlineExitAction::BoundaryMenu{page:page_id,size:size_id,event:e.clone()},cx){cx.stop_propagation();return;}
                    s.select_layer_boundary(page_id, size_id, cx);
                    s.open_layer_menu(e, window, cx);
                }),
            );
            if let Some(overlay) = self.reveal_overlay(LayerReveal::Boundary(size_id)) {
                head = head.relative().child(overlay);
            }
            let mut group = div()
                .id(SharedString::from(format!("boundary-group-{size_id}")))
                .flex()
                .flex_col()
                .gap(px(LAYER_ROW_GAP))
                .w_full()
                .border_t_1()
                .border_color(crate::theme::tokens(cx).border_soft)
                .pt(px(crate::theme::SPACE_2));
            group = group.child(head);
            if let Some(cached) = cached {
                let rows = cached.rows;
                let marker = self
                    .cache
                    .get("layer-drop")
                    .filter(|hint| hint["size"] == json!(size_id))
                    .and_then(|hint| {
                        let id = hint["element"].as_str().and_then(|id| Uuid::parse_str(id).ok())?;
                        let at = DropAt::parse(hint["at"].as_str()?);
                        let target = rows.iter().position(|row| row.id == id)?;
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
                        .position(|row| self.layers_reveal == Some(LayerReveal::Element(row.id)))
                        .map(|index| RevealRow {
                            index,
                            bounds: self.layers_reveal_bounds.clone(),
                        });
                    let owner = cx.entity().downgrade();
                    let support = support
                        .get_or_insert_with(|| cached_layer_support(self.session.project()))
                        .clone();
                    group = group.child(LayerRowsViewport {
                        count: row_count,
                        reveal,
                        render: Box::new(move |range, window, cx| {
                            owner
                                .update(cx, |app, cx| {
                                    range
                                        .map(|index| {
                                            let row = &rows[index];
                                            app.element_row(
                                                page_id,
                                                size_id,
                                                row,
                                                support.row(page_id, row.id),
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
                        let row_support = support
                            .get_or_insert_with(|| cached_layer_support(self.session.project()))
                            .row(page_id, row.id);
                        group = group.child(self.element_row(
                            page_id,
                            size_id,
                            row,
                            row_support,
                            marker_at(index),
                            window,
                            cx,
                        ));
                    }
                }
            }
            matched_boundaries += 1;
            groups = groups.child(group);
        }
        (groups, matched_boundaries > 0)
    }
    fn layer_picked(&self, target: (Uuid, Uuid, Uuid)) -> bool {
        self.selected == Some(target) || self.additional.contains(&target)
    }
    #[allow(clippy::too_many_arguments)]
    fn element_row(
        &mut self,
        page: Uuid,
        size: Uuid,
        row: &CachedLayerRow,
        support: LayerRowSupport<'_>,
        marker: Option<(DropAt, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = row.id;
        let label = &row.label;
        let linked = row.linked;
        let LayerRowSupport {
            movable,
            linked_name,
            has_behaviour,
        } = support;
        let ai_locked = self.request_locks_layer(page, size, id);
        let movable = movable && !ai_locked;
        let mut title = label.clone();
        if let Some(name) = linked_name {
            title = format!("{title} · linked as {name}");
        }
        if movable {
            title = format!("{title} · double-click to rename");
        }
        let target = (page, id, size);
        let picked = self.layer_picked(target);
        let renaming = !ai_locked && self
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
                if !renaming&&s.defer_inline_exit(super::canvas_pane::InlineExitAction::LayerMenu{page,size,id,event:e.clone()},cx){cx.stop_propagation();return;}
                if !renaming && s.selected != Some(target) && !s.additional.contains(&target) {
                    s.selected = Some(target);
                    s.additional.clear();
                    s.selected_items.clear();
                    s.reference = None;
                    s.pointer = None;
                    s.boundary = Some((page, size));
                    s.set_layer_select_anchor(page, size, id);
                }
                s.open_layer_menu(e, window, cx);
            }),
        );
        if row.holds_children && row.child_count > 0 {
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
                row.name.clone(),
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
                        if s.cache.remove("layer-rename").is_none() {
                            return;
                        }
                        let name = input.read(cx).value().to_string();
                        s.commit_layer_name(page, size, id, name, cx);
                        s.fields.reset(key);
                        window.focus(&s.focus);
                        cx.notify();
                    }
                })
                .detach();
            }
            line = line.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .capture_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if normalized(event.keystroke.key.as_str()) == "escape" {
                            s.cancel_layer_rename(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(Input::new(&state).small()),
            );
        } else {
            let name = &row.name;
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
                    icon(row.icon_name, 12., t.muted)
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
            if !row.visible {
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
                        let toggle = e.modifiers().control || e.modifiers().platform;
                        if e.modifiers().shift {
                            s.select_layer_range(page, size, id, toggle, w, cx);
                        } else {
                            s.set_layer_select_anchor(page, size, id);
                            s.select_element(page, size, id, toggle, w, cx);
                        }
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
        let locked = row.locked;
        let visible = row.visible;
        let recovered = self.session.project().page(page).ok().and_then(|page| page.size(size))
            .and_then(|layout| layout.document_source())
            .is_some_and(|code| code.dormant_layers().contains_key(&id));
        let group = SharedString::from(format!("layer-row-{size}-{id}"));
        line = line.group(group.clone());
        let focused = self.layers_cursor == Some(id) && self.layers_focus.is_focused(window);
        let locks = if locked || ai_locked || focused { 1. } else { 0. };
        let eyes = if !visible || focused { 1. } else { 0. };
        line = line.child(self.row_toggle(
            format!("layer-lock-{id}"),
            if locked || ai_locked { "lock" } else { "unlock" }, 13.,
            locked || ai_locked,
            move |s, cx| {
                if s.request_locks_layer(page, size, id) { return; }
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
        ).tooltip(crate::ui::tip(if ai_locked { "AI is editing this layer" } else if locked { "Unlock" } else { "Lock" })).opacity(locks).group_hover(group.clone(), |d| d.opacity(1.)));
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
        ).tooltip(crate::ui::tip(if recovered { "Restore recovered layer" } else if visible { "Hide" } else { "Show" })).opacity(eyes).group_hover(group, |d| d.opacity(1.)));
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
        let can_contain = row.holds_children;
        let (parent, index, child_count) = (row.parent, row.index, row.child_count);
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
                    if drag.project == s.session.project().id && s.active_layer_drag.is_none() {
                        s.active_layer_drag = Some(drag.clone());
                    }
                    let within_y = position.y >= e.bounds.top() - px(LAYER_ROW_GAP * 0.5)
                        && position.y <= e.bounds.bottom() + px(LAYER_ROW_GAP * 0.5);
                    let within_x =
                        position.x >= e.bounds.left() && position.x <= e.bounds.right();
                    if drag.project != s.session.project().id
                        || !(within_x && within_y)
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
                    s.active_layer_drag = Some(drag.clone());
                    let offset = (f32::from(position.y - e.bounds.top())
                        / f32::from(e.bounds.size.height).max(1.))
                        .clamp(0., 1.);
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
                    s.active_layer_drag = None;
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
    fn reference_section(&mut self, query: &str, cx: &mut Context<Self>) -> Option<Div> {
        let items = reference_rows(
            &self.session.project().reference,
            query,
            !query.is_empty() || self.section_open("reference"),
        )?;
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
            body = body.child(row);
        }
        Some(self.item_section("reference", "Reference", query, body, cx))
    }
    fn linked_section(&mut self, query: &str, cx: &mut Context<Self>) -> Option<Div> {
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
            return None;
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
                        cx.listener(move |s, _e: &MouseDownEvent, _window, cx| {
                            s.cache.insert("linked-selection".into(), json!(id));
                            s.show_panel("linked", cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        layer_row_content(SharedString::from(format!("linked-row-{id}")))
                            .cursor_pointer()
                            .hover(move |d| d.bg(t.surface_muted))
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
        Some(self.item_section("linked", "Linked", query, body, cx))
    }
    fn pointer_section(&mut self, query: &str, cx: &mut Context<Self>) -> Option<Div> {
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
            return None;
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
            body = body.child(row);
        }
        Some(self.item_section("pointers", "Pointers", query, body, cx))
    }
    pub(super) fn pointer_label(&self, pointer: &desegnos_core::Pointer) -> String {
        pointer_display_label(
            &pointer.comment,
            &self.endpoint_name(&pointer.from),
            &self.endpoint_name(&pointer.to),
        )
    }
    pub(super) fn endpoint_name(&self, endpoint: &impl Endpoint) -> String {
        endpoint.name(self)
    }
    fn layer_menu_actions(&self) -> Vec<&'static str> {
        let mut actions = Vec::with_capacity(LAYER_MENU_ACTIONS.len() + 1);
        for &action in &LAYER_MENU_ACTIONS {
            actions.push(action);
            if action == "duplicate" && self.selection().len() > 1 {
                actions.push("toggleLayersVisibility");
            }
        }
        actions
    }
    fn layer_menu_action_enabled(&self, action: &str) -> bool {
        if action == "toggleLayersVisibility" {
            self.selection().len() > 1
        } else {
            self.menu_action_enabled(action)
        }
    }
    fn toggle_selected_layers_visibility(&mut self, cx: &mut Context<Self>) {
        let hits = self.selection();
        if hits.is_empty() {
            return;
        }
        let next_visible = hits.iter().all(|hit| !hit.element.visible);
        let mut by_page: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in hits {
            by_page.entry(hit.page).or_default().push(ElementPatch {
                id: hit.element.id,
                visible: Some(next_visible),
                size_id: Some(hit.size),
                ..Default::default()
            });
        }
        for (page_id, patches) in by_page {
            self.execute(Command::UpdateElements { page_id, patches }, cx);
        }
    }
    pub(super) fn open_layer_menu(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.input_router.overlays.layer_menu().is_none() {
            self.layer_menu_return = Some(self.layers_focus.clone());
        }
        let actions = self.layer_menu_actions();
        let cursor = actions
            .iter()
            .position(|action| self.layer_menu_action_enabled(action))
            .unwrap_or_default();
        self.input_router.overlays.push(
            super::input_router::OverlaySurface::LayerMenu {
                x: f32::from(e.position.x),
                y: f32::from(e.position.y),
                cursor,
            },
        );
        window.focus(&self.layer_menu_focus);
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn close_layer_menu(&mut self, window: &mut Window) {
        self.input_router.overlays.close_layer_menu();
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
            .input_router
            .overlays
            .layer_menu()
            .map(|(_, _, cursor)| cursor)
            .unwrap_or_default();
        let actions = self.layer_menu_actions();
        let Some((enabled, current)) = Self::menu_enabled(
            actions.len(),
            |index| self.layer_menu_action_enabled(actions[index]),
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
            let action = actions[enabled[current]];
            self.close_layer_menu(window);
            if action == "toggleLayersVisibility" {
                self.toggle_selected_layers_visibility(cx);
            } else {
                self.perform(action, "", window, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(next) = Self::menu_move(enabled.len(), Some(current), &key) else {
            return;
        };
        let cursor = enabled[next];
        self.input_router.overlays.set_layer_menu_cursor(cursor);
        cx.stop_propagation();
        cx.notify();
    }
    pub(super) fn render_layer_menu(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let Some((menu_x, menu_y, cursor)) = self.input_router.overlays.layer_menu() else {
            return div().into_any_element();
        };
        let actions = self.layer_menu_actions();
        let items = actions.len() as f32;
        let size = window.viewport_size();
        let x = menu_x
            .max(8.)
            .min(f32::from(size.width) - MENU_WIDTH - 8.);
        let y = menu_y
            .max(8.)
            .min(f32::from(size.height) - (items * crate::ui::CONTEXT_MENU_ROW_HEIGHT + (items - 1.) + 10.) - 8.);
        let cursor = cursor as u64;
        let frame = div()
            .id("layers-context-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_WIDTH))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(4.));
        let mut panel = crate::ui::isolate_floating(
            super::canvas_edit::popup_surface(frame, crate::theme::RADIUS_LG, cx),
        )
            .track_focus(&self.layer_menu_focus)
            .on_key_down(cx.listener(Self::layer_menu_key))
            .on_mouse_down_out(cx.listener(|s, _, window, cx| {
                if s.input_router.overlays.layer_menu().is_some() {
                    s.close_layer_menu(window);
                    cx.notify();
                }
            }));
        let all_hidden = {
            let hits = self.selection();
            !hits.is_empty() && hits.iter().all(|hit| !hit.element.visible)
        };
        for (index, action) in actions.into_iter().enumerate() {
            let enabled = self.layer_menu_action_enabled(action);
            let (label, shortcut) = if action == "toggleLayersVisibility" {
                (
                    if all_hidden {
                        "Show layers".to_owned()
                    } else {
                        "Hide layers".to_owned()
                    },
                    String::new(),
                )
            } else {
                Self::action_binding(action).unwrap_or_else(|| (action.to_string(), String::new()))
            };
            let mut row = crate::ui::context_menu_row(
                format!("layer-menu-{action}"),
                label,
                shortcut,
                None,
                cx,
            );
            if enabled {
                row = row.cursor_pointer();
                if index as u64 == cursor {
                    row = row.bg(crate::theme::tokens(cx).selected);
                }
                row = row
                    .hover(move |d| d.bg(crate::theme::tokens(cx).selected))
                    .active(|d| d.bg(crate::theme::tokens(cx).accent_tint))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.close_layer_menu(w);
                        if action == "toggleLayersVisibility" {
                            s.toggle_selected_layers_visibility(cx);
                        } else {
                            s.perform(action, "", w, cx);
                        }
                    }));
            } else {
                row = row.opacity(0.4);
            }
            panel = panel.child(row);
        }
        panel.into_any_element()
    }
    fn menu_action_enabled(&self, action: &str) -> bool {
        let selection = self.selection();
        let items = !self.selected_items.is_empty() || self.reference.is_some();
        match action {
            "cut" | "copy" => !selection.is_empty() || items,
            "duplicate" => !selection.is_empty() || items || self.can_duplicate_focused_layout(),
            "paste" => self.cache.contains_key("clipboard"),
            "delete" => !selection.is_empty() || items || self.pointer.is_some(),
            "group" => {
                selection.len() >= 2
                    && selection
                        .iter()
                        .all(|hit| hit.page == selection[0].page && hit.size == selection[0].size)
            }
            "ungroup" => self.ungroup_target().is_some(),
            "wrapInStack" => {
                !selection.is_empty()
                    && selection
                        .iter()
                        .all(|hit| hit.page == selection[0].page && hit.size == selection[0].size)
            }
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
        let mut instances = Vec::<(Uuid, Uuid, Uuid, String)>::new();
        let project = self.session.project();
        for page in &project.pages {
            for layout in &page.sizes {
                let Some(code) = layout.document_source() else {
                    continue;
                };
                if let Ok(index) = desegnos_core::DocumentComponentIndex::from_code(project, code) {
                    for inst in index.instances() {
                        if inst.definition == id {
                            let label = if page.sizes.len() > 1 {
                                format!("{} / {}", page.name, layout.label)
                            } else {
                                page.name.clone()
                            };
                            instances.push((page.id, layout.id, inst.id, label));
                        }
                    }
                }
            }
        }
        let field_key = format!("linked-name-{id}");
        let name_fresh = !self.fields.contains(&field_key);
        let name_state = self.fields.state(
            &field_key,
            &definition.name,
            FieldMode::Single,
            window,
            cx,
        );
        if name_fresh {
            let commit_key = field_key.clone();
            cx.subscribe_in(&name_state, window, move |s, _, event, _, cx| {
                if matches!(
                    event,
                    gpui_component::input::InputEvent::PressEnter { .. }
                        | gpui_component::input::InputEvent::Blur
                ) {
                    let next = s.fields.value(&commit_key, cx);
                    let trimmed = next.trim();
                    let current = s
                        .session
                        .project()
                        .linked
                        .get(&id)
                        .map(|d| d.name.as_str())
                        .unwrap_or_default();
                    if !trimmed.is_empty() && trimmed != current {
                        s.execute(
                            Command::RenameLinkedDefinition {
                                id,
                                name: trimmed.to_owned(),
                            },
                            cx,
                        );
                    }
                }
            })
            .detach();
        }
        let commit_btn_key = field_key.clone();
        content = content
            .child(self.fields.surface_input(
                &field_key,
                "Name",
                definition.name.clone(),
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "rename-linked",
                "Rename linked element",
                move |s, _, cx| {
                    let name = s.fields.value(&commit_btn_key, cx);
                    if !name.trim().is_empty() {
                        s.execute(
                            Command::RenameLinkedDefinition {
                                id,
                                name: name.trim().to_owned(),
                            },
                            cx,
                        );
                    }
                },
                cx,
            ));
        let count_label = if instances.len() == 1 {
            "1 copy".to_owned()
        } else {
            format!("{} copies", instances.len())
        };
        content = content
            .child(count_label)
            .child(self.button(
                "place-linked",
                "Place a copy",
                move |s, _, cx| {
                    let project = s.session.project();
                    let Some((page, size)) = s
                        .active_layout_in(project)
                        .map(|(page, layout)| (page.id, layout.id))
                    else {
                        s.error = Some("Add or select a boundary before placing a copy.".into());
                        cx.notify();
                        return;
                    };
                    s.execute(
                        Command::InsertLinkedDocumentInstance {
                            page_id: page,
                            size_id: size,
                            definition: id,
                            x: 40.,
                            y: 40.,
                        },
                        cx,
                    );
                },
                cx,
            ));
        for (idx, (page_id, size_id, inst_id, label)) in instances.iter().cloned().enumerate() {
            content = content.child(self.button(
                &format!("jump-linked-{inst_id}-{idx}"),
                &format!("Select in {label}"),
                move |s, _, cx| {
                    s.set_selected_element((page_id, inst_id, size_id));
                    s.boundary = Some((page_id, size_id));
                    s.panel = None;
                    cx.notify();
                },
                cx,
            ));
        }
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
    pub(super) fn link_single_document_layer(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self.hit_for_target((page_id, id, size_id)) else {
            return;
        };
        let rects = self.collect_document_link_rects(page_id, size_id, &[hit]);
        if let Some(rects) = rects {
            self.execute(
                Command::LinkDocumentLayer {
                    page_id,
                    size_id,
                    id,
                    rects,
                },
                cx,
            );
            self.panel = None;
        } else {
            self.set_notice("Link visible layers with untransformed bounds.", false, cx);
        }
    }

    pub(super) fn collect_document_link_rects(
        &self,
        page_id: Uuid,
        size_id: Uuid,
        hits: &[&Hit],
    ) -> Option<BTreeMap<Uuid, Rect>> {
        let layout_origin = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .map(|l| (l.x, l.y))
            .unwrap_or((0.0, 0.0));
        let mut rects = BTreeMap::new();
        fn collect(
            app: &AppView,
            page_id: Uuid,
            size_id: Uuid,
            origin: (f64, f64),
            node: &Element,
            fallback: Option<Rect>,
            require_untransformed: bool,
            rects: &mut BTreeMap<Uuid, Rect>,
        ) -> bool {
            let live = app.cef_canvas.live_quad((page_id, size_id), node.id);
            let rect = if require_untransformed {
                live.filter(|quad| quad.is_plain_identity_linear())
                    .map(|quad| quad.aabb())
            } else {
                live.map(|quad| quad.aabb())
            }
            .or(fallback)
            .or_else(|| (node.rect.width > 0.0 && node.rect.height > 0.0).then_some(node.rect))
            .or_else(|| {
                (!require_untransformed).then_some(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: node.rect.width.max(1.0),
                    height: node.rect.height.max(1.0),
                })
            });
            let Some(rect) = rect else {
                return false;
            };
            rects.insert(node.id, rect);
            for child in &node.children {
                let child_fallback = (child.rect.width > 0.0 && child.rect.height > 0.0)
                    .then_some(Rect {
                        x: rect.x + child.rect.x,
                        y: rect.y + child.rect.y,
                        width: child.rect.width,
                        height: child.rect.height,
                    });
                if !collect(
                    app,
                    page_id,
                    size_id,
                    origin,
                    child,
                    child_fallback,
                    require_untransformed,
                    rects,
                ) {
                    return false;
                }
            }
            true
        }
        let layer_index = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .and_then(|l| l.document_source())
            .and_then(|c| c.layer_index().ok());
        for hit in hits {
            let is_virtual = layer_index
                .as_ref()
                .and_then(|index| index.get(hit.element.id))
                .is_some_and(|entry| entry.virtual_group);
            if is_virtual && let Some(ref index) = layer_index {
                let mut parent = index.get(hit.element.id).and_then(|e| e.parent);
                while let Some(pid) = parent {
                    if !rects.contains_key(&pid)
                        && let Some(quad) = self.cef_canvas.live_quad((page_id, size_id), pid)
                    {
                        if !quad.is_plain_identity_linear() {
                            return None;
                        }
                        rects.insert(pid, quad.aabb());
                    }
                    parent = index.get(pid).and_then(|e| e.parent);
                }
            }
            let fallback = (hit.rect.width > 0.0 && hit.rect.height > 0.0).then_some(Rect {
                x: hit.rect.x - layout_origin.0,
                y: hit.rect.y - layout_origin.1,
                width: hit.rect.width,
                height: hit.rect.height,
            });
            if !collect(
                self,
                page_id,
                size_id,
                layout_origin,
                &hit.element,
                fallback,
                is_virtual,
                &mut rects,
            ) {
                return None;
            }
        }
        Some(rects)
    }

    pub(super) fn link_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        let Some(first) = selection.first() else {
            return content.child("Select one or more layers to link.");
        };
        if selection.iter().any(|hit| (first.page, first.size) != (hit.page, hit.size)) {
            return content.child("Linked copies must stay in the same layout.");
        }
        let (page_id, size_id) = (first.page, first.size);
        if let [hit] = selection.as_slice()
            && self.is_document_hit(hit)
        {
            let id = hit.element.id;
            return content.child(self.button(
                "link-document-layer",
                "Create linked component",
                move |s, _, cx| s.link_single_document_layer(page_id, size_id, id, cx),
                cx,
            ));
        }
        content = content.child("Choose the content every linked copy will share.");
        for hit in selection {
            let source_id = hit.element.id;
            let ids = ids.clone();
            content = content.child(self.button(
                &format!("link-source-{source_id}"),
                &format!("Use {}", hit.element.label()),
                move |s, _, cx| {
                    let hits: Vec<_> = ids
                        .iter()
                        .filter_map(|&id| s.hit_for_target((page_id, id, size_id)))
                        .collect();
                    if let Some(rects) = s.collect_document_link_rects(page_id, size_id, &hits) {
                        s.execute(
                            Command::LinkDocumentLayers {
                                page_id,
                                size_id,
                                source_id,
                                ids: ids.clone(),
                                rects,
                            },
                            cx,
                        );
                        s.panel = None;
                    } else {
                        s.set_notice("Link visible layers with untransformed bounds.", false, cx);
                    }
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
    fn collapsed_document_boundary_counts_a_recovered_root_even_without_live_markup() {
        let mut project = Project::new("Recovered layer".into(),
            desegnos_core::Viewport { width: 900, height: 650 }, desegnos_core::Appearance::Light).unwrap();
        let id = Uuid::new_v4();
        project.pages[0].sizes[0].legacy_elements_mut().push(element(id, vec![]));
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html: "<main>Author left the layer out</main>".into(), ..Default::default()
        }.into()));
        let project = desegnos_core::prepare_document_projects(&project).unwrap();
        let size = &project.pages[0].sizes[0];
        assert!(size.elements().is_empty());
        assert!(size.document_source().unwrap().layer_index().unwrap().roots().is_empty());
        assert_eq!(super::boundary_root_count(size), 1);
        let mut cache = super::LayerPanelCache::default();
        let boundaries = cache.boundaries(&project);
        assert_eq!(boundaries[0].stored_element_count, 1);
    }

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
        CachedLayerRow, DropAt, LayerRow, LayerSearch, drop_marker_row, drop_position,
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
        let cached_rows: Vec<CachedLayerRow> = rows.iter().map(CachedLayerRow::from).collect();
        assert_eq!(drop_marker_row(&cached_rows, 0, DropAt::After), 2);
        assert_eq!(drop_marker_row(&cached_rows, 0, DropAt::Before), 0);
        let collapsed: Vec<CachedLayerRow> =
            flatten_layers(&roots, &BTreeSet::from([top.element.id]), None)
                .iter()
                .map(CachedLayerRow::from)
                .collect();
        assert_eq!(drop_marker_row(&collapsed, 0, DropAt::After), 0);
        assert_eq!(target(top, DropAt::Into), (Some(top.element.id), 2));
        assert_eq!(target(child_top, DropAt::Before), (Some(top.element.id), 2));
        assert_eq!(target(child_bottom, DropAt::After), (Some(top.element.id), 0));
    }

    #[test]
    fn boundary_tool_creates_source_even_with_old_artwork_in_the_project() {
        use desegnos_core::{Appearance, BoundaryKind, CanvasTemplate, Command, Viewport};
        let mut project = desegnos_core::Project::untitled(
            "Mixed fixture".into(),Appearance::Light,CanvasTemplate::Website,
        ).unwrap();
        let old = project.pages[0].base_size_id();
        project.pages[0].sizes[0].legacy_elements_mut().push(element(Uuid::new_v4(),vec![]));
        let before = project.pages[0].size(old).unwrap().elements().clone();
        let page_id = Uuid::new_v4();
        let size: desegnos_core::PageSize = desegnos_core::StoredPageSize {
            id:Uuid::new_v4(),label:"Desktop".into(),width:1024,height:768,
            kind:BoundaryKind::Page,x:6000.,y:0.,elements:Default::default(),code:None,
        }.into();
        assert!(Viewport { width:size.width,height:size.height }.validate().is_ok());
        let command = super::boundary_command(&project,"Page",desegnos_core::OutputType::Webpage,page_id,size);
        let Command::CreateBoundary { page, .. } = &command else { panic!("boundary tool command"); };
        assert!(page.sizes[0].document_source().is_some());
        let after=project.apply(project.revision,command).unwrap();
        let fresh=after.page(page_id).unwrap().sizes[0].document_source().unwrap();
        assert!(!fresh.html.is_empty());
        assert!(fresh.layer_index().unwrap().roots().is_empty());
        assert_eq!(after.pages[0].size(old).unwrap().elements(),&before);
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
        use desegnos_core::{LinkedDefinition, link_location, nested_element_id, resolve_layout_elements};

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
        project.pages[0].sizes[0].replace_legacy_elements(vec![instance.clone()].into());
        let mut later = project.pages[0].clone();
        later.id = Uuid::new_v4();
        let mut shadowing = element(shadow, vec![]);
        shadowing.link = Some(definition);
        later.sizes[0].id = Uuid::new_v4();
        later.sizes[0].replace_legacy_elements(vec![shadowing].into());
        project.pages.push(later);

        for expected in [None, Some(name)] {
            let support = LayerSupport::new(&project);
            for page in &project.pages {
                let rows = resolve_layout_elements(&project, page, page.base_size_id());
                for row in flatten_layers(&rows, &BTreeSet::new(), None) {
                    let id = row.element.id;
                    let oracle = link_location(&project, id)
                        .filter(|location| location.path.is_empty())
                        .and_then(|location| project.linked.get(&location.definition))
                        .map(|definition| definition.name.as_str());
                    let row = support.row(page.id, id);
                    assert_eq!(row.linked_name, oracle);
                    assert!(!row.has_behaviour);
                }
            }
            let page = project.pages.iter().find(|page| page.base_size().elements()[0].id == id).unwrap().id;
            assert!(support.row(page, id).movable);
            assert!(!support.row(page, shadow).movable);
            assert!(!support.row(page, deep).movable);
            assert_eq!(support.row(page, shadow).linked_name, expected);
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![element(id, vec![])].into());
        let mut session = Session::adopt(project).unwrap();
        let has = |project: &Project| {
            let support = LayerSupport::new(project);
            assert!(!support.row(Uuid::nil(), id).has_behaviour);
            assert!(support.row(page, id).movable);
            support.row(page, id).has_behaviour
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
        page.sizes[0].replace_legacy_elements(vec![heading.clone(), element(Uuid::new_v4(), vec![])].into());
        let mut mobile = super::super::boundary_layout::geometry(&page.sizes[0]);
        mobile.id = Uuid::new_v4();
        mobile.width = 360;
        let mobile_id = mobile.id;
        let mut action = element(Uuid::new_v4(), vec![]);
        action.name = Some("Mobile action".into());
        mobile.legacy_elements_mut().push(action.clone());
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
    fn collapsed_parents_expand_when_search_matches_descendants() {
        let child = element(Uuid::new_v4(), vec![]);
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let elements = std::slice::from_ref(&parent);
        assert_eq!(flatten_layers(elements, &BTreeSet::new(), None).len(), 2);

        let keep = matching_ids(elements, "row");
        let collapsed = BTreeSet::from([parent.id]);
        assert_eq!(flatten_layers(elements, &collapsed, None).len(), 1);
        let rows = flatten_layers(elements, &collapsed, Some(&keep));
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![original.clone()].into());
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
        replaced.pages[0].sizes[0].replace_legacy_elements(vec![original.clone()].into());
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
        blank.pages = CanvasTemplate::SocialImage.pages().into();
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![bottom.clone(), parent.clone()].into());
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
            item(1., 0., ReferenceKind::Image { picture: Uuid::new_v4(), name: "  ".into(),artwork:None }),
            item(0., 5., ReferenceKind::Element { element: Box::new(named) }),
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

    #[test]
    fn layer_panel_cache_reuses_rows_and_support_and_invalidates_cleanly() {
        use std::rc::Rc;
        use super::{
            CachedLayerRow, LayerPanelCache, LayerProjectScope, drop_marker_row,
        };

        let mut project = Project::new(
            "Cache".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let mut child = element(Uuid::new_v4(), vec![]);
        child.name = Some("Hero title".into());
        let mut parent = element(Uuid::new_v4(), vec![child.clone()]);
        parent.name = Some("Hero".into());
        let footer = element(Uuid::new_v4(), vec![]);
        project.pages[0].sizes[0].replace_legacy_elements(vec![footer.clone(), parent.clone()].into());

        let mut session = Session::adopt(project).unwrap();
        let mut search = LayerSearch::default();
        let mut cache = LayerPanelCache::default();
        let mut collapsed = BTreeSet::new();

        let scope = LayerProjectScope::from_session(&session);
        search.prepare(&session, "");
        cache.prepare(scope, "", &collapsed);
        let b1 = cache.boundaries(session.project());
        let s1 = cache.support(session.project());
        let r1 = cache.boundary_rows(session.project(), &mut search, page_id, size_id, false, &collapsed);
        assert_eq!((cache.boundaries_builds, cache.support_builds, cache.rows_builds), (1, 1, 1));

        let uncached_elements = desegnos_core::resolve_layout_elements(
            session.project(),
            session.project().page(page_id).unwrap(),
            size_id,
        );
        let uncached_rows = flatten_layers(&uncached_elements, &collapsed, None);
        let expected_rows: Vec<CachedLayerRow> = uncached_rows.iter().map(CachedLayerRow::from).collect();
        assert_eq!(*r1.rows, expected_rows);
        assert_eq!(
            drop_marker_row(&r1.rows, 0, DropAt::After),
            drop_marker_row(&expected_rows, 0, DropAt::After),
        );

        cache.prepare(scope, "", &collapsed);
        let b2 = cache.boundaries(session.project());
        let s2 = cache.support(session.project());
        let r2 = cache.boundary_rows(session.project(), &mut search, page_id, size_id, false, &collapsed);
        assert!(Rc::ptr_eq(&b1, &b2));
        assert!(Rc::ptr_eq(&s1, &s2));
        assert!(Rc::ptr_eq(&r1.rows, &r2.rows));
        assert_eq!((cache.boundaries_builds, cache.support_builds, cache.rows_builds), (1, 1, 1));

        collapsed.insert(parent.id);
        cache.prepare(scope, "", &collapsed);
        let b3 = cache.boundaries(session.project());
        let s3 = cache.support(session.project());
        let r3 = cache.boundary_rows(session.project(), &mut search, page_id, size_id, false, &collapsed);
        assert!(Rc::ptr_eq(&b1, &b3));
        assert!(Rc::ptr_eq(&s1, &s3));
        assert!(!Rc::ptr_eq(&r1.rows, &r3.rows));
        assert_eq!(r3.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![parent.id, footer.id]);
        assert_eq!((cache.boundaries_builds, cache.support_builds, cache.rows_builds), (1, 1, 2));

        search.prepare(&session, "title");
        cache.prepare(scope, "title", &collapsed);
        let r4 = cache.boundary_rows(session.project(), &mut search, page_id, size_id, true, &collapsed);
        assert!(r4.has_matches);
        assert_eq!(r4.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![parent.id, child.id]);
        assert_eq!((cache.boundaries_builds, cache.support_builds, cache.rows_builds), (1, 1, 3));

        session.execute(session.project().revision, Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id: child.id,
                name: Some(Some("Subtitle".into())),
                ..Default::default()
            }],
        }).unwrap();
        let scope_after = LayerProjectScope::from_session(&session);
        assert_ne!(scope, scope_after);
        search.prepare(&session, "title");
        cache.prepare(scope_after, "title", &collapsed);
        let b5 = cache.boundaries(session.project());
        let s5 = cache.support(session.project());
        let r5 = cache.boundary_rows(session.project(), &mut search, page_id, size_id, true, &collapsed);
        assert!(!Rc::ptr_eq(&b1, &b5));
        assert!(!Rc::ptr_eq(&s1, &s5));
        assert!(r5.has_matches);
        assert_eq!(r5.rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![parent.id, child.id]);
        assert_eq!((cache.boundaries_builds, cache.support_builds, cache.rows_builds), (2, 2, 4));
    }

    #[test]
    fn layer_range_selection_returns_contiguous_slice_in_both_directions() {
        let ids: Vec<Uuid> = (0..5).map(|_| Uuid::new_v4()).collect();
        assert_eq!(
            super::layer_range_selection(&ids, Some(ids[1]), ids[3]),
            Some(vec![ids[1], ids[2], ids[3]])
        );
        assert_eq!(
            super::layer_range_selection(&ids, Some(ids[4]), ids[2]),
            Some(vec![ids[2], ids[3], ids[4]])
        );
        assert_eq!(
            super::layer_range_selection(&ids, Some(ids[2]), ids[2]),
            Some(vec![ids[2]])
        );
        assert_eq!(super::layer_range_selection(&ids, None, ids[2]), None);
        assert_eq!(
            super::layer_range_selection(&ids, Some(Uuid::new_v4()), ids[2]),
            None
        );
    }

    #[test]
    fn layers_search_empty_state_follows_rendered_sections_and_pointer_display_label() {
        let generated = super::pointer_display_label("", "Crimson Block", "Azure Block");
        assert_eq!(generated, "Crimson Block → Azure Block");
        assert!(generated.to_lowercase().contains("→"));
        assert!(!super::layers_search_is_empty("→", false, false, false, false, true));

        let multiline = super::pointer_display_label(
            "Open checkout\nHidden second line",
            "Crimson Block",
            "Azure Block",
        );
        assert_eq!(multiline, "Open checkout");
        assert!(multiline.to_lowercase().contains("checkout"));
        assert!(!multiline.to_lowercase().contains("hidden"));
        assert!(super::layers_search_is_empty(
            "hidden",
            false,
            false,
            false,
            false,
            multiline.to_lowercase().contains("hidden"),
        ));

        assert!(!super::layers_search_is_empty("hero-view", false, true, false, false, false));
        assert!(!super::layers_search_is_empty("ref", false, false, true, false, false));
        assert!(!super::layers_search_is_empty("nav", false, false, false, true, false));

        assert!(super::layers_search_is_empty("zzznomatch", false, false, false, false, false));
        assert!(!super::layers_search_is_empty("", false, false, false, false, false));
    }

    #[test]
    fn root_logical_group_detach_drop_reorders_dom_and_undoes_in_one_step() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let project = Project::untitled_document(
            "Root Detach".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::Website,
        )
        .unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].sizes[0].id;
        let code = desegnos_core::PageCode {
            html: format!(
                r#"<div data-d="{a}" class="a">A</div><div data-d="{b}" class="b">B</div><div data-d="{c}" class="c">C</div>"#
            ),
            css: ".a,.b,.c{position:absolute;width:80px;height:40px;}".into(),
            ..Default::default()
        };
        let mut session = desegnos_core::Session::new(project).unwrap();
        let r0 = session.project().revision;
        session
            .execute(
                r0,
                Command::SetLayoutCode {
                    page_id: page,
                    size_id: size,
                    code,
                },
            )
            .unwrap();
        let r1 = session.project().revision;
        let mut rects = std::collections::BTreeMap::new();
        rects.insert(a, Rect { x: 10.0, y: 10.0, width: 80.0, height: 40.0 });
        rects.insert(b, Rect { x: 100.0, y: 10.0, width: 80.0, height: 40.0 });
        session
            .execute(
                r1,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: desegnos_core::DocumentStructure::Group {
                        group_id: Uuid::new_v4(),
                        stack: false,
                        rects,
                    },
                },
            )
            .unwrap();
        let src = session
            .project()
            .page(page)
            .unwrap()
            .size(size)
            .unwrap()
            .document_source()
            .unwrap()
            .clone();
        let g = *src.logical_groups().keys().next().unwrap();
        let layers = src.layer_index().unwrap();
        let before = layers.roots().to_vec();
        assert_eq!(before, vec![a, b, g, c]);
        let moving = BTreeSet::from([a]);
        let after = super::resolve_editor_drop_order(&layers, None, &before, 2, &moving, &moving);
        assert_eq!(after, vec![b, g, c, a]);

        let rev_before = session.project().revision;
        session
            .execute(
                rev_before,
                Command::EditBatch {
                    commands: vec![
                        Command::ReorderDocumentLayers {
                            orders: vec![desegnos_core::DocumentSiblingOrder {
                                page_id: page,
                                size_id: size,
                                parent: None,
                                before,
                                after,
                                moving: vec![a],
                            }],
                        },
                        Command::StructureDocumentLayers {
                            page_id: page,
                            size_id: size,
                            edit: desegnos_core::DocumentStructure::DetachLogicalMembers {
                                members: vec![a],
                            },
                        },
                    ],
                    nudge: false,
                },
            )
            .unwrap();
        assert!(session.project().revision > rev_before);
        let after_src = session
            .project()
            .page(page)
            .unwrap()
            .size(size)
            .unwrap()
            .document_source()
            .unwrap();
        let after_layers = after_src.layer_index().unwrap();
        let physical_after: Vec<Uuid> = after_layers
            .roots()
            .iter()
            .copied()
            .filter(|id| after_layers.get(*id).is_some_and(|e| !e.virtual_group))
            .collect();
        assert_eq!(physical_after, vec![b, c, a]);
        assert!(after_src.logical_groups().is_empty());

        session.undo().unwrap();
        let undone_src = session
            .project()
            .page(page)
            .unwrap()
            .size(size)
            .unwrap()
            .document_source()
            .unwrap();
        assert_eq!(undone_src.layer_index().unwrap().roots(), &[a, b, g, c]);
        assert_eq!(undone_src.logical_groups().get(&g), Some(&vec![a, b]));
    }
}

fn resolve_editor_drop_order(
    layers: &desegnos_core::LayerIndex,
    parent: Option<Uuid>,
    before: &[Uuid],
    index: usize,
    moving: &BTreeSet<Uuid>,
    dom_moving: &BTreeSet<Uuid>,
) -> Vec<Uuid> {
    let editor_siblings: Vec<Uuid> = before
        .iter()
        .copied()
        .filter(|&id| layers.editor_parent(id) == parent)
        .collect();
    let at = index.min(editor_siblings.len());
    let removed_before = editor_siblings[..at]
        .iter()
        .filter(|id| moving.contains(*id))
        .count();
    let editor_after: Vec<Uuid> = editor_siblings
        .iter()
        .copied()
        .filter(|id| !moving.contains(id))
        .collect();
    let insert_editor = at.saturating_sub(removed_before).min(editor_after.len());
    let next_stationary = editor_after.get(insert_editor).copied();
    let prev_stationary = insert_editor
        .checked_sub(1)
        .and_then(|idx| editor_after.get(idx).copied());
    let mut after: Vec<Uuid> = before
        .iter()
        .copied()
        .filter(|id| !dom_moving.contains(id))
        .collect();
    let dom_insert = if let Some(anchor) = next_stationary {
        let anchor_set = if layers.logical_members(anchor).is_some() {
            layers.editor_subtree(&[anchor]).unwrap_or_default()
        } else {
            BTreeSet::from([anchor])
        };
        after
            .iter()
            .position(|id| anchor_set.contains(id))
            .unwrap_or(after.len())
    } else if let Some(anchor) = prev_stationary {
        let anchor_set = if layers.logical_members(anchor).is_some() {
            layers.editor_subtree(&[anchor]).unwrap_or_default()
        } else {
            BTreeSet::from([anchor])
        };
        after
            .iter()
            .rposition(|id| anchor_set.contains(id))
            .map_or(after.len(), |idx| idx + 1)
    } else {
        after.len()
    };
    after.splice(
        dom_insert..dom_insert,
        before.iter().copied().filter(|id| dom_moving.contains(id)),
    );
    after
}

fn layers_search_is_empty(
    query: &str,
    has_boundaries: bool,
    has_views: bool,
    has_references: bool,
    has_linked: bool,
    has_pointers: bool,
) -> bool {
    !query.is_empty()
        && !has_boundaries
        && !has_views
        && !has_references
        && !has_linked
        && !has_pointers
}

fn pointer_display_label(comment: &str, from_name: &str, to_name: &str) -> String {
    let first_line = comment.trim().split('\n').next().unwrap_or_default();
    if !first_line.is_empty() {
        return first_line.to_owned();
    }
    format!("{from_name} → {to_name}")
}
