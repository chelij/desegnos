use super::*;
use super::property_fields::{FieldRule, LabeledText, NumberFieldPrefix};
use desegnos_core::{
    BoxBorderLineStyle, ElementLayout, ElementPadding, ElementPatch, ElementSizing, ElementStyle,
    ElementTextStyle, InputType, SharedPageCode, SizingMode, TextAlign, apply_base_css_override,
    format_animation_declaration, format_state_transform, format_transition_declaration,
    is_neutralized_css_value, limits, neutral_value_for_state_prop, parse_animation_fields,
    parse_outline_colour, parse_state_transform, parse_transition_custom_easing,
    parse_transition_fields, remove_base_css_override,
    replace_transition_duration_in_raw, replace_transition_easing_in_raw, split_top_level_commas,
    state_override_summary,
};
#[cfg(test)]
use desegnos_core::{HIGH_SPECIFICITY_SELECTOR_SUFFIX, remove_state_override_css, remove_state_override_css_with_suffix};

type StyleClick = Box<dyn Fn(&mut AppView, &mut Context<AppView>)>;

const LAYOUT_CONTROL_RAIL: f32 = 62.;

const CSS_CORNER_RADIUS: [&str; 4] = [
    "border-top-left-radius", "border-top-right-radius",
    "border-bottom-right-radius", "border-bottom-left-radius",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineCommitOutcome {
    QueuedEdit,
    UnchangedNoop,
    Refused,
}

#[derive(Clone, Debug, PartialEq)]
struct CssRadiusAxis {
    value: f64,
    unit: &'static str,
    css: String,
}

#[derive(Clone, Debug, PartialEq)]
struct CssCornerRadius {
    x: CssRadiusAxis,
    y: CssRadiusAxis,
}

fn radius_axis_tokens(value: &str) -> Option<[&str; 2]> {
    let mut depth = 0usize;
    let mut start = None;
    let mut tokens = Vec::new();
    for (i, ch) in value.char_indices() {
        if ch.is_ascii_whitespace() && depth == 0 {
            if let Some(s) = start.take() { tokens.push(&value[s..i]); }
            continue;
        }
        start.get_or_insert(i);
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    if let Some(s) = start { tokens.push(&value[s..]); }
    match tokens.as_slice() {
        [x] => Some([x, x]),
        [x, y] => Some([x, y]),
        _ => None,
    }
}

fn radius_axis_number(token: &str) -> Option<(f64, &'static str)> {
    let (number, unit) = if let Some(n) = token.strip_suffix('%') { (n, "%") }
        else if let Some(n) = token.strip_suffix("px") { (n, "px") }
        else if token == "0" { (token, "px") } else { return None; };
    number.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.).map(|n| (n, unit))
}

fn css_corner_radius(authored: Option<&str>, computed: Option<&str>) -> Option<CssCornerRadius> {
    let original = authored.and_then(radius_axis_tokens).or_else(|| computed.and_then(radius_axis_tokens))?;
    let computed = computed.and_then(radius_axis_tokens);
    let axis = |i: usize| {
        let (value, unit) = radius_axis_number(original[i])
            .or_else(|| computed.and_then(|tokens| radius_axis_number(tokens[i])))?;
        Some(CssRadiusAxis { value, unit, css: original[i].to_owned() })
    };
    Some(CssCornerRadius { x: axis(0)?, y: axis(1)? })
}

fn radius_value_css(value: f64, unit: &str) -> String {
    let value = (value.max(0.) * 100.).round() / 100.;
    if unit == "%" { format!("{value}%") }
    else { format!("calc({value} * var(--desegnos-unit,1px))") }
}

fn radius_corner_value(corner: &CssCornerRadius, axis: Option<usize>, value: f64, unit: &str) -> String {
    let replacement = radius_value_css(value, unit);
    match axis {
        Some(0) => format!("{replacement} {}", corner.y.css),
        Some(_) => format!("{} {replacement}", corner.x.css),
        None => replacement,
    }
}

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
    shared_code: Option<(SharedPageCode, u64)>,
    fingerprint: CodeFingerprint,
    last_scope: Option<AuthoredSessionScope>,
    resolved_styles: std::collections::HashMap<Uuid, (ElementStyle, ElementStyle)>,
    resolved_layouts: std::collections::HashMap<Uuid, (ElementLayout, ElementLayout)>,
    editable_text: std::collections::HashMap<(Uuid, bool), desegnos_core::AuthoredTextStatus>,
    #[cfg(test)]
    hover_effects: std::collections::HashMap<Uuid, &'static str>,
    animation_specs: std::collections::HashMap<Uuid, (&'static str, f64, f64, bool)>,
    filter_previews: std::collections::HashMap<Uuid, (AuthoredSessionScope, Option<desegnos_core::BrowserLayerContainers>, desegnos_core::DocumentFilterPreview)>,
    photo_chains: std::collections::HashMap<Uuid,(AuthoredSessionScope,Option<desegnos_core::BrowserLayerContainers>,std::result::Result<desegnos_core::PhotoFilterChain,String>)>,
    control_caps: std::collections::HashMap<Uuid, desegnos_core::ControlStateCapabilities>,
    pseudo_decorations: std::collections::HashMap<Uuid, Vec<desegnos_core::PseudoDecoration>>,
    state_effects: std::collections::HashMap<(Uuid, String, u32), (Option<desegnos_core::BrowserLayerContainers>, BTreeMap<String, String>)>,
    icon_ownership: std::collections::HashMap<Uuid, Option<desegnos_core::DocumentIconOwnership>>,
    dot_patterns: std::collections::HashMap<(Uuid, u32), (Option<desegnos_core::BrowserLayerContainers>, Option<(String, bool)>)>,
    appear_on_scroll: std::collections::HashMap<Uuid, std::result::Result<Option<desegnos_core::AppearOnScroll>, String>>,
    authored_css_fills: std::collections::HashMap<(Uuid, u32), (Option<desegnos_core::BrowserLayerContainers>, String, Option<&'static str>)>,
    managed_css: std::collections::HashMap<(Uuid, u32), (Option<desegnos_core::BrowserLayerContainers>, BTreeMap<String, String>)>,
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
        code: Option<&SharedPageCode>,
        html: &str,
        css: &str,
    ) -> &mut AuthoredLayoutCacheEntry {
        if let Some(shared) = code {
            if let Some(pos) = self.entries.iter().position(|entry| {
                entry.page_id == page_id
                    && entry.size_id == size_id
                    && entry
                        .shared_code
                        .as_ref()
                        .is_some_and(|(cached, ver)| cached.same_snapshot(shared) && *ver == shared.version())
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
                    shared_code: Some((shared.clone(), shared.version())),
                    fingerprint: CodeFingerprint {
                        html_hash: 0,
                        html_len: shared.html.len(),
                        css_hash: 0,
                        css_len: shared.css.len(),
                    },
                    last_scope: scope,
                    resolved_styles: std::collections::HashMap::new(),
                    resolved_layouts: std::collections::HashMap::new(),
                    editable_text: std::collections::HashMap::new(),
                    #[cfg(test)]
                    hover_effects: std::collections::HashMap::new(),
                    animation_specs: std::collections::HashMap::new(),
                filter_previews: std::collections::HashMap::new(),
                    photo_chains: std::collections::HashMap::new(),
                    control_caps: std::collections::HashMap::new(),
                    pseudo_decorations: std::collections::HashMap::new(),
                    state_effects: std::collections::HashMap::new(),
                    icon_ownership: std::collections::HashMap::new(),
                    dot_patterns: std::collections::HashMap::new(),
                    appear_on_scroll: std::collections::HashMap::new(),
                    authored_css_fills: std::collections::HashMap::new(),
                    managed_css: std::collections::HashMap::new(),
                },
            );
            return &mut self.entries[0];
        }
        if let Some(scope) = scope
            && let Some(pos) = self
                .entries
                .iter()
                .position(|entry| entry.shared_code.is_none() && entry.last_scope == Some(scope))
        {
            if pos > 0 {
                let entry = self.entries.remove(pos);
                self.entries.insert(0, entry);
            }
            return &mut self.entries[0];
        }
        let fingerprint = CodeFingerprint::new(html, css);
        if let Some(pos) = self.entries.iter().position(|entry| {
            entry.shared_code.is_none()
                && entry.page_id == page_id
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
                shared_code: None,
                fingerprint,
                last_scope: scope,
                resolved_styles: std::collections::HashMap::new(),
                resolved_layouts: std::collections::HashMap::new(),
                editable_text: std::collections::HashMap::new(),
                #[cfg(test)]
                hover_effects: std::collections::HashMap::new(),
                animation_specs: std::collections::HashMap::new(),
                filter_previews: std::collections::HashMap::new(),
                    photo_chains: std::collections::HashMap::new(),
                    control_caps: std::collections::HashMap::new(),
                    pseudo_decorations: std::collections::HashMap::new(),
                    state_effects: std::collections::HashMap::new(),
                    icon_ownership: std::collections::HashMap::new(),
                    dot_patterns: std::collections::HashMap::new(),
                    appear_on_scroll: std::collections::HashMap::new(),
                    authored_css_fills: std::collections::HashMap::new(),
                    managed_css: std::collections::HashMap::new(),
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
    cached_resolve_element_style_for_width(scope, page_id, size_id, None, None, html, css, id, base, 1280.0)
}

#[allow(clippy::too_many_arguments)]
fn cached_resolve_element_style_for_width(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    styles: Option<&desegnos_core::ProjectStyles>,
    code: Option<&SharedPageCode>,
    html: &str,
    css: &str,
    id: Uuid,
    base: &ElementStyle,
    width: f64,
) -> ElementStyle {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, code, html, css);
        if let Some((cached_base, resolved)) = entry.resolved_styles.get(&id)
            && cached_base == base
        {
            return resolved.clone();
        }
        let mut lens = match code {
            Some(shared) => desegnos_core::CascadeLens::from_shared(shared, width),
            None => desegnos_core::CascadeLens::new(html, css, width),
        };
        if let Some(styles) = styles {
            lens = lens.with_project_styles(styles);
        }
        let resolved = lens.element_style(id, base);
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

pub(super) fn resolve_pinned_colour_styles(style:&mut ElementStyle,styles:&desegnos_core::ProjectStyles,dark:bool){
    styles.resolve_colours(style,dark);
}

fn cached_resolve_element_layout_for_width(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    code: Option<&SharedPageCode>,
    html: &str,
    css: &str,
    id: Uuid,
    style: &ElementStyle,
    base: &ElementLayout,
    width: f64,
) -> ElementLayout {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, code, html, css);
        if let Some((cached_base, resolved)) = entry.resolved_layouts.get(&id)
            && cached_base == base
        {
            return resolved.clone();
        }
        let resolved = match code {
            Some(shared) => desegnos_core::resolve_element_layout_from_shared_code_for_width(
                shared, id, style, base, width,
            ),
            None => desegnos_core::resolve_element_layout_from_code_for_width(
                html, css, id, style, base, width,
            ),
        };
        entry
            .resolved_layouts
            .insert(id, (base.clone(), resolved.clone()));
        resolved
    })
}

#[cfg(test)]
fn cached_authored_editable_text(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
    allow_empty: bool,
) -> desegnos_core::AuthoredTextStatus {
    cached_authored_editable_text_for_code(scope, page_id, size_id, None, html, css, id, allow_empty)
}

fn cached_authored_editable_text_for_code(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    code: Option<&SharedPageCode>,
    html: &str,
    css: &str,
    id: Uuid,
    allow_empty: bool,
) -> desegnos_core::AuthoredTextStatus {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, code, html, css);
        if let Some(status) = entry.editable_text.get(&(id, allow_empty)) {
            return status.clone();
        }
        let effective_html = code.map_or(html, |shared| shared.html.as_str());
        let status = desegnos_core::authored_editable_text(effective_html, id, allow_empty);
        entry.editable_text.insert((id, allow_empty), status.clone());
        #[cfg(test)]
        {
            cache.text_misses += 1;
        }
        status
    })
}

#[cfg(test)]
fn cached_hover_effect(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
) -> &'static str {
    cached_hover_effect_for_width(scope, page_id, size_id, None, html, css, id, 1280.0)
}

#[cfg(test)]
fn cached_hover_effect_for_width(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    code: Option<&SharedPageCode>,
    html: &str,
    css: &str,
    id: Uuid,
    width: f64,
) -> &'static str {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, code, html, css);
        if let Some(&effect) = entry.hover_effects.get(&id) {
            return effect;
        }
        let effect = match code {
            Some(shared) => desegnos_core::read_hover_effect_from_shared_code(shared, id, width),
            None => desegnos_core::read_hover_effect_for_element(html, css, id),
        };
        entry.hover_effects.insert(id, effect);
        #[cfg(test)]
        {
            cache.hover_misses += 1;
        }
        effect
    })
}

#[cfg(test)]
fn cached_animation_spec(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
    css: &str,
    id: Uuid,
) -> (&'static str, f64, f64, bool) {
    cached_animation_spec_for_code(scope, page_id, size_id, None, html, css, id)
}

fn cached_animation_spec_for_code(
    scope: Option<AuthoredSessionScope>,
    page_id: Uuid,
    size_id: Uuid,
    code: Option<&SharedPageCode>,
    html: &str,
    css: &str,
    id: Uuid,
) -> (&'static str, f64, f64, bool) {
    AUTHORED_PROPS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = cache.entry_for(scope, page_id, size_id, code, html, css);
        if let Some(&spec) = entry.animation_specs.get(&id) {
            return spec;
        }
        let effective_css = code.map_or(css, |shared| shared.css.as_str());
        let spec = desegnos_core::read_animation_spec(effective_css, &id.to_string());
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
    if element.meta.document_icon { return "Icon".into(); }
    if let Some(shape)=element.meta.document_parametric{return shape.kind.label().into();}
    match &element.kind {
        ElementKind::Box => "Rectangle".into(),
        ElementKind::Input { input_type } => {
            let kw = input_type.html_keyword();
            let mut chars = kw.chars();
            let title = match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "Text".into(),
            };
            format!("{title} input")
        }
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
    let base = if hit.element.rotation.abs() > 1e-3 {
        app.unrotated_world_rect_for(hit)
    } else {
        app.effective_hit_rect(hit)
    };
    inspector_rect_relative_to_parent(app, hit, base)
}

fn inspector_position_rect(app: &AppView, hit: &Hit) -> Rect {
    let auto_fit = app.is_document_hit(hit)
        .then(|| app.auto_fit_group_quad(hit))
        .flatten();
    let live = auto_fit.map(|quad| quad.aabb()).unwrap_or_else(|| app.effective_hit_rect(hit));
    inspector_rect_relative_to_parent(app, hit, live)
}

fn inspector_rect_relative_to_parent(app: &AppView, hit: &Hit, live: Rect) -> Rect {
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
    let overrides = project.element(element_id)
        .filter(|(_, element)| element.link.is_some())
        .map(|(_, element)| element.meta.component_overrides.clone())
        .or_else(|| {
            let index = desegnos_core::DocumentComponentIndex::for_layout(project, page_id, size_id).ok()?;
            index.instance(element_id).map(|instance| instance.overrides.clone())
        })?;
    Some(Command::SetComponentOverrides {
        page_id,
        size_id,
        element_id,
        overrides,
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

    pub(super) fn photo_filter_geometry(&self,hit:&Hit)
        ->std::result::Result<Option<desegnos_core::BrowserLayerContainers>,String>{
        let project=self.session.project();
        let size=project.page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
        let code=size.document_source().ok_or("There is no document filter to edit.")?;
        if !code.has_container_queries(){return Ok(None);}
        if self.width_preview.is_some(){return Err("End width preview before editing filters.".into());}
        if let Some(geometry)=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision){
            return Ok(Some(geometry.clone()));
        }
        if self.display_project.is_some() || self.input_router.property_slider_drag().is_some(){
            let scope=self.authored_scope(hit.page,hit.size,&code.html,&code.css);
            if let Some(geometry)=AUTHORED_PROPS_CACHE.with(|cache|{
                let mut cache=cache.borrow_mut();
                let entry=cache.entry_for(Some(scope),hit.page,hit.size,Some(code),&code.html,&code.css);
                entry.photo_chains.get(&hit.element.id).filter(|(saved,_,_)|*saved==scope)
                    .and_then(|(_,g,_)|g.clone())
                    .or_else(||entry.filter_previews.get(&hit.element.id).filter(|(saved,_,_)|*saved==scope)
                        .and_then(|(_,g,_)|g.clone()))
            }){return Ok(Some(geometry));}
        }
        Err("Wait for the filter layout to finish measuring.".into())
    }

    pub(super) fn cached_photo_chain(&self,hit:&Hit)->std::result::Result<desegnos_core::PhotoFilterChain,String>{
        let project=self.session.project();
        let size=project.page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
        let code=size.document_source().ok_or("There is no document filter to edit.")?;
        let geometry=self.photo_filter_geometry(hit)?;
        let geometry=geometry.as_ref();
        let scope=self.authored_scope(hit.page,hit.size,&code.html,&code.css);
        AUTHORED_PROPS_CACHE.with(|cache|{
            let mut cache=cache.borrow_mut();
            let entry=cache.entry_for(Some(scope),hit.page,hit.size,Some(code),&code.html,&code.css);
            if let Some((cached_scope,cached_geometry,read))=entry.photo_chains.get(&hit.element.id)
                && *cached_scope==scope && cached_geometry.as_ref()==geometry {
                return read.clone();
            }
            let read=desegnos_core::read_photo_filter_chain(code,hit.element.id,f64::from(size.width),geometry)
                .map_err(|error|error.to_string());
            entry.photo_chains.insert(hit.element.id,(scope,geometry.cloned(),read.clone()));
            read
        })
    }

    pub(super) fn execute_patches(
        &mut self,
        patches: BTreeMap<Uuid, Vec<ElementPatch>>,
        cx: &mut Context<Self>,
    ) {
        let mut by_layout: BTreeMap<(Uuid, Uuid), Vec<desegnos_core::DocumentPlacement>> =
            BTreeMap::new();
        for (&page_id, page_patches) in &patches {
            for patch in page_patches {
                if let (Some(size_id), Some(before), Some(after)) =
                    (patch.size_id, patch.document_before, patch.rect)
                {
                    by_layout
                        .entry((page_id, size_id))
                        .or_default()
                        .push(desegnos_core::DocumentPlacement {
                            id: patch.id,
                            before,
                            after,
                        });
                }
            }
        }
        let commands = patch_commands(patches);
        if commands.len() == 1 && !by_layout.is_empty() {
            let project = self.session.project().clone();
            let mut projected = false;
            for ((page_id, size_id), placements) in by_layout {
                if let Some(index) = project
                    .page(page_id)
                    .ok()
                    .and_then(|page| page.size(size_id))
                    .and_then(|layout| layout.document_source())
                    .and_then(|code| code.layer_index().ok())
                {
                    self.cef_canvas
                        .project_document_placements((page_id, size_id), &index, &placements);
                    projected = true;
                }
            }
            if projected {
                self.cef_canvas
                    .mark_projected_revision(project.id, project.revision.saturating_add(1));
            }
        }
        for command in commands {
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
            if let Some(rect) = patch.rect
                && self.is_document_hit(hit)
            {
                if let Some(quad) = self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id) {
                    if let Some((x, y)) = quad.parent_delta_for_world((
                        rect.x - hit.element.rect.x, rect.y - hit.element.rect.y,
                    )) {
                        let before = Rect { x: 0., y: 0., width: quad.local_size.0, height: quad.local_size.1 };
                        patch.document_before = Some(before);
                        patch.rect = Some(Rect {
                            x, y,
                            width: if rect.width != hit.element.rect.width { rect.width } else { before.width },
                            height: if rect.height != hit.element.rect.height { rect.height } else { before.height },
                        });
                    }
                } else if patch.style.is_none()
                    && patch.rotation.is_none()
                    && (rect.width - hit.element.rect.width).abs() < 1e-6
                    && (rect.height - hit.element.rect.height).abs() < 1e-6
                {
                    let dx = rect.x - hit.element.rect.x;
                    let dy = rect.y - hit.element.rect.y;
                    if let Some(members) = self.document_motion_origins(std::slice::from_ref(hit))
                        && !members.is_empty()
                    {
                        for member in members.iter() {
                            if let Some(quad) = self.cef_canvas.live_quad((member.page, member.size), member.element.id)
                                && let Some((x, y)) = quad.parent_delta_for_world((dx, dy))
                            {
                                let before = Rect { x: 0., y: 0., width: quad.local_size.0, height: quad.local_size.1 };
                                groups.entry(member.page).or_default().push(ElementPatch {
                                    id: member.element.id,
                                    size_id: Some(member.size),
                                    document_before: Some(before),
                                    rect: Some(Rect { x, y, width: before.width, height: before.height }),
                                    ..Default::default()
                                });
                            }
                        }
                        continue;
                    }
                }
            }
            groups.entry(hit.page).or_default().push(patch);
        }
        groups
    }

    pub(super) fn commit_inspector_layout_code(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        code: desegnos_core::PageCode,
        cx: &mut Context<Self>,
    ) {
        if self.selection_has_locked() {
            self.set_notice("Unlock the layer before editing its properties.", false, cx);
            return;
        }
        self.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
    }

    pub(super) fn selection_has_locked(&self) -> bool {
        let sel = self.selection();
        !sel.is_empty() && sel.iter().any(|hit| !hit.editable)
    }

    pub(super) fn refuse_locked_hits(&mut self, targets: &[Hit], cx: &mut Context<Self>) -> bool {
        if targets
            .iter()
            .any(|hit| !hit.editable || self.request_locks_layer(hit.page, hit.size, hit.element.id))
        {
            self.set_notice("Unlock the layer before editing its properties.", false, cx);
            return true;
        }
        false
    }

    pub(super) fn read_hit_managed_css(&self, hit: &Hit) -> BTreeMap<String, String> {
        let project = self.session.project();
        let Some(size) = project.page(hit.page).ok().and_then(|page| page.size(hit.size)) else {
            return BTreeMap::new();
        };
        let Some(code) = size.code() else {
            return BTreeMap::new();
        };
        let containers = if code.has_container_queries() {
            self.inspector_containers((hit.page, hit.size), hit.element.id).cloned()
        } else {
            None
        };
        let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
        let key = (hit.element.id, size.width);
        let cached = AUTHORED_PROPS_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            let entry = cache.entry_for(
                Some(scope),
                hit.page,
                hit.size,
                Some(code),
                &code.html,
                &code.css,
            );
            entry
                .managed_css
                .get(&key)
                .and_then(|(g, map)| (g == &containers).then(|| map.clone()))
        });
        if let Some(decls) = cached {
            return decls;
        }
        let mut lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(size.width));
        if let Some(ref geometry) = containers {
            lens = lens.with_container_geometry(geometry);
        }
        let mut decls: BTreeMap<String, String> = lens
            .inspector_declarations(hit.element.id, desegnos_core::CascadeState::Default)
            .into_iter()
            .map(|(k, v)| (k, v.resolved_value))
            .collect();
        for (k, v) in desegnos_core::read_managed_css(&code.css, &hit.element.id.to_string(), None) {
            decls.entry(k).or_insert(v);
        }
        AUTHORED_PROPS_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            let entry = cache.entry_for(
                Some(scope),
                hit.page,
                hit.size,
                Some(code),
                &code.html,
                &code.css,
            );
            entry.managed_css.insert(key, (containers, decls.clone()));
        });
        decls
    }

    pub(super) fn patch_managed_css_per_target(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        mut patch_for: impl FnMut(&Self, &Hit, &BTreeMap<String, String>) -> BTreeMap<String, Option<String>>,
    ) {
        if self.refuse_locked_hits(targets, cx) {
            return;
        }
        let mut by_layout: BTreeMap<(Uuid, Uuid), Vec<&Hit>> = BTreeMap::new();
        for hit in targets {
            by_layout.entry((hit.page, hit.size)).or_default().push(hit);
        }
        let mut commands = Vec::new();
        for ((page_id, size_id), layout_hits) in by_layout {
            let layout_width = self
                .session
                .project()
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .map_or(1440.0, |s| f64::from(s.width));
            let mut code = self.code_for_layout(page_id, size_id);
            let before = code.css.clone();
            for hit in layout_hits {
                let decls = self.read_hit_managed_css(hit);
                let patch = patch_for(self, hit, &decls);
                if !patch.is_empty() {
                    let geometry = self.inspector_containers((page_id, size_id), hit.element.id);
                    if desegnos_core::CascadeWriter::apply_inspector_declarations_with_geometry(
                        &mut code,
                        hit.element.id,
                        layout_width,
                        patch.clone(),
                        geometry,
                    )
                    .is_err()
                    {
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &hit.element.id.to_string(),
                            None,
                            &patch,
                        );
                    }
                }
            }
            if code.css != before {
                commands.push(Command::SetLayoutCode { page_id, size_id, code });
            }
        }
        match commands.len() {
            0 => {}
            1 => self.execute(commands.pop().expect("one command"), cx),
            _ => self.execute(Command::EditBatch { commands, nudge: false }, cx),
        }
    }

    pub(super) fn patch_targets(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        patch: impl Fn(&Hit) -> ElementPatch,
    ) {
        if self.refuse_locked_hits(targets, cx) {
            return;
        }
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

    pub(super) fn dismiss_modifier_menus(&mut self) -> bool {
        let removed = self.input_router.overlays.dismiss_modifier_menus();
        let mut any = !removed.is_empty();
        for key in removed {
            self.cache.remove(&key);
        }
        let stale: Vec<String> = self
            .cache
            .keys()
            .filter(|k| {
                matches!(
                    k.as_str(),
                    "property:limit-add-open"
                        | "property:appearance-add-open"
                        | "property:text-add-open"
                        | "property:behaviour-add-open"
                        | "property:slide-behaviour-add-open"
                        | "property:behaviour-menu-path"
                        | "property:behaviour-menu-index"
                        | "property:modifier-menu-index"
                ) || k.starts_with("property:state-add-open-")
            })
            .cloned()
            .collect();
        if !stale.is_empty() {
            any = true;
            for key in stale {
                self.cache.remove(&key);
            }
        }
        any
    }

    pub(super) fn close_modifier_menu(&mut self, window: &mut Window) -> bool {
        let removed = self.dismiss_modifier_menus();
        if removed && self.behaviour_menu_focus.is_focused(window) {
            window.focus(&self.focus);
        }
        removed
    }

    pub(super) fn open_modifier_menu(&mut self, key: &str, window: &mut Window) {
        self.dismiss_modifier_menus();
        self.cache.insert(key.to_owned(), json!(true));
        self.cache.insert("property:modifier-menu-index".into(), json!(0));
        if key == "property:behaviour-add-open" {
            self.cache.insert("property:behaviour-menu-index".into(), json!(0));
        }
        self.input_router
            .overlays
            .push(super::input_router::OverlaySurface::ModifierMenu(key.to_owned()));
        let focus = self.behaviour_menu_focus.clone();
        window.focus(&focus);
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
            let project = self.session.project();
            if self.width_preview.is_none()
                && self.is_document_hit(hit)
                && let Some((width, code)) = project.page(hit.page).ok()
                    .and_then(|page| page.size(hit.size))
                    .and_then(|layout| Some((f64::from(layout.width), layout.code()?)))
                && code.has_container_queries()
                && let Some(geometry) = self.cef_canvas.inspected_containers(
                    (hit.page, hit.size), hit.element.id, project.revision,
                )
            {
                let base = live_style.unwrap_or(&hit.element.style);
                let underlying=desegnos_core::document_box_stroke_base(code,hit.element.id);
                let mut measured = desegnos_core::CascadeLens::for_project(project, underlying.as_ref().unwrap_or(code), width)
                    .with_container_geometry(geometry).element_style(hit.element.id, base);
                if hit.element.meta.document_icon || matches!(hit.element.kind,ElementKind::Path{..}|ElementKind::Line){measured.stroke=base.stroke.clone();measured.references.stroke=base.references.stroke;}
                if hit.element.meta.document_icon { measured.fill=base.fill.clone(); measured.references.fill=base.references.fill; }
                let mut patch = partial_style_patch(Some(&measured), base, hit.element.id, &change);
                patch.document_style_containers = Some(geometry.clone());
                return patch;
            }
            partial_style_patch(live_style, &hit.element.style, hit.element.id, &change)
        })
    }

    pub(super) fn patch_style(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementStyle),
    ) {
        let groups = self.style_patches(targets, &change);
        self.execute_patches(groups, cx);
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

    pub(super) fn patch_authored_css_property_per_target(
        &mut self,
        targets: &[Hit],
        css_property: &str,
        mut value_for: impl FnMut(&Self, &Hit) -> String,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_locked_hits(targets, cx) {
            return;
        }
        let mut by_layout: BTreeMap<(Uuid, Uuid), Vec<(Uuid, String)>> = BTreeMap::new();
        for hit in targets {
            let authored = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .and_then(|s| s.code())
                .is_some_and(|c| !c.html.trim().is_empty());
            if authored {
                let val = value_for(self, hit);
                by_layout
                    .entry((hit.page, hit.size))
                    .or_default()
                    .push((hit.element.id, val));
            }
        }
        let mut commands = Vec::new();
        let mut wrapped_padding=false;
        for ((page_id, size_id), items) in by_layout {
            let mut code = self.code_for_layout(page_id, size_id);
            let layout_width = self
                .session
                .project()
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .map(|sz| f64::from(sz.width))
                .unwrap_or(1440.0);
            let before = code.css.clone();
            for (id, value) in items {
                if (css_property=="padding"||css_property.starts_with("padding-"))
                    && !desegnos_core::negative_stack_gap_padding_sides(&code.css,id).is_empty(){
                    let Some(flow)=self.cef_canvas.stack_flow((page_id,size_id),id,self.session.project().revision)else{
                        self.set_notice("Wait for the overlapping Stack to finish measuring, then edit Padding.",false,cx);return;
                    };
                    if let Err(e)=desegnos_core::CascadeWriter::edit_wrapped_stack_padding(&mut code,id,layout_width,flow,&[(css_property.to_owned(),value)]) {
                        self.set_notice(&e.to_string(),false,cx);return;
                    }
                    wrapped_padding=true;continue;
                }
                if let Some(css) = self.authored_property_css((page_id, size_id), id, layout_width, &code, css_property, &value) {
                    code.css = css;
                } else {
                    self.error = Some(format!(
                        "Could not override {css_property}: a stronger rule wins."
                    ));
                    cx.notify();
                    return;
                }
            }
            if code.css != before {
                commands.push(Command::SetLayoutCode { page_id, size_id, code });
            }
        }
        match commands.len() {
            0 => {}
            1 if !wrapped_padding => self.execute(commands.pop().expect("one command"), cx),
            _ => self.execute(Command::EditBatch { commands, nudge: false }, cx),
        }
    }

    fn dot_pattern_colour_codes(
        &self,
        targets: &[Hit],
        next_colour: &str,
    ) -> std::result::Result<BTreeMap<(Uuid, Uuid), desegnos_core::PageCode>, String> {
        let mut by_layout: BTreeMap<(Uuid, Uuid), Vec<(Uuid, String, String)>> = BTreeMap::new();
        for hit in targets {
            let project = self.session.project();
            let Some(size) = project.page(hit.page).ok().and_then(|p| p.size(hit.size)) else {
                continue;
            };
            let Some(code) = size.code().filter(|c| !c.html.trim().is_empty()) else {
                continue;
            };
            let lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(size.width));
            let lens = if let Some(g) = self.inspector_containers((hit.page, hit.size), hit.element.id) {
                lens.with_container_geometry(g)
            } else {
                lens
            };
            let Some(decl) = lens.get(
                hit.element.id,
                desegnos_core::CascadeState::Default,
                "background-image",
            ) else {
                return Err("This layer's pattern is controlled in Code.".into());
            };
            let Some((css_prop, next_val)) = desegnos_core::plan_css_dot_pattern_edit_for_element(
                code,
                hit.element.id,
                &decl.raw_value,
                &decl.resolved_value,
                next_colour,
            ) else {
                return Err(
                    "This pattern uses a complex CSS variable expression. Edit it in Code.".into(),
                );
            };
            by_layout
                .entry((hit.page, hit.size))
                .or_default()
                .push((hit.element.id, css_prop, next_val));
        }
        let mut changed = BTreeMap::new();
        for ((page_id, size_id), items) in by_layout {
            let mut code = self.code_for_layout(page_id, size_id);
            let layout_width = self
                .session
                .project()
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .map(|sz| f64::from(sz.width))
                .unwrap_or(1440.0);
            let before = code.css.clone();
            for (id, css_prop, value) in items {
                let geometry = self.cef_canvas.inspected_containers(
                    (page_id, size_id),
                    id,
                    self.session.project().revision,
                );
                if css_prop == "background-image" {
                    let mut candidate = code.clone();
                    if desegnos_core::CascadeWriter::apply_inspector_declarations_with_geometry(
                        &mut candidate,
                        id,
                        layout_width,
                        BTreeMap::from([(css_prop.clone(), Some(value.clone()))]),
                        geometry,
                    )
                    .is_ok()
                    {
                        code = candidate;
                        continue;
                    }
                }
                if let Some(css) =
                    self.authored_property_css((page_id, size_id), id, layout_width, &code, &css_prop, &value)
                {
                    code.css = css;
                } else {
                    return Err(format!(
                        "Could not override {css_prop}: a stronger rule wins."
                    ));
                }
            }
            if code.css != before {
                changed.insert((page_id, size_id), code);
            }
        }
        Ok(changed)
    }

    pub(super) fn preview_dot_pattern_colour(
        &self,
        targets: &[Hit],
        next_colour: &str,
    ) -> Option<Project> {
        if targets.iter().any(|h| !h.editable || self.request_locks_layer(h.page, h.size, h.element.id)) {
            return None;
        }
        let codes = self.dot_pattern_colour_codes(targets, next_colour).ok()?;
        if codes.is_empty() {
            return None;
        }
        let mut project = self.session.project().clone();
        for ((page_id, size_id), code) in codes {
            let layout = project
                .pages
                .iter_mut()
                .find(|p| p.id == page_id)?
                .sizes
                .iter_mut()
                .find(|s| s.id == size_id)?;
            *layout = layout.with_preview_code(code.into()).ok()?;
        }
        Some(project)
    }

    pub(super) fn patch_dot_pattern_colour(
        &mut self,
        targets: &[Hit],
        next_colour: &str,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_locked_hits(targets, cx) {
            return;
        }
        let codes = match self.dot_pattern_colour_codes(targets, next_colour) {
            Ok(codes) => codes,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let mut commands: Vec<Command> = codes
            .into_iter()
            .map(|((page_id, size_id), code)| Command::SetLayoutCode { page_id, size_id, code })
            .collect();
        match commands.len() {
            0 => {}
            1 => self.execute(commands.pop().expect("one command"), cx),
            _ => self.execute(Command::EditBatch { commands, nudge: false }, cx),
        }
    }

    pub(super) fn authored_property_css(
        &self, layout: (Uuid,Uuid), id: Uuid, width: f64, code: &desegnos_core::PageCode,
        property: &str, value: &str,
    ) -> Option<String> {
        let state = desegnos_core::CascadeState::Default;
        let geometry = self.cef_canvas.inspected_containers(layout, id, self.session.project().revision);
        let mut css = code.css.clone();
        if property == "border-radius" {
            for corner in CSS_CORNER_RADIUS {
                css = desegnos_core::CascadeWriter::remove_scoped_property(&css,id,state,corner);
            }
        }
        let result = desegnos_core::StyleBinding::raw(property,state)
            .write_with_geometry(&code.html,&css,id,width,&value.to_owned(),geometry);
        if !result.verified { return None; }
        css = result.css;
        if property == "border-radius" {
            let compact = |s: &str| s.chars().filter(|ch| !ch.is_ascii_whitespace()).collect::<String>();
            for corner in CSS_CORNER_RADIUS {
                let snapshot = SharedPageCode::new(desegnos_core::PageCode {
                    html: code.html.clone(), css: css.clone(), js: code.js.clone(),
                });
                let lens = desegnos_core::CascadeLens::from_shared(&snapshot,width);
                let lens = if let Some(g) = geometry { lens.with_container_geometry(g) } else { lens };
                if lens.get(id,state,corner).is_some_and(|decl|
                    compact(&decl.raw_value) == compact(value) || compact(&decl.resolved_value) == compact(value)) {
                    continue;
                }
                let result = desegnos_core::StyleBinding::raw(corner,state)
                    .write_with_geometry(&code.html,&css,id,width,&value.to_owned(),geometry);
                if !result.verified { return None; }
                css = result.css;
            }
        }
        Some(css)
    }

    fn document_corners_for_hit(&self, hit: &Hit) -> Option<[CssCornerRadius; 4]> {
        self.document_corners_read(hit, false)
    }

    fn document_corners_read(&self, hit: &Hit, inspector: bool) -> Option<[CssCornerRadius; 4]> {
        let project = self.session.project();
        let size = project.page(hit.page).ok()?.size(hit.size)?;
        let code = size.document_source()?;
        let lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(size.width));
        let geometry = if inspector {
            self.inspector_containers((hit.page, hit.size), hit.element.id)
        } else {
            self.cef_canvas.inspected_containers((hit.page, hit.size), hit.element.id, project.revision)
        };
        let lens = if let Some(geometry) = geometry { lens.with_container_geometry(geometry) } else { lens };
        let computed = if inspector {
            self.inspector_style((hit.page, hit.size), hit.element.id)
        } else {
            self.cef_canvas.inspected_style((hit.page, hit.size), hit.element.id)
        };
        CSS_CORNER_RADIUS.into_iter().map(|property| {
            let authored = desegnos_core::StyleBinding::resolved(property, desegnos_core::CascadeState::Default)
                .read(&lens, hit.element.id);
            let computed = computed.and_then(|map| map.get(property)).map(String::as_str);
            if authored.is_none() && computed.is_none() {
                css_corner_radius(Some("0px"), None)
            } else {
                css_corner_radius(authored.as_deref(), computed)
            }
        }).collect::<Option<Vec<_>>>()?.try_into().ok()
    }

    pub(super) fn document_corner_handles_safe(&self, hit: &Hit) -> bool {
        if !self.is_document_hit(hit) { return true; }
        self.document_corners_for_hit(hit).is_some_and(|corners| {
            corners.iter().zip(hit.element.style.effective_radii().as_array()).all(|(corner, pixel)| {
                corner.x.unit == "px" && corner.y.unit == "px"
                    && (corner.x.value - pixel).abs() < 0.25
                    && (corner.y.value - pixel).abs() < 0.25
            })
        })
    }

    fn preview_authored_radius(
        &self, targets: &[Hit], property: &str, value_for: impl Fn(&Self, &Hit) -> String,
    ) -> Option<Project> {
        let mut project = (*self.session.project()).clone();
        for hit in targets {
            let value = value_for(self, hit);
            let page = project.pages.iter_mut().find(|page| page.id == hit.page)?;
            let size = page.sizes.iter_mut().find(|size| size.id == hit.size)?;
            let mut code = size.code()?.clone();
            code.css = self.authored_property_css((hit.page,hit.size), hit.element.id,
                f64::from(size.width), &code, property, &value)?;
            *size = size.with_preview_code(code).ok()?;
        }
        Some(project)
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
        if self.fields.alignment_hover.take().is_some_and(|hover| hover.visible) {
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
                    if let Some(hover) = &mut s.fields.alignment_hover {
                        hover.visible = true;
                    }
                    cx.notify();
                }
            });
        });
        self.fields.alignment_hover = Some(super::property_fields::AlignmentHover {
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

    pub(super) fn shortcut_typography(&mut self,action:&str,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        let targets=self.selection().into_iter().filter(|h|is_text_kind(&h.element.kind)).collect::<Vec<_>>();
        if targets.is_empty(){return}
        self.patch_manual_typography(&targets,cx,|style|match action{
            "bold"=>style.weight=if style.weight>=600{400}else{700},
            "italic"=>style.italic=!style.italic,
            "underline"=>style.decoration=if style.decoration==Some(desegnos_core::TextDecoration::Underline){None}else{Some(desegnos_core::TextDecoration::Underline)},
            "fontSizeUp"=>style.size=(style.size+1.).clamp(1.,512.),
            "fontSizeDown"=>style.size=(style.size-1.).clamp(1.,512.),
            _=>{}
        });
    }

    pub(super) fn begin_shortcut_eyedropper(&mut self,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        if self.eyedropper.take().is_some(){cx.notify();return;}
        self.cancel_vector_edit(cx);
        self.set_tool("select");
        let project=self.session.project().id;
        let selection=self.selection();
        let paint_kind=|hit:&Hit|match &hit.element.kind{
            ElementKind::Text=>"text",ElementKind::Line=>"stroke",
            ElementKind::Path{path} if !path.closed=>"stroke",_=>"fill"
        };
        let kind=selection.first().map_or("fill",paint_kind);
        let targets=selection.into_iter().filter(|h|paint_kind(h)==kind).map(|h|(h.page,h.element.id,h.size)).collect::<Vec<_>>();
        let key=match kind{"text"=>"property-text-colour","stroke"=>"property-stroke",_=>"property-fill"};
        self.eyedropper=Some(super::EyedropperState{
            key:key.into(),kind,cursor:None,
            commit:Rc::new(move|s,value,cx|{
                if s.session.project().id!=project{return}
                let Some(colour)=value else{return};
                if targets.is_empty(){
                    cx.write_to_clipboard(ClipboardItem::new_string(colour.clone()));
                    s.set_notice(&format!("Colour {colour} copied."),true,cx);return;
                }
                let hits=targets.iter().filter_map(|target|s.hit_for_target(*target).cloned()).collect::<Vec<_>>();
                s.patch_style(&hits,cx,|style|match kind{
                    "text"=>{style.text_style.color=colour.clone();style.references.text_colour=None;}
                    "stroke"=>{style.stroke.color=Some(colour.clone());style.stroke.width=style.stroke.width.max(1.);style.references.stroke=None;}
                    _=>{style.fill=Some(colour.clone());style.references.fill=None;}
                });
            }),
        });cx.notify();
    }

    pub(super) fn set_style_reference(
        &mut self,
        targets: &[Hit],
        reference: &'static str,
        id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        if id.is_none()&&matches!(reference,"fill"|"stroke"|"textColour"){
            let mut patches=BTreeMap::<Uuid,Vec<ElementPatch>>::new();
            for target in targets{
                let Some(live)=self.hit_for_target((target.page,target.element.id,target.size))else{continue};
                let previous=match reference{"fill"=>live.element.style.references.fill,"stroke"=>live.element.style.references.stroke,_=>live.element.style.references.text_colour};
                let concrete=previous.and_then(|pin|self.effective_pin_value(live.page,live.size,live.element.id,pin,cx));
                for (page,rows) in self.style_patches(std::slice::from_ref(live),|style|match reference{
                    "fill"=>{style.references.fill=None;if let Some(value)=&concrete{style.fill=Some(value.clone());}}
                    "stroke"=>{style.references.stroke=None;if let Some(value)=&concrete{style.stroke.color=Some(value.clone());}}
                    _=>{style.references.text_colour=None;if let Some(value)=&concrete{style.text_style.color=value.clone();}}
                }){patches.entry(page).or_default().extend(rows);}
            }
            self.execute_patches(patches,cx);
        }else{
            self.patch_style(targets, cx, move |style| match reference {
                "fill" => style.references.fill = id,
                "stroke" => style.references.stroke = id,
                "textColour" => style.references.text_colour = id,
                _ => style.references.text = id,
            });
        }
    }

    pub(super) fn commit_property(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        path: &str,
        _original: &Value,
        text: &str,
        cx: &mut Context<Self>,
    ) -> InlineCommitOutcome {
        let Some(hit) = self.hit_for_target(target).cloned() else {
            return InlineCommitOutcome::Refused;
        };
        if self.refuse_locked_hits(std::slice::from_ref(&hit), cx) {
            return InlineCommitOutcome::Refused;
        }
        let before_edits = self.pending_edit_project_count();
        match path {
            "/text" => {
                if hit.element.text == text {
                    return InlineCommitOutcome::UnchangedNoop;
                }
                if self.linked_instance_overrides(&hit).is_some() {
                    let value = text.to_owned();
                    self.update_instance_overrides(&hit, |ov| ov.text = Some(value), cx);
                } else {
                    self.patch_targets(std::slice::from_ref(&hit), cx, |hit| ElementPatch {
                        id: hit.element.id,
                        text: Some(text.to_owned()),
                        ..Default::default()
                    });
                }
            }
            "/url" => {
                let next = (!text.trim().is_empty()).then(|| text.trim().to_owned());
                if hit.element.url == next {
                    return InlineCommitOutcome::UnchangedNoop;
                }
                self.patch_targets(std::slice::from_ref(&hit), cx, |hit| ElementPatch {
                    id: hit.element.id,
                    url: Some(next.clone()),
                    ..Default::default()
                });
            }
            _ => return InlineCommitOutcome::UnchangedNoop,
        }
        if self.pending_edit_project_count() > before_edits {
            InlineCommitOutcome::QueuedEdit
        } else {
            InlineCommitOutcome::Refused
        }
    }

    pub(super) fn flush_properties(&mut self, cx: &mut Context<Self>) {
        self.commit_text_draft(cx);
        self.commit_inline_text(cx);
        let ownership_locked = self.properties_ownership_locked();
        let pending = self
            .fields
            .inputs
            .values_mut()
            .filter_map(|field| {
                field.wheel_commit = None;
                if ownership_locked || field.locked {
                    return None;
                }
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
        self.fields.presenting_properties = true;
        let body = self.render_properties_inner(window, cx);
        self.fields.presenting_properties = false;
        body
    }

    fn render_properties_inner(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let signature = json!({
            "selected":self.selection().iter().map(|hit|(hit.page,hit.size,hit.element.id)).collect::<Vec<_>>(),
            "boundary":self.boundary,
            "selectedBoundary":self.selected_boundary,
            "additionalBoundaries":self.additional_boundaries,
        });
        if self.cache.get("property-signature") != Some(&signature) {
            self.cache.retain(|key, _| !key.starts_with("property:"));
            self.cache.insert("property-signature".into(),signature);
            self.clear_colour_hover_preview(cx);
            self.reset_tint_preview();
            self.fields.reset_prefix("property");
            self.fields.clear();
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
        if let Some((page_id, _)) = self.boundary
            && self.selection().is_empty()
        {
            let selected_boundaries = self.selected_boundaries();
            if selected_boundaries
                .iter()
                .any(|(id, _)| self.request_locks_page(*id))
            {
                return body.child(div().text_sm().child("AI is editing this page. Wait for the request to finish or cancel it."));
            }
            let mut body = self.boundary_properties(body, window, cx);
            if selected_boundaries.len() <= 1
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
        if hits.iter().any(|hit| self.request_locks_page(hit.page)) {
            return body.child(div().text_sm().child("AI is editing this page. Wait for the request to finish or cancel it."));
        }
        if hits.iter().any(|hit| self.request_locks_layer(hit.page, hit.size, hit.element.id)) {
            return body.child(div().text_sm().child("AI is editing this layer. Wait for the request to finish or cancel it."));
        }
        let locked = hits.iter().any(|hit| !hit.editable);
        self.fields.presenting_element_locked = locked;
        let out = self.element_properties(body, hits, window, cx);
        self.fields.presenting_element_locked = false;
        out
    }

    fn element_properties(
        &mut self,
        mut body: Stateful<Div>,
        hits: Vec<Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut seen = BTreeSet::new();
        let dedup_hits: Vec<Hit> = hits
            .into_iter()
            .filter(|hit| seen.insert((hit.page, hit.size, hit.element.id)))
            .collect();
        let snap_key = (self.display_project.is_none() && self.width_preview.is_none()).then(|| {
            let project = self.session.project();
            let dark = dedup_hits
                .first()
                .is_some_and(|h| self.palette_dark_for_page(h.page, cx));
            super::property_fields::InspectorHitsKey {
                project_id: project.id,
                revision: project.revision,
                dark,
                inspected_version: self.cef_canvas.inspected_version(),
                targets: dedup_hits
                    .iter()
                    .map(|h| (h.page, h.size, h.element.id))
                    .collect(),
            }
        });
        let hits: Vec<Hit> = if let Some(ref key) = snap_key
            && let Some((cached_key, cached_hits)) = &self.fields.resolved_hits_cache
            && cached_key == key
        {
            cached_hits.clone()
        } else {
            let resolved: Vec<Hit> = dedup_hits
                .into_iter()
                .map(|mut hit| {
                    if let Some((size_width, code)) = self
                        .session
                        .project()
                        .page(hit.page)
                        .ok()
                        .and_then(|page| page.size(hit.size))
                        .and_then(|size| Some((f64::from(size.width), size.code()?)))
                    {
                        let orig = &*hit.element;
                        let fill_binding = orig
                            .meta
                            .document_icon
                            .then(|| (orig.style.fill.clone(), orig.style.references.fill));
                        let stroke_binding = (orig.meta.document_icon
                            || matches!(orig.kind, ElementKind::Path { .. } | ElementKind::Line)
                            || desegnos_core::document_box_stroke_base(code, orig.id).is_some())
                        .then(|| (orig.style.stroke.clone(), orig.style.references.stroke));
                        let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
                        let containers = if code.has_container_queries() {
                            self.inspector_containers((hit.page, hit.size), orig.id)
                        } else {
                            None
                        };
                        let mut next_style = if let Some(containers) = containers {
                            desegnos_core::CascadeLens::for_project(
                                self.session.project(),
                                code,
                                size_width,
                            )
                            .with_container_geometry(containers)
                            .element_style(orig.id, &orig.style)
                        } else {
                            cached_resolve_element_style_for_width(
                                Some(scope),
                                hit.page,
                                hit.size,
                                Some(&self.session.project().styles),
                                Some(code),
                                &code.html,
                                &code.css,
                                orig.id,
                                &orig.style,
                                size_width,
                            )
                        };
                        if let Some((stroke, pin)) = stroke_binding {
                            next_style.stroke = stroke;
                            next_style.references.stroke = pin;
                        }
                        if let Some((fill, pin)) = fill_binding {
                            next_style.fill = fill;
                            next_style.references.fill = pin;
                        }
                        let project = self.session.project();
                        resolve_pinned_colour_styles(
                            &mut next_style,
                            &project.styles,
                            self.palette_dark_for_page(hit.page, cx),
                        );
                        for (pin, slot) in [
                            (next_style.references.fill, &mut next_style.fill),
                            (next_style.references.stroke, &mut next_style.stroke.color),
                        ] {
                            if let Some(pin) = pin
                                && let Some(value) =
                                    self.inspector_pin_value(hit.page, hit.size, orig.id, pin, cx)
                            {
                                *slot = Some(value);
                            }
                        }
                        if let Some(pin) = next_style.references.text_colour
                            && let Some(value) =
                                self.inspector_pin_value(hit.page, hit.size, orig.id, pin, cx)
                        {
                            next_style.text_style.color = value;
                        }
                        if let Some(pin) = next_style.references.tint
                            && let Some(filter) = next_style.color_filter.as_mut()
                            && let Some(value) =
                                self.inspector_pin_value(hit.page, hit.size, orig.id, pin, cx)
                            && let Some(kind) =
                                desegnos_core::ColorFilterKind::tint_from_hex(&value)
                        {
                            filter.kind = kind;
                        }
                        let next_layout = cached_resolve_element_layout_for_width(
                            Some(scope),
                            hit.page,
                            hit.size,
                            Some(code),
                            &code.html,
                            &code.css,
                            orig.id,
                            &next_style,
                            &orig.layout,
                            size_width,
                        );
                        if next_style != orig.style || next_layout != orig.layout {
                            let shallow_children: Vec<Element> = orig
                                .children
                                .iter()
                                .map(|child| {
                                    let mut stub =
                                        desegnos_core::empty_element(ElementKind::Box, child.rect);
                                    stub.id = child.id;
                                    stub.locked = child.locked;
                                    stub.visible = child.visible;
                                    stub
                                })
                                .collect();
                            let el = Element {
                                id: orig.id,
                                name: orig.name.clone(),
                                kind: orig.kind.clone(),
                                rect: orig.rect,
                                rotation: orig.rotation,
                                text: orig.text.clone(),
                                image: orig.image.clone(),
                                url: orig.url.clone(),
                                link: orig.link.clone(),
                                locked: orig.locked,
                                visible: orig.visible,
                                layout: next_layout,
                                style: next_style,
                                children: shallow_children,
                                meta: orig.meta.clone(),
                            };
                            hit.element = ElementHandle::owned(el);
                        }
                    }
                    hit
                })
                .collect();
            if let Some(key) = snap_key {
                self.fields.resolved_hits_cache = Some((key, resolved.clone()));
            }
            resolved
        };
        let single = (hits.len() == 1).then(|| hits[0].clone());
        let multi = hits.len() > 1;
        let same_kind = shared(&hits, |e| e.kind.clone());
        let kind = same_kind
            .clone()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let editable_text_values: Option<Vec<String>> = (!hits.is_empty())
            .then(|| {
                hits.iter()
                    .map(|hit| self.document_control_property_text(hit)
                        .or_else(|| self.editable_text_value(hit)))
                    .collect::<Option<Vec<String>>>()
            })
            .flatten();
        let editable_text = editable_text_values.is_some();
        let text_kind = editable_text;
        let visual = hits
            .iter()
            .all(|hit| hit.element.kind != ElementKind::Group) || self.mask_group_active(&hits) || self.shape_mask_available(&hits);
        let mut title = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_3));
        let title_label = match &single {
            Some(hit) => hit.element.label(),
            None => format!("{} layers", hits.len()),
        };
        title = title.child(
            div()
                .id("property-element-title")
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .tooltip(crate::ui::tip(title_label.clone()))
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_BOLD)
                .child(title_label),
        );
        if let Some(hit) = &single {
            title = title.child(
                div()
                    .flex_none()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(kind_label(&hit.element)),
            );
        }
        body = body.child(title);
        if hits.iter().any(|hit| !hit.editable) {
            let t = crate::theme::tokens(cx);
            let direct_lock = hits.iter().any(|hit| hit.element.locked);
            let message = if direct_lock {
                "Layer is locked."
            } else {
                "Locked by a parent layer."
            };
            let mut lock_banner = div()
                .id("property-locked-banner")
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::SPACE_2))
                .px(px(crate::theme::SPACE_3))
                .py(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border_soft)
                .bg(t.surface_muted)
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .child(message);
            if direct_lock {
                lock_banner = lock_banner.child(
                    crate::ui::dock_link_action("property-unlock-layer", "Unlock", cx)
                        .focusable()
                        .tab_stop(true)
                        .focus(move |s| s.border_color(t.accent))
                        .on_click(cx.listener(|s, _, window, cx| {
                            let _ = s.perform("toggleLocked", "", window, cx);
                        })),
                );
            }
            body = body.child(lock_banner);
        }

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
                && let Some(field) = self.fields.inputs.get("property-name")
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
                        s.preview_targets_patch(&targets, move |hit| ElementPatch {
                            id: hit.element.id,
                            text: Some(value.clone()),
                            ..Default::default()
                        })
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

    fn document_control_property_text(&self, hit: &Hit) -> Option<String> {
        if !matches!(hit.element.kind,ElementKind::Input { .. } | ElementKind::Textarea | ElementKind::Select { .. }) {
            return None;
        }
        let layout = self.session.project().page(hit.page).ok()?.size(hit.size)?;
        let index = layout.document_source()?.layer_index().ok()?;
        index.get(hit.element.id)?.property_control_text(&hit.element.kind).map(str::to_owned)
    }

    pub(super) fn editable_text_value(&self, hit: &Hit) -> Option<String> {
        if matches!(hit.element.kind,ElementKind::Input { .. } | ElementKind::Textarea | ElementKind::Select { .. })
            && self.session.project().page(hit.page).ok().and_then(|page|page.size(hit.size))
                .and_then(|layout|layout.document_source()).and_then(|code|code.layer_index().ok())
                .is_some_and(|index|index.get(hit.element.id).is_some_and(|entry|
                    entry.control_text_is_property_only(&hit.element.kind))) { return None; }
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
            .and_then(|size| size.code())
            .filter(|code| !code.html.trim().is_empty())
        {
            let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
            match cached_authored_editable_text_for_code(
                Some(scope),
                hit.page,
                hit.size,
                Some(code),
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

    pub(super) fn text_section(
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
        let fluid_measured_size = {
            let sizes: Vec<f64> = hits
                .iter()
                .map(|h| {
                    let is_fluid = self
                        .session
                        .project()
                        .page(h.page)
                        .ok()
                        .and_then(|p| p.size(h.size))
                        .and_then(|sz| sz.code().map(|c| (f64::from(sz.width), c)))
                        .is_some_and(|(w, code)| {
                            let mut lens = desegnos_core::CascadeLens::for_project(
                                self.session.project(),
                                code,
                                w,
                            );
                            if let Some(g) = self.inspector_containers((h.page, h.size), h.element.id) {
                                lens = lens.with_container_geometry(g);
                            }
                            lens.get(h.element.id, desegnos_core::CascadeState::Default, "font-size")
                                .is_some_and(|d| {
                                    let low = d.resolved_value.to_ascii_lowercase();
                                    low.contains("clamp(")
                                        || low.contains("min(")
                                        || low.contains("max(")
                                        || low.contains("vw")
                                        || low.contains("cqw")
                                })
                        });
                    if is_fluid
                        && let Some(measured_px) = self
                            .inspector_style((h.page, h.size), h.element.id)
                            .and_then(|m| m.get("font-size"))
                            .and_then(|v| v.trim().strip_suffix("px"))
                            .and_then(|n| n.parse::<f64>().ok())
                            .filter(|n| n.is_finite() && *n > 0.0)
                    {
                        (measured_px * 10.0).round() / 10.0
                    } else {
                        h.element.style.text_style.size
                    }
                })
                .collect();
            sizes
                .first()
                .copied()
                .filter(|first| sizes.iter().all(|v| (*v - *first).abs() < 0.05))
        };
        body = body.child(self.field_number(
            "property-text-size",
            NumberFieldPrefix::Label("Size", None),
            Some("px"),
            fluid_measured_size.or_else(|| text_style.as_ref().map(|style| style.size)),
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
            FieldRule::number(Some(0.), Some(limits::LINE_HEIGHT_MAX)).step(0.1),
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
        let measured_letter_spacing: Option<f64> = {
            let vals: Vec<f64> = hits
                .iter()
                .map(|h| {
                    let needs_measured = self
                        .session
                        .project()
                        .page(h.page)
                        .ok()
                        .and_then(|p| p.size(h.size))
                        .and_then(|sz| sz.code().map(|c| (f64::from(sz.width), c)))
                        .is_some_and(|(w, code)| {
                            let mut lens = desegnos_core::CascadeLens::for_project(
                                self.session.project(),
                                code,
                                w,
                            );
                            if let Some(g) = self.inspector_containers((h.page, h.size), h.element.id) {
                                lens = lens.with_container_geometry(g);
                            }
                            let fluid_fs = lens
                                .get(h.element.id, desegnos_core::CascadeState::Default, "font-size")
                                .is_some_and(|d| {
                                    let low = d.resolved_value.to_ascii_lowercase();
                                    low.contains("clamp(")
                                        || low.contains("min(")
                                        || low.contains("max(")
                                        || low.contains("vw")
                                        || low.contains("cqw")
                                });
                            let relative_ls = lens
                                .get(h.element.id, desegnos_core::CascadeState::Default, "letter-spacing")
                                .is_some_and(|d| {
                                    let low = d.resolved_value.to_ascii_lowercase();
                                    low.ends_with("em")
                                        || low.contains("clamp(")
                                        || low.contains("calc(")
                                        || low.contains("cqw")
                                        || low.contains("vw")
                                });
                            fluid_fs || relative_ls
                        });
                    if needs_measured
                        && let Some(raw_ls) = self
                            .inspector_style((h.page, h.size), h.element.id)
                            .and_then(|m| m.get("letter-spacing"))
                    {
                        let trimmed = raw_ls.trim();
                        if trimmed.eq_ignore_ascii_case("normal") {
                            return 0.0;
                        }
                        if let Some(n) = trimmed
                            .strip_suffix("px")
                            .and_then(|s| s.trim().parse::<f64>().ok())
                            .filter(|n| n.is_finite())
                        {
                            return (n * 100.0).round() / 100.0;
                        }
                    }
                    h.element.style.text_style.letter_spacing
                })
                .collect();
            vals.first()
                .copied()
                .filter(|first| vals.iter().all(|v| (*v - *first).abs() < 0.02))
        };
        body = body.child(self.field_number(
            "property-text-letter-spacing",
            NumberFieldPrefix::Label("Letter spacing", None),
            Some("px"),
            measured_letter_spacing.or_else(|| text_style.as_ref().map(|style| style.letter_spacing)),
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
            )
            .step(0.1),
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
            .child(colour)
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

        let clamp_active=self.text_has_max_lines(hits);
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
                let disabled=busy||clamp_active&&v_align!=desegnos_core::VerticalAlign::Top;
                let preview_targets: Vec<_> = targets.iter().map(|hit| {
                    (hit.page, hit.size, hit.element.id)
                }).collect();
                let click_targets = targets.clone();
                row = row.child(
                    div()
                        .id(SharedString::from(format!("property-align-cell-{v_idx}-{h_idx}")))
                        .tooltip(crate::ui::tip(if clamp_active&&v_align!=desegnos_core::VerticalAlign::Top{"Remove Max lines to change vertical alignment".into()}else{format!("{v_label} {h_label}")}))
                        .w(px(18.))
                        .h(px(14.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.))
                        .bg(if active { t.surface_muted } else { t.surface_raised })
                        .when(disabled, |d|d.opacity(0.4))
                        .when(!disabled, |d| {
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
                            if disabled||s.properties_busy() {
                                return;
                            }
                            if *hovered && !active {
                                s.queue_alignment_preview(preview_targets.clone(), h_align, v_align, cx);
                            } else if s.fields.alignment_hover.as_ref().is_some_and(|hover| {
                                hover.align == h_align && hover.vertical == v_align
                            }) {
                                s.end_alignment_preview(cx);
                            }
                        }))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if disabled||s.properties_busy() {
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
        body = body.child(self.typography_modifiers(hits, window, cx));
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
        self.selected_css_ratio_driver().is_some() || self.selected_ratio_locked()
    }

    pub(super) fn commit_layout_modifier(&mut self,page_id:Uuid,size_id:Uuid,code:desegnos_core::PageCode,cx:&mut Context<Self>) {
        let _ = self.commit_layout_modifier_checked(page_id, size_id, code, cx);
    }

    pub(super) fn commit_layout_modifier_checked(&mut self,page_id:Uuid,size_id:Uuid,code:desegnos_core::PageCode,cx:&mut Context<Self>) -> bool {
        if self.selection_has_locked() {
            self.set_notice("Unlock the layer before editing its properties.", false, cx);
            return false;
        }
        let before_edits = self.pending_edit_project_count();
        self.execute(Command::EditBatch{commands:vec![Command::SetLayoutCode{page_id,size_id,code}],nudge:false},cx);
        self.pending_edit_project_count() > before_edits
    }

    pub(super) fn layout_section(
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
        if self.fields.flow_layer_cache.as_ref().is_none_or(|(id, revision, _)| (*id, *revision) != ownership) {
            let flow = self.hits.iter().filter_map(|hit| {
                let parent = self.hit_for_target((hit.page, hit.parent?, hit.size))?;
                if parent.element.layout.is_free() {
                    return None;
                }
                let authored = project.page(hit.page).ok()?.size(hit.size)?.code()
                    .filter(|code| !code.html.trim().is_empty())
                    .is_some_and(|code| {
                        if !code.html.contains("data-desegnos-model") {
                            return true;
                        }
                        desegnos_core::focused_page_html(&code.html, &[hit.element.id]).first().is_some_and(|node| {
                            let opening = node.opening_tag.to_ascii_lowercase();
                            !(opening.starts_with("<template") && opening.contains("data-desegnos-model"))
                        })
                    });
                (!authored).then_some(hit.element.id)
            }).collect();
            self.fields.flow_layer_cache = Some((ownership.0, ownership.1, Arc::new(flow)));
        }
        let flow_layers = self.fields.flow_layer_cache.as_ref().expect("flow state filled").2.clone();
        let first = hits
            .first()
            .map(|hit| anchor.point(inspector_position_rect(self, hit)));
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
        let css_ratio = self.selected_css_ratio_driver();
        let lock_ratio = !hits.is_empty() && hits.iter().all(|hit| hit.element.meta.aspect_ratio_locked);
        let ownership_locked = self.properties_ownership_locked();
        let measured_group = single.is_some_and(|hit| {
            self.is_document_hit(hit) && self.is_auto_fit_group(hit)
        });
        let t = crate::theme::tokens(cx);
        let lock_targets = targets.clone();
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
            .when(ownership_locked, |d| d.opacity(0.4).cursor_default())
            .when(!ownership_locked, |d| d.cursor_pointer().hover(move |s| s.bg(t.surface_muted)))
            .focusable()
            .tab_stop(!ownership_locked)
            .focus(move |s| s.border_color(t.accent))
            .tooltip(crate::ui::tip(if lock_ratio {
                "Unlock aspect ratio"
            } else {
                "Lock aspect ratio"
            }))
            .child(icon(
                if lock_ratio { "lock" } else { "unlock" },
                12.,
                if lock_ratio { t.accent_ink } else { t.muted },
            ))
            .on_click(cx.listener(move |s, _, _, cx| {
                if s.properties_busy() || s.selected_css_ratio_driver().is_some() {
                    return;
                }
                let next = !s.selected_ratio_locked();
                s.patch_targets(&lock_targets, cx, move |hit| ElementPatch {
                    id: hit.element.id,
                    aspect_ratio_locked: Some(next),
                    ..Default::default()
                });
            }));
        let mut size_rows = column();
        for (width, prefix) in [(true, "Width"), (false, "Height")] {
            let measure = |hit: &Hit| {
                let rect = if measured_group {
                    inspector_position_rect(self, hit)
                } else {
                    inspector_anchor_rect(self, hit)
                };
                if width { rect.width } else { rect.height }
            };
            let value = hits.first().map(measure)
                .filter(|value| hits.iter().all(|hit| measure(hit) == *value));
            let ratio_derived=css_ratio.is_some_and(|driver|driver.derived()==if width{"width"}else{"height"});
            if measured_group || ratio_derived {
                let measured = value.map_or_else(|| "Mixed".into(), |value| {
                    let css_pixels = format!("{value:.2}");
                    format!("{} px", css_pixels.trim_end_matches('0').trim_end_matches('.'))
                });
                size_rows = size_rows.child(crate::ui::property_row(
                    prefix, None,
                    div().id(if ratio_derived {if width{"measured-ratio-width"}else{"measured-ratio-height"}} else if width { "measured-group-width" } else { "measured-group-height" })
                        .h(px(crate::theme::PROPS_FIELD)).flex().items_center()
                        .text_size(px(crate::theme::TEXT_XS)).text_color(t.text).child(measured)
                        .tooltip(crate::ui::tip(if ratio_derived {"Aspect ratio controls this dimension."}else{"Group size follows its visible layers. Resize a child to change these bounds."})),
                    px(crate::ui::PROPERTY_NUMBER_MIN_WIDTH), cx,
                ));
                continue;
            }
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
                        let css_ratio_free = s.selected_css_ratio_driver().is_none();
                        let measured_map: BTreeMap<Uuid, Rect> = targets
                            .iter()
                            .filter_map(|t| {
                                let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                                Some((hit.element.id, inspector_anchor_rect(s, hit)))
                            })
                            .collect();
                        let container_map: BTreeMap<(Uuid, Uuid, Uuid), desegnos_core::BrowserLayerContainers> =
                            targets
                                .iter()
                                .filter_map(|t| {
                                    let project = s.session.project();
                                    project
                                        .page(t.page)
                                        .ok()?
                                        .size(t.size)?
                                        .code()
                                        .filter(|c| c.has_container_queries())?;
                                    let geometry = s.cef_canvas.inspected_containers(
                                        (t.page, t.size),
                                        t.element.id,
                                        project.revision,
                                    )?;
                                    Some(((t.page, t.size, t.element.id), geometry.clone()))
                                })
                                .collect();
                        s.patch_targets(&targets, cx, |hit| {
                            let locked = hit.element.meta.aspect_ratio_locked && css_ratio_free;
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
                            let document_style_containers = style.as_ref().and_then(|_| {
                                container_map
                                    .get(&(hit.page, hit.size, hit.element.id))
                                    .cloned()
                            });
                            ElementPatch {
                                id: hit.element.id,
                                rect: Some(rect),
                                style,
                                document_style_containers,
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
                    let css_ratio_free = s.selected_css_ratio_driver().is_none();
                    let measured_map: BTreeMap<Uuid, Rect> = targets
                        .iter()
                        .filter_map(|t| {
                            let hit = s.hit_for_target((t.page, t.element.id, t.size)).unwrap_or(t);
                            Some((hit.element.id, inspector_anchor_rect(s, hit)))
                        })
                        .collect();
                    s.preview_targets_patch(&targets, |hit| {
                        let locked = hit.element.meta.aspect_ratio_locked && css_ratio_free;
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
        body = body.child(
            layout_row().child(size_rows).child(
                rail().when(!measured_group && css_ratio.is_none(), |r| {
                    r.child(lock_button)
                }),
            ),
        );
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
                        anchor.point(inspector_position_rect(self, hit))[axis] == *value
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
                                    Some((hit.element.id, inspector_position_rect(s, hit)))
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
                                Some((hit.element.id, inspector_position_rect(s, hit)))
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
            let grid_controls = self.grid_controls(hit);
            let grid_add = grid_controls.as_ref().is_some_and(|grid| grid.can_add_span());
            let stack_add = self.can_add_ignore_stack(hit);
            let text_clamped=self.text_has_max_lines(std::slice::from_ref(hit));
            let ratio_add = !text_clamped&&self.can_add_aspect_ratio(hit);
            let pivot_add = self.can_add_transform_origin(hit);
            if let Some(fields)=self.transform_origin_fields(hit,window,cx){body=body.child(fields);}
            if let Some(fields)=self.aspect_ratio_fields(hit,window,cx){body=body.child(fields);}
            if let Some(fields)=self.stack_gap_field(hit,window,cx){body=body.child(fields);}
            if self.stack_modifier_active(hit) {
                body = body.child(self.stack_modifier_field(hit, cx));
            }
            if let Some(grid) = &grid_controls && grid.has_fields() {
                body = body.child(self.grid_fields(hit, grid, window, cx));
            }
            let target = hit.clone();
            let sizing = target.element.style.sizing.clone();
            let busy = self.properties_busy();
            let t = crate::theme::tokens(cx);
            let measured_rect = inspector_anchor_rect(self, &target);
            let measured_w = measured_rect.width.round().max(1.);
            let measured_h = measured_rect.height.round().max(1.);
            let limit_defs = [
                (0usize, "minwidth", "Min width", sizing.min_width, measured_w),
                (1, "maxwidth", "Max width", sizing.max_width, measured_w),
                (2, "minheight", "Min height", sizing.min_height, measured_h),
                (3, "maxheight", "Max height", sizing.max_height, measured_h),
            ];
            for (limit_slot, key, label, value, _) in limit_defs {
                if text_clamped&&limit_slot>=2{continue;}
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
            let mut missing_limits: Vec<_> = limit_defs
                .iter()
                .filter(|(slot, _, _, value, _)| value.is_none()&&(!text_clamped||*slot<2))
                .copied()
                .collect();
            if grid_add {
                missing_limits.push((4, "grid-span", "Grid span", None, 1.));
            }
            if stack_add { missing_limits.push((5, "ignore-stack", "Ignore Stack", None, 1.)); }
            if ratio_add {missing_limits.push((6,"aspect-ratio","Aspect ratio",None,1.));}
            if pivot_add {missing_limits.push((7,"transform-origin","Transform origin",None,1.));}
            if !missing_limits.is_empty() {
                let menu_open = self
                    .cache
                    .get("property:limit-add-open")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut limit_wrap = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW))
                    .when(menu_open, |d| {
                        d.on_mouse_down_out(cx.listener(|s, _, window, cx| {
                            if s.close_modifier_menu(window) {
                                cx.notify();
                            }
                        }))
                    })
                    .child(
                        div().w_full().flex().child(
                            crate::ui::add_modifier_button(
                                "property-limit-add-toggle",
                                "Add layout modifier",
                                cx,
                            )
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, window, cx| {
                                    if menu_open {
                                        s.close_modifier_menu(window);
                                    } else {
                                        s.open_modifier_menu("property:limit-add-open", window);
                                    }
                                    cx.notify();
                                }))
                            }),
                        ),
                    );
                if menu_open {
                    let menu_focus = self.behaviour_menu_focus.clone();
                    let active_idx = self
                        .cache
                        .get("property:modifier-menu-index")
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize;
                    let item_count = missing_limits.len();
                    let active_idx = active_idx.min(item_count.saturating_sub(1));
                    let apply_limit = {
                        let target = target.clone();
                        Rc::new(move |s: &mut AppView, limit_slot: usize, default_val: f64, window: &mut Window, cx: &mut Context<AppView>| {
                            s.close_modifier_menu(window);
                            if limit_slot == 4 {
                                s.add_grid_span(&target, cx);
                                return;
                            }
                            if limit_slot == 5 {
                                s.add_ignore_stack(&target, cx);
                                return;
                            }
                            if limit_slot == 6 {
                                s.add_aspect_ratio(&target,cx);
                                return;
                            }
                            if limit_slot == 7 {
                                s.add_transform_origin(&target,cx);
                                return;
                            }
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
                        })
                    };
                    let key_limits: Vec<(usize, f64)> = missing_limits
                        .iter()
                        .map(|(slot, _, _, _, default_val)| (*slot, *default_val))
                        .collect();
                    let mut menu = div()
                        .id("property-limit-add-menu")
                        .track_focus(&menu_focus)
                        .occlude()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .w_full()
                        .flex()
                        .flex_col()
                        .p(px(crate::theme::SPACE_1))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .when(!busy, |el| {
                            let apply_limit = apply_limit.clone();
                            el.on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                                let k = event.keystroke.key.as_str();
                                match k {
                                    "up" | "arrowup" => {
                                        let next = if active_idx == 0 { item_count.saturating_sub(1) } else { active_idx - 1 };
                                        s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                    "down" | "arrowdown" => {
                                        let next = (active_idx + 1) % item_count.max(1);
                                        s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                    "enter" | "return" => {
                                        if let Some(&(slot, default_val)) = key_limits.get(active_idx) {
                                            apply_limit(s, slot, default_val, window, cx);
                                        }
                                        cx.stop_propagation();
                                    }
                                    "escape" => {
                                        s.pop_top_overlay(window, cx);
                                        cx.stop_propagation();
                                    }
                                    _ => {}
                                }
                            }))
                        });
                    for (idx, (limit_slot, key, label, _, default_val)) in missing_limits.into_iter().enumerate() {
                        let apply_limit = apply_limit.clone();
                        menu = menu.child(
                            div()
                                .id(SharedString::from(format!("property-limit-add-{key}")))
                                .when(limit_slot == 5, |el| el.tooltip(crate::ui::tip("Position absolutely inside Stack")))
                                .w_full()
                                .h(px(24.))
                                .px(px(crate::theme::SPACE_3))
                                .flex()
                                .items_center()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.text)
                                .when(idx == active_idx, |s| s.bg(t.surface_muted))
                                .cursor_pointer()
                                .hover(move |s| s.bg(t.surface_muted))
                                .child(label)
                                .when(!busy, |btn| {
                                    btn.on_click(cx.listener(move |s, _, window, cx| {
                                        apply_limit(s, limit_slot, default_val, window, cx);
                                    }))
                                }),
                        );
                    }
                    limit_wrap = limit_wrap.child(menu);
                }
                body = body.child(limit_wrap);
            }
        }

        if hits.iter().all(|hit| hit.element.kind == ElementKind::Box && !hit.element.layout.is_free()) {
            body = body.child(self.padding_fields(&targets, window, cx));
        }
        if hits.iter().all(|hit| !hit.element.meta.document_icon && hit.element.kind.holds_children()) {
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
        if !hits.iter().any(|hit| self.stack_modifier_active(hit)) {
            body = body.child(self.position_mode_section(hits, window, cx));
        }
        body
    }

    fn padding_fields(
        &mut self,
        targets: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let compensated=targets.iter().any(|hit|self.stack_gap_compensated(hit));
        if compensated && targets.len()!=1{
            return div().w_full().text_size(px(crate::theme::TEXT_XS)).text_color(crate::theme::tokens(cx).muted)
                .child("Select one overlapping Stack to edit Padding.");
        }
        let padding = if compensated{self.stack_effective_padding(&targets[0])}else{shared(targets, element_padding)};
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
            NumberFieldPrefix::Label("Padding", None),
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
                if targets.len()==1&&s.stack_gap_compensated(&targets[0]){
                    return s.preview_stack_padding(&targets[0],|_|ElementPadding{top:value,right:value,bottom:value,left:value});
                }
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
                .focusable()
                .tab_stop(!self.properties_ownership_locked())
                .focus(move |s| s.border_color(t.accent))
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
                        if targets.len()==1&&s.stack_gap_compensated(&targets[0]){
                            return s.preview_stack_padding(&targets[0],|p|with_padding_side(p,index,value));
                        }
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
                            let document_style_containers = s
                                .session
                                .project()
                                .page(hit.page)
                                .ok()
                                .and_then(|p| p.size(hit.size))
                                .and_then(|sz| sz.code())
                                .filter(|c| c.has_container_queries())
                                .and_then(|_| {
                                    s.cef_canvas.inspected_containers(
                                        (hit.page, hit.size),
                                        hit.element.id,
                                        s.session.project().revision,
                                    )
                                })
                                .cloned();
                            ElementPatch {
                                id: hit.element.id,
                                layout: Some(with_layout_padding(
                                    &hit.element.layout,
                                    shared.unwrap_or(next.top),
                                )),
                                style: Some(style),
                                document_style_containers,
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
        if targets.iter().any(|hit|self.stack_gap_compensated(hit)){
            let [hit]=targets else{self.set_notice("Select one overlapping Stack to edit Padding.",false,cx);return;};
            match self.plan_stack_padding(hit,change){
                Ok(code)=>self.commit_layout_modifier(hit.page,hit.size,code,cx),
                Err(e)=>self.set_notice(&e.to_string(),false,cx),
            }
            return;
        }
        let container_map: BTreeMap<(Uuid, Uuid, Uuid), desegnos_core::BrowserLayerContainers> =
            targets
                .iter()
                .filter_map(|hit| {
                    let project = self.session.project();
                    project
                        .page(hit.page)
                        .ok()?
                        .size(hit.size)?
                        .code()
                        .filter(|c| c.has_container_queries())?;
                    let geometry = self.cef_canvas.inspected_containers(
                        (hit.page, hit.size),
                        hit.element.id,
                        project.revision,
                    )?;
                    Some(((hit.page, hit.size, hit.element.id), geometry.clone()))
                })
                .collect();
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
                document_style_containers: container_map
                    .get(&(hit.page, hit.size, hit.element.id))
                    .cloned(),
                ..Default::default()
            }
        });
    }

    fn parametric_shape_rows(&mut self,hit:&Hit,shape:desegnos_core::ParametricShape,window:&mut Window,cx:&mut Context<Self>)->Div{
        let target=(hit.page,hit.element.id,hit.size);
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let count_label=if shape.kind==desegnos_core::ParametricKind::Star{"Points"}else{"Sides"};
        let mut fields=vec![("property-parametric-count",count_label,None,shape.count as f64,3.,60.,true)];
        if shape.kind==desegnos_core::ParametricKind::Star {fields.push(("property-parametric-ratio","Inner ratio",Some("%"),shape.inner_ratio*100.,5.,95.,false));}
        fields.push(("property-parametric-radius","Corner radius",Some("px"),shape.corner_radius,0.,4096.,false));
        for (key,label,unit,value,min,max,whole) in fields {
            let rule=if whole{FieldRule::whole(min,max)}else{FieldRule::number(Some(min),Some(max))};
            let commit_rule=rule.clone();
            let initial=super::property_fields::shown_number(value);
            body=body.child(self.field_number(key,NumberFieldPrefix::Label(label,None),unit,Some(value),"Mixed",move|s,text,cx|{
                let Some(resolved)=commit_rule.resolve_commit(text,&initial)else{
                    s.show_constraint(key,commit_rule.constraint(),cx);return;
                };
                s.fields.constraints.remove(key);
                if resolved==initial{cx.notify();return;}
                let Some(value)=number(&resolved)else{
                    s.show_constraint(key,commit_rule.constraint(),cx);return;
                };
                match s.parametric_shape_command(target,key,value) {
                    Ok((_,command))=>s.execute(command,cx),
                    Err(error)=>s.show_constraint(key,error.to_string().into(),cx),
                }
            },rule,window,cx));
            self.set_scrub_preview(key,move|s,value|{
                let value=if whole{value.round().clamp(min,max)}else{value.clamp(min,max)};
                let (project,command)=s.parametric_shape_command(target,key,value).ok()?;
                project.apply(project.revision,command).ok().map(|preview|(preview,None))
            });
        }
        body
    }

    fn parametric_shape_command(&self,target:(Uuid,Uuid,Uuid),key:&str,value:f64)->desegnos_core::Result<(Project,Command)>{
        let error=|message:&str|desegnos_core::Error(message.into());
        match key{
            "property-parametric-count" if value.is_finite()&&value.fract()==0.&&(3. ..=60.).contains(&value)=>{},
            "property-parametric-ratio" if value.is_finite()&&(5. ..=95.).contains(&value)=>{},
            "property-parametric-radius" if value.is_finite()&&(0. ..=4096.).contains(&value)=>{},
            "property-parametric-count"=>return Err(error("Enter a whole number from 3 to 60.")),
            "property-parametric-ratio"=>return Err(error("Enter an inner ratio from 5 to 95%.")),
            "property-parametric-radius"=>return Err(error("Enter a corner radius from 0 to 4096 px.")),
            _=>return Err(error("Choose a shape parameter.")),
        }
        let project=self.session.project();
        if self.request_locks_layer(target.0,target.2,target.1){return Err(error("This shape is locked by a request."));}
        let layout=project.page(target.0)?.size(target.2).ok_or_else(||error("This shape’s layout no longer exists."))?;
        let code=layout.document_source().ok_or_else(||error("This layout has no editable document."))?;
        let mut shape=desegnos_core::document_parametric_shape(code,target.1).ok_or_else(||error("This shape’s path changed. Edit its points instead."))?;
        let quad=self.cef_canvas.live_quad((target.0,target.2),target.1).ok_or_else(||error("Wait for this shape’s canvas bounds to appear, then try again."))?;
        let rect=quad.local_rect();
        if !rect.width.is_finite()||!rect.height.is_finite()||rect.width<=0.||rect.height<=0.{
            return Err(error("This shape has no measurable width or height. Make it visible before editing."));
        }
        shape.size=[rect.width,rect.height];
        match key{
            "property-parametric-count"=>shape.count=value as u32,
            "property-parametric-ratio"=>shape.inner_ratio=value/100.,
            "property-parametric-radius"=>shape.corner_radius=value,
            _=>unreachable!("parameter validated above"),
        }
        let next=desegnos_core::update_document_parametric_shape(code,target.1,shape)?;
        Ok(((*project).clone(),desegnos_core::document_vector_command(target.0,target.2,code,next)))
    }

    fn box_border_line_style(&self, hit: &Hit) -> BoxBorderLineStyle {
        if !self.is_document_hit(hit) {
            return BoxBorderLineStyle::Uniform(hit.element.style.stroke.style);
        }
        if self.display_project.is_none()
            && let Some(map) = self.cef_canvas.inspected_style((hit.page, hit.size), hit.element.id)
            && let Some(classified) = desegnos_core::classify_border_line_style_from_decls(map)
        {
            return classified;
        }
        let project = self
            .display_project
            .as_ref()
            .unwrap_or_else(|| self.session.project());
        if let Some(size) = project.page(hit.page).ok().and_then(|p| p.size(hit.size))
            && let Some(code) = size.document_source()
            && code.has_container_queries()
            && let Some(geometry) = self.inspector_containers((hit.page, hit.size), hit.element.id)
        {
            let underlying = desegnos_core::document_box_stroke_base(code, hit.element.id);
            let target_code = underlying.as_ref().unwrap_or(code);
            let lens = desegnos_core::CascadeLens::for_project(project, target_code, f64::from(size.width))
                .with_container_geometry(geometry);
            let sides = desegnos_core::resolve_border_sides_from_cascade(&lens, hit.element.id);
            if let Some(classified) = desegnos_core::classify_border_line_style(&sides) {
                return classified;
            }
        }
        hit.element
            .meta
            .border_line_style
            .clone()
            .unwrap_or(BoxBorderLineStyle::Uniform(hit.element.style.stroke.style))
    }

    pub(super) fn box_border_sides(&self, hit: &Hit) -> desegnos_core::StrokeSides {
        if self.is_document_hit(hit)
            && self.display_project.is_none()
            && let Some(map) = self.cef_canvas.inspected_style((hit.page, hit.size), hit.element.id)
            && let Some(measured) = desegnos_core::classify_border_sides_from_decls(map)
        {
            return measured;
        }
        hit.element.style.stroke.sides
    }

    pub(super) fn appearance_section(
        &mut self,
        hits: &[Hit],
        multi: bool,
        kind: Option<&ElementKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.mask_group_active(hits){
            let row=self.mask_modifier_row(hits,true,cx);
            return div().w_full().flex().flex_col().child(row);
        }
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let has_parametric=hits.iter().any(|h|h.element.meta.document_parametric.is_some());
        if hits.len()==1 && let Some(shape)=hits[0].element.meta.document_parametric {
            body=body.child(self.parametric_shape_rows(&hits[0],shape,window,cx));
        }
        let has_icons=hits.iter().any(|h|h.element.meta.document_icon);
        let icon_ownership = hits
            .iter()
            .filter(|h| h.element.meta.document_icon)
            .filter_map(|h| {
                let code = self.session.project().page(h.page).ok()?.size(h.size)?.code()?;
                let scope = self.authored_scope(h.page, h.size, &code.html, &code.css);
                AUTHORED_PROPS_CACHE.with(|cache| {
                    let mut cache = cache.borrow_mut();
                    let entry = cache.entry_for(
                        Some(scope),
                        h.page,
                        h.size,
                        Some(code),
                        &code.html,
                        &code.css,
                    );
                    *entry
                        .icon_ownership
                        .entry(h.element.id)
                        .or_insert_with(|| desegnos_core::document_icon_ownership(code, h.element.id))
                })
            })
            .collect::<Vec<_>>();
        let icon_fill_owned=icon_ownership.iter().any(|o|o.fill);
        let icon_stroke_owned=icon_ownership.iter().any(|o|o.stroke);
        let icon_width_owned=icon_ownership.iter().any(|o|o.width);
        let fill = shared(hits, |e| e.style.fill.clone());
        let stroke_colour = shared(hits, |e| e.style.stroke.color.clone());
        let stroke_width = shared(hits, |e| e.style.stroke.width);
        let has_colour_styles = !self.session.project().styles.colours.is_empty();
        let authored_css_fill: Option<&'static str> = hits.iter().find_map(|h| {
            let actual_bg = self
                .inspector_style((h.page, h.size), h.element.id)
                .and_then(|s| s.get("background-image").or_else(|| s.get("background")))
                .map(|v| v.to_ascii_lowercase())
                .unwrap_or_default();
            let project = self.session.project();
            let size = project.page(h.page).ok().and_then(|p| p.size(h.size))?;
            let code = size.code()?;
            let scope = self.authored_scope(h.page, h.size, &code.html, &code.css);
            let containers = if code.has_container_queries() {
                self.inspector_containers((h.page, h.size), h.element.id).cloned()
            } else {
                None
            };
            let key = (h.element.id, size.width);
            let cached = AUTHORED_PROPS_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let entry = cache.entry_for(
                    Some(scope),
                    h.page,
                    h.size,
                    Some(code),
                    &code.html,
                    &code.css,
                );
                entry
                    .authored_css_fills
                    .get(&key)
                    .and_then(|(g, bg, val)| (g == &containers && bg == &actual_bg).then_some(*val))
            });
            if let Some(val) = cached {
                return val;
            }
            let lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(size.width));
            let lens = if let Some(ref geometry) = containers {
                lens.with_container_geometry(geometry)
            } else {
                lens
            };
            let declarations = lens.declarations(h.element.id, desegnos_core::CascadeState::Default);
            let mut computed = None;
            for prop_key in ["background-image", "background"] {
                if let Some(d) = declarations.get(prop_key) {
                    let raw = d.raw_value.to_ascii_lowercase();
                    let resolved = d.resolved_value.to_ascii_lowercase();
                    if raw.contains("var(")
                        && resolved.contains("var(")
                        && (raw.contains("gradient(")
                            || resolved.contains("gradient(")
                            || actual_bg.contains("gradient("))
                    {
                        computed = Some("Gradient");
                        break;
                    }
                    if resolved.contains("conic-gradient(")
                        || resolved.contains("repeating-linear-gradient(")
                        || resolved.contains("repeating-radial-gradient(")
                    {
                        computed = Some("Gradient");
                        break;
                    }
                    if resolved.contains("url(")
                        && !resolved.contains("--desegnos-fill-")
                        && h.element.image.is_none()
                    {
                        computed = Some("Image");
                        break;
                    }
                }
            }
            AUTHORED_PROPS_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let entry = cache.entry_for(
                    Some(scope),
                    h.page,
                    h.size,
                    Some(code),
                    &code.html,
                    &code.css,
                );
                entry
                    .authored_css_fills
                    .insert(key, (containers, actual_bg, computed));
            });
            computed
        });
        if let Some(authored_label) = authored_css_fill {
            body = body.child(Self::authored_stroke_row(
                "Fill",
                "property-variable-gradient-authored",
                Some(authored_label.into()),
                cx,
            ));
        } else if icon_fill_owned {
            body=body.child(Self::authored_stroke_row("Fill","property-icon-fill-authored",None,cx));
        } else if kind != Some(&ElementKind::Line) {
            let colour = self.colour_field_preview(
                if has_icons {"property-icon-fill"} else {"property-fill"},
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
            body = body.child(colour);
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
            let dot_pattern_info: Vec<Option<(String, bool)>> = hits
                .iter()
                .map(|h| {
                    let project = self.session.project();
                    let size = project.page(h.page).ok()?.size(h.size)?;
                    let code = size.code()?;
                    let scope = self.authored_scope(h.page, h.size, &code.html, &code.css);
                    let containers = if code.has_container_queries() {
                        self.inspector_containers((h.page, h.size), h.element.id).cloned()
                    } else {
                        None
                    };
                    let key = (h.element.id, size.width);
                    let cached = AUTHORED_PROPS_CACHE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        let entry = cache.entry_for(
                            Some(scope),
                            h.page,
                            h.size,
                            Some(code),
                            &code.html,
                            &code.css,
                        );
                        entry
                            .dot_patterns
                            .get(&key)
                            .and_then(|(g, v)| (g == &containers).then(|| v.clone()))
                    });
                    if let Some(hit_val) = cached {
                        return hit_val;
                    }
                    let lens = desegnos_core::CascadeLens::for_project(
                        project,
                        code,
                        f64::from(size.width),
                    );
                    let lens = if let Some(ref g) = containers {
                        lens.with_container_geometry(g)
                    } else {
                        lens
                    };
                    let computed = lens
                        .get(
                            h.element.id,
                            desegnos_core::CascadeState::Default,
                            "background-image",
                        )
                        .and_then(|decl| {
                            let color =
                                desegnos_core::extract_css_dot_pattern_color_for_background(
                                    &decl.raw_value,
                                    &decl.resolved_value,
                                )?;
                            let editable = desegnos_core::plan_css_dot_pattern_edit_for_element(
                                code,
                                h.element.id,
                                &decl.raw_value,
                                &decl.resolved_value,
                                "#000000",
                            )
                            .is_some();
                            Some((color, editable))
                        });
                    AUTHORED_PROPS_CACHE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        let entry = cache.entry_for(
                            Some(scope),
                            h.page,
                            h.size,
                            Some(code),
                            &code.html,
                            &code.css,
                        );
                        entry
                            .dot_patterns
                            .insert(key, (containers, computed.clone()));
                    });
                    computed
                })
                .collect();
            if !has_icons && dot_pattern_info.iter().all(Option::is_some) && !dot_pattern_info.is_empty() {
                let all_editable = dot_pattern_info
                    .iter()
                    .all(|info| info.as_ref().is_some_and(|(_, ed)| *ed));
                if all_editable {
                    let first_dot = dot_pattern_info[0].as_ref().map(|(c, _)| c.clone());
                    let same_dot = dot_pattern_info
                        .iter()
                        .all(|info| info.as_ref().map(|(c, _)| c) == first_dot.as_ref());
                    let dot_targets = targets.clone();
                    let preview_targets = targets.clone();
                    let dot_picker = self.colour_field_preview(
                        "property-pattern-colour",
                        "Pattern colour",
                        same_dot.then_some(first_dot.as_deref()).flatten(),
                        !same_dot,
                        "#334155",
                        false,
                        "pattern",
                        move |s: &mut AppView, value: Option<String>, pinned_id: Option<Uuid>, cx| {
                            let Some(next_colour) = pinned_id
                                .map(|id| format!("var(--colour-{id})"))
                                .or(value)
                            else {
                                return;
                            };
                            s.patch_dot_pattern_colour(&dot_targets, &next_colour, cx);
                        },
                        move |s: &AppView, value: Option<String>| {
                            let next_colour = value?;
                            s.preview_dot_pattern_colour(&preview_targets, &next_colour)
                        },
                        window,
                        cx,
                    );
                    body = body.child(dot_picker);
                } else {
                    body = body.child(crate::ui::property_row(
                        "Pattern colour",
                        None,
                        crate::ui::dock_link_action("pattern-colour-edit-in-code", "Authored CSS", cx)
                            .on_click(cx.listener(|s, _, window, cx| {
                                s.open_code_css_for_selection(window, cx);
                            })),
                        px(124.),
                        cx,
                    ));
                }
            }
        }
        if !has_icons { body = body.child(self.fill_overlay_rows(hits,window,cx)); }
        if self.text_clip_active(hits){body=body.child(self.mask_modifier_row(hits,false,cx));}
        let stroke_kind = kind
            .cloned()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let projected_stroke_active = stroke_kind == ElementKind::Line
            || hits.iter().any(|h| {
                h.element.style.stroke.width > 0.0
                    && (h.element.style.references.stroke.is_some()
                        || h.element.style.stroke.color.as_deref().is_some_and(|colour| {
                            desegnos_core::Rgba::parse(colour).is_some_and(|colour| colour.a > 0.0)
                        }))
            });
        let stroke_geometry=if !has_icons && (projected_stroke_active||hits.iter().any(|h|matches!(h.element.kind,ElementKind::Path{..}|ElementKind::Line))){
            hits.iter().map(|h|self.stroke_values(h)).collect::<Option<Vec<_>>>().unwrap_or_default()
        }else{Vec::new()};
        let stroke_colour_owned=icon_stroke_owned || stroke_geometry.iter().any(|g|g.authored_owns(&["stroke"]));
        let stroke_width_owned=icon_width_owned || stroke_geometry.iter().any(|g|g.authored_owns(&["stroke-width"]));
        let stroke_active=projected_stroke_active||stroke_colour_owned||stroke_width_owned;
        if stroke_active {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            if stroke_colour_owned {
                body=body.child(Self::authored_stroke_row("Stroke","property-stroke-authored",if icon_stroke_owned {None}else{stroke_colour.clone().flatten()},cx));
            }else{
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
            if stroke_kind != ElementKind::Line && !stroke_width_owned {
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
            }
            let stroke_ref = shared(hits, |e| e.style.references.stroke).flatten();
            if !stroke_colour_owned && (has_colour_styles || stroke_ref.is_some()) {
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
            if stroke_width_owned {
                body=body.child(Self::authored_stroke_row("Stroke width","property-stroke-width-authored",if icon_width_owned{None}else{stroke_width.filter(|v|*v>0.).map(|v|format!("{v} px"))},cx));
            }else{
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
            }
            let vector_stroke=hits.iter().all(|h|matches!(h.element.kind,ElementKind::Line|ElementKind::Path{..}));
            if !vector_stroke && !has_icons{
            let resolved_line_styles: Vec<BoxBorderLineStyle> = hits
                .iter()
                .map(|h| self.box_border_line_style(h))
                .collect();
            let authored_line_style = resolved_line_styles.iter().find_map(|s| match s {
                BoxBorderLineStyle::Authored(raw) => Some(raw.clone()),
                _ => None,
            });
            if let Some(raw_style) = authored_line_style {
                body = body.child(Self::authored_stroke_row(
                    "Line style",
                    "property-stroke-line-style-authored",
                    Some(raw_style),
                    cx,
                ));
            } else {
                let first_uniform = resolved_line_styles.first().and_then(|s| match s {
                    BoxBorderLineStyle::Uniform(st) => Some(*st),
                    _ => None,
                });
                let stroke_line_style = first_uniform.filter(|first| {
                    resolved_line_styles
                        .iter()
                        .all(|s| matches!(s, BoxBorderLineStyle::Uniform(st) if st == first))
                });
                let has_mixed_per_side = resolved_line_styles
                    .iter()
                    .any(|s| matches!(s, BoxBorderLineStyle::Mixed));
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
                            if has_mixed_per_side {
                                s.patch_authored_css_property_per_target(
                                    &targets,
                                    "border-style",
                                    |_, _| next.as_str().to_owned(),
                                    cx,
                                );
                            } else {
                                s.patch_style(&targets, cx, move |style| {
                                    style.stroke.style = next;
                                });
                            }
                        }
                    },
                    window,
                    cx,
                ));
            }
            }
            if !has_icons {body=body.child(self.stroke_geometry_rows(hits,&stroke_geometry,window,cx));}
            if !has_icons && !matches!(
                stroke_kind,
                ElementKind::Line | ElementKind::Ellipse | ElementKind::Path { .. }
            ) {
                let resolved_sides: Vec<desegnos_core::StrokeSides> =
                    hits.iter().map(|h| self.box_border_sides(h)).collect();
                let sides = resolved_sides
                    .first()
                    .copied()
                    .filter(|first| resolved_sides.iter().all(|s| s == first));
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
        let document_radius = !hits.is_empty() && hits.iter().all(|hit| {
            self.is_document_hit(hit) && !matches!(hit.element.kind, ElementKind::Ellipse)
        });
        let document_corners: Option<Vec<[CssCornerRadius; 4]>> = document_radius
            .then(|| hits.iter().map(|hit| self.document_corners_read(hit, true)).collect::<Option<Vec<_>>>())
            .flatten();
        let all_pct_radius = document_corners.as_ref().is_some_and(|layers| {
            layers.iter().flatten().all(|corner| corner.x.unit == "%" && corner.y.unit == "%")
        });
        let doc_uniform = document_corners.as_ref().and_then(|layers| {
            let first = &layers.first()?[0].x;
            layers.iter().flatten().all(|corner|
                [&corner.x, &corner.y].iter().all(|axis| axis.unit == first.unit && (axis.value - first.value).abs() < 1e-6)
            ).then_some(first.value)
        });
        let has_split_radii = if document_radius {
            doc_uniform.is_none()
        } else {
            hits.iter().any(|e| e.element.style.corner_radii.is_some_and(|r| r.is_uniform().is_none()))
        };
        let shows_radius = multi
            || kind.is_some_and(|kind| !matches!(kind, ElementKind::Text | ElementKind::Line))
            || uniform_radius.unwrap_or(0.) > 0.
            || doc_uniform.unwrap_or(0.) > 0.
            || all_pct_radius
            || has_split_radii;
        if shows_radius && !has_icons && !has_parametric && !hits.iter().any(|h|h.element.meta.document_compound) {
            let expanded = self
                .cache
                .get("property-radius-open")
                .and_then(Value::as_bool)
                .unwrap_or(has_split_radii);
            let t = crate::theme::tokens(cx);
            let mut radius_row = div().flex().items_center().gap_1().w_full();
            let radius_unit = if all_pct_radius { "%" } else { "px" };
            let radius_value = if document_radius { doc_uniform } else { uniform_radius };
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
                        if document_radius {
                            let formatted = radius_value_css(val, radius_unit);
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
                    if document_radius {
                        let formatted = radius_value_css(value, radius_unit);
                        s.preview_authored_radius(&targets, "border-radius", |_, _| formatted.clone())
                            .map(|project| (project, None))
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
                    if document_radius {
                        let Some(layers) = document_corners.as_ref() else {
                            grid = grid.child(div().text_xs().text_color(t.muted).child(format!("{prefix}: Edit CSS")));
                            continue;
                        };
                        let split_axes = layers.iter().any(|corners| {
                            let c = &corners[corner_idx];
                            c.x != c.y
                        });
                        let axes: &[Option<usize>] = if split_axes { &[Some(0), Some(1)] } else { &[None] };
                        for &axis in axes {
                            let pick = |corners: &[CssCornerRadius; 4]| -> CssRadiusAxis {
                                let c = &corners[corner_idx];
                                if axis == Some(1) { c.y.clone() } else { c.x.clone() }
                            };
                            let first = pick(&layers[0]);
                            let all_same_unit = layers.iter().all(|corners| pick(corners).unit == first.unit);
                            let unit = if all_same_unit { first.unit } else { "px" };
                            let value = (all_same_unit && layers.iter().all(|corners|
                                (pick(corners).value - first.value).abs() < 1e-6
                            )).then_some(first.value);
                            let suffix = match axis { Some(0) => "-x", Some(_) => "-y", None => "" };
                            let label = match axis { Some(0) => format!("{prefix} X"), Some(_) => format!("{prefix} Y"), None => prefix.to_owned() };
                            let field_key = format!("property-radius-{corner_key}{suffix}");
                            let property = CSS_CORNER_RADIUS[corner_idx];
                            grid = grid.child(self.field_number(
                                &field_key, label.as_str(), Some(unit), value, "Mixed",
                                {
                                    let targets = targets.clone();
                                    move |s: &mut AppView, text: &str, cx| {
                                        let Some(val) = number(text).map(|v| v.max(0.)) else { return; };
                                        if targets.iter().any(|hit| s.document_corners_for_hit(hit).is_none()) {
                                            s.set_notice("This corner has a CSS expression that cannot be edited safely. Use Code.", true, cx);
                                            return;
                                        }
                                        s.patch_authored_css_property_per_target(&targets, property,
                                            |s, hit| {
                                                let corners = s.document_corners_for_hit(hit).expect("checked radius");
                                                radius_corner_value(&corners[corner_idx], axis, val, unit)
                                            }, cx);
                                    }
                                },
                                FieldRule::number(Some(0.), None), window, cx,
                            ));
                            self.set_scrub_preview(&field_key, {
                                let targets = targets.clone();
                                move |s, val| {
                                    if targets.iter().any(|hit| s.document_corners_for_hit(hit).is_none()) { return None; }
                                    s.preview_authored_radius(&targets, property, |s, hit| {
                                        let corners = s.document_corners_for_hit(hit).expect("checked radius");
                                        radius_corner_value(&corners[corner_idx], axis, val, unit)
                                    }).map(|project| (project, None))
                                }
                            });
                        }
                        continue;
                    }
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
        let shown = self.slider_value("property-opacity-slider").or(percent);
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
        let filter_previews: Vec<Option<desegnos_core::DocumentFilterPreview>> = hits
            .iter()
            .map(|hit| {
                let project = self.session.project();
                let size = project.page(hit.page).ok()?.size(hit.size)?;
                let code = size.code()?;
                let scope = self.authored_scope(hit.page, hit.size, &code.html, &code.css);
                let geometry=self.photo_filter_geometry(hit).ok()?;
                let geometry=geometry.as_ref();
                AUTHORED_PROPS_CACHE.with(|cache| {
                    let mut cache = cache.borrow_mut();
                    let entry = cache.entry_for(Some(scope), hit.page, hit.size, Some(code), &code.html, &code.css);
                    if let Some((cached_scope, cached_geometry, preview)) = entry.filter_previews.get(&hit.element.id)
                        && *cached_scope == scope && cached_geometry.as_ref()==geometry
                    {
                        return Some(preview.clone());
                    }
                    let preview = desegnos_core::document_filter_preview_with_geometry(
                        project, code, hit.element.id, f64::from(size.width),geometry,
                    );
                    entry.filter_previews.insert(hit.element.id, (scope, geometry.cloned(), preview.clone()));
                    Some(preview)
                })
            })
            .collect();
        let committed_filters: Vec<_> = filter_previews.iter().zip(hits).map(|(preview, hit)| {
            if let Some(preview) = preview {
                preview.filter.map(|mut filter|{
                    if let Some(pin)=hit.element.style.references.tint
                        && let Some(value)=self.effective_pin_value(hit.page,hit.size,hit.element.id,pin,cx)
                        && let Some(kind)=desegnos_core::ColorFilterKind::tint_from_hex(&value){filter.kind=kind;}
                    filter
                })
            } else if !self.is_document_hit(hit) {
                self.session.project().element(hit.element.id).and_then(|(_, el)| {
                    let mut style = el.style.clone();
                    self.session.project().styles.resolve(&mut style);
                    style.color_filter
                })
            } else {None}
        }).collect();
        let committed_filters:Vec<_>=committed_filters.into_iter()
            .map(|value|value.filter(|f|f.kind.as_str()=="tint")).collect();
        let committed_has_filter = committed_filters.iter().any(Option::is_some);
        if committed_has_filter {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let rm_filter = div()
                .id("property-filter-rm")
                .tooltip(crate::ui::tip("Remove Tint"))
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1().border_color(rgba(0x00000000))
                .hover(move |s| s.bg(t.surface_muted))
                .child(icon("close", 10., t.muted))
                .when(!busy, |btn| {
                    let targets = targets.clone();
                    btn.cursor_pointer().focusable().tab_stop(true).focus(move|d|d.border_color(t.accent)).on_click(cx.listener(move |s, _, window, cx| {
                        window.focus(&s.focus);
                        s.patch_style(&targets, cx, |style| {
                            if style.color_filter.is_some_and(|f|f.kind.as_str()=="tint"){
                                style.color_filter = None;
                                style.references.tint = None;
                            }
                        });
                    }))
                });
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
                                    let strength = style.color_filter.filter(|f|f.kind.as_str()=="tint").map_or(1., |f| f.strength);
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
                                    let strength = style.color_filter.filter(|f|f.kind.as_str()=="tint").map_or(1., |f| f.strength);
                                    style.color_filter = Some(desegnos_core::ColorFilter { kind, strength });
                                    style.references.tint = None;
                                } else if style.color_filter.is_some_and(|f| f.kind.as_str() == "tint") {
                                    style.color_filter = None;
                                    style.references.tint = None;
                                }
                            })
                        }
                    },
                    window,
                    cx,
                );
                let tint_targets: Vec<_> = targets
                    .iter()
                    .zip(filter_previews.iter())
                    .filter_map(|(hit, preview)| {
                        Some(((hit.page, hit.size), hit.element.id, preview.clone()?))
                    })
                    .collect();
                if let Some(picker) = self.fields.pickers.get_mut("property-tint") {
                    picker.preview_tint = Some(Rc::new(move |hex| {
                        super::property_colour::tint_preview(&tint_targets, hex.as_deref())
                    }));
                }
                body = body.child(div().w_full().flex().items_center().gap_1()
                    .child(div().flex_1().min_w(px(0.)).child(crate::ui::property_row("Tint", None, swatch, px(124.), cx)))
                    .child(rm_filter));
            }
            let first_strength=committed_filters.first().and_then(|f|f.map(|f|f.strength));
            let strength=committed_filters.iter().all(|f|f.map(|f|f.strength)==first_strength)
                .then_some(first_strength).flatten();
            let strength_pct = strength.map(|v| (v * 100.).round());
            let shown_strength = self.slider_value("property-filter-slider").or(strength_pct);
            let filter_slider = self.field_slider(
                "property-filter-slider",
                strength_pct,
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, percent, cx| {
                        let strength = (percent.clamp(0., 100.)) / 100.;
                        s.patch_style(&targets, cx, move |style| {
                            if let Some(filter) = &mut style.color_filter && filter.kind.as_str()=="tint" {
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
                            if let Some(filter) = &mut style.color_filter && filter.kind.as_str()=="tint" {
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
                            if let Some(filter) = &mut style.color_filter && filter.kind.as_str()=="tint" {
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
                        if let Some(filter) = &mut style.color_filter && filter.kind.as_str()=="tint" {
                            filter.strength = strength;
                        }
                    })
                    .map(|project| (project, None))
                }
            });
        }
        let (photo_rows,missing_photo)=self.photo_filter_rows(hits,window,cx);
        if missing_photo.len()!=desegnos_core::PhotoFilterKind::ALL.len(){body=body.child(photo_rows);}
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
                    btn.on_click(cx.listener(move |s, _, window, cx| {
                        window.focus(&s.focus);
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
                        .when(hit.element.meta.document_parametric.is_none()&&!hit.element.meta.document_compound, |row|row.child(close_btn)),
                );
            }
            if matches!(&hit.element.kind,ElementKind::Line){
                let editing=self.is_editing_vector_target(hit.element.id,false);
                body=body.child(crate::ui::dock_action("property-line-edit-points",if editing{"Done"}else{"Edit points"},cx).when(!busy,|btn|btn.on_click(cx.listener(move|s,_,window,cx|{
                    window.focus(&s.focus);
                    if editing{s.cancel_vector_edit(cx)}else{s.begin_vector_node_edit(target,false,cx);}
                }))));
            }
            if let Some(row)=self.vector_handle_mode_row(cx){body=body.child(row);}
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
        if !has_icons && self.fill_overlay_available(hits) { add_options.push(("fill-overlay", "Fill overlay")); }
        if self.text_clip_available(hits)&&!self.text_clip_active(hits){add_options.push(("clip-to-text","Clip to text"));}
        if !has_icons && self.shape_mask_available(hits){add_options.push(("use-as-mask","Use as mask"));}
        add_options.extend(missing_photo);
        if !committed_has_filter && filter_previews.iter().all(Option::is_some) {
            add_options.push(("tint", "Tint"));
        }
        if !blend_active {
            add_options.push(("blend", "Blend"));
        }
        if hits.iter().any(|h|h.element.kind==ElementKind::Group){
            add_options.retain(|(id,_)|*id=="use-as-mask");
            body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        }
        if !add_options.is_empty() {
            let t = crate::theme::tokens(cx);
            let busy = self.properties_busy();
            let menu_open = self
                .cache
                .get("property:appearance-add-open")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let max_menu_height=(self.properties_scroll.bounds().size.height-px(64.)).clamp(px(96.),px(288.));
            let menu_height=px(add_options.len() as f32*24.+8.).min(max_menu_height);
            let mut appearance_wrap = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .when(menu_open, |d| {
                    d.on_mouse_down_out(cx.listener(|s, _, window, cx| {
                        if s.close_modifier_menu(window) {
                            cx.notify();
                        }
                    }))
                })
                .child(
                    div().w_full().flex().child(
                        crate::ui::add_modifier_button(
                            "property-appearance-add-toggle",
                            "Add appearance modifier",
                            cx,
                        )
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, event:&ClickEvent, window, cx| {
                                if menu_open {
                                    s.close_modifier_menu(window);
                                } else {
                                    s.fields.appearance_menu_scroll.set_offset(point(px(0.),px(0.)));
                                    s.open_modifier_menu("property:appearance-add-open", window);
                                    let delta=event.position().y+menu_height+px(28.)-s.properties_scroll.bounds().bottom();
                                    if delta>px(0.){
                                        let entity=cx.entity().downgrade();
                                        window.on_next_frame(move|_,cx|{let _=entity.update(cx,|s,cx|{
                                            if s.cache.get("property:appearance-add-open").and_then(Value::as_bool)==Some(true){
                                                let scroll=&s.properties_scroll;let offset=scroll.offset();
                                                scroll.set_offset(point(offset.x,offset.y-delta));
                                                cx.notify();
                                            }
                                        });});
                                    }
                                }
                                cx.notify();
                            }))
                        }),
                    ),
                );
            if menu_open {
                let menu_focus = self.behaviour_menu_focus.clone();
                let item_count = add_options.len();
                let active_idx = (self
                    .cache
                    .get("property:modifier-menu-index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize)
                    .min(item_count.saturating_sub(1));
                let apply_appearance = {
                    let targets = targets.clone();
                    Rc::new(move |s: &mut AppView, action_id: &'static str, window: &mut Window, cx: &mut Context<AppView>| {
                        s.close_modifier_menu(window);
                        if action_id=="fill-overlay" { s.add_fill_overlay(&targets,cx); return; }
                        if action_id=="clip-to-text" { s.change_text_clip(&targets,true,cx); return; }
                        if action_id=="use-as-mask" { s.apply_shape_mask(&targets,cx); return; }
                        if let Some(kind)=desegnos_core::PhotoFilterKind::from_name(action_id){
                            s.change_photo_filter(&targets,kind,Some(kind.initial()),cx);
                            return;
                        }
                        s.patch_style(&targets, cx, move |style| match action_id {
                            "stroke" => {
                                if style.references.stroke.is_none()
                                    && !style.stroke.color.as_deref().is_some_and(|colour| {
                                        desegnos_core::Rgba::parse(colour).is_some_and(|colour| colour.a > 0.0)
                                    }) {
                                    style.stroke.color = Some("#111111".into());
                                }
                                if style.stroke.width <= 0.0 {
                                    style.stroke.width = 1.0;
                                }
                                if !style.stroke.sides.any() {
                                    style.stroke.sides = Default::default();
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
                            "tint" => {
                                if !style.color_filter.is_some_and(|f|f.kind.as_str()=="tint"){
                                    style.color_filter=Some(desegnos_core::ColorFilter{
                                        kind:desegnos_core::ColorFilterKind::Tint([0x43,0x85,0xff,0xff]),
                                        strength:1.0,
                                    });
                                    style.references.tint=None;
                                }
                            }
                            "blend" => {
                                if style.blend_mode == desegnos_core::BlendMode::Normal {
                                    style.blend_mode = desegnos_core::BlendMode::Multiply;
                                }
                            }
                            _ => {}
                        });
                    })
                };
                let key_actions: Vec<&'static str> =
                    add_options.iter().map(|(id, _)| *id).collect();
                let mut menu = div()
                    .id("property-appearance-add-menu")
                    .track_focus(&menu_focus)
                    .track_scroll(&self.fields.appearance_menu_scroll)
                    .max_h(max_menu_height)
                    .overflow_y_scroll()
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(crate::theme::SPACE_1))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .when(!busy, |el| {
                        let apply_appearance = apply_appearance.clone();
                        el.on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "up" | "arrowup" => {
                                    let next = if active_idx == 0 { item_count.saturating_sub(1) } else { active_idx - 1 };
                                    s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                    s.fields.appearance_menu_scroll.scroll_to_item(next);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "down" | "arrowdown" => {
                                    let next = (active_idx + 1) % item_count.max(1);
                                    s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                    s.fields.appearance_menu_scroll.scroll_to_item(next);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "enter" | "return" => {
                                    if let Some(&action_id) = key_actions.get(active_idx) {
                                        apply_appearance(s, action_id, window, cx);
                                    }
                                    cx.stop_propagation();
                                }
                                "escape" => {
                                    s.pop_top_overlay(window, cx);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }))
                    });
                for (idx, (action_id, label)) in add_options.into_iter().enumerate() {
                    let apply_appearance = apply_appearance.clone();
                    menu = menu.child(
                        div()
                            .id(SharedString::from(format!("property-appearance-add-{action_id}")))
                            .w_full()
                            .h(px(24.))
                            .flex_none()
                            .px(px(crate::theme::SPACE_3))
                            .flex()
                            .items_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.text)
                            .when(idx == active_idx, |s| s.bg(t.surface_muted))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_muted))
                            .child(label)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, window, cx| {
                                    apply_appearance(s, action_id, window, cx);
                                }))
                            }),
                    );
                }
                appearance_wrap = appearance_wrap.child(
                    div()
                        .w_full()
                        .occlude()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .child(menu),
                );
            }
            body = body.child(appearance_wrap);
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

    fn commit_scroll_entrance(
        &mut self,project:Uuid,page:Uuid,size:Uuid,ids:&[Uuid],settings:Option<desegnos_core::AppearOnScroll>,
        cx:&mut Context<Self>,
    )->bool{
        if self.session.project().id!=project{return false}
        self.execute_edit_commands(vec![Command::SetAppearOnScroll{page_id:page,size_id:size,ids:ids.to_vec(),settings}],cx)
    }

    fn scroll_entrance_rows(
        &mut self,project:Uuid,page:Uuid,size:Uuid,ids:&[Uuid],settings:desegnos_core::AppearOnScroll,
        window:&mut Window,cx:&mut Context<Self>,
    )->Div{
        use desegnos_core::{AppearOnScroll,EntrancePreset,EntranceEasing};
        let ids=ids.to_vec();
        let commit=Rc::new(move|s:&mut AppView,change:Box<dyn Fn(AppearOnScroll)->AppearOnScroll>,cx:&mut Context<AppView>|{
            if s.session.project().id!=project{return}
            let Some(code)=s.session.project().page(page).ok().and_then(|p|p.size(size)).and_then(|l|l.document_source())else{return};
            let Some(current)=ids.first().and_then(|id|desegnos_core::read_appear_on_scroll(code,*id).ok().flatten())else{return};
            let changed=change(current);
            if changed!=current{s.commit_scroll_entrance(project,page,size,&ids,Some(changed),cx);}
        });
        let preset=self.field_select(
            LabeledText{key:"property-scroll-entrance-preset",label:"Preset",value:Some(settings.preset.as_str()),placeholder:"Fade in"},
            EntrancePreset::OPTIONS,
            {let commit=commit.clone();move|s,value,cx|{
                if let Some(preset)=EntrancePreset::from_str_name(value){
                    commit(s,Box::new(move|v|v.with_preset(preset)),cx);
                }
            }},window,cx);
        let duration=self.field_number("property-scroll-entrance-duration",NumberFieldPrefix::Label("Duration",None),
            Some("s"),Some(settings.duration),"0.6",
            {let commit=commit.clone();move|s,text,cx|{
                if let Some(value)=bounded(text,0.,20.){commit(s,Box::new(move|mut v|{v.duration=value;v}),cx)}
            }},FieldRule::number(Some(0.),Some(20.)).step(0.1),window,cx);
        let delay=self.field_number("property-scroll-entrance-delay",NumberFieldPrefix::Label("Delay",None),
            Some("s"),Some(settings.delay),"0",
            {let commit=commit.clone();move|s,text,cx|{
                if let Some(value)=bounded(text,0.,20.){commit(s,Box::new(move|mut v|{v.delay=value;v}),cx)}
            }},FieldRule::number(Some(0.),Some(20.)).step(0.1),window,cx);
        let mut rows=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW))
            .pl(px(crate::theme::SPACE_3)).child(preset).child(duration).child(delay);
        if settings.preset!=EntrancePreset::FadeIn{
            let max=settings.preset.max_offset();
            let unit=if settings.preset==EntrancePreset::ScaleIn{"%"}else{"px"};
            rows=rows.child(self.field_number("property-scroll-entrance-offset",NumberFieldPrefix::Label("Offset",None),
                Some(unit),Some(settings.offset),"32",
                {let commit=commit.clone();move|s,text,cx|{
                    if let Some(value)=bounded(text,0.,max){commit(s,Box::new(move|mut v|{v.offset=value;v}),cx)}
                }},FieldRule::number(Some(0.),Some(max)),window,cx));
        }
        let easing=self.field_select(
            LabeledText{key:"property-scroll-entrance-easing",label:"Easing",value:Some(settings.easing.as_str()),placeholder:"Ease out"},
            EntranceEasing::OPTIONS,
            {let commit=commit.clone();move|s,value,cx|{
                if let Some(easing)=EntranceEasing::from_str_name(value){commit(s,Box::new(move|mut v|{v.easing=easing;v}),cx);}
            }},window,cx);
        let replay=self.field_choice("property-scroll-entrance-replay","",Some(if settings.replay{"replay"}else{"once"}),
            &[("once","Once"),("replay","Replay")],
            {let commit=commit.clone();move|s,value,cx|{
                let replay=value=="replay";commit(s,Box::new(move|mut v|{v.replay=replay;v}),cx);
            }},cx);
        rows.child(easing).child(replay)
            .child(div().text_size(px(crate::theme::TEXT_XS)).text_color(crate::theme::tokens(cx).muted)
                .child("Shown in Play, Preview and website. Conflicting authored motion stays visible."))
    }

    pub(super) fn behaviour_section(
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
            .and_then(|layout| layout.code());
        let current_html = current_code.map(|c| c.html.as_str()).unwrap_or("");
        let current_css = current_code.map(|c| c.css.as_str()).unwrap_or("");
        let scope = self.authored_scope(page_id, size_id, current_html, current_css);

        let supports_entrance=hits.len()==targets.len()&&targets.iter().all(|h|self.is_document_hit(h))
            &&self.session.project().page(page_id).is_ok_and(|p|p.output==desegnos_core::OutputType::Webpage);
        let layer_locked = current_code
            .and_then(|code| code.layer_index().ok())
            .is_some_and(|index| target_uuids.iter().any(|id| index.locked_by_ancestry(*id)));
        let entrance_locked = supports_entrance && layer_locked;
        let entrance_values = if supports_entrance {
            current_code
                .map(|code| {
                    AUTHORED_PROPS_CACHE.with(|cache| {
                        let mut cache = cache.borrow_mut();
                        let entry = cache.entry_for(
                            Some(scope),
                            page_id,
                            size_id,
                            Some(code),
                            current_html,
                            current_css,
                        );
                        targets
                            .iter()
                            .map(|h| {
                                entry
                                    .appear_on_scroll
                                    .entry(h.element.id)
                                    .or_insert_with(|| {
                                        desegnos_core::read_appear_on_scroll(code, h.element.id)
                                            .map_err(|e| e.to_string())
                                    })
                                    .clone()
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default()
        } else {
            vec![]
        };
        let entrance_configured=entrance_values.iter().any(|v|match v{Ok(settings)=>settings.is_some(),Err(_)=>true});
        let entrance_shared=entrance_values.first().and_then(|v|v.as_ref().ok().copied().flatten())
            .filter(|settings|entrance_values.iter().all(|v|v.as_ref().ok().copied().flatten()==Some(*settings)));
        let entrance_invalid=entrance_values.iter().any(Result::is_err);
        let is_webpage = self
            .session
            .project()
            .page(page_id)
            .is_ok_and(|p| p.output == desegnos_core::OutputType::Webpage);
        let supports_overlay = single.is_some() && is_webpage;
        let overlay_pointer =
            single.and_then(|hit| self.overlay_for_source(page_id, size_id, hit.element.id));
        let supports_scroll_to_section = single.is_some() && is_webpage;
        let scroll_pointer =
            single.and_then(|hit| self.scroll_for_source(page_id, size_id, hit.element.id));
        let trigger_has_other_play = single.is_some_and(|hit| {
            self.trigger_has_conflicting_play_action(
                page_id,
                size_id,
                hit.element.id,
                scroll_pointer
                    .as_ref()
                    .map(|p| p.id)
                    .or_else(|| overlay_pointer.as_ref().map(|p| p.id)),
            )
        });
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

        let width_key = size_width.round() as u32;
        let read_state = |state: &str| -> BTreeMap<String, String> {
            let containers = if current_code.is_some_and(|code| code.has_container_queries()) {
                self.inspector_containers((first.page, first.size), first.element.id).cloned()
            } else {
                None
            };
            let cache_key = (first.element.id, state.to_owned(), width_key);
            let cached = AUTHORED_PROPS_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let entry = cache.entry_for(
                    Some(scope),
                    page_id,
                    size_id,
                    current_code,
                    current_html,
                    current_css,
                );
                entry.state_effects.get(&cache_key).and_then(|(g, map)| {
                    (g == &containers).then(|| map.clone())
                })
            });
            if let Some(hit) = cached {
                return hit;
            }
            let computed: BTreeMap<String, String> = if let Some(cstate) =
                desegnos_core::InteractionState::from_str_name(state)
                    .map(desegnos_core::CascadeState::from_interaction)
            {
                let underlying = current_code.and_then(|code| {
                    desegnos_core::document_box_stroke_base(code, first.element.id)
                });
                let lens = match underlying.as_ref().or(current_code) {
                    Some(code) => desegnos_core::CascadeLens::for_project(
                        self.session.project(),
                        code,
                        size_width,
                    ),
                    None => desegnos_core::CascadeLens::new(current_html, current_css, size_width)
                        .with_project_styles(&self.session.project().styles),
                };
                let lens = if let Some(ref geometry) = containers {
                    lens.with_container_geometry(geometry)
                } else {
                    lens
                };
                lens.state_effect_declarations(first.element.id, cstate, &first.element.style)
                    .into_iter()
                    .map(|(k, d)| (k, d.resolved_value))
                    .collect()
            } else {
                match current_code {
                    Some(code) => desegnos_core::read_state_declarations_from_shared_code(
                        code,
                        first.element.id,
                        state,
                        size_width,
                    ),
                    None => desegnos_core::read_state_declarations_for_width(
                        current_html,
                        current_css,
                        first.element.id,
                        state,
                        size_width,
                    ),
                }
            };
            AUTHORED_PROPS_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                let entry = cache.entry_for(
                    Some(scope),
                    page_id,
                    size_id,
                    current_code,
                    current_html,
                    current_css,
                );
                entry.state_effects.insert(cache_key, (containers, computed.clone()));
            });
            computed
        };
        let hover_decls = read_state("hover");
        let focus_decls = read_state("focus");
        let focus_visible_decls = read_state("focus-visible");
        let active_decls = read_state("active");
        let disabled_decls = read_state("disabled");
        let checked_decls = read_state("checked");
        let mut control_caps = AUTHORED_PROPS_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            let entry = cache.entry_for(
                Some(scope),
                page_id,
                size_id,
                current_code,
                current_html,
                current_css,
            );
            *entry.control_caps.entry(first.element.id).or_insert_with(|| {
                desegnos_core::element_html_control_capabilities(current_html, first.element.id)
            })
        });
        if hits.iter().any(|h| h.element.kind == ElementKind::Button) {
            control_caps.native_disabled = true;
        }
        let supports_disabled = control_caps.supports_disabled();
        let supports_checked = control_caps.supports_checked();
        let pseudo_decorations = AUTHORED_PROPS_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            let entry = cache.entry_for(
                Some(scope),
                page_id,
                size_id,
                current_code,
                current_html,
                current_css,
            );
            entry
                .pseudo_decorations
                .entry(first.element.id)
                .or_insert_with(|| {
                    desegnos_core::read_pseudo_decorations(
                        current_html,
                        current_css,
                        first.element.id,
                    )
                })
                .clone()
        });
        let read_prop = |prop: &str| match current_code {
            Some(code) => desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                code,
                first.element.id,
                prop,
                size_width,
            ),
            None => desegnos_core::resolve_element_css_property_for_width(
                current_html,
                current_css,
                first.element.id,
                prop,
                size_width,
            ),
        };
        let transition_css = read_prop("transition").filter(|v| !is_neutralized_css_value(v));
        let (raw_anim_preset, raw_anim_dur, raw_anim_delay, raw_anim_loop) =
            cached_animation_spec_for_code(
                Some(scope),
                page_id,
                size_id,
                current_code,
                current_html,
                current_css,
                first.element.id,
            );
        let authored_anim_css = read_prop("animation").filter(|v| !is_neutralized_css_value(v));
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
        let mut active_hover_summary = state_override_summary(&hover_decls);
        if active_hover_summary.is_empty() && hover_decls.values().any(|value| !is_neutralized_css_value(value)) {
            active_hover_summary = "Custom CSS".into();
        }
        let active_focus_summary = state_override_summary(&focus_decls);
        let active_focus_visible_summary = state_override_summary(&focus_visible_decls);
        let active_active_summary = state_override_summary(&active_decls);
        let active_disabled_summary = state_override_summary(&disabled_decls);
        let active_checked_summary = state_override_summary(&checked_decls);

        let link_configured = supports_link && (has_link || expanded.as_deref() == Some("link"));
        let hover_configured = !active_hover_summary.is_empty()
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
                toggle_btn = toggle_btn.when(!busy, |btn| btn
                    .when(matches!(id, "appear-on-scroll" | "scroll-to-section"),|b|b.focusable().tab_stop(true).focus(move|d|d.border_color(t.accent)))
                    .on_click(cx.listener(on_toggle)));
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
                    .when(!busy, |btn| btn
                        .when(matches!(id, "appear-on-scroll" | "scroll-to-section"),|b|b.border_1().border_color(rgba(0x00000000)).focusable().tab_stop(true)
                            .focus(move|d|d.border_color(t.accent)))
                        .on_click(cx.listener(on_remove)));
                hdr = hdr.child(toggle_btn).child(rm_btn);
                hdr
            };

        if entrance_locked {
            if entrance_configured {
                let summary=entrance_shared.map(|s|s.preset.label())
                    .unwrap_or(if entrance_invalid{"Invalid settings"}else{"Mixed"});
                body=body.child(div().w_full().flex().flex_col().gap(px(crate::theme::SPACE_1))
                    .child(div().flex().items_center().gap(px(crate::theme::SPACE_2))
                        .child(div().text_size(px(crate::theme::TEXT_XS))
                            .font_weight(crate::theme::WEIGHT_MEDIUM)
                            .text_color(t.text).child("Appear on scroll"))
                        .child(div().text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted).child(summary)))
                    .child(div().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                        .child("Locked. Unlock the layer or group to change it.")));
            }else{
                body=body.child(div().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                    .child("Unlock the layer or group to add Appear on scroll."));
            }
        }else if entrance_configured{
            let is_open=expanded.as_deref()==Some("appear-on-scroll");
            let project=self.session.project().id;
            let ids=target_uuids.clone();
            let summary=entrance_shared.map(|s|s.preset.label().to_owned())
                .unwrap_or_else(||if entrance_invalid{"Invalid settings".into()}else{"Mixed".into()});
            body=body.child(behaviour_header("appear-on-scroll","Appear on scroll",summary,is_open,
                Box::new(move|s,_,_,cx|{
                    if is_open{s.cache.remove("property:behaviour-open");}else{s.cache.insert("property:behaviour-open".into(),json!("appear-on-scroll"));}
                    cx.notify();
                }),
                Box::new(move|s,_,window,cx|{
                    if s.commit_scroll_entrance(project,page_id,size_id,&ids,None,cx){
                        s.cache.remove("property:behaviour-open");window.focus(&s.focus);
                    }
                    cx.notify();
                }),cx));
            if is_open{
                if let Some(settings)=entrance_shared{
                    body=body.child(self.scroll_entrance_rows(project,page_id,size_id,&target_uuids,settings,window,cx));
                }else{
                    body=body.child(div().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                        .child(if entrance_invalid{"Remove invalid settings and add the modifier again."}else{"Select one layer to edit mixed entrances."}));
                }
            }
        }
        if supports_overlay && !layer_locked && let Some(hit)=single
            && (overlay_pointer.is_some()||expanded.as_deref()==Some("overlay")){
            let configured=overlay_pointer.is_some();
            let is_open=expanded.as_deref()==Some("overlay");
            let id=overlay_pointer.as_ref().map(|p|p.id);
            let summary=overlay_pointer.as_ref().and_then(|p|match p.to{
                desegnos_core::PointerTarget::Element{element_id,..}=>desegnos_core::editor_layer_description(self.session.project(),Some(page_id),Some(size_id),element_id).map(|(_,_,name)|name),
                _=>None
            }).unwrap_or_else(||if configured{"Missing target".into()}else{"Choose frame".into()});
            let hdr=behaviour_header("overlay","Open overlay",summary,is_open,
                Box::new(move|s,_,_,cx|{
                    if is_open{s.cache.remove("property:behaviour-open");}
                    else{s.cache.insert("property:behaviour-open".into(),json!("overlay"));}
                    cx.notify();
                }),
                Box::new(move|s,_,_,cx|{
                    if let Some(pointer_id)=id{s.execute(Command::SetPointerOverlay{pointer_id,to:None,settings:None},cx);}
                    s.cache.remove("property:behaviour-open");cx.notify();
                }),cx);
            body=body.child(hdr);
            if is_open{body=body.child(self.overlay_settings_rows(page_id,size_id,hit.element.id,overlay_pointer.as_ref(),window,cx));}
        }
        if supports_scroll_to_section && let Some(hit) = single {
            if layer_locked {
                if let Some(ptr) = &scroll_pointer {
                    let eligible = self.scroll_targets(page_id,size_id,hit.element.id);
                    let summary = match ptr.to {
                        desegnos_core::PointerTarget::Element { element_id, .. } => eligible
                            .iter()
                            .find(|(id, _)| *id == element_id)
                            .map(|(_, name)| name.clone())
                            .unwrap_or_else(|| "Missing or invalid target".into()),
                        _ => "Missing or invalid target".into(),
                    };
                    body = body.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(crate::theme::SPACE_1))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(crate::theme::SPACE_2))
                                    .child(
                                        div()
                                            .text_size(px(crate::theme::TEXT_XS))
                                            .font_weight(crate::theme::WEIGHT_MEDIUM)
                                            .text_color(t.text)
                                            .child("Scroll to section"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(crate::theme::TEXT_XS))
                                            .text_color(t.muted)
                                            .child(summary),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child("Locked. Unlock the layer or group to change it."),
                            ),
                    );
                }
            } else if scroll_pointer.is_some() || expanded.as_deref() == Some("scroll-to-section") {
                let configured = scroll_pointer.is_some();
                let is_open = expanded.as_deref() == Some("scroll-to-section");
                let id = scroll_pointer.as_ref().map(|p| p.id);
                let eligible = self.scroll_targets(page_id,size_id,hit.element.id);
                let summary = scroll_pointer
                    .as_ref()
                    .and_then(|p| match p.to {
                        desegnos_core::PointerTarget::Element { element_id, .. } => eligible
                            .iter()
                            .find(|(eid, _)| *eid == element_id)
                            .map(|(_, name)| name.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| {
                        if configured {
                            "Missing or invalid target".into()
                        } else {
                            "Choose section".into()
                        }
                    });
                let hdr = behaviour_header(
                    "scroll-to-section",
                    "Scroll to section",
                    summary,
                    is_open,
                    Box::new(move |s, _, _, cx| {
                        if is_open {
                            s.cache.remove("property:behaviour-open");
                        } else {
                            s.cache
                                .insert("property:behaviour-open".into(), json!("scroll-to-section"));
                        }
                        cx.notify();
                    }),
                    Box::new(move |s, _, window, cx| {
                        if let Some(pointer_id) = id {
                            s.execute(
                                Command::SetPointerScrollToSection {
                                    pointer_id,
                                    to: None,
                                    settings: None,
                                },
                                cx,
                            );
                        }
                        s.cache.remove("property:behaviour-open");
                        window.focus(&s.focus);
                        cx.notify();
                    }),
                    cx,
                );
                body = body.child(hdr);
                if is_open {
                    body = body.child(
                        div().w_full().pl(px(crate::theme::SPACE_3)).child(
                            self.scroll_to_section_rows(
                                page_id,
                                size_id,
                                hit.element.id,
                                scroll_pointer.as_ref(),
                                window,
                                cx,
                            ),
                        ),
                    );
                }
            }
        }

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
                        let layout_width = s
                            .session
                            .project()
                            .page(page_id)
                            .ok()
                            .and_then(|p| p.size(size_id))
                            .map(|sz| f64::from(sz.width))
                            .unwrap_or(1440.0);
                        s.web_preview_css = s.interaction_preview_css(
                            page_id, size_id, &code.html,
                            &code.css,
                            &toggle_uuids,
                            state_id,
                            layout_width,
                        );
                    }
                    cx.notify();
                }),
                Box::new(move |s, _, _, cx| {
                    let Some(cstate) = desegnos_core::InteractionState::from_str_name(state_id)
                        .map(desegnos_core::CascadeState::from_interaction) else { return; };
                    let mut code = s.code_for_layout(page_id, size_id);
                    let before_code = code.clone();
                    let layout_width = s.session.project().page(page_id).ok()
                        .and_then(|page| page.size(size_id))
                        .map(|size| f64::from(size.width)).unwrap_or(1440.0);
                    for target in &rm_targets {
                        let id = target.element.id;
                        let geometry = s.cef_canvas.inspected_containers(
                            (target.page, target.size), id, s.session.project().revision,
                        );
                        let shared = desegnos_core::SharedPageCode::new(code.clone());
                        let underlying = desegnos_core::document_box_stroke_base(&shared, id);
                        let lens = desegnos_core::CascadeLens::for_project(
                            s.session.project(),
                            underlying.as_ref().unwrap_or(&shared),
                            layout_width,
                        );
                        let lens = if let Some(geometry) = geometry {
                            lens.with_container_geometry(geometry)
                        } else { lens };
                        let mut props = desegnos_core::CascadeWriter::scoped_state_properties(&code.css, id, cstate);
                        props.extend(lens.state_effect_declarations(id, cstate, &target.element.style)
                            .into_keys().filter(|prop| matches!(prop.as_str(),
                                "background" | "background-color" | "color" | "border-color" |
                                "outline" | "transform" | "opacity" | "box-shadow")));
                        for prop in props {
                            if let Err(error) = desegnos_core::CascadeWriter::remove_document_state_property(
                                &mut code, id, layout_width, cstate, &prop, geometry,
                            ) {
                                s.error = Some(error.to_string());
                                cx.notify();
                                return;
                            }
                        }
                    }
                    if s.cache.get("property:behaviour-open").and_then(Value::as_str) == Some(state_id) {
                        s.cache.remove("property:behaviour-open");
                        s.web_preview_css = None;
                    }
                    if code != before_code {
                        s.commit_inspector_layout_code(page_id, size_id, code, cx);
                    } else {
                        cx.notify();
                    }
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
                            .is_some_and(|sz| sz.code().is_some());
                        if target_uuids.len() == 1
                            && has_code
                            && let Some((selector_id, decl_val)) = single_patch
                        {
                            if s.selection_has_locked() {
                                s.set_notice("Unlock the layer before editing its properties.", false, cx);
                                return;
                            }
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
                            s.commit_inspector_layout_code(page_id, size_id, code, cx);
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
                    FieldRule::number(Some(0.05), Some(10.0)).step(0.05),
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
                        s.commit_inspector_layout_code(page_id, size_id, code, cx);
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
                        FieldRule::number(Some(0.1), Some(20.0)).step(0.05),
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
                        FieldRule::number(Some(0.0), Some(20.0)).step(0.05),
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
        let mut behaviour_wrap = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW))
            .when(menu_open, |d| {
                d.on_mouse_down_out(cx.listener(|s, _, window, cx| {
                    if s.close_modifier_menu(window) {
                        cx.notify();
                    }
                }))
            })
            .child(
                div().w_full().flex().child(
                    crate::ui::add_modifier_button(
                        "property-behaviour-add-toggle",
                        "Add behaviour modifier",
                        cx,
                    )
                    .when(!busy, |btn| {
                        let menu_focus = menu_focus.clone();
                        btn.on_click(cx.listener(move |s, _, window, cx| {
                            if menu_open {
                                s.close_modifier_menu(window);
                            } else {
                                s.open_modifier_menu("property:behaviour-add-open", window);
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
                AddEntrance,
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
                        if supports_link
                            || (!layer_locked && (supports_overlay || supports_scroll_to_section))
                        {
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
                        if supports_entrance&&!entrance_locked&&!entrance_configured{
                            motion_items.push(("appear-on-scroll","Appear on scroll",false,BehMenuAction::AddEntrance));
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
                        if supports_overlay
                            && !layer_locked
                            && overlay_pointer.is_none()
                            && scroll_pointer.is_none()
                            && !trigger_has_other_play
                        {
                            action_items.push(("overlay","Open overlay",false,BehMenuAction::OpenBehaviour("overlay")));
                        }
                        if supports_scroll_to_section
                            && !layer_locked
                            && scroll_pointer.is_none()
                            && overlay_pointer.is_none()
                            && !trigger_has_other_play
                        {
                            action_items.push((
                                "scroll-to-section",
                                "Scroll to section",
                                false,
                                BehMenuAction::OpenBehaviour("scroll-to-section"),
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
                                s.close_modifier_menu(window);
                                s.cache.insert("property:behaviour-open".into(), json!(beh_id));
                                s.web_preview_css = None;
                                cx.notify();
                            }
                            BehMenuAction::AddEntrance=>{
                                s.close_modifier_menu(window);
                                let project=s.session.project().id;
                                if s.commit_scroll_entrance(project,page_id,size_id,&target_uuids,
                                    Some(desegnos_core::AppearOnScroll::default()),cx){
                                    s.cache.insert("property:behaviour-open".into(),json!("appear-on-scroll"));
                                    s.scroll_behaviour_menu_into_view(window,cx);
                                }
                                cx.notify();
                            }
                            BehMenuAction::AddTransition => {
                                s.close_modifier_menu(window);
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
                                    .is_some_and(|sz| sz.code().is_some());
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
                                    s.commit_inspector_layout_code(page_id, size_id, code, cx);
                                }
                            }
                            BehMenuAction::AddStateChange(state_id, change_id) => {
                                s.close_modifier_menu(window);
                                if s.selection_has_locked() {
                                    s.set_notice("Unlock the layer before editing its properties.", false, cx);
                                    return;
                                }
                                let code_now = s.code_for_layout(page_id, size_id);
                                let layout_width = s
                                    .session
                                    .project()
                                    .page(page_id)
                                    .ok()
                                    .and_then(|p| p.size(size_id))
                                    .map(|sz| f64::from(sz.width))
                                    .unwrap_or(1440.0);
                                let cur_decls = target_uuids
                                    .first()
                                    .map(|id| {
                                        if let (Some(state), Some(geometry)) = (
                                            desegnos_core::InteractionState::from_str_name(state_id),
                                            s.cef_canvas.inspected_containers(
                                                (page_id, size_id), *id, s.session.project().revision,
                                            ),
                                        ) {
                                            let shared = desegnos_core::SharedPageCode::new(code_now.clone());
                                            return desegnos_core::CascadeLens::for_project(s.session.project(), &shared, layout_width)
                                                .with_container_geometry(geometry)
                                                .declarations(*id, desegnos_core::CascadeState::from_interaction(state))
                                                .into_iter().map(|(name, decl)| (name, decl.resolved_value)).collect();
                                        }
                                        desegnos_core::read_state_declarations_for_width(
                                            &code_now.html,
                                            &code_now.css,
                                            *id,
                                            state_id,
                                            layout_width,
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
                                let cascade_state =
                                    desegnos_core::InteractionState::from_str_name(state_id)
                                        .map(desegnos_core::CascadeState::from_interaction);
                                let mut preview_code = code_now;
                                for id in &target_uuids {
                                    if let (Some(cstate), Some(val)) = (cascade_state, raw_val.as_deref()) {
                                        let shared_verify = desegnos_core::SharedPageCode::new(preview_code.clone());
                                        let underlying = desegnos_core::document_box_stroke_base(&shared_verify, *id);
                                        let verify_html = underlying.as_ref().map_or(preview_code.html.as_str(), |u| u.html.as_str());
                                        let res = desegnos_core::StyleBinding::raw(prop, cstate).write_with_geometry(
                                            verify_html, &preview_code.css, *id, layout_width,
                                            &val.to_owned(),
                                            s.cef_canvas.inspected_containers((page_id, size_id), *id, s.session.project().revision),
                                        );
                                        if !res.verified {
                                            s.error = Some(format!(
                                                "Could not override {prop} in {state_id}: a stronger rule wins."
                                            ));
                                            cx.notify();
                                            return;
                                        }
                                        preview_code.css = res.css;
                                    } else {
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
                                        let important_val = raw_val
                                            .as_deref()
                                            .map(super::property_behaviour::ensure_important);
                                        let mut patch = BTreeMap::new();
                                        patch.insert(prop.to_owned(), important_val);
                                        preview_code.css = desegnos_core::patch_managed_css(
                                            &preview_code.css,
                                            &selector,
                                            None,
                                            &patch,
                                        );
                                    }
                                }
                                s.cache
                                    .insert("property:behaviour-open".into(), json!(state_id));
                                s.web_preview_css =
                                    s.interaction_preview_css(
                                        page_id, size_id, &preview_code.html,
                                        &preview_code.css,
                                        &target_uuids,
                                        state_id,
                                        layout_width,
                                    );
                                s.commit_inspector_layout_code(page_id, size_id, preview_code, cx);
                            }
                            BehMenuAction::CustomCss => {
                                s.close_modifier_menu(window);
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
                                s.close_modifier_menu(window);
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
                            s.pop_top_overlay(window, cx);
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
            behaviour_wrap = behaviour_wrap.child(menu);
        }
        body = body.child(behaviour_wrap);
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
                    let layout_width = s
                        .session
                        .project()
                        .page(page_id)
                        .ok()
                        .and_then(|p| p.size(size_id))
                        .map(|sz| f64::from(sz.width))
                        .unwrap_or(1440.0);
                    let mut code = s.code_for_layout(page_id, size_id);
                    let before_css = code.css.clone();
                    let cascade_state = desegnos_core::InteractionState::from_str_name(state)
                        .map(desegnos_core::CascadeState::from_interaction);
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
                        if let Some(cstate) = cascade_state {
                            match value.as_deref() {
                                Some(val) => {
                                    let shared_verify = desegnos_core::SharedPageCode::new(code.clone());
                                    let underlying = desegnos_core::document_box_stroke_base(&shared_verify, *id);
                                    let verify_html = underlying.as_ref().map_or(code.html.as_str(), |u| u.html.as_str());
                                    let res = desegnos_core::StyleBinding::raw(prop, cstate).write_with_geometry(
                                        verify_html, &code.css, *id, layout_width, &val.to_owned(),
                                        s.cef_canvas.inspected_containers((page_id, size_id), *id, s.session.project().revision),
                                    );
                                    if res.verified {
                                        code.css = res.css;
                                    } else {
                                        s.error = Some(format!(
                                            "Could not override {prop} in {state}: a stronger rule wins."
                                        ));
                                        s.fields.inputs.clear();
                                        cx.notify();
                                        return;
                                    }
                                }
                                None => {
                                    code.css = desegnos_core::CascadeWriter::remove_scoped_property(
                                        &code.css,
                                        *id,
                                        cstate,
                                        prop,
                                    );
                                }
                            }
                        } else {
                            let important_value = value
                                .as_deref()
                                .map(super::property_behaviour::ensure_important);
                            let mut patch = BTreeMap::new();
                            patch.insert(prop.to_owned(), important_value);
                            code.css = desegnos_core::patch_managed_css(
                                &code.css,
                                &selector,
                                None,
                                &patch,
                            );
                        }
                        if state == "hover"
                            && matches!(prop, "transform" | "opacity")
                            && value.is_some()
                        {
                            let base_decls =
                                desegnos_core::read_managed_css(&code.css, &id.to_string(), None);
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
                            }
                        }
                    }
                    if code.css == before_css {
                        return;
                    }
                    s.web_preview_css = s.interaction_preview_css(
                        page_id, size_id, &code.html,
                        &code.css,
                        &target_ids,
                        state,
                        layout_width,
                    );
                    s.commit_inspector_layout_code(page_id, size_id, code, cx);
                },
            )
        };
        let remove_state_prop = {
            let targets = targets.to_vec();
            let target_ids = target_ids.clone();
            Rc::new(
                move |s: &mut AppView, prop: &str, cx: &mut Context<AppView>| {
                    let layout_width = s
                        .session
                        .project()
                        .page(page_id)
                        .ok()
                        .and_then(|p| p.size(size_id))
                        .map(|sz| f64::from(sz.width))
                        .unwrap_or(1440.0);
                    let mut code = s.code_for_layout(page_id, size_id);
                    let before_code = code.clone();
                    let cascade_state = desegnos_core::InteractionState::from_str_name(state)
                        .map(desegnos_core::CascadeState::from_interaction);
                    for hit in &targets {
                        let neutral = neutral_value_for_state_prop(prop, &hit.element.style);
                        if let Some(cstate) = cascade_state {
                            if let Err(error) = desegnos_core::CascadeWriter::remove_document_state_property(
                                &mut code, hit.element.id, layout_width, cstate, prop,
                                s.cef_canvas.inspected_containers(
                                    (page_id, size_id), hit.element.id, s.session.project().revision,
                                ),
                            ) {
                                s.error = Some(error.to_string());
                                s.fields.inputs.clear();
                                cx.notify();
                                return;
                            }
                        } else {
                            let mut caps = desegnos_core::element_html_control_capabilities(
                                &code.html,
                                hit.element.id,
                            );
                            if hit.element.kind == ElementKind::Button {
                                caps.native_disabled = true;
                            }
                            let selector =
                                format!("{}{}", hit.element.id, caps.selector_suffix(state));
                            let had_managed =
                                desegnos_core::read_managed_css(&code.css, &selector, None)
                                    .get(prop)
                                    .is_some_and(|v| !is_neutralized_css_value(v));
                            let mut remove_patch = BTreeMap::new();
                            remove_patch.insert(prop.to_owned(), None);
                            let after_remove = desegnos_core::patch_managed_css(
                                &code.css,
                                &selector,
                                None,
                                &remove_patch,
                            );
                            if had_managed {
                                code.css = after_remove;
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
                                neutral_patch.insert(prop.to_owned(), Some(val));
                                code.css = desegnos_core::patch_managed_css(
                                    &after_remove,
                                    &selector,
                                    None,
                                    &neutral_patch,
                                );
                            } else {
                                code.css = after_remove;
                            }
                        }
                    }
                    if code == before_code {
                        return;
                    }
                    s.web_preview_css = s.interaction_preview_css(
                        page_id, size_id, &code.html,
                        &code.css,
                        &target_ids,
                        state,
                        layout_width,
                    );
                    s.commit_inspector_layout_code(page_id, size_id, code, cx);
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
                    && colours.iter().any(|c| c.id == id)
                {
                    return targets.first().and_then(|hit|self.effective_pin_value(hit.page,hit.size,hit.element.id,id,cx));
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
                s.commit_inspector_layout_code(page_id, size_id, code, cx);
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
            let mut state_wrap = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .when(menu_open, |d| {
                    d.on_mouse_down_out(cx.listener(|s, _, window, cx| {
                        if s.close_modifier_menu(window) {
                            cx.notify();
                        }
                    }))
                })
                .child(
                    div().w_full().flex().child(
                        crate::ui::add_modifier_button(
                            format!("property-state-{state}-add-toggle"),
                            "Add state modifier",
                            cx,
                        )
                        .when(!busy, |btn| {
                            let toggle_key = toggle_key.clone();
                            btn.on_click(cx.listener(move |s, _, window, cx| {
                                if menu_open {
                                    s.close_modifier_menu(window);
                                } else {
                                    s.open_modifier_menu(&toggle_key, window);
                                }
                                cx.notify();
                            }))
                        }),
                    ),
                );
            if menu_open {
                let menu_focus = self.behaviour_menu_focus.clone();
                let item_count = add_changes.len();
                let active_idx = (self
                    .cache
                    .get("property:modifier-menu-index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize)
                    .min(item_count.saturating_sub(1));
                let apply_change = {
                    let patch = patch_state_prop.clone();
                    Rc::new(move |s: &mut AppView, change_id: &'static str, window: &mut Window, cx: &mut Context<AppView>| {
                        s.close_modifier_menu(window);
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
                    })
                };
                let key_changes: Vec<&'static str> =
                    add_changes.iter().map(|(id, _)| *id).collect();
                let mut menu = div()
                    .id(SharedString::from(format!("property-state-{state}-add-menu")))
                    .track_focus(&menu_focus)
                    .occlude()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(crate::theme::SPACE_1))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .when(!busy, |el| {
                        let apply_change = apply_change.clone();
                        el.on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "up" | "arrowup" => {
                                    let next = if active_idx == 0 { item_count.saturating_sub(1) } else { active_idx - 1 };
                                    s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "down" | "arrowdown" => {
                                    let next = (active_idx + 1) % item_count.max(1);
                                    s.cache.insert("property:modifier-menu-index".into(), json!(next));
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                                "enter" | "return" => {
                                    if let Some(&change_id) = key_changes.get(active_idx) {
                                        apply_change(s, change_id, window, cx);
                                    }
                                    cx.stop_propagation();
                                }
                                "escape" => {
                                    s.pop_top_overlay(window, cx);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }))
                    });
                for (idx, (change_id, label)) in add_changes.into_iter().enumerate() {
                    let apply_change = apply_change.clone();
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
                            .when(idx == active_idx, |s| s.bg(t.surface_muted))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_muted))
                            .child(label)
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, window, cx| {
                                    apply_change(s, change_id, window, cx);
                                }))
                            }),
                    );
                }
                state_wrap = state_wrap.child(menu);
            }
            group = group.child(state_wrap);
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
                            s.patch_style(&targets, cx, |style| style.layer_blur = 0.0);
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
                            s.patch_style(&targets, cx, |style| style.backdrop_blur = 0.0);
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
        let locked = self.properties_ownership_locked();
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
                    label: format!("{} ({})", page.name, page.path),
                    value: page.path.clone(),
                })
                .collect(),
            &selected,
            window,
            cx,
        );
        self.fields.select_commits.insert(
            key.to_owned(),
            Rc::new(move |s, path, _, cx| {
                choose(s, Some(path.to_owned()), cx);
            }),
        );
        if fresh {
            let owned_key = key.to_owned();
            cx.subscribe_in(&state, window, move |s, _, event, window, cx| {
                if s.properties_busy() {
                    cx.notify();
                    return;
                }
                if let gpui_component::select::SelectEvent::Confirm(Some(path)) = event
                    && let Some(handler) = s.fields.select_commits.get(&owned_key).cloned()
                {
                    handler(s, path, window, cx);
                    cx.notify();
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        let control = div()
            .w_full()
            .when(locked, |control| control.opacity(0.4).cursor_default())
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
                    .disabled(locked),
            );
        crate::ui::property_row(label, None, control, px(124.), cx)
    }

    fn linked_definition(&self, hit: &Hit) -> Option<desegnos_core::LinkedDefinition> {
        let project = self.session.project();
        let id = if self.is_document_hit(hit) {
            let index = desegnos_core::DocumentComponentIndex::for_layout(project, hit.page, hit.size).ok()?;
            index.instance(hit.element.id)?.definition
        } else { project.element(hit.element.id)?.1.link? };
        project.linked.get(&id).cloned()
    }

    fn linked_instance_overrides(&self, hit: &Hit) -> Option<desegnos_core::ComponentOverrides> {
        let project = self.session.project();
        if self.is_document_hit(hit) {
            let index = desegnos_core::DocumentComponentIndex::for_layout(project, hit.page, hit.size).ok()?;
            return Some(index.instance(hit.element.id)?.overrides.clone());
        }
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
                    .unwrap_or_else(|| kind_label(child));
                let slot_ov = overrides.children.get(&slot_id).cloned().unwrap_or_default();
                let is_visible = slot_ov.visible.unwrap_or(child.visible);
                let has_ov = !slot_ov.is_empty();
                let target_vis = hit.clone();
                let vis_btn = div()
                    .id(SharedString::from(format!("property-slot-vis-{slot_id}")))
                    .h(px(22.))
                    .min_w(px(50.))
                    .px(px(crate::theme::SPACE_2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_XS))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(if is_visible { t.text } else { t.muted })
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(!self.properties_ownership_locked())
                    .focus(move |s| s.border_color(t.accent))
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
        let locked = self.properties_ownership_locked();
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
        let key = "property-semantic-tag";
        let (state, fresh) = self.fields.labelled_choice(
            key,
            options,
            &selected,
            window,
            cx,
        );
        self.fields.select_commits.insert(
            key.to_owned(),
            Rc::new(move |s, tag, _, cx| {
                let next = (!tag.is_empty()).then(|| tag.to_owned());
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
            }),
        );
        if fresh {
            let owned_key = key.to_owned();
            cx.subscribe_in(&state, window, move |s, _, event, window, cx| {
                if s.properties_busy() {
                    cx.notify();
                    return;
                }
                if let gpui_component::select::SelectEvent::Confirm(Some(tag)) = event
                    && let Some(handler) = s.fields.select_commits.get(&owned_key).cloned()
                {
                    handler(s, tag, window, cx);
                    cx.notify();
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        let control = div()
            .w_full()
            .when(locked, |control| control.opacity(0.4).cursor_default())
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
                    .disabled(locked),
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
        _single: Option<&Hit>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if hits.is_empty() {
            return None;
        }
        let project = self.session.project();
        let links=self.selection_link_definitions(hits);
        let shared_link=links.first().copied().flatten().filter(|id|
            links.iter().all(|link|*link==Some(*id)));
        let can_unlink=links.iter().any(Option::is_some);
        let can_link=links.iter().all(Option::is_none);
        if !can_unlink&&!can_link{return None}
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
                    .child(format!("Linked: {name}")),
            );
            row = row.child(self.property_action(
                crate::ui::dock_action("property-unlink", "Unlink", cx),
                |s, cx| s.edit_selection("unlink", cx),
                cx,
            ));
            return Some(row);
        }
        if can_link {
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
        if let Some(image) = self.fields.images.get(&id) {
            return image.clone();
        }
        if self.fields.images_loading >= 2 {
            return None;
        }
        let uri = self.picture_uri(id)?;
        self.fields.images.insert(id, None);
        self.fields.images_loading += 1;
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
                s.fields.images_loading =
                    s.fields.images_loading.saturating_sub(1);
                s.fields.images.insert(id, image);
                cx.notify();
            });
        })
        .detach();
        None
    }
}

#[cfg(test)]
fn size_limit_fields(sizing: &ElementSizing) -> [(&'static str, &'static str, Option<f64>); 4] {
    [
        ("minWidth", "Min W", sizing.min_width),
        ("maxWidth", "Max W", sizing.max_width),
        ("minHeight", "Min H", sizing.min_height),
        ("maxHeight", "Max H", sizing.max_height),
    ]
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
        ElementPatch, ElementSizing, Project, Rect, Session, SizingMode, StackAlign, StackDirection, StackJustify,
        Viewport, empty_element,
    };
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[test]
    fn corner_radius_fields_keep_percentage_and_independent_axes() {
        let circle = super::css_corner_radius(Some("40%"), None).unwrap();
        assert_eq!(circle.x.value, 40.);
        assert_eq!(circle.y, circle.x);
        assert_eq!(super::radius_corner_value(&circle,None,20.,"%"),"20%");
        let ellipse = super::css_corner_radius(Some("40% 20%"),None).unwrap();
        assert_eq!(super::radius_corner_value(&ellipse,Some(0),12.,"%"),"12% 20%");
        assert_eq!(super::radius_corner_value(&ellipse,Some(1),8.,"%"),"40% 8%");
        let calculated = super::css_corner_radius(Some("calc(2 * 5px) 25%"),Some("10px 25%")).unwrap();
        assert_eq!(calculated.x.value,10.);
        assert_eq!(super::radius_corner_value(&calculated,Some(1),30.,"%"),"calc(2 * 5px) 30%");
        assert!(super::css_corner_radius(Some("calc(1px + 25%)"),None).is_none());
    }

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

        let shifted_parent = Rect { x: 320., y: 350., ..parent_live };
        let shifted_child = Rect { x: 344., y: 410., ..child_live };
        assert_eq!(
            relative_anchor_rect(shifted_child, Some((shifted_parent.x, shifted_parent.y)), child_model),
            measured
        );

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
                    size: desegnos_core::StoredPageSize {
                        id: Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: BoundaryKind::Page,
                        x: 0.,
                        y: 1000.,
                        elements: Default::default(),
                        code: None,
                    }.into(),
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let second = session.project().pages[1].id;
        assert!(session.project().page(first).unwrap().base_size().document_source().is_none());
        assert!(session.project().page(second).unwrap().base_size().document_source().is_some());
        let read_text = |project: &Project, page: Uuid| {
            let page = project.page(page).unwrap();
            let mut layers = desegnos_core::editor_layout_elements(project, page, page.base_size_id());
            assert_eq!(layers.len(), 1);
            let layer = layers.remove(0);
            (layer.id, layer.text)
        };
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
            assert_eq!(read_text(session.project(), *page), (*id, format!("Edited {page}\nWörld")));
        }
        session.undo().unwrap();
        for (page, (id, text)) in &original {
            assert_eq!(read_text(session.project(), *page), (*id, text.clone()));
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

        let sb = cached_resolve_element_style(scope(2, &html, &css), page_id, size_id, &html, &css, id_b, &base_b);
        assert_eq!(sb, desegnos_core::resolve_element_style_from_code(&html, &css, id_b, &base_b));
        assert_eq!(
            cached_resolve_element_style(scope(2, &html, &css), page_id, size_id, &html, &css, id_b, &base_b),
            sb
        );
        assert_eq!(misses(), (2, 1, 1, 1));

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
        staging.pages[0].sizes[0].legacy_elements_mut().push(element);
        staging.pages[0].sizes[0].replace_file_code(Some((PageCode {
            html: format!("<div class=\"card\" data-d=\"{el_id}\">Staging</div>"),
            css: ".card { opacity: 0.75; }".into(),
            js: String::new(),
        }).into()));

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
        let css = &updated.pages[0].sizes[0].code().unwrap().css;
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
        let mut master = project.pages[0].sizes[0].elements()[0].clone();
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![inst_1, inst_2].into());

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
            build_state_preview_css(&html, authored_css, &[id], "active", 1440.0).expect("authored preview");
        assert!(preview_authored.contains("transform: scale(1) !important;"));
        assert!(preview_authored.contains("opacity: 0.85 !important;"));

        let mut patch = BTreeMap::new();
        patch.insert("transform".into(), Some(ensure_important("scale(2)")));
        let updated_css =
            desegnos_core::patch_managed_css(authored_css, &format!("{id}:active"), None, &patch);
        let preview_updated =
            build_state_preview_css(&html, &updated_css, &[id], "active", 1440.0).expect("updated preview");
        assert!(preview_updated.contains("transform: scale(2) !important;"));
        assert!(preview_updated.contains("opacity: 0.85 !important;"));
        assert!(build_state_preview_css(&html, &updated_css, &[id], "default", 1440.0).is_none());

        let native_id = Uuid::new_v4();
        let mut native_patch = BTreeMap::new();
        native_patch.insert("opacity".into(), Some(ensure_important("0.50")));
        native_patch.insert("transform".into(), Some(ensure_important("scale(2)")));
        let native_css =
            desegnos_core::patch_managed_css("", &format!("{native_id}:active"), None, &native_patch);
        let native_preview =
            build_state_preview_css("", &native_css, &[native_id], "active", 1440.0).expect("native preview");
        assert!(native_preview.contains("opacity: 0.5 !important;"));
        assert!(native_preview.contains("transform: scale(2) !important;"));
    }

    #[test]
    fn removing_state_override_restores_native_and_preserves_shared_authored_css() {
        use super::{is_neutralized_css_value, remove_state_override_css, state_override_summary};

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

        assert_eq!(
            super::replace_transition_duration_in_raw("opacity 1.43s steps(2,end)", 0.73),
            "opacity 0.73s steps(2,end)"
        );
        assert_eq!(
            super::replace_transition_duration_in_raw("opacity 1.43s steps(2, end) 0.1s", 0.73),
            "opacity 0.73s steps(2, end) 0.1s"
        );
        assert_eq!(
            super::replace_transition_duration_in_raw(
                "opacity 1.43s cubic-bezier(0.2, 0.8, 0.2, 1), transform 0.5s ease-out",
                0.73
            ),
            "opacity 0.73s cubic-bezier(0.2, 0.8, 0.2, 1), transform 0.73s ease-out"
        );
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
            Some("opacity 1.43s steps(2, end) 0.12s, transform 0.37s cubic-bezier(0.2, 0.1, 0.4, 1) 50ms")
        );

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
            Some("opacity 1.43s steps(2, end) 0.12s, transform 0.37s cubic-bezier(0.2, 0.1, 0.4, 1) 50ms")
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
            Some("opacity 1.43s steps(2, end) 0.12s")
        );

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
            Some("opacity 0.73s steps(2, end) 0.12s")
        );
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
            Some("opacity 1.43s steps(2, end) 0.12s")
        );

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
            Some("opacity 1.43s steps(2, end) 0.12s")
        );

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
            Some("opacity 0.73s steps(2, end) 0.12s")
        );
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
            Some("opacity 1.43s steps(2, end) 0.12s")
        );
    }
}
