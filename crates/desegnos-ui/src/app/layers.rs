use super::*;
use desegnos_core::{
    BoundaryKind, CanvasTemplate, ColourStyle, ElementKind, OutputType, PageSize, PointerKind,
    PointerSource, PointerTarget, ReferenceKind,
};
use gpui_component::input::{Input, InputEvent};

const ROW_HEIGHT: f32 = 28.;
const MENU_WIDTH: f32 = 200.;
type SectionAdd = Option<(&'static str, fn(&mut AppView, &mut Context<AppView>))>;

#[derive(Clone)]
struct LayerDrag {
    project: Uuid,
    targets: Vec<(Uuid, Uuid, Uuid)>,
    label: String,
    position: Point<Pixels>,
}
impl Render for LayerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.position.x).pt(self.position.y).child(
            div()
                .px_3()
                .py_2()
                .rounded_sm()
                .bg(rgb(0x0d99ff))
                .text_color(rgb(0xffffff))
                .child(self.label.clone()),
        )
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

fn boundary_label(page: &desegnos_core::Page, size: &PageSize) -> String {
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
        ReferenceKind::Link { .. } => "↗",
        ReferenceKind::Swatch { .. } => "■",
        ReferenceKind::Image { .. } => "▨",
        _ => "◇",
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
        ElementKind::Box => "▭",
        ElementKind::Group => "▣",
        ElementKind::Text => "T",
        ElementKind::Ellipse => "◯",
        ElementKind::Line => "╱",
        ElementKind::Image => "▨",
        ElementKind::Button => "▤",
        ElementKind::Link => "↗",
        ElementKind::Input { .. } => "▭",
        ElementKind::Textarea => "≡",
        ElementKind::Select { .. } => "⌄",
        ElementKind::Checkbox => "✓",
        ElementKind::Radio => "◉",
        ElementKind::Video => "▶",
        ElementKind::Audio => "♪",
        ElementKind::Embed => "⧉",
        ElementKind::Code { .. } => "‹›",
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
        let mut head = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(18.))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(chrome_color(0x1e1e1e, cx))
                    .child(title.to_owned()),
            );
        if let Some((id, action)) = add {
            head = head.child(
                div()
                    .id(id)
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(chrome_color(0x666666, cx))
                    .hover(|d| d.text_color(chrome_color(0x1e1e1e, cx)))
                    .child("+")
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
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(chrome_color(0x666666, cx))
                .child(if open { "▾" } else { "▸" })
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
        let mut node = div().flex().flex_col().gap_1().w_full();
        if !label.is_empty() {
            node = node.child(
                div()
                    .text_xs()
                    .text_color(chrome_color(0x666666, cx))
                    .child(label.to_owned()),
            );
        }
        node.child(Input::new(&state).w_full())
    }
    fn row_toggle(
        &self,
        id: String,
        glyph: &'static str,
        active: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let node = div()
            .id(SharedString::from(id))
            .w(px(22.))
            .h(px(22.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .cursor_pointer()
            .text_size(px(12.))
            .hover(|d| d.bg(chrome_color(0xe6e6e6, cx)))
            .child(glyph);
        let node = if active {
            node.text_color(rgb(0x0a65b6))
        } else {
            node.text_color(chrome_color(0x666666, cx))
        };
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
        self.boundary = None;
        self.reference = None;
        self.pointer = None;
        window.focus(&self.focus);
        cx.notify();
    }
    fn add_boundary(&mut self, cx: &mut Context<Self>) {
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
        let path = suggested_page_path(&name, &project.pages.iter().map(|p| p.path.clone()).collect::<Vec<_>>());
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
    fn delete_boundary(&mut self, page: Uuid, size: Uuid, cx: &mut Context<Self>) {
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
        if !self.fields.contains("layers-search") {
            let input = self
                .fields
                .state("layers-search", "", FieldMode::Single, window, cx);
            cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let search = self
            .fields
            .state("layers-search", "", FieldMode::Single, window, cx);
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
            .gap_1()
            .p_2()
            .border_b_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .child(Input::new(&search).w_full())
            .child(div().flex().child(self.button(
                "layers-add-boundary",
                &format!("+ Add {}", prefix.to_lowercase()),
                |s, _, cx| s.add_boundary(cx),
                cx,
            )));
        let mut tree = div()
            .id("layers-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .p_2();
        tree = tree.child(self.styles_section(window, cx));
        tree = tree.child(self.views_section(window, cx));
        tree = tree.child(self.boundary_sections(&query, window, cx));
        tree = tree.child(self.request_section(&query, cx));
        tree = tree.child(self.reference_section(&query, cx));
        tree = tree.child(self.linked_section(&query, cx));
        tree = tree.child(self.pointer_section(&query, cx));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(controls)
            .child(tree)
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
                        .child(
                            div()
                                .w(px(20.))
                                .h(px(20.))
                                .flex_shrink_0()
                                .rounded_sm()
                                .border_1()
                                .border_color(chrome_color(0xd4d4d4, cx))
                                .bg(color(&value)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.commit_input(
                                    &format!("style-value-{id}"),
                                    "",
                                    value.clone(),
                                    window,
                                    cx,
                                    move |s, value, cx| {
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
                                                    value,
                                                },
                                            },
                                            cx,
                                        );
                                    },
                                )),
                        )
                        .child(self.row_toggle(
                            format!("delete-colour-{id}"),
                            "×",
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
            let head = div()
                .id(SharedString::from(format!("text-style-head-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .h(px(24.))
                .cursor_pointer()
                .child(
                    div()
                        .w(px(16.))
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(chrome_color(0x666666, cx))
                        .child(if open_style { "▾" } else { "▸" }),
                )
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .child(name.clone()),
                )
                .child(self.row_toggle(
                    format!("delete-text-style-{id}"),
                    "×",
                    false,
                    move |s, cx| {
                        s.execute(Command::RemoveTextStyle { id }, cx);
                    },
                    cx,
                ))
                .on_click(cx.listener({
                    let key = format!("text-style-{id}");
                    move |s, _, _, cx| s.toggle_layer_section(&key, cx)
                }));
            body = body.child(head);
            if open_style {
                let mut details = div().flex().flex_col().gap_1().w_full().pl_2();
                details = details.child(self.commit_input(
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
                ));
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
                for (field, label, value) in [
                    ("size", "S", style.size),
                    ("weight", "W", style.weight as f64),
                    ("line-height", "LH", style.line_height),
                    ("letter-spacing", "LS", style.letter_spacing),
                ] {
                    details = details.child(self.commit_input(
                        &format!("text-style-{field}-{id}"),
                        label,
                        format!("{value}"),
                        window,
                        cx,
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
                    ));
                }
                let italic = !style.italic;
                details = details.child(self.button(
                    &format!("text-style-italic-{id}"),
                    if style.italic { "✓ Italic" } else { "Italic" },
                    move |s, _, cx| {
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
                        style.italic = italic;
                        s.execute(Command::UpdateTextStyle { style }, cx);
                    },
                    cx,
                ));
                body = body.child(details);
            }
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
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
        let mut body = div().flex().flex_col().gap_1().w_full();
        for view in views {
            let id = view.id;
            let name = view.name.clone();
            let mut row = div()
                .id(SharedString::from(format!("view-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .h(px(26.))
                .rounded_sm()
                .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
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
                row = row.child(div().flex_1().min_w_0().child(Input::new(&state)));
            } else {
                row = row
                    .child(
                        div()
                            .id(SharedString::from(format!("view-jump-{id}")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .cursor_pointer()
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
                        "×",
                        false,
                        move |s, cx| s.execute(Command::RemoveNamedView { view_id: id }, cx),
                        cx,
                    ));
            }
            body = body.child(row);
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
        section = section.child(self.layer_section_header(
            "views",
            "Views",
            Some(("layers-add-view", |s, cx| s.save_view("", cx))),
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
        let mut first_group = true;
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
            let selected = self.boundary == Some((page_id, size.id))
                && self.selected.is_none()
                && self.selected_items.is_empty();
            let mut head = div()
                .id(SharedString::from(format!("boundary-{}", size.id)))
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
            if selected {
                head = head.bg(rgb(0xdbeefe));
            }
            if elements.is_empty() {
                head = head.child(div().w(px(20.)).flex_shrink_0());
            } else {
                let key = format!("boundary:{}", size.id);
                head = head.child(
                    div()
                        .id(SharedString::from(format!("boundary-fold-{}", size.id)))
                        .w(px(20.))
                        .h(px(24.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(chrome_color(0x666666, cx))
                        .child(if open { "▾" } else { "▸" })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.toggle_layer_section(&key, cx);
                            cx.stop_propagation();
                        })),
                );
            }
            let mut label = div()
                .id(SharedString::from(format!("boundary-select-{}", size.id)))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(12.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(chrome_color(0x666666, cx))
                        .child(match page.output {
                            OutputType::Slide => "▭",
                            OutputType::Image => "▨",
                            OutputType::Webpage => "▦",
                        }),
                )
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
            label = label.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.boundary = Some((page_id, size.id));
                    s.cache.insert(
                        "layer-menu".into(),
                        json!({"x": f32::from(e.position.x), "y": f32::from(e.position.y)}),
                    );
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
            head = head.child(label).child(self.row_toggle(
                format!("delete-boundary-{}", size.id),
                "×",
                false,
                move |s, cx| s.delete_boundary(page_id, size.id, cx),
                cx,
            ));
            let count = elements.len();
            head = head.on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                s.drop_layer(
                    drag,
                    json!({"page": page_id, "size": size.id, "parent": null, "index": count}),
                    cx,
                );
            }));
            let mut group = div().flex().flex_col().gap_1().w_full();
            if !first_group {
                group = group.border_t_1().border_color(chrome_color(0xe6e6e6, cx)).pt_2();
            }
            first_group = false;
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
        let movable = !fixed.contains(&id);
        let target = (page, id, size);
        let picked = self.selected == Some(target) || self.additional.contains(&target);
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
        let mut line = div()
            .id(SharedString::from(format!("layer-{id}")))
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex()
            .items_center()
            .gap_1()
            .pr_1()
            .rounded_sm()
            .overflow_hidden()
            .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
        if picked {
            line = line.bg(rgb(0xdbeefe));
        }
        if !row.element.visible {
            line = line.opacity(0.55);
        }
        match hint {
            Some(DropAt::Before) => {
                line = line.border_t_2().border_color(rgb(0x0d99ff));
            }
            Some(DropAt::After) => {
                line = line.border_b_2().border_color(rgb(0x0d99ff));
            }
            Some(DropAt::Into) => {
                line = line.border_1().border_color(rgb(0x0d99ff));
            }
            None => {}
        }
        if row.element.kind.holds_children() && !row.element.children.is_empty() {
            let collapsed = !row.open;
            line = line.child(
                div()
                    .id(SharedString::from(format!("layer-fold-{id}")))
                    .w(px(20.))
                    .h(px(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(chrome_color(0x666666, cx))
                    .child(if collapsed { "▸" } else { "▾" })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.collapsed_layers.remove(&id) {
                            s.collapsed_layers.insert(id);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        } else {
            line = line.child(div().w(px(20.)).flex_shrink_0());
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
            line = line.child(div().flex_1().min_w_0().child(Input::new(&state)));
        } else {
            let name = row.element.name.clone().unwrap_or_default();
            let mut select = div()
                .id(SharedString::from(format!("layer-select-{id}")))
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .text_size(px(11.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(chrome_color(0x666666, cx))
                        .child(if linked { "⧉" } else { kind_icon(&row.element.kind) }),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(chrome_color(
                            if row.element.visible { 0x1e1e1e } else { 0x999999 },
                            cx,
                        ))
                        .child(label.clone()),
                );
            if name.trim().is_empty() {
                select = select.text_color(chrome_color(0x666666, cx));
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
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            if s.selected != Some(target) && !s.additional.contains(&target) {
                                s.selected = Some(target);
                                s.additional.clear();
                                s.selected_items.clear();
                            }
                            s.cache.insert(
                                "layer-menu".into(),
                                json!({"x": f32::from(e.position.x), "y": f32::from(e.position.y)}),
                            );
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        if has_behaviour {
            line = line.child(
                div()
                    .flex_shrink_0()
                    .w(px(18.))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(crate::theme::tokens(cx).annotation)
                    .child("</>"),
            );
        }
        let locked = row.element.locked;
        let visible = row.element.visible;
        let group = SharedString::from(format!("layer-row-{id}"));
        line = line.group(group.clone());
        let locks = if locked { 1. } else { 0. };
        let eyes = if visible { 0. } else { 1. };
        line = line.child(self.row_toggle(
            format!("layer-lock-{id}"),
            if locked { "▣" } else { "▢" },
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
        ).opacity(locks).group_hover(group.clone(), |d| d.opacity(1.)));
        line = line.child(self.row_toggle(
            format!("layer-eye-{id}"),
            if visible { "◉" } else { "◌" },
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
        ).opacity(eyes).group_hover(group.clone(), |d| d.opacity(1.)));
        line = line.child(self.row_toggle(
            format!("layer-delete-{id}"),
            "×",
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
        ).opacity(0.).group_hover(group, |d| d.opacity(1.)));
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
            label: label.clone(),
            position: Point::default(),
        };
        let can_contain = row.element.kind.holds_children();
        let model = row.clone();
        let row_box = div().pl(px((row.depth * 12) as f32)).w_full();
        if movable {
            line = line
                .cursor(CursorStyle::OpenHand)
                .on_drag(payload, |payload: &LayerDrag, position, _, cx| {
                    let mut payload = payload.clone();
                    payload.position = position;
                    cx.new(|_| payload)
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
        let mut body = div().flex().flex_col().gap_1().w_full();
        for request in requests {
            let id = request.id;
            let picked = self.selected_items.contains(&CanvasItem::Request(id));
            let label = request_label(&request);
            let mut row = div()
                .id(SharedString::from(format!("request-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .h(px(26.))
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
            if picked {
                row = row.bg(rgb(0xdbeefe));
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("request-row-{id}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .child("T")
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
                    "×",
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
                )),
            );
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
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
        let mut body = div().flex().flex_col().gap_1().w_full();
        for item in items {
            let id = item.id;
            let label = reference_label(&item);
            let icon = reference_icon(&item);
            let picked = self.reference == Some(id)
                || self.selected_items.contains(&CanvasItem::Reference(id));
            let mut row = div()
                .id(SharedString::from(format!("reference-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .h(px(26.))
                .rounded_sm()
                .text_xs()
                .cursor_pointer()
                .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
            if picked {
                row = row.bg(rgb(0xdbeefe));
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("reference-row-{id}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon)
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
                    "×",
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
                )),
            );
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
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
        let mut body = div().flex().flex_col().gap_1().w_full();
        for definition in linked {
            let id = definition.id;
            let name = definition.name.clone();
            body = body.child(
                div()
                    .id(SharedString::from(format!("linked-{id}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(26.))
                    .rounded_sm()
                    .text_xs()
                    .child(
                        div()
                            .id(SharedString::from(format!("linked-row-{id}")))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child("⧉")
                            .child(div().truncate().child(name))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.cache.insert("linked-selection".into(), json!(id));
                                s.show_panel("linked", cx);
                            })),
                    )
                    .child(self.row_toggle(
                        format!("delete-linked-{id}"),
                        "×",
                        false,
                        move |s, cx| {
                            s.execute(Command::RemoveLinkedDefinition { id }, cx);
                        },
                        cx,
                    )),
            );
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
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
            .map(|pointer| (pointer.id, self.pointer_label(pointer)))
            .filter(|(_, label)| label.to_lowercase().contains(query))
            .collect::<Vec<_>>();
        if pointers.is_empty() {
            return div();
        }
        let mut body = div().flex().flex_col().gap_1().w_full();
        for (id, label) in pointers {
            let picked = self.pointer == Some(id)
                || self.selected_items.contains(&CanvasItem::Pointer(id));
            let mut row = div()
                .id(SharedString::from(format!("pointer-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .h(px(26.))
                .rounded_sm()
                .text_xs()
                .cursor_pointer()
                .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)));
            if picked {
                row = row.bg(rgb(0xdbeefe));
            }
            body = body.child(
                row.child(
                    div()
                        .id(SharedString::from(format!("pointer-row-{id}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child("↗")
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
                    "×",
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
                )),
            );
        }
        let mut section = div().flex().flex_col().gap_1().w_full().pt_2();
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
    fn endpoint_name(&self, endpoint: &impl Endpoint) -> String {
        endpoint.name(self)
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
        let mut panel = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_WIDTH))
            .py_1()
            .rounded_md()
            .bg(chrome_color(0xffffff, cx))
            .border_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for action in [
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
        ] {
            let enabled = self.menu_action_enabled(action);
            let (label, shortcut) = Self::action_binding(action).unwrap_or_else(|| (action.to_owned(), String::new()));
            let mut row = div()
                .id(SharedString::from(format!("layer-menu-{action}")))
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .child(div().flex_1().truncate().child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(chrome_color(0x666666, cx))
                        .child(shortcut),
                );
            if enabled {
                row = row
                    .cursor_pointer()
                    .hover(|d| d.bg(chrome_color(0xf0f0f0, cx)))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.cache.remove("layer-menu");
                        s.perform(action, "", w, cx);
                    }));
            } else {
                row = row.text_color(chrome_color(0x999999, cx));
            }
            panel = panel.child(row);
        }
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.cache.remove("layer-menu");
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
            "ungroup" => selection
                .iter()
                .any(|hit| hit.element.kind == ElementKind::Group),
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
        content = content.child(self.fields.input(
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

trait Endpoint {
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
        DropAt, LayerRow, drop_position, drop_target_at, flatten_layers, matching_ids,
        resolve_drop, suggested_page_path,
    };
    use desegnos_core::{Element, ElementKind, Rect, empty_element};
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
    fn page_paths_avoid_duplicates_and_reserved_words() {
        let paths = vec!["/page-1".to_owned()];
        assert_eq!(suggested_page_path("Page 1", &paths), "/page-1-2");
        assert_eq!(suggested_page_path("Assets", &[]), "/assets-page");
        assert_eq!(suggested_page_path("  ", &[]), "/page");
    }
}
