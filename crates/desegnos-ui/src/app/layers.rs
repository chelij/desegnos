use super::*;
use super::actions::normalized;
use desegnos_core::{
    BoundaryKind, CanvasTemplate, ColourStyle, ElementKind, OutputType, PageSize, PointerKind,
    PointerSource, PointerTarget, ReferenceKind,
};
use gpui_component::input::{Input, InputEvent};

const ROW_HEIGHT: f32 = 28.;
const MENU_WIDTH: f32 = 200.;
/// The layer context menu's entries, in React's order.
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
    /// React drags layers without a floating image, so the preview draws nothing.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// One visible layer row: the element, its place in the model and how deep it sits.
#[derive(Clone)]
struct LayerRow {
    element: Element,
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

/// The rows a layer search keeps: matches, their parents and everything under a match.
fn matching_ids(elements: &[Element], needle: &str) -> BTreeSet<Uuid> {
    fn walk(element: &Element, inherited: bool, needle: &str, keep: &mut BTreeSet<Uuid>) -> bool {
        let matched = inherited
            || format!("{} {}", element.label(), element.name.clone().unwrap_or_default())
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

/// Display order is reversed within each sibling list, while drop indices keep model order.
fn flatten_layers(
    elements: &[Element],
    collapsed: &BTreeSet<Uuid>,
    keep: Option<&BTreeSet<Uuid>>,
) -> Vec<LayerRow> {
    fn visit(
        children: &[Element],
        parent: Option<Uuid>,
        depth: usize,
        collapsed: &BTreeSet<Uuid>,
        keep: Option<&BTreeSet<Uuid>>,
        rows: &mut Vec<LayerRow>,
    ) {
        for index in (0..children.len()).rev() {
            let element = &children[index];
            if keep.is_some_and(|keep| !keep.contains(&element.id)) {
                continue;
            }
            let open = keep.is_some() || !collapsed.contains(&element.id);
            rows.push(LayerRow {
                element: element.clone(),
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

/// The layer a pointer sits over: before/after keep the parent, into makes it a child.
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

/// The model spot a row offers when the pointer sits at `offset` of its height.
fn drop_target_at(row: &LayerRow, position: DropAt) -> (Option<Uuid>, usize) {
    match position {
        DropAt::Into => (Some(row.element.id), row.element.children.len()),
        DropAt::Before => (row.parent, row.index + 1),
        DropAt::After => (row.parent, row.index),
    }
}

/// Where a grabbed layer lands, or nothing when that row is not a valid new home for it.
fn resolve_drop(
    source: (Uuid, Uuid, Uuid, Option<Uuid>, usize),
    target: (Uuid, Uuid, Option<Uuid>, usize),
) -> Option<(Option<Uuid>, usize)> {
    let (source_page, source_size, source_id, source_parent, source_index) = source;
    let (page, size, parent, index) = target;
    if source_page != page || source_size != size || Some(source_id) == parent {
        return None;
    }
    // Siblings count from the model index, and the grabbed layer still sits in the list.
    let index = if source_parent == parent && source_index < index {
        index - 1
    } else {
        index
    };
    Some((parent, index))
}

/// The ids every linked copy's definition supplies; they follow the definition, not the copy.
fn nested_layer_ids(project: &Project) -> BTreeSet<Uuid> {
    fn walk(root: Uuid, element: &Element, path: &mut Vec<usize>, ids: &mut BTreeSet<Uuid>) {
        for (index, child) in element.children.iter().enumerate() {
            path.push(index);
            ids.insert(desegnos_core::nested_element_id(root, path));
            walk(root, child, path, ids);
            path.pop();
        }
    }
    fn visit(elements: &[Element], project: &Project, ids: &mut BTreeSet<Uuid>) {
        for element in elements {
            if let Some(link) = element.link
                && let Some(definition) = project.linked.get(&link)
            {
                walk(element.id, &definition.master, &mut Vec::new(), ids);
            }
            visit(&element.children, project, ids);
        }
    }
    let mut ids = BTreeSet::new();
    for page in &project.pages {
        visit(&page.elements, project, &mut ids);
    }
    ids
}

/// The layer rows that carry a behaviour: a change pointer whose ends are the same layer.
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

/// A boundary is named after its page; the size is only extra information when the page has
/// more than one. The canvas label and the layer row must agree, as in the React canvas.
pub(super) fn boundary_label(page: &desegnos_core::Page, size: &PageSize) -> String {
    if page.sizes.len() > 1 {
        format!("{} · {}", page.name, size.label)
    } else {
        page.name.clone()
    }
}

/// The boundary kind a project adds by default, from its template.
fn project_kind(project: &Project) -> (&'static str, OutputType, BoundaryKind, (u32, u32)) {
    match project.template {
        CanvasTemplate::SlideDeck => ("Slide", OutputType::Slide, BoundaryKind::Screen, (1920, 1080)),
        CanvasTemplate::SocialImage => ("Image", OutputType::Image, BoundaryKind::Screen, (1080, 1080)),
        _ => ("Page", OutputType::Webpage, BoundaryKind::Page, (1440, 900)),
    }
}

/// A fresh Blank project has no boundaries or other canvas content, so the canvas can offer
/// its first page without covering anything already there.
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

/// The path a new boundary takes: the first boundary of an empty project is the home route.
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
    match &item.kind {
        ReferenceKind::Element { element, .. } => element
            .name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| element.kind.label().into()),
        ReferenceKind::Note { text } => text
            .trim()
            .split('\n')
            .next()
            .filter(|line| !line.is_empty())
            .unwrap_or("Note")
            .to_owned(),
        ReferenceKind::Link { title, url } => {
            let title = title.trim();
            if title.is_empty() {
                url.trim().to_owned()
            } else {
                title.to_owned()
            }
        }
        ReferenceKind::Image { name, .. } => {
            let name = name.trim();
            if name.is_empty() {
                "Picture".into()
            } else {
                name.to_owned()
            }
        }
        ReferenceKind::Swatch { color } => color.clone(),
    }
}

fn reference_icon(item: &desegnos_core::ReferenceItem) -> &'static str {
    match item.kind {
        ReferenceKind::Link { .. } => "link",
        ReferenceKind::Swatch { .. } => "fill-color",
        ReferenceKind::Image { .. } => "image",
        _ => "note",
    }
}

/// The boundary glyph per output, matching `boundaryIcon` in the web editor.
fn boundary_icon(output: OutputType) -> &'static str {
    match output {
        OutputType::Slide => "rectangle",
        OutputType::Image => "image",
        OutputType::Webpage => "canvas",
    }
}

fn request_label(request: &desegnos_core::PendingRequest) -> String {
    request
        .text
        .trim()
        .split('\n')
        .next()
        .filter(|line| !line.is_empty())
        .unwrap_or("Empty request")
        .to_owned()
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
        !self
            .cache
            .get("layers-collapsed")
            .and_then(Value::as_array)
            .is_some_and(|keys| keys.iter().any(|value| value == key))
    }
    fn toggle_layer_section(&mut self, key: &str, cx: &mut Context<Self>) {
        let mut keys = self
            .cache
            .get("layers-collapsed")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if let Some(index) = keys.iter().position(|value| value == key) {
            keys.remove(index);
        } else {
            keys.push(json!(key));
        }
        self.cache.insert("layers-collapsed".into(), json!(keys));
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
                div()
                    .id(id)
                    .w(px(18.))
                    .h(px(18.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted))
                    .tooltip(crate::ui::tip(label))
                    .child(icon("plus", 12., t.muted))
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
    fn commit_layer_name(
        &mut self,
        page: Uuid,
        size: Uuid,
        id: Uuid,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let original = self
            .hits
            .iter()
            .find(|h| h.page == page && h.size == size && h.element.id == id)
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
    /// The layer rows the keyboard can walk in the boundary the selection sits in, in the
    /// order they are shown, as React's per-boundary tree does.
    fn layer_rows(&self, cx: &App) -> Option<(Uuid, Uuid, Vec<LayerRow>)> {
        let (page_id, size_id) = self.boundary?;
        let project = self.session.project();
        let page = project.page(page_id).ok()?;
        let size = page.sizes.iter().find(|size| size.id == size_id)?;
        let query = self.fields.value("layers-search", cx).trim().to_lowercase();
        if query.is_empty() && !self.section_open(&format!("boundary:{size_id}")) {
            return None;
        }
        let elements = desegnos_core::resolve_for_size(project, page, size.id);
        let named = boundary_label(page, size).to_lowercase().contains(&query);
        let keep = if !query.is_empty() && !named {
            Some(matching_ids(&elements, &query))
        } else {
            None
        };
        let rows = flatten_layers(&elements, &self.collapsed_layers, keep.as_ref());
        Some((page_id, size_id, rows))
    }
    /// Walks the focused boundary's rows with the arrows and collapses or expands with the
    /// sideways arrows, as React's layer tree does.
    fn layers_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.alt
            || modifiers.control
            || modifiers.platform
            || self.cache.contains_key("layer-rename")
        {
            return;
        }
        let Some((page, size, rows)) = self.layer_rows(cx) else {
            return;
        };
        let current = self
            .layers_cursor
            .and_then(|id| rows.iter().position(|row| row.element.id == id));
        let Some(index) = current else {
            return;
        };
        let row = &rows[index];
        let last = rows.len().saturating_sub(1);
        let key = normalized(event.keystroke.key.as_str());
        let next = match key.as_str() {
            "down" => (index + 1).min(last),
            "up" => index.saturating_sub(1),
            "home" => 0,
            "end" => last,
            "right" if !row.element.children.is_empty() && !row.open => {
                self.collapsed_layers.remove(&row.element.id);
                index
            }
            "left" if !row.element.children.is_empty() && row.open => {
                self.collapsed_layers.insert(row.element.id);
                index
            }
            _ => return,
        };
        let id = rows[next].element.id;
        self.layers_cursor = Some(id);
        self.select_element(page, size, id, modifiers.shift, window, cx);
        cx.stop_propagation();
    }
    fn select_element(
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
        // React focuses the layer row inside the tree, so its arrow keys come before the
        // editor's shortcuts.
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
        };
        let (moves, reference) = super::boundary_layout::place(project, Uuid::nil(), &size);
        let name = next_boundary_name(project, prefix);
        let path = new_page_path(project, &name);
        // The canvas first-page action frames the page it creates; Layers keeps its unframed
        // add semantics.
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
        self.execute(
            Command::CreateBoundary {
                page: desegnos_core::Page {
                    id: Uuid::new_v4(),
                    name,
                    path,
                    included: true,
                    output,
                    sizes: vec![size],
                    background: "#ffffff".into(),
                    elements: vec![],
                },
                after_page_id: None,
                moves,
                reference,
            },
            cx,
        );
    }
    pub(super) fn delete_boundary(&mut self, page: Uuid, size: Uuid, cx: &mut Context<Self>) {
        let Some(found) = self.session.project().page(page).ok().cloned() else {
            return;
        };
        let remove_size = found.sizes.first().map(|first| first.id) != Some(size);
        let (page_ids, size_ids) = if remove_size {
            (vec![], vec![(page, size)])
        } else {
            (vec![page], vec![])
        };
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
        let focus = self.reveal_target();
        if focus != self.layers_selection {
            self.layers_selection = focus;
            self.layers_reveal = focus;
        }
        if !self.fields.contains("layers-search") {
            let input = self
                .fields
                .state("layers-search", "", FieldMode::SingleClearing, window, cx);
            cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let search = self
            .fields
            .state("layers-search", "", FieldMode::SingleClearing, window, cx);
        if !self.cache.contains_key("layers-search-placeholder") {
            search.update(cx, |input, cx| {
                input.set_placeholder("Search layers", window, cx)
            });
            self.cache
                .insert("layers-search-placeholder".into(), json!(true));
        }
        let query = self.fields.value("layers-search", cx).trim().to_lowercase();
        let (prefix, _, _, _) = project_kind(self.session.project());
        let controls = div()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .pb(px(crate::theme::SPACE_2))
            .child(crate::ui::field_input(&search, cx))
            .child(
                div().flex().child(
                    crate::ui::labeled_icon(
                        "layers-add-boundary",
                        "plus",
                        format!("Add {}", prefix.to_lowercase()),
                        false,
                        cx,
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.add_boundary(None, cx))),
                ),
            );
        let mut tree = div()
            .id("layers-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.layers_scroll)
            .flex()
            .flex_col()
            .gap(px(1.));
        tree = tree.child(self.styles_section(window, cx));
        tree = tree.child(self.views_section(window, cx));
        tree = tree.child(
            self.boundary_sections(&query, window, cx)
                .track_focus(&self.layers_focus)
                .on_key_down(cx.listener(Self::layers_key)),
        );
        tree = tree.child(self.request_section(&query, cx));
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
            .child(controls)
            .child(tree)
    }
    /// The Layers tree row the current selection sits on: an element, the page boundary it
    /// belongs to, or a request, reference or pointer.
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
    /// A measuring overlay for the row a selection made outside the panel must reveal: the
    /// tree only knows where a row painted once the frame is laid out.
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
    /// Scrolls the Layers tree the least amount that brings the revealed row into view, as
    /// the React editor does for a layer selected on the canvas.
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
    fn styles_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("styles");
        let styles = self.session.project().styles.clone();
        let mut body = div().flex().flex_col().gap_2().w_full();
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
                        s.execute(
                            Command::UpdateColourStyle {
                                style: ColourStyle {
                                    id,
                                    name: name.trim().to_owned(),
                                    value: s
                                        .session
                                        .project()
                                        .styles
                                        .colours
                                        .iter()
                                        .find(|style| style.id == id)
                                        .map(|style| style.value.clone())
                                        .unwrap_or_default(),
                                },
                            },
                            cx,
                        );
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
                                s.execute(
                                    Command::UpdateColourStyle {
                                        style: ColourStyle {
                                            id,
                                            name: s
                                                .session
                                                .project()
                                                .styles
                                                .colours
                                                .iter()
                                                .find(|style| style.id == id)
                                                .map(|style| style.name.clone())
                                                .unwrap_or_default(),
                                            value: value.unwrap_or_default(),
                                        },
                                    },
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
                                let Some(mut style) = s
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
                                style.name = name.trim().to_owned();
                                s.execute(Command::UpdateTextStyle { style }, cx);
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
                        let Some(mut style) = s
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
                        style.font_family = font;
                        s.execute(Command::UpdateTextStyle { style }, cx);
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
                            let Some(mut style) = s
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
                            match field {
                                "size" => style.size = value,
                                "weight" => style.weight = value as u16,
                                "line-height" => style.line_height = value,
                                _ => style.letter_spacing = value,
                            }
                            s.execute(Command::UpdateTextStyle { style }, cx);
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
                            let Some(mut style) = s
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
                            style.italic = !italic;
                            s.execute(Command::UpdateTextStyle { style }, cx);
                        })),
                );
                body = body.child(details);
            }
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header("styles", "Styles", None, cx));
        if open {
            section = section.child(body);
        }
        section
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
                                s.execute(
                                    Command::UpdateNamedView {
                                        view_id: id,
                                        name: Some(name),
                                        x: None,
                                        y: None,
                                        zoom: None,
                                    },
                                    cx,
                                );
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
                        div()
                            .id(SharedString::from(format!("view-jump-{id}")))
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(crate::theme::CONTROL_MD))
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_3))
                            .px(px(crate::theme::SPACE_3))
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
                                    let view = s
                                        .session
                                        .project()
                                        .views
                                        .iter()
                                        .find(|view| view.id == id)
                                        .cloned();
                                    if let Some(view) = view {
                                        s.camera = [view.x + LEFT, view.y + TOP, view.zoom];
                                    }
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
                    // React presses the row's jump button, which also opens the menu.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            let view = s
                                .session
                                .project()
                                .views
                                .iter()
                                .find(|view| view.id == id)
                                .cloned();
                            if let Some(view) = view {
                                s.camera = [view.x + LEFT, view.y + TOP, view.zoom];
                            }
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
    fn boundary_sections(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let project = self.session.project().clone();
        let collapsed = self.collapsed_layers.clone();
        let fixed = nested_layer_ids(&project);
        let behaviour = behaviour_keys(&project);
        let mut boundaries = vec![];
        for page in &project.pages {
            for size in &page.sizes {
                boundaries.push((page.id, size.clone()));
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
            let elements = desegnos_core::resolve_for_size(&project, page, size.id);
            let named = name.to_lowercase().contains(query);
            let keep = if !query.is_empty() && !named {
                Some(matching_ids(&elements, query))
            } else {
                None
            };
            if let Some(keep) = &keep
                && keep.is_empty()
            {
                continue;
            }
            let section_key = format!("boundary:{}", size.id);
            let open = if query.is_empty() {
                self.section_open(&section_key)
            } else {
                true
            };
            let rows = flatten_layers(&elements, &collapsed, keep.as_ref());
            // React lights a boundary head whenever its page is focused and no layer on
            // that page is selected, so every size of the focused page shows selected.
            let selected = self.boundary.is_some_and(|(focused, _)| focused == page_id)
                && !self.selected.is_some_and(|(page, _, _)| page == page_id)
                && !self.additional.iter().any(|&(page, _, _)| page == page_id);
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
            if elements.is_empty() {
                head = head.child(div().w(px(20.)).flex_shrink_0());
            } else {
                let key = format!("boundary:{}", size.id);
                head = head.child(
                    div()
                        .id(SharedString::from(format!("boundary-fold-{}", size.id)))
                        .w(px(20.))
                        .h(px(crate::theme::CONTROL_SM))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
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
            let label = div()
                .id(SharedString::from(format!("boundary-select-{}", size.id)))
                .flex_1()
                .min_w(px(0.))
                .h(px(crate::theme::CONTROL_MD))
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .px(px(crate::theme::SPACE_3))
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
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.reference = None;
                    s.pointer = None;
                    s.boundary = Some((page_id, size.id));
                    w.focus(&s.focus);
                    cx.notify();
                }));
            head = head.child(label).child(self.row_toggle(
                format!("delete-boundary-{}", size.id),
                "trash", 13.,
                false,
                move |s, cx| s.delete_boundary(page_id, size.id, cx),
                cx,
            )
            .tooltip(crate::ui::tip("Delete boundary")));
            let count = elements.len();
            head = head.on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                s.drop_layer(
                    drag,
                    json!({"page": page_id, "size": size.id, "parent": null, "index": count}),
                    cx,
                );
            }));
            // React opens the menu from anywhere on the row, selecting it first.
            head = head.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.reference = None;
                    s.pointer = None;
                    s.boundary = Some((page_id, size.id));
                    s.open_layer_menu(e, window, cx);
                }),
            );
            if let Some(overlay) = self.reveal_overlay(LayerReveal::Boundary(size.id)) {
                head = head.relative().child(overlay);
            }
            // Each size renders its own copy of the same model elements. GPUI composes
            // nested element identities from their parents, so this stable per-size id
            // scopes the repeated row/control ids and keeps their hover state separate.
            let mut group = div()
                .id(SharedString::from(format!("boundary-group-{}", size.id)))
                .flex()
                .flex_col()
                .gap(px(1.))
                .w_full()
                .border_t_1()
                .border_color(crate::theme::tokens(cx).border_soft)
                .pt(px(crate::theme::SPACE_2));
            group = group.child(head);
            if open {
                for row in &rows {
                    group = group.child(self.element_row(
                        page_id,
                        size.id,
                        row,
                        &fixed,
                        behaviour.contains(&(page_id, row.element.id)),
                        window,
                        cx,
                    ));
                }
            }
            groups = groups.child(group);
        }
        groups
    }
    /// React marks a layer row selected by element id alone: a layer picked in one size
    /// lights the same row in every boundary that draws it, and a target made at all
    /// sizes lights every row, so the size (and page) of the stored target do not matter.
    fn layer_picked(&self, id: Uuid) -> bool {
        self.selected.is_some_and(|(_, element, _)| element == id)
            || self.additional.iter().any(|&(_, element, _)| element == id)
    }
    #[allow(clippy::too_many_arguments)]
    fn element_row(
        &mut self,
        page: Uuid,
        size: Uuid,
        row: &LayerRow,
        fixed: &BTreeSet<Uuid>,
        has_behaviour: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = row.element.id;
        let label = row.element.label();
        let linked = row.element.link.is_some();
        let linked_name = desegnos_core::link_location(self.session.project(), id)
            .filter(|at| at.path.is_empty())
            .and_then(|at| {
                self.session
                    .project()
                    .linked
                    .get(&at.definition)
                    .map(|definition| definition.name.clone())
            });
        // React titles the row with the linked group it comes from, then its rename gesture.
        let movable = !fixed.contains(&id);
        let mut title = label.clone();
        if let Some(name) = &linked_name {
            title = format!("{title} · linked as {name}");
        }
        if movable {
            title = format!("{title} · double-click to rename");
        }
        let target = (page, id, size);
        let picked = self.layer_picked(id);
        let hint = self
            .cache
            .get("layer-drop")
            .filter(|hint| {
                hint["element"]
                    .as_str()
                    .and_then(|value| Uuid::parse_str(value).ok())
                    == Some(id)
            })
            .and_then(|hint| hint["at"].as_str())
            .map(DropAt::parse);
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
        match hint {
            Some(DropAt::Before) => {
                line = line.border_t_2().border_color(t.accent);
            }
            Some(DropAt::After) => {
                line = line.border_b_2().border_color(t.accent);
            }
            Some(DropAt::Into) => {
                line = line.border_1().border_color(t.accent);
            }
            None => {}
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
        // React opens the menu from anywhere on the row; renaming has no row button to press.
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
                div()
                    .id(SharedString::from(format!("layer-fold-{id}")))
                    .w(px(20.))
                    .h(px(crate::theme::CONTROL_SM))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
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
        // Hover groups are plain names, not scoped element ids, so include the size:
        // the same model layer can be drawn by several linked boundary sizes at once.
        let group = SharedString::from(format!("layer-row-{size}-{id}"));
        line = line.group(group.clone());
        // React reveals the row's controls on hover or while anything inside the row has
        // focus; the focused row here is the tree's keyboard cursor.
        let focused = self.layers_cursor == Some(id) && self.layers_focus.is_focused(window);
        let locks = if locked || focused { 1. } else { 0. };
        let eyes = if !visible || focused { 1. } else { 0. };
        line = line.child(self.row_toggle(
            format!("layer-lock-{id}"),
            if locked { "lock" } else { "unlock" }, 13.,
            locked,
            move |s, cx| {
                let Some(hit) = s
                    .hits
                    .iter()
                    .find(|h| h.page == page && h.size == size && h.element.id == id)
                else {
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
                let Some(hit) = s
                    .hits
                    .iter()
                    .find(|h| h.page == page && h.size == size && h.element.id == id)
                else {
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
                s.execute(
                    Command::DeleteItems {
                        elements: vec![(page, id)],
                        reference_ids: vec![],
                        pointer_ids: vec![],
                        request_ids: vec![],
                        page_ids: vec![],
                        size_ids: vec![],
                        linked_ids: vec![],
                    },
                    cx,
                );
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
        let model = row.clone();
        let mut row_box = div().pl(px((row.depth * 12) as f32)).w_full();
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
                    let offset = f32::from(e.event.position.y - e.bounds.top())
                        / f32::from(e.bounds.size.height).max(1.);
                    let at = drop_position(can_contain, offset);
                    let (to_parent, to_index) = drop_target_at(&model, at);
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
                    if target["element"] != json!(id) {
                        return;
                    }
                    s.cache.remove("layer-drop");
                    s.drop_layer(drag, target, cx);
                    cx.stop_propagation();
                }));
        }
        row_box.child(line)
    }
    fn request_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("requests");
        let requests = self
            .session
            .project()
            .requests
            .iter()
            .filter(|request| request_label(request).to_lowercase().contains(query))
            .cloned()
            .collect::<Vec<_>>();
        if requests.is_empty() {
            return div();
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pl(px(crate::theme::SPACE_5));
        for request in requests {
            let id = request.id;
            let picked = self.selected_items.contains(&CanvasItem::Request(id));
            let label = request_label(&request);
            let t = crate::theme::tokens(cx);
            let mut row = div()
                .id(SharedString::from(format!("request-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .rounded(px(crate::theme::RADIUS_SM))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                        s.flush_properties(cx);
                        s.select_item(CanvasItem::Request(id), false);
                        s.open_layer_menu(e, window, cx);
                    }),
                );
            if picked {
                row = row.bg(t.selected);
            }
            if let Some(overlay) = self.reveal_overlay(LayerReveal::Item(CanvasItem::Request(id))) {
                row = row.relative().child(overlay);
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("request-row-{id}")))
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(crate::theme::CONTROL_MD))
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_3))
                        .px(px(crate::theme::SPACE_3))
                        .text_size(px(crate::theme::TEXT_SM))
                        .when(picked, |d| {
                            d.bg(t.selected).border_color(t.accent)
                        })
                        .when(!picked, move |d| d.hover(move |d| d.bg(t.surface_muted)))
                        .child(icon("text", 12., t.muted))
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.flush_properties(cx);
                            s.select_item(CanvasItem::Request(id), false);
                            w.focus(&s.focus);
                            cx.notify();
                        })),
                )
                .child(self.row_toggle(
                    format!("delete-request-{id}"),
                    "trash", 13.,
                    false,
                    move |s, cx| {
                        s.execute(
                            Command::DeleteItems {
                                elements: vec![],
                                reference_ids: vec![],
                                pointer_ids: vec![],
                                request_ids: vec![id],
                                page_ids: vec![],
                                size_ids: vec![],
                                linked_ids: vec![],
                            },
                            cx,
                        );
                    },
                    cx,
                )
                .tooltip(crate::ui::tip("Delete request"))),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header("requests", "Requests", None, cx));
        if open {
            section = section.child(body);
        }
        section
    }
    fn reference_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("reference");
        let mut items = self.session.project().reference.clone();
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
        let items = items
            .into_iter()
            .filter(|item| reference_label(item).to_lowercase().contains(query))
            .collect::<Vec<_>>();
        if items.is_empty() {
            return div();
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pl(px(crate::theme::SPACE_5));
        for item in items {
            let id = item.id;
            let label = reference_label(&item);
            let icon_name = reference_icon(&item);
            let picked = self.reference == Some(id)
                || self.selected_items.contains(&CanvasItem::Reference(id));
            let t = crate::theme::tokens(cx);
            let mut row = div()
                .id(SharedString::from(format!("reference-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                        s.flush_properties(cx);
                        s.select_item(CanvasItem::Reference(id), false);
                        s.open_layer_menu(e, window, cx);
                    }),
                );
            if picked {
                row = row.bg(t.selected);
            }
            if let Some(overlay) =
                self.reveal_overlay(LayerReveal::Item(CanvasItem::Reference(id)))
            {
                row = row.relative().child(overlay);
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("reference-row-{id}")))
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(crate::theme::CONTROL_MD))
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_3))
                        .px(px(crate::theme::SPACE_3))
                        .when(picked, |d| {
                            d.bg(t.selected).border_color(t.accent)
                        })
                        .when(!picked, move |d| d.hover(move |d| d.bg(t.surface_muted)))
                        .child(icon(icon_name, 12., t.muted))
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.flush_properties(cx);
                            s.select_item(CanvasItem::Reference(id), false);
                            w.focus(&s.focus);
                            cx.notify();
                        })),
                )
                .child(self.row_toggle(
                    format!("delete-reference-{id}"),
                    "trash", 13.,
                    false,
                    move |s, cx| {
                        s.execute(
                            Command::DeleteItems {
                                elements: vec![],
                                reference_ids: vec![id],
                                pointer_ids: vec![],
                                request_ids: vec![],
                                page_ids: vec![],
                                size_ids: vec![],
                                linked_ids: vec![],
                            },
                            cx,
                        );
                    },
                    cx,
                )
                .tooltip(crate::ui::tip("Delete reference item"))),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header("reference", "Reference", None, cx));
        if open {
            section = section.child(body);
        }
        section
    }
    fn linked_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("linked");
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
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pl(px(crate::theme::SPACE_5));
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
                        div()
                            .id(SharedString::from(format!("linked-row-{id}")))
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(crate::theme::CONTROL_MD))
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_3))
                            .px(px(crate::theme::SPACE_3))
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
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header("linked", "Linked", None, cx));
        if open {
            section = section.child(body);
        }
        section
    }
    fn pointer_section(&mut self, query: &str, cx: &mut Context<Self>) -> Div {
        let open = self.section_open("pointers");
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
        let mut body = div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pl(px(crate::theme::SPACE_5));
        for (id, label, broken) in pointers {
            let picked = self.pointer == Some(id)
                || self.selected_items.contains(&CanvasItem::Pointer(id));
            let t = crate::theme::tokens(cx);
            let colour = if broken { t.warning } else { t.muted };
            let mut row = div()
                .id(SharedString::from(format!("pointer-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_MD))
                .min_h(px(crate::theme::CONTROL_MD))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(colour)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                        s.flush_properties(cx);
                        s.select_item(CanvasItem::Pointer(id), false);
                        s.open_layer_menu(e, window, cx);
                    }),
                );
            if picked {
                row = row.bg(t.selected);
            }
            if let Some(overlay) =
                self.reveal_overlay(LayerReveal::Item(CanvasItem::Pointer(id)))
            {
                row = row.relative().child(overlay);
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("pointer-row-{id}")))
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(crate::theme::CONTROL_MD))
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_3))
                        .px(px(crate::theme::SPACE_3))
                        .when(picked, |d| {
                            d.bg(t.selected).border_color(t.accent)
                        })
                        .when(!picked, move |d| d.hover(move |d| d.bg(t.surface_muted)))
                        .child(icon("arrow-right", 12., colour))
                        .tooltip(crate::ui::tip(label.clone()))
                        .child(div().truncate().child(label))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.flush_properties(cx);
                            s.select_item(CanvasItem::Pointer(id), false);
                            w.focus(&s.focus);
                            cx.notify();
                        })),
                )
                .child(self.row_toggle(
                    format!("delete-pointer-{id}"),
                    "trash", 13.,
                    false,
                    move |s, cx| {
                        s.execute(
                            Command::DeleteItems {
                                elements: vec![],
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
                )
                .tooltip(crate::ui::tip("Delete pointer"))),
            );
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .w_full()
            .pt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        section = section.child(self.layer_section_header("pointers", "Pointers", None, cx));
        if open {
            section = section.child(body);
        }
        section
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
    /// Opens the layers context menu where the pointer pressed, focusing its first entry as
    /// React's menu does.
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
    /// Walks the layer menu's enabled entries and runs the focused one, as React's menu does.
    fn layer_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let enabled = LAYER_MENU_ACTIONS
            .iter()
            .enumerate()
            .filter(|(_, action)| self.menu_action_enabled(action))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if enabled.is_empty() {
            return;
        }
        let cursor = self
            .cache
            .get("layer-menu")
            .and_then(|menu| menu["cursor"].as_u64())
            .unwrap_or_default() as usize;
        let current = enabled
            .iter()
            .position(|&index| index == cursor)
            .unwrap_or_default();
        let key = normalized(event.keystroke.key.as_str());
        let next = match key.as_str() {
            "escape" => {
                self.close_layer_menu(window);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "enter" => {
                let action = LAYER_MENU_ACTIONS[enabled[current]].to_owned();
                self.close_layer_menu(window);
                self.perform(&action, "", window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "down" => (current + 1) % enabled.len(),
            "up" => (current + enabled.len() - 1) % enabled.len(),
            "home" => 0,
            "end" => enabled.len() - 1,
            _ => return,
        };
        let cursor = enabled[next];
        if let Some(menu) = self.cache.get_mut("layer-menu") {
            menu["cursor"] = json!(cursor);
        }
        cx.stop_propagation();
        cx.notify();
    }
    /// The layers context menu, at the pointer, over the whole window so it never clips.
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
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
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.close_layer_menu(w);
                    cx.notify();
                }),
            ))
            .child(panel)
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
        content = content
            .child(format!("{} copies", instances.len()))
            .child(self.button(
                "place-linked",
                "Place a copy",
                move |s, _, cx| {
                    let target = s
                        .boundary
                        .or_else(|| s.selected.map(|(p, _, z)| (p, z)))
                        .or_else(|| {
                            s.session
                                .project()
                                .pages
                                .first()
                                .and_then(|p| p.sizes.first().map(|z| (p.id, z.id)))
                        });
                    let Some((page, size)) = target else { return };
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
                        .map(|p| p.elements.len())
                        .unwrap_or(0);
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
    use super::{
        DropAt, LayerRow, drop_position, drop_target_at, first_run_blank, flatten_layers,
        matching_ids, resolve_drop, suggested_page_path,
    };
    use desegnos_core::{
        Appearance, CanvasTemplate, Element, ElementKind, PendingRequest, Project, Rect,
        ReferenceItem, ReferenceKind, empty_element,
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
        let group = element(Uuid::new_v4(), vec![]);
        let row = LayerRow {
            element: group.clone(),
            parent: None,
            index: 2,
            depth: 0,
            open: true,
        };
        assert_eq!(drop_target_at(&row, DropAt::Before), (None, 3));
        assert_eq!(drop_target_at(&row, DropAt::After), (None, 2));
        let nested = LayerRow {
            element: element(group.id, vec![element(Uuid::new_v4(), vec![])]),
            parent: None,
            index: 1,
            depth: 0,
            open: true,
        };
        assert_eq!(drop_target_at(&nested, DropAt::Into), (Some(nested.element.id), 1));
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
    fn searching_keeps_matches_their_parents_and_children() {
        let child = element(Uuid::new_v4(), vec![]);
        let parent = element(Uuid::new_v4(), vec![child.clone()]);
        let keep = matching_ids(std::slice::from_ref(&parent), "row");
        assert!(keep.contains(&parent.id) && keep.contains(&child.id));
        let keep = matching_ids(std::slice::from_ref(&parent), "nothing");
        assert!(keep.is_empty());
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
}
