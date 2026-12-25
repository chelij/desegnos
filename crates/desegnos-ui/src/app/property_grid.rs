//! Contextual CSS Grid controls. Source is the sole editable truth; browser
//! measurement determines whether a DOM box is actually a grid or grid item.
use super::*;
use super::property_fields::{FieldRule, LabeledText, NumberFieldPrefix};
use desegnos_core::{CascadeLens, CascadeState, CascadeWriter, PageCode, SharedPageCode};

const STATE: CascadeState = CascadeState::Default;
const TRACK_FIELDS: [(&str, &str, &str); 4] = [
    ("grid-template-columns", "Columns", "columns"),
    ("grid-template-rows", "Rows", "rows"),
    ("column-gap", "Column gap", "column-gap"),
    ("row-gap", "Row gap", "row-gap"),
];
const AXES: [(&str, &str, &str); 2] = [
    ("grid-column", "grid-column-start", "grid-column-end"),
    ("grid-row", "grid-row-start", "grid-row-end"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct GridLine {
    value: String,
    computed: String,
    span: Option<u32>,
}

fn span_count(value: &str) -> Option<u32> {
    let parts: Vec<_> = value.split_whitespace().collect();
    if !parts.iter().any(|word| word.eq_ignore_ascii_case("span")) { return None; }
    Some(parts.iter().find_map(|word| word.parse::<u32>().ok().filter(|n| *n > 0)).unwrap_or(1))
}

impl GridLine {
    fn new(raw: String, computed: &str) -> Self {
        Self { value: raw, computed: computed.to_owned(), span: span_count(computed) }
    }
    fn with_span(&self, count: u32) -> Self {
        // Keep named lines when the existing value is a literal span. A
        // var() resolving to a span is intentionally replaced by this edit.
        let mut parts: Vec<String> = self.value.split_whitespace().map(str::to_owned).collect();
        let value = if parts.iter().any(|part| part.eq_ignore_ascii_case("span")) {
            if let Some(index) = parts.iter().position(|part| part.parse::<u32>().is_ok()) {
                parts[index] = count.to_string();
            } else { parts.push(count.to_string()); }
            parts.join(" ")
        } else { format!("span {count}") };
        Self { computed: value.clone(), value, span: Some(count) }
    }
    fn without_span(&self) -> Self {
        if self.span.is_some() { Self::new("auto".into(), "auto") }
        else { self.clone() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GridAxis { start: GridLine, end: GridLine }
impl GridAxis {
    fn span(&self) -> Option<u32> { self.start.span.or(self.end.span) }
    fn with_span(&self, count: u32) -> Self {
        let mut next = self.clone();
        if next.end.span.is_some() || (next.start.span.is_none() && next.start.computed != "auto") {
            next.end = next.end.with_span(count);
        } else { next.start = next.start.with_span(count); }
        next
    }
    fn initial_span(&self) -> Option<Self> {
        if self.span().is_some() || self.start.computed == "auto" || self.end.computed == "auto" {
            return Some(self.with_span(1));
        }
        // Explicit numeric range is already spanning tracks. Enabling a
        // modifier must preserve that size, including reversed line order.
        let start = self.start.computed.parse::<i32>().ok()?;
        let end = self.end.computed.parse::<i32>().ok()?;
        if start == 0 || end == 0 || start.signum() != end.signum() { return None; }
        let count = start.abs_diff(end).max(1);
        if count > 256 { return None; }
        let ordered = if start <= end { self.clone() }
            else { Self { start: self.end.clone(), end: self.start.clone() } };
        Some(ordered.with_span(count))
    }
    fn without_span(&self) -> Self {
        Self { start: self.start.without_span(), end: self.end.without_span() }
    }
    fn shorthand(&self) -> String {
        if self.end.value == "auto" && (self.start.span.is_some() || self.start.value == "auto") {
            self.start.value.clone()
        } else { format!("{} / {}", self.start.value, self.end.value) }
    }
}

#[derive(Clone)]
pub(super) struct GridControls {
    tracks: Option<[String; 4]>,
    axes: Option<[GridAxis; 2]>,
}
impl GridControls {
    pub(super) fn has_fields(&self) -> bool {
        self.tracks.is_some() || self.axes.as_ref().is_some_and(|axes| axes.iter().any(|axis| axis.span().is_some()))
    }
    pub(super) fn can_add_span(&self) -> bool {
        self.axes.as_ref().is_some_and(|axes| axes.iter().all(|axis| axis.span().is_none()))
    }
}

// CSS track/gap literals are non-negative. LightningCSS accepts some
// negative lengths as an unbounded length, even when the particular property
// disallows them. Arithmetic/variable functions retain their CSS range semantics.
fn negative_literal(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut stack = Vec::new();
    let mut start = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'(' {
            let name = raw[start..i].trim().to_ascii_lowercase();
            let arithmetic = matches!(name.as_str(), "calc" | "min" | "max" | "clamp" | "var" | "env")
                || stack.last().copied().unwrap_or(false);
            stack.push(arithmetic);
            start = i + 1;
        } else if b == b')' {
            stack.pop(); start=i+1;
        } else if b.is_ascii_whitespace() || b == b',' {
            start=i+1;
        } else if b == b'-' && i == start && !stack.last().copied().unwrap_or(false)
            && bytes.get(i+1).is_some_and(|next| next.is_ascii_digit() || *next == b'.') {
            return true;
        }
    }
    false
}

/// A whole numeric column/row count is shorthand for equal fr tracks.
/// All CSS track expressions remain available without rebuilding the source.
fn track_value(property: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if negative_literal(raw) { return None; }
    let value = if let Ok(count) = raw.parse::<u32>() {
        if property.starts_with("grid-template-") {
            if !(1..=256).contains(&count) { return None; }
            format!("repeat({count}, 1fr)")
        } else { format!("{count}px") }
    } else if !property.starts_with("grid-template-") && raw.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.) {
        format!("{raw}px")
    } else { raw.to_owned() };
    desegnos_core::valid_css_property_value(property, &value).then_some(value)
}

fn grid_display(value: &str) -> bool {
    matches!(value.trim(), "grid" | "inline-grid" | "block grid" | "inline grid")
}

fn current_line(lens: &CascadeLens<'_>, id: Uuid, shorthand: &str, prop: &str, computed: &str) -> GridLine {
    let raw = lens.get(id, STATE, prop).map(|d| {
        // An entire shorthand variable may resolve to two grid lines. A
        // variable authored directly for one line is safe to retain.
        if d.var_token().is_some() && lens.get(id, STATE, shorthand).is_some_and(|sh| sh.raw_value == d.raw_value) {
            d.resolved_value
        } else { d.raw_value }
    });
    let value = raw.filter(|raw| desegnos_core::valid_css_property_value(prop, raw))
        .unwrap_or_else(|| computed.to_owned());
    GridLine::new(value, computed)
}

impl AppView {
    pub(super) fn grid_controls(&self, hit: &Hit) -> Option<GridControls> {
        if !self.is_document_hit(hit) || self.width_preview.is_some() { return None; }
        let project = self.session.project();
        let layout = project.page(hit.page).ok()?.size(hit.size)?;
        let code = layout.document_source()?;
        let map = self.cef_canvas.inspected_document((hit.page, hit.size), hit.element.id, project.revision)
            .and_then(|_| self.cef_canvas.inspected_style((hit.page, hit.size), hit.element.id));
        let measured = |key: &str| map.and_then(|map| map.get(&format!("--desegnos-inspected-layout-{key}"))).map(String::as_str);
        let lens = CascadeLens::from_shared(code, f64::from(layout.width));
        let lens = if let Some(geometry) = self.cef_canvas.inspected_containers(
            (hit.page, hit.size), hit.element.id, project.revision) {
            lens.with_container_geometry(geometry)
        } else { lens };
        // Keep the ordinary tagged Grid controls steady while CEF repaints
        // after a source edit. A live measured display always wins; an
        // untagged wrapper only qualifies once the actual DOM confirms it.
        let read = |id, prop| lens.get(id, STATE, prop).map(|d| d.resolved_value);
        let static_display = || read(hit.element.id, "display").unwrap_or("block".into());
        let display = measured("display").map(str::to_owned).unwrap_or_else(static_display);
        let parent_display = measured("parent-display").map(str::to_owned).or_else(||
            code.layer_index().ok()?.get(hit.element.id)?.dom_parent.and_then(|parent| read(parent, "display")));
        let position = measured("position").map(str::to_owned).or_else(|| read(hit.element.id, "position"));
        let is_grid = grid_display(&display);
        let is_item = parent_display.as_deref().is_some_and(grid_display)
            && !matches!(display.as_str(), "none" | "contents")
            && !matches!(position.as_deref(), Some("absolute" | "fixed"));
        if !is_grid && !is_item { return None; }
        let tracks = is_grid.then(|| std::array::from_fn(|i| {
            let (prop, _, key) = TRACK_FIELDS[i];
            lens.get(hit.element.id, STATE, prop).map(|d| {
                if i < 2 && d.var_token().is_some()
                    && ["grid-template","grid"].iter().any(|sh| lens.get(hit.element.id, STATE, sh).is_some_and(|v| v.raw_value == d.raw_value))
                { d.resolved_value } else { d.raw_value }
            }).unwrap_or_else(|| measured(key).unwrap_or(if i < 2 { "none" } else { "normal" }).to_owned())
        }));
        let axes = is_item.then(|| std::array::from_fn(|i| {
            let (shorthand, start_prop, end_prop) = AXES[i];
            let key = if i == 0 { "column" } else { "row" };
            let start = measured(&format!("{key}-start")).map(str::to_owned).or_else(|| read(hit.element.id, start_prop)).unwrap_or("auto".into());
            let end = measured(&format!("{key}-end")).map(str::to_owned).or_else(|| read(hit.element.id, end_prop)).unwrap_or("auto".into());
            GridAxis {
                start: current_line(&lens, hit.element.id, shorthand, start_prop, &start),
                end: current_line(&lens, hit.element.id, shorthand, end_prop, &end),
            }
        }));
        Some(GridControls { tracks, axes })
    }

    pub(super) fn grid_fields(&mut self, hit: &Hit, controls: &GridControls, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        if let Some(tracks) = &controls.tracks {
            for (i, (prop, label, _)) in TRACK_FIELDS.into_iter().enumerate() {
                let target = hit.clone();
                let key = format!("property-{prop}");
                let constraint = if i < 2 {
                    "Enter a count or a valid CSS track list."
                } else { "Enter a valid non-negative CSS gap." };
                body = body.child(self.field_labeled_text_with_rule(
                    LabeledText { key: &key, label, value: Some(&tracks[i]),
                        placeholder: if i < 2 { "1fr auto" } else { "0px" } },
                    move |s, raw, cx| {
                        let Some(value) = track_value(prop, raw) else { return; };
                        s.patch_authored_css_property_per_target(std::slice::from_ref(&target), prop, |_, _| value.clone(), cx);
                    },
                    Some(FieldRule::new(move |raw| track_value(prop, raw).is_some(), constraint)),
                    window, cx,
                ));
            }
        }
        if let Some(axes) = &controls.axes
            && axes.iter().any(|axis| axis.span().is_some())
        {
            let t = crate::theme::tokens(cx);
            let target = hit.clone();
            let busy = self.properties_busy();
            body = body.child(div().flex().items_center().justify_between()
                .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child("Grid span")
                .child(div().id("property-grid-span-remove")
                    .tooltip(crate::ui::tip("Remove Grid span"))
                    .w(px(20.)).h(px(20.)).flex().items_center().justify_center()
                    .rounded(px(crate::theme::RADIUS_SM)).cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted)).child(icon("close", 10., t.muted))
                    .when(!busy, |el| el.on_click(cx.listener(move |s, _, _, cx| {
                        s.edit_grid_span(&target, None, cx);
                    })))));
            for (i, label) in ["Column span", "Row span"].into_iter().enumerate() {
                let target = hit.clone();
                body = body.child(self.field_number(
                    if i == 0 { "property-grid-column-span" } else { "property-grid-row-span" },
                    NumberFieldPrefix::Label(label, None), None,
                    Some(f64::from(axes[i].span().unwrap_or(1))), "",
                    move |s, raw, cx| {
                        let Ok(count) = raw.trim().parse::<u32>() else { return; };
                        if (1..=256).contains(&count) { s.edit_grid_span(&target, Some((i, count)), cx); }
                    },
                    FieldRule::whole(1., 256.), window, cx,
                ));
            }
        }
        body
    }

    pub(super) fn add_grid_span(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        let Some(controls) = self.grid_controls(hit) else { return; };
        if !controls.can_add_span() { return; }
        let Some(axes) = controls.axes else { return; };
        let (Some(column), Some(row)) = (axes[0].initial_span(), axes[1].initial_span()) else {
            self.error = Some("This Grid item uses named or mixed grid lines. Set a simple line range in Code before adding numeric spans.".into());
            cx.notify(); return;
        };
        self.commit_grid_axes(hit, vec![(0, column), (1, row)], false, Some(axes), cx);
    }

    fn edit_grid_span(&mut self, hit: &Hit, edit: Option<(usize, u32)>, cx: &mut Context<Self>) {
        let Some(axes) = self.grid_controls(hit).and_then(|controls| controls.axes) else { return; };
        let changes = if let Some((i, count)) = edit {
            vec![(i, axes[i].with_span(count))]
        } else {
            axes.iter().enumerate().filter(|(_, axis)| axis.span().is_some())
                .map(|(i, axis)| (i, axis.without_span())).collect()
        };
        self.commit_grid_axes(hit, changes, edit.is_none(), None, cx);
    }

    fn commit_grid_axes(&mut self, hit: &Hit, changes: Vec<(usize, GridAxis)>, removing: bool,
        origins: Option<[GridAxis; 2]>, cx: &mut Context<Self>) {
        let project = self.session.project();
        let Some(layout) = project.page(hit.page).ok().and_then(|p| p.size(hit.size)) else { return; };
        let width = f64::from(layout.width);
        let geometry = self.cef_canvas.inspected_containers((hit.page, hit.size), hit.element.id, project.revision);
        let mut code = self.code_for_layout(hit.page, hit.size);
        let original = code.css.clone();
        for (i, axis) in changes {
            // A pre-existing local numeric range can be replaced by the
            // modifier's shorthand. Keep its original effective lines in a
            // CSS receipt only when a local grid declaration was owned.
            // Shared authored ranges remain in place underneath the override.
            let id = hit.element.id;
            let owned = CascadeWriter::scoped_state_properties(&code.css,id,STATE);
            let has_local = [AXES[i].0, AXES[i].1, AXES[i].2].iter().any(|prop| owned.contains(*prop));
            let receipt = removing.then(|| read_span_origin(&code.css,id,i)).flatten();
            let desired = receipt.as_ref().unwrap_or(&axis);
            if !write_grid_axis_inner(&mut code, id, width, geometry, i, desired, removing, receipt.is_some()) {
                self.error = Some("Could not change Grid span: a stronger CSS rule wins.".into());
                cx.notify(); return;
            }
            if removing {
                remove_span_origin(&mut code.css,id,i);
            } else if has_local && let Some(original) = &origins {
                append_span_origin(&mut code.css,id,i,&original[i]);
            }
        }
        if code.css != original {
            self.commit_layout_modifier(hit.page,hit.size,code,cx);
        }
    }
}

fn span_origin_prefix(id: Uuid, axis: usize) -> String {
    format!("/* desegnos-grid-span-origin:{id}:{axis} ")
}
fn append_span_origin(css: &mut String, id: Uuid, axis: usize, original: &GridAxis) {
    remove_span_origin(css, id, axis);
    let raw = serde_json::to_string(&[&original.start.value, &original.end.value]).unwrap_or_default()
        .replace("*/", "*\\/");
    css.push('\n');
    css.push_str(&span_origin_prefix(id,axis));
    css.push_str(&raw);
    css.push_str(" */\n");
}
fn read_span_origin(css: &str, id: Uuid, axis: usize) -> Option<GridAxis> {
    let prefix = span_origin_prefix(id,axis);
    let raw = css.split_once(&prefix)?.1.split_once(" */")?.0;
    let [start,end]: [String;2] = serde_json::from_str(raw).ok()?;
    // A hand-edited comment must never become active malformed CSS.
    if !desegnos_core::valid_css_property_value(AXES[axis].1, &start)
        || !desegnos_core::valid_css_property_value(AXES[axis].2, &end) { return None; }
    Some(GridAxis { start: GridLine::new(start.clone(), &start), end: GridLine::new(end.clone(), &end) })
}
fn remove_span_origin(css: &mut String, id: Uuid, axis: usize) {
    let prefix = span_origin_prefix(id,axis);
    if let Some(start) = css.find(&prefix)
        && let Some(end) = css[start+prefix.len()..].find(" */")
    {
        let end = start + prefix.len() + end + 3;
        let begin = if start > 0 && css.as_bytes()[start-1] == b'\n' { start-1 } else { start };
        let end = if css.as_bytes().get(end) == Some(&b'\n') { end+1 } else { end };
        css.replace_range(begin..end, "");
    }
}

#[cfg(test)]
fn write_grid_axis(code: &mut PageCode, id: Uuid, width: f64, geometry: Option<&desegnos_core::BrowserLayerContainers>,
    i: usize, axis: &GridAxis, removing: bool) -> bool {
    write_grid_axis_inner(code,id,width,geometry,i,axis,removing,false)
}

fn write_grid_axis_inner(code: &mut PageCode, id: Uuid, width: f64, geometry: Option<&desegnos_core::BrowserLayerContainers>,
    i: usize, axis: &GridAxis, removing: bool, restore_receipt: bool) -> bool {
    let (shorthand, start, end) = AXES[i];
    let mut css = code.css.clone();
    // An owned explicit longhand must not mask the new shorthand. Restore
    // the intended opposing grid line in the shorthand, leaving shared rules alone.
    for key in [start, end, shorthand] {
        css = CascadeWriter::remove_scoped_property(&css, id, STATE, key);
    }
    let check = |css: &str, prop: &str, expected: &str| {
        let shared = SharedPageCode::new(PageCode { html: code.html.clone(), css: css.to_owned(), js: code.js.clone() });
        let lens = CascadeLens::from_shared(&shared, width);
        let lens = if let Some(g) = geometry { lens.with_container_geometry(g) } else { lens };
        lens.get(id, STATE, prop).map_or(expected == "auto", |d| {
            d.raw_value.trim() == expected.trim() || d.resolved_value.trim() == expected.trim()
        })
    };
    if removing {
        // Reveal any underlying authored numeric/named range. Suppress only
        // actual underlying spans, or restore an explicit opposing line that
        // was local to the removed modifier. A receipt restores a replaced
        // local range rather than falling back to auto.
        let read = |css: &str, prop: &str| {
            let shared = SharedPageCode::new(PageCode { html: code.html.clone(), css: css.to_owned(), js: code.js.clone() });
            let lens = CascadeLens::from_shared(&shared,width);
            let lens = if let Some(g) = geometry { lens.with_container_geometry(g) } else { lens };
            lens.get(id,STATE,prop).map(|d| d.resolved_value).unwrap_or("auto".into())
        };
        for (prop, line) in [(start, &axis.start), (end, &axis.end)] {
            let underlying_span = span_count(&read(&css,prop)).is_some();
            let restore_line = (restore_receipt || line.value != "auto") && !check(&css,prop,&line.value);
            if underlying_span || restore_line {
                let result = CascadeWriter::write_scoped_property_with_geometry(
                    &code.html,&css,id,width,STATE,prop,&line.value,geometry);
                if !result.verified { return false; }
                css = result.css;
            }
        }
        if span_count(&read(&css,start)).is_some() || span_count(&read(&css,end)).is_some() { return false; }
        if restore_receipt && (!check(&css,start,&axis.start.value) || !check(&css,end,&axis.end.value)) { return false; }
        code.css = css;
        return true;
    }
    let result = CascadeWriter::write_scoped_property_with_geometry(&code.html, &css, id, width, STATE,
        shorthand, &axis.shorthand(), geometry);
    if !result.verified { return false; }
    css = result.css;
    for (prop, value) in [(start, &axis.start.value), (end, &axis.end.value)] {
        if !check(&css, prop, value) {
            let result = CascadeWriter::write_scoped_property_with_geometry(&code.html, &css, id, width, STATE, prop, value, geometry);
            if !result.verified { return false; }
            css = result.css;
        }
    }
    if !check(&css, start, &axis.start.value) || !check(&css, end, &axis.end.value) { return false; }
    code.css = css;
    true
}

#[cfg(test)]
mod tests {
    use super::{track_value, write_grid_axis, GridAxis, GridLine};
    use desegnos_core::PageCode;
    use uuid::Uuid;

    #[test]
    fn grid_inputs_accept_real_tracks_and_split_gaps_without_invalid_writes() {
        assert_eq!(track_value("grid-template-columns", "3").as_deref(), Some("repeat(3, 1fr)"));
        assert!(track_value("grid-template-columns", "minmax(120px, 2fr) 1fr auto").is_some());
        assert!(track_value("grid-template-rows", "120px minmax(140px, auto) 100px").is_some());
        assert_eq!(track_value("row-gap", "16").as_deref(), Some("16px"));
        assert_eq!(track_value("column-gap", "0").as_deref(), Some("0px"));
        assert!(track_value("grid-template-columns", "0").is_none());
        assert!(track_value("grid-template-columns", "1fr; color:red").is_none());
        assert!(track_value("grid-template-columns", "var(--track); color:red").is_none());
        assert!(track_value("row-gap", "-4px").is_none());
        assert!(track_value("grid-template-columns", "minmax(-4px, 1fr) auto").is_none());
        assert!(track_value("column-gap", "calc(20px - 2px)").is_some());
    }

    #[test]
    fn grid_axis_add_change_and_remove_preserve_explicit_position() {
        let axis = GridAxis { start: GridLine::new("2".into(), "2"), end: GridLine::new("auto".into(), "auto") };
        assert_eq!(axis.with_span(2).shorthand(), "2 / span 2");
        assert_eq!(axis.with_span(2).without_span(), axis);
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(r#"<main><div class="card" data-d="{id}"></div><div class="card" data-d="{sibling}"></div></main>"#),
            css: ".card{grid-column:2 / auto}".into(), js: String::new(),
        };
        let original = code.css.clone();
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&axis.with_span(2),false));
        assert!(code.css.contains("span 2"));
        assert!(code.css.contains(&original));
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&axis,true));
        assert_eq!(code.css.trim(),original);
    }
    #[test]
    fn grid_span_isolated_against_stronger_longhand_and_refuses_inline_important() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let axis = GridAxis { start: GridLine::new("auto".into(), "auto"), end: GridLine::new("auto".into(), "auto") };
        let original_css = "main#hero .card{grid-column-start:auto!important;grid-column-end:span 3!important}";
        let html = format!(r#"<main id="hero"><div class="card" data-d="{id}"></div><div class="card" data-d="{sibling}"></div></main>"#);
        let mut code = PageCode { html: html.clone(), css: original_css.into(), js: String::new() };
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&axis.with_span(2),false));
        let lens = desegnos_core::CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,desegnos_core::CascadeState::Default,"grid-column-start").unwrap().resolved_value,"span 2");
        assert_eq!(lens.get(id,desegnos_core::CascadeState::Default,"grid-column-end").unwrap().resolved_value,"auto");
        assert_eq!(lens.get(sibling,desegnos_core::CascadeState::Default,"grid-column-end").unwrap().resolved_value,"span 3");
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&axis,true));
        let lens = desegnos_core::CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,desegnos_core::CascadeState::Default,"grid-column-end").unwrap().resolved_value,"auto");
        assert_eq!(lens.get(sibling,desegnos_core::CascadeState::Default,"grid-column-end").unwrap().resolved_value,"span 3");
        assert!(code.css.contains(original_css));
        let mut blocked = PageCode { html: html.replace(&format!(r#"data-d="{id}""#),&format!(r#"data-d="{id}" style="grid-column-start:auto!important""#)), css: original_css.into(),js:String::new() };
        let before = blocked.css.clone();
        assert!(!write_grid_axis(&mut blocked,id,1440.,None,0,&axis.with_span(2),false));
        assert_eq!(blocked.css,before);
    }

    #[test]
    fn add_and_remove_preserve_explicit_grid_line_ranges_and_reverse_order() {
        let id=Uuid::new_v4();
        let original=GridAxis { start:GridLine::new("1".into(),"1"),end:GridLine::new("3".into(),"3") };
        assert_eq!(original.initial_span().unwrap().shorthand(),"1 / span 2");
        let reverse=GridAxis { start:GridLine::new("3".into(),"3"),end:GridLine::new("1".into(),"1") };
        assert_eq!(reverse.initial_span().unwrap().shorthand(),"1 / span 2");
        let mut code=PageCode { html:format!(r#"<div class="hero" data-d="{id}"></div>"#),css:".hero{grid-column:1 / 3; grid-row:3 / 5}".into(),js:String::new() };
        let before=code.css.clone();
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&original.initial_span().unwrap(),false));
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&original.initial_span().unwrap().without_span(),true));
        assert_eq!(code.css.trim(),before);
        // Local range replaced by the modifier must still be available
        // after removing the scoped override.
        code.css=format!(r#"[data-d="{id}"]{{grid-column:1 / 3; color:red}}"#);
        assert!(write_grid_axis(&mut code,id,1440.,None,0,&original.initial_span().unwrap(),false));
        super::append_span_origin(&mut code.css,id,0,&original);
        let receipt=super::read_span_origin(&code.css,id,0).unwrap();
        assert_eq!(receipt,original);
        assert!(super::write_grid_axis_inner(&mut code,id,1440.,None,0,&receipt,true,true));
        super::remove_span_origin(&mut code.css,id,0);
        let lens=desegnos_core::CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,desegnos_core::CascadeState::Default,"grid-column-start").unwrap().resolved_value,"1");
        assert_eq!(lens.get(id,desegnos_core::CascadeState::Default,"grid-column-end").unwrap().resolved_value,"3");
        assert!(code.css.contains("color:red")||code.css.contains("color: red"));
        assert!(!code.css.contains("desegnos-grid-span-origin"));
    }

}
