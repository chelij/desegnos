use crate::element_style::generic_fallback;
use crate::export::{
    BEHAVIOURS_FILE, ExportPagePlan, ExportPlan,
};
use crate::{elements::Element, model::Project};
use crate::{
    elements::ElementKind, elements::ElementLayout, elements::StackAlign, elements::StackDirection,
    elements::StackJustify, elements::TextAlign, text_layout::resolve_font,
    text_layout::standalone_face,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) fn behaviour_structure(elements: &[Element]) -> serde_json::Value {
    serde_json::Value::Array(
            elements
                .iter()
                .map(|e| {
                    let mut hook = serde_json::json!({
                        "id": e.id, "kind": e.kind.label(),
                        "inputType": match &e.kind { crate::elements::ElementKind::Input { input_type } => Some(crate::element_style::input_type_name(input_type)), _ => None },
                        "optionCount": match &e.kind { crate::elements::ElementKind::Select { options } => Some(options.len()), _ => None },
                        "children": behaviour_structure(&e.children),
                    });
                                    if matches!(e.kind, crate::elements::ElementKind::Checkbox | crate::elements::ElementKind::Radio) {
                        hook["controlHook"] = serde_json::json!("label");
                    }
                    hook
                })
                .collect(),
        )
}

pub(crate) fn initially_hidden_ids(elements: &[crate::elements::Element]) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for element in elements {
        if !element.visible {
            ids.push(element.id);
        }
        ids.extend(initially_hidden_ids(&element.children));
    }
    ids
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn css_string(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\a ")
            .replace('\r', "\\d ")
    )
}

fn font_family(value: &str) -> String {
    value
        .split(',')
        .map(|family| {
            let family = family.trim().trim_matches(['\'', '"']);
            if crate::element_style::generic_keyword(family).is_some() {
                family.to_owned()
            } else {
                css_string(family)
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn fallback_family_list(family: &str) -> String {
    let list = font_family(family);
    if ends_with_generic(&list) {
        list
    } else {
        format!("{list},{}", generic_fallback(family))
    }
}

fn ends_with_generic(list: &str) -> bool {
    list.split(',').next_back().is_some_and(|last| {
        let last = last.trim().trim_matches(['\'', '"']).to_ascii_lowercase();
        crate::element_style::generic_keyword(&last) == Some(last.as_str())
    })
}

fn embedded_family(id: &str) -> String {
    if id == crate::text_layout::BUNDLED_FONT_ID {
        "Desegnos Archivo".into()
    } else {
        let short: String = id.chars().take(16).collect();
        format!("Desegnos Face {short}")
    }
}

struct EmbeddedFace {
    family: String,
    asset: String,
    bytes: Vec<u8>,
    styles: BTreeSet<(u16, bool)>,
}

#[derive(Default)]
struct Fonts {
    families: BTreeMap<(String, u16, bool), String>,
    faces: BTreeMap<String, EmbeddedFace>,
}

impl Fonts {
    fn family(&mut self, family: &str, weight: u16, italic: bool) -> String {
        let key = (family.to_owned(), weight, italic);
        if let Some(value) = self.families.get(&key) {
            return value.clone();
        }
        let resolved = resolve_font(family, weight, italic);
        let value = if resolved.bundled || resolved.fell_back {
            let face = self
                .faces
                .entry(resolved.id.clone())
                .or_insert_with(|| EmbeddedFace {
                    family: embedded_family(&resolved.id),
                    asset: format!("assets/fonts/{}.ttf", resolved.id),
                    bytes: standalone_face(&resolved.bytes, resolved.index)
                        .unwrap_or_else(|| resolved.bytes.as_ref().clone()),
                    styles: BTreeSet::new(),
                });
            face.styles.insert((weight, italic));
            format!("{},{}", css_string(&face.family), generic_fallback(family))
        } else {
            fallback_family_list(family)
        };
        self.families.insert(key, value.clone());
        value
    }

    fn css(&self) -> String {
        let mut css = String::new();
        for face in self.faces.values() {
            for (weight, italic) in &face.styles {
                css.push_str(&format!(
                    "@font-face{{font-family:{};src:url({});font-weight:{weight};font-style:{};font-display:swap;}}\n",
                    css_string(&face.family),
                    css_string(&face.asset),
                    if *italic { "italic" } else { "normal" }
                ));
            }
        }
        css
    }
}

fn length(value: f64) -> String {
    format!("calc({value} * var(--desegnos-unit))")
}

fn padding_css(element: &Element) -> (String, bool) {
    let padding = crate::element_style::padding(element);
    (
        format!(
            "{} {} {} {}",
            length(padding.top),
            length(padding.right),
            length(padding.bottom),
            length(padding.left)
        ),
        [padding.top, padding.right, padding.bottom, padding.left]
            .iter()
            .all(|side| *side == 0.0),
    )
}

fn set_padding(css: &mut Declarations, element: &Element) {
    let (padding, clear) = padding_css(element);
    if clear {
        css.reset("padding", padding);
    } else {
        css.set("padding", padding);
    }
}

fn set_gap(css: &mut Declarations, gap: f64) {
    if gap == 0.0 {
        css.reset("gap", length(0.0));
    } else {
        css.set("gap", length(gap));
    }
}

fn class(id: Uuid) -> String {
    format!("d-{}", id.simple())
}

fn safe_url(value: Option<&str>) -> String {
    let value = value.unwrap_or_default().trim();
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || (!value.contains(':') && !value.starts_with("//") && !value.contains(['\\', '\0']))
    {
        escape(value)
    } else {
        String::new()
    }
}

fn page_target<'a>(url: &str, plan: &'a ExportPlan) -> Option<&'a ExportPagePlan> {
    plan.pages
        .iter()
        .find(|page| page.path == url && !page.file.is_empty())
}

fn link_href(element: &Element, plan: &ExportPlan) -> String {
    let target = element
        .url
        .as_deref()
        .and_then(|url| page_target(url, plan));
    target
        .map(|page| escape(&page.file))
        .unwrap_or_else(|| safe_url(element.url.as_deref()))
}

fn tag_name(element: &Element) -> &'static str {
    use ElementKind::*;
    let hyperlink = element.url.is_some() && matches!(element.kind, Box | Text | Button | Link);
    match &element.kind {
        Box if hyperlink => "a",
        Text if hyperlink => "a",
        Button if hyperlink => "a",
        Box | Group | Ellipse | Line => "div",
        Text => "div",
        Image => "img",
        Button => "button",
        Link => "a",
        Input { .. } => "input",
        Checkbox | Radio => "label",
        Textarea => "textarea",
        Select { .. } => "select",
        Video => "video",
        Audio => "audio",
        Embed => "iframe",
        Code { .. } => "pre",
    }
}

fn markup(
    element: &Element,
    plan: &ExportPlan,
    owner_path: &str,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    initially_hidden: &BTreeSet<Uuid>,
    framed: bool,
    out: &mut String,
) {
    use ElementKind::*;
    let visibility = if initially_hidden.contains(&element.id) {
        " style=\"display:var(--desegnos-initial-display)\""
    } else {
        ""
    };
    if matches!(element.kind, Checkbox | Radio) {
        let input_type = if matches!(element.kind, Checkbox) {
            "checkbox"
        } else {
            "radio"
        };
        out.push_str(&format!("<label class=\"{}\"{} data-desegnos-id=\"{}\"{visibility}><input type=\"{input_type}\" aria-label=\"{}\">{}</label>\n", class(element.id), pointer_attribute(element.id, markers), element.id, escape(element.name.as_deref().unwrap_or(&element.text)), escape(&element.text)));
        return;
    }
    let tag = tag_name(element);
    out.push_str(&format!(
        "<{tag} class=\"{}\" data-desegnos-id=\"{}\"",
        class(element.id),
        element.id
    ));
    out.push_str(&pointer_attribute(element.id, markers));
    out.push_str(visibility);
    if tag == "a" {
        let href = link_href(element, plan);
        out.push_str(&format!(" href=\"{href}\""));
        if framed && !href.is_empty() && !href.starts_with('#') {
            out.push_str(" target=\"_parent\"");
        }
    }
    let label = escape(
        element
            .name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(&element.text),
    );
    match &element.kind {
        Image => {
            let path = element
                .image
                .and_then(|id| plan.assets.iter().find(|asset| asset.picture_id == id));
            out.push_str(&format!(
                " src=\"{}\" alt=\"{label}\"",
                path.map(|asset| escape(&asset.path)).unwrap_or_default()
            ));
        }
        Button if tag != "a" => out.push_str(" type=\"button\""),
        Link => {}
        Input { input_type } => {
            let input = crate::element_style::input_type_name(input_type);
            out.push_str(&format!(
                " type=\"{}\" placeholder=\"{}\" aria-label=\"{label}\"",
                input,
                escape(&element.text)
            ));
        }
        Video | Audio => out.push_str(&format!(
            " controls src=\"{}\"",
            safe_url(element.url.as_deref())
        )),
        Embed => {
            let url = element.url.as_deref().unwrap_or_default();
            if url == owner_path {
                out.push_str(&format!(" sandbox=\"\" title=\"{label}\""));
            } else {
                if let Some(page) = page_target(url, plan) {
                    out.push_str(&format!(" sandbox=\"allow-scripts\" title=\"{label}\" data-desegnos-embed-page=\"{}\" data-desegnos-embed-src=\"{}\"", page.page_id, link_href(element, plan)));
                } else {
                    out.push_str(&format!(
                        " sandbox=\"\" title=\"{label}\" src=\"{}\"",
                        link_href(element, plan)
                    ));
                }
            }
        }
        Textarea | Select { .. } => out.push_str(&format!(" aria-label=\"{label}\"")),
        _ => {}
    }
    out.push('>');
    if matches!(element.kind, Image | Input { .. }) {
        out.push('\n');
        return;
    }
    match &element.kind {
        Textarea if element.text.starts_with(['\n', '\r']) => {
            out.push('\n');
            out.push_str(&escape(&element.text));
        }
        Select { options } => {
            for option in options {
                out.push_str(&format!(
                    "<option{}>{}</option>",
                    if option == &element.text {
                        " selected"
                    } else {
                        ""
                    },
                    escape(option)
                ));
            }
        }
        Line => {
            let width = element.rect.width.max(1.0);
            let height = element.rect.height.max(1.0);
            let colour = escape(
                element
                    .style
                    .stroke
                    .color
                    .as_deref()
                    .unwrap_or(&element.style.text_style.color),
            );
            out.push_str(&format!("<svg width=\"100%\" height=\"100%\" viewBox=\"0 0 {width} {height}\" preserveAspectRatio=\"none\" aria-hidden=\"true\" style=\"display:block;overflow:visible\"><line x1=\"0\" y1=\"{}\" x2=\"{width}\" y2=\"{}\" stroke=\"{colour}\" stroke-width=\"{}\"/></svg>", height / 2.0, height / 2.0, crate::element_style::line_width(element.style.stroke.width)));
        }
        Code { language, source } => out.push_str(&format!(
            "<code data-language=\"{}\">{}</code>",
            escape(language),
            escape(source)
        )),
        Text if element.overrides.values().any(|over| over.text.is_some()) => {
            out.push_str(&format!(
                "<span data-desegnos-text=\"base\">{}</span>",
                escape(&element.text)
            ));
            for (size, over) in &element.overrides {
                if let Some(text) = &over.text {
                    out.push_str(&format!(
                        "<span data-desegnos-text=\"{size}\">{}</span>",
                        escape(text)
                    ));
                }
            }
        }
        _ => out.push_str(&escape(&element.text)),
    }
    for child in &element.children {
        markup(child, plan, owner_path, markers, initially_hidden, framed, out);
    }
    out.push_str(&format!("</{tag}>\n"));
}

struct Declarations {
    entries: Vec<(String, String, bool)>,
    defaults: BTreeMap<String, String>,
}

fn common_declarations(fonts: &mut Fonts) -> BTreeMap<String, String> {
    let text = crate::elements::ElementTextStyle::default();
    let mut defaults: BTreeMap<String, String> = [
        ("box-sizing", "border-box"),
        ("display", "block"),
        ("margin", "0"),
        ("padding", "0"),
        ("min-width", "0"),
        ("flex", "0 0 auto"),
        ("white-space", "pre-wrap"),
        ("overflow-wrap", "break-word"),
        ("position", "relative"),
        ("transform-origin", "center"),
        ("background", "transparent"),
        ("border", "0 solid transparent"),
        ("opacity", "1"),
        ("transform", "none"),
        ("box-shadow", "none"),
        ("font-style", "normal"),
        ("text-align", "left"),
        ("flex-direction", "row"),
        ("justify-content", "flex-start"),
        ("flex-wrap", "nowrap"),
        ("grid-auto-rows", "auto"),
        ("overflow", "visible"),
    ]
    .into_iter()
    .map(|(key, value)| (key.into(), value.into()))
    .collect();
    for key in ["left", "top", "border-radius", "gap"] {
        defaults.insert(key.into(), length(0.0));
    }
    defaults.insert("color".into(), text.color);
    defaults.insert(
        "font-family".into(),
        fonts.family(&text.font_family, text.weight, text.italic),
    );
    defaults.insert("font-size".into(), length(text.size));
    defaults.insert("font-weight".into(), text.weight.to_string());
    defaults.insert("line-height".into(), text.line_height.to_string());
    defaults.insert("letter-spacing".into(), length(text.letter_spacing));
    defaults
}

impl Declarations {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            defaults: BTreeMap::new(),
        }
    }

    fn set(&mut self, property: impl Into<String>, value: impl Into<String>) {
        self.entries.push((property.into(), value.into(), false));
    }

    fn reset(&mut self, property: impl Into<String>, value: impl Into<String>) {
        let property = property.into();
        let value = value.into();
        let shared = self.defaults.get(&property) == Some(&value);
        self.entries.push((property, value, shared));
    }

    fn effective(&self) -> Vec<(&str, &str, bool)> {
        let mut out: Vec<(&str, &str, bool)> = Vec::new();
        let mut slots: BTreeMap<&str, usize> = BTreeMap::new();
        for (property, value, reset) in &self.entries {
            let entry = (property.as_str(), value.as_str(), *reset);
            match slots.get(property.as_str()) {
                Some(slot) => out[*slot] = entry,
                None => {
                    slots.insert(property.as_str(), out.len());
                    out.push(entry);
                }
            }
        }
        out
    }

    fn block(&self) -> String {
        let mut css = String::new();
        for (property, value, reset) in self.effective() {
            if !reset {
                css.push_str(&format!("{property}:{value};"));
            }
        }
        css
    }

    fn diff(&self, base: &Declarations) -> String {
        let mut base_values: BTreeMap<&str, &str> = BTreeMap::new();
        for (property, value, reset) in base.effective() {
            if !reset {
                base_values.insert(property, value);
            }
        }
        let mut css = String::new();
        for (property, value, reset) in self.effective() {
            let changed = match base_values.get(property) {
                Some(base) => *base != value,
                None => !reset,
            };
            if changed {
                css.push_str(&format!("{property}:{value};"));
            }
        }
        css
    }
}

fn paints(colour: Option<&str>) -> bool {
    colour
        .and_then(crate::element_style::visible_colour)
        .is_some()
}

fn renders_text(element: &Element) -> bool {
    crate::element_style::text_of(element).is_some()
}

fn declarations(element: &Element, parent: &ElementLayout, fonts: &mut Fonts) -> Declarations {
    let defaults = crate::elements::ElementTextStyle::default();
    let free = parent.is_free();
    let rect = element.rect;
    let style = &element.style;
    let text = &style.text_style;
    let line = matches!(element.kind, ElementKind::Line);
    let control = matches!(element.kind, ElementKind::Checkbox | ElementKind::Radio);
    let text_control = matches!(element.kind, ElementKind::Button | ElementKind::Link);
    let text_has_v_align = matches!(element.kind, ElementKind::Text)
        && text.vertical_align != crate::elements::VerticalAlign::Top;
    let display = match &element.layout {
        ElementLayout::Free if control || text_control || text_has_v_align => "flex",
        ElementLayout::Free => "block",
        ElementLayout::Stack { .. } => "flex",
        ElementLayout::Grid { .. } => "grid",
    };
    let width = if line {
        length(rect.width.max(1.0))
    } else if rect.width > 0.0 {
        length(rect.width)
    } else if matches!(
        element.kind,
        ElementKind::Text | ElementKind::Button | ElementKind::Link
    ) {
        "max-content".into()
    } else {
        "auto".into()
    };
    let height = if line {
        length(rect.height.max(1.0))
    } else if rect.height > 0.0 {
        length(rect.height)
    } else {
        "auto".into()
    };
    let mut css = Declarations::new();
    css.defaults = common_declarations(fonts);
    css.reset(
        "overflow",
        if !matches!(element.kind, ElementKind::Text)
            && crate::element_style::clips_content(&element.kind)
        {
            "hidden"
        } else {
            "visible"
        },
    );
    if display == "block" && matches!(tag_name(element), "div" | "pre") {
        css.reset("display", display);
    } else {
        css.set("display", display);
    }
    if free {
        css.set("position", "absolute");
        css.set("left", length(rect.x));
        css.set("top", length(rect.y));
    } else {
        css.reset("position", "relative");
        css.reset("left", length(0.0));
        css.reset("top", length(0.0));
    }
    css.set("width", width);
    css.set("height", height);
    let mut sizing = style.sizing.clone();
    if matches!(element.kind, ElementKind::Text) {
        let needs_box_width = text.align != TextAlign::Left
            || text.vertical_align != crate::elements::VerticalAlign::Top;
        if sizing.width == crate::elements::SizingMode::Fixed && !needs_box_width {
            sizing.width = crate::elements::SizingMode::Fit;
        }
        if text.vertical_align == crate::elements::VerticalAlign::Top {
            sizing.height = crate::elements::SizingMode::Fit;
        }
    }
    let main_fill = match parent {
        ElementLayout::Stack {
            direction: StackDirection::Row,
            ..
        } => sizing.width == crate::elements::SizingMode::Fill,
        ElementLayout::Stack { .. } => sizing.height == crate::elements::SizingMode::Fill,
        _ => false,
    };
    for (axis, mode, offset, min, max) in [
        (
            "width",
            sizing.width,
            rect.x,
            sizing.min_width,
            sizing.max_width,
        ),
        (
            "height",
            sizing.height,
            rect.y,
            sizing.min_height,
            sizing.max_height,
        ),
    ] {
        match mode {
            crate::elements::SizingMode::Fixed => {}
            crate::elements::SizingMode::Fit => css.set(
                axis,
                if axis == "width" {
                    "max-content"
                } else {
                    "auto"
                },
            ),
            crate::elements::SizingMode::Fill => {
                let main_axis = matches!(
                    parent,
                    ElementLayout::Stack {
                        direction: StackDirection::Row,
                        ..
                    }
                ) == (axis == "width");
                let value = if free {
                    format!("calc(100% - {})", length(offset))
                } else if main_fill && main_axis {
                    "0px".into()
                } else {
                    "100%".into()
                };
                css.set(axis, value);
                css.set(format!("min-{axis}"), "0");
            }
        }
        if let Some(value) = min {
            css.set(format!("min-{axis}"), length(value));
        }
        if let Some(value) = max {
            css.set(format!("max-{axis}"), length(value));
        }
    }
    if sizing.width == crate::elements::SizingMode::Fit
        && matches!(
            element.kind,
            ElementKind::Text
                | ElementKind::Button
                | ElementKind::Link
                | ElementKind::Input { .. }
                | ElementKind::Textarea
                | ElementKind::Select { .. }
                | ElementKind::Checkbox
                | ElementKind::Radio
        )
    {
        let available = if free {
            format!("max(0px, calc(100% - {}))", length(rect.x))
        } else {
            "100%".into()
        };
        css.set(
            "min-width",
            sizing.min_width.map_or_else(
                || "0".into(),
                |min| format!("min({}, {available})", length(min)),
            ),
        );
        css.set(
            "max-width",
            sizing.max_width.map_or_else(
                || available.clone(),
                |max| format!("min({}, {available})", length(max)),
            ),
        );
    }
    if main_fill {
        css.set("flex", "1 1 0");
    } else {
        css.reset("flex", "0 0 auto");
    }
    match style.fill.as_deref().filter(|value| paints(Some(value))) {
        Some(fill) => css.set("background", fill),
        None => css.reset("background", "transparent"),
    }
    if crate::element_style::draws_border(&element.kind)
        && style.stroke.width > 0.0
        && paints(style.stroke.color.as_deref())
    {
        css.set(
            "border",
            format!(
                "{} solid {}",
                length(style.stroke.width),
                style.stroke.color.as_deref().unwrap_or("transparent")
            ),
        );
    } else {
        css.reset("border", "0 solid transparent");
    }
    if matches!(element.kind, ElementKind::Ellipse) {
        css.set("border-radius", "50%");
    } else if style.radius != 0.0 {
        css.set("border-radius", length(style.radius));
    } else {
        css.reset("border-radius", length(0.0));
    }
    if style.opacity == 1.0 {
        css.reset("opacity", "1");
    } else {
        css.set("opacity", format!("{}", style.opacity));
    }
    if let Some(filter) = style.color_filter.filter(|f| f.strength > 0.001) {
        let s = filter.strength.clamp(0.0, 1.0);
        let pct = (s * 100.0).round();
        let value = match filter.kind {
            crate::elements::ColorFilterKind::Grayscale => format!("grayscale({pct:.0}%)"),
            crate::elements::ColorFilterKind::Sepia => format!("sepia({pct:.0}%)"),
            crate::elements::ColorFilterKind::Warm => {
                format!("sepia({:.0}%) saturate({:.0}%)", s * 35.0, 100.0 + s * 25.0)
            }
            crate::elements::ColorFilterKind::Cool => format!(
                "hue-rotate({:.0}deg) saturate({:.0}%)",
                s * 18.0,
                100.0 + s * 10.0
            ),
            crate::elements::ColorFilterKind::Invert => format!("invert({pct:.0}%)"),
        };
        css.set("filter", value);
    } else {
        css.reset("filter", "none");
    }
    let flipped = style.flip_x || style.flip_y;
    if crate::element_style::transformed(element) {
        let mut transform = format!("rotate({}deg)", element.rotation);
        if flipped {
            transform.push_str(&format!(
                " scale({},{})",
                if style.flip_x { -1 } else { 1 },
                if style.flip_y { -1 } else { 1 }
            ));
        }
        if let Some(crate::LayerAffine([a, b, c, d, x, y])) = style.artwork_transform {
            transform.push_str(&format!(" matrix({a:.8},{b:.8},{c:.8},{d:.8},{x:.5},{y:.5})"));
            css.set("transform-origin", "center");
        }
        css.set("transform", transform);
    } else {
        css.reset("transform", "none");
    }
    if crate::element_style::draws_border(&element.kind) && paints(style.shadow.color.as_deref()) {
        css.set(
            "box-shadow",
            format!(
                "{} {} {} {}",
                length(style.shadow.x),
                length(style.shadow.y),
                length(style.shadow.blur),
                style.shadow.color.as_deref().unwrap_or("transparent")
            ),
        );
    } else {
        css.reset("box-shadow", "none");
    }
    if renders_text(element) {
        css.set(
            "font-family",
            fonts.family(&text.font_family, text.weight, text.italic),
        );
        if text.size != defaults.size {
            css.set("font-size", length(text.size));
        } else {
            css.reset("font-size", length(defaults.size));
        }
        if text.weight != defaults.weight {
            css.set("font-weight", format!("{}", text.weight));
        } else {
            css.reset("font-weight", format!("{}", defaults.weight));
        }
        if text.italic {
            css.set("font-style", "italic");
        } else {
            css.reset("font-style", "normal");
        }
        if text.line_height != defaults.line_height {
            css.set("line-height", format!("{}", text.line_height));
        } else {
            css.reset("line-height", format!("{}", defaults.line_height));
        }
        if text.letter_spacing != defaults.letter_spacing {
            css.set("letter-spacing", length(text.letter_spacing));
        } else {
            css.reset("letter-spacing", length(defaults.letter_spacing));
        }
        if text.align != defaults.align {
            css.set(
                "text-align",
                match text.align {
                    TextAlign::Left => "left",
                    TextAlign::Center => "center",
                    TextAlign::Right => "right",
                },
            );
        } else {
            css.reset("text-align", "left");
        }
        if text_has_v_align && matches!(element.layout, ElementLayout::Free) {
            css.set("flex-direction", "column");
            css.set(
                "justify-content",
                match text.vertical_align {
                    crate::elements::VerticalAlign::Top => "flex-start",
                    crate::elements::VerticalAlign::Middle => "center",
                    crate::elements::VerticalAlign::Bottom => "flex-end",
                },
            );
        } else if text_control && matches!(element.layout, ElementLayout::Free) {
            if text.align != TextAlign::Left {
                css.set(
                    "justify-content",
                    match text.align {
                        TextAlign::Left => "flex-start",
                        TextAlign::Center => "center",
                        TextAlign::Right => "flex-end",
                    },
                );
            }
            if text.vertical_align != crate::elements::VerticalAlign::Top {
                css.set(
                    "align-items",
                    match text.vertical_align {
                        crate::elements::VerticalAlign::Top => "flex-start",
                        crate::elements::VerticalAlign::Middle => "center",
                        crate::elements::VerticalAlign::Bottom => "flex-end",
                    },
                );
            }
        }
        if text.color.eq_ignore_ascii_case(&defaults.color) {
            css.reset("color", defaults.color.clone());
        } else {
            css.set("color", text.color.clone());
        }
    }
    if renders_text(element) || element.url.is_some() {
        css.set(
            "text-decoration",
            match text.decoration {
                Some(crate::elements::TextDecoration::Underline) => "underline",
                Some(crate::elements::TextDecoration::LineThrough) => "line-through",
                _ => "none",
            },
        );
    }
    if matches!(element.kind, ElementKind::Image | ElementKind::Video) {
        css.set("object-fit", "cover");
    }
    if matches!(element.kind, ElementKind::Link) || element.url.is_some() {
        css.set("cursor", "pointer");
    }
    if crate::element_style::text_of(element).is_some() {
        let padding = crate::element_style::control_padding(&element.kind);
        css.set(
            "padding",
            format!(
                "{} {} {} {}",
                length(padding.top),
                length(padding.right),
                length(padding.bottom),
                length(padding.left)
            ),
        );
        css.reset(
            "white-space",
            if crate::element_style::wraps(&element.kind) {
                "pre-wrap"
            } else {
                "nowrap"
            },
        );
    }
    if control {
        css.set("align-items", "center");
        css.set("gap", "0.4em");
    }
    if let Some(id) = style.references.fill {
        css.set("background", format!("var(--colour-{id})"));
    }
    if let Some(id) = style.references.stroke {
        css.set("border-color", format!("var(--colour-{id})"));
    }
    if let Some(id) = style.references.text_colour {
        css.set("color", format!("var(--colour-{id})"));
    }
    if let Some(id) = style.references.text {
        for property in [
            "font-family",
            "font-size",
            "font-weight",
            "line-height",
            "letter-spacing",
            "font-style",
        ] {
            css.set(property, format!("var(--text-{id}-{property})"));
        }
    }
    match &element.layout {
        ElementLayout::Free => {}
        ElementLayout::Stack {
            direction,
            gap,
            align,
            justify,
            wrap,
            ..
        } => {
            match direction {
                StackDirection::Row => css.reset("flex-direction", "row"),
                StackDirection::Column => css.set("flex-direction", "column"),
            }
            set_gap(&mut css, *gap);
            set_padding(&mut css, element);
            css.set(
                "align-items",
                match align {
                    StackAlign::Start => "flex-start",
                    StackAlign::Center => "center",
                    StackAlign::End => "flex-end",
                    StackAlign::Stretch => "stretch",
                },
            );
            match justify {
                StackJustify::Start => css.reset("justify-content", "flex-start"),
                StackJustify::Center => css.set("justify-content", "center"),
                StackJustify::End => css.set("justify-content", "flex-end"),
                StackJustify::SpaceBetween => css.set("justify-content", "space-between"),
            }
            if *wrap {
                css.set("flex-wrap", "wrap");
            } else {
                css.reset("flex-wrap", "nowrap");
            }
        }
        ElementLayout::Grid { columns, gap, .. } => {
            css.set(
                "grid-template-columns",
                format!("repeat({columns},minmax(0,1fr))"),
            );
            css.reset("grid-auto-rows", "auto");
            set_gap(&mut css, *gap);
            set_padding(&mut css, element);
        }
    }
    if text_control || control {
        css.set("align-items", "center");
        css.set(
            "justify-content",
            match text.align {
                TextAlign::Left => "flex-start",
                TextAlign::Center => "center",
                TextAlign::Right => "flex-end",
            },
        );
    }
    css.set(
        "--desegnos-initial-display",
        if element.visible { display } else { "none" },
    );
    css
}

fn text_size_rules(elements: &[Element], size: Uuid, css: &mut String) {
    for element in elements {
        if matches!(element.kind, ElementKind::Text)
            && element.overrides.values().any(|over| over.text.is_some())
        {
            let active = if element
                .overrides
                .get(&size)
                .is_some_and(|over| over.text.is_some())
            {
                size.to_string()
            } else {
                "base".into()
            };
            css.push_str(&format!(".{}>[data-desegnos-text]{{display:none}}\n.{}>[data-desegnos-text=\"{active}\"]{{display:contents}}\n", class(element.id), class(element.id)));
        }
        text_size_rules(&element.children, size, css);
    }
}

fn rules(
    elements: &[Element],
    parent: &ElementLayout,
    fonts: &mut Fonts,
    rules: &mut BTreeMap<Uuid, Declarations>,
) {
    for element in elements {
        rules.insert(element.id, declarations(element, parent, fonts));
        self::rules(&element.children, &element.layout, fonts, rules);
    }
}

fn page_declarations(
    size: &crate::model::PageSize,
    elements: &[Element],
    page: &crate::model::Page,
) -> Declarations {
    let height = if matches!(size.kind, crate::model::BoundaryKind::Page) {
        elements
            .iter()
            .filter(|element| element.visible)
            .fold(size.height as f64, |height, element| {
                height.max(element.rect.y + element.rect.height)
            })
    } else {
        size.height as f64
    };
    let mut css = Declarations::new();
    css.set("--desegnos-unit", format!("calc(100cqw / {})", size.width));
    css.set("height", length(height));
    if matches!(size.kind, crate::model::BoundaryKind::Screen) {
        css.set("overflow", "auto");
    } else {
        css.reset("overflow", "visible");
    }
    css.set("background", page.background.clone());
    css.set(
        "color",
        if page.color_scheme() == "dark" {
            "#ffffff"
        } else {
            "#111111"
        },
    );
    css
}

fn pointer_attribute(id: Uuid, markers: &BTreeMap<Uuid, Vec<Uuid>>) -> String {
    markers
        .get(&id)
        .map(|ids| {
            format!(
                " data-desegnos-pointer=\"{}\"",
                ids.iter()
                    .map(Uuid::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
        .unwrap_or_default()
}

pub(super) fn color_scheme<'a>(page: &crate::model::Page, ai: Option<&'a str>) -> &'a str {
    match ai {
        Some(scheme @ ("light" | "dark")) => scheme,
        _ => page.color_scheme(),
    }
}

fn collect_fonts(element: &Element, fonts: &mut Fonts) {
    let text = &element.style.text_style;
    fonts.family(&text.font_family, text.weight, text.italic);
    for child in &element.children {
        collect_fonts(child, fonts);
    }
}

pub(super) fn authored_artwork_css(
    project: &Project,
    page: &crate::Page,
    layout: Option<Uuid>,
) -> String {
    fn declarations(elements: &[Element], css: &mut String) {
        use std::fmt::Write;
        for element in elements {
            if element.style.artwork_transform.is_some() {
                let id = element.id;
                let [a, b, c, d, x, y] = element.artwork_transform().0;
                writeln!(css, "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{transform:matrix({a:.8},{b:.8},{c:.8},{d:.8},{x:.5},{y:.5})!important;transform-origin:center!important;}}")
                    .expect("writing to string");
            }
            declarations(&element.children, css);
        }
    }
    if let Some(layout) = layout {
        let mut css = String::new();
        declarations(&crate::resolve_for_size(project, page, layout), &mut css);
        if !css.is_empty() {
            css.insert(0, '\n');
        }
        return css;
    }
    fn has_transform(elements: &[Element]) -> bool {
        elements.iter().any(|e| {
            e.style.artwork_transform.is_some()
                || e.overrides.values().any(|over| over.style.as_ref().is_some_and(|s| s.artwork_transform.is_some()))
                || has_transform(&e.children)
        })
    }
    if !has_transform(&page.elements)
        && !project.linked.values().any(|link| has_transform(std::slice::from_ref(&link.master)))
    {
        return String::new();
    }
    let mut sizes: Vec<_> = page.sizes.iter().collect();
    sizes.sort_by_key(|size| (size.width, size.id));
    sizes.dedup_by_key(|size| size.width);
    let mut rules = Vec::with_capacity(sizes.len());
    for size in &sizes {
        let mut css = String::new();
        declarations(&crate::resolve_for_size(project, page, size.id), &mut css);
        rules.push(css);
    }
    let mut css = String::new();
    let mut prev = 0;
    for end in 1..=rules.len() {
        if end < rules.len() && rules[prev] == rules[end] {
            continue;
        }
        if !rules[prev].is_empty() {
            let mut query = Vec::new();
            if prev > 0 { query.push(format!("(min-width:{}px)", sizes[prev].width)); }
            if end < sizes.len() { query.push(format!("(width < {}px)", sizes[end].width)); }
            css.push('\n');
            if !query.is_empty() { css.push_str(&format!("@media {}{{\n", query.join(" and "))); }
            css.push_str(&rules[prev]);
            if !query.is_empty() { css.push_str("}\n"); }
        }
        prev = end;
    }
    css
}

const EMBED_QUERY: &str = "new URLSearchParams(location.search).get('__desegnosEmbed')";
const EMBED_FROM_SHELL: &str = "||(()=>{try{return new URLSearchParams(parent.location.search).get('__desegnosEmbed')}catch{try{return new URL(document.referrer).searchParams.get('__desegnosEmbed')}catch{return ''}}})()";

/// A layout may own HTML generated by Code mode, including the existing Desegnos
/// embed cycle guard. Update that exact generated guard, not arbitrary author JS.
pub(super) fn inherit_saved_embed_chain(script: &str) -> Option<String> {
    if script.contains("for(const frame of document.querySelectorAll('[data-desegnos-embed-src]'))")
        && script.contains(EMBED_QUERY)
        && !script.contains(EMBED_FROM_SHELL)
    {
        Some(script.replacen(EMBED_QUERY, &format!("{EMBED_QUERY}{EMBED_FROM_SHELL}"), 1))
    } else {
        None
    }
}

pub(super) fn behaviour_markers<'a>(
    project: &Project,
    ids: impl IntoIterator<Item = &'a Uuid>,
) -> BTreeMap<Uuid, Vec<Uuid>> {
    let mut markers: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for id in ids {
        if let Some(pointer) = project.pointers.iter().find(|pointer| pointer.id == *id) {
            for endpoint in pointer.hook_endpoints() {
                let ids = markers.entry(endpoint).or_default();
                if !ids.contains(id) {
                    ids.push(*id);
                }
            }
        }
    }
    markers
}

#[derive(Clone, Copy)]
pub(super) struct WebPage<'a> {
    pub page: &'a crate::Page,
    pub layout: Option<Uuid>,
    pub html_file: &'a str,
    pub css_file: &'a str,
    pub scheme: &'a str,
    pub max_width: Option<u32>,
    pub framed: bool,
}

pub(super) fn render_page(
    project: &Project,
    plan: &ExportPlan,
    target: WebPage<'_>,
    behaviours: bool,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) {
    let WebPage {
        page,
        layout,
        html_file,
        css_file,
        scheme,
        max_width,
        framed,
    } = target;
    let mut sizes: Vec<_> = page
        .sizes
        .iter()
        .filter(|size| layout.is_none_or(|id| size.id == id))
        .collect();
    sizes.sort_by_key(|size| (size.width, size.id));
    let resolved: Vec<_> = sizes
        .iter()
        .map(|size| crate::elements::resolve_for_size(project, page, size.id))
        .collect();
    let mut fonts = Fonts::default();
    for element in resolved.iter().flatten() {
        collect_fonts(element, &mut fonts);
    }
    for text in &project.styles.text {
        fonts.family(&text.font_family, text.weight, text.italic);
    }
    let initially_hidden: BTreeSet<_> = resolved.iter()
        .flat_map(|elements| initially_hidden_ids(elements))
        .collect();
    let selected = layout.unwrap_or_else(|| page.base_size_id());
    let mut html = String::new();
    if let Some(index) = sizes.iter().position(|size| size.id == selected) {
        for element in &resolved[index] {
            markup(
                element,
                plan,
                &page.path,
                markers,
                &initially_hidden,
                framed,
                &mut html,
            );
        }
    }
    let mut css = format!(
        "html,body{{margin:0;padding:0;overflow-x:clip;}}\n.desegnos-viewport{{container-type:inline-size;width:100%;max-width:{}px;margin:0 auto;overflow-x:clip;}}\n.desegnos-page{{position:relative;width:100%;isolation:isolate;}}\n",
        max_width.unwrap_or_else(|| sizes.last().map_or(1, |size| size.width))
    );
    css.push_str("[data-desegnos-id][hidden]{display:none!important;}\n");
    if plan.assets.iter().any(|asset| asset.path.ends_with(".svg")) {
        css.push_str("img[data-desegnos-id][src$=\".svg\"]{object-fit:contain;}\n");
    }
    css.push_str(&fonts.css());
    css.push_str(&format!(":root{{color-scheme:{scheme};"));
    for colour in &project.styles.colours {
        css.push_str(&format!("--colour-{}:{};", colour.id, colour.value));
    }
    for text in &project.styles.text {
        let family = fonts.family(&text.font_family, text.weight, text.italic);
        css.push_str(&format!("--text-{}-font-family:{};--text-{}-font-size:{}px;--text-{}-font-weight:{};--text-{}-line-height:{};--text-{}-letter-spacing:{}px;--text-{}-font-style:{};", text.id, family, text.id, text.size, text.id, text.weight, text.id, text.line_height, text.id, text.letter_spacing, text.id, if text.italic { "italic" } else { "normal" }));
    }
    css.push_str("}\n");
    css.push_str("[class^=\"d-\"]{");
    for (property, value) in common_declarations(&mut fonts) {
        css.push_str(&format!("{property}:{value};"));
    }
    css.push_str("}\n");
    let mut base_page: Option<Declarations> = None;
    let mut base_rules: Option<BTreeMap<Uuid, Declarations>> = None;
    for (index, size) in sizes.iter().enumerate() {
        if index > 0 {
            css.push_str(&format!("@media (min-width:{}px){{\n", size.width));
        }
        let elements = &resolved[index];
        css.push_str(&format!("/* size:{} */\n", size.id));
        let page_css = page_declarations(size, elements, page);
        let mut sorted = BTreeMap::new();
        rules(elements, &ElementLayout::Free, &mut fonts, &mut sorted);
        text_size_rules(elements, size.id, &mut css);
        match (&base_page, &base_rules) {
            (Some(base_page), Some(base_rules)) => {
                let declarations = page_css.diff(base_page);
                if !declarations.is_empty() {
                    css.push_str(&format!(".desegnos-page{{{declarations}}}\n"));
                }
                for (id, declarations) in &sorted {
                    let block = match base_rules.get(id) {
                        Some(base) => declarations.diff(base),
                        None => declarations.block(),
                    };
                    if !block.is_empty() {
                        css.push_str(&format!(".{}{{{block}}}\n", class(*id)));
                    }
                }
            }
            _ => {
                css.push_str(&format!(".desegnos-page{{{}}}\n", page_css.block()));
                for (id, declarations) in &sorted {
                    let block = declarations.block();
                    if !block.is_empty() {
                        css.push_str(&format!(".{}{{{block}}}\n", class(*id)));
                    }
                }
            }
        }
        base_page = Some(page_css);
        base_rules = Some(sorted);
        if index > 0 {
            css.push_str("}\n");
        }
    }
    let behaviour_script = if !behaviours {
        ""
    } else {
        &format!("<script src=\"{BEHAVIOURS_FILE}\" defer></script>")
    };
    let embed_guard = if !html.contains("data-desegnos-embed-src") {
        String::new()
    } else {
        let from_shell = if framed { EMBED_FROM_SHELL } else { "" };
        format!(
            r#"<script>(()=>{{const chain=({EMBED_QUERY}{from_shell}||'').split(',').filter(Boolean);if(chain.length>={depth})return;chain.push('{page}');for(const frame of document.querySelectorAll('[data-desegnos-embed-src]')){{if(chain.includes(frame.dataset.desegnosEmbedPage))continue;const url=new URL(frame.dataset.desegnosEmbedSrc,location.href);url.searchParams.set('__desegnosEmbed',chain.join(','));frame.src=url.href;}}}})();</script>"#,
            depth = crate::limits::MAX_EMBED_DEPTH - 1,
            page = page.id
        )
    };
    let document = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"{scheme}\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><link rel=\"stylesheet\" href=\"{css_file}\">{behaviour_script}</head><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\" data-desegnos-id=\"{}\"{}>\n{html}</main></div>{embed_guard}</body></html>\n",
        escape(&page.name),
        page.id,
        pointer_attribute(page.id, markers)
    );
    files.insert(html_file.to_owned(), document.into_bytes());
    files.insert(css_file.to_owned(), css.into_bytes());
    for face in fonts.faces.values() {
        files.insert(face.asset.clone(), face.bytes.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::*;
    use crate::{
        element_edit::empty_element, elements::ElementOverride, elements::ElementStroke,
        elements::InputType, model::Appearance, model::BoundaryKind, model::PageSize,
        model::PointerKind, model::Rect, model::Viewport,
    };
    use crate::{model::ExportRecord, model::Pointer, model::PointerSource, model::PointerTarget};

    // This suite preserves the v14 responsive projection as a migration oracle.
    fn project() -> Project {
        let mut project = Project::new(
            "Export".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        project.schema_version = crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION;
        project
    }

    fn element(kind: ElementKind) -> Element {
        empty_element(
            kind,
            Rect {
                x: 12.0,
                y: 24.0,
                width: 160.0,
                height: 40.0,
            },
        )
    }

    fn add_size(
        project: &mut Project,
        label: &str,
        width: u32,
        height: u32,
        kind: BoundaryKind,
        x: f64,
        y: f64,
    ) -> Uuid {
        let id = Uuid::new_v4();
        project.pages[0].sizes.push(PageSize {
            id,
            label: label.into(),
            width,
            height,
            kind,
            x,
            y,
            elements: Default::default(),
            code: None,
        });
        id
    }

    fn exported_css(project: &Project) -> String {
        let bundle = direct_export_bundle(project, &[]).unwrap();
        String::from_utf8(bundle.files["index.css"].clone()).unwrap()
    }

    #[test]
    fn authored_artwork_is_projected_only_at_its_responsive_size() {
        let mut project = project();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 1200., 0.);
        let mut layer = element(ElementKind::Box);
        let id = layer.id;
        let mut style = layer.style.clone();
        style.artwork_transform = Some(crate::LayerAffine([1., 0., 0.5, 1., 7., 4.]));
        layer.overrides.insert(phone, ElementOverride {style:Some(style), ..Default::default()});
        let page = &mut project.pages[0];
        page.elements.push(layer);
        let css = "main{display:grid}";
        page.code = Some(crate::PageCode {
            html: format!("<main><div data-d=\"{id}\"></div></main>"),
            css: css.to_owned(),
            js: String::new(),
        });
        let output = exported_css(&project);
        assert!(output.starts_with(css));
        assert!(output.contains("@media (width < 800px)"));
        assert!(output.contains("matrix(1.00000000,0.00000000,0.50000000,1.00000000,7.00000,4.00000)"));
        lightningcss::stylesheet::StyleSheet::parse(&output, Default::default()).unwrap();
        assert_eq!(project.pages[0].code.as_ref().unwrap().css, css);
    }

    #[test]
    fn sized_text_keeps_both_labels_and_selects_the_matching_breakpoint() {
        let mut project = project();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 1200.0, 0.0);
        let mut text = element(ElementKind::Text);
        text.text = "Desktop label".into();
        text.overrides.insert(
            phone,
            ElementOverride {
                text: Some("Phone label".into()),
                ..Default::default()
            },
        );
        project.pages[0].elements.push(text);
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        assert!(html.contains("Desktop label</span>"));
        assert!(html.contains("Phone label</span>"));
        assert!(css.contains(&format!(
            "[data-desegnos-text=\"{phone}\"]{{display:contents}}"
        )));
        assert!(css.contains("[data-desegnos-text=\"base\"]{display:contents}"));
    }

    #[test]
    fn hidden_layers_keep_normal_display_and_inline_visibility_tracks_sizes() {
        let mut project = project();
        let base = project.pages[0].base_size_id();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 1000.0, 0.0);
        let mut elements = vec![
            element(ElementKind::Text),
            element(ElementKind::Button),
            element(ElementKind::Box),
            element(ElementKind::Checkbox),
            element(ElementKind::Radio),
        ];
        elements[2].layout = ElementLayout::Grid {
            columns: 2,
            gap: 0.0,
            padding: 0.0,
        };
        for element in &mut elements {
            element.visible = false;
        }
        let mut responsive = element(ElementKind::Box);
        responsive.overrides.insert(
            phone,
            ElementOverride {
                hidden: true,
                ..Default::default()
            },
        );
        elements.push(responsive);
        elements[0].visible = true;
        elements[0].overrides.insert(
            base,
            ElementOverride {
                hidden: true,
                ..Default::default()
            },
        );
        project.pages[0].elements = elements.clone().into();
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        for element in &elements {
            let hook = format!("data-desegnos-id=\"{}\"", element.id);
            assert_eq!(html.matches(&hook).count(), 1);
            let start = html.find(&hook).unwrap();
            let tag = &html[start..start + html[start..].find('>').unwrap()];
            assert!(
                tag.contains("style=\"display:var(--desegnos-initial-display)\""),
                "{tag}"
            );
            assert!(!tag.contains(" hidden"));
        }
        let phone_css = css
            .split(&format!("/* size:{phone} */"))
            .nth(1)
            .unwrap()
            .split("@media")
            .next()
            .unwrap();
        let base_css = css.split(&format!("/* size:{base} */")).nth(1).unwrap();
        assert!(rule_of(phone_css, elements[0].id).contains("--desegnos-initial-display:block;"));
        assert!(rule_of(base_css, elements[0].id).contains("--desegnos-initial-display:none;"));
        assert!(rule_of(phone_css, elements[1].id).contains("display:flex;"));
        assert!(rule_of(phone_css, elements[2].id).contains("display:grid;"));
        assert!(rule_of(phone_css, elements[5].id).contains("--desegnos-initial-display:none;"));
        assert!(rule_of(base_css, elements[5].id).contains("--desegnos-initial-display:block;"));
        assert!(
            !css.replace("--desegnos-initial-display:none;", "")
                .replace("[data-desegnos-id][hidden]{display:none!important;}", "")
                .contains("display:none")
        );
        assert!(css.contains("[data-desegnos-id][hidden]{display:none!important;}"));
        lightningcss::stylesheet::StyleSheet::parse(css, Default::default()).unwrap();
    }

    #[test]
    fn linked_hidden_children_receive_visibility_on_their_exported_hooks() {
        let mut project = project();
        let mut master = element(ElementKind::Group);
        let mut child = element(ElementKind::Text);
        child.visible = false;
        let master_child_id = child.id;
        master.children.push(child);
        let definition_id = Uuid::new_v4();
        project.linked.insert(
            definition_id,
            crate::elements::LinkedDefinition {
                id: definition_id,
                name: "Linked group".into(),
                master,
            },
        );
        let mut instance = element(ElementKind::Group);
        instance.link = Some(definition_id);
        project.pages[0].elements.push(instance);
        let resolved = crate::elements::resolve_for_size(
            &project,
            &project.pages[0],
            project.pages[0].base_size_id(),
        );
        let child_id = resolved[0].children[0].id;
        assert_ne!(child_id, master_child_id);
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        assert!(html.contains(&format!(
            "data-desegnos-id=\"{child_id}\" style=\"display:var(--desegnos-initial-display)\""
        )));
        assert!(rule_of(css, child_id).contains("--desegnos-initial-display:none;"));
        assert!(!rule_of(css, child_id).contains("{display:none"));
    }

    #[test]
    fn exported_textarea_preserves_its_leading_newline_after_html_parsing() {
        for text in [
            "\nFirst line",
            "\n\nTwo blank lines",
            "First <line> & second",
        ] {
            let mut project = project();
            let mut field = element(ElementKind::Textarea);
            field.text = text.into();
            project.pages[0].elements.push(field);
            let bundle = direct_export_bundle(&project, &[]).unwrap();
            let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
            let parsed = dom_query::Document::from(html);
            assert_eq!(parsed.select("textarea").text().as_ref(), text);
        }
    }

    const DENSE_CSS_BEFORE: usize = 1_678_979;

    fn dense_project(count: usize) -> Project {
        let mut project = project();
        let tablet = add_size(&mut project, "Tablet", 600, 900, BoundaryKind::Screen, 0.0, 0.0);
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 0.0, 0.0);
        let mut elements = Vec::new();
        for index in 0..count {
            let kind = if index % 3 == 0 {
                ElementKind::Text
            } else {
                ElementKind::Box
            };
            let mut layer = element(kind);
            layer.rect = Rect {
                x: (index % 20) as f64 * 40.0,
                y: (index / 20) as f64 * 25.0,
                width: 160.0,
                height: 40.0,
            };
            if matches!(layer.kind, ElementKind::Text) {
                layer.text = format!("Layer {index}");
            }
            if index % 4 == 0 {
                layer.style.fill = Some("#eeeeee".into());
                layer.style.radius = 4.0;
            }
            if index % 7 == 0 {
                layer.style.stroke = ElementStroke {
                    color: Some("#cccccc".into()),
                    width: 1.0,
                };
            }
            if index % 11 == 0 {
                layer.style.shadow.color = Some("#00000033".into());
                layer.style.opacity = 0.9;
            }
            if index % 10 == 0 {
                for (id, width) in [(tablet, 120.0), (phone, 90.0)] {
                    layer.overrides.insert(
                        id,
                        ElementOverride {
                            rect: Some(Rect {
                                x: layer.rect.x,
                                y: layer.rect.y,
                                width,
                                height: layer.rect.height,
                            }),
                            ..Default::default()
                        },
                    );
                }
            }
            elements.push(layer);
        }
        project.pages[0].elements = elements.into();
        project
    }

    #[test]
    fn css_for_many_plain_layers_is_a_fraction_of_the_uncompacted_size() {
        let css = exported_css(&dense_project(640));
        println!("dense stylesheet: {} bytes", css.len());
        assert!(
            css.len() * 4 <= DENSE_CSS_BEFORE,
            "{} bytes, expected at least four times smaller than {DENSE_CSS_BEFORE}",
            css.len()
        );
    }

    #[test]
    fn a_size_override_emits_only_the_declarations_it_changes() {
        let mut project = project();
        let tablet = add_size(&mut project, "Tablet", 600, 900, BoundaryKind::Screen, 0.0, 0.0);
        add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 0.0, 0.0);
        let mut changed = element(ElementKind::Box);
        changed.overrides.insert(
            tablet,
            ElementOverride {
                rect: Some(Rect {
                    x: 12.0,
                    y: 24.0,
                    width: 100.0,
                    height: 40.0,
                }),
                ..Default::default()
            },
        );
        let unchanged = element(ElementKind::Box);
        project.pages[0].elements = vec![changed.clone(), unchanged.clone()].into();
        let css = exported_css(&project);
        assert!(css.contains(&format!(
            ".{}{{position:absolute;left:{};top:{};width:{};height:{};",
            class(changed.id),
            length(12.0),
            length(24.0),
            length(160.0),
            length(40.0)
        )));
        let start = css.find("@media (min-width:600px){").expect("tablet query");
        let media = &css[start..];
        let media = &media[..media.find("\n}\n").expect("tablet query end")];
        let rule = rule_of(media, changed.id);
        assert!(
            rule.contains(&format!("width:{};", length(100.0))),
            "{rule}"
        );
        for property in ["height:", "left:", "top:", "display:", "background:"] {
            assert!(!rule.contains(property), "{property} repeated in {rule}");
        }
        assert!(
            !media.contains(&format!(".{}{{", class(unchanged.id))),
            "a layer with no change still wrote a rule"
        );
    }

    #[test]
    fn a_plain_layer_states_only_what_it_paints() {
        let mut project = project();
        let mut plain = element(ElementKind::Box);
        plain.style.fill = None;
        let mut text = element(ElementKind::Text);
        text.text = "Hi".into();
        let image = element(ElementKind::Image);
        project.pages[0].elements = vec![plain.clone(), text.clone(), image.clone()].into();
        let css = exported_css(&project);
        let rule = rule_of(&css, plain.id);
        for property in [
            "font-family",
            "font-size",
            "font-weight",
            "line-height",
            "letter-spacing",
            "text-align",
            "color",
            "object-fit",
            "box-shadow",
            "border",
            "transform",
            "opacity",
            "background",
        ] {
            assert!(!rule.contains(property), "{property} in {rule}");
        }
        assert!(!rule_of(&css, text.id).contains("object-fit"));
        assert!(rule_of(&css, image.id).contains("object-fit:cover;"));
        for reset in [
            "box-sizing:border-box",
            "white-space:pre-wrap",
            "overflow-wrap:break-word",
            "transform-origin:center",
        ] {
            assert_eq!(css.matches(reset).count(), 1, "{reset}");
        }
        lightningcss::stylesheet::StyleSheet::parse(&css, Default::default()).unwrap();
    }

    fn rule_of(css: &str, id: Uuid) -> String {
        let start = css
            .find(&format!(".{}{{", class(id)))
            .unwrap_or_else(|| panic!("no rule for {id}"));
        let rest = &css[start..];
        rest[..rest.find('}').unwrap() + 1].to_owned()
    }

    fn assert_generic_font_fallbacks(css: &str) {
        let mut checked = 0;
        for line in css
            .lines()
            .filter(|line| line.starts_with('.') || line.contains("--text-"))
        {
            let Some((_, rest)) = line.split_once("font-family:") else {
                continue;
            };
            let value = rest.split(';').next().unwrap_or_default();
            checked += 1;
            assert!(
                ["sans-serif", "serif", "monospace", "cursive", "fantasy"]
                    .iter()
                    .any(|generic| value.ends_with(generic)),
                "no generic fallback in {value}"
            );
        }
        assert!(checked > 0, "no font lists were checked");
    }

    #[test]
    fn missing_and_bundled_families_ship_one_embedded_face_with_a_generic_fallback() {
        let mut project = project();
        let missing = resolve_font("Desegnos nonexistent font 987654", 400, false);
        assert!(missing.fell_back);
        let mut regular = element(ElementKind::Text);
        regular.text = "Hello".into();
        regular.style.text_style.font_family = "Desegnos nonexistent font 987654".into();
        let mut bold = regular.clone();
        bold.id = Uuid::new_v4();
        bold.style.text_style.weight = 700;
        let mut italic = regular.clone();
        italic.id = Uuid::new_v4();
        italic.style.text_style.italic = true;
        let mut bundled = regular.clone();
        bundled.id = Uuid::new_v4();
        bundled.style.text_style.font_family = "Archivo".into();
        project.pages[0].elements = vec![
            regular.clone(),
            bold.clone(),
            italic.clone(),
            bundled.clone(),
        ].into();
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        let font_assets: Vec<_> = bundle
            .files
            .keys()
            .filter(|path| path.starts_with("assets/fonts/"))
            .collect();
        assert_eq!(font_assets, ["assets/fonts/archivo.ttf"]);
        assert_eq!(
            bundle.files["assets/fonts/archivo.ttf"].as_slice(),
            missing.bytes.as_slice()
        );
        assert!(css.contains("@font-face{font-family:\"Desegnos Archivo\";src:url(\"assets/fonts/archivo.ttf\");font-weight:400;font-style:normal;font-display:swap;}"));
        assert!(css.contains("@font-face{font-family:\"Desegnos Archivo\";src:url(\"assets/fonts/archivo.ttf\");font-weight:400;font-style:italic;font-display:swap;}"));
        assert!(css.contains("@font-face{font-family:\"Desegnos Archivo\";src:url(\"assets/fonts/archivo.ttf\");font-weight:700;font-style:normal;font-display:swap;}"));
        assert_eq!(css.matches("@font-face{").count(), 3);
        for element in [&regular, &bold, &italic, &bundled] {
            assert!(
                rule_of(css, element.id).contains("font-family:\"Desegnos Archivo\",sans-serif;"),
                "{} did not use the embedded face",
                element.id
            );
        }
        assert_generic_font_fallbacks(css);
        lightningcss::stylesheet::StyleSheet::parse(css, Default::default()).unwrap();
    }

    #[test]
    fn installed_families_keep_their_name_and_ship_no_face() {
        let family = "system-ui";
        let resolved = resolve_font(family, 400, false);
        if resolved.bundled || resolved.fell_back {
            return;
        }
        let mut project = project();
        let mut text = element(ElementKind::Text);
        text.text = "Hello".into();
        text.style.text_style.font_family = family.into();
        project.pages[0].elements = vec![text.clone()].into();
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        assert!(
            !bundle
                .files
                .keys()
                .any(|path| path.starts_with("assets/fonts/"))
        );
        assert!(!css.contains("@font-face"));
        assert!(rule_of(css, text.id).contains("font-family:system-ui,sans-serif;"));
    }

    #[test]
    fn font_lists_end_with_the_generic_that_suits_the_family() {
        assert_eq!(generic_fallback("Inter"), "sans-serif");
        assert_eq!(generic_fallback("Source Sans 3"), "sans-serif");
        assert_eq!(generic_fallback("Georgia, Times New Roman"), "serif");
        assert_eq!(generic_fallback("JetBrains Mono"), "monospace");
        assert_eq!(fallback_family_list("Inter"), "\"Inter\",sans-serif");
        assert_eq!(
            fallback_family_list("Georgia, Times New Roman"),
            "\"Georgia\",\"Times New Roman\",serif"
        );
        assert_eq!(fallback_family_list("monospace"), "monospace");
        assert_eq!(fallback_family_list("system-ui"), "system-ui,sans-serif");
    }

    #[test]
    fn project_text_styles_publish_the_embedded_face_too() {
        let mut project = project();
        let style = crate::model::TextStyle {
            id: Uuid::new_v4(),
            name: "Display".into(),
            font_family: "Desegnos nonexistent font 987654".into(),
            size: 32.0,
            weight: 700,
            line_height: 1.2,
            letter_spacing: 0.0,
            italic: true,
        };
        project.styles.text.push(style.clone());
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        assert!(css.contains(&format!(
            "--text-{}-font-family:\"Desegnos Archivo\",sans-serif;",
            style.id
        )));
        assert!(bundle.files.contains_key("assets/fonts/archivo.ttf"));
        assert_generic_font_fallbacks(css);
    }

    #[test]
    fn text_controls_use_stored_alignment_and_decoration() {
        for kind in [ElementKind::Button, ElementKind::Link, ElementKind::Text] {
            for (align, justify) in [
                (TextAlign::Left, "flex-start"),
                (TextAlign::Center, "center"),
                (TextAlign::Right, "flex-end"),
            ] {
                for (decoration, css_decoration) in [
                    (None, "none"),
                    (
                        Some(crate::elements::TextDecoration::Underline),
                        "underline",
                    ),
                    (
                        Some(crate::elements::TextDecoration::LineThrough),
                        "line-through",
                    ),
                ] {
                    let mut project = project();
                    let mut control = element(kind.clone());
                    control.text = "GET TICKETS".into();
                    control.style.text_style.align = align;
                    control.style.text_style.decoration = decoration;
                    project.pages[0].elements = vec![control.clone()].into();
                    let bundle = direct_export_bundle(&project, &[]).unwrap();
                    let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
                    let rule = rule_of(css, control.id);
                    assert!(
                        rule.contains(&format!("text-decoration:{css_decoration};")),
                        "{rule}"
                    );
                    if !matches!(kind, ElementKind::Text) {
                        assert!(rule.contains("display:flex;"), "{rule}");
                        assert!(rule.contains("align-items:center;"), "{rule}");
                        assert!(
                            rule.contains(&format!("justify-content:{justify};")),
                            "{rule}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn an_export_without_behaviours_writes_no_script_and_no_behaviour_file() {
        let mut project = project();
        let mut text = element(ElementKind::Text);
        text.text = "Hello".into();
        project.pages[0].elements = vec![text].into();
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        assert!(!bundle.files.contains_key(BEHAVIOURS_FILE));
        let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
        assert!(!html.contains(BEHAVIOURS_FILE), "{html}");
        assert!(!html.contains("<script"), "{html}");
    }

    #[test]
    fn standalone_face_passes_plain_fonts_through_and_rewrites_a_collection() {
        let font = resolve_font("Archivo", 400, false);
        assert_eq!(
            crate::text_layout::standalone_face(&font.bytes, font.index).unwrap(),
            font.bytes.as_slice()
        );
        let mut collection = Vec::new();
        collection.extend_from_slice(b"ttcf");
        collection.extend_from_slice(&1u32.to_be_bytes());
        collection.extend_from_slice(&1u32.to_be_bytes());
        collection.extend_from_slice(&16u32.to_be_bytes());
        collection.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        collection.extend_from_slice(&1u16.to_be_bytes());
        collection.extend_from_slice(&[0u8; 6]);
        collection.extend_from_slice(b"cmap");
        collection.extend_from_slice(&0u32.to_be_bytes());
        collection.extend_from_slice(&28u32.to_be_bytes());
        collection.extend_from_slice(&4u32.to_be_bytes());
        collection.extend_from_slice(b"data");
        let face = crate::text_layout::standalone_face(&collection, 0).unwrap();
        assert_eq!(&face[..4], &0x0001_0000u32.to_be_bytes());
        assert_eq!(&face[20..24], &56u32.to_be_bytes());
        assert_eq!(
            &face[face.len() - collection.len()..],
            collection.as_slice()
        );
        assert!(crate::text_layout::standalone_face(&collection[..12], 0).is_none());
    }

    #[test]
    fn deterministic_color_scheme_and_background_follow_luminance() {
        let mut project = project();
        for (background, scheme) in [
            ("#ffffff", "light"),
            ("#f7f7f5", "light"),
            ("#e9e9e9", "light"),
            ("#1f1f1f", "dark"),
            ("#121212", "dark"),
            ("#000000", "dark"),
            ("#fff", "light"),
        ] {
            project.pages[0].background = background.into();
            let bundle = direct_export_bundle(&project, &[]).unwrap();
            let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
            let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
            assert!(css.contains(&format!(":root{{color-scheme:{scheme};}}")));
            assert!(css.contains(&format!("background:{background};")));
            assert!(html.contains(&format!(
                "<meta name=\"color-scheme\" content=\"{scheme}\">"
            )));
        }
    }

    #[test]
    fn parsed_ai_color_scheme_overrides_luminance_and_invalid_values_fall_back() {
        let mut project = project();
        for background in ["#ffffff", "#121212"] {
            project.pages[0].background = background.into();
            let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
            assert!(plan.markdown.contains("background and content colours"));
            for (field, expected) in [
                ("light", "light"),
                ("dark", "dark"),
                ("invalid", project.pages[0].color_scheme()),
            ] {
                let json = serde_json::json!({
                    "jobId": plan.job_id, "requirementsSha256": plan.sha256, "summary": "Checked colours",
                    "pages": [{"pageId": project.pages[0].id, "colorScheme": field}],
                    "shared": {"css": "", "js": ""}, "pointers": [],
                });
                let reply = parse_export_reply(&plan, &json.to_string()).unwrap();
                let bundle = ai_export_bundle(&project, &plan, &reply).unwrap();
                let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
                let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
                assert!(css.contains(&format!("color-scheme:{expected};")));
                assert!(html.contains(&format!("name=\"color-scheme\" content=\"{expected}\"")));
            }
        }
    }

    #[test]
    fn sizing_rules_emit_fill_flex_limits_and_style_variables() {
        let mut child = element(ElementKind::Box);
        child.style.sizing.width = crate::elements::SizingMode::Fill;
        child.style.sizing.height = crate::elements::SizingMode::Fit;
        child.style.sizing.min_width = Some(20.0);
        let colour = Uuid::new_v4();
        child.style.references.fill = Some(colour);
        let layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.0,
            padding: 0.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        let mut fonts = Fonts::default();
        let mut output = BTreeMap::new();
        rules(&[child.clone()], &layout, &mut fonts, &mut output);
        let css = output[&child.id].block();
        assert!(css.contains("flex:1 1 0;"));
        assert!(css.contains("height:auto;"));
        assert!(css.contains("min-width:calc(20 * var(--desegnos-unit));"));
        assert!(css.contains(&format!("background:var(--colour-{colour});")));
        output.clear();
        rules(
            &[child.clone()],
            &ElementLayout::Free,
            &mut fonts,
            &mut output,
        );
        assert!(output[&child.id].block().contains("width:calc(100% -"));
    }

    #[test]
    fn stack_and_grid_padding_uses_each_named_side() {
        let mut child = element(ElementKind::Box);
        child.layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.0,
            padding: 0.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        child.style.padding = Some(crate::elements::ElementPadding {
            top: 4.0,
            right: 8.0,
            bottom: 12.0,
            left: 16.0,
        });
        let mut fonts = Fonts::default();
        let mut output = BTreeMap::new();
        rules(
            &[child.clone()],
            &ElementLayout::Free,
            &mut fonts,
            &mut output,
        );
        let css = output[&child.id].block();
        assert!(css.contains(&format!(
            "padding:{} {} {} {};",
            length(4.0),
            length(8.0),
            length(12.0),
            length(16.0)
        )));
        child.style.padding = None;
        child.layout = ElementLayout::Grid {
            columns: 2,
            gap: 4.0,
            padding: 6.0,
        };
        output.clear();
        rules(
            &[child.clone()],
            &ElementLayout::Free,
            &mut fonts,
            &mut output,
        );
        assert!(
            output[&child.id]
                .block()
                .contains(&format!("padding:{0} {0} {0} {0};", length(6.0)))
        );
    }

    #[test]
    fn linked_size_text_css_never_clips_to_measured_boxes() {
        let mut project = dense_project(0);
        let mut text = element(ElementKind::Text);
        text.text = "Welcome to Nightfall".into();
        text.style.sizing.width = crate::elements::SizingMode::Fit;
        text.style.sizing.height = crate::elements::SizingMode::Fit;
        for size in project.pages[0].sizes.iter().skip(1) {
            let mut style = text.style.clone();
            style.sizing.width = crate::elements::SizingMode::Fixed;
            style.sizing.height = crate::elements::SizingMode::Fixed;
            text.overrides.insert(
                size.id,
                ElementOverride {
                    rect: Some(Rect {
                        x: 20.0,
                        y: 40.0,
                        width: 185.0,
                        height: 29.0,
                    }),
                    style: Some(style),
                    automatic: true,
                    ..Default::default()
                },
            );
        }
        project.pages[0].elements = vec![text.clone()].into();
        for size in &project.pages[0].sizes {
            let resolved = crate::elements::resolve_for_size(&project, &project.pages[0], size.id);
            let css =
                declarations(&resolved[0], &ElementLayout::Free, &mut Fonts::default()).block();
            assert!(css.contains("width:max-content;height:auto;"), "{css}");
            assert!(!css.contains("overflow:hidden;"), "{css}");
            assert!(!css.contains("height:calc("), "{css}");
        }
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        let selector = format!(".{}{{", class(text.id));
        for rule in css.lines().filter(|line| line.starts_with(&selector)) {
            assert!(!rule.contains("overflow:hidden;"), "{rule}");
            assert!(!rule.contains("height:calc("), "{rule}");
        }
        assert!(rule_of(css, text.id).contains("width:max-content;height:auto;"));

        text.kind = ElementKind::Button;
        text.style.sizing.width = crate::elements::SizingMode::Fixed;
        text.style.sizing.height = crate::elements::SizingMode::Fixed;
        let css = declarations(&text, &ElementLayout::Free, &mut Fonts::default()).block();
        assert!(css.contains(&format!("width:{};", length(text.rect.width))));
        assert!(css.contains(&format!("height:{};", length(text.rect.height))));
        assert!(css.contains("overflow:hidden;"));
    }

    #[test]
    fn fit_text_css_caps_width_at_the_container_edge() {
        let mut element = crate::element_edit::empty_element(
            ElementKind::Text,
            Rect {
                x: 104.0,
                y: 0.0,
                width: 800.0,
                height: 60.0,
            },
        );
        element.style.sizing.width = crate::elements::SizingMode::Fit;
        element.style.sizing.height = crate::elements::SizingMode::Fit;
        let mut fonts = Fonts::default();
        let css = declarations(&element, &ElementLayout::Free, &mut fonts).block();
        assert!(css.contains("width:max-content;"));
        assert!(css.contains("height:auto;"));
        assert!(
            css.contains(&format!(
                "max-width:max(0px, calc(100% - {}));",
                length(104.0)
            )),
            "{css}"
        );
        element.style.sizing.max_width = Some(200.0);
        let css = declarations(&element, &ElementLayout::Free, &mut fonts).block();
        assert!(
            css.contains(&format!(
                "max-width:min({}, max(0px, calc(100% - {})));",
                length(200.0),
                length(104.0)
            )),
            "{css}"
        );
        let parent = ElementLayout::Stack {
            direction: StackDirection::Column,
            gap: 0.0,
            padding: 20.0,
            align: crate::elements::StackAlign::Start,
            justify: crate::elements::StackJustify::Start,
            wrap: false,
        };
        let css = declarations(&element, &parent, &mut fonts).block();
        assert!(
            css.contains(&format!("max-width:min({}, 100%);", length(200.0))),
            "{css}"
        );
        element.style.sizing.width = crate::elements::SizingMode::Fixed;
        let css = declarations(&element, &ElementLayout::Free, &mut fonts).block();
        assert!(css.contains("width:max-content;"));
        assert!(css.contains(&format!(
            "max-width:min({}, max(0px, calc(100% - {})));",
            length(200.0),
            length(104.0)
        )));
    }

    #[test]
    fn each_breakpoint_uses_its_own_pixel_space() {
        let mut project = project();
        let base = project.pages[0].base_size().width;
        add_size(&mut project, "Phone", 390, 844, BoundaryKind::Page, 1000.0, 0.0);
        let css = exported_css(&project);
        assert!(css.contains("100cqw / 390"), "{css}");
        assert!(css.contains(&format!("100cqw / {base}")), "{css}");
    }

    #[test]
    fn breakpoints_restore_values_that_match_the_smallest_size() {
        let mut project = project();
        add_size(&mut project, "Phone", 390, 600, BoundaryKind::Page, 1000.0, 0.0);
        add_size(&mut project, "Tablet", 600, 900, BoundaryKind::Page, 1500.0, 0.0);
        let css = exported_css(&project);
        let desktop = css.split("@media (min-width:800px)").nth(1).unwrap();
        assert!(
            desktop.contains("height:calc(600 * var(--desegnos-unit))"),
            "{desktop}"
        );
    }

    #[test]
    fn codegen_covers_kinds_layouts_and_size_overrides_deterministically() {
        let mut project = project();
        let kinds = vec![
            ElementKind::Box,
            ElementKind::Group,
            ElementKind::Text,
            ElementKind::Ellipse,
            ElementKind::Line,
            ElementKind::Image,
            ElementKind::Button,
            ElementKind::Link,
            ElementKind::Input {
                input_type: InputType::Email,
            },
            ElementKind::Textarea,
            ElementKind::Select {
                options: vec!["A & B".into()],
            },
            ElementKind::Checkbox,
            ElementKind::Radio,
            ElementKind::Video,
            ElementKind::Audio,
            ElementKind::Embed,
            ElementKind::Code {
                language: "html".into(),
                source: "<script>example</script>".into(),
            },
        ];
        let mut elements: Vec<_> = kinds.into_iter().map(element).collect();
        for e in &mut elements {
            e.text = "<Hello & world>".into();
        }
        elements[0].layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.0,
            padding: 12.0,
            align: StackAlign::Center,
            justify: StackJustify::SpaceBetween,
            wrap: true,
        };
        elements[0].children.push(element(ElementKind::Button));
        elements[1].layout = ElementLayout::Grid {
            columns: 2,
            gap: 4.0,
            padding: 6.0,
        };
        elements[1].children.push(element(ElementKind::Text));
        elements[2].rect.width = 0.0;
        elements[2].rect.height = 0.0;
        elements[7].url = Some("/".into());
        elements[2].rotation = 15.0;
        elements[2].style.opacity = 0.5;
        elements[2].style.shadow.color = Some("#123456".into());
        let phone = Uuid::new_v4();
        elements[2].overrides.insert(
            phone,
            ElementOverride {
                rect: Some(Rect {
                    x: 8.0,
                    y: 16.0,
                    width: 100.0,
                    height: 30.0,
                }),
                ..Default::default()
            },
        );
        elements[3].overrides.insert(
            phone,
            ElementOverride {
                hidden: true,
                ..Default::default()
            },
        );
        project.pages[0].elements = elements.into();
        project.pages[0].sizes.push(PageSize {
            id: phone,
            label: "Phone".into(),
            width: 390,
            height: 844,
            kind: BoundaryKind::Screen,
            x: 1000.0,
            y: 0.0,
            elements: Default::default(),
            code: None,
        });
        let one = direct_export_bundle(&project, &[]).unwrap();
        let two = direct_export_bundle(&project, &[]).unwrap();
        assert_eq!(one.files, two.files);
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            0
        );
        let html = std::str::from_utf8(&one.files["index.html"]).unwrap();
        let css = std::str::from_utf8(&one.files["index.css"]).unwrap();
        assert!(html.contains("&lt;Hello &amp; world&gt;"));
        assert!(html.contains("type=\"email\""));
        let resolved = resolve_font("system-ui", 400, false);
        let expected = if resolved.bundled {
            "font-family:\"Desegnos Archivo\",sans-serif;"
        } else {
            "font-family:system-ui,sans-serif;"
        };
        assert!(css.contains(expected), "missing {expected}");
        assert_generic_font_fallbacks(css);
        assert!(css.contains("width:max-content;height:auto;"));
        assert!(html.contains("href=\"index.html\""));
        assert!(html.contains("<line x1=\"0\" y1=\"20\""));
        assert!(html.contains("<option>A &amp; B</option>"));
        assert!(html.contains("&lt;script&gt;example&lt;/script&gt;"));
        for rule in [
            "position:absolute",
            "position:relative",
            "display:flex",
            "display:grid",
            "grid-template-columns:repeat(2",
            "@media (min-width:800px)",
            "100cqw / 390",
            "rotate(15deg)",
            "opacity:0.5",
            "display:none",
            "overflow:auto",
        ] {
            assert!(css.contains(rule), "missing {rule}");
        }
        lightningcss::stylesheet::StyleSheet::parse(css, Default::default()).unwrap();
    }

    #[test]
    fn behaviour_reuse_survives_text_edits_and_invalidates_only_changed_intent() {
        let mut project = project();
        let source = element(ElementKind::Button);
        let source_id = source.id;
        let target = element(ElementKind::Box);
        let target_id = target.id;
        project.pages[0].elements = vec![source, target].into();
        let page_id = project.pages[0].id;
        for comment in ["Toggle target", "Focus target"] {
            project.pointers.push(Pointer {
                id: Uuid::new_v4(),
                kind: PointerKind::Change,
                from: PointerSource::Element {
                    page_id,
                    element_id: source_id,
                    size_id: None,
                },
                to: PointerTarget::Element {
                    page_id,
                    element_id: target_id,
                    size_id: None,
                },
                comment: comment.into(),
                wiring: None,
                play: None,
                play_comment: String::new(),
            });
        }
        let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
        let reply = ExportReply { job_id: plan.job_id, requirements_sha256: plan.sha256.clone(), summary: "Wired".into(), pages: vec![],
            shared: ExportReplyShared { css: String::new(), js: plan.pointers.iter().map(|p| format!("/* desegnos-pointer:{} */\nconst hook = document.body; console.log('a  b', hook);\n/* /desegnos-pointer:{} */\n", p.id, p.id)).collect() },
            pointers: plan.pointers.iter().map(|p| ExportReplyPointer { pointer_id: p.id, implemented: true }).collect() };
        let initial = ai_export_bundle(&project, &plan, &reply).unwrap();
        assert_eq!(initial.pointers.len(), 2);
        assert!(
            std::str::from_utf8(&initial.files["index.html"])
                .unwrap()
                .contains(&format!(
                    "<script src=\"{BEHAVIOURS_FILE}\" defer></script>"
                ))
        );
        assert!(initial.files.contains_key(BEHAVIOURS_FILE));
        let mut html_edit = initial.files.clone();
        let html = std::str::from_utf8(&html_edit["index.html"])
            .unwrap()
            .replace("type=\"button\"", "type=\"reset\"");
        html_edit.insert("index.html".into(), html.into_bytes());
        for id in initial.pointers.keys() {
            assert_ne!(
                pointer_fingerprints(&initial.files)[id],
                pointer_fingerprints(&html_edit)[id]
            );
        }

        project.last_export = Some(ExportRecord {
            id: Uuid::new_v4(),
            project_id: project.id,
            version: 1,
            destination: "/tmp/export".into(),
            exported_at: "now".into(),
            pages: initial.pages.clone(),
            pointers: initial.pointers.clone(),
            behaviours: initial.behaviours.clone(),
        });
        let record = project.last_export.as_ref().unwrap();
        let mut another_run = record.clone();
        another_run.id = Uuid::new_v4();
        another_run.version += 1;
        another_run.destination = "/tmp/elsewhere".into();
        another_run.exported_at = "later".into();
        assert_eq!(export_manifest(record), export_manifest(&another_run));
        let encoded = serde_json::to_vec(&project).unwrap();
        project = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .request_count,
            0
        );
        let cached_plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
        assert_eq!(reused_export_behaviour_count(&project, &cached_plan), 2);
        project.pages[0].elements[0].text = "New label".into();
        let reused = direct_export_bundle(&project, &[]).unwrap();
        assert_ne!(initial.files["index.html"], reused.files["index.html"]);
        assert_eq!(initial.files["index.css"], reused.files["index.css"]);
        assert_eq!(
            initial.files[BEHAVIOURS_FILE],
            reused.files[BEHAVIOURS_FILE]
        );
        assert!(
            std::str::from_utf8(&reused.files[BEHAVIOURS_FILE])
                .unwrap()
                .contains("'a  b'")
        );
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .pointers
                .len(),
            0
        );
        project.pointers[0].comment = "Hide target".into();
        let changed = plan_export(&project, &[], Uuid::new_v4()).unwrap();
        assert_eq!(changed.pointers.len(), 1);
        assert_eq!(reused_export_behaviour_count(&project, &changed), 1);
        assert_eq!(changed.pointers[0].id, project.pointers[0].id);
        project.pages[0].elements[1]
            .children
            .push(element(ElementKind::Text));
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .pointers
                .len(),
            2
        );
        project.pointers[0].kind = PointerKind::Reference;
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .pointers
                .len(),
            1
        );
        let mut edited = reused.files.clone();
        edited.insert(BEHAVIOURS_FILE.into(), b"// hand edit".to_vec());
        assert_ne!(
            pointer_fingerprints(&reused.files),
            pointer_fingerprints(&edited)
        );
    }

    #[test]
    fn an_embed_frames_a_project_page_file_with_scripts_and_never_the_page_itself() {
        let mut project = project();
        project.schema_version = crate::model::SCHEMA_VERSION;
        let mut project = project
            .apply(
                project.revision,
                crate::commands::Command::AddCanvasPage {
                    name: "About".into(),
                    path: "/about".into(),
                    size: PageSize {
                        id: Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: BoundaryKind::Page,
                        x: 0.0,
                        y: 1000.0,
                        elements: Default::default(),
                        code: None,
                    },
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        project.schema_version = crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION;
        let mut own = element(ElementKind::Embed);
        own.url = Some("/about".into());
        let mut external = element(ElementKind::Embed);
        external.url = Some("https://example.test/map".into());
        let mut itself = element(ElementKind::Embed);
        itself.url = Some(project.pages[0].path.clone());
        project.pages[0].elements = vec![own.clone(), external.clone(), itself.clone()].into();
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
        assert!(
            html.contains(&format!(
                "data-desegnos-id=\"{}\" sandbox=\"allow-scripts\" title=\"\" data-desegnos-embed-page=\"",
                own.id
            )),
            "{html}"
        );
        assert!(
            html.contains("data-desegnos-embed-src=\"about.html\""),
            "{html}"
        );
        assert!(html.contains("__desegnosEmbed"), "{html}");
        assert!(
            html.contains(&format!(
                "data-desegnos-id=\"{}\" sandbox=\"\" title=\"\" src=\"https://example.test/map\"",
                external.id
            )),
            "{html}"
        );
        assert!(
            html.contains(&format!(
                "data-desegnos-id=\"{}\" sandbox=\"\" title=\"\"",
                itself.id
            )),
            "{html}"
        );
        assert!(!html.contains("src=\"/\""), "{html}");
        assert!(!html.contains("allow-same-origin"), "{html}");
    }

    #[test]
    fn text_alignment_and_vertical_position_keep_box_dimensions_and_flex_justify() {
        let mut el = crate::empty_element(
            ElementKind::Text,
            Rect {
                x: 40.,
                y: 80.,
                width: 320.,
                height: 120.,
            },
        );
        el.text = "Centered".into();
        el.style.text_style.align = TextAlign::Center;
        el.style.text_style.vertical_align = crate::elements::VerticalAlign::Middle;

        let mut fonts = Fonts::default();
        let css = declarations(&el, &ElementLayout::Free, &mut fonts);
        let map: BTreeMap<&str, &str> = css
            .entries
            .iter()
            .map(|(k, v, _)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(map.get("width"), Some(&length(320.).as_str()));
        assert_eq!(map.get("height"), Some(&length(120.).as_str()));
        assert_eq!(map.get("display"), Some(&"flex"));
        assert_eq!(map.get("flex-direction"), Some(&"column"));
        assert_eq!(map.get("justify-content"), Some(&"center"));
        assert_eq!(map.get("text-align"), Some(&"center"));
    }
}
