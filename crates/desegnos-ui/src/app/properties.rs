use super::*;
use super::property_fields::{FieldRule, LabeledText, NumberFieldPrefix};
use desegnos_core::{
    ElementLayout, ElementPadding, ElementPatch, ElementSizing, ElementStyle, ElementTextStyle, InputType,
    SizingMode, TextAlign, limits,
};

type StyleClick = Box<dyn Fn(&mut AppView, &mut Context<AppView>)>;

const LAYOUT_CONTROL_RAIL: f32 = 62.;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct AuthoredSessionScope {
    session_id: Uuid,
    project_id: Uuid,
    revision: u64,
    history_position: usize,
    page_id: Uuid,
    size_id: Uuid,
    html_len: usize,
    css_len: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct CodeFingerprint {
    html_hash: u64,
    html_len: usize,
    css_hash: u64,
    css_len: usize,
}

impl CodeFingerprint {
    fn new(html: &str, css: &str) -> Self {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        html.hash(&mut h);
        let html_hash = h.finish();
        let mut c = std::collections::hash_map::DefaultHasher::new();
        css.hash(&mut c);
        let css_hash = c.finish();
        Self {
            html_hash,
            html_len: html.len(),
            css_hash,
            css_len: css.len(),
        }
    }
}

struct AuthoredLayoutCacheEntry {
    page_id: Uuid,
    size_id: Uuid,
    fingerprint: CodeFingerprint,
    last_scope: Option<AuthoredSessionScope>,
    resolved_styles: std::collections::HashMap<Uuid, (ElementStyle, ElementStyle)>,
    resolved_layouts: std::collections::HashMap<Uuid, (ElementLayout, ElementLayout)>,
    editable_text: std::collections::HashMap<(Uuid, bool), desegnos_core::AuthoredTextStatus>,
    hover_effects: std::collections::HashMap<Uuid, &'static str>,
    animation_specs: std::collections::HashMap<Uuid, (&'static str, f64, f64, bool)>,
}

#[derive(Default)]
struct AuthoredPropsCache {
    entries: Vec<AuthoredLayoutCacheEntry>,
    #[cfg(test)]
    style_misses: usize,
    #[cfg(test)]
    text_misses: usize,
    #[cfg(test)]
    hover_misses: usize,
    #[cfg(test)]
    anim_misses: usize,
}

impl AuthoredPropsCache {
    const MAX_ENTRIES: usize = 16;

    fn entry_for(
        &mut self,
        scope: Option<AuthoredSessionScope>,
        page_id: Uuid,
        size_id: Uuid,
        html: &str,
        css: &str,
    ) -> &mut AuthoredLayoutCacheEntry {
        if let Some(scope) = scope
            && let Some(pos) = self
                .entries
                .iter()
                .position(|entry| entry.last_scope == Some(scope))
        {
            if pos > 0 {
                let entry = self.entries.remove(pos);
                self.entries.insert(0, entry);
            }
            return &mut self.entries[0];
        }
        let fingerprint = CodeFingerprint::new(html, css);
        if let Some(pos) = self.entries.iter().position(|entry| {
            entry.page_id == page_id
                && entry.size_id == size_id
                && entry.fingerprint == fingerprint
        }) {
            if pos > 0 {
                let entry = self.entries.remove(pos);
                self.entries.insert(0, entry);
            }
            self.entries[0].last_scope = scope;
            return &mut self.entries[0];
        }
        self.entries
            .retain(|entry| !(entry.page_id == page_id && entry.size_id == size_id));
        if self.entries.len() >= Self::MAX_ENTRIES {
            self.entries.pop();
        }
        self.entries.insert(
            0,
            AuthoredLayoutCacheEntry {
                page_id,
                size_id,
                fingerprint,
                last_scope: scope,
                resolved_styles: std::collections::HashMap::new(),
                resolved_layouts: std::collections::HashMap::new(),
                editable_text: std::collections::HashMap::new(),
                hover_effects: std::collections::HashMap::new(),
                animation_specs: std::collections::HashMap::new(),
            },
        );
        &mut self.entries[0]
    }
}

thread_local! {
    static AUTHORED_PROPS_CACHE: std::cell::RefCell<AuthoredPropsCache> =
        std::cell::RefCell::new(AuthoredPropsCache::default());
}

#[cfg(test)]
fn cached_resolve_element_style(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
    base: &ElementStyle,
) -> ElementStyle {
    cached_resolve_element_style_for_width(scope, page_id, size_id, html, css, id, base, 1280.0)
}

fn cached_resolve_element_style_for_width(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
    base: &ElementStyle,
    width: f64,
) -> ElementStyle {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, html, css);
        if let Some((cached_base, resolved)) = entry.resolved_styles.get(&id)
            && cached_base == base
        {
            return resolved.clone();
        }
        let resolved =
            desegnos_core::resolve_element_style_from_code_for_width(html, css, id, base, width);
        entry
            .resolved_styles
            .insert(id, (base.clone(), resolved.clone()));
        #[cfg(test)]
        {
            cache.style_misses += 1;
        }
        resolved
    })
}

fn cached_resolve_element_layout_for_width(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
    style: &ElementStyle,
    base: &ElementLayout,
    width: f64,
) -> ElementLayout {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, html, css);
        if let Some((cached_base, resolved)) = entry.resolved_layouts.get(&id)
            && cached_base == base
        {
            return resolved.clone();
        }
        let resolved = desegnos_core::resolve_element_layout_from_code_for_width(
            html, css, id, style, base, width,
        );
        entry
            .resolved_layouts
            .insert(id, (base.clone(), resolved.clone()));
        resolved
    })
}

fn cached_authored_editable_text(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
    allow_empty: bool,
) -> desegnos_core::AuthoredTextStatus {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, html, css);
        if let Some(status) = entry.editable_text.get(&(id, allow_empty)) {
            return status.clone();
        }
        let status = desegnos_core::authored_editable_text(html, id, allow_empty);
        entry.editable_text.insert((id, allow_empty), status.clone());
        #[cfg(test)]
        {
            cache.text_misses += 1;
        }
        status
    })
}

fn cached_hover_effect(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
) -> &'static str {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, html, css);
        if let Some(&effect) = entry.hover_effects.get(&id) {
            return effect;
        }
        let effect = desegnos_core::read_hover_effect_for_element(html, css, id);
        entry.hover_effects.insert(id, effect);
        #[cfg(test)]
        {
            cache.hover_misses += 1;
        }
        effect
    })
}

fn cached_animation_spec(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
) -> (&'static str, f64, f64, bool) {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, html, css);
        if let Some(&spec) = entry.animation_specs.get(&id) {
            return spec;
        }
        let spec = desegnos_core::read_animation_spec(css, &id.to_string());
        entry.animation_specs.insert(id, spec);
        #[cfg(test)]
        {
            cache.anim_misses += 1;
        }
        spec
    })
}

pub(super) fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix("px").unwrap_or(text).trim();
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn bounded(text: &str, min: f64, max: f64) -> Option<f64> {
    number(text).filter(|value| (min..=max).contains(value))
}

fn valid_link(value: &str) -> bool {
    let value = value.trim();
    value.is_empty() || desegnos_core::valid_link_url(value)
}

fn valid_embed_address(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && ((value.starts_with('/') && !value.starts_with("//")) || limits::valid_http_url(value))
}

fn normalize_angle(value: f64) -> f64 {
    let wrapped = ((value % 360.) + 360.) % 360.;
    let wrapped = if wrapped > 180. {
        wrapped - 360.
    } else {
        wrapped
    };
    (wrapped * 100.).round() / 100.
}

pub(super) fn kind_label(element: &Element) -> String {
    match &element.kind {
        ElementKind::Box => "Rectangle".into(),
        ElementKind::Input { input_type } => format!("{} input", input_type.html_keyword()),
        kind => kind.label().to_owned(),
    }
}

pub(super) fn is_text_kind(kind: &ElementKind) -> bool {
    matches!(
        kind,
        ElementKind::Text
            | ElementKind::Button
            | ElementKind::Link
            | ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio
    )
}

fn layout_padding(layout: &ElementLayout) -> f64 {
    match layout {
        ElementLayout::Free => 0.,
        ElementLayout::Stack { padding, .. } | ElementLayout::Grid { padding, .. } => *padding,
    }
}

fn element_padding(element: &Element) -> ElementPadding {
    let fallback = layout_padding(&element.layout);
    element.style.padding.unwrap_or(ElementPadding {
        top: fallback,
        right: fallback,
        bottom: fallback,
        left: fallback,
    })
}

fn uniform_padding(padding: &ElementPadding) -> Option<f64> {
    (padding.top == padding.right
        && padding.right == padding.bottom
        && padding.bottom == padding.left)
        .then_some(padding.top)
}

fn with_padding_side(padding: ElementPadding, side: usize, value: f64) -> ElementPadding {
    let mut next = padding;
    match side {
        0 => next.top = value,
        1 => next.right = value,
        2 => next.bottom = value,
        _ => next.left = value,
    }
    next
}

fn with_layout_padding(layout: &ElementLayout, value: f64) -> ElementLayout {
    match layout {
        ElementLayout::Free => ElementLayout::Free,
        ElementLayout::Stack {
            direction,
            gap,
            align,
            justify,
            wrap,
            ..
        } => ElementLayout::Stack {
            direction: *direction,
            gap: *gap,
            padding: value,
            align: *align,
            justify: *justify,
            wrap: *wrap,
        },
        ElementLayout::Grid { columns, gap, .. } => ElementLayout::Grid {
            columns: *columns,
            gap: *gap,
            padding: value,
        },
    }
}

/// The inspector's reference point on the layer's untransformed layout box.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct PositionAnchor {
    row: usize,
    column: usize,
}

impl PositionAnchor {
    const LABELS: [[&str; 3]; 3] = [
        ["Top left", "Top center", "Top right"],
        ["Center left", "Center", "Center right"],
        ["Bottom left", "Bottom center", "Bottom right"],
    ];

    fn offset(self) -> [f64; 2] {
        [self.column as f64 / 2., self.row as f64 / 2.]
    }

    fn point(self, rect: Rect) -> [f64; 2] {
        let [u, v] = self.offset();
        [rect.x + rect.width * u, rect.y + rect.height * v]
    }

    fn with_coordinate(self, mut rect: Rect, size: Rect, axis: usize, value: f64) -> Rect {
        let [u, v] = self.offset();
        if axis == 0 {
            rect.x = value - size.width * u;
        } else {
            rect.y = value - size.height * v;
        }
        rect
    }

    fn moved(self, row: isize, column: isize) -> Self {
        Self {
            row: self.row.saturating_add_signed(row).min(2),
            column: self.column.saturating_add_signed(column).min(2),
        }
    }
}

fn relative_anchor_rect(live: Rect, origin: Option<(f64, f64)>, fallback: Rect) -> Rect {
    match origin {
        Some((ox, oy)) => Rect {
            x: live.x - ox,
            y: live.y - oy,
            width: live.width,
            height: live.height,
        },
        None => Rect {
            width: live.width,
            height: live.height,
            ..fallback
        },
    }
}

fn inspector_anchor_rect(app: &AppView, hit: &Hit) -> Rect {
    let live = app.effective_hit_rect(hit);
    let origin = hit
        .parent
        .and_then(|pid| app.hit_for_target((hit.page, pid, hit.size)))
        .map(|parent| {
            let pr = app.effective_hit_rect(parent);
            (pr.x, pr.y)
        })
        .or_else(|| {
            app.canvas_project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .map(|s| (s.x, s.y))
        });
    relative_anchor_rect(live, origin, hit.element.rect)
}

fn coordinate_origin_label_for(parents: &[Option<(Uuid, Option<String>)>]) -> String {
    let mut any_child = false;
    let mut any_root = false;
    let mut shared_parent: Option<Option<(Uuid, Option<String>)>> = None;
    for parent in parents {
        match parent {
            Some((pid, name)) => {
                any_child = true;
                match &shared_parent {
                    None => shared_parent = Some(Some((*pid, name.clone()))),
                    Some(Some((prev_id, _))) if prev_id == pid => {}
                    _ => shared_parent = Some(None),
                }
            }
            None => any_root = true,
        }
    }
    match (any_child, any_root, shared_parent) {
        (true, false, Some(Some((_, Some(name))))) if !name.trim().is_empty() => {
            format!("Coordinates relative to parent ({name})")
        }
        (true, false, Some(Some(_))) => "Coordinates relative to parent layer".into(),
        (true, false, _) => "Coordinates relative to each parent layer".into(),
        (true, true, _) => "Coordinates relative to parent layer or layout".into(),
        (false, _, _) => "Coordinates relative to layout".into(),
    }
}

fn coordinate_origin_label(app: &AppView, hits: &[Hit]) -> String {
    let parents: Vec<_> = hits
        .iter()
        .map(|hit| {
            hit.parent.map(|pid| {
                let name = app
                    .hit_for_target((hit.page, pid, hit.size))
                    .map(|parent| parent.element.label());
                (pid, name)
            })
        })
        .collect();
    coordinate_origin_label_for(&parents)
}

fn shift_rect_to_anchor_coordinate(
    model_rect: Rect,
    measured: Rect,
    anchor: PositionAnchor,
    axis: usize,
    value: f64,
) -> Rect {
    let target = anchor.with_coordinate(measured, measured, axis, value);
    Rect {
        x: model_rect.x + (target.x - measured.x),
        y: model_rect.y + (target.y - measured.y),
        ..model_rect
    }
}

fn resized_at_anchor(
    before: Rect,
    measured: Rect,
    sizing: &ElementSizing,
    width: bool,
    value: f64,
    locked: bool,
    anchor: PositionAnchor,
) -> (Rect, ElementSizing) {
    let mut rect = before;
    let mut sizing = sizing.clone();
    let max_side = f64::from(limits::MAX_VIEWPORT_SIDE);
    let has_ratio = locked && measured.width > 0. && measured.height > 0.;
    let [u, v] = anchor.offset();
    // A typed number sets an explicit dimension. Keep any automatic sizing
    // on the untouched axis unless the user has coupled both with the lock.
    if width {
        rect.width = value;
        if has_ratio {
            rect.height = (value * (measured.height / measured.width)).round().clamp(1., max_side);
        }
    } else {
        rect.height = value;
        if has_ratio {
            rect.width = (value * (measured.width / measured.height)).round().clamp(1., max_side);
        }
    }
    let (new_w, new_h) = sizing.constrain(rect.width, rect.height);
    if width || has_ratio {
        sizing.width = SizingMode::Fixed;
        rect.x += (measured.width - new_w) * u;
    }
    if !width || has_ratio {
        sizing.height = SizingMode::Fixed;
        rect.y += (measured.height - new_h) * v;
    }
    (rect, sizing)
}

fn shared<T: PartialEq + Clone>(hits: &[Hit], value: impl Fn(&Element) -> T) -> Option<T> {
    let first = value(&hits.first()?.element);
    hits.iter()
        .all(|hit| value(&hit.element) == first)
        .then_some(first)
}

fn patch_commands(patches: BTreeMap<Uuid, Vec<ElementPatch>>) -> Vec<Command> {
    let mut pages = patches
        .into_iter()
        .filter(|(_, patches)| !patches.is_empty())
        .collect::<Vec<_>>();
    match pages.len() {
        0 => vec![],
        1 => {
            let (page_id, patches) = pages.pop().expect("one page");
            vec![Command::UpdateElements { page_id, patches }]
        }
        _ => vec![Command::TransformCanvas {
            elements: pages,
            reference: vec![],
        }],
    }
}

fn padding_commit(
    targets: &[Hit],
    change: impl Fn(ElementPadding, f64) -> ElementPadding + 'static,
) -> impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static {
    let targets = targets.to_vec();
    move |s, text, cx| {
        let Some(value) = bounded(text, 0., f64::MAX) else {
            return;
        };
        s.patch_padding(&targets, cx, |padding| change(padding, value));
    }
}

fn style_number_commit(
    targets: Vec<Hit>,
    apply: impl Fn(&mut ElementStyle, f64) + 'static,
) -> impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static {
    move |s, text, cx| {
        let Some(value) = bounded(text, 0., f64::MAX) else {
            return;
        };
        s.patch_style(&targets, cx, |style| apply(style, value));
    }
}

fn partial_style_patch(
    live_style: Option<&ElementStyle>,
    display_style: &ElementStyle,
    id: Uuid,
    change: impl Fn(&mut ElementStyle),
) -> ElementPatch {
    let mut style = live_style.unwrap_or(display_style).clone();
    change(&mut style);
    ElementPatch {
        id,
        style: Some(style),
        ..Default::default()
    }
}

fn instance_image_override_command(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    element_id: Uuid,
    data_uri: String,
    slot_id: Option<Uuid>,
) -> Option<Command> {
    let (_, element) = project.element(element_id)?;
    element.link?;
    Some(Command::SetComponentOverrides {
        page_id,
        size_id,
        element_id,
        overrides: element.meta.component_overrides.clone(),
        picture_data_uri: Some(data_uri),
        slot_id,
    })
}

impl AppView {
    fn authored_scope(
        &self,
        page_id: Uuid,
        size_id: Uuid,
        html: &str,
        css: &str,
    ) -> AuthoredSessionScope {
        AuthoredSessionScope {
            session_id: self.session.history().session_id,
            project_id: self.session.project().id,
            revision: self.session.project().revision,
            history_position: self.session.history().position,
            page_id,
            size_id,
            html_len: html.len(),
            css_len: css.len(),
        }
    }

    fn execute_patches(
        &mut self,
        patches: BTreeMap<Uuid, Vec<ElementPatch>>,
        cx: &mut Context<Self>,
    ) {
        for command in patch_commands(patches) {
            self.execute(command, cx);
        }
    }

    fn target_patches(
        &self,
        targets: &[Hit],
        patch: impl Fn(&Hit) -> ElementPatch,
    ) -> BTreeMap<Uuid, Vec<ElementPatch>> {
        let mut groups: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in targets {
            let mut patch = patch(hit);
            patch.size_id = Some(hit.size);
            groups.entry(hit.page).or_default().push(patch);
        }
        groups
    }

    pub(super) fn patch_targets(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        patch: impl Fn(&Hit) -> ElementPatch,
    ) {
        self.execute_patches(self.target_patches(targets, patch), cx);
    }

    fn preview_targets_patch(
        &self,
        targets: &[Hit],
        patch: impl Fn(&Hit) -> ElementPatch,
    ) -> Option<(Project, Option<Uuid>)> {
        let mut project = self.session.project().clone();
        for (page_id, patches) in self.target_patches(targets, patch) {
            project = project
                .apply(
                    project.revision,
                    Command::UpdateElements { page_id, patches },
                )
                .ok()?;
        }
        Some((project, None))
    }

    pub(super) fn style_patches(
        &self,
        targets: &[Hit],
        change: impl Fn(&mut ElementStyle),
    ) -> BTreeMap<Uuid, Vec<ElementPatch>> {
        self.target_patches(targets, move |hit| {
            let live_style = self
                .hit_for_target((hit.page, hit.element.id, hit.size))
                .map(|live| &live.element.style);
            partial_style_patch(live_style, &hit.element.style, hit.element.id, &change)
        })
    }

    fn patch_style(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementStyle),
    ) {
        let mut missing_css: BTreeMap<(Uuid, Uuid), Vec<(Uuid, BTreeMap<String, Option<String>>)>> =
            BTreeMap::new();
        let mut any_persisted_change = false;
        let mut any_non_authored = false;
        for hit in targets {
            let authored = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .and_then(|s| s.code.as_ref())
                .is_some_and(|c| !c.html.trim().is_empty());
            if !authored {
                any_non_authored = true;
                continue;
            }
            let Some(persisted) = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .and_then(|s| super::project_panels::find_element(&s.elements, hit.element.id))
            else {
                any_non_authored = true;
                continue;
            };
            let mut overlaid_after = (*hit.element).clone();
            change(&mut overlaid_after.style);
            let overlaid_before_css = desegnos_core::sidebar_style(&hit.element);
            let overlaid_after_css = desegnos_core::sidebar_style(&overlaid_after);
            let intended: BTreeMap<String, Option<String>> = overlaid_before_css
                .keys()
                .chain(overlaid_after_css.keys())
                .filter(|k| overlaid_before_css.get(*k) != overlaid_after_css.get(*k))
                .map(|k| (k.clone(), overlaid_after_css.get(k).cloned()))
                .collect();
            let mut persisted_after = persisted.clone();
            change(&mut persisted_after.style);
            if persisted.style != persisted_after.style {
                any_persisted_change = true;
            }
            if intended.is_empty() {
                continue;
            }
            let persisted_before_css = desegnos_core::sidebar_style(persisted);
            let persisted_after_css = desegnos_core::sidebar_style(&persisted_after);
            let has_gap = intended
                .keys()
                .any(|prop| persisted_before_css.get(prop) == persisted_after_css.get(prop));
            if has_gap {
                missing_css
                    .entry((hit.page, hit.size))
                    .or_default()
                    .push((hit.element.id, intended));
            }
        }
        if any_non_authored || any_persisted_change || missing_css.is_empty() {
            let groups = self.style_patches(targets, &change);
            self.execute_patches(groups, cx);
        }
        for ((page_id, size_id), items) in missing_css {
            let mut code = self.code_for_layout(page_id, size_id);
            let before = code.css.clone();
            for (id, changes) in items {
                desegnos_core::patch_inspector_code(&mut code, id, changes);
            }
            if code.css != before {
                self.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
            }
        }
    }

    fn clear_authored_css_property(
        &mut self,
        targets: &[Hit],
        css_property: &str,
        value: &str,
        cx: &mut Context<Self>,
    ) {
        self.patch_authored_css_property_per_target(targets, css_property, |_, _| value.to_owned(), cx);
    }

    fn patch_authored_css_property_per_target(
        &mut self,
        targets: &[Hit],
        css_property: &str,
        mut value_for: impl FnMut(&Self, &Hit) -> String,
        cx: &mut Context<Self>,
    ) {
        let mut by_layout: BTreeMap<(Uuid, Uuid), Vec<(Uuid, String)>> = BTreeMap::new();
        for hit in targets {
            let authored = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .and_then(|s| s.code.as_ref())
                .is_some_and(|c| !c.html.trim().is_empty());
            if authored {
                let val = value_for(self, hit);
                by_layout
                    .entry((hit.page, hit.size))
                    .or_default()
                    .push((hit.element.id, val));
            }
        }
        for ((page_id, size_id), items) in by_layout {
            let mut code = self.code_for_layout(page_id, size_id);
            let before = code.css.clone();
            for (id, value) in items {
                let mut patch = BTreeMap::new();
                patch.insert(css_property.to_owned(), Some(value));
                desegnos_core::patch_inspector_code(&mut code, id, patch);
            }
            if code.css != before {
                self.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
            }
        }
    }

    fn effective_css_property_for_hit(&self, hit: &Hit, property: &str) -> Option<String> {
        if let Some(computed) = self.cef_canvas.inspected_style((hit.page, hit.size), hit.element.id)
            && let Some(val) = computed.get(property)
            && !val.trim().is_empty()
        {
            return Some(val.clone());
        }
        let page = self.session.project().page(hit.page).ok()?;
        let size = page.size(hit.size)?;
        let code = size.code.as_ref()?;
        desegnos_core::resolve_element_css_property_for_width(
            &code.html,
            &code.css,
            hit.element.id,
            property,
            f64::from(size.width),
        )
    }

    fn border_radius_percent_for_hit(&self, hit: &Hit) -> Option<f64> {
        if hit.element.style.corner_radii.is_some()
            || matches!(hit.element.kind, ElementKind::Ellipse)
        {
            return None;
        }
        let raw = self.effective_css_property_for_hit(hit, "border-radius")?;
        let first = raw.split('/').next().unwrap_or(&raw).split_whitespace().next()?;
        let pct = first.strip_suffix('%')?;
        pct.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
    }

    fn patch_text_style(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementTextStyle),
    ) {
        self.patch_style(targets, cx, move |style| change(&mut style.text_style));
    }

    fn end_alignment_preview(&mut self, cx: &mut Context<Self>) {
        if self.property_fields.alignment_hover.take().is_some_and(|hover| hover.visible) {
            self.refresh();
            cx.notify();
        }
    }

    fn queue_alignment_preview(
        &mut self,
        targets: Vec<(Uuid, Uuid, Uuid)>,
        align: TextAlign,
        vertical: desegnos_core::VerticalAlign,
        cx: &mut Context<Self>,
    ) {
        self.end_alignment_preview(cx);
        let scope = self.workspace["history"]["sessionId"].clone();
        let alternative = self.workspace["activeAlternative"].clone();
        let revision = self.session.project().revision;
        let task = cx.spawn(async move |view, cx| {
            // A quick sweep across the nine cells should perform no model work.
            Timer::after(Duration::from_millis(85)).await;
            let _ = view.update(cx, |s, cx| {
                if s.home || s.properties_busy()
                    || s.workspace["history"]["sessionId"] != scope
                    || s.workspace["activeAlternative"] != alternative
                    || s.session.project().revision != revision
                {
                    return;
                }
                let source = s.session.project();
                if let Ok(Some(preview)) = source.preview_text_alignment(&targets, align, vertical) {
                    let page = targets.first().map(|(page, _, _)| *page)
                        .filter(|page| page_local_preview(source, &preview, *page, false));
                    s.show_preview(preview, page);
                    if let Some(hover) = &mut s.property_fields.alignment_hover {
                        hover.visible = true;
                    }
                    cx.notify();
                }
            });
        });
        self.property_fields.alignment_hover = Some(super::property_fields::AlignmentHover {
            align, vertical, visible: false, _task: task,
        });
    }

    fn patch_manual_typography(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementTextStyle),
    ) {
        self.patch_style(targets, cx, move |style| {
            change(&mut style.text_style);
            style.references.text = None;
        });
    }

    pub(super) fn set_style_reference(
        &mut self,
        targets: &[Hit],
        reference: &'static str,
        id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.patch_style(targets, cx, move |style| match reference {
            "fill" => style.references.fill = id,
            "stroke" => style.references.stroke = id,
            "textColour" => style.references.text_colour = id,
            _ => style.references.text = id,
        });
    }

    pub(super) fn commit_property(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        path: &str,
        _original: &Value,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self.hit_for_target(target).cloned() else {
            return;
        };
        match path {
            "/text" => {
                if hit.element.text == text {
                    return;
                }
                if self.linked_instance_overrides(&hit).is_some() {
                    let value = text.to_owned();
                    self.update_instance_overrides(&hit, |ov| ov.text = Some(value), cx);
                    return;
                }
                self.patch_targets(std::slice::from_ref(&hit), cx, |hit| ElementPatch {
                    id: hit.element.id,
                    text: Some(text.to_owned()),
                    ..Default::default()
                });
            }
            "/url" => {
                let next = (!text.trim().is_empty()).then(|| text.trim().to_owned());
                if hit.element.url == next {
                    return;
                }
                self.patch_targets(std::slice::from_ref(&hit), cx, |hit| ElementPatch {
                    id: hit.element.id,
                    url: Some(next.clone()),
                    ..Default::default()
                });
            }
            _ => {}
        }
    }

    pub(super) fn flush_properties(&mut self, cx: &mut Context<Self>) {
        self.commit_text_draft(cx);
        self.commit_inline_text(cx);
        let pending = self
            .property_fields
            .inputs
            .values_mut()
            .filter_map(|field| {
                field.wheel_commit = None;
                let text = field.state.read(cx).value().to_string();
                (text != field.initial).then(|| (text, field.commit.clone()))
            })
            .collect::<Vec<_>>();
        for (text, commit) in pending {
            commit(self, &text, cx);
        }
    }

    pub(super) fn render_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let signature = self
            .selection()
            .iter()
            .map(|hit| format!("{}{}", hit.element.id, hit.size))
            .collect::<String>();
        if self.cache.get("property-signature") != Some(&json!(signature)) {
            self.cache.retain(|key, _| !key.starts_with("property:"));
            self.cache
                .insert("property-signature".into(), json!(signature));
            self.fields.reset_prefix("property");
            self.property_fields.clear();
        }
        let mut body = div()
            .id("properties-scroll")
            .track_scroll(&self.properties_scroll)
            .h(px(self.dock_layout.properties_height as f32))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p(px(crate::theme::SPACE_5))
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        if self.reference.is_some() {
            return self.reference_properties(body, window, cx);
        }
        if self.pointer.is_some() {
            return self.pointer_properties(body, window, cx);
        }
        if self.boundary.is_some() && self.selection().is_empty() {
            let mut body = self.boundary_properties(body, window, cx);
            if let Some((page_id, _)) = self.boundary
                && self
                    .session
                    .project()
                    .page(page_id)
                    .is_ok_and(|page| page.output == desegnos_core::OutputType::Webpage)
            {
                body = body.child(self.page_seo_section(page_id, window, cx));
            }
            return body;
        }
        let hits = self.selection();
        if hits.is_empty() {
            let project = self.session.project();
            let name = project.name.clone();
            let untitled = self.workspace["untitled"] == true;
            body = body.child(self.field_labeled_text(
                property_fields::LabeledText {
                    key: "property-project-name",
                    label: "Project",
                    value: Some(&name),
                    placeholder: "Project",
                },
                move |s, text, cx| {
                    let name = text.trim().to_owned();
                    if name.is_empty() || name == s.session.project().name {
                        return;
                    }
                    s.execute(Command::RenameProject { name }, cx);
                },
                window,
                cx,
            ));
            if untitled {
                body = body.child(
                    div().w_full().flex().child(
                        crate::ui::dock_action("property-save-project", "Save project…", cx)
                            .on_click(cx.listener(|s, _, _, cx| s.save(cx))),
                    ),
                );
            }
            const BRIEF_SECTION: &str = "props-project-brief";
            let brief_content = if self.property_section_open_default(BRIEF_SECTION, false) {
                let brief_body = self.project_panel(
                    div()
                        .id("props-project-brief-body")
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::PROPS_ROW)),
                    window,
                    cx,
                );
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW))
                    .child(self.brief_dock_tabs(cx))
                    .child(brief_body)
            } else {
                div()
            };
            let brief_section = self.property_section_default(
                BRIEF_SECTION,
                "Brief",
                false,
                brief_content,
                cx,
            );
            return body
                .child(self.project_styles_section(window, cx))
                .child(brief_section);
        }
        if hits.iter().any(|hit| self.request_locks_layer(hit.element.id)) {
            return body.child(div().text_sm().child("AI is editing this layer. You can still edit other layers."));
        }
        self.element_properties(body, hits, window, cx)
    }

    fn element_properties(
        &mut self,
        mut body: Stateful<Div>,
        hits: Vec<Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut seen = BTreeSet::new();
        let hits: Vec<Hit> = hits
            .into_iter()
            .filter(|hit| seen.insert((hit.page, hit.element.id)))
            .map(|mut hit| {
                if let Some((size_width, code)) = self
                    .session
                    .project()
                    .page(hit.page)
                    .ok()
                    .and_then(|page| page.size(hit.size))
                    .and_then(|size| Some((f64::from(size.width), size.code.as_ref()?)))
                {
                    let mut el = (*hit.element).clone();
                    let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
                    el.style = cached_resolve_element_style_for_width(
                        Some(scope),
                        hit.page,
                        hit.size,
                        &code.html,
                        &code.css,
                        el.id,
                        &el.style,
                        size_width,
                    );
                    el.layout = cached_resolve_element_layout_for_width(
                        Some(scope),
                        hit.page,
                        hit.size,
                        &code.html,
                        &code.css,
                        el.id,
                        &el.style,
                        &el.layout,
                        size_width,
                    );
                    if let Some(computed) = self.cef_canvas.inspected_style((hit.page, hit.size), el.id) {
                        el.style = desegnos_core::apply_computed_css_style(computed, &el.style);
                        el.layout =
                            desegnos_core::apply_computed_css_layout(computed, &el.style, &el.layout);
                    }
                    hit.element = ElementHandle::owned(el);
                }
                hit
            })
            .collect();
        let single = (hits.len() == 1).then(|| hits[0].clone());
        let multi = hits.len() > 1;
        let same_kind = shared(&hits, |e| e.kind.clone());
        let kind = same_kind
            .clone()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let editable_text_values: Option<Vec<String>> = (!hits.is_empty())
            .then(|| {
                hits.iter()
                    .map(|hit| self.editable_text_value(hit))
                    .collect::<Option<Vec<String>>>()
            })
            .flatten();
        let editable_text = editable_text_values.is_some();
        let text_kind = editable_text;
        let visual = hits
            .iter()
            .all(|hit| hit.element.kind != ElementKind::Group);
        let mut title = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_3));
        title = title.child(
            div()
                .min_w(px(0.))
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_BOLD)
                .child(match &single {
                    Some(hit) => hit.element.label(),
                    None => format!("{} layers", hits.len()),
                }),
        );
        if let Some(hit) = &single {
            title = title.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(kind_label(&hit.element)),
            );
        }
        body = body.child(title);

        if let Some(hit) = &single {
            let target = hit.clone();
            let label = hit.element.label();
            let name = self.field_text(
                "property-name",
                Some(&label),
                "Name",
                move |s, text, cx| {
                    let name = text.trim();
                    if name == target.element.label() {
                        return;
                    }
                    let value = (!name.is_empty()).then(|| name.to_owned());
                    s.patch_targets(std::slice::from_ref(&target), cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            name: Some(value.clone()),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            );
            if self.focus_name
                && let Some(field) = self.property_fields.inputs.get("property-name")
            {
                window.focus(&field.state.read(cx).focus_handle(cx));
                self.focus_name = false;
            }
            body = body.child(name);
        }

        if let Some(text_values) = editable_text_values {
            let targets = hits.clone();
            let text = text_values
                .first()
                .filter(|first| text_values.iter().all(|item| item == *first))
                .cloned();
            body = body.child(self.field_long_text_preview(
                LabeledText {
                    key: "property-text",
                    label: "",
                    value: text.as_deref(),
                    placeholder: "Text",
                },
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let value = text.to_owned();
                        s.patch_targets(&targets, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            text: Some(value.clone()),
                            ..Default::default()
                        });
                    }
                },
                {
                    let targets = targets.clone();
                    move |s: &AppView, text: &str| {
                        let value = text.to_owned();
                        let mut project = s.session.project().clone();
                        let mut groups: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
                        for hit in &targets {
                            groups.entry(hit.page).or_default().push(ElementPatch {
                                id: hit.element.id,
                                text: Some(value.clone()),
                                ..Default::default()
                            });
                        }
                        for (page_id, patches) in groups {
                            project = project
                                .apply(
                                    project.revision,
                                    Command::UpdateElements { page_id, patches },
                                )
                                .ok()?;
                        }
                        Some((project, None))
                    }
                },
                window,
                cx,
            ));
        }

        if text_kind {
            let section = self.text_section(&hits, same_kind.as_ref(), window, cx);
            body = body.child(self.property_section("props-text", "Text", section, cx));
        }

        let layout = self.layout_section(&hits, single.as_ref(), window, cx);
        body = body.child(self.property_section("props-layout", "Layout", layout, cx));

        if visual {
            let section = self.appearance_section(&hits, multi, same_kind.as_ref(), window, cx);
            body = body.child(self.property_section("props-appearance", "Appearance", section, cx));
        }

        let media_kind = matches!(
            kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        );
        let image_kind = kind == ElementKind::Image;
        if (image_kind && single.is_some()) || media_kind {
            let section = self.content_section(&hits, single.as_ref(), &kind, window, cx);
            body = body.child(self.property_section("props-content", "Content", section, cx));
        }

        if matches!(kind, ElementKind::Code { .. })
            && let Some(hit) = &single
        {
            let section = self.code_section(hit, window, cx);
            body = body.child(self.property_section("props-code", "Code", section, cx));
        }

        if let (Some(hit), Some(linked)) = (&single, self.linked_definition(&hits[0])) {
            let target = hit.clone();
            body = body.child(self.field_text(
                "property-linked-name",
                Some(&linked.name),
                "Linked element name",
                move |s, text, cx| {
                    let name = text.trim();
                    if name.is_empty() {
                        return;
                    }
                    s.patch_targets(std::slice::from_ref(&target), cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            linked_name: Some(Some(name.to_owned())),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            ));
            if let Some(overrides) = self.linked_instance_overrides(hit) {
                body = body.child(self.component_overrides_section(hit, &overrides, window, cx));
            }
        }

        if let Some(actions) = self.link_actions(&hits, single.as_ref(), cx) {
            body = body.child(actions);
        }

        if let Some(hit) = &single {
            let source = desegnos_core::PointerSource::Element {
                page_id: hit.page,
                element_id: hit.element.id,
                size_id: None,
            };
            let note = self.behaviour_note(&source, cx);
            let behaviour = self.behaviour_section(&hits, single.as_ref(), note, window, cx);
            body = body.child(self.property_section("props-behaviour", "Behaviour", behaviour, cx));
        } else if visual {
            let behaviour = self.behaviour_section(&hits, None, None, window, cx);
            body = body.child(self.property_section("props-behaviour", "Behaviour", behaviour, cx));
        }

        if let Some(hit) = &single {
            let section = if self.property_section_open_default("props-semantics", false) {
                self.semantics_section(hit, window, cx)
            } else {
                div()
            };
            body = body.child(self.property_section_default(
                "props-semantics",
                "HTML / Accessibility",
                false,
                section,
                cx,
            ));
            body = body.child(self.export_selection_section(&hit.element, window, cx));
        }

        if multi {
            let mut labels: Vec<String> = vec![];
            for label in hits.iter().map(|hit| kind_label(&hit.element)) {
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
            body = body.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(labels.join(", ")),
            );
        }
        body
    }

    pub(super) fn editable_text_value(&self, hit: &Hit) -> Option<String> {
        if matches!(
            hit.element.kind,
            ElementKind::Image
                | ElementKind::Line
                | ElementKind::Video
                | ElementKind::Audio
                | ElementKind::Embed
                | ElementKind::Code { .. }
        ) {
            return None;
        }
        let allow_empty = is_text_kind(&hit.element.kind);
        if let Some(code) = self
            .session
            .project()
            .page(hit.page)
            .ok()
            .and_then(|page| page.size(hit.size))
            .and_then(|size| size.code.as_ref())
            .filter(|code| !code.html.trim().is_empty())
        {
            let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
            match cached_authored_editable_text(
                Some(scope),
                hit.page,
                hit.size,
                &code.html,
                &code.css,
                hit.element.id,
                allow_empty,
            ) {
                desegnos_core::AuthoredTextStatus::Editable(text) => return Some(text),
                desegnos_core::AuthoredTextStatus::Uneditable => return None,
                desegnos_core::AuthoredTextStatus::NoHook => {}
            }
        }
        if allow_empty || !hit.element.text.trim().is_empty() {
            Some(hit.element.text.clone())
        } else {
            None
        }
    }

    fn text_section(
        &mut self,
        hits: &[Hit],
        kind: Option<&ElementKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let text_style = shared(hits, |e| e.style.text_style.clone());
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let text_style_picker = self.style_picker(
            "property-text-style",
            "Text style",
            true,
            "text",
            shared(hits, |e| e.style.references.text).flatten(),
            &targets,
            window,
            cx,
        );
        body = body.child(crate::ui::property_row(
            "Style",
            None,
            text_style_picker,
            px(124.),
            cx,
        ));
        let family = text_style.as_ref().map(|style| style.font_family.clone());
        let font_control = self.font_field(
            "property-font",
            family.as_deref(),
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, cx| {
                    let Some(family) = value else { return };
                    s.patch_manual_typography(&targets, cx, move |style| {
                        style.font_family = family.clone();
                    });
                }
            },
            {
                let targets = targets.clone();
                move |s: &AppView, family: &str| {
                    let family = family.to_owned();
                    let mut project = s.session.project().clone();
                    let groups = s.style_patches(&targets, move |style| {
                        style.references.text = None;
                        style.text_style.font_family = family.clone();
                    });
                    for (page_id, patches) in groups {
                        project = project
                            .apply(
                                project.revision,
                                Command::UpdateElements { page_id, patches },
                            )
                            .ok()?;
                    }
                    Some((project, None))
                }
            },
            window,
            cx,
        );
        body = body.child(crate::ui::property_row(
            "Font",
            None,
            font_control,
            px(124.),
            cx,
        ));
        if let Some(family) = &family
            && let Some(notice) = self.font_notice(family, cx)
        {
            body = body.child(notice);
        }
        body = body.child(self.field_number(
            "property-text-size",
            NumberFieldPrefix::Label("Size", None),
            Some("px"),
            text_style.as_ref().map(|style| style.size),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(size) =
                        bounded(text, limits::TEXT_SIZE_RANGE.0, limits::TEXT_SIZE_RANGE.1)
                    else {
                        return;
                    };
                    s.patch_manual_typography(&targets, cx, move |style| style.size = size);
                }
            },
            FieldRule::number(Some(limits::TEXT_SIZE_RANGE.0), Some(limits::TEXT_SIZE_RANGE.1)),
            window,
            cx,
        ));
        self.set_scrub_preview("property-text-size", {
            let targets = targets.clone();
            move |s, value| {
                let size = value.clamp(limits::TEXT_SIZE_RANGE.0, limits::TEXT_SIZE_RANGE.1);
                s.preview_style_patch(&targets, move |style| {
                    style.references.text = None;
                    style.text_style.size = size;
                })
                .map(|project| (project, None))
            }
        });
        body = body.child(self.field_number(
            "property-text-weight",
            NumberFieldPrefix::Label("Weight", None),
            None,
            text_style.as_ref().map(|style| f64::from(style.weight)),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(weight) = bounded(text, 1., f64::from(limits::MAX_FONT_WEIGHT)) else {
                        return;
                    };
                    let weight = weight.round() as u16;
                    s.patch_manual_typography(&targets, cx, move |style| style.weight = weight);
                }
            },
            FieldRule::number(Some(1.), Some(f64::from(limits::MAX_FONT_WEIGHT))),
            window,
            cx,
        ));
        self.set_scrub_preview("property-text-weight", {
            let targets = targets.clone();
            move |s, value| {
                let weight = value
                    .clamp(1., f64::from(limits::MAX_FONT_WEIGHT))
                    .round() as u16;
                s.preview_style_patch(&targets, move |style| {
                    style.references.text = None;
                    style.text_style.weight = weight;
                })
                .map(|project| (project, None))
            }
        });
        body = body.child(self.field_number(
            "property-text-line-height",
            NumberFieldPrefix::Label("Line height", None),
            None,
            text_style.as_ref().map(|style| style.line_height),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(height) = bounded(text, 0., limits::LINE_HEIGHT_MAX) else {
                        return;
                    };
                    s.patch_manual_typography(&targets, cx, move |style| style.line_height = height);
                }
            },
            FieldRule::number(Some(0.), Some(limits::LINE_HEIGHT_MAX)),
            window,
            cx,
        ));
        self.set_scrub_preview("property-text-line-height", {
            let targets = targets.clone();
            move |s, value| {
                let height = value.clamp(0., limits::LINE_HEIGHT_MAX);
                s.preview_style_patch(&targets, move |style| {
                    style.references.text = None;
                    style.text_style.line_height = height;
                })
                .map(|project| (project, None))
            }
        });
        body = body.child(self.field_number(
            "property-text-letter-spacing",
            NumberFieldPrefix::Label("Letter spacing", None),
            Some("px"),
            text_style.as_ref().map(|style| style.letter_spacing),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(spacing) = bounded(
                        text,
                        -limits::MAX_LETTER_SPACING,
                        limits::MAX_LETTER_SPACING,
                    ) else {
                        return;
                    };
                    s.patch_manual_typography(&targets, cx, move |style| style.letter_spacing = spacing);
                }
            },
            FieldRule::number(
                Some(-limits::MAX_LETTER_SPACING),
                Some(limits::MAX_LETTER_SPACING),
            ),
            window,
            cx,
        ));
        self.set_scrub_preview("property-text-letter-spacing", {
            let targets = targets.clone();
            move |s, value| {
                let spacing = value.clamp(-limits::MAX_LETTER_SPACING, limits::MAX_LETTER_SPACING);
                s.preview_style_patch(&targets, move |style| {
                    style.references.text = None;
                    style.text_style.letter_spacing = spacing;
                })
                .map(|project| (project, None))
            }
        });
        let text_colour = shared(hits, |e| e.style.text_style.color.clone());
        let colour = self.colour_field_preview(
            "property-text-colour",
            "Text colour",
            text_colour.as_deref(),
            text_colour.is_none(),
            "#1a1a1a",
            true,
            "text",
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, pinned_id: Option<Uuid>, cx| {
                    let colour = value.unwrap_or_else(|| "#1a1a1a".into());
                    s.remember_picked("text", Some(&colour));
                    s.patch_style(&targets, cx, move |style| {
                        style.text_style.color = colour.clone();
                        style.references.text_colour = pinned_id;
                    });
                }
            },
            {
                let targets = targets.clone();
                move |s: &AppView, value: Option<String>| {
                    let colour = value.unwrap_or_else(|| "#1a1a1a".into());
                    s.preview_style_patch(&targets, move |style| {
                        style.text_style.color = colour.clone();
                        style.references.text_colour = None;
                    })
                }
            },
            window,
            cx,
        );
        let colour_style = self.style_picker(
            "property-text-colour-style",
            "Text colour style",
            false,
            "textColour",
            shared(hits, |e| e.style.references.text_colour).flatten(),
            &targets,
            window,
            cx,
        );
        body = body
            .child(crate::ui::property_row("Colour", None, colour, px(124.), cx))
            .child(crate::ui::property_row(
                "Colour style",
                None,
                colour_style,
                px(124.),
                cx,
            ));
        let t = crate::theme::tokens(cx);
        let busy = self.properties_busy();
        let is_bold = text_style.as_ref().is_some_and(|style| style.weight >= 600);
        let is_italic = text_style.as_ref().is_some_and(|style| style.italic);
        let is_underline = text_style
            .as_ref()
            .is_some_and(|style| style.decoration == Some(desegnos_core::TextDecoration::Underline));
        let is_strike = text_style
            .as_ref()
            .is_some_and(|style| style.decoration == Some(desegnos_core::TextDecoration::LineThrough));
        let style_toggle = |id: &'static str,
                            label: &'static str,
                            tooltip: &'static str,
                            active: bool,
                            bold: bool,
                            italic: bool,
                            underline: bool,
                            strike: bool,
                            on_click: StyleClick| {
            let mut btn = div()
                .id(id)
                .tooltip(crate::ui::tip(tooltip))
                .w(px(crate::theme::PROPS_FIELD))
                .h(px(crate::theme::PROPS_FIELD))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_XS))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(if active { t.accent } else { t.text })
                .bg(if active { t.surface_muted } else { t.surface_raised })
                .when(busy, |d| d.opacity(0.4).cursor_default())
                .when(!busy, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(t.surface_muted))
                })
                .when(bold, |d| d.font_weight(crate::theme::WEIGHT_BOLD))
                .when(italic, |d| d.italic())
                .when(underline, |d| d.underline())
                .when(strike, |d| d.line_through())
                .child(label);
            btn = btn.on_click(cx.listener(move |s, _, _, cx| {
                if !s.properties_busy() {
                    on_click(s, cx);
                }
            }));
            btn
        };
        let format_bar = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .child(style_toggle(
                "property-bold",
                "B",
                "Bold",
                is_bold,
                true,
                false,
                false,
                false,
                {
                    let targets = targets.clone();
                    Box::new(move |s, cx| {
                        let next_weight = if is_bold { 400 } else { 700 };
                        s.patch_manual_typography(&targets, cx, move |style| {
                            style.weight = next_weight;
                        });
                    })
                },
            ))
            .child(style_toggle(
                "property-italic",
                "I",
                "Italic",
                is_italic,
                false,
                true,
                false,
                false,
                {
                    let targets = targets.clone();
                    Box::new(move |s, cx| {
                        s.patch_manual_typography(&targets, cx, move |style| {
                            style.italic = !is_italic;
                        });
                    })
                },
            ))
            .child(style_toggle(
                "property-underline",
                "U",
                "Underline",
                is_underline,
                false,
                false,
                true,
                false,
                {
                    let targets = targets.clone();
                    Box::new(move |s, cx| {
                        let next = if is_underline {
                            None
                        } else {
                            Some(desegnos_core::TextDecoration::Underline)
                        };
                        s.patch_manual_typography(&targets, cx, move |style| {
                            style.decoration = next;
                        });
                    })
                },
            ))
            .child(style_toggle(
                "property-strike",
                "S",
                "Strikethrough",
                is_strike,
                false,
                false,
                false,
                true,
                {
                    let targets = targets.clone();
                    Box::new(move |s, cx| {
                        let next = if is_strike {
                            None
                        } else {
                            Some(desegnos_core::TextDecoration::LineThrough)
                        };
                        s.patch_manual_typography(&targets, cx, move |style| {
                            style.decoration = next;
                        });
                    })
                },
            ));

        let current_h = text_style.as_ref().map(|s| s.align);
        let current_v = text_style.as_ref().map(|s| s.vertical_align);
        let mut align_grid = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .when(busy, |d| d.opacity(0.4).cursor_default());
        for (v_idx, (v_align, v_label)) in [
            (desegnos_core::VerticalAlign::Top, "Top"),
            (desegnos_core::VerticalAlign::Middle, "Middle"),
            (desegnos_core::VerticalAlign::Bottom, "Bottom"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut row = div().flex().items_center().gap(px(2.));
            for (h_idx, (h_align, h_label)) in [
                (TextAlign::Left, "left"),
                (TextAlign::Center, "center"),
                (TextAlign::Right, "right"),
            ]
            .into_iter()
            .enumerate()
            {
                let active = current_h == Some(h_align) && current_v == Some(v_align);
                let preview_targets: Vec<_> = targets.iter().map(|hit| {
                    (hit.page, hit.size, hit.element.id)
                }).collect();
                let click_targets = targets.clone();
                row = row.child(
                    div()
                        .id(SharedString::from(format!("property-align-cell-{v_idx}-{h_idx}")))
                        .tooltip(crate::ui::tip(format!("{v_label} {h_label}")))
                        .w(px(18.))
                        .h(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.))
                        .bg(if active { t.surface_muted } else { t.surface_raised })
                        .when(!busy, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(t.surface_muted))
                        })
                        .child(
                            div()
                                .w(px(if active { 8. } else { 4. }))
                                .h(px(4.))
                                .rounded_full()
                                .bg(if active { t.accent } else { t.muted }),
                        )
                        .on_hover(cx.listener(move |s, hovered: &bool, _, cx| {
                            if s.properties_busy() {
                                return;
                            }
                            if *hovered && !active {
                                s.queue_alignment_preview(preview_targets.clone(), h_align, v_align, cx);
                            } else if s.property_fields.alignment_hover.as_ref().is_some_and(|hover| {
                                hover.align == h_align && hover.vertical == v_align
                            }) {
                                s.end_alignment_preview(cx);
                            }
                        }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.properties_busy() {
                                return;
                            }
                            s.end_alignment_preview(cx);
                            s.patch_text_style(&click_targets, cx, move |style| {
                                style.align = h_align;
                                style.vertical_align = v_align;
                            });
                        })),
                );
            }
            align_grid = align_grid.child(row);
        }
        body = body.child(crate::ui::property_row(
            "Format",
            None,
            div().flex().items_center().child(format_bar),
            px(124.),
            cx,
        ));
        body = body.child(crate::ui::property_row(
            "Align",
            None,
            div().flex().items_center().child(align_grid),
            px(124.),
            cx,
        ));
        if let Some(ElementKind::Input { input_type }) = kind {
            body = body.child(self.field_select(
                LabeledText {
                    key: "property-input-type",
                    label: "Input type",
                    value: Some(input_type.html_keyword()),
                    placeholder: "Input type",
                },
                &[
                    ("text", "Text"),
                    ("email", "Email"),
                    ("password", "Password"),
                    ("number", "Number"),
                    ("search", "Search"),
                    ("tel", "Tel"),
                    ("url", "URL"),
                    ("date", "Date"),
                    ("time", "Time"),
                    ("color", "Color"),
                    ("range", "Range"),
                    ("file", "File"),
                ],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let input_type = InputType::from_html_keyword(value);
                        s.patch_targets(&targets, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            input_type: Some(input_type),
                            ..Default::default()
                        });
                    }
                },
                window,
                cx,
            ));
        }
        if let Some(ElementKind::Select { options }) = kind {
            let options = options.join("\n");
            body = body.child(self.field_long_text(
                "property-options",
                Some(&options),
                "One option per line",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let options = text
                            .split('\n')
                            .map(str::trim)
                            .filter(|option| !option.is_empty())
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        if options.is_empty() {
                            return;
                        }
                        s.patch_targets(&targets, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            options: Some(options.clone()),
                            ..Default::default()
                        });
                    }
                },
                window,
                cx,
            ));
        }
        body = body.child(self.text_format_extras(hits, window, cx));
        body
    }

    fn render_position_anchor(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let selected = self.position_anchor;
        let focus = self.position_anchor_focus.clone();
        let focused = focus.is_focused(window);
        let mut picker = div()
            .id("property-position-anchor")
            .track_focus(&focus)
            .flex_none()
            .flex()
            .flex_col()
            .p(px(crate::theme::SPACE_1))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(if focused { t.focus } else { t.border })
            .bg(t.surface_raised)
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let delta = match super::actions::normalized(&event.keystroke.key).as_str() {
                    "up" => (-1, 0),
                    "down" => (1, 0),
                    "left" => (0, -1),
                    "right" => (0, 1),
                    _ => return,
                };
                s.position_anchor = s.position_anchor.moved(delta.0, delta.1);
                cx.stop_propagation();
                cx.notify();
            }));
        for (row, labels) in PositionAnchor::LABELS.into_iter().enumerate() {
            let mut line = div().flex();
            for (column, label) in labels.into_iter().enumerate() {
                let anchor = PositionAnchor { row, column };
                let active = anchor == selected;
                let focus = focus.clone();
                line = line.child(
                    div()
                        .id(("property-anchor-point", row * 3 + column))
                        .size(px(crate::theme::SPACE_6))
                        .flex()
                        .justify_center()
                        .items_center()
                        .cursor_pointer()
                        .rounded(px(crate::theme::RADIUS_XS))
                        .bg(if active { t.selected } else { t.surface_raised })
                        .hover(move |cell| cell.bg(t.surface_muted))
                        .tooltip(crate::ui::tip(format!("Resize anchor: {label}")))
                        .child(
                            div()
                                .size(px(if active { 8. } else { 4. }))
                                .rounded_full()
                                .bg(if active { t.accent } else { t.muted }),
                        )
                        .on_click(cx.listener(move |s, _, window, cx| {
                            window.focus(&focus);
                            s.position_anchor = anchor;
                            cx.stop_propagation();
                            cx.notify();
                        })),
                );
            }
            picker = picker.child(line);
        }
        picker
    }

    pub(super) fn aspect_ratio_locked(&self) -> bool {
        self.cache
            .get("property-lock-ratio")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn layout_section(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let anchor = self.position_anchor;
        let project = self.session.project();
        let ownership = (project.id, project.revision);
        if self.property_fields.flow_layer_cache.as_ref().is_none_or(|(id, revision, _)| (*id, *revision) != ownership) {
            let flow = self.hits.iter().filter_map(|hit| {
                let parent = self.hit_for_target((hit.page, hit.parent?, hit.size))?;
                if parent.element.layout.is_free() {
                    return None;
                }
                let authored = project.page(hit.page).ok()?.size(hit.size)?.code.as_ref()
                    .filter(|code| !code.html.trim().is_empty())
                    .is_some_and(|code| {
                        desegnos_core::focused_page_html(&code.html, &[hit.element.id]).first().is_some_and(|node| {
                            let opening = node.opening_tag.to_ascii_lowercase();
                            !(opening.starts_with("<template") && opening.contains("data-desegnos-model"))
                        })
                    });
                (!authored).then_some(hit.element.id)
            }).collect();
            self.property_fields.flow_layer_cache = Some((ownership.0, ownership.1, Arc::new(flow)));
        }
        let flow_layers = self.property_fields.flow_layer_cache.as_ref().expect("flow state filled").2.clone();
        let first = hits
            .first()
            .map(|hit| anchor.point(inspector_anchor_rect(self, hit)));
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let number_column = || div()
            .flex_1()
            .min_w(px(crate::ui::PROPERTY_NUMBER_ROW_MIN_WIDTH));
        let column = || number_column()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        let rail = || div()
            .flex_none()
            .w(px(LAYOUT_CONTROL_RAIL))
            .ml_auto()
            .flex()
            .items_center()
            .justify_center();
        let layout_row = || div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(crate::theme::PROPS_ROW));
        let label = |name| NumberFieldPrefix::Label(name, None);
        let lock_ratio = self.aspect_ratio_locked();
        let t = crate::theme::tokens(cx);
        let lock_button = div()
            .id("property-lock-ratio")
            .flex_none()
            .w(px(crate::theme::CONTROL_SM))
            .h(px(crate::theme::CONTROL_SM))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(if lock_ratio { t.accent } else { t.border })
            .bg(if lock_ratio {
                t.selected
            } else {
                t.surface_raised
            })
            .cursor_pointer()
            .tooltip(crate::ui::tip(if lock_ratio {
                "Unlock aspect ratio"
            } else {
                "Lock aspect ratio"
            }))
            .hover(move |s| s.bg(t.surface_muted))
            .child(icon(
                if lock_ratio { "lock" } else { "unlock" },
                12.,
                if lock_ratio { t.accent_ink } else { t.muted },
            ))
            .on_click(cx.listener(|s, _, _, cx| {
                let locked = s.aspect_ratio_locked();
                s.cache.insert("property-lock-ratio".into(), json!(!locked));
                cx.notify();
            }));
        let mut size_rows = column();
        for (width, prefix) in [(true, "Width"), (false, "Height")] {
            let measure = |hit: &Hit| {
                let rect = inspector_anchor_rect(self, hit);
                if width { rect.width } else { rect.height }
            };
            let value = hits.first().map(measure)
                .filter(|value| hits.iter().all(|hit| measure(hit) == *value));
            let minimum = if !width
                && targets
                    .first()
                    .is_some_and(|hit| hit.element.kind == ElementKind::Line)
            {
                0.
            } else {
                1.
            };
            let dim_key = if width {
                "property-width"
            } else {
                "property-height"
            };
            size_rows = size_rows.child(self.field_number(
                dim_key,
                label(prefix),
                Some("px"),
                value,
                "Mixed",
                {
                    let targets = targets.clone();
                    let flow_layers = flow_layers.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let Some(value) =
                            bounded(text, minimum, f64::from(limits::MAX_VIEWPORT_SIDE))
                        else {
                            return;
                        };
                        let locked = s.aspect_ratio_locked();
                        let measured_map: BTreeMap<Uuid, Rect> = targets
                            .iter()
                            .filter_map(|t| {
                                let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                                Some((hit.element.id, inspector_anchor_rect(s, hit)))
                            })
                            .collect();
                        s.patch_targets(&targets, cx, |hit| {
                            let anchor = if flow_layers.contains(&hit.element.id) {
                                PositionAnchor::default()
                            } else {
                                anchor
                            };
                            let measured = measured_map
                                .get(&hit.element.id)
                                .copied()
                                .unwrap_or(hit.rect);
                            let (rect, mut sizing) = resized_at_anchor(
                                hit.element.rect,
                                measured,
                                &hit.element.style.sizing,
                                width,
                                value,
                                locked,
                                anchor,
                            );
                            if hit.element.kind == ElementKind::Text {
                                let coupled = locked && measured.width > 0. && measured.height > 0.;
                                sizing.fix_text_dimensions(width || coupled, !width || coupled);
                            }
                            let style = (sizing != hit.element.style.sizing).then(|| {
                                let mut style = hit.element.style.clone();
                                style.sizing = sizing;
                                style
                            });
                            ElementPatch {
                                id: hit.element.id,
                                rect: Some(rect),
                                style,
                                ..Default::default()
                            }
                        });
                    }
                },
                FieldRule::number(Some(minimum), Some(f64::from(limits::MAX_VIEWPORT_SIDE))),
                window,
                cx,
            ));
            self.set_scrub_preview(dim_key, {
                let targets = targets.clone();
                let flow_layers = flow_layers.clone();
                move |s, value| {
                    let value = value.clamp(minimum, f64::from(limits::MAX_VIEWPORT_SIDE));
                    let locked = s.aspect_ratio_locked();
                    let measured_map: BTreeMap<Uuid, Rect> = targets
                        .iter()
                        .filter_map(|t| {
                            let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                            Some((hit.element.id, inspector_anchor_rect(s, hit)))
                        })
                        .collect();
                    s.preview_targets_patch(&targets, |hit| {
                        let anchor = if flow_layers.contains(&hit.element.id) {
                            PositionAnchor::default()
                        } else {
                            anchor
                        };
                        let measured = measured_map
                            .get(&hit.element.id)
                            .copied()
                            .unwrap_or(hit.rect);
                        let (rect, mut sizing) = resized_at_anchor(
                            hit.element.rect,
                            measured,
                            &hit.element.style.sizing,
                            width,
                            value,
                            locked,
                            anchor,
                        );
                        if hit.element.kind == ElementKind::Text {
                            let coupled = locked && measured.width > 0. && measured.height > 0.;
                            sizing.fix_text_dimensions(width || coupled, !width || coupled);
                        }
                        let style = (sizing != hit.element.style.sizing).then(|| {
                            let mut style = hit.element.style.clone();
                            style.sizing = sizing;
                            style
                        });
                        ElementPatch {
                            id: hit.element.id,
                            rect: Some(rect),
                            style,
                            ..Default::default()
                        }
                    })
                }
            });
        }
        body = body.child(layout_row().child(size_rows).child(rail().child(lock_button)));
        {
            let origin_label = coordinate_origin_label(self, hits);
            body = body.child(
                div()
                    .id("property-coordinates-origin")
                    .w_full()
                    .min_w(px(0.))
                    .pt(px(crate::theme::SPACE_1))
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .text_color(t.muted)
                    .truncate()
                    .tooltip(crate::ui::tip(origin_label.clone()))
                    .child(origin_label),
            );
            let mut positions = column();
            for (key, prefix, axis) in [("property-x", "X", 0), ("property-y", "Y", 1)] {
                let common = first.map(|p| p[axis]).filter(|value| {
                    hits.iter().all(|hit| {
                        anchor.point(inspector_anchor_rect(self, hit))[axis] == *value
                    })
                });
                positions = positions.child(self.field_number(
                    key, label(prefix), Some("px"), common, "Mixed",
                    {
                        let targets = targets.clone();
                        move |s: &mut AppView, text: &str, cx| {
                            let Some(value) = number(text) else { return };
                            let measured_map: BTreeMap<Uuid, Rect> = targets
                                .iter()
                                .filter_map(|t| {
                                    let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                                    Some((hit.element.id, inspector_anchor_rect(s, hit)))
                                })
                                .collect();
                            s.patch_targets(&targets, cx, |hit| {
                                let measured = measured_map
                                    .get(&hit.element.id)
                                    .copied()
                                    .unwrap_or(hit.element.rect);
                                ElementPatch {
                                    id: hit.element.id,
                                    rect: Some(shift_rect_to_anchor_coordinate(
                                        hit.element.rect,
                                        measured,
                                        anchor,
                                        axis,
                                        value,
                                    )),
                                    ..Default::default()
                                }
                            });
                        }
                    },
                    FieldRule::number(None, None), window, cx,
                ));
                self.set_scrub_preview(key, {
                    let targets = targets.clone();
                    move |s, value| {
                        let measured_map: BTreeMap<Uuid, Rect> = targets
                            .iter()
                            .filter_map(|t| {
                                let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                                Some((hit.element.id, inspector_anchor_rect(s, hit)))
                            })
                            .collect();
                        s.preview_targets_patch(&targets, |hit| {
                            let measured = measured_map
                                .get(&hit.element.id)
                                .copied()
                                .unwrap_or(hit.element.rect);
                            ElementPatch {
                                id: hit.element.id,
                                rect: Some(shift_rect_to_anchor_coordinate(
                                    hit.element.rect,
                                    measured,
                                    anchor,
                                    axis,
                                    value,
                                )),
                                ..Default::default()
                            }
                        })
                    }
                });
            }
            body = body.child(layout_row().child(positions).child(rail().child(self.render_position_anchor(window, cx))));
        }
        let rotation_field = self.field_number(
            "property-rotation",
            label("Rotate"),
            Some("°"),
            shared(hits, |e| normalize_angle(e.rotation)),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(value) = number(text) else { return };
                    let value = normalize_angle(value);
                    s.patch_targets(&targets, cx, move |hit| ElementPatch {
                        id: hit.element.id,
                        rotation: Some(value),
                        ..Default::default()
                    });
                }
            },
            FieldRule::number(None, None).normalised(normalize_angle),
            window,
            cx,
        );
        self.set_scrub_preview("property-rotation", {
            let targets = targets.clone();
            move |s, value| {
                let value = normalize_angle(value);
                s.preview_targets_patch(&targets, move |hit| ElementPatch {
                    id: hit.element.id,
                    rotation: Some(value),
                    ..Default::default()
                })
            }
        });
        body = body.child(
            layout_row()
                .child(number_column().child(rotation_field))
                .child(rail()),
        );
        if let Some(hit) = single {
            let target = hit.clone();
            let sizing = target.element.style.sizing.clone();
            let busy = self.properties_busy();
            let t = crate::theme::tokens(cx);
            let limit_defs = [
                (0usize, "minwidth", "Min width", sizing.min_width, hit.element.rect.width.round().max(1.)),
                (1, "maxwidth", "Max width", sizing.max_width, hit.element.rect.width.round().max(1.)),
                (2, "minheight", "Min height", sizing.min_height, hit.element.rect.height.round().max(1.)),
                (3, "maxheight", "Max height", sizing.max_height, hit.element.rect.height.round().max(1.)),
            ];
            for (limit_slot, key, label, value, _) in limit_defs {
                let Some(val) = value else { continue };
                let field_key = format!("property-limit-{key}");
                let field = self.field_number(
                    &field_key,
                    NumberFieldPrefix::Label(label, None),
                    Some("px"),
                    Some(val),
                    "",
                    {
                        let target = target.clone();
                        move |s: &mut AppView, text: &str, cx| {
                            let value = if text.trim().is_empty() {
                                None
                            } else {
                                let Some(value) = bounded(text, 0., f64::MAX) else {
                                    return;
                                };
                                Some(value)
                            };
                            s.patch_style(std::slice::from_ref(&target), cx, move |style| {
                                match limit_slot {
                                    0 => style.sizing.min_width = value,
                                    1 => style.sizing.max_width = value,
                                    2 => style.sizing.min_height = value,
                                    _ => style.sizing.max_height = value,
                                }
                            });
                        }
                    },
                    FieldRule::optional_number(Some(0.), None),
                    window,
                    cx,
                );
                self.set_scrub_preview(&field_key, {
                    let target = target.clone();
                    move |s, value| {
                        let value = Some(value.max(0.));
                        s.preview_style_patch(std::slice::from_ref(&target), move |style| {
                            match limit_slot {
                                0 => style.sizing.min_width = value,
                                1 => style.sizing.max_width = value,
                                2 => style.sizing.min_height = value,
                                _ => style.sizing.max_height = value,
                            }
                        })
                        .map(|project| (project, None))
                    }
                });
                let rm_btn = div()
                    .id(SharedString::from(format!("property-limit-rm-{key}")))
                    .tooltip(crate::ui::tip(format!("Remove {label}")))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        let target = target.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.patch_style(std::slice::from_ref(&target), cx, move |style| {
                                match limit_slot {
                                    0 => style.sizing.min_width = None,
                                    1 => style.sizing.max_width = None,
                                    2 => style.sizing.min_height = None,
                                    _ => style.sizing.max_height = None,
                                }
                            });
                        }))
                    });
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w(px(0.)).child(field))
                        .child(rm_btn),
                );
            }
            let missing_limits: Vec<_> = limit_defs
                .iter()
                .filter(|(_, _, _, value, _)| value.is_none())
                .copied()
                .collect();
            if !missing_limits.is_empty() {
                let menu_open = self
                    .cache
                    .get("property:limit-add-open")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                body = body.child(
                    div().w_full().flex().child(
                        crate::ui::dock_action("property-limit-add-toggle", "+ Add constraint", cx)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, _, cx| {
                                    s.cache.insert(
                                        "property:limit-add-open".into(),
                                        json!(!menu_open),
                                    );
                                    cx.notify();
                                }))
                            }),
                    ),
                );
                if menu_open {
                    let mut menu = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .p(px(crate::theme::SPACE_1))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised);
                    for (limit_slot, key, label, _, default_val) in missing_limits {
                        let target = target.clone();
                        menu = menu.child(
                            div()
                                .id(SharedString::from(format!("property-limit-add-{key}")))
                                .w_full()
                                .h(px(24.))
                                .px(px(crate::theme::SPACE_3))
                                .flex()
                                .items_center()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.text)
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.surface_muted))
                                .child(label)
                                .when(!busy, |btn| {
                                    btn.on_click(cx.listener(move |s, _, _, cx| {
                                        s.cache.remove("property:limit-add-open");
                                        s.patch_style(
                                            std::slice::from_ref(&target),
                                            cx,
                                            move |style| match limit_slot {
                                                0 => style.sizing.min_width = Some(default_val),
                                                1 => style.sizing.max_width = Some(default_val),
                                                2 => style.sizing.min_height = Some(default_val),
                                                _ => style.sizing.max_height = Some(default_val),
                                            },
                                        );
                                    }))
                                }),
                        );
                    }
                    body = body.child(menu);
                }
            }
        }

        if hits.iter().all(|hit| hit.element.kind == ElementKind::Box && !hit.element.layout.is_free()) {
            body = body.child(self.padding_fields(&targets, window, cx));
        }
        if hits.iter().all(|hit| hit.element.kind.holds_children()) {
            let overflow = shared(hits, |e| e.style.overflow);
            let overflow_value = overflow.map(desegnos_core::Overflow::as_css);
            body = body.child(self.field_select(
                LabeledText {
                    key: "property-overflow",
                    label: "Overflow",
                    value: overflow_value,
                    placeholder: "Mixed",
                },
                &[
                    ("visible", "Visible"),
                    ("hidden", "Clip"),
                    ("scroll", "Scroll"),
                ],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let Some(next) = desegnos_core::Overflow::parse(value) else {
                            return;
                        };
                        s.patch_style(&targets, cx, move |style| {
                            style.overflow = next;
                        });
                    }
                },
                window,
                cx,
            ));
        }
        body = body.child(self.position_mode_section(hits, window, cx));
        body
    }

    fn padding_fields(
        &mut self,
        targets: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let padding = shared(targets, element_padding);
        let uniform = padding.as_ref().and_then(uniform_padding);
        let expanded = self
            .cache
            .get("property-padding-open")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let commit = padding_commit(targets, |_, value| ElementPadding {
            top: value,
            right: value,
            bottom: value,
            left: value,
        });
        let mut row = div().flex().items_center().gap_1().w_full();
        row = row.child(div().flex_1().min_w(px(0.)).child(self.field_number(
            "property-padding",
            "Padding:",
            Some("px"),
            uniform,
            "Mixed",
            commit,
            FieldRule::number(Some(0.), None),
            window,
            cx,
        )));
        self.set_scrub_preview("property-padding", {
            let targets = targets.to_vec();
            move |s, value| {
                let value = value.max(0.);
                s.preview_targets_patch(&targets, move |hit| {
                    if hit.element.layout.is_free() {
                        return ElementPatch {
                            id: hit.element.id,
                            ..Default::default()
                        };
                    }
                    let mut style = hit.element.style.clone();
                    style.padding = None;
                    ElementPatch {
                        id: hit.element.id,
                        layout: Some(with_layout_padding(&hit.element.layout, value)),
                        style: Some(style),
                        ..Default::default()
                    }
                })
            }
        });
        let t = crate::theme::tokens(cx);
        row = row.child(
            div()
                .id("property-padding-toggle")
                .flex_none()
                .w(px(crate::theme::CONTROL_SM))
                .h(px(crate::theme::CONTROL_SM))
                .min_h(px(crate::theme::CONTROL_SM))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .cursor_pointer()
                .tooltip(crate::ui::tip(if expanded {
                    "Hide individual padding values"
                } else {
                    "Show padding for each side"
                }))
                .hover(move |style| style.bg(t.surface_muted))
                .child(if expanded {
                    icon("chevron-down", 12., t.muted)
                } else {
                    icon("chevron-right", 12., t.muted)
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    let open = s
                        .cache
                        .get("property-padding-open")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    s.cache.insert("property-padding-open".into(), json!(!open));
                    cx.notify();
                })),
        );
        body = body.child(row);
        if expanded {
            let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
            for (side, index, prefix) in [
                ("top", 0usize, "T"),
                ("right", 1, "R"),
                ("bottom", 2, "B"),
                ("left", 3, "L"),
            ] {
                let value = padding.as_ref().map(|padding| match index {
                    0 => padding.top,
                    1 => padding.right,
                    2 => padding.bottom,
                    _ => padding.left,
                });
                let commit = padding_commit(targets, move |padding, value| {
                    with_padding_side(padding, index, value)
                });
                let field_key = format!("property-padding-{side}");
                grid = grid.child(self.field_number(
                    &field_key,
                    prefix,
                    Some("px"),
                    value,
                    "Mixed",
                    commit,
                    FieldRule::number(Some(0.), None),
                    window,
                    cx,
                ));
                self.set_scrub_preview(&field_key, {
                    let targets = targets.to_vec();
                    move |s, value| {
                        let value = value.max(0.);
                        s.preview_targets_patch(&targets, move |hit| {
                            if hit.element.layout.is_free() {
                                return ElementPatch {
                                    id: hit.element.id,
                                    ..Default::default()
                                };
                            }
                            let next = with_padding_side(element_padding(&hit.element), index, value);
                            let shared = uniform_padding(&next);
                            let mut style = hit.element.style.clone();
                            style.padding = if shared.is_none() { Some(next) } else { None };
                            ElementPatch {
                                id: hit.element.id,
                                layout: Some(with_layout_padding(
                                    &hit.element.layout,
                                    shared.unwrap_or(next.top),
                                )),
                                style: Some(style),
                                ..Default::default()
                            }
                        })
                    }
                });
            }
            body = body.child(grid);
        }
        let spacing_tokens = self.session.project().styles.tokens.spacing.clone();
        if let Some(row) = self.css_token_picker(
            "property-padding-token",
            "Padding token",
            "padding",
            &spacing_tokens,
            targets,
            window,
            cx,
        ) {
            body = body.child(row);
        }
        body
    }

    fn patch_padding(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(ElementPadding) -> ElementPadding,
    ) {
        self.patch_targets(targets, cx, move |hit| {
            if hit.element.layout.is_free() {
                return ElementPatch {
                    id: hit.element.id,
                    ..Default::default()
                };
            }
            let next = change(element_padding(&hit.element));
            let shared = uniform_padding(&next);
            let mut style = hit.element.style.clone();
            style.padding = if shared.is_none() { Some(next) } else { None };
            ElementPatch {
                id: hit.element.id,
                layout: Some(with_layout_padding(
                    &hit.element.layout,
                    shared.unwrap_or(next.top),
                )),
                style: Some(style),
                ..Default::default()
            }
        });
    }

    fn appearance_section(
        &mut self,
        hits: &[Hit],
        multi: bool,
        kind: Option<&ElementKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let fill = shared(hits, |e| e.style.fill.clone());
        let stroke_colour = shared(hits, |e| e.style.stroke.color.clone());
        let stroke_width = shared(hits, |e| e.style.stroke.width);
        let has_colour_styles = !self.session.project().styles.colours.is_empty();
        if kind != Some(&ElementKind::Line) {
            let colour = self.colour_field_preview(
                "property-fill",
                "Fill",
                fill.as_ref().and_then(|fill| fill.as_deref()),
                fill.is_none(),
                "#ffffff",
                true,
                "fill",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, value: Option<String>, pinned_id: Option<Uuid>, cx| {
                        s.remember_picked("fill", value.as_deref());
                        s.patch_style(&targets, cx, move |style| {
                            style.fill = value.clone();
                            style.references.fill = pinned_id;
                        });
                    }
                },
                {
                    let targets = targets.clone();
                    move |s: &AppView, value: Option<String>| {
                        s.preview_style_patch(&targets, move |style| {
                            style.fill = value.clone();
                            style.references.fill = None;
                        })
                    }
                },
                window,
                cx,
            );
            let fill_ref = shared(hits, |e| e.style.references.fill).flatten();
            body = body.child(crate::ui::property_row("Fill", None, colour, px(124.), cx));
            if has_colour_styles || fill_ref.is_some() {
                let style = self.style_picker(
                    "property-fill-style",
                    "Fill style",
                    false,
                    "fill",
                    fill_ref,
                    &targets,
                    window,
                    cx,
                );
                body = body.child(crate::ui::property_row("Fill style", None, style, px(124.), cx));
            }
        }
        let stroke_kind = kind
            .cloned()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let stroke_active = stroke_kind == ElementKind::Line
            || hits.iter().any(|h| {
                h.element
                    .style
                    .stroke
                    .color
                    .as_deref()
                    .is_some_and(|c| !c.trim().is_empty())
                    || h.element.style.stroke.width > 0.0
                    || h.element.style.references.stroke.is_some()
            });
        if stroke_active {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let stroke = self.colour_field_preview(
                "property-stroke",
                "Stroke",
                stroke_colour.as_ref().and_then(|colour| colour.as_deref()),
                stroke_colour.is_none(),
                "#000000",
                true,
                "stroke",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, value: Option<String>, pinned_id: Option<Uuid>, cx| {
                        s.remember_picked("stroke", value.as_deref());
                        s.patch_style(&targets, cx, move |style| {
                            style.stroke.color = value.clone();
                            style.references.stroke = pinned_id;
                        });
                    }
                },
                {
                    let targets = targets.clone();
                    move |s: &AppView, value: Option<String>| {
                        s.preview_style_patch(&targets, move |style| {
                            style.stroke.color = value.clone();
                            style.references.stroke = None;
                        })
                    }
                },
                window,
                cx,
            );
            let stroke_row = crate::ui::property_row("Stroke", None, stroke, px(124.), cx);
            if stroke_kind != ElementKind::Line {
                let rm_stroke = div()
                    .id("property-stroke-rm")
                    .tooltip(crate::ui::tip("Remove stroke"))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        let targets = targets.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.patch_style(&targets, cx, |style| {
                                style.stroke.color = None;
                                style.stroke.width = 0.0;
                                style.references.stroke = None;
                            });
                        }))
                    });
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().flex_1().min_w(px(0.)).child(stroke_row))
                        .child(rm_stroke),
                );
            } else {
                body = body.child(stroke_row);
            }
            let stroke_ref = shared(hits, |e| e.style.references.stroke).flatten();
            if has_colour_styles || stroke_ref.is_some() {
                let stroke_style = self.style_picker(
                    "property-stroke-style",
                    "Stroke style",
                    false,
                    "stroke",
                    stroke_ref,
                    &targets,
                    window,
                    cx,
                );
                body = body.child(crate::ui::property_row(
                    "Stroke style",
                    None,
                    stroke_style,
                    px(124.),
                    cx,
                ));
            }
            body = body.child(
                self.field_number(
                    "property-stroke-width",
                    NumberFieldPrefix::Label("Stroke width", None),
                    Some("px"),
                    stroke_width,
                    "Mixed",
                    style_number_commit(targets.clone(), |style, value| style.stroke.width = value),
                    FieldRule::number(Some(0.), None),
                    window,
                    cx,
                ),
            );
            self.set_scrub_preview("property-stroke-width", {
                let targets = targets.clone();
                move |s, value| {
                    let value = value.max(0.);
                    s.preview_style_patch(&targets, move |style| style.stroke.width = value)
                        .map(|project| (project, None))
                }
            });
            let stroke_line_style = shared(hits, |e| e.style.stroke.style);
            body = body.child(self.field_select(
                LabeledText {
                    key: "property-stroke-line-style",
                    label: "Line style",
                    value: stroke_line_style.map(desegnos_core::StrokeStyle::as_str),
                    placeholder: "Mixed",
                },
                &[
                    ("solid", "Solid"),
                    ("dashed", "Dashed"),
                    ("dotted", "Dotted"),
                ],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let Some(next) = desegnos_core::StrokeStyle::parse(value) else {
                            return;
                        };
                        s.patch_style(&targets, cx, move |style| {
                            style.stroke.style = next;
                        });
                    }
                },
                window,
                cx,
            ));
            if !matches!(
                stroke_kind,
                ElementKind::Line | ElementKind::Ellipse | ElementKind::Path { .. }
            ) {
                let sides = shared(hits, |e| e.style.stroke.sides);
                let mut side_bar = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_1));
                for (side_idx, side_label, active) in [
                    (0usize, "All", sides.is_some_and(|s| s.is_all())),
                    (1, "T", sides.is_some_and(|s| s.top && !s.is_all())),
                    (2, "R", sides.is_some_and(|s| s.right && !s.is_all())),
                    (3, "B", sides.is_some_and(|s| s.bottom && !s.is_all())),
                    (4, "L", sides.is_some_and(|s| s.left && !s.is_all())),
                ] {
                    let targets = targets.clone();
                    side_bar = side_bar.child(
                        div()
                            .id(SharedString::from(format!("property-stroke-side-{side_idx}")))
                            .flex_1()
                            .h(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .border_1()
                            .border_color(if active { t.accent } else { t.border })
                            .bg(if active { t.selected } else { t.surface_raised })
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(if active { t.accent_ink } else { t.muted })
                            .cursor_pointer()
                            .child(side_label)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, _, cx| {
                                    s.patch_style(&targets, cx, move |style| match side_idx {
                                        0 => style.stroke.sides = desegnos_core::StrokeSides::all(),
                                        1 => {
                                            if style.stroke.sides.is_all() {
                                                style.stroke.sides = desegnos_core::StrokeSides {
                                                    top: true,
                                                    right: false,
                                                    bottom: false,
                                                    left: false,
                                                };
                                            } else {
                                                style.stroke.sides.top = !style.stroke.sides.top;
                                            }
                                        }
                                        2 => {
                                            if style.stroke.sides.is_all() {
                                                style.stroke.sides = desegnos_core::StrokeSides {
                                                    top: false,
                                                    right: true,
                                                    bottom: false,
                                                    left: false,
                                                };
                                            } else {
                                                style.stroke.sides.right = !style.stroke.sides.right;
                                            }
                                        }
                                        3 => {
                                            if style.stroke.sides.is_all() {
                                                style.stroke.sides = desegnos_core::StrokeSides {
                                                    top: false,
                                                    right: false,
                                                    bottom: true,
                                                    left: false,
                                                };
                                            } else {
                                                style.stroke.sides.bottom = !style.stroke.sides.bottom;
                                            }
                                        }
                                        _ => {
                                            if style.stroke.sides.is_all() {
                                                style.stroke.sides = desegnos_core::StrokeSides {
                                                    top: false,
                                                    right: false,
                                                    bottom: false,
                                                    left: true,
                                                };
                                            } else {
                                                style.stroke.sides.left = !style.stroke.sides.left;
                                            }
                                        }
                                    });
                                }))
                            }),
                    );
                }
                body = body.child(crate::ui::property_row("Sides", None, side_bar, px(124.), cx));
            }
        }
        let radii = shared(hits, |e| e.style.effective_radii());
        let uniform_radius = radii.and_then(|r| r.is_uniform());
        let pct_radii: Vec<Option<f64>> = hits
            .iter()
            .map(|h| self.border_radius_percent_for_hit(h))
            .collect();
        let all_pct_radius = !hits.is_empty() && pct_radii.iter().all(Option::is_some);
        let shared_pct_radius = if all_pct_radius {
            pct_radii[0].filter(|&first| {
                pct_radii
                    .iter()
                    .all(|v| v.is_some_and(|n| (n - first).abs() < 1e-6))
            })
        } else {
            None
        };
        let has_split_radii = hits
            .iter()
            .any(|e| e.element.style.corner_radii.is_some_and(|r| r.is_uniform().is_none()));
        let shows_radius = multi
            || kind.is_some_and(|kind| !matches!(kind, ElementKind::Text | ElementKind::Line))
            || uniform_radius.unwrap_or(0.) > 0.
            || all_pct_radius
            || has_split_radii;
        if shows_radius {
            let expanded = self
                .cache
                .get("property-radius-open")
                .and_then(Value::as_bool)
                .unwrap_or(has_split_radii);
            let t = crate::theme::tokens(cx);
            let mut radius_row = div().flex().items_center().gap_1().w_full();
            let radius_unit = if all_pct_radius { "%" } else { "px" };
            let radius_value = if all_pct_radius {
                shared_pct_radius
            } else {
                uniform_radius
            };
            radius_row = radius_row.child(div().flex_1().min_w(px(0.)).child(self.field_number(
                "property-radius",
                NumberFieldPrefix::Label("Round", None),
                Some(radius_unit),
                radius_value,
                "Mixed",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let Some(val) = number(text).map(|v| v.max(0.)) else {
                            return;
                        };
                        if all_pct_radius {
                            let formatted = format!("{}%", (val * 100.0).round() / 100.0);
                            s.clear_authored_css_property(&targets, "border-radius", &formatted, cx);
                        } else {
                            s.patch_style(&targets, cx, move |style| {
                                style.radius = val;
                                style.corner_radii = None;
                            });
                        }
                    }
                },
                FieldRule::number(Some(0.), None),
                window,
                cx,
            )));
            self.set_scrub_preview("property-radius", {
                let targets = targets.clone();
                move |s, value| {
                    let value = value.max(0.);
                    if all_pct_radius {
                        let mut project = (*s.session.project()).clone();
                        let formatted = format!("{}%", (value * 100.0).round() / 100.0);
                        for hit in &targets {
                            if let Some(page) = project.pages.iter_mut().find(|p| p.id == hit.page)
                                && let Some(size) = page.sizes.iter_mut().find(|s| s.id == hit.size)
                                && let Some(code) = size.code.as_mut()
                            {
                                let mut patch = BTreeMap::new();
                                patch.insert("border-radius".into(), Some(formatted.clone()));
                                desegnos_core::patch_inspector_code(code, hit.element.id, patch);
                            }
                        }
                        Some((project, None))
                    } else {
                        s.preview_style_patch(&targets, move |style| {
                            style.radius = value;
                            style.corner_radii = None;
                        })
                        .map(|project| (project, None))
                    }
                }
            });
            radius_row = radius_row.child(
                div()
                    .id("property-radius-toggle")
                    .flex_none()
                    .w(px(crate::theme::CONTROL_SM))
                    .h(px(crate::theme::CONTROL_SM))
                    .min_h(px(crate::theme::CONTROL_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if expanded || has_split_radii {
                        t.accent
                    } else {
                        t.border
                    })
                    .bg(if expanded || has_split_radii {
                        t.selected
                    } else {
                        t.surface_raised
                    })
                    .cursor_pointer()
                    .tooltip(crate::ui::tip(if expanded {
                        "Hide individual corner radii"
                    } else {
                        "Edit each corner radius"
                    }))
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(if expanded {
                        icon("chevron-down", 12., t.muted)
                    } else {
                        icon("chevron-right", 12., t.muted)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let open = s
                            .cache
                            .get("property-radius-open")
                            .and_then(Value::as_bool)
                            .unwrap_or(has_split_radii);
                        s.cache.insert("property-radius-open".into(), json!(!open));
                        cx.notify();
                    })),
            );
            body = body.child(radius_row);
            if expanded {
                let mut grid = div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(crate::theme::PROPS_ROW))
                    .w_full();
                for (corner_key, corner_idx, prefix) in [
                    ("tl", 0usize, "TL"),
                    ("tr", 1, "TR"),
                    ("bl", 3, "BL"),
                    ("br", 2, "BR"),
                ] {
                    let value = radii.map(|r| match corner_idx {
                        0 => r.top_left,
                        1 => r.top_right,
                        2 => r.bottom_right,
                        _ => r.bottom_left,
                    });
                    let field_key = format!("property-radius-{corner_key}");
                    grid = grid.child(self.field_number(
                        &field_key,
                        prefix,
                        Some("px"),
                        value,
                        "Mixed",
                        style_number_commit(targets.clone(), move |style, val| {
                            let mut next = style.effective_radii();
                            match corner_idx {
                                0 => next.top_left = val,
                                1 => next.top_right = val,
                                2 => next.bottom_right = val,
                                _ => next.bottom_left = val,
                            }
                            if let Some(u) = next.is_uniform() {
                                style.radius = u;
                                style.corner_radii = None;
                            } else {
                                style.radius = next.top_left;
                                style.corner_radii = Some(next);
                            }
                        }),
                        FieldRule::number(Some(0.), None),
                        window,
                        cx,
                    ));
                    self.set_scrub_preview(&field_key, {
                        let targets = targets.clone();
                        move |s, val| {
                            let val = val.max(0.);
                            s.preview_style_patch(&targets, move |style| {
                                let mut next = style.effective_radii();
                                match corner_idx {
                                    0 => next.top_left = val,
                                    1 => next.top_right = val,
                                    2 => next.bottom_right = val,
                                    _ => next.bottom_left = val,
                                }
                                if let Some(u) = next.is_uniform() {
                                    style.radius = u;
                                    style.corner_radii = None;
                                } else {
                                    style.radius = next.top_left;
                                    style.corner_radii = Some(next);
                                }
                            })
                            .map(|project| (project, None))
                        }
                    });
                }
                body = body.child(grid);
            }
            let radii_tokens = self.session.project().styles.tokens.radii.clone();
            if let Some(row) = self.css_token_picker(
                "property-radius-token",
                "Radius token",
                "border-radius",
                &radii_tokens,
                hits,
                window,
                cx,
            ) {
                body = body.child(row);
            }
        }
        let opacity = shared(hits, |e| e.style.opacity);
        let percent = opacity.map(|opacity| (opacity * 100.).round());
        let shown = self.property_fields.slider_value("property-opacity-slider").or(percent);
        let slider = self.field_slider(
            "property-opacity-slider",
            percent,
            {
                let targets = targets.clone();
                move |s: &mut AppView, percent, cx| {
                    let opacity = (percent.clamp(0., 100.)) / 100.;
                    s.patch_style(&targets, cx, move |style| style.opacity = opacity);
                }
            },
            {
                let targets = targets.clone();
                move |s: &AppView, percent| {
                    let opacity = (percent.clamp(0., 100.)) / 100.;
                    let page = match targets.as_slice() {
                        [hit] if s.session.project().pages.len() > 1
                            && hit.parent.is_none()
                            && hit.element.kind == ElementKind::Box
                            && hit.element.link.is_none()
                            && hit.element.children.is_empty()
                            && hit.element.layout.is_free()
                            && hit.element.rotation == 0. => Some(hit.page),
                        _ => None,
                    };
                    let mut project = s.session.project().clone();
                    let groups = s.style_patches(&targets, move |style| style.opacity = opacity);
                    for (page_id, patches) in groups {
                        project = project
                            .apply(
                                project.revision,
                                Command::UpdateElements { page_id, patches },
                            )
                            .ok()?;
                    }
                    Some((project, page))
                }
            },
            cx,
        );
        body = body.child(self.field_number(
            "property-opacity",
            NumberFieldPrefix::Label("Opacity", Some(Box::new(slider))),
            Some("%"),
            shown,
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(value) = bounded(text, 0., 100.) else {
                        return;
                    };
                    let opacity = value / 100.;
                    s.patch_style(&targets, cx, move |style| {
                        style.opacity = opacity;
                    });
                }
            },
            FieldRule::number(Some(0.), Some(100.)),
            window,
            cx,
        ));
        self.set_scrub_preview("property-opacity", {
            let targets = targets.clone();
            move |s, value| {
                let opacity = value.clamp(0., 100.) / 100.;
                s.preview_style_patch(&targets, move |style| style.opacity = opacity)
                    .map(|project| (project, None))
            }
        });
        let blend_mode = shared(hits, |e| e.style.blend_mode);
        let blend_active = hits
            .iter()
            .any(|e| e.element.style.blend_mode != desegnos_core::BlendMode::Normal);
        if blend_active {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let blend_options: Vec<(&'static str, &'static str)> = desegnos_core::BlendMode::ALL
                .iter()
                .map(|(_, css, label)| (*css, *label))
                .collect();
            let blend_select = self.field_select(
                LabeledText {
                    key: "property-blend-mode",
                    label: "Blend",
                    value: blend_mode.map(desegnos_core::BlendMode::as_str),
                    placeholder: "Mixed",
                },
                &blend_options,
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let Some(mode) = desegnos_core::BlendMode::parse(value) else {
                            return;
                        };
                        s.patch_style(&targets, cx, move |style| {
                            style.blend_mode = mode;
                        });
                    }
                },
                window,
                cx,
            );
            let rm_blend = div()
                .id("property-blend-rm")
                .tooltip(crate::ui::tip("Reset blend mode"))
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_muted))
                .child(icon("close", 10., t.muted))
                .when(!busy, |btn| {
                    let targets = targets.clone();
                    btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.patch_style(&targets, cx, |style| {
                            style.blend_mode = desegnos_core::BlendMode::Normal;
                        });
                    }))
                });
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w(px(0.)).child(blend_select))
                    .child(rm_blend),
            );
        }
        let committed_filters: Vec<Option<desegnos_core::ColorFilter>> = hits
            .iter()
            .map(|hit| {
                let project = self.session.project();
                project
                    .element(hit.element.id)
                    .map(|(_, el)| {
                        let mut style = el.style.clone();
                        project.styles.resolve(&mut style);
                        style.color_filter
                    })
                    .unwrap_or(hit.element.style.color_filter)
            })
            .collect();
        let committed_has_filter = committed_filters.iter().any(Option::is_some);
        if committed_has_filter {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let filter_kind = {
                let first = committed_filters
                    .first()
                    .map(|f| f.map(|filter| filter.kind.as_str()).unwrap_or("none"));
                first.filter(|kind| {
                    committed_filters
                        .iter()
                        .all(|f| f.map(|filter| filter.kind.as_str()).unwrap_or("none") == *kind)
                })
            };
            let filter_select = self.field_select(
                LabeledText {
                    key: "property-color-filter",
                    label: "Filter",
                    value: filter_kind,
                    placeholder: "Mixed",
                },
                &[
                    ("none", "No filter"),
                    ("grayscale", "Black & white"),
                    ("sepia", "Sepia"),
                    ("warm", "Warm"),
                    ("cool", "Cool"),
                    ("invert", "Invert"),
                    ("tint", "Tint"),
                ],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let parsed = desegnos_core::ColorFilterKind::parse(value);
                        s.patch_style(&targets, cx, move |style| {
                            let keeping_tint = parsed.is_some_and(|k| k.as_str() == "tint")
                                && style.color_filter.is_some_and(|f| f.kind.as_str() == "tint");
                            if !keeping_tint {
                                style.references.tint = None;
                            }
                            style.color_filter = parsed.map(|kind| desegnos_core::ColorFilter {
                                kind: style.color_filter
                                    .map(|filter| filter.kind)
                                    .filter(|old| old.as_str() == kind.as_str())
                                    .unwrap_or(kind),
                                strength: style.color_filter.map_or(1.0, |existing| {
                                    if existing.strength > 0.001 {
                                        existing.strength
                                    } else {
                                        1.0
                                    }
                                }),
                            });
                        });
                    }
                },
                window,
                cx,
            );
            let rm_filter = div()
                .id("property-filter-rm")
                .tooltip(crate::ui::tip("Remove filter"))
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_muted))
                .child(icon("close", 10., t.muted))
                .when(!busy, |btn| {
                    let targets = targets.clone();
                    btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.patch_style(&targets, cx, |style| {
                            style.color_filter = None;
                            style.references.tint = None;
                        });
                    }))
                });
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w(px(0.)).child(filter_select))
                    .child(rm_filter),
            );
            if committed_filters
                .iter()
                .any(|f| f.is_some_and(|filter| filter.kind.as_str() == "tint"))
            {
                let tint_colours: Vec<Option<String>> = committed_filters
                    .iter()
                    .map(|f| f.and_then(|filter| filter.kind.tint_hex()))
                    .collect();
                let colour = tint_colours
                    .first()
                    .filter(|first| tint_colours.iter().all(|item| item == *first))
                    .cloned();
                let swatch = self.colour_field_preview(
                    "property-tint",
                    "Tint",
                    colour.as_ref().and_then(|hex| hex.as_deref()),
                    colour.is_none(),
                    "#4385ff",
                    true,
                    "tint",
                    {
                        let targets = targets.clone();
                        move |s, value, pinned_id, cx| {
                            let kind = value.as_deref().and_then(desegnos_core::ColorFilterKind::tint_from_hex);
                            s.patch_style(&targets, cx, move |style| {
                                if let Some(kind) = kind {
                                    let strength = style.color_filter.map_or(1., |f| f.strength);
                                    style.color_filter = Some(desegnos_core::ColorFilter { kind, strength });
                                    style.references.tint = pinned_id;
                                } else if style.color_filter.is_some_and(|f| f.kind.as_str() == "tint") {
                                    style.color_filter = None;
                                    style.references.tint = None;
                                }
                            });
                        }
                    },
                    {
                        let targets = targets.clone();
                        move |s: &AppView, value: Option<String>| {
                            let kind = value.as_deref().and_then(desegnos_core::ColorFilterKind::tint_from_hex);
                            s.preview_style_patch(&targets, move |style| {
                                if let Some(kind) = kind {
                                    let strength = style.color_filter.map_or(1., |f| f.strength);
                                    style.color_filter = Some(desegnos_core::ColorFilter { kind, strength });
                                } else if style.color_filter.is_some_and(|f| f.kind.as_str() == "tint") {
                                    style.color_filter = None;
                                }
                            })
                        }
                    },
                    window,
                    cx,
                );
                body = body.child(crate::ui::property_row("Tint", None, swatch, px(124.), cx));
            }
            let strength = shared(hits, |e| {
                e.style.color_filter.map_or(0.0, |filter| filter.strength)
            });
            let strength_pct = strength.map(|v| (v * 100.).round());
            let shown_strength = self.property_fields.slider_value("property-filter-slider").or(strength_pct);
            let filter_slider = self.field_slider(
                "property-filter-slider",
                strength_pct,
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, percent, cx| {
                        let strength = (percent.clamp(0., 100.)) / 100.;
                        s.patch_style(&targets, cx, move |style| {
                            if let Some(filter) = &mut style.color_filter {
                                filter.strength = strength;
                            }
                        });
                    }
                },
                {
                    let targets = targets.clone();
                    move |s: &AppView, percent| {
                        let strength = (percent.clamp(0., 100.)) / 100.;
                        let mut project = s.session.project().clone();
                        let groups = s.style_patches(&targets, move |style| {
                            if let Some(filter) = &mut style.color_filter {
                                filter.strength = strength;
                            }
                        });
                        for (page_id, patches) in groups {
                            project = project
                                .apply(
                                    project.revision,
                                    Command::UpdateElements { page_id, patches },
                                )
                                .ok()?;
                        }
                        Some((project, None))
                    }
                },
                cx,
            );
            body = body.child(self.field_number(
                "property-filter-strength",
                NumberFieldPrefix::Label("Strength", Some(Box::new(filter_slider))),
                Some("%"),
                shown_strength,
                "Mixed",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let Some(value) = bounded(text, 0., 100.) else {
                            return;
                        };
                        let strength = value / 100.;
                        s.patch_style(&targets, cx, move |style| {
                            if let Some(filter) = &mut style.color_filter {
                                filter.strength = strength;
                            }
                        });
                    }
                },
                FieldRule::number(Some(0.), Some(100.)),
                window,
                cx,
            ));
            self.set_scrub_preview("property-filter-strength", {
                let targets = targets.clone();
                move |s, value| {
                    let strength = value.clamp(0., 100.) / 100.;
                    s.preview_style_patch(&targets, move |style| {
                        if let Some(filter) = &mut style.color_filter {
                            filter.strength = strength;
                        }
                    })
                    .map(|project| (project, None))
                }
            });
        }
        body = self.append_active_effects(body, hits, window, cx);
        if hits.len() == 1 {
            let hit = &hits[0];
            let target = (hit.page, hit.element.id, hit.size);
            let busy = self.properties_busy();
            if let ElementKind::Path { path } = &hit.element.kind {
                let editing_points = self.is_editing_vector_target(hit.element.id, false);
                let is_closed = path.closed;
                let edit_btn = crate::ui::dock_action(
                    "property-path-edit-points",
                    if editing_points { "Done" } else { "Edit points" },
                    cx,
                )
                .when(!busy, |btn| {
                    btn.on_click(cx.listener(move |s, _, _, cx| {
                        if editing_points {
                            s.cancel_vector_edit(cx);
                        } else {
                            s.begin_vector_node_edit(target, false, cx);
                        }
                    }))
                });
                let close_btn = crate::ui::dock_action(
                    "property-path-toggle-closed",
                    if is_closed { "Open path" } else { "Close path" },
                    cx,
                )
                .when(!busy, |btn| {
                    btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.toggle_vector_path_closed(target, cx);
                    }))
                });
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(edit_btn)
                        .child(close_btn),
                );
            }
            if hit.element.style.clip_path.is_some() {
                let t = crate::theme::tokens(cx);
                let rm_targets = targets.clone();
                let edit_clip = crate::ui::dock_action("property-clip-edit", "Edit clip", cx)
                    .when(!busy, |btn| {
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.begin_vector_node_edit(target, true, cx);
                        }))
                    });
                let rm_clip = div()
                    .id("property-clip-rm")
                    .tooltip(crate::ui::tip("Remove clip shape"))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.cancel_vector_edit(cx);
                            s.patch_style(&rm_targets, cx, |style| {
                                style.clip_path = None;
                            });
                        }))
                    });
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(edit_clip)
                        .child(rm_clip),
                );
            }
        }
        let has_layer_blur = hits.iter().any(|h| h.element.style.layer_blur > 0.001);
        let has_backdrop_blur = hits.iter().any(|h| h.element.style.backdrop_blur > 0.001);
        let max_extra_shadows = hits
            .iter()
            .map(|h| h.element.style.shadows.len())
            .max()
            .unwrap_or(0);
        let mut add_options: Vec<(&'static str, &'static str)> = Vec::new();
        if !stroke_active && stroke_kind != ElementKind::Line {
            add_options.push(("stroke", "Stroke"));
        }
        if max_extra_shadows < 16 {
            add_options.push(("drop", "Drop shadow"));
            add_options.push(("inner", "Inner shadow"));
        }
        if !has_layer_blur {
            add_options.push(("layer-blur", "Layer blur"));
        }
        if !has_backdrop_blur {
            add_options.push(("backdrop-blur", "Backdrop blur"));
        }
        if !committed_has_filter {
            add_options.push(("filter", "Filter"));
        }
        if !blend_active {
            add_options.push(("blend", "Blend"));
        }
        if !add_options.is_empty() {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let menu_open = self
                .cache
                .get("property:appearance-add-open")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            body = body.child(
                div().w_full().flex().child(
                    crate::ui::dock_action("property-appearance-add-toggle", "+ Add", cx)
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, _, _, cx| {
                                s.cache.insert(
                                    "property:appearance-add-open".into(),
                                    json!(!menu_open),
                                );
                                cx.notify();
                            }))
                        }),
                ),
            );
            if menu_open {
                let mut menu = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(crate::theme::SPACE_1))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised);
                for (action_id, label) in add_options {
                    let targets = targets.clone();
                    menu = menu.child(
                        div()
                            .id(SharedString::from(format!("property-appearance-add-{action_id}")))
                            .w_full()
                            .h(px(24.))
                            .px(px(crate::theme::SPACE_3))
                            .flex()
                            .items_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.text)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_muted))
                            .child(label)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, _, cx| {
                                    s.cache.remove("property:appearance-add-open");
                                    s.patch_style(&targets, cx, move |style| match action_id {
                                        "stroke" => {
                                            if style
                                                .stroke
                                                .color
                                                .as_deref()
                                                .is_none_or(|c| c.trim().is_empty())
                                            {
                                                style.stroke.color = Some("#111111".into());
                                            }
                                            if style.stroke.width <= 0.0 {
                                                style.stroke.width = 1.0;
                                            }
                                        }
                                        "drop" | "inner" => {
                                            let next = desegnos_core::ElementShadow {
                                                x: 0.0,
                                                y: if action_id == "drop" { 4.0 } else { 2.0 },
                                                blur: 12.0,
                                                spread: 0.0,
                                                inset: action_id == "inner",
                                                color: Some("#00000033".into()),
                                                color_style: None,
                                            };
                                            if style
                                                .shadow
                                                .color
                                                .as_deref()
                                                .is_none_or(|c| c.trim().is_empty())
                                            {
                                                style.shadow = next;
                                            } else if style.shadows.len() < 16 {
                                                style.shadows.push(next);
                                            }
                                        }
                                        "layer-blur" => {
                                            if style.layer_blur <= 0.001 {
                                                style.layer_blur = 4.0;
                                            }
                                        }
                                        "backdrop-blur" => {
                                            if style.backdrop_blur <= 0.001 {
                                                style.backdrop_blur = 12.0;
                                            }
                                        }
                                        "filter" => {
                                            if style.color_filter.is_none() {
                                                style.color_filter = Some(desegnos_core::ColorFilter {
                                                    kind: desegnos_core::ColorFilterKind::Grayscale,
                                                    strength: 1.0,
                                                });
                                            }
                                        }
                                        "blend" => {
                                            if style.blend_mode == desegnos_core::BlendMode::Normal {
                                                style.blend_mode = desegnos_core::BlendMode::Multiply;
                                            }
                                        }
                                        _ => {}
                                    });
                                }))
                            }),
                    );
                }
                body = body.child(menu);
            }
        }
        body
    }

    fn scroll_behaviour_menu_into_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.properties_scroll.scroll_to_bottom();
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = entity.update(cx, |s, cx| {
                s.properties_scroll.scroll_to_bottom();
                cx.notify();
            });
        });
    }

    fn behaviour_section(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        note: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let busy = self.properties_busy();
        let mut body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        if let Some(note) = note {
            body = body.child(note);
        }
        let Some(first) = hits.first() else {
            return body;
        };
        let page_id = first.page;
        let size_id = first.size;
        let targets: Vec<Hit> = hits
            .iter()
            .filter(|hit| (hit.page, hit.size) == (page_id, size_id))
            .cloned()
            .collect();
        let target_uuids: Vec<Uuid> = targets.iter().map(|h| h.element.id).collect();
        let target_id_strings: Vec<String> = target_uuids.iter().map(Uuid::to_string).collect();
        let size_width = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .map(|s| f64::from(s.width))
            .unwrap_or(1440.0);
        let current_code = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .and_then(|layout| layout.code.as_ref());
        let current_html = current_code.map(|c| c.html.as_str()).unwrap_or("");
        let current_css = current_code.map(|c| c.css.as_str()).unwrap_or("");
        let scope = self.authored_scope(page_id, size_id, current_html, current_css);

        let supports_link = single.is_some_and(|hit| {
            matches!(
                hit.element.kind,
                ElementKind::Text | ElementKind::Box | ElementKind::Button | ElementKind::Path { .. }
            )
        });
        let has_link = single.is_some_and(|hit| {
            hit.element
                .url
                .as_deref()
                .is_some_and(|url| !url.trim().is_empty())
        });

        let hover_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "hover",
        );
        let focus_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "focus",
        );
        let focus_visible_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "focus-visible",
        );
        let active_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "active",
        );
        let disabled_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "disabled",
        );
        let checked_decls = desegnos_core::read_state_declarations(
            current_html,
            current_css,
            first.element.id,
            "checked",
        );
        let mut control_caps =
            desegnos_core::element_html_control_capabilities(current_html, first.element.id);
        if hits.iter().any(|h| h.element.kind == ElementKind::Button) {
            control_caps.native_disabled = true;
        }
        let supports_disabled = control_caps.supports_disabled();
        let supports_checked = control_caps.supports_checked();
        let pseudo_decorations =
            desegnos_core::read_pseudo_decorations(current_html, current_css, first.element.id);
        let raw_hover_effect = cached_hover_effect(
            Some(scope),
            page_id,
            size_id,
            current_html,
            current_css,
            first.element.id,
        );
        let transition_css = desegnos_core::resolve_element_css_property_for_width(
            current_html,
            current_css,
            first.element.id,
            "transition",
            size_width,
        )
        .filter(|v| !is_neutralized_css_value(v));
        let (raw_anim_preset, raw_anim_dur, raw_anim_delay, raw_anim_loop) =
            cached_animation_spec(
                Some(scope),
                page_id,
                size_id,
                current_html,
                current_css,
                first.element.id,
            );
        let authored_anim_css = desegnos_core::resolve_element_css_property_for_width(
            current_html,
            current_css,
            first.element.id,
            "animation",
            size_width,
        )
        .filter(|v| !is_neutralized_css_value(v));
        let (anim_name, anim_dur, anim_delay, anim_easing, anim_loop) =
            if raw_anim_preset != "none" {
                let parsed_easing = authored_anim_css
                    .as_deref()
                    .map(|raw| parse_animation_fields(raw).3)
                    .unwrap_or("ease-in-out");
                (
                    format!("desegnos-{raw_anim_preset}"),
                    raw_anim_dur,
                    raw_anim_delay,
                    parsed_easing,
                    raw_anim_loop,
                )
            } else if let Some(raw) = authored_anim_css.as_deref() {
                parse_animation_fields(raw)
            } else {
                (String::new(), 1.2, 0.0, "ease", true)
            };
        let anim_preset = if raw_anim_preset != "none" {
            raw_anim_preset
        } else if authored_anim_css.is_some() {
            "custom"
        } else {
            "none"
        };

        let expanded = self
            .cache
            .get("property:behaviour-open")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let active_hover_summary = state_override_summary(&hover_decls);
        let active_focus_summary = state_override_summary(&focus_decls);
        let active_focus_visible_summary = state_override_summary(&focus_visible_decls);
        let active_active_summary = state_override_summary(&active_decls);
        let active_disabled_summary = state_override_summary(&disabled_decls);
        let active_checked_summary = state_override_summary(&checked_decls);

        let link_configured = supports_link && (has_link || expanded.as_deref() == Some("link"));
        let hover_configured = !active_hover_summary.is_empty()
            || raw_hover_effect != "none"
            || !pseudo_decorations.is_empty()
            || expanded.as_deref() == Some("hover");
        let focus_configured =
            !active_focus_summary.is_empty() || expanded.as_deref() == Some("focus");
        let focus_visible_configured = !active_focus_visible_summary.is_empty()
            || expanded.as_deref() == Some("focus-visible");
        let active_configured =
            !active_active_summary.is_empty() || expanded.as_deref() == Some("active");
        let disabled_configured = supports_disabled
            && (!active_disabled_summary.is_empty() || expanded.as_deref() == Some("disabled"));
        let checked_configured = supports_checked
            && (!active_checked_summary.is_empty() || expanded.as_deref() == Some("checked"));
        let transition_configured =
            transition_css.is_some() || expanded.as_deref() == Some("transition");
        let anim_configured =
            anim_preset != "none" || expanded.as_deref() == Some("animation");

        let behaviour_header =
            |id: &'static str,
             label: &'static str,
             summary: String,
             is_open: bool,
             on_toggle: Box<dyn Fn(&mut AppView, &ClickEvent, &mut Window, &mut Context<AppView>)>,
             on_remove: Box<dyn Fn(&mut AppView, &ClickEvent, &mut Window, &mut Context<AppView>)>,
             cx: &mut Context<Self>|
             -> Div {
                let t = crate::theme::tokens(cx);
                let mut hdr = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_1));
                let mut toggle_btn = div()
                    .id(SharedString::from(format!("property-behaviour-toggle-{id}")))
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .px(px(crate::theme::SPACE_2))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if is_open { t.accent } else { t.border })
                    .bg(if is_open {
                        t.selected
                    } else {
                        t.surface_raised
                    })
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(icon(
                                if is_open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                11.,
                                if is_open { t.accent_ink } else { t.muted },
                            ))
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                                    .text_color(if is_open { t.accent_ink } else { t.text })
                                    .child(label),
                            ),
                    );
                if !summary.is_empty() {
                    toggle_btn = toggle_btn.child(
                        div()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(summary),
                    );
                }
                toggle_btn = toggle_btn.when(!busy, |btn| btn.on_click(cx.listener(on_toggle)));
                let rm_btn = div()
                    .id(SharedString::from(format!("property-behaviour-rm-{id}")))
                    .tooltip(crate::ui::tip(format!("Remove {label}")))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| btn.on_click(cx.listener(on_remove)));
                hdr = hdr.child(toggle_btn).child(rm_btn);
                hdr
            };

        if link_configured && let Some(hit) = single {
            let is_open = expanded.as_deref() == Some("link");
            let summary = hit
                .element
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .unwrap_or("Not set")
                .to_owned();
            let target = hit.clone();
            let hdr = behaviour_header(
                "link",
                "Link",
                summary,
                is_open,
                Box::new(move |s, _, _, cx| {
                    s.web_preview_css = None;
                    if is_open {
                        s.cache.remove("property:behaviour-open");
                    } else {
                        s.cache.insert("property:behaviour-open".into(), json!("link"));
                    }
                    cx.notify();
                }),
                Box::new(move |s, _, _, cx| {
                    if s.cache.get("property:behaviour-open").and_then(Value::as_str) == Some("link") {
                        s.cache.remove("property:behaviour-open");
                    }
                    s.patch_targets(std::slice::from_ref(&target), cx, |h| ElementPatch {
                        id: h.element.id,
                        url: Some(None),
                        ..Default::default()
                    });
                }),
                cx,
            );
            body = body.child(hdr);
            if is_open {
                body = body.child(
                    div()
                        .w_full()
                        .pl(px(crate::theme::SPACE_3))
                        .child(self.link_section(hit, window, cx)),
                );
            }
        }

        for (state_id, state_label, configured, decls, summary) in [
            ("hover", "Hover", hover_configured, &hover_decls, active_hover_summary),
            ("focus", "Focus", focus_configured, &focus_decls, active_focus_summary),
            (
                "focus-visible",
                "Focus Visible",
                focus_visible_configured,
                &focus_visible_decls,
                active_focus_visible_summary,
            ),
            ("active", "Pressed", active_configured, &active_decls, active_active_summary),
            (
                "disabled",
                "Disabled",
                disabled_configured,
                &disabled_decls,
                active_disabled_summary,
            ),
            (
                "checked",
                "Checked",
                checked_configured,
                &checked_decls,
                active_checked_summary,
            ),
        ] {
            if !configured {
                continue;
            }
            let is_open = expanded.as_deref() == Some(state_id);
            let toggle_uuids = target_uuids.clone();
            let rm_targets = targets.clone();
            let rm_decls: Vec<String> = decls
                .iter()
                .filter(|(_, v)| !is_neutralized_css_value(v))
                .map(|(k, _)| k.clone())
                .collect();
            let hdr = behaviour_header(
                state_id,
                state_label,
                summary,
                is_open,
                Box::new(move |s, _, _, cx| {
                    if is_open {
                        s.cache.remove("property:behaviour-open");
                        s.web_preview_css = None;
                    } else {
                        s.cache
                            .insert("property:behaviour-open".into(), json!(state_id));
                        let code = s.code_for_layout(page_id, size_id);
                        s.web_preview_css = super::property_behaviour::build_state_preview_css(
                            &code.html,
                            &code.css,
                            &toggle_uuids,
                            state_id,
                        )
                        .map(|css| ((page_id, size_id), css));
                    }
                    cx.notify();
                }),
                Box::new(move |s, _, _, cx| {
                    if s.cache
                        .get("property:behaviour-open")
                        .and_then(Value::as_str)
                        == Some(state_id)
                    {
                        s.cache.remove("property:behaviour-open");
                        s.web_preview_css = None;
                    }
                    let mut code = s.code_for_layout(page_id, size_id);
                    for target in &rm_targets {
                        if state_id == "hover" {
                            code.css = desegnos_core::patch_hover_effect(
                                &code.css,
                                &target.element.id.to_string(),
                                "none",
                            );
                        }
                        let mut caps = desegnos_core::element_html_control_capabilities(
                            &code.html,
                            target.element.id,
                        );
                        if target.element.kind == ElementKind::Button {
                            caps.native_disabled = true;
                        }
                        let suffix = caps.selector_suffix(state_id);
                        for prop in &rm_decls {
                            let neutral = neutral_value_for_state_prop(prop, &target.element.style);
                            code.css = remove_state_override_css_with_suffix(
                                &code.html,
                                &code.css,
                                target.element.id,
                                state_id,
                                suffix,
                                prop,
                                &neutral,
                            );
                        }
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }),
                cx,
            );
            body = body.child(hdr);
            if is_open {
                let pseudos = if state_id == "hover" {
                    pseudo_decorations.as_slice()
                } else {
                    &[]
                };
                body = body.child(
                    div()
                        .w_full()
                        .pl(px(crate::theme::SPACE_3))
                        .child(self.render_behaviour_state_overrides(
                            page_id,
                            size_id,
                            &targets,
                            state_id,
                            decls,
                            pseudos,
                            window,
                            cx,
                        )),
                );
            }
        }

        if transition_configured {
            let is_open = expanded.as_deref() == Some("transition");
            let raw_transition = transition_css.clone();
            let transition_entries = raw_transition
                .as_deref()
                .map(split_top_level_commas)
                .unwrap_or_default();
            let multi_entry_transition = transition_entries.len() > 1;
            let custom_easing = raw_transition
                .as_deref()
                .and_then(parse_transition_custom_easing);
            let (tr_prop, tr_dur, tr_easing) = raw_transition
                .as_deref()
                .map(parse_transition_fields)
                .unwrap_or(("all", 0.2, "ease"));
            let apply_transition = {
                let target_uuids = target_uuids.clone();
                Rc::new(
                    move |s: &mut AppView,
                          value: Option<String>,
                          cx: &mut Context<AppView>| {
                        let mut code = s.code_for_layout(page_id, size_id);
                        let mut single_patch: Option<(String, Option<String>)> = None;
                        for id in &target_uuids {
                            let (next_css, sel_id, decl_val) = match value.as_deref() {
                                Some(val) => apply_base_css_override(
                                    &code.html,
                                    &code.css,
                                    *id,
                                    "transition",
                                    size_width,
                                    val,
                                ),
                                None => remove_base_css_override(
                                    &code.html,
                                    &code.css,
                                    *id,
                                    "transition",
                                    size_width,
                                    "none",
                                ),
                            };
                            code.css = next_css;
                            single_patch = Some((sel_id, decl_val));
                        }
                        let has_code = s
                            .session
                            .project()
                            .page(page_id)
                            .ok()
                            .and_then(|p| p.size(size_id))
                            .is_some_and(|sz| sz.code.is_some());
                        if target_uuids.len() == 1
                            && has_code
                            && let Some((selector_id, decl_val)) = single_patch
                        {
                            let mut declarations = BTreeMap::new();
                            declarations.insert("transition".into(), decl_val);
                            s.execute(
                                Command::PatchLayoutCss {
                                    page_id,
                                    size_id,
                                    selector_id,
                                    breakpoint_max_width: None,
                                    declarations,
                                },
                                cx,
                            );
                        } else {
                            s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                        }
                    },
                )
            };
            let summary = if multi_entry_transition {
                format!("{} transitions", transition_entries.len())
            } else if let Some(custom) = &custom_easing {
                format!("{}s {custom}", (tr_dur * 100.0).round() / 100.0)
            } else {
                format!("{}s {tr_easing}", (tr_dur * 100.0).round() / 100.0)
            };
            let rm_tr = apply_transition.clone();
            let hdr = behaviour_header(
                "transition",
                "Transition",
                summary,
                is_open,
                Box::new(move |s, _, _, cx| {
                    s.web_preview_css = None;
                    if is_open {
                        s.cache.remove("property:behaviour-open");
                    } else {
                        s.cache
                            .insert("property:behaviour-open".into(), json!("transition"));
                    }
                    cx.notify();
                }),
                Box::new(move |s, _, _, cx| {
                    if s.cache
                        .get("property:behaviour-open")
                        .and_then(Value::as_str)
                        == Some("transition")
                    {
                        s.cache.remove("property:behaviour-open");
                    }
                    rm_tr(s, None, cx);
                }),
                cx,
            );
            body = body.child(hdr);
            if is_open {
                let dur_field = self.field_number(
                    "property-css-transition-dur",
                    NumberFieldPrefix::Label("Duration", None),
                    Some("s"),
                    Some(tr_dur),
                    "0.2",
                    {
                        let apply_transition = apply_transition.clone();
                        let raw_transition = raw_transition.clone();
                        move |s, text, cx| {
                            let Some(dur) = bounded(text, 0.05, 10.0) else {
                                return;
                            };
                            let next = match raw_transition.as_deref() {
                                Some(raw) => replace_transition_duration_in_raw(raw, dur),
                                None => format_transition_declaration(tr_prop, dur, tr_easing),
                            };
                            apply_transition(s, Some(next), cx);
                        }
                    },
                    FieldRule::number(Some(0.05), Some(10.0)),
                    window,
                    cx,
                );
                let mut tr_group = div()
                    .w_full()
                    .pl(px(crate::theme::SPACE_3))
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW));
                if !multi_entry_transition {
                    let prop_select = self.field_select(
                        LabeledText {
                            key: "property-css-transition-prop",
                            label: "Property",
                            value: Some(tr_prop),
                            placeholder: "All",
                        },
                        &[
                            ("all", "All"),
                            ("transform", "Transform"),
                            ("opacity", "Opacity"),
                            ("colors", "Colours"),
                        ],
                        {
                            let apply_transition = apply_transition.clone();
                            let custom_easing = custom_easing.clone();
                            move |s, value, cx| {
                                let easing_str = custom_easing.as_deref().unwrap_or(tr_easing);
                                apply_transition(
                                    s,
                                    Some(format_transition_declaration(value, tr_dur, easing_str)),
                                    cx,
                                );
                            }
                        },
                        window,
                        cx,
                    );
                    let easing_options: &[(&str, &str)] = if custom_easing.is_some() {
                        &[
                            ("custom", "Custom"),
                            ("ease", "Ease"),
                            ("ease-in", "Ease in"),
                            ("ease-out", "Ease out"),
                            ("ease-in-out", "Ease in-out"),
                            ("linear", "Linear"),
                        ]
                    } else {
                        &[
                            ("ease", "Ease"),
                            ("ease-in", "Ease in"),
                            ("ease-out", "Ease out"),
                            ("ease-in-out", "Ease in-out"),
                            ("linear", "Linear"),
                        ]
                    };
                    let easing_select = self.field_select(
                        LabeledText {
                            key: "property-css-transition-easing",
                            label: "Easing",
                            value: Some(if custom_easing.is_some() {
                                "custom"
                            } else {
                                tr_easing
                            }),
                            placeholder: "Ease",
                        },
                        easing_options,
                        {
                            let apply_transition = apply_transition.clone();
                            let raw_transition = raw_transition.clone();
                            move |s, value, cx| {
                                if value == "custom" {
                                    return;
                                }
                                let next = match raw_transition.as_deref() {
                                    Some(raw) => replace_transition_easing_in_raw(raw, value),
                                    None => format_transition_declaration(tr_prop, tr_dur, value),
                                };
                                apply_transition(s, Some(next), cx);
                            }
                        },
                        window,
                        cx,
                    );
                    tr_group = tr_group
                        .child(prop_select)
                        .child(dur_field)
                        .child(easing_select);
                } else {
                    tr_group = tr_group.child(dur_field);
                }
                if multi_entry_transition || custom_easing.is_some() {
                    tr_group = tr_group.child(
                        div().w_full().flex().child(
                            crate::ui::dock_action("property-transition-custom-css", "Edit CSS", cx)
                                .on_click(cx.listener(|s, _, window, cx| {
                                    s.open_code_css_for_selection(window, cx);
                                })),
                        ),
                    );
                }
                body = body.child(tr_group);
            }
        }

        if anim_configured {
            let is_open = expanded.as_deref() == Some("animation");
            let apply_anim = {
                let targets = targets.clone();
                let custom_name = anim_name.clone();
                Rc::new(
                    move |s: &mut AppView,
                          preset: &str,
                          dur: f64,
                          delay: f64,
                          easing: &str,
                          loop_forever: bool,
                          cx: &mut Context<AppView>| {
                        s.web_preview_css = None;
                        let mut code = s.code_for_layout(page_id, size_id);
                        let decl_val = if preset == "none" {
                            None
                        } else if preset == "custom" {
                            let name = if custom_name.trim().is_empty() {
                                "desegnos-float"
                            } else {
                                custom_name.as_str()
                            };
                            Some(format_animation_declaration(
                                name,
                                dur,
                                delay,
                                easing,
                                loop_forever,
                            ))
                        } else {
                            code.css =
                                desegnos_core::ensure_animation_keyframes(&code.css, preset);
                            Some(format_animation_declaration(
                                &format!("desegnos-{preset}"),
                                dur,
                                delay,
                                easing,
                                loop_forever,
                            ))
                        };
                        for target in &targets {
                            let mut decls = BTreeMap::new();
                            decls.insert("animation".into(), decl_val.clone());
                            code.css = desegnos_core::patch_managed_css(
                                &code.css,
                                &target.element.id.to_string(),
                                None,
                                &decls,
                            );
                        }
                        s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                    },
                )
            };
            let summary = match anim_preset {
                "none" => "Choose preset".to_owned(),
                "bounce" => "Bounce".to_owned(),
                "float" => "Float".to_owned(),
                "pulse" => "Pulse".to_owned(),
                "spin" => "Spin".to_owned(),
                "fade-in" => "Fade in".to_owned(),
                "slide-up" => "Slide up".to_owned(),
                _ => "Custom".to_owned(),
            };
            let rm_anim = apply_anim.clone();
            let hdr = behaviour_header(
                "animation",
                "Keyframes",
                summary,
                is_open,
                Box::new(move |s, _, _, cx| {
                    s.web_preview_css = None;
                    if is_open {
                        s.cache.remove("property:behaviour-open");
                    } else {
                        s.cache
                            .insert("property:behaviour-open".into(), json!("animation"));
                    }
                    cx.notify();
                }),
                Box::new(move |s, _, _, cx| {
                    if s.cache
                        .get("property:behaviour-open")
                        .and_then(Value::as_str)
                        == Some("animation")
                    {
                        s.cache.remove("property:behaviour-open");
                    }
                    rm_anim(s, "none", anim_dur, anim_delay, anim_easing, anim_loop, cx);
                }),
                cx,
            );
            body = body.child(hdr);
            if is_open {
                let anim_options: &[(&str, &str)] = if anim_preset == "custom" {
                    &[
                        ("none", "None"),
                        ("bounce", "Bounce"),
                        ("float", "Float"),
                        ("pulse", "Pulse"),
                        ("spin", "Spin"),
                        ("fade-in", "Fade in"),
                        ("slide-up", "Slide up"),
                        ("custom", "Custom"),
                    ]
                } else {
                    &[
                        ("none", "None"),
                        ("bounce", "Bounce"),
                        ("float", "Float"),
                        ("pulse", "Pulse"),
                        ("spin", "Spin"),
                        ("fade-in", "Fade in"),
                        ("slide-up", "Slide up"),
                    ]
                };
                let anim_select = self.field_select(
                    LabeledText {
                        key: "property-css-animation",
                        label: "Preset",
                        value: Some(anim_preset),
                        placeholder: "None",
                    },
                    anim_options,
                    {
                        let apply_anim = apply_anim.clone();
                        move |s, value, cx| {
                            let default_loop = !matches!(value, "fade-in" | "slide-up");
                            apply_anim(
                                s,
                                value,
                                anim_dur,
                                anim_delay,
                                anim_easing,
                                default_loop,
                                cx,
                            );
                        }
                    },
                    window,
                    cx,
                );
                let anim_row = div()
                    .id("property-css-animation-row")
                    .w_full()
                    .on_hover({
                        let target_ids = target_id_strings.clone();
                        let preset = raw_anim_preset.to_owned();
                        cx.listener(move |s, hovered: &bool, _, cx| {
                            if *hovered && preset != "none" {
                                s.web_preview_css = desegnos_core::animation_preview_css(
                                    &target_ids,
                                    &preset,
                                    anim_dur,
                                    0.0,
                                    anim_loop,
                                )
                                .map(|css| ((page_id, size_id), css));
                                cx.notify();
                            } else if !*hovered
                                && s.web_preview_css
                                    .as_ref()
                                    .is_some_and(|(layout, _)| *layout == (page_id, size_id))
                            {
                                s.web_preview_css = None;
                                cx.notify();
                            }
                        })
                    })
                    .child(anim_select);
                let mut anim_group = div()
                    .w_full()
                    .pl(px(crate::theme::SPACE_3))
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW))
                    .child(anim_row);
                if anim_preset != "none" {
                    let dur_field = self.field_number(
                        "property-css-animation-dur",
                        NumberFieldPrefix::Label("Duration", None),
                        Some("s"),
                        Some(anim_dur),
                        "1.2",
                        {
                            let apply_anim = apply_anim.clone();
                            let preset = anim_preset.to_owned();
                            move |s, text, cx| {
                                let Some(dur) = bounded(text, 0.1, 20.0) else {
                                    return;
                                };
                                apply_anim(s, &preset, dur, anim_delay, anim_easing, anim_loop, cx);
                            }
                        },
                        FieldRule::number(Some(0.1), Some(20.0)),
                        window,
                        cx,
                    );
                    let delay_field = self.field_number(
                        "property-css-animation-delay",
                        NumberFieldPrefix::Label("Delay", None),
                        Some("s"),
                        Some(anim_delay),
                        "0",
                        {
                            let apply_anim = apply_anim.clone();
                            let preset = anim_preset.to_owned();
                            move |s, text, cx| {
                                let Some(delay) = bounded(text, 0.0, 20.0) else {
                                    return;
                                };
                                apply_anim(s, &preset, anim_dur, delay, anim_easing, anim_loop, cx);
                            }
                        },
                        FieldRule::number(Some(0.0), Some(20.0)),
                        window,
                        cx,
                    );
                    let easing_select = self.field_select(
                        LabeledText {
                            key: "property-css-animation-easing",
                            label: "Easing",
                            value: Some(anim_easing),
                            placeholder: "Ease",
                        },
                        &[
                            ("ease", "Ease"),
                            ("ease-in", "Ease in"),
                            ("ease-out", "Ease out"),
                            ("ease-in-out", "Ease in-out"),
                            ("linear", "Linear"),
                        ],
                        {
                            let apply_anim = apply_anim.clone();
                            let preset = anim_preset.to_owned();
                            move |s, value, cx| {
                                apply_anim(s, &preset, anim_dur, anim_delay, value, anim_loop, cx);
                            }
                        },
                        window,
                        cx,
                    );
                    let loop_choice = self.field_choice(
                        "property-css-animation-loop",
                        "",
                        Some(if anim_loop { "loop" } else { "once" }),
                        &[("once", "Once"), ("loop", "Loop")],
                        {
                            let apply_anim = apply_anim.clone();
                            let preset = anim_preset.to_owned();
                            move |s, value, cx| {
                                apply_anim(
                                    s,
                                    &preset,
                                    anim_dur,
                                    anim_delay,
                                    anim_easing,
                                    value == "loop",
                                    cx,
                                );
                            }
                        },
                        cx,
                    );
                    anim_group = anim_group
                        .child(dur_field)
                        .child(delay_field)
                        .child(easing_select)
                        .child(loop_choice);
                }
                body = body.child(anim_group);
            }
        }

        let menu_open = self
            .cache
            .get("property:behaviour-add-open")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let menu_focus = self.behaviour_menu_focus.clone();
        body = body.child(
            div().w_full().flex().child(
                crate::ui::dock_action("property-behaviour-add-toggle", "+ Add behaviour", cx)
                    .when(!busy, |btn| {
                        let menu_focus = menu_focus.clone();
                        btn.on_click(cx.listener(move |s, _, window, cx| {
                            let next = !menu_open;
                            s.cache.insert("property:behaviour-add-open".into(), json!(next));
                            s.cache.remove("property:behaviour-menu-path");
                            s.cache.insert("property:behaviour-menu-index".into(), json!(0));
                            if next {
                                window.focus(&menu_focus);
                                s.scroll_behaviour_menu_into_view(window, cx);
                            }
                            cx.notify();
                        }))
                    }),
            ),
        );
        if menu_open {
            let path: Vec<String> = self
                .cache
                .get("property:behaviour-menu-path")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            #[derive(Clone)]
            enum BehMenuAction {
                Submenu(Vec<&'static str>),
                OpenBehaviour(&'static str),
                AddTransition,
                AddStateChange(&'static str, &'static str),
                CustomCss,
            }
            let state_decls_for = |st: &str| -> &BTreeMap<String, String> {
                match st {
                    "hover" => &hover_decls,
                    "focus" => &focus_decls,
                    "focus-visible" => &focus_visible_decls,
                    "active" => &active_decls,
                    "disabled" => &disabled_decls,
                    _ => &checked_decls,
                }
            };
            let (back_label, items): (Option<&'static str>, Vec<(&'static str, &'static str, bool, BehMenuAction)>) =
                match path.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                    [] => {
                        let mut root_items = vec![
                            ("states", "States", true, BehMenuAction::Submenu(vec!["states"])),
                            ("motion", "Motion", true, BehMenuAction::Submenu(vec!["motion"])),
                        ];
                        if supports_link {
                            root_items.push((
                                "actions",
                                "Actions",
                                true,
                                BehMenuAction::Submenu(vec!["actions"]),
                            ));
                        }
                        root_items.push((
                            "custom-css",
                            "Custom CSS",
                            false,
                            BehMenuAction::CustomCss,
                        ));
                        (None, root_items)
                    }
                    ["states"] => {
                        let mut state_items = vec![
                            ("hover", "Hover", true, BehMenuAction::Submenu(vec!["states", "hover"])),
                            ("focus", "Focus", true, BehMenuAction::Submenu(vec!["states", "focus"])),
                            (
                                "focus-visible",
                                "Focus Visible",
                                true,
                                BehMenuAction::Submenu(vec!["states", "focus-visible"]),
                            ),
                            ("active", "Pressed", true, BehMenuAction::Submenu(vec!["states", "active"])),
                        ];
                        if supports_disabled {
                            state_items.push((
                                "disabled",
                                "Disabled",
                                true,
                                BehMenuAction::Submenu(vec!["states", "disabled"]),
                            ));
                        }
                        if supports_checked {
                            state_items.push((
                                "checked",
                                "Checked",
                                true,
                                BehMenuAction::Submenu(vec!["states", "checked"]),
                            ));
                        }
                        (Some("States"), state_items)
                    }
                    ["states", st] => {
                        let state_static: &'static str = match *st {
                            "hover" => "hover",
                            "focus" => "focus",
                            "focus-visible" => "focus-visible",
                            "active" => "active",
                            "disabled" => "disabled",
                            _ => "checked",
                        };
                        let heading = match state_static {
                            "hover" => "Hover",
                            "focus" => "Focus",
                            "focus-visible" => "Focus Visible",
                            "active" => "Pressed",
                            "disabled" => "Disabled",
                            _ => "Checked",
                        };
                        let decls = state_decls_for(state_static);
                        let (scale_pct, move_x, move_y) = parse_state_transform(decls);
                        let mut change_items = Vec::new();
                        if !decls
                            .get("background-color")
                            .or_else(|| decls.get("background"))
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "fill",
                                "Fill Colour",
                                false,
                                BehMenuAction::AddStateChange(state_static, "fill"),
                            ));
                        }
                        if !decls
                            .get("color")
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "text",
                                "Text Colour",
                                false,
                                BehMenuAction::AddStateChange(state_static, "text"),
                            ));
                        }
                        if !decls
                            .get("border-color")
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "border",
                                "Border Colour",
                                false,
                                BehMenuAction::AddStateChange(state_static, "border"),
                            ));
                        }
                        if !decls
                            .get("outline")
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "outline",
                                "Outline",
                                false,
                                BehMenuAction::AddStateChange(state_static, "outline"),
                            ));
                        }
                        if scale_pct.is_none() {
                            change_items.push((
                                "scale",
                                "Scale",
                                false,
                                BehMenuAction::AddStateChange(state_static, "scale"),
                            ));
                        }
                        if move_x.is_none() {
                            change_items.push((
                                "move-x",
                                "Move X",
                                false,
                                BehMenuAction::AddStateChange(state_static, "move-x"),
                            ));
                        }
                        if move_y.is_none() {
                            change_items.push((
                                "move-y",
                                "Move Y",
                                false,
                                BehMenuAction::AddStateChange(state_static, "move-y"),
                            ));
                        }
                        if !decls
                            .get("opacity")
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "opacity",
                                "Opacity",
                                false,
                                BehMenuAction::AddStateChange(state_static, "opacity"),
                            ));
                        }
                        if !decls
                            .get("box-shadow")
                            .is_some_and(|v| !is_neutralized_css_value(v))
                        {
                            change_items.push((
                                "shadow",
                                "Shadow",
                                false,
                                BehMenuAction::AddStateChange(state_static, "shadow"),
                            ));
                        }
                        (Some(heading), change_items)
                    }
                    ["motion"] => {
                        let mut motion_items = Vec::new();
                        if !transition_configured {
                            motion_items.push((
                                "transition",
                                "Transition",
                                false,
                                BehMenuAction::AddTransition,
                            ));
                        }
                        if !anim_configured {
                            motion_items.push((
                                "keyframes",
                                "Keyframes",
                                false,
                                BehMenuAction::OpenBehaviour("animation"),
                            ));
                        }
                        if motion_items.is_empty() {
                            motion_items.push((
                                "custom-css",
                                "Custom CSS",
                                false,
                                BehMenuAction::CustomCss,
                            ));
                        }
                        (Some("Motion"), motion_items)
                    }
                    ["actions"] => {
                        let mut action_items = Vec::new();
                        if supports_link && !link_configured {
                            action_items.push((
                                "link",
                                "Link",
                                false,
                                BehMenuAction::OpenBehaviour("link"),
                            ));
                        }
                        if action_items.is_empty() {
                            action_items.push((
                                "custom-css",
                                "Custom CSS",
                                false,
                                BehMenuAction::CustomCss,
                            ));
                        }
                        (Some("Actions"), action_items)
                    }
                    _ => (None, Vec::new()),
                };

            let item_count = items.len();
            let active_idx = self
                .cache
                .get("property:behaviour-menu-index")
                .and_then(Value::as_u64)
                .map(|i| (i as usize).min(item_count.saturating_sub(1)))
                .unwrap_or(0);

            let run_action = {
                let target_uuids = target_uuids.clone();
                Rc::new(
                    move |s: &mut AppView,
                          action: BehMenuAction,
                          window: &mut Window,
                          cx: &mut Context<AppView>| {
                        match action {
                            BehMenuAction::Submenu(next_path) => {
                                s.cache.insert(
                                    "property:behaviour-menu-path".into(),
                                    json!(next_path),
                                );
                                s.cache.insert("property:behaviour-menu-index".into(), json!(0));
                                s.scroll_behaviour_menu_into_view(window, cx);
                                cx.notify();
                            }
                            BehMenuAction::OpenBehaviour(beh_id) => {
                                s.cache.remove("property:behaviour-add-open");
                                s.cache.remove("property:behaviour-menu-path");
                                s.cache.insert("property:behaviour-open".into(), json!(beh_id));
                                s.web_preview_css = None;
                                cx.notify();
                            }
                            BehMenuAction::AddTransition => {
                                s.cache.remove("property:behaviour-add-open");
                                s.cache.remove("property:behaviour-menu-path");
                                s.cache
                                    .insert("property:behaviour-open".into(), json!("transition"));
                                s.web_preview_css = None;
                                let val = format_transition_declaration("all", 0.2, "ease");
                                let mut code = s.code_for_layout(page_id, size_id);
                                let mut single_patch: Option<(String, Option<String>)> = None;
                                for id in &target_uuids {
                                    let (next_css, sel_id, decl_val) = apply_base_css_override(
                                        &code.html,
                                        &code.css,
                                        *id,
                                        "transition",
                                        size_width,
                                        &val,
                                    );
                                    code.css = next_css;
                                    single_patch = Some((sel_id, decl_val));
                                }
                                let has_code = s
                                    .session
                                    .project()
                                    .page(page_id)
                                    .ok()
                                    .and_then(|p| p.size(size_id))
                                    .is_some_and(|sz| sz.code.is_some());
                                if target_uuids.len() == 1
                                    && has_code
                                    && let Some((selector_id, decl_val)) = single_patch
                                {
                                    let mut declarations = BTreeMap::new();
                                    declarations.insert("transition".into(), decl_val);
                                    s.execute(
                                        Command::PatchLayoutCss {
                                            page_id,
                                            size_id,
                                            selector_id,
                                            breakpoint_max_width: None,
                                            declarations,
                                        },
                                        cx,
                                    );
                                } else {
                                    s.execute(
                                        Command::SetLayoutCode { page_id, size_id, code },
                                        cx,
                                    );
                                }
                            }
                            BehMenuAction::AddStateChange(state_id, change_id) => {
                                s.cache.remove("property:behaviour-add-open");
                                s.cache.remove("property:behaviour-menu-path");
                                s.cache
                                    .insert("property:behaviour-open".into(), json!(state_id));
                                let code_now = s.code_for_layout(page_id, size_id);
                                let cur_decls = target_uuids
                                    .first()
                                    .map(|id| {
                                        desegnos_core::read_state_declarations(
                                            &code_now.html,
                                            &code_now.css,
                                            *id,
                                            state_id,
                                        )
                                    })
                                    .unwrap_or_default();
                                let (sc, mx, my) = parse_state_transform(&cur_decls);
                                let (prop, raw_val): (&str, Option<String>) = match change_id {
                                    "fill" => ("background-color", Some("#1d4ed8".into())),
                                    "text" => ("color", Some("#ffffff".into())),
                                    "border" => ("border-color", Some("#2563eb".into())),
                                    "outline" => ("outline", Some("2px solid #2563eb".into())),
                                    "scale" => (
                                        "transform",
                                        format_state_transform(Some(105.0), mx, my),
                                    ),
                                    "move-x" => (
                                        "transform",
                                        format_state_transform(sc, Some(4.0), my),
                                    ),
                                    "move-y" => (
                                        "transform",
                                        format_state_transform(sc, mx, Some(-2.0)),
                                    ),
                                    "opacity" => ("opacity", Some("0.85".into())),
                                    "shadow" => (
                                        "box-shadow",
                                        Some("0 8px 24px rgba(0, 0, 0, 0.18)".into()),
                                    ),
                                    _ => return,
                                };
                                let important_val = raw_val
                                    .as_deref()
                                    .map(super::property_behaviour::ensure_important);
                                let mut preview_code = code_now;
                                let mut first_selector: Option<String> = None;
                                for id in &target_uuids {
                                    let mut caps =
                                        desegnos_core::element_html_control_capabilities(
                                            &preview_code.html,
                                            *id,
                                        );
                                    if s.session
                                        .project()
                                        .element(*id)
                                        .is_some_and(|(_, el)| el.kind == ElementKind::Button)
                                    {
                                        caps.native_disabled = true;
                                    }
                                    let selector =
                                        format!("{id}{}", caps.selector_suffix(state_id));
                                    if first_selector.is_none() {
                                        first_selector = Some(selector.clone());
                                    }
                                    let mut patch = BTreeMap::new();
                                    patch.insert(prop.to_owned(), important_val.clone());
                                    preview_code.css = desegnos_core::patch_managed_css(
                                        &preview_code.css,
                                        &selector,
                                        None,
                                        &patch,
                                    );
                                }
                                s.web_preview_css =
                                    super::property_behaviour::build_state_preview_css(
                                        &preview_code.html,
                                        &preview_code.css,
                                        &target_uuids,
                                        state_id,
                                    )
                                    .map(|css| ((page_id, size_id), css));
                                let has_code = s
                                    .session
                                    .project()
                                    .page(page_id)
                                    .ok()
                                    .and_then(|p| p.size(size_id))
                                    .is_some_and(|sz| sz.code.is_some());
                                if target_uuids.len() == 1
                                    && has_code
                                    && let Some(selector_id) = first_selector
                                {
                                    let mut declarations = BTreeMap::new();
                                    declarations.insert(prop.to_owned(), important_val);
                                    s.execute(
                                        Command::PatchLayoutCss {
                                            page_id,
                                            size_id,
                                            selector_id,
                                            breakpoint_max_width: None,
                                            declarations,
                                        },
                                        cx,
                                    );
                                } else {
                                    s.execute(
                                        Command::SetLayoutCode {
                                            page_id,
                                            size_id,
                                            code: preview_code,
                                        },
                                        cx,
                                    );
                                }
                            }
                            BehMenuAction::CustomCss => {
                                s.cache.remove("property:behaviour-add-open");
                                s.cache.remove("property:behaviour-menu-path");
                                s.open_code_css_for_selection(window, cx);
                            }
                        }
                    },
                )
            };

            let key_items: Vec<BehMenuAction> =
                items.iter().map(|(_, _, _, act)| act.clone()).collect();
            let key_path = path.clone();
            let key_run = run_action.clone();
            let mut menu = div()
                .id("property-behaviour-menu")
                .track_focus(&self.behaviour_menu_focus)
                .w_full()
                .flex()
                .flex_col()
                .p(px(crate::theme::SPACE_1))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "down" => {
                            if !key_items.is_empty() {
                                let next = (active_idx + 1) % key_items.len();
                                s.cache
                                    .insert("property:behaviour-menu-index".into(), json!(next));
                                s.scroll_behaviour_menu_into_view(window, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }
                        "up" => {
                            if !key_items.is_empty() {
                                let next = if active_idx == 0 {
                                    key_items.len() - 1
                                } else {
                                    active_idx - 1
                                };
                                s.cache
                                    .insert("property:behaviour-menu-index".into(), json!(next));
                                s.scroll_behaviour_menu_into_view(window, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }
                        "right" | "enter" => {
                            if let Some(action) = key_items.get(active_idx).cloned() {
                                cx.stop_propagation();
                                key_run(s, action, window, cx);
                            }
                        }
                        "left" => {
                            cx.stop_propagation();
                            if key_path.is_empty() {
                                s.cache.remove("property:behaviour-add-open");
                                window.focus(&s.focus);
                            } else {
                                let mut parent = key_path.clone();
                                parent.pop();
                                s.cache
                                    .insert("property:behaviour-menu-path".into(), json!(parent));
                                s.cache.insert("property:behaviour-menu-index".into(), json!(0));
                                s.scroll_behaviour_menu_into_view(window, cx);
                            }
                            cx.notify();
                        }
                        "escape" => {
                            cx.stop_propagation();
                            s.cache.remove("property:behaviour-add-open");
                            s.cache.remove("property:behaviour-menu-path");
                            window.focus(&s.focus);
                            cx.notify();
                        }
                        _ => {}
                    }
                }));

            if let Some(heading) = back_label {
                let mut parent = path.clone();
                parent.pop();
                menu = menu.child(
                    div()
                        .id("property-behaviour-menu-back")
                        .w_full()
                        .h(px(24.))
                        .px(px(crate::theme::SPACE_2))
                        .mb(px(crate::theme::SPACE_1))
                        .border_b_1()
                        .border_color(t.border_soft)
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_2))
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .text_color(t.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.surface_muted))
                        .child(icon("chevron-left", 10., t.muted))
                        .child(heading)
                        .on_click(cx.listener(move |s, _, window, cx| {
                            s.cache
                                .insert("property:behaviour-menu-path".into(), json!(parent));
                            s.cache.insert("property:behaviour-menu-index".into(), json!(0));
                            s.scroll_behaviour_menu_into_view(window, cx);
                            cx.notify();
                        })),
                );
            }

            for (idx, (item_id, label, has_sub, action)) in items.into_iter().enumerate() {
                let run = run_action.clone();
                let highlighted = idx == active_idx;
                let mut row = div()
                    .id(SharedString::from(format!("property-behaviour-add-{item_id}")))
                    .w_full()
                    .h(px(24.))
                    .px(px(crate::theme::SPACE_3))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .when(highlighted, |d| d.bg(t.surface_muted))
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(label);
                if has_sub {
                    row = row.child(icon("chevron-right", 10., t.muted));
                }
                row = row.when(!busy, |btn| {
                    btn.on_click(cx.listener(move |s, _, window, cx| {
                        run(s, action.clone(), window, cx);
                    }))
                });
                menu = menu.child(row);
            }
            body = body.child(menu);
        }
        body
    }

    #[allow(clippy::too_many_arguments)]
    fn render_behaviour_state_overrides(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        targets: &[Hit],
        state: &'static str,
        decls: &BTreeMap<String, String>,
        pseudo_decorations: &[desegnos_core::PseudoDecoration],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let busy = self.properties_busy();
        let mut group = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        let target_ids: Vec<Uuid> = targets.iter().map(|hit| hit.element.id).collect();
        let patch_state_prop = {
            let target_ids = target_ids.clone();
            Rc::new(
                move |s: &mut AppView,
                      prop: &str,
                      value: Option<String>,
                      cx: &mut Context<AppView>| {
                    let mut code = s.code_for_layout(page_id, size_id);
                    let important_value = value
                        .as_deref()
                        .map(super::property_behaviour::ensure_important);
                    let mut added_transition = false;
                    let mut first_selector: Option<String> = None;
                    for id in &target_ids {
                        let mut caps =
                            desegnos_core::element_html_control_capabilities(&code.html, *id);
                        if s.session
                            .project()
                            .element(*id)
                            .is_some_and(|(_, el)| el.kind == ElementKind::Button)
                        {
                            caps.native_disabled = true;
                        }
                        let selector = format!("{id}{}", caps.selector_suffix(state));
                        if first_selector.is_none() {
                            first_selector = Some(selector.clone());
                        }
                        let mut patch = BTreeMap::new();
                        patch.insert(prop.to_owned(), important_value.clone());
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &selector,
                            None,
                            &patch,
                        );
                        if state == "hover"
                            && matches!(prop, "transform" | "opacity")
                            && value.is_some()
                        {
                            let base_decls =
                                desegnos_core::read_managed_css(&code.css, &id.to_string(), None);
                            let layout_width = s
                                .session
                                .project()
                                .page(page_id)
                                .ok()
                                .and_then(|p| p.size(size_id))
                                .map(|sz| f64::from(sz.width))
                                .unwrap_or(1440.0);
                            let has_transition = base_decls.contains_key("transition")
                                || base_decls.contains_key("transition-property")
                                || desegnos_core::resolve_element_css_property_for_width(
                                    &code.html,
                                    &code.css,
                                    *id,
                                    "transition",
                                    layout_width,
                                )
                                .is_some()
                                || desegnos_core::resolve_element_css_property_for_width(
                                    &code.html,
                                    &code.css,
                                    *id,
                                    "transition-property",
                                    layout_width,
                                )
                                .is_some();
                            if !has_transition {
                                let mut tr = BTreeMap::new();
                                tr.insert(
                                    "transition".into(),
                                    Some("transform 0.2s ease, opacity 0.2s ease".into()),
                                );
                                code.css = desegnos_core::patch_managed_css(
                                    &code.css,
                                    &id.to_string(),
                                    None,
                                    &tr,
                                );
                                added_transition = true;
                            }
                        }
                    }
                    s.web_preview_css = super::property_behaviour::build_state_preview_css(
                        &code.html,
                        &code.css,
                        &target_ids,
                        state,
                    )
                    .map(|css| ((page_id, size_id), css));
                    let has_code = s
                        .session
                        .project()
                        .page(page_id)
                        .ok()
                        .and_then(|p| p.size(size_id))
                        .is_some_and(|sz| sz.code.is_some());
                    if target_ids.len() == 1
                        && !added_transition
                        && has_code
                        && let Some(selector_id) = first_selector
                    {
                        let mut declarations = BTreeMap::new();
                        declarations.insert(prop.to_owned(), important_value);
                        s.execute(
                            Command::PatchLayoutCss {
                                page_id,
                                size_id,
                                selector_id,
                                breakpoint_max_width: None,
                                declarations,
                            },
                            cx,
                        );
                    } else {
                        s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                    }
                },
            )
        };
        let remove_state_prop = {
            let targets = targets.to_vec();
            let target_ids = target_ids.clone();
            Rc::new(
                move |s: &mut AppView, prop: &str, cx: &mut Context<AppView>| {
                    let mut code = s.code_for_layout(page_id, size_id);
                    let mut single_patch: Option<(String, Option<String>)> = None;
                    for hit in &targets {
                        let mut caps = desegnos_core::element_html_control_capabilities(
                            &code.html,
                            hit.element.id,
                        );
                        if hit.element.kind == ElementKind::Button {
                            caps.native_disabled = true;
                        }
                        let selector = format!("{}{}", hit.element.id, caps.selector_suffix(state));
                        let had_managed = desegnos_core::read_managed_css(&code.css, &selector, None)
                            .get(prop)
                            .is_some_and(|v| !is_neutralized_css_value(v));
                        let neutral = neutral_value_for_state_prop(prop, &hit.element.style);
                        let mut remove_patch = BTreeMap::new();
                        remove_patch.insert(prop.to_owned(), None);
                        let after_remove =
                            desegnos_core::patch_managed_css(&code.css, &selector, None, &remove_patch);
                        if had_managed {
                            code.css = after_remove;
                            single_patch = Some((selector, None));
                            continue;
                        }
                        let remaining = desegnos_core::read_state_declarations(
                            &code.html,
                            &after_remove,
                            hit.element.id,
                            state,
                        );
                        if remaining
                            .get(prop)
                            .is_some_and(|val| !is_neutralized_css_value(val))
                        {
                            let val = super::property_behaviour::ensure_important(&neutral);
                            let mut neutral_patch = BTreeMap::new();
                            neutral_patch.insert(prop.to_owned(), Some(val.clone()));
                            code.css = desegnos_core::patch_managed_css(
                                &after_remove,
                                &selector,
                                None,
                                &neutral_patch,
                            );
                            single_patch = Some((selector, Some(val)));
                        } else {
                            code.css = after_remove;
                            single_patch = Some((selector, None));
                        }
                    }
                    s.web_preview_css = super::property_behaviour::build_state_preview_css(
                        &code.html,
                        &code.css,
                        &target_ids,
                        state,
                    )
                    .map(|css| ((page_id, size_id), css));
                    let has_code = s
                        .session
                        .project()
                        .page(page_id)
                        .ok()
                        .and_then(|p| p.size(size_id))
                        .is_some_and(|sz| sz.code.is_some());
                    if targets.len() == 1
                        && has_code
                        && let Some((selector_id, decl_val)) = single_patch
                    {
                        let mut declarations = BTreeMap::new();
                        declarations.insert(prop.to_owned(), decl_val);
                        s.execute(
                            Command::PatchLayoutCss {
                                page_id,
                                size_id,
                                selector_id,
                                breakpoint_max_width: None,
                                declarations,
                            },
                            cx,
                        );
                    } else {
                        s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                    }
                },
            )
        };
        let with_remove = |row: Div,
                           rm_id: String,
                           tooltip: &'static str,
                           on_rm: Box<
                               dyn Fn(&mut AppView, &ClickEvent, &mut Window, &mut Context<AppView>),
                           >,
                           cx: &mut Context<Self>|
         -> Div {
            let t = crate::theme::tokens(cx);
            let rm_btn = div()
                .id(SharedString::from(rm_id))
                .tooltip(crate::ui::tip(tooltip))
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_muted))
                .child(icon("close", 10., t.muted))
                .when(!busy, |btn| btn.on_click(cx.listener(on_rm)));
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w(px(0.)).child(row))
                .child(rm_btn)
        };

        let (fill_val, text_val, border_val) = {
            let colours = &self.session.project().styles.colours;
            let resolve = |raw: Option<&str>| -> Option<String> {
                let value = raw?.trim();
                if is_neutralized_css_value(value) {
                    return None;
                }
                let clean = value.strip_suffix("!important").unwrap_or(value).trim();
                if let Some(id_str) = clean
                    .strip_prefix("var(--colour-")
                    .and_then(|rest| rest.strip_suffix(')'))
                    && let Ok(id) = Uuid::parse_str(id_str.trim())
                    && let Some(style) = colours.iter().find(|c| c.id == id)
                {
                    return Some(style.value.clone());
                }
                Some(clean.to_owned())
            };
            (
                resolve(
                    decls
                        .get("background-color")
                        .or_else(|| decls.get("background"))
                        .map(String::as_str),
                ),
                resolve(decls.get("color").map(String::as_str)),
                resolve(decls.get("border-color").map(String::as_str)),
            )
        };

        if let Some(fill_color) = fill_val.as_deref() {
            let fill_field = self.colour_field_preview(
                &format!("property-effect-{state}-fill"),
                "Fill",
                Some(fill_color),
                false,
                "#2563eb",
                true,
                "effect-state-fill",
                {
                    let patch = patch_state_prop.clone();
                    move |s, value, pinned_id, cx| {
                        let effective = pinned_id
                            .map(|id| format!("var(--colour-{id})"))
                            .or(value);
                        patch(s, "background-color", effective, cx)
                    }
                },
                |_, _| None,
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                crate::ui::property_row("Fill", None, fill_field, px(124.), cx),
                format!("property-state-{state}-rm-fill"),
                "Remove fill override",
                Box::new(move |s, _, _, cx| rm(s, "background-color", cx)),
                cx,
            ));
        }

        if let Some(text_color) = text_val.as_deref() {
            let text_field = self.colour_field_preview(
                &format!("property-effect-{state}-text"),
                "Text",
                Some(text_color),
                false,
                "#111111",
                true,
                "effect-state-text",
                {
                    let patch = patch_state_prop.clone();
                    move |s, value, pinned_id, cx| {
                        let effective = pinned_id
                            .map(|id| format!("var(--colour-{id})"))
                            .or(value);
                        patch(s, "color", effective, cx)
                    }
                },
                |_, _| None,
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                crate::ui::property_row("Text", None, text_field, px(124.), cx),
                format!("property-state-{state}-rm-text"),
                "Remove text colour override",
                Box::new(move |s, _, _, cx| rm(s, "color", cx)),
                cx,
            ));
        }

        if let Some(border_color) = border_val.as_deref() {
            let border_field = self.colour_field_preview(
                &format!("property-effect-{state}-border"),
                "Border",
                Some(border_color),
                false,
                "#2563eb",
                true,
                "effect-state-border",
                {
                    let patch = patch_state_prop.clone();
                    move |s, value, pinned_id, cx| {
                        let effective = pinned_id
                            .map(|id| format!("var(--colour-{id})"))
                            .or(value);
                        patch(s, "border-color", effective, cx)
                    }
                },
                |_, _| None,
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                crate::ui::property_row("Border", None, border_field, px(124.), cx),
                format!("property-state-{state}-rm-border"),
                "Remove border colour override",
                Box::new(move |s, _, _, cx| rm(s, "border-color", cx)),
                cx,
            ));
        }

        let outline_val = decls
            .get("outline")
            .and_then(|v| parse_outline_colour(v));
        if let Some(outline_color) = outline_val.as_deref() {
            let outline_field = self.colour_field_preview(
                &format!("property-effect-{state}-outline"),
                "Outline",
                Some(outline_color),
                false,
                "#2563eb",
                true,
                "effect-state-outline",
                {
                    let patch = patch_state_prop.clone();
                    move |s, value, pinned_id, cx| {
                        let effective = pinned_id
                            .map(|id| format!("2px solid var(--colour-{id})"))
                            .or_else(|| value.map(|c| format!("2px solid {c}")));
                        patch(s, "outline", effective, cx)
                    }
                },
                |_, _| None,
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                crate::ui::property_row("Outline", None, outline_field, px(124.), cx),
                format!("property-state-{state}-rm-outline"),
                "Remove outline override",
                Box::new(move |s, _, _, cx| rm(s, "outline", cx)),
                cx,
            ));
        }

        let opacity_pct = decls
            .get("opacity")
            .filter(|v| !is_neutralized_css_value(v))
            .and_then(|v| {
                v.trim()
                    .strip_suffix("!important")
                    .unwrap_or(v.trim())
                    .trim()
                    .parse::<f64>()
                    .ok()
            })
            .map(|v| (v.clamp(0.0, 1.0) * 100.0).round());
        if opacity_pct.is_some() {
            let opacity_field = self.field_number(
                &format!("property-effect-{state}-opacity"),
                NumberFieldPrefix::Label("Opacity", None),
                Some("%"),
                opacity_pct,
                "100",
                {
                    let patch = patch_state_prop.clone();
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            patch(s, "opacity", None, cx);
                            return;
                        }
                        let Some(pct) = bounded(trimmed, 0.0, 100.0) else {
                            return;
                        };
                        patch(s, "opacity", Some(format!("{:.2}", pct / 100.0)), cx);
                    }
                },
                FieldRule::number(Some(0.0), Some(100.0)),
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                opacity_field,
                format!("property-state-{state}-rm-opacity"),
                "Remove opacity override",
                Box::new(move |s, _, _, cx| rm(s, "opacity", cx)),
                cx,
            ));
        }

        let (scale_pct, move_x, move_y) = parse_state_transform(decls);
        if scale_pct.is_some() {
            let scale_field = self.field_number(
                &format!("property-effect-{state}-scale"),
                NumberFieldPrefix::Label("Scale", None),
                Some("%"),
                scale_pct,
                "100",
                {
                    let patch = patch_state_prop.clone();
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        let next_scale = if trimmed.is_empty() {
                            None
                        } else {
                            let Some(pct) = bounded(trimmed, 10.0, 300.0) else {
                                return;
                            };
                            Some(pct)
                        };
                        patch(
                            s,
                            "transform",
                            format_state_transform(next_scale, move_x, move_y),
                            cx,
                        );
                    }
                },
                FieldRule::number(Some(10.0), Some(300.0)),
                window,
                cx,
            );
            let patch = patch_state_prop.clone();
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                scale_field,
                format!("property-state-{state}-rm-scale"),
                "Remove scale override",
                Box::new(move |s, _, _, cx| {
                    if let Some(remaining_transform) = format_state_transform(None, move_x, move_y) {
                        patch(s, "transform", Some(remaining_transform), cx);
                    } else {
                        rm(s, "transform", cx);
                    }
                }),
                cx,
            ));
        }

        if move_x.is_some() {
            let move_x_field = self.field_number(
                &format!("property-effect-{state}-move-x"),
                NumberFieldPrefix::Label("Move X", None),
                Some("px"),
                move_x,
                "0",
                {
                    let patch = patch_state_prop.clone();
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        let next_x = if trimmed.is_empty() {
                            None
                        } else {
                            let Some(v) = bounded(trimmed, -500.0, 500.0) else {
                                return;
                            };
                            Some(v)
                        };
                        patch(
                            s,
                            "transform",
                            format_state_transform(scale_pct, next_x, move_y),
                            cx,
                        );
                    }
                },
                FieldRule::number(Some(-500.0), Some(500.0)),
                window,
                cx,
            );
            let patch = patch_state_prop.clone();
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                move_x_field,
                format!("property-state-{state}-rm-move-x"),
                "Remove Move X override",
                Box::new(move |s, _, _, cx| {
                    if let Some(remaining_transform) =
                        format_state_transform(scale_pct, None, move_y)
                    {
                        patch(s, "transform", Some(remaining_transform), cx);
                    } else {
                        rm(s, "transform", cx);
                    }
                }),
                cx,
            ));
        }

        if move_y.is_some() {
            let move_y_field = self.field_number(
                &format!("property-effect-{state}-move-y"),
                NumberFieldPrefix::Label("Move Y", None),
                Some("px"),
                move_y,
                "0",
                {
                    let patch = patch_state_prop.clone();
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        let next_y = if trimmed.is_empty() {
                            None
                        } else {
                            let Some(v) = bounded(trimmed, -500.0, 500.0) else {
                                return;
                            };
                            Some(v)
                        };
                        patch(
                            s,
                            "transform",
                            format_state_transform(scale_pct, move_x, next_y),
                            cx,
                        );
                    }
                },
                FieldRule::number(Some(-500.0), Some(500.0)),
                window,
                cx,
            );
            let patch = patch_state_prop.clone();
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                move_y_field,
                format!("property-state-{state}-rm-move-y"),
                "Remove Move Y override",
                Box::new(move |s, _, _, cx| {
                    if let Some(remaining_transform) =
                        format_state_transform(scale_pct, move_x, None)
                    {
                        patch(s, "transform", Some(remaining_transform), cx);
                    } else {
                        rm(s, "transform", cx);
                    }
                }),
                cx,
            ));
        }

        let has_shadow = decls
            .get("box-shadow")
            .is_some_and(|v| !is_neutralized_css_value(v));
        if has_shadow {
            let raw_shadow = decls
                .get("box-shadow")
                .map(|v| v.trim().strip_suffix("!important").unwrap_or(v.trim()).trim());
            let shadow_preset = match raw_shadow {
                Some("0 2px 6px rgba(0, 0, 0, 0.12)") => "subtle",
                Some("0 8px 24px rgba(0, 0, 0, 0.18)") => "medium",
                Some("0 14px 32px rgba(0, 0, 0, 0.24)") => "elevated",
                _ => "medium",
            };
            let shadow_key = format!("property-state-{state}-shadow");
            let shadow_select = self.field_select(
                LabeledText {
                    key: &shadow_key,
                    label: "Shadow",
                    value: Some(shadow_preset),
                    placeholder: "Medium",
                },
                &[
                    ("subtle", "Subtle"),
                    ("medium", "Medium"),
                    ("elevated", "Elevated"),
                ],
                {
                    let patch = patch_state_prop.clone();
                    move |s, value, cx| {
                        let next = match value {
                            "subtle" => Some("0 2px 6px rgba(0, 0, 0, 0.12)".to_owned()),
                            "elevated" => Some("0 14px 32px rgba(0, 0, 0, 0.24)".to_owned()),
                            _ => Some("0 8px 24px rgba(0, 0, 0, 0.18)".to_owned()),
                        };
                        patch(s, "box-shadow", next, cx);
                    }
                },
                window,
                cx,
            );
            let rm = remove_state_prop.clone();
            group = group.child(with_remove(
                div().w_full().child(shadow_select),
                format!("property-state-{state}-rm-shadow"),
                "Remove shadow override",
                Box::new(move |s, _, _, cx| rm(s, "box-shadow", cx)),
                cx,
            ));
        }

        let multiple_pseudos = pseudo_decorations.len() > 1;
        for decoration in pseudo_decorations {
            let label = match (decoration.hover_triggered, multiple_pseudos) {
                (true, false) => "Hover line".to_owned(),
                (false, false) => "Decorative line".to_owned(),
                (true, true) => format!("Hover line ({})", decoration.pseudo),
                (false, true) => format!("Decorative line ({})", decoration.pseudo),
            };
            let pseudo = decoration.pseudo;
            let enabled = decoration.enabled;
            let targets = targets.to_vec();
            let toggle = crate::ui::switch(
                format!("property-effect-pseudo-{pseudo}"),
                enabled,
                false,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                let mut code = s.code_for_layout(page_id, size_id);
                for target in &targets {
                    code.css = desegnos_core::patch_pseudo_decoration_enabled(
                        &code.css,
                        target.element.id,
                        pseudo,
                        !enabled,
                    );
                }
                s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
            }));
            group = group.child(crate::ui::property_row(
                &label,
                None,
                div().flex().justify_end().child(toggle),
                px(124.),
                cx,
            ));
        }

        let mut add_changes: Vec<(&'static str, &'static str)> = Vec::new();
        if fill_val.is_none() {
            add_changes.push(("fill", "Fill Colour"));
        }
        if text_val.is_none() {
            add_changes.push(("text", "Text Colour"));
        }
        if border_val.is_none() {
            add_changes.push(("border", "Border Colour"));
        }
        if outline_val.is_none() {
            add_changes.push(("outline", "Outline"));
        }
        if scale_pct.is_none() {
            add_changes.push(("scale", "Scale"));
        }
        if move_x.is_none() {
            add_changes.push(("move-x", "Move X"));
        }
        if move_y.is_none() {
            add_changes.push(("move-y", "Move Y"));
        }
        if opacity_pct.is_none() {
            add_changes.push(("opacity", "Opacity"));
        }
        if !has_shadow {
            add_changes.push(("shadow", "Shadow"));
        }
        if !add_changes.is_empty() {
            let menu_key = format!("property:state-add-open-{state}");
            let menu_open = self
                .cache
                .get(&menu_key)
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let toggle_key = menu_key.clone();
            group = group.child(
                div().w_full().flex().child(
                    crate::ui::dock_action(
                        format!("property-state-{state}-add-toggle"),
                        "+ Add change",
                        cx,
                    )
                    .when(!busy, |btn| {
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.cache.insert(toggle_key.clone(), json!(!menu_open));
                            cx.notify();
                        }))
                    }),
                ),
            );
            if menu_open {
                let mut menu = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(crate::theme::SPACE_1))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised);
                for (change_id, label) in add_changes {
                    let patch = patch_state_prop.clone();
                    let close_key = menu_key.clone();
                    menu = menu.child(
                        div()
                            .id(SharedString::from(format!(
                                "property-state-{state}-add-{change_id}"
                            )))
                            .w_full()
                            .h(px(24.))
                            .px(px(crate::theme::SPACE_3))
                            .flex()
                            .items_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.text)
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_muted))
                            .child(label)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, _, cx| {
                                    s.cache.remove(&close_key);
                                    match change_id {
                                        "fill" => {
                                            patch(s, "background-color", Some("#1d4ed8".into()), cx)
                                        }
                                        "text" => patch(s, "color", Some("#ffffff".into()), cx),
                                        "border" => {
                                            patch(s, "border-color", Some("#2563eb".into()), cx)
                                        }
                                        "outline" => {
                                            patch(s, "outline", Some("2px solid #2563eb".into()), cx)
                                        }
                                        "scale" => patch(
                                            s,
                                            "transform",
                                            format_state_transform(Some(105.0), move_x, move_y),
                                            cx,
                                        ),
                                        "move-x" => patch(
                                            s,
                                            "transform",
                                            format_state_transform(scale_pct, Some(4.0), move_y),
                                            cx,
                                        ),
                                        "move-y" => patch(
                                            s,
                                            "transform",
                                            format_state_transform(scale_pct, move_x, Some(-2.0)),
                                            cx,
                                        ),
                                        "opacity" => patch(s, "opacity", Some("0.85".into()), cx),
                                        "shadow" => patch(
                                            s,
                                            "box-shadow",
                                            Some("0 8px 24px rgba(0, 0, 0, 0.18)".into()),
                                            cx,
                                        ),
                                        _ => {}
                                    }
                                }))
                            }),
                    );
                }
                group = group.child(menu);
            }
        }
        group
    }

    fn content_section(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        kind: &ElementKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        if *kind == ElementKind::Image
            && let Some(hit) = single
        {
            let t = crate::theme::tokens(cx);
            let instance_overrides = self.linked_instance_overrides(hit);
            let source = instance_overrides
                .as_ref()
                .and_then(|ov| ov.image)
                .map(|id| self.picture_name(id))
                .unwrap_or_else(|| {
                    hit.element
                        .meta
                        .image_source
                        .as_deref()
                        .filter(|path| !path.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            hit.element
                                .image
                                .map(|id| self.picture_name(id))
                                .unwrap_or_default()
                        })
                });
            let mut field = div()
                .id("property-image-source")
                .flex_1()
                .min_w(px(0.))
                .h(px(crate::theme::PROPS_FIELD))
                .px(px(crate::theme::SPACE_3))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2));
            if let Some(id) = hit.element.image
                && let Some(image) = self.picture_thumbnail(id, cx)
            {
                field = field.child(
                    div()
                        .flex_none()
                        .w(px(18.))
                        .h(px(18.))
                        .rounded(px(crate::theme::RADIUS_XS))
                        .border_1()
                        .border_color(t.border)
                        .overflow_hidden()
                        .child(img(image).size_full().object_fit(ObjectFit::Cover)),
                );
            }
            if !source.is_empty() {
                field = field.tooltip(crate::ui::tip(source.clone()));
            }
            field = field.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(if source.is_empty() { t.muted } else { t.text })
                    .child(if source.is_empty() { "None".into() } else { source }),
            );
            let replace_target = instance_overrides.is_some().then(|| hit.clone());
            let control = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(field)
                .child(self.property_action(
                    crate::ui::dock_action("property-replace-picture", "Replace", cx),
                    move |s, cx| {
                        if let Some(target) = &replace_target {
                            s.replace_instance_image_override(target.clone(), cx);
                        } else {
                            s.replace_image(cx);
                        }
                    },
                    cx,
                ));
            let file_row = crate::ui::property_row("File", None, control, px(124.), cx);
            body = body.child(if let Some(overrides) = instance_overrides {
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(Self::override_dot(overrides.image.is_some(), cx))
                    .child(div().flex_1().min_w_0().child(file_row))
            } else {
                file_row
            });
            let alt_target = hit.clone();
            let alt_value = hit.element.meta.alt_text.clone().unwrap_or_default();
            body = body.child(self.field_labeled_text(
                LabeledText {
                    key: "property-image-alt",
                    label: "Alt text",
                    value: Some(&alt_value),
                    placeholder: "Describe image",
                },
                move |s: &mut AppView, text: &str, cx| {
                    let next = (!text.is_empty()).then(|| text.to_owned());
                    if alt_target.element.meta.alt_text == next {
                        return;
                    }
                    s.execute(
                        Command::UpdateElementSemantics {
                            page_id: alt_target.page,
                            size_id: alt_target.size,
                            element_id: alt_target.element.id,
                            html_tag: None,
                            alt_text: Some(next),
                            link_new_tab: None,
                        },
                        cx,
                    );
                },
                window,
                cx,
            ));
            body = body.child(self.image_framing_section(hits, window, cx));
        }
        if *kind == ElementKind::Embed
            && let Some(hit) = single
        {
            let target = hit.clone();
            body = body.child(self.project_page_select(
                "property-embed-page",
                "Embed page…",
                hit.element.url.as_deref(),
                move |s: &mut AppView, path: Option<String>, cx| {
                    s.patch_targets(std::slice::from_ref(&target), cx, move |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            url: Some(path.clone()),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            ));
        }
        let media = matches!(
            kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        );
        if media {
            let embed = *kind == ElementKind::Embed;
            let link_kind = *kind == ElementKind::Link;
            let url = shared(hits, |e| e.url.clone());
            body = body.child(self.field_labeled_text(
                LabeledText {
                    key: "property-address",
                    label: "Address",
                    value: url.as_ref().and_then(|url| url.as_deref()),
                    placeholder: if link_kind {
                        "https://…, /page, #section, mailto:…"
                    } else {
                        "https://…"
                    },
                },
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let text = text.trim();
                        let valid = if embed {
                            valid_embed_address(text)
                        } else if link_kind {
                            !text.is_empty() && valid_link(text)
                        } else {
                            limits::valid_http_url(text)
                        };
                        if !valid {
                            s.error = Some(
                                if embed {
                                    "Enter an http(s) address or a boundary path starting with /."
                                } else if link_kind {
                                    "Enter an http(s) address, /path, #anchor, mailto:, or tel: link."
                                } else {
                                    "Enter an http or https address without credentials."
                                }
                                .into(),
                            );
                            cx.notify();
                            return;
                        }
                        let url = Some((!text.is_empty()).then(|| text.to_owned()));
                        s.patch_targets(&targets, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            url: url.clone(),
                            ..Default::default()
                        });
                    }
                },
                window,
                cx,
            ));
            if link_kind && let Some(hit) = single {
                let new_tab = hit.element.meta.link_new_tab;
                let page_id = hit.page;
                let size_id = hit.size;
                let element_id = hit.element.id;
                body = body.child(
                    crate::ui::check_row("property-content-link-new-tab", "Open in new tab", new_tab, cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.execute(
                                Command::UpdateElementSemantics {
                                    page_id,
                                    size_id,
                                    element_id,
                                    html_tag: None,
                                    alt_text: None,
                                    link_new_tab: Some(!new_tab),
                                },
                                cx,
                            );
                        })),
                );
            }
        }
        body
    }

    fn code_section(&mut self, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let language = match &hit.element.kind {
            ElementKind::Code { language, .. } => language.clone(),
            _ => String::new(),
        };
        let source = match &hit.element.kind {
            ElementKind::Code { source, .. } => source.clone(),
            _ => String::new(),
        };
        let target = hit.clone();
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: "property-code-language",
                label: "Language",
                value: Some(&language),
                placeholder: "Language",
            },
            move |s: &mut AppView, text: &str, cx| {
                let language = text.trim();
                if language.is_empty() {
                    return;
                }
                s.patch_targets(std::slice::from_ref(&target), cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        language: Some(language.to_owned()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        let target = hit.clone();
        body = body.child(self.code_field(
            "property-code",
            &language,
            &source,
            move |s: &mut AppView, text: &str, cx| {
                s.patch_targets(std::slice::from_ref(&target), cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        source: Some(text.to_owned()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        body
    }

    fn append_active_effects(
        &mut self,
        mut body: Div,
        hits: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let busy = self.properties_busy();
        let t = crate::theme::tokens(cx);
        let primary_active = hits.iter().any(|hit| {
            hit.element
                .style
                .shadow
                .color
                .as_deref()
                .is_some_and(|c| !c.trim().is_empty())
        });
        let extra_count = hits
            .iter()
            .map(|hit| hit.element.style.shadows.len())
            .max()
            .unwrap_or(0);
        if primary_active || extra_count > 0 {
            let shadow_tokens = self.session.project().styles.tokens.shadows.clone();
            if let Some(row) = self.css_token_picker(
                "property-shadow-token",
                "Shadow token",
                "box-shadow",
                &shadow_tokens,
                hits,
                window,
                cx,
            ) {
                body = body.child(row);
            }
        }

        let mut shadow_slots: Vec<Option<usize>> = Vec::new();
        if primary_active {
            shadow_slots.push(None);
        }
        for idx in 0..extra_count {
            shadow_slots.push(Some(idx));
        }

        for (display_idx, slot) in shadow_slots.into_iter().enumerate() {
            let shadow = shared(hits, move |e| match slot {
                None => Some(e.style.shadow.clone()),
                Some(idx) => e.style.shadows.get(idx).cloned(),
            })
            .flatten();
            let is_inset = shadow.as_ref().is_some_and(|s| s.inset);
            let colour = shadow.as_ref().and_then(|s| s.color.clone());
            let mut header = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .pt(px(crate::theme::SPACE_1))
                .border_t_1()
                .border_color(t.border);
            header = header.child(
                div()
                    .id(SharedString::from(format!("property-shadow-kind-{display_idx}")))
                    .h(px(20.))
                    .px(px(crate::theme::SPACE_2))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.text)
                    .cursor_pointer()
                    .tooltip(crate::ui::tip("Toggle Drop / Inner shadow"))
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(if is_inset { "Inner shadow" } else { "Drop shadow" })
                    .when(!busy, |btn| {
                        let targets = targets.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.patch_style(&targets, cx, move |style| match slot {
                                None => style.shadow.inset = !style.shadow.inset,
                                Some(idx) => {
                                    if let Some(entry) = style.shadows.get_mut(idx) {
                                        entry.inset = !entry.inset;
                                    }
                                }
                            });
                        }))
                    }),
            );
            header = header.child(
                div()
                    .id(SharedString::from(format!("property-shadow-rm-{display_idx}")))
                    .tooltip(crate::ui::tip("Remove shadow"))
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        let targets = targets.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            let clears_authored_shadow = targets.iter().all(|hit| {
                                let stored = s
                                    .hit_for_target((hit.page, hit.element.id, hit.size))
                                    .map(|live| &live.element.style);
                                stored.is_some_and(|st| st.shadow.color.is_none() && st.shadows.is_empty())
                            });
                            if clears_authored_shadow {
                                s.patch_authored_css_property_per_target(
                                    &targets,
                                    "box-shadow",
                                    |_s, hit| {
                                        let mut remaining: Vec<&desegnos_core::ElementShadow> = Vec::new();
                                        if slot.is_some()
                                            && hit
                                                .element
                                                .style
                                                .shadow
                                                .color
                                                .as_deref()
                                                .is_some_and(|c| !c.trim().is_empty())
                                        {
                                            remaining.push(&hit.element.style.shadow);
                                        }
                                        for (idx, extra) in hit.element.style.shadows.iter().enumerate() {
                                            if slot != Some(idx)
                                                && extra
                                                    .color
                                                    .as_deref()
                                                    .is_some_and(|c| !c.trim().is_empty())
                                            {
                                                remaining.push(extra);
                                            }
                                        }
                                        if remaining.is_empty() {
                                            "none".to_owned()
                                        } else {
                                            remaining
                                                .into_iter()
                                                .filter_map(|sh| {
                                                    let color = sh.color.as_deref()?;
                                                    let inset = if sh.inset { "inset " } else { "" };
                                                    Some(format!(
                                                        "{inset}{}px {}px {}px {}px {color}",
                                                        sh.x, sh.y, sh.blur, sh.spread
                                                    ))
                                                })
                                                .collect::<Vec<_>>()
                                                .join(", ")
                                        }
                                    },
                                    cx,
                                );
                            } else {
                                s.patch_style(&targets, cx, move |style| match slot {
                                    None => {
                                        if let Some(first) = style.shadows.first().cloned() {
                                            style.shadow = first;
                                            style.shadows.remove(0);
                                        } else {
                                            style.shadow.color = None;
                                        }
                                    }
                                    Some(idx) => {
                                        if idx < style.shadows.len() {
                                            style.shadows.remove(idx);
                                        }
                                    }
                                });
                            }
                        }))
                    }),
            );
            body = body.child(header);
            let colour_key = format!("property-shadow-{display_idx}-colour");
            let swatch = self.colour_field_preview(
                &colour_key,
                "Shadow colour",
                colour.as_deref(),
                shadow.is_none(),
                "#00000033",
                true,
                "shadow",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, value: Option<String>, pinned_id: Option<Uuid>, cx| {
                        s.patch_style(&targets, cx, move |style| match slot {
                            None => {
                                style.shadow.color = value.clone();
                                style.shadow.color_style = pinned_id;
                            }
                            Some(idx) => {
                                if let Some(entry) = style.shadows.get_mut(idx) {
                                    entry.color = value.clone();
                                    entry.color_style = pinned_id;
                                }
                            }
                        });
                    }
                },
                {
                    let targets = targets.clone();
                    move |s: &AppView, value: Option<String>| {
                        s.preview_style_patch(&targets, move |style| match slot {
                            None => style.shadow.color = value.clone(),
                            Some(idx) => {
                                if let Some(entry) = style.shadows.get_mut(idx) {
                                    entry.color = value.clone();
                                }
                            }
                        })
                    }
                },
                window,
                cx,
            );
            body = body.child(crate::ui::property_row("Colour", None, swatch, px(124.), cx));
            let mut offset = div()
                .grid()
                .grid_cols(2)
                .gap(px(crate::theme::PROPS_ROW))
                .w_full();
            for (key, prefix, value, axis) in [
                ("x", "X", shadow.as_ref().map(|s| s.x), 0usize),
                ("y", "Y", shadow.as_ref().map(|s| s.y), 1),
                ("blur", "Blur", shadow.as_ref().map(|s| s.blur), 2),
                ("spread", "Spread", shadow.as_ref().map(|s| s.spread), 3),
            ] {
                let field_key = format!("property-shadow-{display_idx}-{key}");
                offset = offset.child(self.field_number(
                    &field_key,
                    prefix,
                    Some("px"),
                    value,
                    "Mixed",
                    {
                        let targets = targets.clone();
                        move |s: &mut AppView, text: &str, cx| {
                            let Some(val) = number(text) else { return };
                            let val = if axis == 2 { val.max(0.) } else { val };
                            s.patch_style(&targets, cx, move |style| {
                                let target = match slot {
                                    None => Some(&mut style.shadow),
                                    Some(idx) => style.shadows.get_mut(idx),
                                };
                                if let Some(entry) = target {
                                    match axis {
                                        0 => entry.x = val,
                                        1 => entry.y = val,
                                        2 => entry.blur = val,
                                        _ => entry.spread = val,
                                    }
                                }
                            });
                        }
                    },
                    FieldRule::number(if axis == 2 { Some(0.) } else { None }, None),
                    window,
                    cx,
                ));
                self.set_scrub_preview(&field_key, {
                    let targets = targets.clone();
                    move |s, val| {
                        let val = if axis == 2 { val.max(0.) } else { val };
                        s.preview_style_patch(&targets, move |style| {
                            let target = match slot {
                                None => Some(&mut style.shadow),
                                Some(idx) => style.shadows.get_mut(idx),
                            };
                            if let Some(entry) = target {
                                match axis {
                                    0 => entry.x = val,
                                    1 => entry.y = val,
                                    2 => entry.blur = val,
                                    _ => entry.spread = val,
                                }
                            }
                        })
                        .map(|project| (project, None))
                    }
                });
            }
            body = body.child(offset);
        }

        let has_layer_blur = hits.iter().any(|h| h.element.style.layer_blur > 0.001);
        if has_layer_blur {
            let blur_val = shared(hits, |e| e.style.layer_blur);
            let mut row = div().flex().items_center().gap_1().w_full();
            row = row.child(div().flex_1().min_w(px(0.)).child(self.field_number(
                "property-layer-blur",
                NumberFieldPrefix::Label("Layer blur", None),
                Some("px"),
                blur_val,
                "Mixed",
                style_number_commit(targets.clone(), |style, v| style.layer_blur = v),
                FieldRule::number(Some(0.), None),
                window,
                cx,
            )));
            self.set_scrub_preview("property-layer-blur", {
                let targets = targets.clone();
                move |s, v| {
                    let v = v.max(0.);
                    s.preview_style_patch(&targets, move |style| style.layer_blur = v)
                        .map(|project| (project, None))
                }
            });
            row = row.child(
                div()
                    .id("property-layer-blur-rm")
                    .tooltip(crate::ui::tip("Remove layer blur"))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        let targets = targets.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            let is_authored = targets.iter().all(|hit| {
                                s.session
                                    .project()
                                    .page(hit.page)
                                    .ok()
                                    .and_then(|p| p.size(hit.size))
                                    .and_then(|sz| sz.code.as_ref())
                                    .is_some_and(|c| !c.html.trim().is_empty())
                            });
                            if is_authored {
                                s.patch_authored_css_property_per_target(
                                    &targets,
                                    "filter",
                                    |s, hit| {
                                        s.effective_css_property_for_hit(hit, "filter")
                                            .map(|raw| desegnos_core::strip_css_blur_function(&raw))
                                            .unwrap_or_else(|| "none".to_owned())
                                    },
                                    cx,
                                );
                            } else {
                                s.patch_style(&targets, cx, |style| style.layer_blur = 0.0);
                            }
                        }))
                    }),
            );
            body = body.child(row);
        }

        let has_backdrop_blur = hits.iter().any(|h| h.element.style.backdrop_blur > 0.001);
        if has_backdrop_blur {
            let blur_val = shared(hits, |e| e.style.backdrop_blur);
            let mut row = div().flex().items_center().gap_1().w_full();
            row = row.child(div().flex_1().min_w(px(0.)).child(self.field_number(
                "property-backdrop-blur",
                NumberFieldPrefix::Label("Backdrop blur", None),
                Some("px"),
                blur_val,
                "Mixed",
                style_number_commit(targets.clone(), |style, v| style.backdrop_blur = v),
                FieldRule::number(Some(0.), None),
                window,
                cx,
            )));
            self.set_scrub_preview("property-backdrop-blur", {
                let targets = targets.clone();
                move |s, v| {
                    let v = v.max(0.);
                    s.preview_style_patch(&targets, move |style| style.backdrop_blur = v)
                        .map(|project| (project, None))
                }
            });
            row = row.child(
                div()
                    .id("property-backdrop-blur-rm")
                    .tooltip(crate::ui::tip("Remove backdrop blur"))
                    .flex_none()
                    .w(px(20.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(icon("close", 10., t.muted))
                    .when(!busy, |btn| {
                        let targets = targets.clone();
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            let is_authored = targets.iter().all(|hit| {
                                s.session
                                    .project()
                                    .page(hit.page)
                                    .ok()
                                    .and_then(|p| p.size(hit.size))
                                    .and_then(|sz| sz.code.as_ref())
                                    .is_some_and(|c| !c.html.trim().is_empty())
                            });
                            if is_authored {
                                s.patch_authored_css_property_per_target(
                                    &targets,
                                    "backdrop-filter",
                                    |s, hit| {
                                        s.effective_css_property_for_hit(hit, "backdrop-filter")
                                            .or_else(|| {
                                                s.effective_css_property_for_hit(
                                                    hit,
                                                    "-webkit-backdrop-filter",
                                                )
                                            })
                                            .map(|raw| desegnos_core::strip_css_blur_function(&raw))
                                            .unwrap_or_else(|| "none".to_owned())
                                    },
                                    cx,
                                );
                            } else {
                                s.patch_style(&targets, cx, |style| style.backdrop_blur = 0.0);
                            }
                        }))
                    }),
            );
            body = body.child(row);
        }

        body
    }

    fn link_section(&mut self, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let target = hit.clone();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        body = body.child(self.project_page_select(
            "property-link-page",
            "Link to…",
            hit.element.url.as_deref(),
            move |s: &mut AppView, path: Option<String>, cx| {
                s.patch_targets(std::slice::from_ref(&target), cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        url: Some(path.clone()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        let target = hit.clone();
        let url = hit.element.url.clone().unwrap_or_default();
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: "property-link-address",
                label: "Address",
                value: Some(&url),
                placeholder: "https://…, /page, #section, mailto:…",
            },
            move |s: &mut AppView, text: &str, cx| {
                let text = text.trim();
                if !valid_link(text) {
                    s.error = Some(
                        "Enter an http(s) address, /path, #anchor, mailto:, tel:, or leave empty."
                            .into(),
                    );
                    cx.notify();
                    return;
                }
                let url = Some((!text.is_empty()).then(|| text.to_owned()));
                s.patch_targets(std::slice::from_ref(&target), cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        url: url.clone(),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        let new_tab = hit.element.meta.link_new_tab;
        let page_id = hit.page;
        let size_id = hit.size;
        let element_id = hit.element.id;
        body = body.child(
            crate::ui::check_row("property-link-new-tab", "Open in new tab", new_tab, cx).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.execute(
                        Command::UpdateElementSemantics {
                            page_id,
                            size_id,
                            element_id,
                            html_tag: None,
                            alt_text: None,
                            link_new_tab: Some(!new_tab),
                        },
                        cx,
                    );
                }),
            ),
        );
        if hit.element.url.is_some() {
            let target = hit.clone();
            body = body.child(div().w_full().flex().child(self.property_action(
                crate::ui::dock_action("property-remove-link", "Remove link", cx),
                move |s, cx| {
                    s.patch_targets(std::slice::from_ref(&target), cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            url: Some(None),
                            ..Default::default()
                        }
                    });
                },
                cx,
            )));
        }
        body
    }

    fn project_page_select(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choose: impl Fn(&mut AppView, Option<String>, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let pages = self.session.project().pages.clone();
        let selected = pages
            .iter()
            .find(|page| Some(page.path.as_str()) == value)
            .map(|page| page.path.clone())
            .unwrap_or_default();
        let (state, fresh) = self.fields.labelled_choice(
            key,
            pages
                .iter()
                .map(|page| crate::widgets::ChoiceOption {
                    label: format!("{} · {}", page.name, page.path),
                    value: page.path.clone(),
                })
                .collect(),
            &selected,
            window,
            cx,
        );
        if fresh {
            let choose = Rc::new(choose);
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let gpui_component::select::SelectEvent::Confirm(Some(path)) = event {
                    choose(s, Some(path.clone()), cx);
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        let control = div()
            .w_full()
            .when(busy, |control| control.opacity(0.4).cursor_default())
            .child(
                crate::ui::select(&state, None)
                    .small()
                    .h(px(crate::theme::CONTROL_MD))
                    .placeholder("Project page…")
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .w_full()
                    .disabled(busy),
            );
        crate::ui::property_row(label, None, control, px(124.), cx)
    }

    fn linked_definition(&self, hit: &Hit) -> Option<desegnos_core::LinkedDefinition> {
        let project = self.session.project();
        let (_, element) = project.element(hit.element.id)?;
        let id = element.link?;
        project.linked.get(&id).cloned()
    }

    fn linked_instance_overrides(&self, hit: &Hit) -> Option<desegnos_core::ComponentOverrides> {
        let project = self.session.project();
        let (_, element) = project.element(hit.element.id)?;
        element.link?;
        Some(element.meta.component_overrides.clone())
    }

    fn update_instance_overrides(
        &mut self,
        hit: &Hit,
        change: impl FnOnce(&mut desegnos_core::ComponentOverrides),
        cx: &mut Context<Self>,
    ) {
        let Some(mut overrides) = self.linked_instance_overrides(hit) else {
            return;
        };
        change(&mut overrides);
        self.execute(
            Command::SetComponentOverrides {
                page_id: hit.page,
                size_id: hit.size,
                element_id: hit.element.id,
                overrides,
                picture_data_uri: None,
                slot_id: None,
            },
            cx,
        );
    }

    fn replace_instance_image_override(&mut self, hit: Hit, cx: &mut Context<Self>) {
        self.replace_image_override_for_slot(hit, None, cx);
    }

    fn replace_slot_image_override(&mut self, hit: Hit, slot_id: Uuid, cx: &mut Context<Self>) {
        self.replace_image_override_for_slot(hit, Some(slot_id), cx);
    }

    fn replace_image_override_for_slot(
        &mut self,
        hit: Hit,
        slot_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.flush_properties(cx);
        let project = self.session.project().id;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a picture".into()),
        });
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { super::files::read_picture(&path) })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
                    return;
                }
                match result {
                    Ok((uri, _, _)) => {
                        if let Some(command) = instance_image_override_command(
                            s.session.project(),
                            hit.page,
                            hit.size,
                            hit.element.id,
                            uri,
                            slot_id,
                        ) {
                            s.execute(command, cx);
                        }
                    }
                    Err(e) => {
                        s.error = Some(format!("Couldn't open that picture: {e}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn override_dot(active: bool, cx: &mut Context<Self>) -> Div {
        let t = crate::theme::tokens(cx);
        div()
            .w(px(6.))
            .h(px(6.))
            .flex_none()
            .rounded_full()
            .when(active, |dot| dot.bg(t.accent))
    }

    fn component_overrides_section(
        &mut self,
        hit: &Hit,
        overrides: &desegnos_core::ComponentOverrides,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::SPACE_2));
        let target = hit.clone();
        let text_value = overrides
            .text
            .clone()
            .unwrap_or_else(|| hit.element.text.clone());
        let text_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(Self::override_dot(overrides.text.is_some(), cx))
            .child(div().flex_1().min_w_0().child(self.field_labeled_text(
                LabeledText {
                    key: "property-override-text",
                    label: "Text",
                    value: Some(&text_value),
                    placeholder: "Instance text",
                },
                move |s: &mut AppView, text: &str, cx| {
                    let value = text.to_owned();
                    s.update_instance_overrides(&target, |ov| ov.text = Some(value), cx);
                },
                window,
                cx,
            )));
        body = body.child(text_row);

        let target = hit.clone();
        let fill_value = overrides
            .fill
            .clone()
            .or_else(|| hit.element.style.fill.clone())
            .unwrap_or_default();
        let fill_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(Self::override_dot(overrides.fill.is_some(), cx))
            .child(div().flex_1().min_w_0().child(self.field_labeled_text(
                LabeledText {
                    key: "property-override-fill",
                    label: "Fill",
                    value: Some(&fill_value),
                    placeholder: "#rrggbb",
                },
                move |s: &mut AppView, text: &str, cx| {
                    let trimmed = text.trim();
                    let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                    s.update_instance_overrides(&target, |ov| ov.fill = next, cx);
                },
                window,
                cx,
            )));
        body = body.child(fill_row);

        let target = hit.clone();
        let text_color_value = overrides
            .text_color
            .clone()
            .unwrap_or_else(|| hit.element.style.text_style.color.clone());
        let text_color_row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(Self::override_dot(overrides.text_color.is_some(), cx))
            .child(div().flex_1().min_w_0().child(self.field_labeled_text(
                LabeledText {
                    key: "property-override-text-color",
                    label: "Text colour",
                    value: Some(&text_color_value),
                    placeholder: "#rrggbb",
                },
                move |s: &mut AppView, text: &str, cx| {
                    let trimmed = text.trim();
                    let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                    s.update_instance_overrides(&target, |ov| ov.text_color = next, cx);
                },
                window,
                cx,
            )));
        body = body.child(text_color_row);

        if hit.element.kind == ElementKind::Image || hit.element.image.is_some() {
            let target = hit.clone();
            let t = crate::theme::tokens(cx);
            let label = overrides
                .image
                .or(hit.element.image)
                .map(|id| self.picture_name(id))
                .unwrap_or_else(|| "None".into());
            let image_control = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(crate::theme::TEXT_SM))
                        .text_color(if overrides.image.is_some() { t.text } else { t.muted })
                        .child(label),
                )
                .child(self.property_action(
                    crate::ui::dock_action("property-override-image", "Replace", cx),
                    move |s, cx| s.replace_instance_image_override(target.clone(), cx),
                    cx,
                ));
            let image_row = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(Self::override_dot(overrides.image.is_some(), cx))
                .child(div().flex_1().min_w_0().child(
                    crate::ui::property_row("Image", None, image_control, px(124.), cx),
                ));
            body = body.child(image_row);
        }

        if let Some(definition) = self.linked_definition(hit)
            && !definition.master.children.is_empty()
        {
            let t = crate::theme::tokens(cx);
            for child in &definition.master.children {
                let slot_id = child.id;
                let slot_label = child
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{:?}", child.kind));
                let slot_ov = overrides.children.get(&slot_id).cloned().unwrap_or_default();
                let is_visible = slot_ov.visible.unwrap_or(child.visible);
                let has_ov = !slot_ov.is_empty();
                let target_vis = hit.clone();
                let vis_btn = div()
                    .id(SharedString::from(format!("property-slot-vis-{slot_id}")))
                    .h(px(22.))
                    .px(px(crate::theme::SPACE_2))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_XS))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(if is_visible { t.text } else { t.muted })
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child(if is_visible { "Shown" } else { "Hidden" })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let next_vis = !is_visible;
                        s.update_instance_overrides(
                            &target_vis,
                            move |ov| {
                                ov.children.entry(slot_id).or_default().visible = Some(next_vis);
                            },
                            cx,
                        );
                    }));
                    if matches!(
                        child.kind,
                        desegnos_core::ElementKind::Text | desegnos_core::ElementKind::Button
                    ) {
                        let text_val = slot_ov.text.clone().unwrap_or_else(|| child.text.clone());
                        let target_text = hit.clone();
                        let field_key = format!("property-slot-text-{slot_id}");
                        let slot_row = div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(Self::override_dot(has_ov, cx))
                            .child(div().flex_1().min_w_0().child(self.field_labeled_text(
                                LabeledText {
                                    key: &field_key,
                                    label: &slot_label,
                                    value: Some(&text_val),
                                    placeholder: "Slot text",
                                },
                                move |s: &mut AppView, text: &str, cx| {
                                    let value = text.to_owned();
                                    s.update_instance_overrides(
                                        &target_text,
                                        move |ov| {
                                            ov.children.entry(slot_id).or_default().text =
                                                Some(value);
                                        },
                                        cx,
                                    );
                                },
                                window,
                                cx,
                            )))
                            .child(vis_btn);
                        body = body.child(slot_row);
                    } else if child.kind == desegnos_core::ElementKind::Image {
                        let target_img = hit.clone();
                        let img_label = if slot_ov.image.is_some() {
                            "Overridden"
                        } else {
                            "Master"
                        };
                        let img_btn = self.property_action(
                            crate::ui::dock_action(
                                SharedString::from(format!("property-slot-image-{slot_id}")),
                                "Replace",
                                cx,
                            ),
                            move |s, cx| {
                                s.replace_slot_image_override(target_img.clone(), slot_id, cx)
                            },
                            cx,
                        );
                        let slot_row = div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(Self::override_dot(has_ov, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .text_color(t.muted)
                                    .child(format!("{slot_label} ({img_label})")),
                            )
                            .child(img_btn)
                            .child(vis_btn);
                        body = body.child(slot_row);
                    } else {
                        let slot_row = div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(Self::override_dot(has_ov, cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .text_color(t.muted)
                                    .child(slot_label.clone()),
                            )
                            .child(vis_btn);
                        body = body.child(slot_row);
                    }
                    if matches!(
                        child.kind,
                        desegnos_core::ElementKind::Link | desegnos_core::ElementKind::Button
                    ) {
                        let link_val = slot_ov
                            .link
                            .clone()
                            .or_else(|| child.url.clone())
                            .unwrap_or_default();
                        let target_link = hit.clone();
                        let link_key = format!("property-slot-link-{slot_id}");
                        let link_row = div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .pl(px(14.))
                            .child(div().flex_1().min_w_0().child(self.field_labeled_text(
                                LabeledText {
                                    key: &link_key,
                                    label: "Link",
                                    value: Some(&link_val),
                                    placeholder: "https:// or /path",
                                },
                                move |s: &mut AppView, link: &str, cx| {
                                    let value = link.trim().to_owned();
                                    s.update_instance_overrides(
                                        &target_link,
                                        move |ov| {
                                            ov.children.entry(slot_id).or_default().link =
                                                if value.is_empty() { None } else { Some(value) };
                                        },
                                        cx,
                                    );
                                },
                                window,
                                cx,
                            )));
                        body = body.child(link_row);
                    }
                    if has_ov {
                        let target_reset = hit.clone();
                        let reset_btn = self.property_action(
                            crate::ui::dock_action(
                                SharedString::from(format!("property-slot-reset-{slot_id}")),
                                "Reset slot",
                                cx,
                            ),
                            move |s, cx| {
                                s.update_instance_overrides(
                                    &target_reset,
                                    move |ov| {
                                        ov.children.remove(&slot_id);
                                    },
                                    cx,
                                );
                            },
                            cx,
                        );
                        body = body.child(div().w_full().pl(px(14.)).flex().child(reset_btn));
                    }
            }
        }

        if !overrides.is_empty() {
            let page_id = hit.page;
            let size_id = hit.size;
            let element_id = hit.element.id;
            body = body.child(div().w_full().flex().child(self.property_action(
                crate::ui::dock_action("property-reset-overrides", "Reset overrides", cx),
                move |s, cx| {
                    s.execute(
                        Command::ResetComponentOverrides {
                            page_id,
                            size_id,
                            element_id,
                        },
                        cx,
                    );
                },
                cx,
            )));
        }
        body
    }

    fn semantics_section(
        &mut self,
        hit: &Hit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let page_id = hit.page;
        let size_id = hit.size;
        let element_id = hit.element.id;
        let selected = hit
            .element
            .meta
            .html_tag
            .clone()
            .unwrap_or_default();
        let mut options = vec![crate::widgets::ChoiceOption {
            label: "Auto".to_owned(),
            value: String::new(),
        }];
        for tag in desegnos_core::SEMANTIC_HTML_TAGS {
            if *tag == "div" {
                continue;
            }
            options.push(crate::widgets::ChoiceOption {
                label: (*tag).to_owned(),
                value: (*tag).to_owned(),
            });
        }
        let (state, fresh) = self.fields.labelled_choice(
            "property-semantic-tag",
            options,
            &selected,
            window,
            cx,
        );
        if fresh {
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let gpui_component::select::SelectEvent::Confirm(Some(tag)) = event {
                    let next = (!tag.is_empty()).then(|| tag.clone());
                    s.execute(
                        Command::UpdateElementSemantics {
                            page_id,
                            size_id,
                            element_id,
                            html_tag: Some(next),
                            alt_text: None,
                            link_new_tab: None,
                        },
                        cx,
                    );
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        let control = div()
            .w_full()
            .when(busy, |control| control.opacity(0.4).cursor_default())
            .child(
                crate::ui::select(&state, None)
                    .small()
                    .h(px(crate::theme::CONTROL_MD))
                    .placeholder("Auto")
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .w_full()
                    .disabled(busy),
            );
        crate::ui::property_row("Tag", None, control, px(124.), cx)
    }

    fn page_seo_section(
        &mut self,
        page_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const SECTION: &str = "props-page-seo";
        if !self.property_section_open_default(SECTION, false) {
            return self.property_section_default(SECTION, "SEO & Head", false, div(), cx);
        }
        let site_seo = self.session.project().styles.site_seo.clone();
        let page_seo = self
            .session
            .project()
            .styles
            .page_seo
            .get(&page_id)
            .cloned()
            .unwrap_or_default();
        let page_name = self
            .session
            .project()
            .page(page_id)
            .map(|page| page.name.clone())
            .unwrap_or_default();

        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: &format!("seo-favicon-{page_id}"),
                label: "Favicon",
                value: site_seo.favicon.as_deref(),
                placeholder: "/favicon.svg or https://…",
            },
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s.session.project().styles.site_seo.clone();
                let trimmed = text.trim();
                next.favicon = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdateSiteSeo { seo: next }, cx);
            },
            window,
            cx,
        ));
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: &format!("seo-lang-{page_id}"),
                label: "HTML lang",
                value: site_seo.lang.as_deref(),
                placeholder: "en",
            },
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s.session.project().styles.site_seo.clone();
                let trimmed = text.trim();
                next.lang = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdateSiteSeo { seo: next }, cx);
            },
            window,
            cx,
        ));
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: &format!("seo-title-{page_id}"),
                label: "Page title",
                value: page_seo.title.as_deref(),
                placeholder: &page_name,
            },
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s
                    .session
                    .project()
                    .styles
                    .page_seo
                    .get(&page_id)
                    .cloned()
                    .unwrap_or_default();
                let trimmed = text.trim();
                next.title = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdatePageSeo { page_id, seo: next }, cx);
            },
            window,
            cx,
        ));
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: &format!("seo-description-{page_id}"),
                label: "Description",
                value: page_seo.description.as_deref(),
                placeholder: "Page summary for search engines",
            },
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s
                    .session
                    .project()
                    .styles
                    .page_seo
                    .get(&page_id)
                    .cloned()
                    .unwrap_or_default();
                let trimmed = text.trim();
                next.description = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdatePageSeo { page_id, seo: next }, cx);
            },
            window,
            cx,
        ));
        body = body.child(self.field_labeled_text(
            LabeledText {
                key: &format!("seo-og-image-{page_id}"),
                label: "OG image",
                value: page_seo.og_image.as_deref(),
                placeholder: "https://example.com/share.png",
            },
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s
                    .session
                    .project()
                    .styles
                    .page_seo
                    .get(&page_id)
                    .cloned()
                    .unwrap_or_default();
                let trimmed = text.trim();
                next.og_image = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdatePageSeo { page_id, seo: next }, cx);
            },
            window,
            cx,
        ));
        body = body.child(self.field_note(
            &format!("seo-custom-head-{page_id}"),
            "Custom <head>",
            page_seo.custom_head.as_deref().unwrap_or_default(),
            "<meta name=\"robots\" content=\"noindex\">",
            move |s: &mut AppView, text: &str, cx| {
                let mut next = s
                    .session
                    .project()
                    .styles
                    .page_seo
                    .get(&page_id)
                    .cloned()
                    .unwrap_or_default();
                let trimmed = text.trim();
                next.custom_head = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                s.execute(Command::UpdatePageSeo { page_id, seo: next }, cx);
            },
            window,
            cx,
        ));
        self.property_section_default(SECTION, "SEO & Head", false, body, cx)
    }

    fn link_actions(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if hits.is_empty() {
            return None;
        }
        let project = self.session.project();
        let links = hits
            .iter()
            .map(|hit| {
                project
                    .element(hit.element.id)
                    .and_then(|(_, element)| element.link)
            })
            .collect::<Vec<_>>();
        let shared_link = (hits.len() > 1 && links.iter().all(|link| *link == links[0]))
            .then(|| links[0])
            .flatten();
        let single_link = single
            .and_then(|hit| project.element(hit.element.id))
            .and_then(|(_, element)| element.link);
        let can_link = hits.len() >= 2;
        let can_unlink = single.is_some_and(|hit| {
            single_link.is_some() || desegnos_core::link_location(project, hit.element.id).is_some()
        });
        let make_linkable = single.is_some() && single_link.is_none() && !can_unlink;
        if shared_link.is_none() && !can_link && !can_unlink && !make_linkable {
            return None;
        }
        let mut row = div()
            .w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_3));
        if let Some(id) = shared_link {
            let name = project
                .linked
                .get(&id)
                .map(|definition| definition.name.clone())
                .unwrap_or_else(|| "Linked element".into());
            row = row.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(format!("Linked · {name}")),
            );
            row = row.child(self.property_action(
                crate::ui::dock_action("property-unlink", "Unlink", cx),
                |s, cx| s.edit_selection("unlink", cx),
                cx,
            ));
            return Some(row);
        }
        if can_link || make_linkable {
            let label = if hits.len() > 1 {
                format!("Create linked element ({})", hits.len())
            } else {
                "Create linked element".to_owned()
            };
            row = row.child(self.property_action(
                crate::ui::dock_action("property-link", &label, cx),
                |s, cx| s.edit_selection("link", cx),
                cx,
            ));
        }
        if can_unlink {
            row = row.child(self.property_action(
                crate::ui::dock_action("property-unlink", "Unlink", cx),
                |s, cx| s.edit_selection("unlink", cx),
                cx,
            ));
        }
        Some(row)
    }

    fn picture_uri(&self, id: Uuid) -> Option<Arc<str>> {
        self.session.project().picture_uri(id)
    }

    pub(super) fn picture_name(&self, id: Uuid) -> String {
        if let Some(identity) = self.session.project().imported_identity.as_ref() {
            if let Some(asset) = identity.assets.iter().find(|asset| asset.id == id) {
                return asset.name.clone();
            }
            if let Some(photo) = identity.photos.iter().find(|photo| photo.id == id) {
                return photo.name.clone();
            }
        }
        format!("Picture {}", &id.simple().to_string()[..8])
    }

    fn picture_thumbnail(&mut self, id: Uuid, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        if let Some(image) = self.property_fields.images.get(&id) {
            return image.clone();
        }
        if self.property_fields.images_loading >= 2 {
            return None;
        }
        let uri = self.picture_uri(id)?;
        self.property_fields.images.insert(id, None);
        self.property_fields.images_loading += 1;
        cx.spawn(async move |app, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    let thumbnail =
                        desegnos_core::thumbnail_data_uri(&uri, 128).ok()??;
                    let (mime, bytes) =
                        desegnos_core::limits::decode_image_data_uri(&thumbnail).ok()?;
                    Some(Arc::new(Image::from_bytes(
                        ImageFormat::from_mime_type(mime)?,
                        bytes,
                    )))
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                s.property_fields.images_loading =
                    s.property_fields.images_loading.saturating_sub(1);
                s.property_fields.images.insert(id, image);
                cx.notify();
            });
        })
        .detach();
        None
    }
}

fn size_limit_fields(sizing: &ElementSizing) -> [(&'static str, &'static str, Option<f64>); 4] {
    [
        ("minWidth", "Min W", sizing.min_width),
        ("maxWidth", "Max W", sizing.max_width),
        ("minHeight", "Min H", sizing.min_height),
        ("maxHeight", "Max H", sizing.max_height),
    ]
}

fn parse_css_seconds(tok: &str) -> Option<f64> {
    let lower = tok.trim().to_ascii_lowercase();
    if let Some(ms) = lower.strip_suffix("ms") {
        ms.parse::<f64>().ok().map(|v| v / 1000.0)
    } else if let Some(s) = lower.strip_suffix('s') {
        s.parse::<f64>().ok()
    } else {
        None
    }
}

fn parse_animation_fields(raw: &str) -> (String, f64, f64, &'static str, bool) {
    let first_anim = raw.split(',').next().unwrap_or(raw);
    let mut name = String::new();
    let mut times = Vec::new();
    let mut easing = "ease";
    let mut loop_forever = false;
    for tok in first_anim.split_whitespace() {
        let lower = tok.to_ascii_lowercase();
        if let Some(sec) = parse_css_seconds(&lower) {
            times.push(sec);
            continue;
        }
        match lower.as_str() {
            "ease" => easing = "ease",
            "ease-in" => easing = "ease-in",
            "ease-out" => easing = "ease-out",
            "ease-in-out" => easing = "ease-in-out",
            "linear" => easing = "linear",
            "infinite" => loop_forever = true,
            "normal" | "reverse" | "alternate" | "alternate-reverse" | "none" | "forwards"
            | "backwards" | "both" | "running" | "paused" => {}
            _ if lower.parse::<f64>().is_ok()
                || lower.starts_with("cubic-bezier(")
                || lower.starts_with("steps(") => {}
            _ if name.is_empty() => name = tok.to_owned(),
            _ => {}
        }
    }
    let dur = times.first().copied().unwrap_or(1.2);
    let delay = times.get(1).copied().unwrap_or(0.0);
    (name, dur, delay, easing, loop_forever)
}

fn format_animation_declaration(
    name: &str,
    dur: f64,
    delay: f64,
    easing: &str,
    loop_forever: bool,
) -> String {
    let fmt = |v: f64| {
        let rounded = (v * 100.0).round() / 100.0;
        if (rounded - rounded.round()).abs() < 0.005 {
            format!("{}s", rounded.round() as i64)
        } else {
            format!("{rounded}s")
        }
    };
    let tail = if loop_forever { "infinite" } else { "both" };
    format!("{name} {} {easing} {} {tail}", fmt(dur), fmt(delay))
}

fn parse_px_token(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("px") {
        n.trim().parse::<f64>().ok().filter(|v| v.is_finite())
    } else if s == "0" {
        Some(0.0)
    } else {
        None
    }
}

fn parse_state_transform(
    decls: &BTreeMap<String, String>,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut scale_pct = None;
    let mut move_x = None;
    let mut move_y = None;
    if let Some(sc) = decls.get("scale") {
        let first = sc.split_whitespace().next().unwrap_or("");
        if let Some(pct) = first.strip_suffix('%') {
            if let Ok(v) = pct.parse::<f64>() {
                scale_pct = Some(v.round());
            }
        } else if let Ok(v) = first.parse::<f64>() {
            scale_pct = Some((v * 100.0).round());
        }
    }
    if let Some(tr) = decls.get("translate") {
        let mut parts = tr.split_whitespace();
        if let Some(px) = parts.next().and_then(parse_px_token) {
            move_x = Some(px);
        }
        if let Some(py) = parts.next().and_then(parse_px_token) {
            move_y = Some(py);
        }
    }
    if let Some(tf) = decls.get("transform") {
        let mut rest = tf.as_str();
        while let Some(open) = rest.find('(') {
            let fn_name = rest[..open]
                .split_whitespace()
                .last()
                .unwrap_or("")
                .to_ascii_lowercase();
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find(')') else {
                break;
            };
            let args = &after_open[..close];
            match fn_name.as_str() {
                "scale" | "scalex" | "scaley" => {
                    if let Some(first) = args.split(',').next()
                        && let Ok(v) = first.trim().parse::<f64>()
                    {
                        scale_pct = Some((v * 100.0).round());
                    }
                }
                "translatex" => {
                    if let Some(px) = parse_px_token(args) {
                        move_x = Some(px);
                    }
                }
                "translatey" => {
                    if let Some(py) = parse_px_token(args) {
                        move_y = Some(py);
                    }
                }
                "translate" => {
                    let mut parts = args.split(',');
                    if let Some(px) = parts.next().and_then(parse_px_token) {
                        move_x = Some(px);
                    }
                    if let Some(py) = parts.next().and_then(parse_px_token) {
                        move_y = Some(py);
                    }
                }
                _ => {}
            }
            rest = &after_open[close + 1..];
        }
    }
    (scale_pct, move_x, move_y)
}

fn format_state_transform(
    scale_pct: Option<f64>,
    move_x: Option<f64>,
    move_y: Option<f64>,
) -> Option<String> {
    let mut parts = Vec::new();
    let x = move_x.unwrap_or(0.0);
    let y = move_y.unwrap_or(0.0);
    if x.abs() >= 0.05 && y.abs() >= 0.05 {
        parts.push(format!("translate({}px, {}px)", x.round() as i64, y.round() as i64));
    } else if x.abs() >= 0.05 {
        parts.push(format!("translateX({}px)", x.round() as i64));
    } else if y.abs() >= 0.05 {
        parts.push(format!("translateY({}px)", y.round() as i64));
    }
    if let Some(pct) = scale_pct {
        let factor = (pct / 100.0 * 100.0).round() / 100.0;
        parts.push(format!("scale({factor})"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn parse_transition_fields(raw: &str) -> (&'static str, f64, &'static str) {
    let lower = raw.trim().to_ascii_lowercase();
    let prop = if lower.contains("background-color") || lower.contains("border-color") {
        "colors"
    } else if lower.contains("transform") && !lower.contains("opacity") {
        "transform"
    } else if lower.contains("opacity") && !lower.contains("transform") {
        "opacity"
    } else {
        "all"
    };
    let mut dur = 0.2f64;
    for tok in lower.split(|c: char| c.is_whitespace() || c == ',') {
        let tok = tok.trim();
        if let Some(ms) = tok.strip_suffix("ms").and_then(|v| v.parse::<f64>().ok()) {
            dur = (ms / 1000.0).clamp(0.05, 10.0);
            break;
        }
        if let Some(s) = tok.strip_suffix('s').and_then(|v| v.parse::<f64>().ok()) {
            dur = s.clamp(0.05, 10.0);
            break;
        }
    }
    let easing = if lower.contains("ease-in-out") {
        "ease-in-out"
    } else if lower.contains("ease-in") {
        "ease-in"
    } else if lower.contains("ease-out") {
        "ease-out"
    } else if lower.contains("linear") {
        "linear"
    } else {
        "ease"
    };
    (prop, dur, easing)
}

fn split_top_level_commas(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let piece = raw[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = raw[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn split_top_level_whitespace(raw: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    tokens.push(&raw[s..idx]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&raw[s..]);
    }
    tokens
}

fn is_css_time_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    if let Some(ms) = lower.strip_suffix("ms") {
        ms.parse::<f64>().is_ok_and(f64::is_finite)
    } else if let Some(s) = lower.strip_suffix('s') {
        s.parse::<f64>().is_ok_and(f64::is_finite)
    } else {
        false
    }
}

fn is_custom_timing_fn_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    lower.starts_with("steps(")
        || lower.starts_with("cubic-bezier(")
        || lower.starts_with("linear(")
}

fn is_timing_fn_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "ease" | "ease-in" | "ease-out" | "ease-in-out" | "linear" | "step-start" | "step-end"
    ) || is_custom_timing_fn_token(&lower)
}

fn strip_css_important(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((before, after)) = trimmed.rsplit_once('!')
        && after.trim().eq_ignore_ascii_case("important")
    {
        return before.trim();
    }
    trimmed
}

fn parse_transition_custom_easing(raw: &str) -> Option<String> {
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.len() != 1 {
        return None;
    }
    for tok in split_top_level_whitespace(entries[0]) {
        if is_custom_timing_fn_token(tok) {
            return Some(tok.to_owned());
        }
    }
    None
}

fn replace_transition_duration_in_raw(raw: &str, new_dur: f64) -> String {
    let dur_str = format!("{}s", (new_dur * 100.0).round() / 100.0);
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.is_empty() {
        return format_transition_declaration("all", new_dur, "ease");
    }
    entries
        .into_iter()
        .map(|entry| {
            let mut tokens: Vec<String> = split_top_level_whitespace(entry)
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(pos) = tokens.iter().position(|t| is_css_time_token(t)) {
                tokens[pos] = dur_str.clone();
            } else if !tokens.is_empty() {
                tokens.insert(1, dur_str.clone());
            } else {
                tokens.push(dur_str.clone());
            }
            tokens.join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn replace_transition_easing_in_raw(raw: &str, new_easing: &str) -> String {
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.is_empty() {
        return format_transition_declaration("all", 0.2, new_easing);
    }
    entries
        .into_iter()
        .map(|entry| {
            let mut tokens: Vec<String> = split_top_level_whitespace(entry)
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(pos) = tokens.iter().position(|t| is_timing_fn_token(t)) {
                tokens[pos] = new_easing.to_owned();
            } else {
                tokens.push(new_easing.to_owned());
            }
            tokens.join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_transition_declaration(prop: &str, dur: f64, easing: &str) -> String {
    let dur_str = format!("{}s", (dur * 100.0).round() / 100.0);
    match prop {
        "colors" => format!(
            "background-color {dur_str} {easing}, color {dur_str} {easing}, border-color {dur_str} {easing}"
        ),
        "transform" => format!("transform {dur_str} {easing}"),
        "opacity" => format!("opacity {dur_str} {easing}"),
        _ => format!("all {dur_str} {easing}"),
    }
}

fn parse_outline_colour(raw: &str) -> Option<String> {
    if is_neutralized_css_value(raw) {
        return None;
    }
    let clean = raw
        .trim()
        .strip_suffix("!important")
        .unwrap_or(raw.trim())
        .trim();
    for tok in clean.split_whitespace().rev() {
        if tok.starts_with('#')
            || tok.starts_with("rgb")
            || tok.starts_with("hsl")
            || tok.starts_with("var(")
        {
            return Some(tok.to_owned());
        }
    }
    Some(clean.to_owned())
}

fn is_neutralized_css_value(raw: &str) -> bool {
    let clean = raw
        .trim()
        .strip_suffix("!important")
        .unwrap_or(raw.trim())
        .trim();
    clean.is_empty()
        || clean.eq_ignore_ascii_case("none")
        || clean.eq_ignore_ascii_case("unset")
        || clean.eq_ignore_ascii_case("initial")
}

fn neutral_value_for_state_prop(prop: &str, style: &desegnos_core::ElementStyle) -> String {
    match prop {
        "transform" | "box-shadow" | "outline" => "none".to_owned(),
        "opacity" => format!("{:.2}", style.opacity.clamp(0.0, 1.0)),
        "background-color" | "background" => style
            .fill
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("transparent")
            .to_owned(),
        "color" => {
            if !style.text_style.color.trim().is_empty() {
                style.text_style.color.clone()
            } else {
                "inherit".to_owned()
            }
        }
        "border-color" => style
            .stroke
            .color
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("transparent")
            .to_owned(),
        _ => "unset".to_owned(),
    }
}

/// Removes a state CSS override for `id` without rewriting shared authored CSS rules.
/// - If an explicit managed override exists in `[data-d="<id>"]:<state>`, deletes it so
///   base styling is restored (native) or the underlying shared authored rule is revealed.
/// - Otherwise (value came purely from a shared authored rule), writes an element-scoped
///   neutralization (`neutral_value`) so only this element is affected.
const HIGH_SPECIFICITY_SELECTOR_SUFFIX: &str = ":not(#_):not(#_):not(#_)";

/// Applies a base-element CSS property (`transition`, etc.) for `id` so it wins the CSS
/// cascade even over higher-specificity authored `!important` rules (e.g. `main#hero a.download`),
/// without rewriting shared authored rules.
/// Returns `(updated_css, winning_selector_id, declaration_value)`.
fn apply_base_css_override(
    html: &str,
    css: &str,
    id: Uuid,
    prop: &str,
    size_width: f64,
    value: &str,
) -> (String, String, Option<String>) {
    let clean = strip_css_important(value).to_owned();
    let base_selector = id.to_string();
    let hi_selector = format!("{id}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
    let hi_active = desegnos_core::read_managed_css(css, &hi_selector, None).contains_key(prop);
    let matches_clean = |resolved: Option<String>| {
        resolved
            .as_deref()
            .is_some_and(|v| strip_css_important(v).eq_ignore_ascii_case(&clean))
    };

    if !hi_active {
        let mut plain_patch = BTreeMap::new();
        plain_patch.insert(prop.to_owned(), Some(clean.clone()));
        let plain_css = desegnos_core::patch_managed_css(css, &base_selector, None, &plain_patch);
        let resolved_plain = desegnos_core::resolve_element_css_property_for_width(
            html,
            &plain_css,
            id,
            prop,
            size_width,
        );
        if html.is_empty() || matches_clean(resolved_plain) {
            return (plain_css, base_selector, Some(clean));
        }

        let imp = super::property_behaviour::ensure_important(&clean);
        let mut imp_patch = BTreeMap::new();
        imp_patch.insert(prop.to_owned(), Some(imp.clone()));
        let imp_css = desegnos_core::patch_managed_css(css, &base_selector, None, &imp_patch);
        let resolved_imp = desegnos_core::resolve_element_css_property_for_width(
            html,
            &imp_css,
            id,
            prop,
            size_width,
        );
        if matches_clean(resolved_imp) {
            return (imp_css, base_selector, Some(imp));
        }
    }

    let imp = super::property_behaviour::ensure_important(&clean);
    let mut hi_patch = BTreeMap::new();
    hi_patch.insert(prop.to_owned(), Some(imp.clone()));
    let hi_css = desegnos_core::patch_managed_css(css, &hi_selector, None, &hi_patch);
    (hi_css, hi_selector, Some(imp))
}

/// Removes a base-element CSS property (`transition`, etc.) for `id` without
/// rewriting shared authored CSS rules.
/// - If an explicit managed override exists in `[data-d="<id>"]` (or its high-specificity
///   counterpart), deletes it (`None`), restoring no-transition on native elements or
///   revealing the underlying authored rule.
/// - Otherwise (value came purely from a shared authored rule), writes an element-scoped
///   neutralization (`neutral_value !important`) — escalating selector specificity only if
///   the authored rule itself has higher specificity with `!important`.
/// Returns `(updated_css, selector_id, single_target_declaration_patch)`.
fn remove_base_css_override(
    html: &str,
    css: &str,
    id: Uuid,
    prop: &str,
    size_width: f64,
    neutral_value: &str,
) -> (String, String, Option<String>) {
    let base_selector = id.to_string();
    let hi_selector = format!("{id}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
    let had_hi = desegnos_core::read_managed_css(css, &hi_selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    if had_hi {
        let mut remove_patch = BTreeMap::new();
        remove_patch.insert(prop.to_owned(), None);
        let after_remove = desegnos_core::patch_managed_css(css, &hi_selector, None, &remove_patch);
        return (after_remove, hi_selector, None);
    }

    let had_managed = desegnos_core::read_managed_css(css, &base_selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    let mut remove_patch = BTreeMap::new();
    remove_patch.insert(prop.to_owned(), None);
    let after_remove = desegnos_core::patch_managed_css(css, &base_selector, None, &remove_patch);
    if had_managed {
        return (after_remove, base_selector, None);
    }

    let remaining = desegnos_core::resolve_element_css_property_for_width(
        html,
        &after_remove,
        id,
        prop,
        size_width,
    );
    if remaining
        .as_deref()
        .is_some_and(|val| !is_neutralized_css_value(val))
    {
        let val = super::property_behaviour::ensure_important(neutral_value);
        let mut neutral_patch = BTreeMap::new();
        neutral_patch.insert(prop.to_owned(), Some(val.clone()));
        let neutralized_base =
            desegnos_core::patch_managed_css(&after_remove, &base_selector, None, &neutral_patch);
        let resolved_base = desegnos_core::resolve_element_css_property_for_width(
            html,
            &neutralized_base,
            id,
            prop,
            size_width,
        );
        if resolved_base
            .as_deref()
            .is_none_or(is_neutralized_css_value)
        {
            return (neutralized_base, base_selector, Some(val));
        }
        let neutralized_hi =
            desegnos_core::patch_managed_css(&after_remove, &hi_selector, None, &neutral_patch);
        (neutralized_hi, hi_selector, Some(val))
    } else {
        (after_remove, base_selector, None)
    }
}

fn remove_state_override_css(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
    prop: &str,
    neutral_value: &str,
) -> String {
    remove_state_override_css_with_suffix(
        html,
        css,
        id,
        state,
        &format!(":{state}"),
        prop,
        neutral_value,
    )
}

fn remove_state_override_css_with_suffix(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
    suffix: &str,
    prop: &str,
    neutral_value: &str,
) -> String {
    let selector = format!("{id}{suffix}");
    let had_managed = desegnos_core::read_managed_css(css, &selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    let mut remove_patch = BTreeMap::new();
    remove_patch.insert(prop.to_owned(), None);
    let after_remove = desegnos_core::patch_managed_css(css, &selector, None, &remove_patch);
    if had_managed {
        return after_remove;
    }
    let remaining = desegnos_core::read_state_declarations(html, &after_remove, id, state);
    if remaining
        .get(prop)
        .is_some_and(|val| !is_neutralized_css_value(val))
    {
        let mut neutral_patch = BTreeMap::new();
        neutral_patch.insert(
            prop.to_owned(),
            Some(super::property_behaviour::ensure_important(neutral_value)),
        );
        desegnos_core::patch_managed_css(&after_remove, &selector, None, &neutral_patch)
    } else {
        after_remove
    }
}

fn state_override_summary(decls: &BTreeMap<String, String>) -> String {
    let mut items = Vec::new();
    if decls
        .get("background-color")
        .or_else(|| decls.get("background"))
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Fill");
    }
    if decls
        .get("color")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Text");
    }
    if decls
        .get("border-color")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Border");
    }
    if decls
        .get("outline")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Outline");
    }
    let (scale_pct, move_x, move_y) = parse_state_transform(decls);
    if scale_pct.is_some() {
        items.push("Scale");
    }
    if move_x.is_some() {
        items.push("Move X");
    }
    if move_y.is_some() {
        items.push("Move Y");
    }
    if decls
        .get("opacity")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Opacity");
    }
    if decls
        .get("box-shadow")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Shadow");
    }
    items.join(", ")
}

#[cfg(test)]
mod tests {
    use super::{
        PositionAnchor, coordinate_origin_label_for, element_padding, normalize_angle,
        patch_commands, relative_anchor_rect, resized_at_anchor, shift_rect_to_anchor_coordinate,
        size_limit_fields, uniform_padding, valid_link, with_layout_padding, with_padding_side,
    };
    use desegnos_core::{
        Appearance, BoundaryKind, Command, ElementKind, ElementLayout, ElementPadding,
        ElementPatch, ElementSizing, PageSize, Project, Rect, Session, SizingMode, StackAlign, StackDirection, StackJustify,
        Viewport, empty_element,
    };
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[test]
    fn anchor_reinterprets_position_without_moving_a_layer_until_edited() {
        let before = Rect { x: 140., y: 80., width: 100., height: 30. };
        let center = PositionAnchor { row: 1, column: 1 };
        assert_eq!(PositionAnchor::default().point(before), [140., 80.]);
        assert_eq!(center.point(before), [190., 95.]);
        let moved = center.with_coordinate(before, before, 0, 200.);
        assert_eq!(moved, Rect { x: 150., ..before });
        assert_eq!(center.point(moved), [200., 95.]);
    }

    #[test]
    fn child_coordinates_follow_parent_origin_and_shift_by_parent_relative_delta() {
        let parent_live = Rect { x: 120., y: 200., width: 300., height: 180. };
        let child_live = Rect { x: 144., y: 260., width: 80., height: 32. };
        let child_model = Rect { x: 0., y: 0., width: 80., height: 32. };

        let measured = relative_anchor_rect(child_live, Some((parent_live.x, parent_live.y)), child_model);
        assert_eq!(measured, Rect { x: 24., y: 60., width: 80., height: 32. });

        // Moving the parent by (+200, +150) keeps the child's parent-relative coordinates identical.
        let shifted_parent = Rect { x: 320., y: 350., ..parent_live };
        let shifted_child = Rect { x: 344., y: 410., ..child_live };
        assert_eq!(
            relative_anchor_rect(shifted_child, Some((shifted_parent.x, shifted_parent.y)), child_model),
            measured
        );

        // Editing Y to 84 shifts the model rect by +24 regardless of whether it started at 0.
        let patched = shift_rect_to_anchor_coordinate(
            child_model,
            measured,
            PositionAnchor::default(),
            1,
            84.,
        );
        assert_eq!(patched, Rect { x: 0., y: 24., width: 80., height: 32. });
    }

    #[test]
    fn coordinate_origin_label_states_parent_or_layout_clearly() {
        let parent_a = Uuid::new_v4();
        let parent_b = Uuid::new_v4();

        assert_eq!(
            coordinate_origin_label_for(&[Some((parent_a, Some("Card".into())))]),
            "Coordinates relative to parent (Card)"
        );
        assert_eq!(
            coordinate_origin_label_for(&[
                Some((parent_a, Some("Card".into()))),
                Some((parent_a, Some("Card".into()))),
            ]),
            "Coordinates relative to parent (Card)"
        );
        assert_eq!(
            coordinate_origin_label_for(&[
                Some((parent_a, Some("Card".into()))),
                Some((parent_b, Some("Hero".into()))),
            ]),
            "Coordinates relative to each parent layer"
        );
        assert_eq!(
            coordinate_origin_label_for(&[Some((parent_a, Some("Card".into()))), None]),
            "Coordinates relative to parent layer or layout"
        );
        assert_eq!(
            coordinate_origin_label_for(&[None]),
            "Coordinates relative to layout"
        );
    }

    #[test]
    fn ratio_locked_resize_keeps_both_bottom_right_coordinates() {
        let before = Rect { x: 140., y: 80., width: 100., height: 40. };
        let corner = PositionAnchor { row: 2, column: 2 };
        let (after, _) = resized_at_anchor(before, before, &ElementSizing::default(), true, 150., true, corner);
        assert_eq!(after, Rect { x: 90., y: 60., width: 150., height: 60. });
        assert_eq!(corner.point(after), corner.point(before));
    }

    #[test]
    fn typing_a_dimension_fixes_that_axis_and_keeps_the_measured_anchor() {
        let stored = Rect { x: 140., y: 80., width: 80., height: 40. };
        let measured = Rect { width: 100., ..stored };
        let center = PositionAnchor { row: 1, column: 1 };
        let sizing = ElementSizing {
            width: SizingMode::Fill,
            height: SizingMode::Fit,
            max_width: Some(120.),
            ..Default::default()
        };
        let (after, edited) = resized_at_anchor(stored, measured, &sizing, true, 160., false, center);
        assert_eq!(edited.width, SizingMode::Fixed);
        assert_eq!(edited.height, SizingMode::Fit);
        assert_eq!(after, Rect { x: 130., width: 160., ..stored });
        let actual = Rect { width: edited.constrain(after.width, after.height).0, ..after };
        assert_eq!(center.point(actual), center.point(measured));
    }

    #[test]
    fn multi_page_text_edits_commit_as_one_command_and_one_undo_step() {
        let mut session = Session::new(
            Project::new(
                "Pages".into(),
                Viewport {
                    width: 800,
                    height: 600,
                },
                Appearance::Light,
            )
            .unwrap(),
        )
        .unwrap();
        let first = session.project().pages[0].id;
        session
            .execute(
                session.project().revision,
                Command::AddCanvasPage {
                    name: "Second".into(),
                    path: "/second".into(),
                    size: PageSize {
                        id: Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: BoundaryKind::Page,
                        x: 0.,
                        y: 1000.,
                        elements: Default::default(),
                        code: None,
                    },
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let second = session.project().pages[1].id;
        let mut original = BTreeMap::new();
        for page in [first, second] {
            let element = empty_element(
                ElementKind::Text,
                Rect {
                    x: 10.,
                    y: 10.,
                    width: 200.,
                    height: 40.,
                },
            );
            original.insert(page, (element.id, element.text.clone()));
            session
                .execute(
                    session.project().revision,
                    Command::InsertElements {
                        page_id: page,
                        parent_id: None,
                        index: 0,
                        elements: vec![element],
                        picture_data_uri: None,
                        size_id: None,
                    },
                )
                .unwrap();
        }
        let mut patches = BTreeMap::new();
        for (page, (id, _)) in &original {
            patches.insert(
                *page,
                vec![ElementPatch {
                    id: *id,
                    text: Some(format!("Edited {page}\nWörld")),
                    ..Default::default()
                }],
            );
        }
        let commands = patch_commands(patches);
        assert_eq!(commands.len(), 1, "one control edit must be one host command");
        assert!(matches!(
            commands.first(),
            Some(Command::TransformCanvas { .. })
        ));
        let revision = session.project().revision;
        let position = session.history().position;
        session
            .execute(revision, commands.into_iter().next().unwrap())
            .unwrap();
        assert_eq!(session.project().revision, revision + 1);
        assert_eq!(session.history().position, position + 1);
        for (page, (id, _)) in &original {
            let element = &session.project().page(*page).unwrap().base_size().elements[0];
            assert_eq!(element.id, *id);
            assert_eq!(element.text, format!("Edited {page}\nWörld"));
        }
        session.undo().unwrap();
        for (page, (id, text)) in &original {
            let element = &session.project().page(*page).unwrap().base_size().elements[0];
            assert_eq!(element.id, *id);
            assert_eq!(&element.text, text);
        }
    }

    #[test]
    fn one_page_patch_keeps_the_ordinary_update_command() {
        let page = Uuid::new_v4();
        let commands = patch_commands(BTreeMap::from([(
            page,
            vec![ElementPatch {
                id: Uuid::new_v4(),
                text: Some("Kept".into()),
                ..Default::default()
            }],
        )]));
        assert!(matches!(
            commands.as_slice(),
            [Command::UpdateElements {
                page_id,
                patches
            }] if *page_id == page && patches.len() == 1
        ));
    }

    #[test]
    fn links_accept_web_addresses_and_project_paths() {
        assert!(valid_link(""));
        assert!(valid_link("/pricing"));
        assert!(valid_link("https://example.com/a?b=1"));
        assert!(valid_link("http://example.com"));
        assert!(valid_link("#features"));
        assert!(valid_link("mailto:hello@example.com"));
        assert!(valid_link("tel:+1-555-0100"));
        assert!(!valid_link("//example.com"));
        assert!(!valid_link("example.com"));
        assert!(!valid_link("https://user:secret@example.com"));
    }

    #[test]
    fn angles_wrap_into_a_half_turn() {
        assert_eq!(normalize_angle(0.), 0.);
        assert_eq!(normalize_angle(360.), 0.);
        assert_eq!(normalize_angle(181.), -179.);
        assert_eq!(normalize_angle(-181.), 179.);
        assert_eq!(normalize_angle(90.005), 90.01);
    }

    #[test]
    fn padding_falls_back_to_the_layout_value_and_reads_uniform_sides() {
        let mut element = empty_element(
            ElementKind::Box,
            desegnos_core::Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
        );
        element.layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.,
            padding: 12.,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        assert_eq!(
            element_padding(&element),
            ElementPadding {
                top: 12.,
                right: 12.,
                bottom: 12.,
                left: 12.
            }
        );
        assert_eq!(uniform_padding(&element_padding(&element)), Some(12.));
        let sides = with_padding_side(element_padding(&element), 1, 4.);
        assert_eq!(uniform_padding(&sides), None);
        element.style.padding = Some(sides);
        assert_eq!(element_padding(&element), sides);
        assert_eq!(
            with_layout_padding(&element.layout, 6.),
            ElementLayout::Stack {
                direction: StackDirection::Row,
                gap: 8.,
                padding: 6.,
                align: StackAlign::Start,
                justify: StackJustify::Start,
                wrap: false
            }
        );
    }

    #[test]
    fn authored_props_cache_hits_and_invalidates_on_code_or_base_change() {
        use super::{
            AUTHORED_PROPS_CACHE, AuthoredPropsCache, AuthoredSessionScope,
            cached_animation_spec, cached_authored_editable_text, cached_hover_effect,
            cached_resolve_element_style,
        };

        AUTHORED_PROPS_CACHE.with(|cache| *cache.borrow_mut() = AuthoredPropsCache::default());

        let page_id = Uuid::new_v4();
        let size_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let project_id = Uuid::new_v4();
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let html = format!(
            "<button class=\"cta\" data-d=\"{id_a}\">Sign up</button><p class=\"copy\" data-d=\"{id_b}\">Details</p>"
        );
        let css = format!(
            ".cta {{ background-color: #112233; color: #ffffff; }}\n\
             .cta:hover {{ transform: translateY(-4px); }}\n\
             [data-d=\"{id_a}\"] {{ animation: desegnos-float 2s ease-in-out 0s infinite; }}\n\
             .copy {{ color: #445566; }}"
        );
        let base_a = empty_element(
            ElementKind::Button,
            desegnos_core::Rect {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 40.,
            },
        )
        .style;
        let base_b = empty_element(
            ElementKind::Text,
            desegnos_core::Rect {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 24.,
            },
        )
        .style;
        let scope = |revision: u64, html: &str, css: &str| {
            Some(AuthoredSessionScope {
                session_id,
                project_id,
                revision,
                history_position: revision as usize,
                page_id,
                size_id,
                html_len: html.len(),
                css_len: css.len(),
            })
        };

        // First call populates cache and matches uncached core functions exactly.
        let s1 = cached_resolve_element_style(scope(1, &html, &css), page_id, size_id, &html, &css, id_a, &base_a);
        assert_eq!(s1, desegnos_core::resolve_element_style_from_code(&html, &css, id_a, &base_a));
        let t1 = cached_authored_editable_text(scope(1, &html, &css), page_id, size_id, &html, &css, id_a, true);
        assert_eq!(t1, desegnos_core::authored_editable_text(&html, id_a, true));
        let h1 = cached_hover_effect(scope(1, &html, &css), page_id, size_id, &html, &css, id_a);
        assert_eq!(h1, desegnos_core::read_hover_effect_for_element(&html, &css, id_a));
        assert_eq!(h1, "lift");
        let a1 = cached_animation_spec(scope(1, &html, &css), page_id, size_id, &html, &css, id_a);
        assert_eq!(a1, desegnos_core::read_animation_spec(&css, &id_a.to_string()));

        let misses = || {
            AUTHORED_PROPS_CACHE.with(|cache| {
                let c = cache.borrow();
                (c.style_misses, c.text_misses, c.hover_misses, c.anim_misses)
            })
        };
        assert_eq!(misses(), (1, 1, 1, 1));

        // Repeated calls on the same frame and across an unrelated revision bump hit the cache.
        for rev in [1, 2] {
            assert_eq!(
                cached_resolve_element_style(scope(rev, &html, &css), page_id, size_id, &html, &css, id_a, &base_a),
                s1
            );
            assert_eq!(
                cached_authored_editable_text(scope(rev, &html, &css), page_id, size_id, &html, &css, id_a, true),
                t1
            );
            assert_eq!(
                cached_hover_effect(scope(rev, &html, &css), page_id, size_id, &html, &css, id_a),
                h1
            );
            assert_eq!(
                cached_animation_spec(scope(rev, &html, &css), page_id, size_id, &html, &css, id_a),
                a1
            );
        }
        assert_eq!(misses(), (1, 1, 1, 1));

        // Second element on the same layout shares the layout entry and caches independently.
        let sb = cached_resolve_element_style(scope(2, &html, &css), page_id, size_id, &html, &css, id_b, &base_b);
        assert_eq!(sb, desegnos_core::resolve_element_style_from_code(&html, &css, id_b, &base_b));
        assert_eq!(
            cached_resolve_element_style(scope(2, &html, &css), page_id, size_id, &html, &css, id_b, &base_b),
            sb
        );
        assert_eq!(misses(), (2, 1, 1, 1));

        // Changing base style on the same element recomputes resolved style cleanly.
        let mut changed_base = base_a.clone();
        changed_base.opacity = 0.5;
        let s_changed_base = cached_resolve_element_style(
            scope(2, &html, &css),
            page_id,
            size_id,
            &html,
            &css,
            id_a,
            &changed_base,
        );
        assert_eq!(
            s_changed_base,
            desegnos_core::resolve_element_style_from_code(&html, &css, id_a, &changed_base)
        );
        assert_eq!(misses(), (3, 1, 1, 1));

        // Editing HTML/CSS invalidates the layout cache entry.
        let html2 = format!(
            "<button class=\"cta\" data-d=\"{id_a}\">Get started</button><p class=\"copy\" data-d=\"{id_b}\">Details</p>"
        );
        let css2 = ".cta { background-color: #445566; }\n.cta:hover { opacity: 0.7; }";
        let s2 = cached_resolve_element_style(scope(3, &html2, css2), page_id, size_id, &html2, css2, id_a, &base_a);
        assert_eq!(s2, desegnos_core::resolve_element_style_from_code(&html2, css2, id_a, &base_a));
        assert_ne!(s2, s1);
        let t2 = cached_authored_editable_text(scope(3, &html2, css2), page_id, size_id, &html2, css2, id_a, true);
        assert_eq!(t2, desegnos_core::AuthoredTextStatus::Editable("Get started".into()));
        let h2 = cached_hover_effect(scope(3, &html2, css2), page_id, size_id, &html2, css2, id_a);
        assert_eq!(h2, "fade");
        assert_eq!(misses(), (4, 2, 2, 1));
    }

    #[test]
    fn round_only_style_patch_after_alternative_switch_preserves_staging_opacity() {
        use super::partial_style_patch;
        use desegnos_core::{Appearance, Command, PageCode, Project, Viewport};

        let mut staging = Project::new(
            "Staging".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = staging.pages[0].id;
        let size_id = staging.pages[0].sizes[0].id;
        let element = empty_element(
            ElementKind::Box,
            desegnos_core::Rect {
                x: 10.,
                y: 20.,
                width: 120.,
                height: 60.,
            },
        );
        let el_id = element.id;
        let live_style = element.style.clone();
        staging.pages[0].sizes[0].elements.push(element);
        staging.pages[0].sizes[0].code = Some((PageCode {
            html: format!("<div class=\"card\" data-d=\"{el_id}\">Staging</div>"),
            css: ".card { opacity: 0.75; }".into(),
            js: String::new(),
        }).into());

        // Simulate a stale display style carrying Main's 25% opacity into Properties.
        let mut stale_display_style = live_style.clone();
        stale_display_style.opacity = 0.25;

        let mut patch = partial_style_patch(
            Some(&live_style),
            &stale_display_style,
            el_id,
            |style| style.radius = 12.0,
        );
        patch.size_id = Some(size_id);

        let updated = staging
            .apply(
                staging.revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![patch],
                },
            )
            .expect("apply round-only edit");
        let css = &updated.pages[0].sizes[0].code.as_ref().unwrap().css;
        assert!(
            css.contains("border-radius: calc(12 * var(--desegnos-unit,1px));"),
            "expected border-radius folded into .card CSS, got:\n{css}"
        );
        assert!(
            !css.contains("opacity: 0.25"),
            "round-only edit must not persist stale opacity from another alternative:\n{css}"
        );
        assert!(
            css.contains("opacity: 0.75;"),
            "original Staging opacity declaration must remain intact:\n{css}"
        );
    }

    #[test]
    fn size_limit_fields_distinguish_width_and_height_limits() {
        let sizing = ElementSizing {
            min_width: Some(120.),
            max_width: Some(640.),
            min_height: Some(40.),
            max_height: Some(320.),
            ..Default::default()
        };
        let fields = size_limit_fields(&sizing);
        let prefixes: Vec<&str> = fields.iter().map(|(_, prefix, _)| *prefix).collect();
        assert_eq!(prefixes, vec!["Min W", "Max W", "Min H", "Max H"]);
        assert_eq!(fields[0].2, Some(120.));
        assert_eq!(fields[1].2, Some(640.));
        assert_eq!(fields[2].2, Some(40.));
        assert_eq!(fields[3].2, Some(320.));
    }

    #[test]
    fn replacing_linked_instance_image_overrides_only_that_instance() {
        use super::instance_image_override_command;
        use desegnos_core::{
            Appearance, Command, ElementKind, LinkedDefinition, Project, Rect, Viewport,
            empty_element, resolve_layout_elements,
        };

        const PNG_A: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        const PNG_B: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR4nGM4IScHRwzEcQCxYxBBO0tjggAAAABJRU5ErkJggg==";

        let mut project = Project::new(
            "LinkedImages".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let rect = Rect {
            x: 20.,
            y: 20.,
            width: 120.,
            height: 120.,
        };
        let master_seed = empty_element(ElementKind::Image, rect);
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![master_seed],
                    picture_data_uri: Some(PNG_A.into()),
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let mut master = project.pages[0].sizes[0].elements[0].clone();
        master.rect.x = 0.;
        master.rect.y = 0.;
        let master_pic = master.image.expect("master image stored");
        let def_id = Uuid::new_v4();
        project.linked.insert(
            def_id,
            LinkedDefinition {
                id: def_id,
                name: "Avatar".into(),
                master,
            },
        );
        let mut inst_1 = empty_element(ElementKind::Image, rect);
        inst_1.link = Some(def_id);
        let inst_1_id = inst_1.id;
        let mut inst_2 = empty_element(
            ElementKind::Image,
            Rect { x: 200., ..rect },
        );
        inst_2.link = Some(def_id);
        let inst_2_id = inst_2.id;
        project.pages[0].sizes[0].elements = vec![inst_1, inst_2].into();

        let command = instance_image_override_command(
            &project,
            page_id,
            size_id,
            inst_1_id,
            PNG_B.into(),
            None,
        )
        .expect("linked instance emits SetComponentOverrides");
        assert!(matches!(
            &command,
            Command::SetComponentOverrides {
                element_id,
                picture_data_uri: Some(uri),
                ..
            } if *element_id == inst_1_id && uri == PNG_B
        ));
        project = project.apply(project.revision, command).unwrap();

        let first = project.element(inst_1_id).unwrap().1;
        let second = project.element(inst_2_id).unwrap().1;
        assert_eq!(first.link, Some(def_id), "instance stays linked");
        let override_pic = first
            .meta
            .component_overrides
            .image
            .expect("instance records image override");
        assert_ne!(override_pic, master_pic);
        assert_eq!(project.linked[&def_id].master.image, Some(master_pic));
        assert_eq!(second.meta.component_overrides.image, None);

        let resolved = resolve_layout_elements(&project, &project.pages[0], size_id);
        assert_eq!(resolved[0].image, Some(override_pic));
        assert_eq!(resolved[1].image, Some(master_pic));

        // Reset overrides restores the master image on instance 1.
        project = project
            .apply(
                project.revision,
                Command::ResetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: inst_1_id,
                },
            )
            .unwrap();
        let first = project.element(inst_1_id).unwrap().1;
        assert_eq!(first.meta.component_overrides.image, None);
        let resolved = resolve_layout_elements(&project, &project.pages[0], size_id);
        assert_eq!(resolved[0].image, Some(master_pic));
    }

    #[test]
    fn animation_and_state_transform_fields_round_trip() {
        use super::{
            format_animation_declaration, format_state_transform, parse_animation_fields,
            parse_state_transform,
        };

        let (name, dur, delay, easing, loop_forever) =
            parse_animation_fields("shimmer 2.5s ease-in-out 200ms infinite");
        assert_eq!(name, "shimmer");
        assert!((dur - 2.5).abs() < 1e-6);
        assert!((delay - 0.2).abs() < 1e-6);
        assert_eq!(easing, "ease-in-out");
        assert!(loop_forever);
        assert_eq!(
            format_animation_declaration(&name, dur, delay, easing, loop_forever),
            "shimmer 2.5s ease-in-out 0.2s infinite"
        );

        let mut decls = BTreeMap::new();
        decls.insert("transform".into(), "translateY(-4px) scale(1.06)".into());
        let (scale, mx, my) = parse_state_transform(&decls);
        assert_eq!(scale, Some(106.0));
        assert_eq!(mx, None);
        assert_eq!(my, Some(-4.0));
        assert_eq!(
            format_state_transform(scale, mx, my).as_deref(),
            Some("translateY(-4px) scale(1.06)")
        );
        assert_eq!(
            format_state_transform(Some(100.0), Some(0.0), Some(0.0)).as_deref(),
            Some("scale(1)")
        );
        assert_eq!(format_state_transform(None, Some(0.0), Some(0.0)), None);
    }

    #[test]
    fn state_preview_css_includes_authored_and_overridden_active_declarations() {
        use super::super::property_behaviour::{build_state_preview_css, ensure_important};

        assert_eq!(ensure_important("scale(2)"), "scale(2) !important");
        assert_eq!(ensure_important("scale(2) !important"), "scale(2) !important");

        let id = Uuid::new_v4();
        let html = format!(r##"<a class="download" data-d="{id}" href="/dl">Download</a>"##);
        let authored_css = "a.download:active { transform: scale(1); opacity: 0.85; }\n";
        let preview_authored =
            build_state_preview_css(&html, authored_css, &[id], "active").expect("authored preview");
        assert!(preview_authored.contains("transform: scale(1) !important;"));
        assert!(preview_authored.contains("opacity: 0.85 !important;"));

        let mut patch = BTreeMap::new();
        patch.insert("transform".into(), Some(ensure_important("scale(2)")));
        let updated_css =
            desegnos_core::patch_managed_css(authored_css, &format!("{id}:active"), None, &patch);
        let preview_updated =
            build_state_preview_css(&html, &updated_css, &[id], "active").expect("updated preview");
        assert!(preview_updated.contains("transform: scale(2) !important;"));
        assert!(preview_updated.contains("opacity: 0.85 !important;"));
        assert!(build_state_preview_css(&html, &updated_css, &[id], "default").is_none());

        // Native button (no authored HTML, only managed :active CSS) also previews both properties.
        let native_id = Uuid::new_v4();
        let mut native_patch = BTreeMap::new();
        native_patch.insert("opacity".into(), Some(ensure_important("0.50")));
        native_patch.insert("transform".into(), Some(ensure_important("scale(2)")));
        let native_css =
            desegnos_core::patch_managed_css("", &format!("{native_id}:active"), None, &native_patch);
        let native_preview =
            build_state_preview_css("", &native_css, &[native_id], "active").expect("native preview");
        assert!(native_preview.contains("opacity: 0.50 !important;"));
        assert!(native_preview.contains("transform: scale(2) !important;"));
    }

    #[test]
    fn removing_state_override_restores_native_and_preserves_shared_authored_css() {
        use super::{is_neutralized_css_value, remove_state_override_css, state_override_summary};

        // 1. Native button: removing scale removes transform cleanly while keeping hover fill.
        let native_id = Uuid::new_v4();
        let mut native_patch = BTreeMap::new();
        native_patch.insert("transform".into(), Some("scale(1.05) !important".into()));
        native_patch.insert("background-color".into(), Some("#1d4ed8 !important".into()));
        let native_css =
            desegnos_core::patch_managed_css("", &format!("{native_id}:hover"), None, &native_patch);
        let after_native = remove_state_override_css(
            "",
            &native_css,
            native_id,
            "hover",
            "transform",
            "none",
        );
        let native_decls = desegnos_core::read_state_declarations("", &after_native, native_id, "hover");
        assert!(!native_decls.contains_key("transform"));
        assert_eq!(
            native_decls.get("background-color").map(String::as_str),
            Some("#1d4ed8")
        );
        assert_eq!(state_override_summary(&native_decls), "Fill");

        // 2. Shared authored CTA rule: removing scale on CTA A leaves `.cta:hover` intact for CTA B.
        let cta_a = Uuid::new_v4();
        let cta_b = Uuid::new_v4();
        let html = format!(
            r#"<button class="cta" data-d="{cta_a}">A</button><button class="cta" data-d="{cta_b}">B</button>"#
        );
        let shared_css = ".cta:hover { transform: scale(1.05); background-color: #1d4ed8; }\n";
        let after_a =
            remove_state_override_css(&html, shared_css, cta_a, "hover", "transform", "none");
        assert!(
            after_a.contains(".cta:hover { transform: scale(1.05); background-color: #1d4ed8; }"),
            "shared authored CSS rule must not be rewritten"
        );
        let decls_a = desegnos_core::read_state_declarations(&html, &after_a, cta_a, "hover");
        let decls_b = desegnos_core::read_state_declarations(&html, &after_a, cta_b, "hover");
        assert!(
            decls_a
                .get("transform")
                .is_some_and(|v| is_neutralized_css_value(v)),
            "CTA A transform should be neutralized"
        );
        assert_eq!(state_override_summary(&decls_a), "Fill");
        assert_eq!(
            decls_b.get("transform").map(String::as_str),
            Some("scale(1.05)"),
            "CTA B must remain unaffected"
        );
        assert_eq!(state_override_summary(&decls_b), "Fill, Scale");

        // 3. Explicit 100% Hover Scale override on authored CTA: visible, and removing just that
        //    override reveals the underlying authored 105% scale while leaving CTA B untouched.
        let mut explicit_100 = BTreeMap::new();
        explicit_100.insert("transform".into(), Some("scale(1) !important".into()));
        let with_100 = desegnos_core::patch_managed_css(
            shared_css,
            &format!("{cta_a}:hover"),
            None,
            &explicit_100,
        );
        let decls_100 = desegnos_core::read_state_declarations(&html, &with_100, cta_a, "hover");
        assert_eq!(super::parse_state_transform(&decls_100).0, Some(100.0));
        let revealed =
            remove_state_override_css(&html, &with_100, cta_a, "hover", "transform", "none");
        let decls_revealed =
            desegnos_core::read_state_declarations(&html, &revealed, cta_a, "hover");
        assert_eq!(super::parse_state_transform(&decls_revealed).0, Some(105.0));
        assert!(revealed.contains(".cta:hover { transform: scale(1.05); background-color: #1d4ed8; }"));
    }

    #[test]
    fn aria_switch_and_disabled_controls_emit_attribute_selectors_while_native_emit_pseudos() {
        let switch_id = Uuid::new_v4();
        let checkbox_id = Uuid::new_v4();
        let aria_dis_id = Uuid::new_v4();
        let native_btn_id = Uuid::new_v4();
        let html = format!(
            r#"<div role="switch" aria-checked="true" data-d="{switch_id}"></div>
               <input type="checkbox" data-d="{checkbox_id}">
               <div role="button" aria-disabled="true" data-d="{aria_dis_id}">Off</div>
               <button data-d="{native_btn_id}">Send</button>"#
        );

        let sw_caps = desegnos_core::element_html_control_capabilities(&html, switch_id);
        assert!(sw_caps.supports_checked());
        assert_eq!(sw_caps.selector_suffix("checked"), "[aria-checked=\"true\"]");

        let cb_caps = desegnos_core::element_html_control_capabilities(&html, checkbox_id);
        assert!(cb_caps.supports_checked());
        assert_eq!(cb_caps.selector_suffix("checked"), ":checked");

        let ad_caps = desegnos_core::element_html_control_capabilities(&html, aria_dis_id);
        assert!(ad_caps.supports_disabled());
        assert_eq!(ad_caps.selector_suffix("disabled"), "[aria-disabled=\"true\"]");

        let nb_caps = desegnos_core::element_html_control_capabilities(&html, native_btn_id);
        assert!(nb_caps.supports_disabled());
        assert_eq!(nb_caps.selector_suffix("disabled"), ":disabled");

        // Writing Checked fill on ARIA switch emits [data-d="..."][aria-checked="true"] and reads back.
        let mut patch = BTreeMap::new();
        patch.insert("background-color".into(), Some("#1d4ed8 !important".into()));
        let sw_selector = format!("{switch_id}{}", sw_caps.selector_suffix("checked"));
        let css = desegnos_core::patch_managed_css("", &sw_selector, None, &patch);
        assert!(
            css.contains(&format!("[data-d=\"{switch_id}\"][aria-checked=\"true\"]")),
            "expected ARIA attribute selector, got: {css}"
        );
        assert!(!css.contains(":checked"));
        let read_back = desegnos_core::read_state_declarations(&html, &css, switch_id, "checked");
        assert_eq!(
            read_back.get("background-color").map(String::as_str),
            Some("#1d4ed8")
        );

        // Removing the managed override cleans it back up.
        let cleaned = super::remove_state_override_css_with_suffix(
            &html,
            &css,
            switch_id,
            "checked",
            sw_caps.selector_suffix("checked"),
            "background-color",
            "transparent",
        );
        let after_clean =
            desegnos_core::read_state_declarations(&html, &cleaned, switch_id, "checked");
        assert!(!after_clean.contains_key("background-color"));
    }

    #[test]
    fn editing_transition_duration_preserves_custom_easing_and_multi_entries() {
        assert_eq!(
            super::parse_transition_custom_easing("opacity 1.43s steps(2,end)").as_deref(),
            Some("steps(2,end)")
        );
        assert_eq!(
            super::parse_transition_custom_easing("transform 0.4s cubic-bezier(0.2, 0.8, 0.2, 1)")
                .as_deref(),
            Some("cubic-bezier(0.2, 0.8, 0.2, 1)")
        );
        assert_eq!(
            super::parse_transition_custom_easing("all 0.2s ease-out"),
            None
        );

        // Editing only Duration replaces 1.43s with 0.73s and preserves steps(2,end).
        assert_eq!(
            super::replace_transition_duration_in_raw("opacity 1.43s steps(2,end)", 0.73),
            "opacity 0.73s steps(2,end)"
        );
        // Preserves delay (second time token) and spaces inside parens.
        assert_eq!(
            super::replace_transition_duration_in_raw("opacity 1.43s steps(2, end) 0.1s", 0.73),
            "opacity 0.73s steps(2, end) 0.1s"
        );
        // Multi-entry transitions keep each entry's property and easing intact.
        assert_eq!(
            super::replace_transition_duration_in_raw(
                "opacity 1.43s cubic-bezier(0.2, 0.8, 0.2, 1), transform 0.5s ease-out",
                0.73
            ),
            "opacity 0.73s cubic-bezier(0.2, 0.8, 0.2, 1), transform 0.73s ease-out"
        );
        // Explicit easing replacement swaps only the timing function.
        assert_eq!(
            super::replace_transition_easing_in_raw("opacity 0.73s steps(2,end)", "ease-out"),
            "opacity 0.73s ease-out"
        );
    }

    #[test]
    fn removing_transition_neutralizes_authored_without_touching_siblings_and_clears_managed() {
        let cta_a = Uuid::new_v4();
        let cta_b = Uuid::new_v4();
        let html = format!(
            r#"<a class="download" data-d="{cta_a}">A</a><a class="download" data-d="{cta_b}">B</a>"#
        );
        let authored_multi =
            ".download { transition: opacity 1.43s steps(2,end) 0.12s, transform 370ms cubic-bezier(.2,.1,.4,1) 50ms; }\n";

        // 1. Removing authored multi-entry transition on CTA A neutralizes CTA A only.
        let (after_a, _, patch_a) = super::remove_base_css_override(
            &html,
            authored_multi,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert_eq!(patch_a.as_deref(), Some("none !important"));
        assert!(after_a.contains(authored_multi.trim()));
        let resolved_a = desegnos_core::resolve_element_css_property_for_width(
            &html,
            &after_a,
            cta_a,
            "transition",
            1440.0,
        );
        assert!(
            resolved_a
                .as_deref()
                .is_none_or(super::is_neutralized_css_value),
            "CTA A transition should be neutralized, got: {resolved_a:?}"
        );
        let resolved_b = desegnos_core::resolve_element_css_property_for_width(
            &html,
            &after_a,
            cta_b,
            "transition",
            1440.0,
        );
        assert_eq!(
            resolved_b.as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s, transform 370ms cubic-bezier(.2,.1,.4,1) 50ms")
        );

        // 2. Removing a transition added in Properties clears it cleanly without `none !important`.
        let native_id = Uuid::new_v4();
        let mut add_patch = BTreeMap::new();
        add_patch.insert("transition".into(), Some("all 0.2s ease".into()));
        let added_css = desegnos_core::patch_managed_css("", &native_id.to_string(), None, &add_patch);
        let (cleared_native, _, native_patch) = super::remove_base_css_override(
            "",
            &added_css,
            native_id,
            "transition",
            1440.0,
            "none",
        );
        assert_eq!(native_patch, None);
        assert!(!cleared_native.contains("transition"));

        // 3. Removing a managed override on an authored transition reveals the authored rule first,
        //    and a second remove neutralizes it for CTA A only.
        let mut override_patch = BTreeMap::new();
        override_patch.insert(
            "transition".into(),
            Some("opacity 0.73s steps(2,end) 0.12s, transform 0.73s cubic-bezier(.2,.1,.4,1) 50ms".into()),
        );
        let with_override = desegnos_core::patch_managed_css(
            authored_multi,
            &cta_a.to_string(),
            None,
            &override_patch,
        );
        let (revealed, _, rev_patch) = super::remove_base_css_override(
            &html,
            &with_override,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert_eq!(rev_patch, None);
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &html,
                &revealed,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s, transform 370ms cubic-bezier(.2,.1,.4,1) 50ms")
        );
        let (neutralized_second, _, sec_patch) = super::remove_base_css_override(
            &html,
            &revealed,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert_eq!(sec_patch.as_deref(), Some("none !important"));
        assert!(
            desegnos_core::resolve_element_css_property_for_width(
                &html,
                &neutralized_second,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref()
            .is_none_or(super::is_neutralized_css_value)
        );

        // 4. Higher-specificity authored `!important` rule (`main#hero a.download { ... !important }`):
        //    both removal and duration-only override beat the cascade for CTA A while leaving CTA B intact.
        let hero_html = format!(
            r#"<main id="hero"><a class="download" data-d="{cta_a}">A</a><a class="download" data-d="{cta_b}">B</a></main>"#
        );
        let hero_css =
            "main#hero a.download { transition: opacity 1.43s steps(2,end) 0.12s !important; }\n";
        let (hero_removed, hero_rm_sel, hero_rm_val) = super::remove_base_css_override(
            &hero_html,
            hero_css,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert!(hero_rm_sel.ends_with(super::HIGH_SPECIFICITY_SELECTOR_SUFFIX));
        assert_eq!(hero_rm_val.as_deref(), Some("none !important"));
        assert!(hero_removed.contains(hero_css.trim()));
        assert!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &hero_removed,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref()
            .is_none_or(super::is_neutralized_css_value)
        );
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &hero_removed,
                cta_b,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s")
        );

        // Duration-only edit on the same high-specificity `!important` rule wins for CTA A only.
        let edited_dur = super::replace_transition_duration_in_raw(
            "opacity 1.43s steps(2,end) 0.12s !important",
            0.73,
        );
        assert_eq!(edited_dur, "opacity 0.73s steps(2,end) 0.12s");
        let (hero_edited, hero_ed_sel, hero_ed_val) = super::apply_base_css_override(
            &hero_html,
            hero_css,
            cta_a,
            "transition",
            1440.0,
            &edited_dur,
        );
        assert!(hero_ed_sel.ends_with(super::HIGH_SPECIFICITY_SELECTOR_SUFFIX));
        assert_eq!(
            hero_ed_val.as_deref(),
            Some("opacity 0.73s steps(2,end) 0.12s !important")
        );
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &hero_edited,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 0.73s steps(2,end) 0.12s")
        );
        // Removing that override reveals the authored 1.43s transition cleanly.
        let (hero_revealed, _, hero_rev_val) = super::remove_base_css_override(
            &hero_html,
            &hero_edited,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert_eq!(hero_rev_val, None);
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &hero_revealed,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s")
        );

        // 5. Layered authored `!important` rule (`@layer components { main#hero a.download { ... !important } }`):
        //    emits `@layer desegnos-override;` before `@layer components` so CTA A beats the layered `!important`
        //    cascade while CTA B and the shared layered rule remain intact.
        let layered_css =
            "@layer components {\n  main#hero a.download { transition: opacity 1.43s steps(2,end) 0.12s !important; }\n}\n";
        let (layered_removed, layered_rm_sel, layered_rm_val) = super::remove_base_css_override(
            &hero_html,
            layered_css,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert!(layered_rm_sel.ends_with(super::HIGH_SPECIFICITY_SELECTOR_SUFFIX));
        assert_eq!(layered_rm_val.as_deref(), Some("none !important"));
        assert!(
            layered_removed.starts_with("@layer desegnos-override;\n"),
            "expected leading @layer desegnos-override; declaration, got:\n{layered_removed}"
        );
        assert!(layered_removed.contains("@layer components {"));
        assert!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &layered_removed,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref()
            .is_none_or(super::is_neutralized_css_value),
            "CTA A should be neutralized over layered !important"
        );
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &layered_removed,
                cta_b,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s")
        );

        // Duration-only edit on the layered `!important` rule also wins for CTA A only.
        let (layered_edited, _, _) = super::apply_base_css_override(
            &hero_html,
            layered_css,
            cta_a,
            "transition",
            1440.0,
            "opacity 0.73s steps(2,end) 0.12s",
        );
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &layered_edited,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 0.73s steps(2,end) 0.12s")
        );
        // Removing that override cleans up the empty @layer desegnos-override block and reveals 1.43s.
        let (layered_revealed, _, _) = super::remove_base_css_override(
            &hero_html,
            &layered_edited,
            cta_a,
            "transition",
            1440.0,
            "none",
        );
        assert!(!layered_revealed.contains("@layer desegnos-override"));
        assert_eq!(
            desegnos_core::resolve_element_css_property_for_width(
                &hero_html,
                &layered_revealed,
                cta_a,
                "transition",
                1440.0,
            )
            .as_deref(),
            Some("opacity 1.43s steps(2,end) 0.12s")
        );
    }
}
