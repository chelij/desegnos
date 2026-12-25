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
    system_only: bool,
    bind_pinned_tints: bool,
}

impl Fonts {
    fn family(&mut self, family: &str, weight: u16, italic: bool) -> String {
        if self.system_only {
            return fallback_family_list(family);
        }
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

pub(crate) fn length(value: f64) -> String {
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

fn slugify_class(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 32 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty()
        || out.as_bytes()[0].is_ascii_digit()
        || out.starts_with("d-")
        || out.starts_with("desegnos-")
    {
        if out.is_empty() {
            "layer".to_owned()
        } else {
            format!("el-{out}")
        }
    } else {
        out
    }
}

fn kind_slug(kind: &ElementKind) -> &'static str {
    use ElementKind::*;
    match kind {
        Box => "box",
        Text => "text",
        Image => "image",
        Button => "button",
        Link => "link",
        Input { .. } => "input",
        Textarea => "textarea",
        Select { .. } => "select",
        Checkbox => "checkbox",
        Radio => "radio",
        Ellipse => "ellipse",
        Line => "line",
        Path { .. } => "shape",
        Group => "group",
        Video => "video",
        Audio => "audio",
        Embed => "embed",
        Code { .. } => "code",
    }
}

fn element_base_slug(element: &Element) -> String {
    if let Some(name) = element
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return slugify_class(name);
    }
    kind_slug(&element.kind).to_owned()
}

pub(crate) fn build_class_names(
    elements: &[Element],
    reserved: &std::collections::HashSet<String>,
) -> BTreeMap<Uuid, String> {
    let mut used = reserved.clone();
    for fixed in ["desegnos-viewport", "desegnos-page", "desegnos-model-layer"] {
        used.insert(fixed.to_owned());
    }
    let mut map = BTreeMap::new();
    fn visit(
        elements: &[Element],
        used: &mut std::collections::HashSet<String>,
        map: &mut BTreeMap<Uuid, String>,
    ) {
        for element in elements {
            let base = element_base_slug(element);
            let chosen = if used.insert(base.clone()) {
                base
            } else {
                let mut n = 2usize;
                loop {
                    let candidate = format!("{base}-{n}");
                    if used.insert(candidate.clone()) {
                        break candidate;
                    }
                    n += 1;
                }
            };
            map.insert(element.id, chosen);
            visit(&element.children, used, map);
        }
    }
    visit(elements, &mut used, &mut map);
    map
}

fn class_for(id: Uuid, names: &BTreeMap<Uuid, String>) -> String {
    names.get(&id).cloned().unwrap_or_else(|| class(id))
}

fn is_css_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80 || b == b'\\'
}

fn skip_css_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
        i += 1;
    }
    (i + 2).min(bytes.len())
}

fn skip_css_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
        } else if bytes[i] == quote {
            i += 1;
            break;
        } else {
            i += 1;
        }
    }
    i
}

fn parse_css_ident_unescaped(css: &str, mut i: usize) -> (String, bool, usize) {
    let bytes = css.as_bytes();
    let mut unescaped = String::new();
    let mut had_escape = false;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            had_escape = true;
            i += 1;
            if i >= bytes.len() {
                break;
            }
            if bytes[i].is_ascii_hexdigit() {
                let hex_start = i;
                let mut hex_len = 0usize;
                while i < bytes.len() && hex_len < 6 && bytes[i].is_ascii_hexdigit() {
                    i += 1;
                    hex_len += 1;
                }
                if let Ok(code) = u32::from_str_radix(&css[hex_start..i], 16) {
                    unescaped.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                }
                // CSS Syntax Level 3: optional single whitespace after hex escape.
                if i < bytes.len() {
                    if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                        i += 2;
                    } else if matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
                        i += 1;
                    }
                }
            } else if !matches!(bytes[i], b'\n' | b'\r' | b'\x0c') {
                if let Some(ch) = css[i..].chars().next() {
                    unescaped.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            } else {
                break;
            }
        } else if bytes[i].is_ascii_alphanumeric()
            || bytes[i] == b'-'
            || bytes[i] == b'_'
            || bytes[i] >= 0x80
        {
            if let Some(ch) = css[i..].chars().next() {
                unescaped.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    (unescaped, had_escape, i)
}

fn collect_unrenamable_css_classes(
    css: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    include_plain_classes: bool,
    skip: &mut std::collections::HashSet<String>,
) {
    if replacements.is_empty() || css.is_empty() {
        return;
    }
    let bytes = css.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i = skip_css_comment(bytes, i);
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            i = skip_css_string(bytes, i);
            continue;
        }
        if bytes[i] == b'[' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let attr_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'=' | b'~' | b'|' | b'^' | b'$' | b'*' | b']')
            {
                i += 1;
            }
            let is_class_attr = bytes[attr_start..i].eq_ignore_ascii_case(b"class");
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut op: &[u8] = b"";
            if i < bytes.len() {
                if bytes[i] == b'=' {
                    op = b"=";
                    i += 1;
                } else if i + 1 < bytes.len()
                    && bytes[i + 1] == b'='
                    && matches!(bytes[i], b'~' | b'|' | b'^' | b'$' | b'*')
                {
                    op = &bytes[i..i + 2];
                    i += 2;
                }
            }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut val = String::new();
            if !op.is_empty() && i < bytes.len() {
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' && i + 1 < bytes.len() {
                            let (part, _, next_i) = parse_css_ident_unescaped(css, i);
                            val.push_str(&part);
                            i = next_i;
                        } else if bytes[i] == quote {
                            i += 1;
                            break;
                        } else if let Some(ch) = css[i..].chars().next() {
                            val.push(ch);
                            i += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                } else {
                    let (parsed, _, next_i) = parse_css_ident_unescaped(css, i);
                    val = parsed;
                    i = next_i;
                }
            }
            let mut case_insensitive = false;
            while i < bytes.len() && bytes[i] != b']' {
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    i = skip_css_string(bytes, i);
                } else if matches!(bytes[i], b'i' | b'I')
                    && (i == 0 || bytes[i - 1].is_ascii_whitespace())
                    && (i + 1 == bytes.len()
                        || bytes[i + 1].is_ascii_whitespace()
                        || bytes[i + 1] == b']')
                {
                    case_insensitive = true;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            if i < bytes.len() && bytes[i] == b']' {
                i += 1;
            }
            if is_class_attr && !op.is_empty() && !val.is_empty() {
                let is_generated_prefix_reset = !include_plain_classes && op == b"^=" && val == "d-";
                if !is_generated_prefix_reset {
                    let needle_lower = if case_insensitive {
                        val.to_ascii_lowercase()
                    } else {
                        String::new()
                    };
                    if op == b"=" || op == b"~=" {
                        for tok in val.split_whitespace() {
                            let lookup = if case_insensitive {
                                tok.to_ascii_lowercase()
                            } else {
                                tok.to_owned()
                            };
                            if replacements.contains_key(lookup.as_str()) {
                                skip.insert(lookup);
                            }
                        }
                    } else if val.len() == 34
                        && val.as_bytes().starts_with(b"d-")
                        && !case_insensitive
                        && replacements.contains_key(val.as_str())
                    {
                        skip.insert(val);
                    } else {
                        let cmp_val = if case_insensitive {
                            needle_lower.as_str()
                        } else {
                            val.as_str()
                        };
                        for &old in replacements.keys() {
                            let matched = match op {
                                b"*=" => old.contains(cmp_val),
                                b"^=" => old.starts_with(cmp_val),
                                b"$=" => old.ends_with(cmp_val),
                                b"|=" => {
                                    old == cmp_val
                                        || (old.starts_with(cmp_val)
                                            && old.as_bytes().get(cmp_val.len()) == Some(&b'-'))
                                }
                                _ => false,
                            };
                            if matched {
                                skip.insert(old.to_owned());
                            }
                        }
                    }
                }
            }
            continue;
        }
        if bytes[i] == b'.' && (i == 0 || bytes[i - 1] != b'\\') {
            let (unescaped, had_escape, next_i) = parse_css_ident_unescaped(css, i + 1);
            if (had_escape || include_plain_classes) && replacements.contains_key(unescaped.as_str())
            {
                skip.insert(unescaped);
            }
            i = next_i;
            continue;
        }
        i += 1;
    }
}

fn collect_unrenamable_html_embedded_classes(
    html: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    skip: &mut std::collections::HashSet<String>,
) {
    if replacements.is_empty() || html.is_empty() {
        return;
    }
    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let tag_start = i + 1;
        i += 2;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let tag_bytes = &bytes[tag_start..i];
        let is_style = tag_bytes.eq_ignore_ascii_case(b"style");
        let is_script = tag_bytes.eq_ignore_ascii_case(b"script");
        // Advance to end of opening tag, respecting quoted attribute values.
        while i < bytes.len() {
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            } else if bytes[i] == b'>' {
                i += 1;
                break;
            } else {
                i += 1;
            }
        }
        if !is_style && !is_script {
            continue;
        }
        let body_start = i;
        let needle: &[u8] = if is_script { b"</script" } else { b"</style" };
        while i < bytes.len() {
            if bytes[i] == b'<'
                && i + needle.len() <= bytes.len()
                && bytes[i..i + needle.len()].eq_ignore_ascii_case(needle)
            {
                break;
            }
            i += 1;
        }
        let body = &html[body_start..i];
        if is_style {
            collect_unrenamable_css_classes(body, replacements, true, skip);
        } else {
            let b = body.as_bytes();
            let mut p = 0usize;
            while p + 34 <= b.len() {
                if b[p] == b'd'
                    && b[p + 1] == b'-'
                    && b[p + 2..p + 34].iter().all(u8::is_ascii_hexdigit)
                    && (p == 0 || !is_css_ident_cont(b[p - 1]))
                    && (p + 34 == b.len() || !is_css_ident_cont(b[p + 34]))
                {
                    let tok = &body[p..p + 34];
                    if replacements.contains_key(tok) {
                        skip.insert(tok.to_owned());
                    }
                    p += 34;
                } else {
                    p += 1;
                }
            }
        }
    }
}

fn collect_d_tokens_in_slice(
    src: &str,
    start: usize,
    end: usize,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    out: &mut std::collections::HashSet<String>,
) {
    let bytes = src.as_bytes();
    let mut i = start;
    while i + 34 <= end {
        if bytes[i] == b'd'
            && bytes[i + 1] == b'-'
            && (i == start || !is_css_ident_cont(bytes[i - 1]))
            && bytes[i + 2..i + 34].iter().all(u8::is_ascii_hexdigit)
            && (i + 34 == end || !is_css_ident_cont(bytes[i + 34]))
        {
            let is_selector_like = i > start && bytes[i - 1] == b'.';
            let is_standalone_class = (i == start || bytes[i - 1].is_ascii_whitespace())
                && (i + 34 == end || bytes[i + 34].is_ascii_whitespace());
            if is_selector_like || is_standalone_class {
                let token = &src[i..i + 34];
                if replacements.contains_key(token) {
                    out.insert(token.to_owned());
                }
            }
            i += 34;
            continue;
        }
        i += 1;
    }
}

/// Returns `true` when `slice` ends with a standalone `d-` prefix (e.g. `".d-"`, `"d-"`,
/// `"button.d-"`, `" d-"`), indicating JS is constructing a generated `d-<32hex>` class
/// name or selector dynamically at runtime.
fn ends_with_dynamic_d_prefix(slice: &[u8]) -> bool {
    if !slice.ends_with(b"d-") {
        return false;
    }
    if slice.len() == 2 {
        return true;
    }
    let prev = slice[slice.len() - 3];
    !prev.is_ascii_alphanumeric() && prev != b'_' && prev != b'-'
}

/// Collects generated `d-<32hex>` classes referenced in JS outside direct, traceable DOM
/// selector/class API calls (for example `const sel = '.d-...'; document.querySelector(sel);`
/// or template literals). Skipping those classes keeps HTML, CSS, and JS in sync without
/// rewriting arbitrary strings or page copy.
fn collect_unrenamable_js_classes(
    js: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    out: &mut std::collections::HashSet<String>,
) {
    if replacements.is_empty() || js.is_empty() {
        return;
    }
    let bytes = js.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote_pos = i;
            let quote = bytes[i];
            i += 1;
            let seg_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == quote {
                    break;
                } else {
                    i += 1;
                }
            }
            let seg_end = i;
            if ends_with_dynamic_d_prefix(&bytes[seg_start..seg_end]) {
                for &key in replacements.keys() {
                    out.insert(key.to_owned());
                }
                return;
            }
            if js_string_call_context(js, quote_pos) == JsStringContext::Other {
                collect_d_tokens_in_slice(js, seg_start, seg_end, replacements, out);
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'`' {
            i += 1;
            let seg_start = i;
            let mut chunk_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    if ends_with_dynamic_d_prefix(&bytes[chunk_start..i]) {
                        for &key in replacements.keys() {
                            out.insert(key.to_owned());
                        }
                        return;
                    }
                    i += 2;
                    let mut depth = 1usize;
                    while i < bytes.len() && depth > 0 {
                        match bytes[i] {
                            b'{' => depth += 1,
                            b'}' => depth -= 1,
                            b'\'' | b'"' => {
                                let q = bytes[i];
                                i += 1;
                                let inner_start = i;
                                while i < bytes.len() {
                                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                                        i += 2;
                                    } else if bytes[i] == q {
                                        break;
                                    } else {
                                        i += 1;
                                    }
                                }
                                if ends_with_dynamic_d_prefix(&bytes[inner_start..i]) {
                                    for &key in replacements.keys() {
                                        out.insert(key.to_owned());
                                    }
                                    return;
                                }
                            }
                            _ => {}
                        }
                        if i < bytes.len() {
                            i += 1;
                        }
                    }
                    chunk_start = i;
                } else if bytes[i] == b'`' {
                    break;
                } else {
                    i += 1;
                }
            }
            collect_d_tokens_in_slice(js, seg_start, i, replacements, out);
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
}

fn find_unrenamable_classes(
    html: &str,
    css: &str,
    js: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
) -> std::collections::HashSet<String> {
    let mut skip = std::collections::HashSet::new();
    collect_unrenamable_css_classes(css, replacements, false, &mut skip);
    collect_unrenamable_html_embedded_classes(html, replacements, &mut skip);
    collect_unrenamable_js_classes(js, replacements, &mut skip);
    skip
}

fn replace_html_class_tokens(
    html: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    replaced: &mut [bool],
) -> String {
    if replacements.is_empty() || html.is_empty() {
        return html.to_owned();
    }
    let bytes = html.as_bytes();
    let mut out: Option<String> = None;
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip HTML comments verbatim.
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let tag_start = i + 1;
        i += 2;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let tag_name = &html[tag_start..i];
        // Parse attributes inside opening tag.
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'>' {
                i += 1;
                break;
            }
            if bytes[i] == b'/' {
                i += 1;
                continue;
            }
            let attr_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && !matches!(bytes[i], b'=' | b'>' | b'/')
            {
                i += 1;
            }
            let attr_name = &html[attr_start..i];
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'=' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i >= bytes.len() {
                    break;
                }
                let (val_start, val_end) = if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    let end = i;
                    if i < bytes.len() {
                        i += 1;
                    }
                    (start, end)
                } else {
                    let start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    (start, i)
                };
                if attr_name.eq_ignore_ascii_case("class") {
                    let mut p = val_start;
                    while p < val_end {
                        while p < val_end && bytes[p].is_ascii_whitespace() {
                            p += 1;
                        }
                        let tok_start = p;
                        while p < val_end && !bytes[p].is_ascii_whitespace() {
                            p += 1;
                        }
                        let tok_end = p;
                        if tok_end - tok_start == 34
                            && bytes[tok_start] == b'd'
                            && bytes[tok_start + 1] == b'-'
                            && bytes[tok_start + 2..tok_end]
                                .iter()
                                .all(u8::is_ascii_hexdigit)
                        {
                            let token = &html[tok_start..tok_end];
                            if let Some(&(slot, semantic)) = replacements.get(token) {
                                let buf =
                                    out.get_or_insert_with(|| String::with_capacity(html.len()));
                                buf.push_str(&html[cursor..tok_start]);
                                buf.push_str(semantic);
                                cursor = tok_end;
                                replaced[slot] = true;
                            }
                        }
                    }
                }
            }
        }
        // Skip raw text bodies of <script> and <style> elements.
        if tag_name.eq_ignore_ascii_case("script") || tag_name.eq_ignore_ascii_case("style") {
            let needle: &[u8] = if tag_name.eq_ignore_ascii_case("script") {
                b"</script"
            } else {
                b"</style"
            };
            while i < bytes.len() {
                if bytes[i] == b'<'
                    && i + needle.len() <= bytes.len()
                    && bytes[i..i + needle.len()].eq_ignore_ascii_case(needle)
                {
                    break;
                }
                i += 1;
            }
        }
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&html[cursor..]);
            buf
        }
        None => html.to_owned(),
    }
}

fn replace_css_class_tokens(
    css: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    replaced: &mut [bool],
) -> String {
    if replacements.is_empty() || css.is_empty() {
        return css.to_owned();
    }
    let bytes = css.as_bytes();
    let mut out: Option<String> = None;
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == quote {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Skip url(...) values so filenames like url(d-<hex>.png) are never touched.
        if (bytes[i] == b'u' || bytes[i] == b'U')
            && i + 4 <= bytes.len()
            && bytes[i..i + 4].eq_ignore_ascii_case(b"url(")
            && (i == 0 || !is_css_ident_cont(bytes[i - 1]))
        {
            i += 4;
            while i < bytes.len() {
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                        } else if bytes[i] == quote {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                } else if bytes[i] == b')' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b'.' && (i == 0 || bytes[i - 1] != b'\\') {
            let start = i + 1;
            let end = start + 34;
            if end <= bytes.len()
                && bytes[start] == b'd'
                && bytes[start + 1] == b'-'
                && bytes[start + 2..end].iter().all(u8::is_ascii_hexdigit)
                && (end == bytes.len() || !is_css_ident_cont(bytes[end]))
            {
                let token = &css[start..end];
                if let Some(&(slot, semantic)) = replacements.get(token) {
                    let buf = out.get_or_insert_with(|| String::with_capacity(css.len()));
                    buf.push_str(&css[cursor..start]);
                    buf.push_str(semantic);
                    cursor = end;
                    replaced[slot] = true;
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&css[cursor..]);
            buf
        }
        None => css.to_owned(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsStringContext {
    SelectorCall,
    ClassNameCall,
    Other,
}

fn js_ident_before(bytes: &[u8], end: usize) -> Option<(usize, &str)> {
    let mut i = end;
    while i > 0 && bytes[i - 1].is_ascii_whitespace() {
        i -= 1;
    }
    let ident_end = i;
    while i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_' || bytes[i - 1] == b'$')
    {
        i -= 1;
    }
    if i == ident_end {
        return None;
    }
    std::str::from_utf8(&bytes[i..ident_end]).ok().map(|s| (i, s))
}

/// Inspects the token context immediately preceding a JS string literal at `quote_pos`.
/// Only returns `SelectorCall` or `ClassNameCall` when the literal is a direct argument
/// to a known DOM selector or `classList` / `getElementsByClassName` API call.
fn js_string_call_context(js: &str, quote_pos: usize) -> JsStringContext {
    let bytes = js.as_bytes();
    let mut i = quote_pos;
    // Walk backwards across whitespace and earlier simple arguments in the same call `(...)`.
    loop {
        while i > 0 && bytes[i - 1].is_ascii_whitespace() {
            i -= 1;
        }
        if i == 0 {
            return JsStringContext::Other;
        }
        if bytes[i - 1] == b'(' {
            i -= 1;
            break;
        }
        if bytes[i - 1] == b',' {
            // Skip backwards over preceding simple string/identifier argument.
            i -= 1;
            while i > 0 && bytes[i - 1].is_ascii_whitespace() {
                i -= 1;
            }
            if i == 0 {
                return JsStringContext::Other;
            }
            if bytes[i - 1] == b'\'' || bytes[i - 1] == b'"' {
                let q = bytes[i - 1];
                i -= 1;
                while i > 0 {
                    if bytes[i - 1] == q {
                        // Count preceding backslashes to distinguish escaped quote.
                        let mut bs = 0usize;
                        let mut k = i - 1;
                        while k > 0 && bytes[k - 1] == b'\\' {
                            bs += 1;
                            k -= 1;
                        }
                        i -= 1;
                        if bs % 2 == 0 {
                            break;
                        }
                    } else {
                        i -= 1;
                    }
                }
                continue;
            }
            return JsStringContext::Other;
        }
        return JsStringContext::Other;
    }
    let Some((callee_start, callee)) = js_ident_before(bytes, i) else {
        return JsStringContext::Other;
    };
    if matches!(callee, "querySelector" | "querySelectorAll" | "closest" | "matches") {
        return JsStringContext::SelectorCall;
    }
    if callee == "getElementsByClassName" {
        return JsStringContext::ClassNameCall;
    }
    if matches!(callee, "add" | "remove" | "toggle" | "contains" | "replace") {
        // Require `.classList.<method>(...)` so unrelated `.add(...)` / `.replace(...)` calls stay untouched.
        let mut p = callee_start;
        while p > 0 && bytes[p - 1].is_ascii_whitespace() {
            p -= 1;
        }
        if p > 0 && bytes[p - 1] == b'.' {
            p -= 1;
            if let Some((_, owner)) = js_ident_before(bytes, p)
                && owner == "classList"
            {
                return JsStringContext::ClassNameCall;
            }
        }
    }
    JsStringContext::Other
}

fn replace_js_literal_segment(
    js: &str,
    seg_start: usize,
    seg_end: usize,
    ctx: JsStringContext,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    replaced: &mut [bool],
    out: &mut Option<String>,
    cursor: &mut usize,
) {
    match ctx {
        JsStringContext::Other => return,
        JsStringContext::ClassNameCall => {
            let segment = &js[seg_start..seg_end];
            let trimmed = segment.trim();
            if trimmed.len() == 34
                && trimmed.starts_with("d-")
                && let Some(&(slot, semantic)) = replacements.get(trimmed)
            {
                let offset = segment.len() - segment.trim_start().len();
                let tok_start = seg_start + offset;
                let tok_end = tok_start + 34;
                let buf = out.get_or_insert_with(|| String::with_capacity(js.len()));
                buf.push_str(&js[*cursor..tok_start]);
                buf.push_str(semantic);
                *cursor = tok_end;
                replaced[slot] = true;
            }
            return;
        }
        JsStringContext::SelectorCall => {}
    }
    // Selector-like `.d-<32hex>` inside known selector call arguments (e.g. querySelector('.d-...')).
    let bytes = js.as_bytes();
    let mut i = seg_start;
    while i < seg_end {
        if bytes[i] == b'\\' && i + 1 < seg_end {
            i += 2;
            continue;
        }
        if bytes[i] == b'.' && (i == seg_start || (bytes[i - 1] != b'\\' && bytes[i - 1] != b'/')) {
            let start = i + 1;
            let end = start + 34;
            if end <= seg_end
                && bytes[start] == b'd'
                && bytes[start + 1] == b'-'
                && bytes[start + 2..end].iter().all(u8::is_ascii_hexdigit)
                && (end == seg_end || !is_css_ident_cont(bytes[end]))
            {
                let token = &js[start..end];
                if let Some(&(slot, semantic)) = replacements.get(token) {
                    let buf = out.get_or_insert_with(|| String::with_capacity(js.len()));
                    buf.push_str(&js[*cursor..start]);
                    buf.push_str(semantic);
                    *cursor = end;
                    replaced[slot] = true;
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn replace_js_string_tokens(
    js: &str,
    replacements: &std::collections::HashMap<&str, (usize, &str)>,
    replaced: &mut [bool],
) -> String {
    if replacements.is_empty() || js.is_empty() {
        return js.to_owned();
    }
    let bytes = js.as_bytes();
    let mut out: Option<String> = None;
    let mut cursor = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        // Skip line comments.
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Skip block comments.
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' {
            let quote_pos = i;
            let quote = bytes[i];
            i += 1;
            let seg_start = i;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == quote {
                    break;
                } else {
                    i += 1;
                }
            }
            let seg_end = i;
            let ctx = js_string_call_context(js, quote_pos);
            if ctx != JsStringContext::Other {
                replace_js_literal_segment(
                    js,
                    seg_start,
                    seg_end,
                    ctx,
                    replacements,
                    replaced,
                    &mut out,
                    &mut cursor,
                );
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        // Skip template literals verbatim (may contain dynamic expressions or user-visible copy).
        if bytes[i] == b'`' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                } else if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    i += 2;
                    let mut depth = 1usize;
                    while i < bytes.len() && depth > 0 {
                        match bytes[i] {
                            b'{' => depth += 1,
                            b'}' => depth -= 1,
                            b'\'' | b'"' => {
                                let q = bytes[i];
                                i += 1;
                                while i < bytes.len() {
                                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                                        i += 2;
                                    } else if bytes[i] == q {
                                        break;
                                    } else {
                                        i += 1;
                                    }
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                } else if bytes[i] == b'`' {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        i += 1;
    }
    match out {
        Some(mut buf) => {
            buf.push_str(&js[cursor..]);
            buf
        }
        None => js.to_owned(),
    }
}

/// Rename legacy `.d-<uuid>` generated class names across HTML, CSS, and JS
/// to readable semantic names derived from each element's name (or text/kind).
pub fn humanize_class_names(code: &crate::PageCode, elements: &[Element]) -> (crate::PageCode, usize) {
    let mut existing = std::collections::HashSet::new();
    let doc = dom_query::Document::from(code.html.as_str());
    for node in doc.select("[class]").nodes() {
        if let Some(raw) = node.attr("class") {
            for cls in raw.split_whitespace() {
                if !(cls.starts_with("d-") && cls.len() == 34 && cls[2..].bytes().all(|b| b.is_ascii_hexdigit())) {
                    existing.insert(cls.to_owned());
                }
            }
        }
    }
    let names = build_class_names(elements, &existing);
    let pairs: Vec<(String, &str)> = names
        .iter()
        .map(|(id, semantic)| (class(*id), semantic.as_str()))
        .collect();
    let mut replacements: std::collections::HashMap<&str, (usize, &str)> = pairs
        .iter()
        .enumerate()
        .map(|(slot, (old, semantic))| (old.as_str(), (slot, *semantic)))
        .collect();
    // Skip renaming any generated class referenced via escaped CSS selectors,
    // `[class...]` attribute selectors, or inline `<style>` / `<script>` blocks
    // so HTML and CSS/JS stay in sync.
    let unrenamable = find_unrenamable_classes(&code.html, &code.css, &code.js, &replacements);
    for skipped in &unrenamable {
        replacements.remove(skipped.as_str());
    }
    let mut replaced = vec![false; pairs.len()];
    let html = replace_html_class_tokens(&code.html, &replacements, &mut replaced);
    let mut css = replace_css_class_tokens(&code.css, &replacements, &mut replaced);
    let js = replace_js_string_tokens(&code.js, &replacements, &mut replaced);
    let renamed = replaced.iter().filter(|&&changed| changed).count();
    let reset_fixed = upgrade_model_reset_selector(&mut css, renamed > 0);
    let (css, folded) = consolidate_generated_blocks(&html, &css);
    let count = renamed + folded + usize::from(reset_fixed && renamed == 0 && folded == 0);
    (crate::PageCode { html, css, js }, count)
}

/// Ensures the generated reset rule for `[data-desegnos-id]` has zero
/// specificity (`:where(.desegnos-page [data-desegnos-id])`) so single-class
/// semantic rules (e.g. `.button-1`, `.navbar`) always override base defaults.
/// Returns `true` if `css` was modified.
fn upgrade_model_reset_selector(css: &mut String, upgrade_legacy_d_prefix: bool) -> bool {
    let mut changed = false;
    // Self-heal any high-specificity `.desegnos-page [data-desegnos-id]` reset
    // emitted by earlier versions.
    for (bad, good) in [
        (
            ".desegnos-page [data-desegnos-id],\n[class^=\"d-\"] {",
            ":where(.desegnos-page [data-desegnos-id]),\n[class^=\"d-\"] {",
        ),
        (
            ".desegnos-page [data-desegnos-id],[class^=\"d-\"]{",
            ":where(.desegnos-page [data-desegnos-id]),[class^=\"d-\"]{",
        ),
        (
            ".desegnos-page [data-desegnos-id], [class^=\"d-\"] {",
            ":where(.desegnos-page [data-desegnos-id]), [class^=\"d-\"] {",
        ),
    ] {
        if !css.contains(":where(.desegnos-page [data-desegnos-id])") && css.contains(bad) {
            *css = css.replace(bad, good);
            changed = true;
        }
    }
    if upgrade_legacy_d_prefix && !css.contains(":where(.desegnos-page [data-desegnos-id])") {
        if css.contains("[class^=\"d-\"] {") {
            *css = css.replace(
                "[class^=\"d-\"] {",
                ":where(.desegnos-page [data-desegnos-id]),\n[class^=\"d-\"] {",
            );
            changed = true;
        } else if css.contains("[class^=\"d-\"]{") {
            *css = css.replace(
                "[class^=\"d-\"]{",
                ":where(.desegnos-page [data-desegnos-id]),[class^=\"d-\"]{",
            );
            changed = true;
        }
    }
    changed
}

fn parse_unit_calc_px(val: &str) -> Option<f64> {
    let trimmed = val.trim();
    let inner = trimmed.strip_prefix("calc(")?.strip_suffix(')')?.trim();
    let (num, rest) = inner.split_once('*')?;
    if !rest.contains("--desegnos-unit") {
        return None;
    }
    num.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

fn parse_px_simple(val: &str) -> Option<f64> {
    let trimmed = strip_important_decl(val);
    if let Some(num) = trimmed.strip_suffix("px") {
        num.trim().parse::<f64>().ok().filter(|n| n.is_finite())
    } else if trimmed == "0" {
        Some(0.0)
    } else {
        None
    }
}

fn strip_important_decl(val: &str) -> &str {
    let trimmed = val.trim();
    if decl_is_important(trimmed) {
        trimmed[..trimmed.len() - "!important".len()].trim()
    } else {
        trimmed
    }
}

fn extract_id_from_selector_list(header: &str) -> Option<(Uuid, bool, bool)> {
    // Recognize `inspector_visual_selector(id)` (used by `patch_inspector_css` for visual properties).
    if header.contains(":not(:has(> :is(") {
        let mut found: Option<Uuid> = None;
        for part in header.split(", [") {
            let trimmed = part.trim().trim_start_matches('[');
            let bracket_end = trimmed.find(']')?;
            let inner = &trimmed[..bracket_end];
            let (attr, val) = inner.split_once('=')?;
            let attr = attr.trim();
            if attr != "data-d" && attr != "data-desegnos-id" {
                return None;
            }
            let raw_id = val.trim().trim_matches('"').trim_matches('\'');
            let id = Uuid::parse_str(raw_id).ok()?;
            if let Some(prev) = found && prev != id {
                return None;
            }
            found = Some(id);
        }
        return found.map(|id| (id, false, true));
    }
    let mut found: Option<(Uuid, bool)> = None;
    for part in header.split(',') {
        let p = part.trim();
        let (base, is_hover) = match p.strip_suffix(":hover") {
            Some(b) => (b.trim(), true),
            None => (p, false),
        };
        let inner = base.strip_prefix('[')?.strip_suffix(']')?;
        let (attr, val) = inner.split_once('=')?;
        let attr = attr.trim();
        if attr != "data-d" && attr != "data-desegnos-id" {
            return None;
        }
        let raw_id = val.trim().trim_matches('"').trim_matches('\'');
        let id = Uuid::parse_str(raw_id).ok()?;
        if let Some((prev_id, prev_hover)) = found
            && (prev_id != id || prev_hover != is_hover)
        {
            return None;
        }
        found = Some((id, is_hover));
    }
    found.map(|(id, is_hover)| (id, is_hover, false))
}

fn decl_is_important(val: &str) -> bool {
    let b = val.trim().as_bytes();
    b.len() >= 10 && b[b.len() - 10..].eq_ignore_ascii_case(b"!important")
}

fn properties_may_conflict(a: &str, b: &str) -> bool {
    let a = a.trim().to_ascii_lowercase();
    let b = b.trim().to_ascii_lowercase();
    if a == b || a == "all" || b == "all" {
        return true;
    }
    if a.strip_prefix(b.as_str()).is_some_and(|rest| rest.starts_with('-'))
        || b.strip_prefix(a.as_str()).is_some_and(|rest| rest.starts_with('-'))
    {
        return true;
    }
    let is_inset_side = |p: &str| matches!(p, "top" | "right" | "bottom" | "left");
    (a == "inset" && is_inset_side(&b)) || (b == "inset" && is_inset_side(&a))
}

struct IndexedRule {
    top_idx: usize,
    in_at_rule: bool,
    has_id_selector: bool,
    body_start: usize,
    body_end: usize,
    decls: Option<Vec<(String, String)>>,
}

struct CssConflictIndex {
    rules: Vec<IndexedRule>,
    by_class: std::collections::HashMap<String, Vec<usize>>,
    by_html_id: std::collections::HashMap<String, Vec<usize>>,
    by_uuid: std::collections::HashMap<Uuid, Vec<usize>>,
    broad: Vec<usize>,
}

fn is_non_selector_at_rule(header: &str) -> bool {
    let b = header.as_bytes();
    let mut i = 1usize;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
        i += 1;
    }
    let name = &b[1..i];
    name.eq_ignore_ascii_case(b"keyframes")
        || name.eq_ignore_ascii_case(b"-webkit-keyframes")
        || name.eq_ignore_ascii_case(b"font-face")
        || name.eq_ignore_ascii_case(b"property")
        || name.eq_ignore_ascii_case(b"page")
}

fn is_document_root_selector(branch: &str) -> bool {
    let trimmed = branch.trim();
    trimmed.eq_ignore_ascii_case(":root")
        || trimmed.eq_ignore_ascii_case("html")
        || trimmed.eq_ignore_ascii_case("body")
}

impl CssConflictIndex {
    fn build(css: &str, blocks: &[crate::page_code::CssBlock]) -> Self {
        let mut index = Self {
            rules: Vec::with_capacity(blocks.len()),
            by_class: std::collections::HashMap::new(),
            by_html_id: std::collections::HashMap::new(),
            by_uuid: std::collections::HashMap::new(),
            broad: Vec::new(),
        };
        for (top_idx, block) in blocks.iter().enumerate() {
            index.index_block(css, block, top_idx, 0, false);
        }
        index
    }

    fn index_block(
        &mut self,
        css: &str,
        block: &crate::page_code::CssBlock,
        top_idx: usize,
        base_offset: usize,
        in_at_rule: bool,
    ) {
        let header_start = base_offset + block.header_start;
        let header_end = base_offset + block.header_end;
        let body_start = base_offset + block.body_start;
        let body_end = base_offset + block.body_end;
        let header = css[header_start..header_end].trim();
        if header.is_empty() {
            return;
        }
        if header.starts_with('@') {
            if is_non_selector_at_rule(header) {
                return;
            }
            let inner_blocks = crate::page_code::scan_blocks(&css[body_start..body_end]);
            for inner in &inner_blocks {
                self.index_block(css, inner, top_idx, body_start, true);
            }
            return;
        }

        let mut classes = Vec::new();
        let mut html_ids = Vec::new();
        let mut uuids = Vec::new();
        let mut has_broad_branch = false;

        let bytes = header.as_bytes();
        let mut i = 0usize;
        let mut branch_start = 0usize;
        let mut branch_has_target = false;
        let mut paren_depth = 0usize;

        while i <= bytes.len() {
            let at_end = i == bytes.len();
            if !at_end && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                i = skip_css_comment(bytes, i);
                continue;
            }
            if !at_end && (bytes[i] == b'"' || bytes[i] == b'\'') {
                i = skip_css_string(bytes, i);
                continue;
            }
            if !at_end && bytes[i] == b'(' {
                paren_depth += 1;
                i += 1;
                continue;
            }
            if !at_end && bytes[i] == b')' {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
                continue;
            }
            if at_end || (bytes[i] == b',' && paren_depth == 0) {
                if !branch_has_target {
                    let branch = header[branch_start..i].trim();
                    if !branch.is_empty() && !is_document_root_selector(branch) {
                        has_broad_branch = true;
                    }
                }
                branch_start = i + 1;
                branch_has_target = false;
                i += 1;
                continue;
            }
            if bytes[i] == b'[' {
                let bracket_start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != b']' {
                    if bytes[i] == b'"' || bytes[i] == b'\'' {
                        i = skip_css_string(bytes, i);
                    } else {
                        i += 1;
                    }
                }
                let inner = header[bracket_start..i].trim();
                if let Some((attr, val)) = inner.split_once('=') {
                    let attr = attr.trim();
                    if attr == "data-d" || attr == "data-desegnos-id" {
                        let raw_id = val.trim().trim_matches('"').trim_matches('\'');
                        if let Ok(uuid) = Uuid::parse_str(raw_id) {
                            uuids.push(uuid);
                            branch_has_target = true;
                        }
                    }
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b'.' && (i == 0 || bytes[i - 1] != b'\\') {
                let (cls, _, next_i) = parse_css_ident_unescaped(header, i + 1);
                if !cls.is_empty() {
                    classes.push(cls);
                    branch_has_target = true;
                }
                i = next_i;
                continue;
            }
            if bytes[i] == b'#' && (i == 0 || bytes[i - 1] != b'\\') {
                let (hid, _, next_i) = parse_css_ident_unescaped(header, i + 1);
                if !hid.is_empty() {
                    html_ids.push(hid);
                    branch_has_target = true;
                }
                i = next_i;
                continue;
            }
            i += 1;
        }

        let rule_id = self.rules.len();
        let has_id_selector = !html_ids.is_empty();
        self.rules.push(IndexedRule {
            top_idx,
            in_at_rule,
            has_id_selector,
            body_start,
            body_end,
            decls: None,
        });
        for cls in classes {
            self.by_class.entry(cls).or_default().push(rule_id);
        }
        for hid in html_ids {
            self.by_html_id.entry(hid).or_default().push(rule_id);
        }
        for uuid in uuids {
            self.by_uuid.entry(uuid).or_default().push(rule_id);
        }
        if has_broad_branch {
            let is_zero_specificity_where = !in_at_rule
                && header.starts_with(":where(")
                && header.ends_with(')')
                && !header.contains("),");
            let is_generated_box_sizing_reset = !in_at_rule
                && (header == "[class^=\"d-\"]"
                    || header.contains("[class^=\"d-\"]")
                        && header.contains("[data-desegnos-id]"))
                && {
                    let parsed = crate::page_code::parse_declarations(&css[body_start..body_end]);
                    !parsed.is_empty()
                        && parsed
                            .iter()
                            .all(|(p, _)| p.eq_ignore_ascii_case("box-sizing"))
                };
            if !is_zero_specificity_where && !is_generated_box_sizing_reset {
                self.broad.push(rule_id);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn has_competing_conflict(
        &mut self,
        css: &str,
        self_idx: usize,
        target_base_idx: usize,
        all_classes: &[String],
        html_id: Option<&str>,
        has_inline_style: bool,
        id: Uuid,
        decls: &[(String, String)],
        is_hover_block: bool,
        is_pos_block: bool,
    ) -> bool {
        let relevant_props: Vec<(&str, bool)> = decls
            .iter()
            .filter(|(p, v)| {
                !(is_pos_block
                    && (p.eq_ignore_ascii_case("box-sizing")
                        || (p.eq_ignore_ascii_case("min-width") && strip_important_decl(v) == "0")
                        || (p.eq_ignore_ascii_case("max-width") && strip_important_decl(v) == "none")
                        || (p.eq_ignore_ascii_case("min-height") && strip_important_decl(v) == "0")
                        || (p.eq_ignore_ascii_case("max-height") && strip_important_decl(v) == "none")))
            })
            .map(|(p, v)| (p.as_str(), decl_is_important(v)))
            .collect();
        let has_any_important = relevant_props.iter().any(|&(_, imp)| imp);
        if has_any_important && has_inline_style {
            return true;
        }

        let mut candidates: Vec<(usize, bool)> = Vec::new();
        for cls in all_classes {
            if let Some(list) = self.by_class.get(cls) {
                for &rid in list {
                    candidates.push((rid, true));
                }
            }
        }
        if let Some(list) = self.by_uuid.get(&id) {
            for &rid in list {
                candidates.push((rid, true));
            }
        }
        if let Some(hid) = html_id
            && let Some(list) = self.by_html_id.get(hid)
        {
            for &rid in list {
                candidates.push((rid, true));
            }
        }
        for &rid in &self.broad {
            candidates.push((rid, false));
        }

        for (rule_id, is_targeted) in candidates {
            let rule = &mut self.rules[rule_id];
            if !rule.in_at_rule && (rule.top_idx == self_idx || rule.top_idx == target_base_idx) {
                continue;
            }
            if is_hover_block && has_any_important && is_targeted {
                return true;
            }
            let other_decls = rule.decls.get_or_insert_with(|| {
                crate::page_code::parse_declarations(&css[rule.body_start..rule.body_end])
            });
            let can_override_normal =
                rule.in_at_rule || rule.has_id_selector || rule.top_idx > target_base_idx;
            if other_decls.iter().any(|(other_prop, _)| {
                relevant_props.iter().any(|&(prop, imp)| {
                    (imp || can_override_normal) && properties_may_conflict(prop, other_prop)
                })
            }) {
                return true;
            }
        }
        false
    }
}

/// Fold standalone `/* desegnos-position:... */` and `/* desegnos-properties */`
/// blocks into each element's unique named class rule (e.g. `.download` / `.download:hover`)
/// so all CSS for an element lives in one readable place.
pub(crate) fn consolidate_generated_blocks(html: &str, css: &str) -> (String, usize) {
    let doc = dom_query::Document::from(html);
    let mut class_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut id_classes: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    let mut id_html_id: std::collections::HashMap<Uuid, String> = std::collections::HashMap::new();
    let mut id_has_inline_style: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
    let mut id_has_wrapped_control: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
    for node in doc.select("[class]").nodes() {
        if let Some(raw) = node.attr("class") {
            let classes: Vec<String> = raw
                .split_whitespace()
                .filter(|c| !c.starts_with("desegnos-"))
                .map(str::to_owned)
                .collect();
            for c in &classes {
                *class_counts.entry(c.clone()).or_insert(0) += 1;
            }
            let uid = node
                .attr("data-d")
                .or_else(|| node.attr("data-desegnos-id"))
                .and_then(|s| Uuid::parse_str(&s).ok());
            if let Some(id) = uid {
                if let Some(hid) = node.attr("id") {
                    let hid = hid.trim();
                    if !hid.is_empty() {
                        id_html_id.insert(id, hid.to_owned());
                    }
                }
                if let Some(style_attr) = node.attr("style")
                    && !style_attr.trim().is_empty()
                {
                    id_has_inline_style.insert(id);
                }
                let el_children: Vec<_> = node.children().into_iter().filter(|n| n.is_element()).collect();
                if el_children.len() == 1
                    && let Some(tag) = el_children[0].node_name()
                    && matches!(
                        tag.to_ascii_lowercase().as_str(),
                        "button" | "a" | "input" | "select" | "textarea"
                    )
                {
                    id_has_wrapped_control.insert(id);
                }
                id_classes.insert(id, classes);
            }
        }
    }
    // Map each element UUID to its unique class name (only when used by exactly 1 element).
    let mut unique_class: BTreeMap<Uuid, String> = BTreeMap::new();
    for (id, classes) in &id_classes {
        if let Some(cls) = classes
            .iter()
            .find(|c| class_counts.get(*c).copied() == Some(1))
        {
            unique_class.insert(*id, cls.clone());
        }
    }
    if unique_class.is_empty() {
        return (css.to_owned(), 0);
    }

    let blocks = crate::page_code::scan_blocks(css);
    let mut conflict_index = CssConflictIndex::build(css, &blocks);
    // Find the first exact `.class` block (and optional `.class:hover` block) per unique class.
    let mut class_base_block: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut class_hover_block: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (idx, b) in blocks.iter().enumerate() {
        let header = css[b.header_start..b.header_end].trim();
        if let Some(rest) = header.strip_prefix('.') {
            if let Some(cls) = rest.strip_suffix(":hover") {
                if !cls.contains(|c: char| c.is_whitespace() || c == ',' || c == ':') {
                    class_hover_block.entry(cls.to_owned()).or_insert(idx);
                }
            } else if !rest.contains(|c: char| c.is_whitespace() || c == ',' || c == ':') {
                class_base_block.entry(rest.to_owned()).or_insert(idx);
            }
        }
    }

    // Collect foldable `/* desegnos-position:... */` and `/* desegnos-properties */` blocks.
    // A stylesheet with a responsive `--desegnos-unit` (`100cqw`) cannot fold fixed-`px`
    // `translate`/`width`/`height` into `var(--desegnos-unit)` without shifting layout at
    // non-reference viewport widths.
    let responsive_design_unit = css.contains("--desegnos-unit") && css.contains("100cqw");
    let mut removals: Vec<std::ops::Range<usize>> = Vec::new();
    let mut base_additions: std::collections::HashMap<usize, Vec<(String, String)>> =
        std::collections::HashMap::new();
    let mut pos_deltas: std::collections::HashMap<usize, (f64, f64, Option<f64>, Option<f64>)> =
        std::collections::HashMap::new();
    let mut hover_additions: std::collections::HashMap<String, Vec<(String, String)>> =
        std::collections::HashMap::new();
    let mut folded = 0usize;
    let mut last_folded_props: Option<(Uuid, usize)> = None;

    for (idx, b) in blocks.iter().enumerate() {
        let header = css[b.header_start..b.header_end].trim();
        let Some((id, is_hover, is_visual)) = extract_id_from_selector_list(header) else {
            last_folded_props = None;
            continue;
        };
        if is_visual && id_has_wrapped_control.contains(&id) {
            last_folded_props = None;
            continue;
        }
        let Some(cls) = unique_class.get(&id) else {
            last_folded_props = None;
            continue;
        };
        let Some(&target_base_idx) = class_base_block.get(cls) else {
            last_folded_props = None;
            continue;
        };
        let before = &css[..b.header_start];
        let trimmed_before = before.trim_end();
        let is_props = trimmed_before.ends_with(crate::page_code::INSPECTOR_MARKER);
        let pos_marker_start = trimmed_before
            .strip_suffix("*/")
            .and_then(|s| s.rfind("/*"))
            .filter(|&start| trimmed_before[start + 2..].trim().starts_with("desegnos-position:"));
        let is_pos = pos_marker_start.is_some();
        let follows_folded_props = (is_hover || is_visual)
            && last_folded_props.is_some_and(|(prev_id, prev_end)| {
                prev_id == id && css[prev_end..b.header_start].trim().is_empty()
            });
        if !is_props && !is_pos && !follows_folded_props {
            last_folded_props = None;
            continue;
        }
        let decls = crate::page_code::parse_declarations(&css[b.body_start..b.body_end]);
        let elem_classes = id_classes.get(&id).map(Vec::as_slice).unwrap_or(&[]);
        let elem_html_id = id_html_id.get(&id).map(String::as_str);
        let elem_inline_style = id_has_inline_style.contains(&id);
        if is_pos && !is_hover {
            last_folded_props = None;
            if conflict_index.has_competing_conflict(
                css,
                idx,
                target_base_idx,
                elem_classes,
                elem_html_id,
                elem_inline_style,
                id,
                &decls,
                false,
                true,
            ) {
                continue;
            }
            // Only fold a position block if the target `.class` rule has `left: calc(... * var(--desegnos-unit))`
            // and `top: calc(... * var(--desegnos-unit))` so we can bake `translate` cleanly without leaving `translate:`.
            let target_decls = crate::page_code::parse_declarations(
                &css[blocks[target_base_idx].body_start..blocks[target_base_idx].body_end],
            );
            let has_unit_left = target_decls
                .iter()
                .any(|(p, v)| p.eq_ignore_ascii_case("left") && parse_unit_calc_px(v).is_some());
            let has_unit_top = target_decls
                .iter()
                .any(|(p, v)| p.eq_ignore_ascii_case("top") && parse_unit_calc_px(v).is_some());
            let mut dx = 0.0;
            let mut dy = 0.0;
            let mut w_ov = None;
            let mut h_ov = None;
            let mut ok = true;
            for (p, v) in &decls {
                if p.eq_ignore_ascii_case("translate") {
                    let parts: Vec<&str> = strip_important_decl(v).split_whitespace().collect();
                    match parts.as_slice() {
                        [x] if parse_px_simple(x).is_some() => dx = parse_px_simple(x).unwrap(),
                        [x, y] if parse_px_simple(x).is_some() && parse_px_simple(y).is_some() => {
                            dx = parse_px_simple(x).unwrap();
                            dy = parse_px_simple(y).unwrap();
                        }
                        _ => ok = false,
                    }
                } else if p.eq_ignore_ascii_case("width") {
                    if let Some(w) = parse_px_simple(v) {
                        w_ov = Some(w);
                    } else {
                        ok = false;
                    }
                } else if p.eq_ignore_ascii_case("height") {
                    if let Some(h) = parse_px_simple(v) {
                        h_ov = Some(h);
                    } else {
                        ok = false;
                    }
                } else if p.eq_ignore_ascii_case("box-sizing")
                    || (p.eq_ignore_ascii_case("min-width") && strip_important_decl(v) == "0")
                    || (p.eq_ignore_ascii_case("max-width") && strip_important_decl(v) == "none")
                    || (p.eq_ignore_ascii_case("min-height") && strip_important_decl(v) == "0")
                    || (p.eq_ignore_ascii_case("max-height") && strip_important_decl(v) == "none")
                {
                    continue;
                } else {
                    ok = false;
                }
            }
            if !ok
                || ((dx != 0.0 || dy != 0.0) && !(has_unit_left && has_unit_top))
                || (responsive_design_unit
                    && (dx != 0.0 || dy != 0.0 || w_ov.is_some() || h_ov.is_some()))
            {
                continue;
            }
            let entry = pos_deltas.entry(target_base_idx).or_insert((0.0, 0.0, None, None));
            entry.0 += dx;
            entry.1 += dy;
            if w_ov.is_some() {
                entry.2 = w_ov;
            }
            if h_ov.is_some() {
                entry.3 = h_ov;
            }
            let start = pos_marker_start.unwrap_or(b.header_start);
            let mut end = b.block_end;
            let after = &css[end..];
            let ws = after.len() - after.trim_start().len();
            if after[ws..].starts_with("/* end desegnos-position */") {
                end += ws + "/* end desegnos-position */".len();
            }
            removals.push(start..end);
            folded += 1;
        } else if follows_folded_props && is_hover {
            last_folded_props = None;
            if conflict_index.has_competing_conflict(
                css,
                idx,
                target_base_idx,
                elem_classes,
                elem_html_id,
                elem_inline_style,
                id,
                &decls,
                true,
                false,
            ) {
                continue;
            }
            let cleaned: Vec<(String, String)> = decls
                .into_iter()
                .map(|(p, v)| (p, strip_important_decl(&v).to_owned()))
                .collect();
            if !cleaned.is_empty() {
                hover_additions
                    .entry(cls.clone())
                    .or_default()
                    .extend(cleaned);
                removals.push(b.header_start..b.block_end);
                folded += 1;
            }
        } else if is_props || (follows_folded_props && is_visual) {
            let had_marker = is_props;
            last_folded_props = None;
            if conflict_index.has_competing_conflict(
                css,
                idx,
                target_base_idx,
                elem_classes,
                elem_html_id,
                elem_inline_style,
                id,
                &decls,
                false,
                false,
            ) {
                continue;
            }
            let cleaned: Vec<(String, String)> = decls
                .into_iter()
                .map(|(p, v)| (p, strip_important_decl(&v).to_owned()))
                .collect();
            if !cleaned.is_empty() {
                base_additions
                    .entry(target_base_idx)
                    .or_default()
                    .extend(cleaned);
                let start = if had_marker {
                    trimmed_before.len() - crate::page_code::INSPECTOR_MARKER.len()
                } else {
                    b.header_start
                };
                removals.push(start..b.block_end);
                folded += 1;
                last_folded_props = Some((id, b.block_end));
            }
        }
    }

    if folded == 0 {
        return (css.to_owned(), 0);
    }

    // Build replacement edits (range -> replacement string).
    let mut edits: Vec<(std::ops::Range<usize>, String)> = removals
        .into_iter()
        .map(|r| (r, String::new()))
        .collect();

    let mut touched_base: BTreeSet<usize> = BTreeSet::new();
    touched_base.extend(base_additions.keys().copied());
    touched_base.extend(pos_deltas.keys().copied());
    for idx in touched_base {
        let b = &blocks[idx];
        let mut decls = crate::page_code::parse_declarations(&css[b.body_start..b.body_end]);
        if let Some((dx, dy, w_ov, h_ov)) = pos_deltas.get(&idx).copied() {
            let mut saw_width = false;
            let mut saw_height = false;
            for (p, v) in &mut decls {
                if p.eq_ignore_ascii_case("left") && dx != 0.0
                    && let Some(cur) = parse_unit_calc_px(v)
                {
                    *v = length(cur + dx);
                } else if p.eq_ignore_ascii_case("top") && dy != 0.0
                    && let Some(cur) = parse_unit_calc_px(v)
                {
                    *v = length(cur + dy);
                } else if p.eq_ignore_ascii_case("width")
                    && let Some(w) = w_ov
                {
                    *v = length(w);
                    saw_width = true;
                } else if p.eq_ignore_ascii_case("height")
                    && let Some(h) = h_ov
                {
                    *v = length(h);
                    saw_height = true;
                }
            }
            if !saw_width && let Some(w) = w_ov {
                decls.push(("width".into(), length(w)));
            }
            if !saw_height && let Some(h) = h_ov {
                decls.push(("height".into(), length(h)));
            }
            if w_ov.is_some() {
                decls.retain(|(p, v)| {
                    !(p.eq_ignore_ascii_case("max-width") && v.contains("calc(100%"))
                });
            }
        }
        if let Some(adds) = base_additions.get(&idx) {
            for (prop, val) in adds {
                if let Some(existing) = decls.iter_mut().find(|(p, _)| p.eq_ignore_ascii_case(prop)) {
                    existing.1 = val.clone();
                } else {
                    decls.push((prop.clone(), val.clone()));
                }
            }
        }
        let header = css[b.header_start..b.header_end].trim();
        let mut rendered = format!("{header} {{\n");
        for (p, v) in decls {
            rendered.push_str(&format!("  {p}: {v};\n"));
        }
        rendered.push('}');
        edits.push((b.header_start..b.block_end, rendered));
    }

    let mut appended_hovers = String::new();
    for (cls, adds) in hover_additions {
        if let Some(&h_idx) = class_hover_block.get(&cls) {
            let b = &blocks[h_idx];
            let mut decls = crate::page_code::parse_declarations(&css[b.body_start..b.body_end]);
            for (prop, val) in adds {
                if let Some(existing) = decls.iter_mut().find(|(p, _)| p.eq_ignore_ascii_case(&prop)) {
                    existing.1 = val;
                } else {
                    decls.push((prop, val));
                }
            }
            let header = css[b.header_start..b.header_end].trim();
            let mut rendered = format!("{header} {{\n");
            for (p, v) in decls {
                rendered.push_str(&format!("  {p}: {v};\n"));
            }
            rendered.push('}');
            edits.push((b.header_start..b.block_end, rendered));
        } else {
            appended_hovers.push_str(&format!("\n.{cls}:hover {{\n"));
            for (p, v) in adds {
                appended_hovers.push_str(&format!("  {p}: {v};\n"));
            }
            appended_hovers.push_str("}\n");
        }
    }

    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(css.len() + appended_hovers.len());
    let mut cursor = 0usize;
    for (range, repl) in edits {
        if range.start >= cursor {
            out.push_str(&css[cursor..range.start]);
            out.push_str(&repl);
            cursor = range.end;
        }
    }
    out.push_str(&css[cursor..]);
    out.push_str(&appended_hovers);
    let mut collapsed = String::with_capacity(out.len());
    let mut consecutive_newlines = 0usize;
    for ch in out.chars() {
        if ch == '\n' {
            consecutive_newlines += 1;
            if consecutive_newlines <= 2 {
                collapsed.push(ch);
            }
        } else {
            consecutive_newlines = 0;
            collapsed.push(ch);
        }
    }
    (collapsed.trim_end().to_owned() + "\n", folded)
}

/// Update an authored element's CSS `left`/`top` to its new parent-relative `(x, y)`
/// after DOM reparenting so `position: absolute` children stay in place visually.
/// Supports unique `#id`, `[data-d]`/`[data-desegnos-id]`, and unique `.class` rules,
/// picking the highest-specificity positioned rule and preserving its unit style.
pub(crate) fn set_reparented_position(
    html: &str,
    css: &str,
    id: Uuid,
    x: f64,
    y: f64,
) -> Option<String> {
    let doc = dom_query::Document::from(html);
    let mut class_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut html_id_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut target_classes: Vec<String> = Vec::new();
    let mut target_html_id: Option<String> = None;
    for node in doc.select("[class],[id],[data-d],[data-desegnos-id]").nodes() {
        let uid = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|s| Uuid::parse_str(&s).ok());
        if let Some(raw) = node.attr("class") {
            let classes: Vec<String> = raw
                .split_whitespace()
                .filter(|c| !c.starts_with("desegnos-"))
                .map(str::to_owned)
                .collect();
            for c in &classes {
                *class_counts.entry(c.clone()).or_insert(0) += 1;
            }
            if uid == Some(id) {
                target_classes = classes;
            }
        }
        if let Some(raw_id) = node.attr("id") {
            let hid = raw_id.trim();
            if !hid.is_empty() {
                *html_id_counts.entry(hid.to_owned()).or_insert(0) += 1;
                if uid == Some(id) {
                    target_html_id = Some(hid.to_owned());
                }
            }
        }
    }
    let unique_cls = target_classes
        .into_iter()
        .find(|c| class_counts.get(c).copied() == Some(1));
    let unique_html_id = target_html_id
        .filter(|hid| html_id_counts.get(hid).copied() == Some(1));
    let id_str = id.to_string();
    let id_sel = unique_html_id.as_deref().map(|h| format!("#{h}"));
    let cls_sel = unique_cls.as_deref().map(|c| format!(".{c}"));
    let blocks = crate::page_code::scan_blocks(css);
    let mut best: Option<((u8, usize), usize, Vec<(String, String)>)> = None;
    for (idx, blk) in blocks.iter().enumerate() {
        let header = css[blk.header_start..blk.header_end].trim();
        if header.contains(":hover")
            || header.contains(":focus")
            || header.contains(":active")
            || header.contains(":visited")
        {
            continue;
        }
        let rank = if id_sel.as_deref() == Some(header) {
            Some(3u8)
        } else if header
            .split(',')
            .all(|part| {
                let p = part.trim();
                p == format!("[data-d=\"{id_str}\"]")
                    || p == format!("[data-desegnos-id=\"{id_str}\"]")
                    || p == format!("[data-d='{id_str}']")
                    || p == format!("[data-desegnos-id='{id_str}']")
            })
        {
            Some(2u8)
        } else if cls_sel.as_deref() == Some(header) {
            Some(1u8)
        } else {
            None
        };
        let Some(rank) = rank else { continue };
        let decls = crate::page_code::parse_declarations(&css[blk.body_start..blk.body_end]);
        let is_positioned = decls.iter().any(|(p, v)| {
            (p.eq_ignore_ascii_case("position")
                && matches!(v.trim().to_ascii_lowercase().as_str(), "absolute" | "fixed"))
                || p.eq_ignore_ascii_case("left")
                || p.eq_ignore_ascii_case("top")
        });
        if !is_positioned {
            continue;
        }
        let key = (rank, idx);
        if best.as_ref().is_none_or(|(best_key, _, _)| key >= *best_key) {
            best = Some((key, idx, decls));
        }
    }
    let (_, target_idx, mut decls) = best?;
    let format_coord = |existing: &str, value: f64| -> String {
        let v = if value == 0.0 { 0.0 } else { value };
        if existing.contains("--desegnos-unit") {
            length(v)
        } else if parse_px_simple(existing).is_some() {
            format!("{v}px")
        } else {
            length(v)
        }
    };
    let mut saw_left = false;
    let mut saw_top = false;
    for (p, v) in &mut decls {
        if p.eq_ignore_ascii_case("left") {
            *v = format_coord(v, x);
            saw_left = true;
        } else if p.eq_ignore_ascii_case("top") {
            *v = format_coord(v, y);
            saw_top = true;
        }
    }
    if !saw_left {
        decls.push(("left".into(), length(x)));
    }
    if !saw_top {
        decls.push(("top".into(), length(y)));
    }
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let pos_marker = format!("/* desegnos-position:{id} */");
    for (idx, blk) in blocks.iter().enumerate() {
        if idx == target_idx {
            let header = css[blk.header_start..blk.header_end].trim();
            let mut rendered = format!("{header} {{\n");
            for (p, v) in &decls {
                rendered.push_str(&format!("  {p}: {v};\n"));
            }
            rendered.push('}');
            edits.push((blk.header_start..blk.block_end, rendered));
            continue;
        }
        let before = &css[..blk.header_start];
        let trimmed_before = before.trim_end();
        if trimmed_before.ends_with(&pos_marker) {
            let start = trimmed_before.len() - pos_marker.len();
            let mut end = blk.block_end;
            let after = &css[end..];
            let ws = after.len() - after.trim_start().len();
            if after[ws..].starts_with("/* end desegnos-position */") {
                end += ws + "/* end desegnos-position */".len();
            }
            edits.push((start..end, String::new()));
        }
    }
    edits.sort_by_key(|(r, _)| r.start);
    let mut out = String::with_capacity(css.len());
    let mut cursor = 0;
    for (range, replacement) in edits {
        if range.start < cursor {
            continue;
        }
        out.push_str(&css[cursor..range.start]);
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&css[cursor..]);
    Some(out)
}

fn safe_url(value: Option<&str>) -> String {
    let value = value.unwrap_or_default().trim();
    let lower = value.to_ascii_lowercase();
    if !value.contains(['\\', '\0'])
        && !value.chars().any(char::is_control)
        && (lower.starts_with("https://")
            || lower.starts_with("http://")
            || lower.starts_with("mailto:")
            || lower.starts_with("tel:")
            || value.starts_with('#')
            || (!value.contains(':') && !value.starts_with("//")))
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
    let hyperlink =
        element.url.is_some() && matches!(element.kind, Box | Text | Button | Link | Path { .. });
    if !hyperlink
        && matches!(element.kind, Box | Group | Text | Ellipse | Line | Path { .. })
        && let Some(tag) = element
            .meta
            .html_tag
            .as_deref()
            .and_then(crate::elements::valid_semantic_html_tag)
    {
        return tag;
    }
    match &element.kind {
        Box if hyperlink => "a",
        Text if hyperlink => "a",
        Button if hyperlink => "a",
        Path { .. } if hyperlink => "a",
        Box | Group | Ellipse | Line | Path { .. } => "div",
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

type SeamSegmentsMap = BTreeMap<Uuid, Vec<((f64, f64), (f64, f64))>>;

fn collect_touching_seam_segments(elements: &[Element]) -> SeamSegmentsMap {
    struct Candidate {
        id: Uuid,
        world_rect: crate::Rect,
        rotation: f64,
        flip_x: bool,
        flip_y: bool,
        min_x: f64,
        min_y: f64,
        max_x: f64,
        max_y: f64,
        segs: Vec<((f64, f64), (f64, f64))>,
    }
    impl Candidate {
        fn world_to_viewbox(&self, pt: (f64, f64)) -> (f64, f64) {
            let cx = self.world_rect.x + self.world_rect.width * 0.5;
            let cy = self.world_rect.y + self.world_rect.height * 0.5;
            let (mut x, mut y) = pt;
            if self.rotation.abs() >= 1e-4 {
                let (sin, cos) = (-self.rotation).to_radians().sin_cos();
                let dx = x - cx;
                let dy = y - cy;
                x = cx + dx * cos - dy * sin;
                y = cy + dx * sin + dy * cos;
            }
            if self.flip_x {
                x = 2.0 * cx - x;
            }
            if self.flip_y {
                y = 2.0 * cy - y;
            }
            let vx = (x - self.world_rect.x) / self.world_rect.width.max(1e-6) * 1000.0;
            let vy = (y - self.world_rect.y) / self.world_rect.height.max(1e-6) * 1000.0;
            (vx, vy)
        }
    }
    fn gather(elements: &[Element], ox: f64, oy: f64, out: &mut Vec<Candidate>) {
        for element in elements {
            if !element.visible {
                continue;
            }
            let wx = ox + element.rect.x;
            let wy = oy + element.rect.y;
            if let ElementKind::Path { path } = &element.kind {
                let has_stroke = element.style.stroke.width > 0.0
                    && paints(element.style.stroke.color.as_deref());
                let opaque_solid_fill = element.style.references.fill.is_none()
                    && element.style.fill.as_deref().is_some_and(|raw| {
                        crate::elements::CssGradient::parse(raw).is_none()
                            && crate::element_style::visible_colour(raw)
                                .is_some_and(|rgba| rgba.a >= 0.999)
                    });
                if path.closed && !has_stroke && opaque_solid_fill {
                    let radii = element
                        .style
                        .corner_radii
                        .unwrap_or_else(|| crate::elements::CornerRadii::uniform(element.style.radius));
                    let effective = path.rounded(element.rect.width, element.rect.height, radii);
                    if effective.is_simple_closed_contour() {
                        let world_rect = crate::Rect {
                            x: wx,
                            y: wy,
                            width: element.rect.width,
                            height: element.rect.height,
                        };
                        let cx = world_rect.x + world_rect.width * 0.5;
                        let cy = world_rect.y + world_rect.height * 0.5;
                        let (sin, cos) = element.rotation.to_radians().sin_cos();
                        let pts: Vec<(f64, f64)> = effective
                            .to_world_nodes(world_rect)
                            .into_iter()
                            .map(|node| {
                                let fx = if element.style.flip_x { 2.0 * cx - node.x } else { node.x };
                                let fy = if element.style.flip_y { 2.0 * cy - node.y } else { node.y };
                                if element.rotation.abs() >= 1e-4 {
                                    let dx = fx - cx;
                                    let dy = fy - cy;
                                    (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
                                } else {
                                    (fx, fy)
                                }
                            })
                            .collect();
                        if pts.len() >= 3 {
                            let mut min_x = f64::INFINITY;
                            let mut min_y = f64::INFINITY;
                            let mut max_x = f64::NEG_INFINITY;
                            let mut max_y = f64::NEG_INFINITY;
                            for &(px, py) in &pts {
                                min_x = min_x.min(px);
                                min_y = min_y.min(py);
                                max_x = max_x.max(px);
                                max_y = max_y.max(py);
                            }
                            let mut segs = Vec::with_capacity(pts.len());
                            for i in 0..pts.len() {
                                segs.push((pts[i], pts[(i + 1) % pts.len()]));
                            }
                            out.push(Candidate {
                                id: element.id,
                                world_rect,
                                rotation: element.rotation,
                                flip_x: element.style.flip_x,
                                flip_y: element.style.flip_y,
                                min_x,
                                min_y,
                                max_x,
                                max_y,
                                segs,
                            });
                        }
                    }
                }
            }
            gather(&element.children, wx, wy, out);
        }
    }
    fn shared_overlap(
        a0: (f64, f64),
        a1: (f64, f64),
        b0: (f64, f64),
        b1: (f64, f64),
    ) -> Option<((f64, f64), (f64, f64))> {
        const EPS: f64 = 0.05;
        let dx = a1.0 - a0.0;
        let dy = a1.1 - a0.1;
        let len = dx.hypot(dy);
        if len <= 0.5 {
            return None;
        }
        let ux = dx / len;
        let uy = dy / len;
        let d0 = ((b0.0 - a0.0) * (-uy) + (b0.1 - a0.1) * ux).abs();
        let d1 = ((b1.0 - a0.0) * (-uy) + (b1.1 - a0.1) * ux).abs();
        if d0 > EPS || d1 > EPS {
            return None;
        }
        let t0 = (b0.0 - a0.0) * ux + (b0.1 - a0.1) * uy;
        let t1 = (b1.0 - a0.0) * ux + (b1.1 - a0.1) * uy;
        let lo = 0.0_f64.max(t0.min(t1));
        let hi = len.min(t0.max(t1));
        if hi - lo <= 0.5 {
            return None;
        }
        Some(((a0.0 + ux * lo, a0.1 + uy * lo), (a0.0 + ux * hi, a0.1 + uy * hi)))
    }
    let mut candidates = Vec::new();
    gather(elements, 0.0, 0.0, &mut candidates);
    let mut touching: SeamSegmentsMap = BTreeMap::new();
    for i in 0..candidates.len() {
        for j in (i + 1)..candidates.len() {
            let a = &candidates[i];
            let b = &candidates[j];
            if a.max_x + 0.05 < b.min_x
                || b.max_x + 0.05 < a.min_x
                || a.max_y + 0.05 < b.min_y
                || b.max_y + 0.05 < a.min_y
            {
                continue;
            }
            for &(a0, a1) in &a.segs {
                for &(b0, b1) in &b.segs {
                    if let Some((p0, p1)) = shared_overlap(a0, a1, b0, b1) {
                        touching
                            .entry(a.id)
                            .or_default()
                            .push((a.world_to_viewbox(p0), a.world_to_viewbox(p1)));
                        touching
                            .entry(b.id)
                            .or_default()
                            .push((b.world_to_viewbox(p0), b.world_to_viewbox(p1)));
                    }
                }
            }
        }
    }
    touching
}

#[allow(clippy::too_many_arguments)]
fn markup(
    element: &Element,
    plan: &ExportPlan,
    owner_path: &str,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    initially_hidden: &BTreeSet<Uuid>,
    seam_segments: &SeamSegmentsMap,
    framed: bool,
    class_names: &BTreeMap<Uuid, String>,
    out: &mut String,
) {
    use ElementKind::*;
    let visibility = if initially_hidden.contains(&element.id) {
        " style=\"display:var(--desegnos-initial-display)\""
    } else {
        ""
    };
    let cls = class_for(element.id, class_names);
    if matches!(element.kind, Checkbox | Radio) {
        let input_type = if matches!(element.kind, Checkbox) {
            "checkbox"
        } else {
            "radio"
        };
        out.push_str(&format!("<label class=\"{cls}\"{} data-desegnos-id=\"{}\"{visibility}><input type=\"{input_type}\" aria-label=\"{}\">{}</label>\n", pointer_attribute(element.id, markers), element.id, escape(element.name.as_deref().unwrap_or(&element.text)), escape(&element.text)));
        return;
    }
    let tag = tag_name(element);
    out.push_str(&format!(
        "<{tag} class=\"{cls}\" data-desegnos-id=\"{}\"",
        element.id
    ));
    out.push_str(&pointer_attribute(element.id, markers));
    out.push_str(visibility);
    if tag == "a" {
        let href = link_href(element, plan);
        out.push_str(&format!(" href=\"{href}\""));
        if element.meta.link_new_tab && !href.is_empty() && !href.starts_with('#') {
            out.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
        } else if framed && !href.is_empty() && !href.starts_with('#') {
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
            let alt = match element.meta.alt_text.as_deref() {
                Some(explicit) => escape(explicit),
                None => label.clone(),
            };
            out.push_str(&format!(
                " src=\"{}\" alt=\"{alt}\"",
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
            let stroke_w = crate::element_style::line_width(element.style.stroke.width);
            let dash = match element.style.stroke.style {
                crate::elements::StrokeStyle::Solid => String::new(),
                crate::elements::StrokeStyle::Dashed => {
                    format!(" stroke-dasharray=\"{} {}\"", stroke_w * 3.0, stroke_w * 2.0)
                }
                crate::elements::StrokeStyle::Dotted => {
                    format!(
                        " stroke-dasharray=\"{stroke_w} {stroke_w}\" stroke-linecap=\"round\""
                    )
                }
            };
            out.push_str(&format!("<svg width=\"100%\" height=\"100%\" viewBox=\"0 0 {width} {height}\" preserveAspectRatio=\"none\" aria-hidden=\"true\" style=\"display:block;overflow:visible\"><line x1=\"0\" y1=\"{}\" x2=\"{width}\" y2=\"{}\" stroke=\"{colour}\" stroke-width=\"{stroke_w}\"{dash}/></svg>", height / 2.0, height / 2.0));
        }
        Path { path } => {
            let radii = element
                .style
                .corner_radii
                .unwrap_or_else(|| crate::elements::CornerRadii::uniform(element.style.radius));
            let (d, editable_attrs) = crate::document_vector::project_document_pen(path, element.rect, radii);
            let mut defs_inner = String::new();
            let closed_fill = if let Some(id) = element.style.references.fill {
                format!("var(--colour-{id})")
            } else {
                match element.style.fill.as_deref().filter(|v| paints(Some(v))) {
                    Some(raw_fill) => {
                        if let Some(grad) = crate::elements::CssGradient::parse(raw_fill) {
                            let gid = format!("d-grad-{}", element.id);
                            let stops = crate::render::svg_gradient_stops(&grad);
                            match grad.kind {
                                crate::elements::GradientKind::Linear => {
                                    let screen_angle = grad
                                        .resolved_angle(element.rect.width, element.rect.height)
                                        .to_radians();
                                    let sx = element.rect.width.max(1.0) * screen_angle.sin();
                                    let sy = element.rect.height.max(1.0) * (-screen_angle.cos());
                                    let norm = sx.hypot(sy).max(1e-6);
                                    let (ux, uy) = (sx / norm, sy / norm);
                                    let half_len = (1000.0 * ux.abs() + 1000.0 * uy.abs()) / 2.0;
                                    let x1 = 500.0 - half_len * ux;
                                    let y1 = 500.0 - half_len * uy;
                                    let x2 = 500.0 + half_len * ux;
                                    let y2 = 500.0 + half_len * uy;
                                    defs_inner.push_str(&format!(
                                        "<linearGradient id=\"{gid}\" gradientUnits=\"userSpaceOnUse\" x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\">{stops}</linearGradient>"
                                    ));
                                }
                                crate::elements::GradientKind::Radial => {
                                    defs_inner.push_str(&format!(
                                        "<radialGradient id=\"{gid}\">{stops}</radialGradient>"
                                    ));
                                }
                            }
                            format!("url(#{gid})")
                        } else {
                            escape(raw_fill)
                        }
                    }
                    None => "none".to_owned(),
                }
            };
            let fill_attr = if path.closed { closed_fill.as_str() } else { "none" };
            let preserved_fill = if !path.closed && closed_fill != "none" {
                format!(" data-d-pen-closed-fill=\"{closed_fill}\"")
            } else {
                String::new()
            };
            let inset_shadows: Vec<_> = if path.closed {
                element
                    .style
                    .all_shadows()
                    .into_iter()
                    .filter(|s| s.inset && (s.color_style.is_some() || paints(s.color.as_deref())))
                    .collect()
            } else {
                Vec::new()
            };
            let filter_attr = if !inset_shadows.is_empty() {
                let fid = format!("d-inset-{}", element.id);
                let sx = 1000.0 / element.rect.width.max(1.0);
                let sy = 1000.0 / element.rect.height.max(1.0);
                let mut primitives = String::new();
                let mut merge_nodes = String::from("<feMergeNode in=\"SourceGraphic\"/>");
                for (i, s) in inset_shadows.iter().enumerate() {
                    let color = if let Some(id) = s.color_style {
                        format!("var(--colour-{id})")
                    } else {
                        escape(s.color.as_deref().unwrap_or("transparent"))
                    };
                    let dx = s.x * sx;
                    let dy = s.y * sy;
                    let std_x = (s.blur.max(0.0) * 0.5) * sx;
                    let std_y = (s.blur.max(0.0) * 0.5) * sy;
                    let alpha_src = if s.spread > 0.01 {
                        let rx = s.spread * sx;
                        let ry = s.spread * sy;
                        primitives.push_str(&format!(
                            "<feMorphology in=\"SourceAlpha\" operator=\"erode\" radius=\"{rx:.2} {ry:.2}\" result=\"er{i}\"/>"
                        ));
                        format!("er{i}")
                    } else {
                        "SourceAlpha".to_owned()
                    };
                    primitives.push_str(&format!(
                        "<feFlood flood-color=\"{color}\" result=\"fl{i}\"/>\
                         <feComposite in=\"fl{i}\" in2=\"{alpha_src}\" operator=\"out\" result=\"inv{i}\"/>\
                         <feOffset dx=\"{dx:.2}\" dy=\"{dy:.2}\" in=\"inv{i}\" result=\"off{i}\"/>\
                         <feGaussianBlur stdDeviation=\"{std_x:.2} {std_y:.2}\" in=\"off{i}\" result=\"bl{i}\"/>\
                         <feComposite in=\"bl{i}\" in2=\"SourceAlpha\" operator=\"in\" result=\"sh{i}\"/>"
                    ));
                    merge_nodes.push_str(&format!("<feMergeNode in=\"sh{i}\"/>"));
                }
                defs_inner.push_str(&format!(
                    "<filter id=\"{fid}\" x=\"-50%\" y=\"-50%\" width=\"200%\" height=\"200%\">{primitives}<feMerge>{merge_nodes}</feMerge></filter>"
                ));
                format!(" filter=\"url(#{fid})\"")
            } else {
                String::new()
            };
            let defs = if defs_inner.is_empty() {
                String::new()
            } else {
                format!("<defs>{defs_inner}</defs>")
            };
            let stroke_w = if element.style.stroke.width > 0.0
                && paints(element.style.stroke.color.as_deref())
            {
                element.style.stroke.width
            } else if !path.closed {
                if element.style.stroke.width > 0.0 {
                    element.style.stroke.width
                } else {
                    2.0
                }
            } else {
                0.0
            };
            let stroke_attr = if stroke_w > 0.0 {
                let col = if let Some(id) = element.style.references.stroke {
                    format!("var(--colour-{id})")
                } else {
                    escape(
                        element
                            .style
                            .stroke
                            .color
                            .as_deref()
                            .filter(|v| paints(Some(v)))
                            .unwrap_or(&element.style.text_style.color),
                    )
                };
                let dash = match element.style.stroke.style {
                    crate::elements::StrokeStyle::Solid => String::new(),
                    crate::elements::StrokeStyle::Dashed => {
                        format!(" stroke-dasharray=\"{} {}\"", stroke_w * 3.0, stroke_w * 2.0)
                    }
                    crate::elements::StrokeStyle::Dotted => {
                        format!(" stroke-dasharray=\"{stroke_w} {stroke_w}\"")
                    }
                };
                format!(
                    " stroke=\"{col}\" stroke-width=\"{stroke_w}\" vector-effect=\"non-scaling-stroke\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{dash}"
                )
            } else {
                String::new()
            };
            let seam_overlay = if stroke_w == 0.0
                && path.closed
                && fill_attr != "none"
                && !fill_attr.starts_with("url(")
                && let Some(segs) = seam_segments.get(&element.id)
                && !segs.is_empty()
            {
                let seam_d: String = segs
                    .iter()
                    .map(|((x0, y0), (x1, y1))| format!("M {x0:.3} {y0:.3} L {x1:.3} {y1:.3}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                format!(
                    "<path d=\"{seam_d}\" fill=\"none\" data-d-seam=\"\" style=\"--d-sf:{fill_attr}\"/>"
                )
            } else {
                String::new()
            };
            out.push_str(&format!(
                "<svg width=\"100%\" height=\"100%\" viewBox=\"0 0 1000 1000\" preserveAspectRatio=\"none\" aria-hidden=\"true\" style=\"display:block;overflow:visible\">{defs}<path d=\"{d}\" fill=\"{fill_attr}\"{stroke_attr}{filter_attr}{editable_attrs}{preserved_fill}/>{seam_overlay}</svg>"
            ));
        }
        Code { language, source } => out.push_str(&format!(
            "<code data-language=\"{}\">{}</code>",
            escape(language),
            escape(source)
        )),
        _ => out.push_str(&escape(&element.text)),
    }
    for child in &element.children {
        markup(child, plan, owner_path, markers, initially_hidden, seam_segments, framed, class_names, out);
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
}

fn paints(colour: Option<&str>) -> bool {
    colour.is_some_and(crate::element_style::visible_paint)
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
        if element.kind.holds_children() {
            style.overflow.as_css()
        } else if !matches!(element.kind, ElementKind::Text)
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
        if rect.x.abs() > 0.01 || rect.y.abs() > 0.01 {
            css.set("position", "relative");
        } else {
            css.reset("position", "relative");
        }
        if rect.x.abs() > 0.01 {
            css.set("left", length(rect.x));
        } else {
            css.reset("left", length(0.0));
        }
        if rect.y.abs() > 0.01 {
            css.set("top", length(rect.y));
        } else {
            css.reset("top", length(0.0));
        }
    }
    css.set("width", width);
    css.set("height", height);
    let mut sizing = style.sizing.clone();
    if matches!(element.kind, ElementKind::Text) {
        let needs_box_width = text.align != TextAlign::Left
            || text.vertical_align != crate::elements::VerticalAlign::Top;
        if sizing.width == crate::elements::SizingMode::Fixed
            && !sizing.fixed_text_width && !needs_box_width
        {
            sizing.width = crate::elements::SizingMode::Fit;
        }
        let fixed_height = sizing.height == crate::elements::SizingMode::Fixed
            && sizing.fixed_text_height;
        if text.vertical_align == crate::elements::VerticalAlign::Top && !fixed_height {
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
            // Match the measured image box, including a single hugged axis.
            // A viewBox-only SVG has no browser intrinsic width in CSS pixels.
            crate::elements::SizingMode::Fit if element.kind == ElementKind::Image => {}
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
    if matches!(element.kind, ElementKind::Path { .. }) {
        css.reset("background", "transparent");
    } else {
        match style.fill.as_deref().filter(|value| paints(Some(value))) {
            Some(fill) => css.set("background", fill),
            None => css.reset("background", "transparent"),
        }
    }
    if crate::element_style::draws_border(&element.kind)
        && style.stroke.width > 0.0
        && paints(style.stroke.color.as_deref())
        && style.stroke.sides.any()
    {
        let stroke_val = format!(
            "{} {} {}",
            length(style.stroke.width),
            style.stroke.style.as_str(),
            style.stroke.color.as_deref().unwrap_or("transparent")
        );
        if style.stroke.sides.is_all() {
            css.set("border", stroke_val);
        } else {
            css.reset("border", "0 solid transparent");
            if style.stroke.sides.top {
                css.set("border-top", stroke_val.clone());
            }
            if style.stroke.sides.right {
                css.set("border-right", stroke_val.clone());
            }
            if style.stroke.sides.bottom {
                css.set("border-bottom", stroke_val.clone());
            }
            if style.stroke.sides.left {
                css.set("border-left", stroke_val);
            }
        }
    } else {
        css.reset("border", "0 solid transparent");
    }
    if matches!(element.kind, ElementKind::Ellipse) {
        css.set("border-radius", "50%");
    } else if matches!(element.kind, ElementKind::Path { .. }) {
        css.reset("border-radius", length(0.0));
    } else if let Some(radii) = style.corner_radii {
        if let Some(uniform) = radii.is_uniform() {
            if uniform != 0.0 {
                css.set("border-radius", length(uniform));
            } else {
                css.reset("border-radius", length(0.0));
            }
        } else {
            css.set(
                "border-radius",
                format!(
                    "{} {} {} {}",
                    length(radii.top_left),
                    length(radii.top_right),
                    length(radii.bottom_right),
                    length(radii.bottom_left)
                ),
            );
        }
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
    if style.clip_path.is_some() {
        css.set("clip-path", format!("url(#d-clip-{})", element.id));
    }
    let mut filter_parts: Vec<String> = Vec::new();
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
            crate::elements::ColorFilterKind::Tint(_) => {
                let pin = fonts.bind_pinned_tints.then(|| pinned_tint_id(style)).flatten();
                format!("url(#{})", pin.or_else(|| filter.tint_id()).expect("active tint"))
            }
        };
        filter_parts.push(value);
    }
    if style.layer_blur > 0.001 {
        filter_parts.push(format!("blur({})", length(style.layer_blur)));
    }
    if matches!(element.kind, ElementKind::Path { .. }) {
        for s in style
            .all_shadows()
            .into_iter()
            .filter(|s| !s.inset && (s.color_style.is_some() || paints(s.color.as_deref())))
        {
            let color = if let Some(id) = s.color_style {
                format!("var(--colour-{id})")
            } else {
                s.color.as_deref().unwrap_or("transparent").to_owned()
            };
            filter_parts.push(format!(
                "drop-shadow({} {} {} {color})",
                length(s.x),
                length(s.y),
                length(s.blur)
            ));
        }
    }
    if !filter_parts.is_empty() {
        css.set("filter", filter_parts.join(" "));
    } else {
        css.reset("filter", "none");
    }
    if style.backdrop_blur > 0.001 {
        let blur = format!("blur({})", length(style.backdrop_blur));
        css.set("backdrop-filter", blur.clone());
        css.set("-webkit-backdrop-filter", blur);
    }
    if !style.blend_mode.is_normal() {
        css.set("mix-blend-mode", style.blend_mode.as_str());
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
        if let Some(matrix) = style.artwork_transform {
            transform.push(' ');
            transform.push_str(&matrix.css());
            css.set("transform-origin", "center");
        }
        css.set("transform", transform);
    } else {
        css.reset("transform", "none");
    }
    if crate::element_style::draws_border(&element.kind) {
        let active_shadows: Vec<String> = style
            .all_shadows()
            .into_iter()
            .filter(|s| s.color_style.is_some() || paints(s.color.as_deref()))
            .map(|s| {
                let color = if let Some(id) = s.color_style {
                    format!("var(--colour-{id})")
                } else {
                    s.color.as_deref().unwrap_or("transparent").to_owned()
                };
                if !s.inset && s.spread == 0.0 {
                    format!("{} {} {} {color}", length(s.x), length(s.y), length(s.blur))
                } else {
                    let inset = if s.inset { "inset " } else { "" };
                    format!(
                        "{inset}{} {} {} {} {color}",
                        length(s.x),
                        length(s.y),
                        length(s.blur),
                        length(s.spread)
                    )
                }
            })
            .collect();
        if !active_shadows.is_empty() {
            css.set("box-shadow", active_shadows.join(", "));
        } else {
            css.reset("box-shadow", "none");
        }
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
        if crate::elements::CssGradient::parse(&text.color).is_some() {
            css.set("background", text.color.clone());
            css.set("-webkit-background-clip", "text");
            css.set("background-clip", "text");
            css.set("color", "transparent");
            css.set("-webkit-text-fill-color", "transparent");
        } else if text.color.eq_ignore_ascii_case(&defaults.color) {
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
    if let Some(id) = style.references.fill
        && !matches!(element.kind, ElementKind::Path { .. })
    {
        css.set("background", format!("var(--colour-{id})"));
    }
    if let Some(id) = style.references.stroke
        && crate::element_style::draws_border(&element.kind)
    {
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

/// Take only editable appearance/layout declarations from the same CSS mapping
/// as model artwork. Geometry, transforms, author markup and animation have
/// separate owners. The caller diffs this projection before/after an edit.
pub fn sidebar_style(element: &Element) -> BTreeMap<String, String> {
    let mut fonts = Fonts { system_only: true, ..Fonts::default() };
    let css = declarations(element, &ElementLayout::Free, &mut fonts);
    let mut props = BTreeMap::from([
        ("display".into(), "block".into()),
        ("min-width".into(), "0px".into()),
        ("min-height".into(), "0px".into()),
        ("max-width".into(), "none".into()),
        ("max-height".into(), "none".into()),
        ("padding".into(), padding_css(element).0.replace("var(--desegnos-unit)", "var(--desegnos-unit,1px)")),
        ("gap".into(), "0px".into()),
        ("flex-direction".into(), "row".into()),
        ("align-items".into(), "normal".into()),
        ("justify-content".into(), "normal".into()),
        ("flex-wrap".into(), "nowrap".into()),
        ("grid-template-columns".into(), "none".into()),
        ("box-shadow".into(), "none".into()),
        ("filter".into(), "none".into()),
        ("backdrop-filter".into(), "none".into()),
        ("visibility".into(), if element.visible { "visible" } else { "hidden" }.into()),
    ]);
    for (property, value, _) in css.effective() {
        let name = match property {
            "background" if crate::elements::CssGradient::parse(value).is_some() => "background",
            "background" => "background-color", // Do not drop an authored background image.
            "opacity" | "filter" | "backdrop-filter" | "-webkit-backdrop-filter"
            | "mix-blend-mode" | "overflow" | "border" | "border-top" | "border-right"
            | "border-bottom" | "border-left" | "border-color" | "border-radius" | "box-shadow"
            | "color" | "-webkit-background-clip" | "background-clip" | "-webkit-text-fill-color"
            | "font-family" | "font-size" | "font-weight" | "font-style"
            | "text-align" | "text-decoration" | "line-height" | "letter-spacing"
            | "display" | "gap" | "align-items" | "justify-content" | "flex-direction"
            | "flex-wrap" | "grid-template-columns" | "--desegnos-initial-display" => property,
            // The inspector's explicit limits are independent of the browser's
            // default max-content width of a text run.
            _ => continue,
        };
        props.insert(name.into(), value.replace("var(--desegnos-unit)", "var(--desegnos-unit,1px)"));
    }
    let sizing = &element.style.sizing;
    for (name, limit) in [("min-width", sizing.min_width), ("min-height", sizing.min_height),
        ("max-width", sizing.max_width), ("max-height", sizing.max_height)] {
        if let Some(value) = limit {
            props.insert(name.into(), format!("{value}px"));
        }
    }
    props
}

fn fmt_snippet_px(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 0.005 {
        format!("{}px", rounded.round() as i64)
    } else {
        let mut s = format!("{rounded:.2}");
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        format!("{s}px")
    }
}

fn replace_desegnos_units(value: &str) -> String {
    let prefix = "calc(";
    let suffix = " * var(--desegnos-unit))";
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find(prefix) {
        out.push_str(&rest[..start]);
        let after = &rest[start + prefix.len()..];
        if let Some(end) = after.find(suffix)
            && let Ok(num) = after[..end].trim().parse::<f64>()
        {
            out.push_str(&fmt_snippet_px(num));
            rest = &after[end + suffix.len()..];
            continue;
        }
        out.push_str(prefix);
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Produce standalone "Copy CSS" declaration lines from the exact same [`declarations`] mapping
/// that drives website export and [`sidebar_style`], resolving unit expressions to concrete `px`.
pub(crate) fn element_css_snippet_declarations(
    element: &Element,
    resolved_rect: crate::Rect,
    resolved_style: &crate::ElementStyle,
) -> Vec<String> {
    let mut snippet_el = element.clone();
    snippet_el.rect = resolved_rect;
    snippet_el.style = resolved_style.clone();
    snippet_el.style.sizing.width = crate::elements::SizingMode::Fixed;
    snippet_el.style.sizing.height = crate::elements::SizingMode::Fixed;
    snippet_el.style.sizing.fixed_text_width = true;
    snippet_el.style.sizing.fixed_text_height = true;
    snippet_el.style.references = Default::default();
    snippet_el.style.shadow.color_style = None;
    for shadow in &mut snippet_el.style.shadows {
        shadow.color_style = None;
    }

    let mut fonts = Fonts {
        system_only: true,
        ..Fonts::default()
    };
    let css = declarations(&snippet_el, &ElementLayout::Free, &mut fonts);
    let has_text = matches!(
        element.kind,
        ElementKind::Text
            | ElementKind::Button
            | ElementKind::Link
            | ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio
    ) || !element.text.trim().is_empty();
    let default_text_color = crate::elements::ElementTextStyle::default().color;

    let mut decls = Vec::new();
    for (property, raw_value, reset) in css.effective() {
        if reset {
            continue;
        }
        let value = replace_desegnos_units(raw_value);
        match property {
            "position"
            | "left"
            | "top"
            | "--desegnos-initial-display"
            | "white-space"
            | "grid-auto-rows"
            | "cursor"
            | "object-fit" => continue,
            p if p.starts_with("--text-") => continue,
            "flex" if value == "0 0 auto" => continue,
            "height" if element.kind == ElementKind::Line => continue,
            "display" => {
                if !matches!(element.layout, ElementLayout::Free) {
                    decls.push(format!("display: {value};"));
                }
            }
            "align-items" | "justify-content" | "flex-direction" | "flex-wrap" | "gap"
            | "grid-template-columns" => {
                if !matches!(element.layout, ElementLayout::Free) {
                    let formatted = if property == "grid-template-columns" {
                        value.replace("),", "), ").replace(",m", ", m")
                    } else {
                        value
                    };
                    decls.push(format!("{property}: {formatted};"));
                }
            }
            "padding" => {
                if let Some(pad) = snippet_el.style.padding {
                    if pad.top > 0.0 || pad.right > 0.0 || pad.bottom > 0.0 || pad.left > 0.0 {
                        let collapsed = if (pad.top - pad.right).abs() < 1e-6
                            && (pad.right - pad.bottom).abs() < 1e-6
                            && (pad.bottom - pad.left).abs() < 1e-6
                        {
                            fmt_snippet_px(pad.top)
                        } else if (pad.top - pad.bottom).abs() < 1e-6
                            && (pad.left - pad.right).abs() < 1e-6
                        {
                            format!("{} {}", fmt_snippet_px(pad.top), fmt_snippet_px(pad.right))
                        } else {
                            value
                        };
                        decls.push(format!("padding: {collapsed};"));
                    }
                } else {
                    let parts: Vec<&str> = value.split_whitespace().collect();
                    if !(parts.len() == 4 && parts.iter().all(|p| *p == "0px")) {
                        decls.push(format!("padding: {value};"));
                    }
                }
            }
            "background" => {
                if value.to_ascii_lowercase().contains("gradient(") {
                    decls.push(format!("background: {value};"));
                } else {
                    decls.push(format!("background-color: {value};"));
                }
            }
            "border" if value == "0 solid transparent" => continue,
            "filter" | "transform" if value == "none" => continue,
            "-webkit-backdrop-filter" => continue,
            "transform" => {
                let normalized = value.replace("scale(-1,1)", "scaleX(-1)").replace("scale(1,-1)", "scaleY(-1)");
                decls.push(format!("transform: {normalized};"));
            }
            "text-decoration" if value == "none" => continue,
            "color" if has_text && resolved_style.text_style.color.eq_ignore_ascii_case(&default_text_color) && value.eq_ignore_ascii_case(&default_text_color) => {
                decls.push(format!("color: {value};"));
            }
            p if p.starts_with("font-")
                || matches!(
                    p,
                    "color" | "line-height" | "letter-spacing" | "text-align" | "text-decoration"
                ) =>
            {
                if has_text {
                    decls.push(format!("{property}: {value};"));
                }
            }
            _ => decls.push(format!("{property}: {value};")),
        }
    }

    if has_text {
        let ts = &resolved_style.text_style;
        let mut insert_if_missing = |prefix: &str, line: String| {
            if !decls.iter().any(|d| d.starts_with(prefix)) {
                decls.push(line);
            }
        };
        insert_if_missing("color:", format!("color: {};", ts.color));
        insert_if_missing("font-family:", format!("font-family: {};", ts.font_family));
        insert_if_missing("font-size:", format!("font-size: {};", fmt_snippet_px(ts.size)));
        insert_if_missing("font-weight:", format!("font-weight: {};", ts.weight));
        insert_if_missing(
            "line-height:",
            format!("line-height: {};", {
                let mut s = format!("{:.3}", (ts.line_height * 1000.0).round() / 1000.0);
                while s.ends_with('0') {
                    s.pop();
                }
                if s.ends_with('.') {
                    s.pop();
                }
                s
            }),
        );
    }
    for (name, limit) in [
        ("min-width", resolved_style.sizing.min_width),
        ("max-width", resolved_style.sizing.max_width),
        ("min-height", resolved_style.sizing.min_height),
        ("max-height", resolved_style.sizing.max_height),
    ] {
        if let Some(val) = limit
            && !decls.iter().any(|d| d.starts_with(&format!("{name}:")))
        {
            decls.push(format!("{name}: {};", fmt_snippet_px(val)));
        }
    }
    decls
}

pub(crate) fn boundary_height(size: &crate::model::PageSize, elements: &[Element]) -> f64 {
    if matches!(size.kind, crate::model::BoundaryKind::Page) {
        elements
            .iter()
            .filter(|element| element.visible)
            .fold(size.height as f64, |height, element| {
                height.max(element.rect.y + element.rect.height)
            })
    } else {
        size.height as f64
    }
}

pub(crate) fn boundary_unit(width: u32) -> String {
    format!("calc(100cqw / {width})")
}

fn page_declarations(
    size: &crate::model::PageSize,
    elements: &[Element],
    page: &crate::model::Page,
) -> Declarations {
    let mut css = Declarations::new();
    css.set("--desegnos-unit", boundary_unit(size.width));
    css.set("height", length(boundary_height(size, elements)));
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

/// WebKit only resolves SVG filters in the same document. Keep the generated
/// definitions out of saved PageCode and include them in each rendered layout.
const PINNED_TINT_PREFIX: &str = "desegnos-tint-pin-";

pub(crate) fn pinned_tint_id(style: &crate::ElementStyle) -> Option<String> {
    let pin = style.references.tint?;
    let filter = style.color_filter?;
    (filter.strength > 0.001 && matches!(filter.kind, crate::ColorFilterKind::Tint(_)))
        .then(|| format!("{PINNED_TINT_PREFIX}{}-{:016x}", pin.simple(), filter.strength.to_bits()))
}

/// A reserved, generated source filter can keep its identity while its SVG
/// matrix follows the current project colour. Filters authored by hand are
/// left untouched; CSS filter ordering (including blur) need not be rewritten.
pub(super) fn refresh_document_pinned_tints(project: &Project, html: &str, materialized_palette:bool) -> Option<String> {
    let refreshed=update_document_pinned_tints(html, |pin| {
        let style = project.styles.colours.iter().find(|style| style.id == pin)?;
        Some((crate::ColorFilterKind::tint_from_hex(&style.value)?, false))
    });
    if !materialized_palette||project.styles.tokens.dark_colours.is_empty()||!html.contains("data-desegnos-pinned-tint"){return refreshed}
    let doc=dom_query::Document::from(refreshed.as_deref().unwrap_or(html));
    let mut changed=false;
    for node in doc.select("svg[data-desegnos-tint-defs] filter[data-desegnos-pinned-tint]").nodes(){
        let Some(raw_id)=node.attr("id")else{continue};
        let Some((pin,bits))=raw_id.strip_prefix(PINNED_TINT_PREFIX).and_then(|s|s.rsplit_once('-'))else{continue};
        let Ok(pin)=Uuid::parse_str(pin)else{continue};
        if project.styles.dark_colour_style(pin).is_none(){continue}
        let Ok(bits)=u64::from_str_radix(bits,16)else{continue};
        let strength=f64::from_bits(bits);
        if !(0.001..=1.).contains(&strength){continue}
        // Same premultiplied RGB/alpha as the committed matrix: retain
        // source*(1-tintAlpha), add tint*sourceAlpha. CSS flood colour
        // follows the actual token cascade in both media modes without JS.
        node.set_html(format!(r#"<feFlood style="flood-color:var(--colour-{pin});flood-opacity:{strength}" result="ink"></feFlood><feComposite in="SourceGraphic" in2="ink" operator="out" result="base"></feComposite><feComposite in="ink" in2="SourceAlpha" operator="in" result="paint"></feComposite><feComposite in="base" in2="paint" operator="arithmetic" k2="1" k3="1"></feComposite>"#));
        changed=true;
    }
    if changed{Some(doc.html().to_string())}else{refreshed}
}

/// Detach this pin while preserving its currently evaluated tint, including
/// the existing CSS filter URL, strength, blur and ordering.
pub(crate) fn freeze_document_pinned_tints(html: &str, pin: Uuid, colour: &str) -> Option<String> {
    let tint = crate::ColorFilterKind::tint_from_hex(colour)?;
    update_document_pinned_tints(html, |candidate| (candidate == pin).then_some((tint, true)))
}

fn update_document_pinned_tints(
    html: &str,
    tint: impl Fn(Uuid) -> Option<(crate::ColorFilterKind, bool)>,
) -> Option<String> {
    if !html.contains("data-desegnos-pinned-tint") {
        return None;
    }
    let doc = dom_query::Document::from(html);
    let mut changed = false;
    for node in doc
        .select("svg[data-desegnos-tint-defs] filter[data-desegnos-pinned-tint]").nodes()
    {
        let Some(raw_id) = node.attr("id") else { continue };
        let Some((pin, bits)) = raw_id.strip_prefix(PINNED_TINT_PREFIX)
            .and_then(|tail| tail.rsplit_once('-')) else { continue };
        let Ok(pin) = Uuid::parse_str(pin) else { continue };
        let Ok(bits) = u64::from_str_radix(bits, 16) else { continue };
        let strength = f64::from_bits(bits);
        if !(0.001..=1.0).contains(&strength) {
            continue;
        }
        let Some((kind, detach)) = tint(pin) else { continue };
        let Some(matrix) = node.children_it(false).find(|child| {
            child.node_name().is_some_and(|name| name.eq_ignore_ascii_case("feColorMatrix"))
        }) else { continue };
        let values = crate::ColorFilter { kind, strength }.matrix()
            .iter().map(|value| format!("{value:.4}")).collect::<Vec<_>>().join(" ");
        if matrix.attr("values").is_none_or(|previous| previous.as_ref() != values.as_str()) {
            matrix.set_attr("values", &values);
            changed = true;
        }
        if detach {
            if let Some(hex) = kind.tint_hex() {
                node.set_attr("data-desegnos-tint-literal", &hex);
            }
            node.remove_attr("data-desegnos-pinned-tint");
            changed = true;
        }
    }
    changed.then(|| doc.html().to_string())
}

fn tint_definitions(elements: &[Element], bind_pinned_tints: bool) -> Option<String> {
    fn collect(
        elements: &[Element],
        filters: &mut BTreeMap<String, crate::ColorFilter>,
        clips: &mut BTreeMap<Uuid, crate::elements::VectorPath>,
        bind_pinned_tints: bool,
    ) {
        for element in elements {
            if let Some(filter) = element.style.color_filter
                && let Some(id) = bind_pinned_tints
                    .then(|| pinned_tint_id(&element.style)).flatten().or_else(|| filter.tint_id())
            {
                filters.insert(id, filter);
            }
            if let Some(clip) = &element.style.clip_path {
                clips.insert(element.id, clip.clone());
            }
            collect(&element.children, filters, clips, bind_pinned_tints);
        }
    }
    let mut filters = BTreeMap::new();
    let mut clips = BTreeMap::new();
    collect(elements, &mut filters, &mut clips, bind_pinned_tints);
    if filters.is_empty() && clips.is_empty() {
        return None;
    }
    let mut svg = String::from(
        r#"<svg data-desegnos-tint-defs="" aria-hidden="true" width="0" height="0" style="position:absolute;pointer-events:none"><defs>"#,
    );
    for (id, filter) in filters {
        let definition = filter.svg_definition(&id);
        if id.starts_with(PINNED_TINT_PREFIX) {
            svg.push_str(&definition.replacen("<filter ", "<filter data-desegnos-pinned-tint=\"\" ", 1));
        } else {
            svg.push_str(&definition);
        }
    }
    for (id, clip) in clips {
        let clip_d = crate::document_vector::project_document_clip_d(&clip);
        svg.push_str(&format!(
            "<clipPath id=\"d-clip-{id}\" clipPathUnits=\"objectBoundingBox\"><path d=\"{clip_d}\"/></clipPath>"
        ));
    }
    svg.push_str("</defs></svg>");
    Some(svg)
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
    layout: Uuid,
    authored_css: &str,
    html: &str,
) -> String {
    let layout_width = page
        .size(layout)
        .map_or(1440.0, |size| f64::from(size.width));
    fn declarations(
        elements: &[Element],
        authored_css: &str,
        html: &str,
        layout_width: f64,
        css: &mut String,
    ) {
        use std::fmt::Write;
        for element in elements {
            if let Some(art) = element.style.artwork_transform {
                let id = element.id;
                let matrix = element.artwork_transform().css();
                if art == crate::ArtworkTransform::IDENTITY {
                    if let Some(authored) = crate::authored_geometry::authored_transform_declaration(
                        html,
                        authored_css,
                        id,
                        layout_width,
                    ) {
                        writeln!(
                            css,
                            "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{transform:{authored} {matrix}!important;}}"
                        )
                        .expect("writing to string");
                    } else {
                        writeln!(
                            css,
                            "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{transform:{matrix}!important;}}"
                        )
                        .expect("writing to string");
                    }
                } else {
                    writeln!(
                        css,
                        "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{transform:{matrix}!important;transform-origin:center!important;}}"
                    )
                    .expect("writing to string");
                }
            }
            if element.style.clip_path.is_some() {
                css.push_str(&crate::document_vector::clip_rule(element.id));
            }
            declarations(&element.children, authored_css, html, layout_width, css);
        }
    }
    let elements = crate::elements::resolve_layout_elements(project, page, layout);
    let mut css = crate::authored_geometry::inherited_placement_css(authored_css, html, &elements);
    declarations(&elements, authored_css, html, layout_width, &mut css);
    if !css.is_empty() {
        css.insert(0, '\n');
    }
    css
}

const EMBED_QUERY: &str = "new URLSearchParams(location.search).get('__desegnosEmbed')";
const EMBED_FROM_SHELL: &str = "||(()=>{try{return new URLSearchParams(parent.location.search).get('__desegnosEmbed')}catch{try{return new URL(document.referrer).searchParams.get('__desegnosEmbed')}catch{return ''}}})()";

/// The inspector can only retarget an iframe that already uses the scoped
/// generated runtime, not one whose author supplied a different script.
pub(crate) fn contains_managed_embed_guard(html: &str, page: Uuid) -> bool {
    [false, true].into_iter().any(|framed| {
        let guard = embed_guard(html, page, framed);
        !guard.is_empty() && html.contains(&guard)
    })
}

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
    pub layout: &'a crate::model::PageSize,
    pub html_file: &'a str,
    pub css_file: &'a str,
    pub scheme: &'a str,
    pub max_width: Option<u32>,
    pub framed: bool,
    pub bind_pinned_tints: bool,
}

/// Compile explicit model slots in an authored document. Untracked or
/// deliberately omitted model layers in existing authored pages stay omitted.
pub(super) fn render_model_slots(
    project: &Project,
    plan: &ExportPlan,
    target: WebPage<'_>,
    html: String,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> (String, String) {
    use crate::code_index::{MODEL_SLOT, focused_page_html};
    if !crate::code_index::contains_model_slot_marker(&html) {
        return (html, String::new());
    }
    let ids: Vec<Uuid> = dom_query::Document::from(html.as_str())
        .select(&format!("template[{MODEL_SLOT}][data-d]")).nodes().iter()
        .filter_map(|node| Uuid::parse_str(&node.attr("data-d")?).ok())
        .collect();
    if ids.is_empty() {
        return (html, String::new());
    }
    let elements = crate::elements::resolve_layout_elements(project, target.page, target.layout.id);
    fn visit<'a>(
        elements: &'a [Element], parent: &'a ElementLayout,
        by_id: &mut BTreeMap<Uuid, (&'a Element, &'a ElementLayout)>,
    ) {
        for element in elements {
            by_id.insert(element.id, (element, parent));
            visit(&element.children, &element.layout, by_id);
        }
    }
    let mut by_id = BTreeMap::new();
    visit(&elements, &ElementLayout::Free, &mut by_id);
    let reserved = target
        .layout
        .code()
        .map(|code| collect_existing_css_classes(&code.css))
        .unwrap_or_default();
    let class_names = build_class_names(&elements, &reserved);
    let mut fonts = Fonts { bind_pinned_tints: target.bind_pinned_tints, ..Fonts::default() };
    let mut declarations = BTreeMap::new();
    let mut edits = BTreeMap::new();
    for slot in focused_page_html(&html, &ids) {
        if !slot.opening_tag.to_ascii_lowercase().starts_with("<template")
            || !slot.opening_tag.to_ascii_lowercase().contains(MODEL_SLOT)
            || slot.opening_tag.len() == slot.element.len()
        {
            continue;
        }
        let mut fragment = String::new();
        if let Some((element, parent)) = by_id.get(&slot.id).copied() {
            let one = std::slice::from_ref(element);
            let hidden = initially_hidden_ids(one).into_iter().collect();
            collect_fonts(element, &mut fonts);
            rules(one, parent, &mut fonts, &mut declarations);
            let seam_segments = collect_touching_seam_segments(&elements);
            markup(element, plan, &target.page.path, markers, &hidden, &seam_segments, target.framed, &class_names, &mut fragment);
            fragment = fragment.replacen(" class=\"", " class=\"desegnos-model-layer ", 1)
                .replacen(" data-desegnos-id=", &format!(" data-d=\"{}\" data-desegnos-id=", slot.id), 1);
        }
        let at = slot.element.as_ptr() as usize - html.as_ptr() as usize;
        edits.insert(at, (at + slot.element.len(), fragment));
    }
    if edits.is_empty() {
        return (html, String::new());
    }
    let mut projected = String::with_capacity(html.len());
    let mut offset = 0;
    for (start, (end, fragment)) in edits {
        if start >= offset {
            projected.push_str(&html[offset..start]);
            projected.push_str(&fragment);
            offset = end;
        }
    }
    projected.push_str(&html[offset..]);
    if !html.contains("data-desegnos-embed-src") && projected.contains("data-desegnos-embed-src") {
        let guard = embed_guard(&projected, target.page.id, target.framed);
        if let Some(at) = projected.to_ascii_lowercase().rfind("</body") {
            projected.insert_str(at, &guard);
        } else {
            projected.push_str(&guard);
        }
    }
    if declarations.is_empty() {
        return (projected, String::new());
    }
    // Only model-projected artwork gets the native resets. Authored CSS has
    // precedence even with a low-specificity selector.
    let mut css = String::from("\n@layer desegnos-model {\n");
    css.push_str(&fonts.css());
    css.push_str(".desegnos-model-layer{--desegnos-unit:1px;}\n");
    css.push_str(":where(.desegnos-model-layer,.desegnos-model-layer [data-desegnos-id],.desegnos-model-layer [class^=\"d-\"]){");
    for (property, value) in common_declarations(&mut fonts) {
        css.push_str(&format!("{property}:{value};"));
    }
    css.push_str("}\n");
    for (id, values) in declarations {
        css.push_str(&format!(".{}{{{}}}\n", class_for(id, &class_names), values.block()));
    }
    css.push_str("}\n");
    for face in fonts.faces.into_values() {
        files.insert(face.asset, face.bytes);
    }
    (projected, css)
}

/// Materialize `<template data-d="..." data-desegnos-model></template>` placeholders
/// in a layout's authored `PageCode` into real editable HTML elements and readable CSS rules.
pub fn materialize_model_slots(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    code: &crate::PageCode,
) -> (crate::PageCode, usize) {
    use crate::code_index::{MODEL_SLOT, focused_page_html};

    if !crate::code_index::contains_model_slot_marker(&code.html) {
        return (code.clone(), 0);
    }
    let Ok(page) = project.page(page_id) else {
        return (code.clone(), 0);
    };
    if page.size(size_id).is_none() {
        return (code.clone(), 0);
    }
    let ids: Vec<Uuid> = dom_query::Document::from(code.html.as_str())
        .select(&format!("template[{MODEL_SLOT}][data-d]"))
        .nodes()
        .iter()
        .filter_map(|node| Uuid::parse_str(&node.attr("data-d")?).ok())
        .collect();
    if ids.is_empty() {
        return (code.clone(), 0);
    }
    let slots: Vec<_> = focused_page_html(&code.html, &ids).into_iter().filter(|slot| {
        slot.opening_tag.to_ascii_lowercase().starts_with("<template")
            && slot.opening_tag.to_ascii_lowercase().contains(MODEL_SLOT)
            && slot.opening_tag.len() != slot.element.len()
    }).collect();
    let ids: Vec<_> = slots.iter().map(|slot| slot.id).collect();
    let Some((fragments, css)) = render_legacy_fragments(project, page_id, size_id, code, &ids) else {
        return (code.clone(), 0);
    };
    let mut edits = BTreeMap::new();
    let mut materialized = 0;
    for slot in slots {
        if let Some(fragment) = fragments.get(&slot.id) {
            let at = slot.element.as_ptr() as usize - code.html.as_ptr() as usize;
            edits.insert(at, (at + slot.element.len(), fragment));
            materialized += 1;
        }
    }
    if materialized == 0 { return (code.clone(), 0); }

    let mut html = String::with_capacity(code.html.len() + materialized * 64);
    let mut offset = 0;
    for (start, (end, fragment)) in edits {
        if start >= offset {
            html.push_str(&code.html[offset..start]);
            html.push_str(fragment);
            offset = end;
        }
    }
    html.push_str(&code.html[offset..]);

    let html = attach_linked_slot_ids_for_layout(project, page_id, size_id, &html);
    (
        crate::PageCode {
            html,
            css,
            js: code.js.clone(),
        },
        materialized,
    )
}

/// Render known native layer IDs into authored fragments without creating
/// placeholders. This is shared with the historical slot decoder so both
/// paths use the same class allocation, fonts and scoped compatibility CSS.
pub(crate) fn render_legacy_fragments(
    project: &Project, page_id: Uuid, size_id: Uuid, code: &crate::PageCode, ids: &[Uuid],
) -> Option<(BTreeMap<Uuid, String>, String)> {
    let page = project.page(page_id).ok()?;
    page.size(size_id)?;
    // Build a layout-local single-size project slice so duplicate widths on sibling layouts
    // never block editor Code Format/Clean up while website export still rejects them.
    let mut local_project = project.clone();
    if let Ok(local_page) = local_project.page_mut(page_id) {
        local_page.sizes.retain(|s| s.id == size_id);
    }
    let Ok(plan) = crate::export::plan_export(&local_project, &[page_id], Uuid::new_v4()) else {
        return None;
    };
    let elements = crate::elements::resolve_layout_elements(project, page, size_id);
    fn visit<'a>(
        elements: &'a [Element],
        parent: &'a ElementLayout,
        by_id: &mut BTreeMap<Uuid, (&'a Element, &'a ElementLayout)>,
    ) {
        for element in elements {
            by_id.insert(element.id, (element, parent));
            visit(&element.children, &element.layout, by_id);
        }
    }
    let mut by_id = BTreeMap::new();
    visit(&elements, &ElementLayout::Free, &mut by_id);
    let reserved = collect_existing_css_classes(&code.css);
    let class_names = build_class_names(&elements, &reserved);
    let markers = BTreeMap::new();
    let mut fonts = Fonts::default();
    let mut declarations = BTreeMap::new();
    let mut fragments = BTreeMap::new();
    for &id in ids {
        let Some((element, parent)) = by_id.get(&id).copied() else { continue };
        let one = std::slice::from_ref(element);
        let hidden = initially_hidden_ids(one).into_iter().collect();
        collect_fonts(element, &mut fonts);
        rules(one, parent, &mut fonts, &mut declarations);
        let mut fragment = String::new();
        let seam_segments = SeamSegmentsMap::new();
        markup(
            element,
            &plan,
            &page.path,
            &markers,
            &hidden,
            &seam_segments,
            false,
            &class_names,
            &mut fragment,
        );
        fragment = fragment.replacen(
            " data-desegnos-id=",
            &format!(" data-desegnos-layer data-d=\"{}\" data-desegnos-id=", id),
            1,
        );
        fragments.insert(id, fragment);
    }
    let mut css = code.css.clone();
    if !declarations.is_empty() {
        // Scope the base model reset strictly to materialized `[data-desegnos-layer]`
        // roots and their descendants so expanding an inserted layer never alters
        // existing authored elements on the page.
        const MODEL_RESET_SELECTOR: &str =
            ":where([data-desegnos-layer],[data-desegnos-layer] [data-desegnos-id])";
        if !css.contains(MODEL_RESET_SELECTOR) {
            let mut prefix = String::new();
            if !css.contains("--desegnos-unit") {
                prefix.push_str(":where([data-desegnos-layer]){--desegnos-unit:1px;}\n");
            }
            prefix.push_str(MODEL_RESET_SELECTOR);
            prefix.push('{');
            for (property, value) in common_declarations(&mut fonts) {
                prefix.push_str(&format!("{property}:{value};"));
            }
            prefix.push_str("}\n");
            css.insert_str(0, &prefix);
        }
        if !css.is_empty() && !css.ends_with('\n') {
            css.push('\n');
        }
        let font_css = fonts.css();
        if !font_css.is_empty() && !css.contains(font_css.trim()) {
            css.push_str(&font_css);
        }
        for (id, values) in declarations {
            css.push_str(&format!(
                ".{} {{{}}}\n",
                class_for(id, &class_names),
                values.block()
            ));
        }
    }

    Some((fragments, css))
}

/// Render a transient tool result directly into document source. The
/// draft Elements aren't installed in PageSize, not even as model slots.
pub(crate) fn document_insert_fragment(
    project: &Project, page: &crate::Page, code: &crate::PageCode, drafts: &[Element],
    parent_layout: &ElementLayout,
) -> crate::Result<(String, String)> {
    let mut plan = crate::export::plan_canvas_export(project, &[page.id], Uuid::new_v4())?;
    let mut pictures = BTreeSet::new();
    crate::project_assets::collect_element_pictures(drafts, &mut pictures);
    for picture_id in pictures {
        if !plan.assets.iter().any(|asset| asset.picture_id == picture_id)
            && let Some(mime) = project.picture_mime(picture_id)
        {
            plan.assets.push(crate::export::ExportAssetPlan {
                picture_id, path: crate::export::picture_export_path_for_mime(picture_id, Some(&mime)),
                name: picture_id.to_string(),
            });
        }
    }
    let elements = crate::elements::resolve_elements(project, drafts);
    let class_names = build_class_names(&elements, &collect_existing_css_classes(&code.css));
    let hidden = initially_hidden_ids(&elements).into_iter().collect();
    let mut html = String::new();
    let mut fonts = Fonts { system_only: true, ..Fonts::default() };
    for element in &elements {
        collect_fonts(element, &mut fonts);
        markup(
            element, &plan, &page.path, &BTreeMap::new(), &hidden, &SeamSegmentsMap::new(),
            false, &class_names, &mut html,
        );
    }
    annotate_document_layers(&elements,&mut html,true,Default::default())?;
    crate::document_component::bind_components_in_fragment(project, drafts, &mut html)?;
    let mut declarations = BTreeMap::new();
    rules(&elements, parent_layout, &mut fonts, &mut declarations);
    let mut css = String::new();
    const RESET: &str = ":where([data-desegnos-layer])";
    css.push_str(&format!("\n{RESET}{{--desegnos-unit:1px;"));
    for (property, value) in common_declarations(&mut fonts) {
        css.push_str(&format!("{property}:{value};"));
    }
    css.push_str("}\n");
    for (id, values) in declarations {
        css.push_str(&format!(".{}{{{}}}\n", class_for(id, &class_names), values.block()));
    }
    Ok((html, css))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct IsolatedLayerMetadata {
    pub(crate) name: bool,
    pub(crate) private_name: bool,
    pub(crate) lock: bool,
    pub(crate) private_lock: bool,
    pub(crate) kind: bool,
    pub(crate) private_kind: bool,
    pub(crate) visibility: bool,
    pub(crate) private_visibility: bool,
}

pub(crate) fn layer_kind_token(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Box => "box",
        ElementKind::Group => "group",
        ElementKind::Ellipse => "ellipse",
        ElementKind::Line => "line",
        ElementKind::Path { .. } => "path",
        ElementKind::Text => "text",
        ElementKind::Button => "button",
        ElementKind::Link => "link",
        ElementKind::Image => "image",
        ElementKind::Checkbox => "checkbox",
        ElementKind::Radio => "radio",
        ElementKind::Input { .. } => "input",
        ElementKind::Textarea => "textarea",
        ElementKind::Audio => "audio",
        ElementKind::Video => "video",
        ElementKind::Embed => "embed",
        ElementKind::Select { .. } => "select",
        ElementKind::Code { .. } => "code",
    }
}

pub(crate) fn annotate_document_layers(
    nodes: &[Element], html: &mut String, inserted: bool, isolate: IsolatedLayerMetadata,
) -> crate::Result<()> {
        for node in nodes {
            let id = node.id.to_string();
            let kind = layer_kind_token(&node.kind);
            let mut attrs = Vec::new();
            if inserted {
                attrs.extend([("data-d", Some(id.as_str())), ("data-desegnos-layer", Some(""))]);
            }
            let semantic_media_tag = match kind {
                "audio" | "video" => Some(kind),
                "embed" => Some("iframe"),
                _ => None,
            };
            let already_semantic = semantic_media_tag.is_some_and(|tag|
                crate::code_index::focused_page_html(html,&[node.id]).first().is_some_and(|source| {
                    source.opening_tag.trim_start_matches('<')
                        .split(|ch: char| ch.is_ascii_whitespace() || ch=='>' || ch=='/')
                        .next().is_some_and(|name|name.eq_ignore_ascii_case(tag))
                })
            );
            // A native media tag is already a semantic hook. Add kind
            // metadata only for wrapped author controls, not old bare embeds.
            if !already_semantic && !isolate.private_kind {
                let kind_key=if isolate.kind {crate::layer_index::ISOLATED_EDITOR_KIND} else {"data-d-kind"};
                attrs.push((kind_key,Some(kind)));
            }
            if !isolate.private_name {
                if let Some(name) = &node.name {
                    let key=if isolate.name { crate::layer_index::ISOLATED_EDITOR_LABEL } else { "data-d-name" };
                    attrs.push((key,Some(name)));
                } else if isolate.name {
                    attrs.push((crate::layer_index::ISOLATED_EDITOR_LABEL,Some("")));
                }
            }
            if !isolate.private_lock {
                if isolate.lock {
                    attrs.push((crate::layer_index::ISOLATED_EDITOR_LOCK,Some(if node.locked {"true"} else {"false"})));
                } else if node.locked { attrs.push(("data-d-locked",Some("true"))); }
            }
            if !isolate.private_visibility {
                if isolate.visibility {
                    attrs.push((crate::layer_index::ISOLATED_EDITOR_VISIBLE, Some(if node.visible { "true" } else { "false" })));
                } else if !node.visible {
                    attrs.push(("data-d-visible", Some("false")));
                    if inserted { attrs.push(("hidden", Some(""))); }
                }
            }
            *html = crate::code_index::patch_layer_attributes(html, node.id, &attrs)?;
            annotate_document_layers(&node.children, html, inserted,isolate)?;
        }
        Ok(())
    }

fn collect_existing_css_classes(css: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphabetic() {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-' || bytes[end] == b'_')
            {
                end += 1;
            }
            out.insert(css[start..end].to_owned());
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

fn embed_guard(html: &str, page: Uuid, framed: bool) -> String {
    if !html.contains("data-desegnos-embed-src") {
        return String::new();
    }
    let from_shell = if framed { EMBED_FROM_SHELL } else { "" };
    format!(
        r#"<script>(()=>{{const chain=({EMBED_QUERY}{from_shell}||'').split(',').filter(Boolean);if(chain.length>={depth})return;chain.push('{page}');for(const frame of document.querySelectorAll('[data-desegnos-embed-src]')){{if(chain.includes(frame.dataset.desegnosEmbedPage))continue;const url=new URL(frame.dataset.desegnosEmbedSrc,location.href);url.searchParams.set('__desegnosEmbed',chain.join(','));frame.src=url.href;}}}})();</script>"#,
        depth = crate::limits::MAX_EMBED_DEPTH - 1,
    )
}

pub(super) fn render_page(
    project: &Project,
    plan: &ExportPlan,
    target: WebPage<'_>,
    behaviours: bool,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Option<String> {
    let elements = crate::elements::resolve_layout_elements(project, target.page, target.layout.id);
    render_page_artwork(project, plan, target, behaviours, markers, files, &elements)
}

pub(super) fn render_page_artwork(
    project: &Project,
    plan: &ExportPlan,
    target: WebPage<'_>,
    behaviours: bool,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    files: &mut BTreeMap<String, Vec<u8>>,
    elements: &[Element],
) -> Option<String> {
    let WebPage {
        page,
        layout,
        html_file,
        css_file,
        scheme,
        max_width,
        framed,
        ..
    } = target;
    let reserved = target
        .layout
        .code()
        .map(|code| collect_existing_css_classes(&code.css))
        .unwrap_or_default();
    let class_names = build_class_names(elements, &reserved);
    let mut fonts = Fonts { bind_pinned_tints: target.bind_pinned_tints, ..Fonts::default() };
    for element in elements {
        collect_fonts(element, &mut fonts);
    }
    for text in &project.styles.text {
        fonts.family(&text.font_family, text.weight, text.italic);
    }
    let initially_hidden = initially_hidden_ids(elements).into_iter().collect();
    let seam_segments = collect_touching_seam_segments(elements);
    let mut html = String::new();
    for element in elements {
        markup(element, plan, &page.path, markers, &initially_hidden, &seam_segments, framed, &class_names, &mut html);
    }
    let mut css = format!(
        "html,body{{margin:0;padding:0;overflow-x:clip;}}\n.desegnos-viewport{{container-type:inline-size;width:100%;max-width:{}px;margin:0 auto;overflow-x:clip;}}\n.desegnos-page{{position:relative;width:100%;isolation:isolate;}}\n",
        max_width.unwrap_or(layout.width)
    );
    css.push_str("[data-desegnos-id][hidden]{display:none!important;}\n");
    if plan.assets.iter().any(|asset| asset.path.ends_with(".svg")) {
        css.push_str("img[data-desegnos-id][src$=\".svg\"]{object-fit:contain;}\n");
    }
    css.push_str(&fonts.css());
    css.push_str(&format!(":root{{color-scheme:{scheme};"));
    for colour in &project.styles.colours {
        css.push_str(&format!("--colour-{}:{};", colour.id, colour.value));
        css.push_str(&format!(
            "--token-{}:{};",
            token_slug(&colour.name),
            colour.value
        ));
    }
    for entry in project
        .styles
        .tokens
        .spacing
        .iter()
        .chain(project.styles.tokens.radii.iter())
        .chain(project.styles.tokens.shadows.iter())
    {
        css.push_str(&format!(
            "--token-{}:{};",
            token_slug(&entry.name),
            entry.value.trim()
        ));
    }
    for text in &project.styles.text {
        let family = fonts.family(&text.font_family, text.weight, text.italic);
        css.push_str(&format!("--text-{}-font-family:{};--text-{}-font-size:{}px;--text-{}-font-weight:{};--text-{}-line-height:{};--text-{}-letter-spacing:{}px;--text-{}-font-style:{};", text.id, family, text.id, text.size, text.id, text.weight, text.id, text.line_height, text.id, text.letter_spacing, text.id, if text.italic { "italic" } else { "normal" }));
    }
    css.push_str("}\n");
    css.push_str(":where(.desegnos-page [data-desegnos-id]),[class^=\"d-\"]{");
    for (property, value) in common_declarations(&mut fonts) {
        css.push_str(&format!("{property}:{value};"));
    }
    css.push_str("}\n");
    css.push_str(&format!("/* size:{} */\n", layout.id));
    let page_css = page_declarations(layout, elements, page);
    css.push_str(&format!(".desegnos-page{{{}}}\n", page_css.block()));
    let mut sorted = BTreeMap::new();
    rules(elements, &ElementLayout::Free, &mut fonts, &mut sorted);
    fn apply_box_images(
        elements: &[Element],
        plan: &ExportPlan,
        sorted: &mut BTreeMap<Uuid, Declarations>,
    ) {
        for element in elements {
            if element.kind == ElementKind::Box
                && let Some(pic_id) = element.image
                && let Some(asset) = plan.assets.iter().find(|a| a.picture_id == pic_id)
                && let Some(decls) = sorted.get_mut(&element.id)
            {
                decls.set("background-image", format!("url(\"{}\")", escape(&asset.path)));
                decls.set("background-size", "cover");
                decls.set("background-position", "center");
                decls.set("background-repeat", "no-repeat");
            }
            apply_box_images(&element.children, plan, sorted);
        }
    }
    apply_box_images(elements, plan, &mut sorted);
    for (id, declarations) in sorted {
        let block = declarations.block();
        if !block.is_empty() {
            css.push_str(&format!(".{}{{{block}}}\n", class_for(id, &class_names)));
        }
    }
    let behaviour_script = if !behaviours {
        ""
    } else {
        &format!("<script src=\"{BEHAVIOURS_FILE}\" defer></script>")
    };
    let embed_guard = embed_guard(&html, page.id, framed);
    let site_seo = &project.styles.site_seo;
    let page_seo = project.styles.page_seo.get(&page.id);
    let html_lang = site_seo
        .lang
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("en");
    let page_title = page_seo
        .and_then(|seo| seo.title.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&page.name);
    let seo_meta = seo_head_tags(site_seo, page_seo, page_title);
    let custom_head = custom_head_tags(site_seo, page_seo);
    let document = format!(
        "<!doctype html>\n<html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"{scheme}\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title>{seo_meta}<link rel=\"stylesheet\" href=\"{css_file}\">{behaviour_script}{custom_head}</head><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\" data-desegnos-id=\"{}\"{}>\n{html}</main></div>{embed_guard}</body></html>\n",
        escape(html_lang),
        escape(page_title),
        page.id,
        pointer_attribute(page.id, markers)
    );
    files.insert(html_file.to_owned(), document.into_bytes());
    files.insert(css_file.to_owned(), css.into_bytes());
    for face in fonts.faces.values() {
        files.insert(face.asset.clone(), face.bytes.clone());
    }
    tint_definitions(elements, target.bind_pinned_tints)
}

pub fn token_slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else {
            dash = true;
        }
    }
    if out.is_empty() {
        "token".to_owned()
    } else {
        out
    }
}

fn seo_head_tags(
    site_seo: &crate::model::SiteSeo,
    page_seo: Option<&crate::model::PageSeo>,
    page_title: &str,
) -> String {
    let mut out = String::new();
    if let Some(favicon) = site_seo
        .favicon
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        out.push_str(&format!("<link rel=\"icon\" href=\"{}\">", escape(favicon)));
    }
    let description = page_seo
        .and_then(|seo| seo.description.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(desc) = description {
        out.push_str(&format!(
            "<meta name=\"description\" content=\"{}\">",
            escape(desc)
        ));
    }
    let og_title = page_seo
        .and_then(|seo| seo.og_title.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let og_description = page_seo
        .and_then(|seo| seo.og_description.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let og_image = page_seo
        .and_then(|seo| seo.og_image.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if og_title.is_some() || og_description.is_some() || og_image.is_some() {
        let title = og_title.unwrap_or(page_title);
        out.push_str(&format!(
            "<meta property=\"og:title\" content=\"{}\">",
            escape(title)
        ));
        if let Some(desc) = og_description.or(description) {
            out.push_str(&format!(
                "<meta property=\"og:description\" content=\"{}\">",
                escape(desc)
            ));
        }
        if let Some(image) = og_image {
            out.push_str(&format!(
                "<meta property=\"og:image\" content=\"{}\">",
                escape(image)
            ));
            out.push_str("<meta name=\"twitter:card\" content=\"summary_large_image\">");
        } else {
            out.push_str("<meta name=\"twitter:card\" content=\"summary\">");
        }
    }
    out
}

fn custom_head_tags(
    site_seo: &crate::model::SiteSeo,
    page_seo: Option<&crate::model::PageSeo>,
) -> String {
    let mut out = String::new();
    if let Some(head) = site_seo
        .custom_head
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        out.push_str(head);
    }
    if let Some(head) = page_seo
        .and_then(|seo| seo.custom_head.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        out.push_str(head);
    }
    out
}

pub(super) fn apply_authored_seo(
    html: String,
    site_seo: &crate::model::SiteSeo,
    page_seo: Option<&crate::model::PageSeo>,
    page_name: &str,
) -> String {
    let lang = site_seo
        .lang
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let favicon = site_seo
        .favicon
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let site_custom = site_seo
        .custom_head
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let title = page_seo
        .and_then(|seo| seo.title.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let description = page_seo
        .and_then(|seo| seo.description.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let og_title = page_seo
        .and_then(|seo| seo.og_title.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let og_description = page_seo
        .and_then(|seo| seo.og_description.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let og_image = page_seo
        .and_then(|seo| seo.og_image.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let page_custom = page_seo
        .and_then(|seo| seo.custom_head.as_deref())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    if lang.is_none()
        && favicon.is_none()
        && site_custom.is_none()
        && title.is_none()
        && description.is_none()
        && og_title.is_none()
        && og_description.is_none()
        && og_image.is_none()
        && page_custom.is_none()
    {
        return html;
    }

    let doc = dom_query::Document::from(html.as_str());
    if let Some(lang) = lang {
        for node in doc.select("html").nodes() {
            node.set_attr("lang", lang);
        }
    }
    let head = doc.select("head");
    if let Some(title) = title {
        let existing = doc.select("head title");
        if let Some(first) = existing.nodes().first() {
            first.set_text(title);
            for extra in existing.nodes().iter().skip(1) {
                extra.remove_from_parent();
            }
        } else {
            head.append_html(format!("<title>{}</title>", escape(title)).as_str());
        }
    }
    if let Some(favicon) = favicon {
        for node in doc
            .select(r#"head link[rel="icon"], head link[rel="shortcut icon"]"#)
            .nodes()
        {
            node.remove_from_parent();
        }
        head.append_html(format!("<link rel=\"icon\" href=\"{}\">", escape(favicon)).as_str());
    }
    if let Some(desc) = description {
        for node in doc.select(r#"head meta[name="description"]"#).nodes() {
            node.remove_from_parent();
        }
        head.append_html(
            format!("<meta name=\"description\" content=\"{}\">", escape(desc)).as_str(),
        );
    }
    if og_title.is_some() || og_description.is_some() || og_image.is_some() {
        for node in doc
            .select(concat!(
                r#"head meta[property="og:title"],"#,
                r#"head meta[property="og:description"],"#,
                r#"head meta[property="og:image"],"#,
                r#"head meta[name="twitter:card"]"#
            ))
            .nodes()
        {
            node.remove_from_parent();
        }
        let effective_title = og_title.or(title).unwrap_or(page_name);
        head.append_html(
            format!(
                "<meta property=\"og:title\" content=\"{}\">",
                escape(effective_title)
            )
            .as_str(),
        );
        if let Some(desc) = og_description.or(description) {
            head.append_html(
                format!(
                    "<meta property=\"og:description\" content=\"{}\">",
                    escape(desc)
                )
                .as_str(),
            );
        }
        if let Some(image) = og_image {
            head.append_html(
                format!("<meta property=\"og:image\" content=\"{}\">", escape(image)).as_str(),
            );
            head.append_html("<meta name=\"twitter:card\" content=\"summary_large_image\">");
        } else {
            head.append_html("<meta name=\"twitter:card\" content=\"summary\">");
        }
    }
    for custom in [site_custom, page_custom].into_iter().flatten() {
        let current_head = head.inner_html();
        if !current_head.contains(custom) {
            head.append_html(custom);
        }
    }
    doc.html().to_string()
}

pub(super) fn apply_authored_semantics(html: String, elements: &[Element]) -> String {
    fn has_overrides(elements: &[Element]) -> bool {
        elements.iter().any(|el| {
            el.meta
                .html_tag
                .as_deref()
                .and_then(crate::elements::valid_semantic_html_tag)
                .is_some()
                || el
                    .meta
                    .alt_text
                    .as_deref()
                    .is_some_and(|v| !v.trim().is_empty())
                || el.meta.link_new_tab
                || (el.url.as_deref().is_some_and(|u| !u.trim().is_empty())
                    && matches!(
                        el.kind,
                        ElementKind::Button
                            | ElementKind::Link
                            | ElementKind::Text
                            | ElementKind::Box
                    ))
                || has_overrides(&el.children)
        })
    }
    if !has_overrides(elements) {
        return html;
    }

    fn collect_descendants<'a>(
        node: dom_query::Node<'a>,
        predicate: &impl Fn(dom_query::Node<'a>) -> bool,
        out: &mut Vec<dom_query::Node<'a>>,
    ) {
        for child in node.children() {
            if predicate(child) && !out.iter().any(|existing| existing.id == child.id) {
                out.push(child);
            }
            collect_descendants(child, predicate, out);
        }
    }

    fn apply_element<'a>(
        by_id: &std::collections::HashMap<Uuid, Vec<dom_query::Node<'a>>>,
        el: &Element,
    ) {
        for child in &el.children {
            apply_element(by_id, child);
        }
        let Some(nodes) = by_id.get(&el.id) else {
            return;
        };

        if let Some(alt) = el
            .meta
            .alt_text
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let mut applied_direct = false;
            for node in nodes {
                if node
                    .node_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("img"))
                {
                    node.set_attr("alt", alt);
                    applied_direct = true;
                }
            }
            if !applied_direct {
                let mut imgs = Vec::new();
                for node in nodes {
                    collect_descendants(
                        *node,
                        &|n| {
                            n.node_name()
                                .is_some_and(|name| name.eq_ignore_ascii_case("img"))
                        },
                        &mut imgs,
                    );
                }
                if let [img] = imgs.as_slice() {
                    img.set_attr("alt", alt);
                }
            }
        }

        if el.meta.link_new_tab {
            let mut applied_direct = false;
            for node in nodes {
                if node
                    .node_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("a"))
                {
                    if let Some(href) = node.attr("href")
                        && !href.is_empty()
                        && !href.starts_with('#')
                    {
                        node.set_attr("target", "_blank");
                        node.set_attr("rel", "noopener noreferrer");
                    }
                    applied_direct = true;
                }
            }
            if !applied_direct {
                let mut links = Vec::new();
                for node in nodes {
                    collect_descendants(
                        *node,
                        &|n| {
                            n.node_name()
                                .is_some_and(|name| name.eq_ignore_ascii_case("a"))
                                && n.attr("href").is_some()
                        },
                        &mut links,
                    );
                }
                if let [link] = links.as_slice()
                    && let Some(href) = link.attr("href")
                    && !href.is_empty()
                    && !href.starts_with('#')
                {
                    link.set_attr("target", "_blank");
                    link.set_attr("rel", "noopener noreferrer");
                }
            }
        }

        if let Some(url) = el
            .url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            && matches!(
                el.kind,
                ElementKind::Button | ElementKind::Link | ElementKind::Text | ElementKind::Box
            )
        {
            for node in nodes {
                let is_anchor = node
                    .node_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("a"));
                if is_anchor {
                    node.set_attr("href", url);
                    if el.meta.link_new_tab && !url.starts_with('#') {
                        node.set_attr("target", "_blank");
                        node.set_attr("rel", "noopener noreferrer");
                    }
                } else {
                    let mut attrs = String::new();
                    for attr in node.attrs() {
                        let name = attr.name.local.as_ref();
                        if name.eq_ignore_ascii_case("type")
                            || name.eq_ignore_ascii_case("href")
                            || (el.meta.link_new_tab
                                && (name.eq_ignore_ascii_case("target")
                                    || name.eq_ignore_ascii_case("rel")))
                        {
                            continue;
                        }
                        attrs.push(' ');
                        attrs.push_str(name);
                        attrs.push_str("=\"");
                        attrs.push_str(&escape(attr.value.as_ref()));
                        attrs.push('"');
                    }
                    attrs.push_str(&format!(" href=\"{}\"", escape(url)));
                    if el.meta.link_new_tab && !url.starts_with('#') {
                        attrs.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                    let inner = node.inner_html();
                    let replacement = format!("<a{attrs}>{inner}</a>");
                    node.replace_with_html(replacement.as_str());
                }
            }
            return;
        }

        if let Some(new_tag) = el
            .meta
            .html_tag
            .as_deref()
            .and_then(crate::elements::valid_semantic_html_tag)
        {
            for node in nodes {
                let Some(old_name) = node.node_name() else {
                    continue;
                };
                let old_tag = old_name.to_ascii_lowercase();
                if old_tag == new_tag
                    || matches!(
                        old_tag.as_str(),
                        "img" | "input" | "svg" | "video" | "canvas" | "iframe" | "template"
                            | "script" | "style" | "br" | "hr"
                    )
                {
                    continue;
                }
                let outer = node.html().to_string();
                let open_prefix_len = 1 + old_tag.len();
                let close_suffix = format!("</{old_tag}>");
                if outer.starts_with('<')
                    && outer.len() >= open_prefix_len + close_suffix.len()
                    && outer[1..open_prefix_len].eq_ignore_ascii_case(&old_tag)
                    && outer
                        .as_bytes()
                        .get(open_prefix_len)
                        .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
                    && outer[outer.len() - close_suffix.len()..].eq_ignore_ascii_case(&close_suffix)
                {
                    let retagged = format!(
                        "<{new_tag}{}</{new_tag}>",
                        &outer[open_prefix_len..outer.len() - close_suffix.len()]
                    );
                    node.after_html(retagged.as_str());
                    node.remove_from_parent();
                }
            }
        }
    }

    let doc = dom_query::Document::from(html.as_str());
    let mut by_id: std::collections::HashMap<Uuid, Vec<dom_query::Node<'_>>> =
        std::collections::HashMap::new();
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        let d = node.attr("data-d").and_then(|v| Uuid::parse_str(&v).ok());
        let legacy = node
            .attr("data-desegnos-id")
            .and_then(|v| Uuid::parse_str(&v).ok());
        for id in [d, legacy.filter(|id| Some(*id) != d)].into_iter().flatten() {
            by_id.entry(id).or_default().push(*node);
        }
    }
    for el in elements {
        apply_element(&by_id, el);
    }
    doc.html().to_string()
}

/// Re-render linked component instances (including master fill/style edits,
/// added/removed children, and per-instance/slot overrides) inside code-backed
/// layouts so live CEF CanvasDocument and exports never go stale after Code → Format.
pub(super) fn sync_linked_instances_in_code(
    project: &Project,
    plan: &ExportPlan,
    target: WebPage<'_>,
    html: String,
    markers: &BTreeMap<Uuid, Vec<Uuid>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> (String, String) {
    fn has_linked(elements: &[Element]) -> bool {
        elements
            .iter()
            .any(|el| el.link.is_some() || has_linked(&el.children))
    }
    if !has_linked(&target.layout.elements()) {
        return (html, String::new());
    }

    let resolved = crate::elements::resolve_layout_elements(project, target.page, target.layout.id);
    fn collect_linked<'a>(
        raw: &[Element],
        resolved: &'a [Element],
        parent: &'a ElementLayout,
        out: &mut BTreeMap<Uuid, (&'a Element, &'a ElementLayout)>,
    ) {
        for (r, res) in raw.iter().zip(resolved.iter()) {
            if r.link.is_some() {
                out.insert(res.id, (res, parent));
            } else {
                collect_linked(&r.children, &res.children, &res.layout, out);
            }
        }
    }
    let mut linked_by_id = BTreeMap::new();
    collect_linked(
        &target.layout.elements(),
        &resolved,
        &ElementLayout::Free,
        &mut linked_by_id,
    );
    if linked_by_id.is_empty() {
        return (html, String::new());
    }
    let mut slot_map: BTreeMap<Uuid, Uuid> = BTreeMap::new();
    fn map_slots(master: &Element, resolved: &Element, out: &mut BTreeMap<Uuid, Uuid>) {
        for (m, r) in master.children.iter().zip(resolved.children.iter()) {
            out.insert(r.id, m.id);
            map_slots(m, r, out);
        }
    }
    fn collect_slot_maps(
        raw: &[Element],
        resolved: &[Element],
        project: &Project,
        out: &mut BTreeMap<Uuid, Uuid>,
    ) {
        for (r, res) in raw.iter().zip(resolved.iter()) {
            if let Some(def_id) = r.link
                && let Some(def) = project.linked.get(&def_id)
            {
                map_slots(&def.master, res, out);
            } else {
                collect_slot_maps(&r.children, &res.children, project, out);
            }
        }
    }
    collect_slot_maps(&target.layout.elements(), &resolved, project, &mut slot_map);

    let linked_ids: Vec<Uuid> = linked_by_id.keys().copied().collect();
    let spans = crate::code_index::focused_page_html(&html, &linked_ids);
    if spans.is_empty() {
        return (html, String::new());
    }

    fn stage_pictures(
        el: &Element,
        project: &Project,
        files: &mut BTreeMap<String, Vec<u8>>,
    ) {
        if let Some(pic_id) = el.image
            && let Some(pic) = project.pictures.get(&pic_id)
        {
            let ext = match pic.mime() {
                "image/jpeg" => "jpg",
                "image/webp" => "webp",
                "image/gif" => "gif",
                "image/svg+xml" => "svg",
                _ => "png",
            };
            files
                .entry(format!("assets/{pic_id}.{ext}"))
                .or_insert_with(|| pic.bytes().to_vec());
        }
        for child in &el.children {
            stage_pictures(child, project, files);
        }
    }

    let class_names = build_class_names(&resolved, &std::collections::HashSet::new());
    let seam_segments = collect_touching_seam_segments(&resolved);
    let mut fonts = Fonts { bind_pinned_tints: target.bind_pinned_tints, ..Fonts::default() };
    let mut declarations = BTreeMap::new();
    let mut edits = BTreeMap::new();

    for span in spans {
        let Some((element, parent)) = linked_by_id.get(&span.id).copied() else {
            continue;
        };
        stage_pictures(element, project, files);
        let one = std::slice::from_ref(element);
        let hidden: BTreeSet<Uuid> = initially_hidden_ids(one).into_iter().collect();
        collect_fonts(element, &mut fonts);
        rules(one, parent, &mut fonts, &mut declarations);
        let mut fragment = String::new();
        markup(
            element,
            plan,
            &target.page.path,
            markers,
            &hidden,
            &seam_segments,
            target.framed,
            &class_names,
            &mut fragment,
        );
        fragment = fragment.replacen(
            " data-desegnos-id=",
            &format!(" data-d=\"{}\" data-desegnos-id=", span.id),
            1,
        );
        fragment = attach_slot_ids(&fragment, &slot_map);
        fragment = restore_authored_attrs(span.element, &fragment);
        let at = span.element.as_ptr() as usize - html.as_ptr() as usize;
        edits.insert(at, (at + span.element.len(), fragment));
    }

    if edits.is_empty() {
        return (html, String::new());
    }
    let mut updated = String::with_capacity(html.len());
    let mut offset = 0;
    for (start, (end, fragment)) in edits {
        if start >= offset {
            updated.push_str(&html[offset..start]);
            updated.push_str(&fragment);
            offset = end;
        }
    }
    updated.push_str(&html[offset..]);

    let mut css = String::new();
    if !declarations.is_empty() {
        css.push('\n');
        css.push_str(&fonts.css());
        for (id, values) in declarations {
            css.push_str(&format!(
                ".desegnos-page [data-desegnos-id=\"{id}\"]{{{}}}\n",
                values.block()
            ));
        }
        for face in fonts.faces.values() {
            files.entry(face.asset.clone()).or_insert_with(|| face.bytes.clone());
        }
    }
    (updated, css)
}

pub(crate) fn attach_linked_slot_ids_for_layout(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
) -> String {
    let Ok(page) = project.page(page_id) else {
        return html.to_owned();
    };
    let Some(layout) = page.size(size_id) else {
        return html.to_owned();
    };
    fn has_linked(elements: &[Element]) -> bool {
        elements
            .iter()
            .any(|el| el.link.is_some() || has_linked(&el.children))
    }
    if !has_linked(&layout.elements()) {
        return html.to_owned();
    }
    let resolved = crate::elements::resolve_layout_elements(project, page, size_id);
    let mut slot_map: BTreeMap<Uuid, Uuid> = BTreeMap::new();
    fn map_slots(master: &Element, resolved: &Element, out: &mut BTreeMap<Uuid, Uuid>) {
        for (m, r) in master.children.iter().zip(resolved.children.iter()) {
            out.insert(r.id, m.id);
            map_slots(m, r, out);
        }
    }
    fn collect(
        raw: &[Element],
        resolved: &[Element],
        project: &Project,
        out: &mut BTreeMap<Uuid, Uuid>,
    ) {
        for (r, res) in raw.iter().zip(resolved.iter()) {
            if let Some(def_id) = r.link
                && let Some(def) = project.linked.get(&def_id)
            {
                map_slots(&def.master, res, out);
            } else {
                collect(&r.children, &res.children, project, out);
            }
        }
    }
    collect(&layout.elements(), &resolved, project, &mut slot_map);
    if slot_map.is_empty() {
        return html.to_owned();
    }
    let doc = dom_query::Document::from(html);
    let mut changed = false;
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        let id = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(&v).ok());
        if node.attr("data-slot").is_none()
            && let Some(id) = id
            && let Some(master_slot_id) = slot_map.get(&id)
        {
            node.set_attr("data-slot", &master_slot_id.to_string());
            changed = true;
        }
    }
    if !changed {
        return html.to_owned();
    }
    doc.html().to_string()
}

fn attach_slot_ids(html: &str, slot_map: &BTreeMap<Uuid, Uuid>) -> String {
    if slot_map.is_empty() {
        return html.to_owned();
    }
    let doc = dom_query::Document::from(html);
    let mut changed = false;
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        let id = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(&v).ok());
        if node.attr("data-slot").is_none()
            && let Some(id) = id
            && let Some(master_slot_id) = slot_map.get(&id)
        {
            node.set_attr("data-slot", &master_slot_id.to_string());
            changed = true;
        }
    }
    if !changed {
        return html.to_owned();
    }
    doc.select("body").inner_html().to_string()
}

/// Preserve authored IDs, custom data/aria/role/title/name/event attributes, and
/// extra non-generated CSS classes from the previous materialized linked-instance
/// markup so existing JS click handlers and custom hooks keep working even after
/// master children are reordered.
fn restore_authored_attrs(old_html: &str, new_html: &str) -> String {
    struct OldNodeAttrs {
        id: Uuid,
        slot: Option<Uuid>,
        tag: String,
        href: Option<String>,
        text: String,
        attrs: Vec<(String, String)>,
        extra_classes: Vec<String>,
        used: bool,
    }

    let old_doc = dom_query::Document::from(old_html);
    let mut old_nodes: Vec<OldNodeAttrs> = Vec::new();
    for node in old_doc.select("[data-d],[data-desegnos-id]").nodes() {
        let id = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(&v).ok());
        let Some(id) = id else {
            continue;
        };
        let slot = node
            .attr("data-slot")
            .and_then(|v| Uuid::parse_str(&v).ok());
        let tag = node
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        let href = node
            .attr("href")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let text = node.text().trim().to_owned();
        let mut attrs = Vec::new();
        let mut extra_classes = Vec::new();
        for attr in node.attrs() {
            let name = attr.name.local.as_ref();
            let val = attr.value.as_ref();
            if name.eq_ignore_ascii_case("class") {
                for cls in val.split_whitespace() {
                    if !cls.starts_with("d-") && !cls.starts_with("desegnos-") {
                        extra_classes.push(cls.to_owned());
                    }
                }
            } else if name.eq_ignore_ascii_case("id")
                || name.eq_ignore_ascii_case("role")
                || name.eq_ignore_ascii_case("title")
                || name.eq_ignore_ascii_case("name")
                || name.eq_ignore_ascii_case("tabindex")
                || name.to_ascii_lowercase().starts_with("aria-")
                || name.to_ascii_lowercase().starts_with("on")
                || (name.to_ascii_lowercase().starts_with("data-")
                    && !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "data-d" | "data-desegnos-id" | "data-desegnos-pointer" | "data-slot"
                    ))
            {
                attrs.push((name.to_owned(), val.to_owned()));
            }
        }
        if !attrs.is_empty() || !extra_classes.is_empty() {
            old_nodes.push(OldNodeAttrs {
                id,
                slot,
                tag,
                href,
                text,
                attrs,
                extra_classes,
                used: false,
            });
        }
    }
    if old_nodes.is_empty() {
        return new_html.to_owned();
    }

    let new_doc = dom_query::Document::from(new_html);
    let new_nodes: Vec<_> = new_doc.select("[data-d],[data-desegnos-id]").nodes().to_vec();
    let mut matched: Vec<Option<usize>> = vec![None; new_nodes.len()];

    // Pass 1: exact stable master child `data-slot` match (reorder-proof).
    for (ni, node) in new_nodes.iter().enumerate() {
        let Some(new_slot) = node
            .attr("data-slot")
            .and_then(|v| Uuid::parse_str(&v).ok())
        else {
            continue;
        };
        if let Some((oi, old)) = old_nodes
            .iter_mut()
            .enumerate()
            .find(|(_, o)| !o.used && o.slot == Some(new_slot))
        {
            old.used = true;
            matched[ni] = Some(oi);
        }
    }

    let tags_compatible = |a: &str, b: &str| {
        a == b || matches!((a, b), ("button", "a") | ("a", "button"))
    };

    // Pass 2: exact `href` match (e.g. `<a href="#pricing">` stays on `<a href="#pricing">`
    // even across a markerless swap of two buttons).
    for (ni, node) in new_nodes.iter().enumerate() {
        if matched[ni].is_some() {
            continue;
        }
        let Some(new_href) = node
            .attr("href")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let new_tag = node
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        if let Some((oi, old)) = old_nodes.iter_mut().enumerate().find(|(_, o)| {
            !o.used && o.href.as_deref() == Some(new_href.as_str()) && tags_compatible(&o.tag, &new_tag)
        }) {
            old.used = true;
            matched[ni] = Some(oi);
        }
    }

    // Pass 3: exact `data-d` / `data-desegnos-id` match with EXACT same tag and no text swap.
    for (ni, node) in new_nodes.iter().enumerate() {
        if matched[ni].is_some() {
            continue;
        }
        let Some(new_id) = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(&v).ok())
        else {
            continue;
        };
        let new_tag = node
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        let new_text = node.text().trim().to_owned();
        let other_has_text = !new_text.is_empty()
            && old_nodes
                .iter()
                .any(|o| !o.used && o.id != new_id && o.tag == new_tag && o.text == new_text);
        if let Some((oi, old)) = old_nodes.iter_mut().enumerate().find(|(_, o)| {
            !o.used
                && o.id == new_id
                && o.tag == new_tag
                && (o.text.is_empty() || new_text.is_empty() || o.text == new_text || !other_has_text)
        }) {
            old.used = true;
            matched[ni] = Some(oi);
        }
    }

    // Pass 4: exact `data-d` / `data-desegnos-id` match with compatible tag (button <-> a)
    // for adding/removing a URL before any reorder.
    for (ni, node) in new_nodes.iter().enumerate() {
        if matched[ni].is_some() {
            continue;
        }
        let Some(new_id) = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(&v).ok())
        else {
            continue;
        };
        let new_tag = node
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        let new_text = node.text().trim().to_owned();
        let other_has_text = !new_text.is_empty()
            && old_nodes.iter().any(|o| {
                !o.used && o.id != new_id && tags_compatible(&o.tag, &new_tag) && o.text == new_text
            });
        if let Some((oi, old)) = old_nodes.iter_mut().enumerate().find(|(_, o)| {
            !o.used
                && o.id == new_id
                && tags_compatible(&o.tag, &new_tag)
                && (o.text.is_empty() || new_text.is_empty() || o.text == new_text || !other_has_text)
        }) {
            old.used = true;
            matched[ni] = Some(oi);
        }
    }

    // Pass 5: fallback for pre-data-slot materialized HTML after a reorder or button-to-link edit:
    // match remaining old nodes to unmatched new nodes by exact tag first, then compatible tag.
    for (ni, node) in new_nodes.iter().enumerate() {
        if matched[ni].is_some() {
            continue;
        }
        let new_tag = node
            .node_name()
            .map(|n| n.to_ascii_lowercase())
            .unwrap_or_default();
        let new_text = node.text().trim().to_owned();
        let candidate = old_nodes
            .iter()
            .enumerate()
            .find(|(_, o)| !o.used && o.tag == new_tag && !new_text.is_empty() && o.text == new_text)
            .or_else(|| {
                old_nodes.iter().enumerate().find(|(_, o)| {
                    !o.used
                        && tags_compatible(&o.tag, &new_tag)
                        && !new_text.is_empty()
                        && o.text == new_text
                })
            })
            .or_else(|| old_nodes.iter().enumerate().find(|(_, o)| !o.used && o.tag == new_tag))
            .or_else(|| {
                old_nodes
                    .iter()
                    .enumerate()
                    .find(|(_, o)| !o.used && tags_compatible(&o.tag, &new_tag))
            })
            .map(|(oi, _)| oi);
        if let Some(oi) = candidate {
            old_nodes[oi].used = true;
            matched[ni] = Some(oi);
        }
    }

    let mut changed = false;
    for (ni, node) in new_nodes.iter().enumerate() {
        let Some(oi) = matched[ni] else {
            continue;
        };
        let old = &old_nodes[oi];
        for (name, val) in &old.attrs {
            if node.attr(name).is_none() {
                node.set_attr(name, val);
                changed = true;
            }
        }
        for cls in &old.extra_classes {
            if !node.has_class(cls) {
                node.add_class(cls);
                changed = true;
            }
        }
    }
    if !changed {
        return new_html.to_owned();
    }
    new_doc.select("body").inner_html().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::*;
    use crate::{
        element_edit::empty_element, elements::ElementStroke,
        elements::InputType, model::Appearance, model::BoundaryKind, model::PageSize,
        model::PointerKind, model::Rect, model::Viewport,
    };
    use crate::{model::ExportRecord, model::Pointer, model::PointerSource, model::PointerTarget};

    fn project() -> Project {
        Project::new(
            "Export".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap()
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
        project.pages[0].sizes.push(crate::StoredPageSize {
            id,
            label: label.into(),
            width,
            height,
            kind,
            x,
            y,
            elements: Default::default(),
            code: None,
        }.into());
        id
    }

    fn exported_css(project: &Project) -> String {
        let bundle = direct_export_bundle(project, &[]).unwrap();
        String::from_utf8(bundle.files["index.css"].clone()).unwrap()
    }

    #[test]
    fn authored_artwork_is_projected_only_at_its_responsive_size() {
        let mut project = project();
        let desktop = project.pages[0].base_size_id();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 1200., 0.);
        let mut layer = element(ElementKind::Box);
        let id = layer.id;
        layer.style.artwork_transform = Some(crate::LayerAffine([1., 0., 0.5, 1., 7., 4.]).into());
        let page = &mut project.pages[0];
        page.sizes[1].legacy_elements_mut().push(layer);
        let css = "main{display:grid}";
        page.sizes[1].replace_file_code(Some((crate::PageCode {
            html: format!("<main><div data-d=\"{id}\"></div></main>"),
            css: css.to_owned(),
            js: String::new(),
        }).into()));
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let desktop_file = crate::responsive_export::layout_files("index.html", desktop.as_u128());
        let phone_file = crate::responsive_export::layout_files("index.html", phone.as_u128());
        let output = std::str::from_utf8(&bundle.files[&phone_file.css]).unwrap();
        assert!(output.starts_with(css));
        let matrix = "matrix(1.00000000,0.00000000,0.50000000,1.00000000,7.00000,4.00000)";
        assert!(output.contains(matrix));
        assert!(!std::str::from_utf8(&bundle.files[&desktop_file.css]).unwrap().contains(matrix));
        lightningcss::stylesheet::StyleSheet::parse(output, Default::default()).unwrap();
        assert_eq!(project.pages[0].sizes[1].code().unwrap().css, css);
    }

    #[test]
    fn generated_labels_are_isolated_in_their_layout_documents() {
        let mut project = project();
        let desktop = project.pages[0].base_size_id();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Screen, 1200., 0.);
        for (index, label) in ["Desktop label", "Phone label"].into_iter().enumerate() {
            let mut text = element(ElementKind::Text);
            text.text = label.into();
            project.pages[0].sizes[index].legacy_elements_mut().push(text);
        }
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        for (size, expected, absent) in [
            (desktop, "Desktop label", "Phone label"),
            (phone, "Phone label", "Desktop label"),
        ] {
            let layout = crate::responsive_export::layout_files("index.html", size.as_u128());
            let html = std::str::from_utf8(&bundle.files[&layout.html]).unwrap();
            assert!(html.contains(expected), "{html}");
            assert!(!html.contains(absent), "{html}");
        }
    }

    #[test]
    fn hidden_layers_keep_normal_display_without_extra_visibility_markup() {
        let mut project = project();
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
        project.pages[0].sizes[0].replace_legacy_elements(elements.clone().into());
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
        assert!(rule_of(css, &project, elements[0].id).contains("--desegnos-initial-display:none;"));
        assert!(rule_of(css, &project, elements[1].id).contains("display:flex;"));
        assert!(rule_of(css, &project, elements[2].id).contains("display:grid;"));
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
        project.pages[0].sizes[0].legacy_elements_mut().push(instance);
        let resolved = crate::elements::resolve_layout_elements(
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
        assert!(rule_of(css, &project, child_id).contains("--desegnos-initial-display:none;"));
        assert!(!rule_of(css, &project, child_id).contains("{display:none"));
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
            project.pages[0].sizes[0].legacy_elements_mut().push(field);
            let bundle = direct_export_bundle(&project, &[]).unwrap();
            let html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
            let parsed = dom_query::Document::from(html);
            assert_eq!(parsed.select("textarea").text().as_ref(), text);
        }
    }

    const DENSE_CSS_BEFORE: usize = 1_678_979;

    fn dense_project(count: usize) -> Project {
        let mut project = project();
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
                    style: Default::default(),
                    sides: Default::default(),
                };
            }
            if index % 11 == 0 {
                layer.style.shadow.color = Some("#00000033".into());
                layer.style.opacity = 0.9;
            }
            elements.push(layer);
        }
        project.pages[0].sizes[0].replace_legacy_elements(elements.into());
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
    fn a_plain_layer_states_only_what_it_paints() {
        let mut project = project();
        let mut plain = element(ElementKind::Box);
        plain.style.fill = None;
        let mut text = element(ElementKind::Text);
        text.text = "Hi".into();
        let image = element(ElementKind::Image);
        project.pages[0].sizes[0].replace_legacy_elements(vec![plain.clone(), text.clone(), image.clone()].into());
        let css = exported_css(&project);
        let rule = rule_of(&css, &project, plain.id);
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
        assert!(!rule_of(&css, &project, text.id).contains("object-fit"));
        assert!(rule_of(&css, &project, image.id).contains("object-fit:cover;"));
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

    fn rule_of(css: &str, project: &Project, id: Uuid) -> String {
        let page = &project.pages[0];
        let elements = crate::elements::resolve_layout_elements(project, page, page.sizes[0].id);
        let names = build_class_names(&elements, &std::collections::HashSet::new());
        let cls = class_for(id, &names);
        let start = css
            .find(&format!(".{cls}{{"))
            .unwrap_or_else(|| panic!("no rule for {id} (.{cls})"));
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![
            regular.clone(),
            bold.clone(),
            italic.clone(),
            bundled.clone(),
        ].into());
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
                rule_of(css, &project, element.id).contains("font-family:\"Desegnos Archivo\",sans-serif;"),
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![text.clone()].into());
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        assert!(
            !bundle
                .files
                .keys()
                .any(|path| path.starts_with("assets/fonts/"))
        );
        assert!(!css.contains("@font-face"));
        assert!(rule_of(css, &project, text.id).contains("font-family:system-ui,sans-serif;"));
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
                    project.pages[0].sizes[0].replace_legacy_elements(vec![control.clone()].into());
                    let bundle = direct_export_bundle(&project, &[]).unwrap();
                    let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
                    let rule = rule_of(css, &project, control.id);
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![text].into());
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
    fn generated_text_css_never_clips_to_measured_boxes() {
        let mut project = project();
        let mut text = element(ElementKind::Text);
        text.text = "Welcome to Nightfall".into();
        text.style.sizing.width = crate::elements::SizingMode::Fixed;
        text.style.sizing.height = crate::elements::SizingMode::Fixed;
        project.pages[0].sizes[0].legacy_elements_mut().push(text.clone());
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
        let names = build_class_names(
            &project.pages[0].sizes[0].elements(),
            &std::collections::HashSet::new(),
        );
        let selector = format!(".{}{{", class_for(text.id, &names));
        for rule in css.lines().filter(|line| line.starts_with(&selector)) {
            assert!(!rule.contains("overflow:hidden;"), "{rule}");
            assert!(!rule.contains("height:calc("), "{rule}");
        }
        assert!(rule_of(css, &project, text.id).contains("width:max-content;height:auto;"));

        text.kind = ElementKind::Button;
        text.style.sizing.width = crate::elements::SizingMode::Fixed;
        text.style.sizing.height = crate::elements::SizingMode::Fixed;
        let css = declarations(&text, &ElementLayout::Free, &mut Fonts::default()).block();
        assert!(css.contains(&format!("width:{};", length(text.rect.width))));
        assert!(css.contains(&format!("height:{};", length(text.rect.height))));
        assert!(css.contains("overflow:hidden;"));
    }

    #[test]
    fn explicit_text_axes_resize_in_live_and_export_without_pinching_hug_text() {
        for slotted in [false, true] {
            let mut project = project();
            let page = project.home_page_id;
            let size = project.pages[0].base_size_id();
            let mut text = element(ElementKind::Text);
            text.text = "A long text line that should wrap inside a narrowed box".into();
            let (id, original_rect) = (text.id, text.rect);
            let original = serde_json::to_value(&text.style.sizing).unwrap();
            assert!(original.get("fixedTextWidth").is_none());
            assert!(original.get("fixedTextHeight").is_none());
            project.pages[0].sizes[0].legacy_elements_mut().push(text);
            if slotted {
                project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
                    html: format!(r#"<!doctype html><body><template data-desegnos-model data-d="{id}"></template></body>"#),
                    ..Default::default()
                }).into()));
            }
            let emitted = |p: &Project| {
                let canvas = crate::CanvasDocument::for_editor_layout(p, page, size).unwrap();
                let export = direct_export_bundle(p, &[page]).unwrap();
                let exported = std::str::from_utf8(&export.files["index.css"]).unwrap();
                let css = rule_of(&canvas.css, p, id);
                assert_eq!(css, rule_of(exported, p, id));
                assert!(canvas.css.contains("white-space:pre-wrap"));
                css
            };
            let mut session = crate::Session::new(project).unwrap();
            let before = emitted(session.project());
            assert!(before.contains("width:max-content;height:auto;"));
            let resize = |session: &mut crate::Session, rect: Rect, width: bool, height: bool| {
                let mut style = session.project().element(id).unwrap().1.style.clone();
                style.sizing.fix_text_dimensions(width, height);
                session.execute(session.project().revision, crate::Command::UpdateElements {
                    page_id: page,
                    patches: vec![crate::ElementPatch {
                        id, size_id: Some(size), rect: Some(rect), style: Some(style),
                        ..Default::default()
                    }],
                }).unwrap();
            };
            resize(&mut session, Rect { width: 36., ..original_rect }, true, false);
            let narrow = emitted(session.project());
            assert!(narrow.contains(&format!("width:{};height:auto;", length(36.))), "{narrow}");
            assert!(!narrow.contains("overflow:hidden;"));
            resize(&mut session, Rect { width: 300., height: 150., ..original_rect }, true, true);
            let fixed = emitted(session.project());
            assert!(fixed.contains(&format!("width:{};height:{};", length(300.), length(150.))), "{fixed}");
            let json = serde_json::to_string(session.project()).unwrap();
            let loaded: Project = serde_json::from_str(&json).unwrap();
            assert_eq!(emitted(&loaded), fixed);
            session.undo().unwrap();
            assert_eq!(emitted(session.project()), narrow);
            session.undo().unwrap();
            assert_eq!(emitted(session.project()), before);
        }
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
    fn each_breakpoint_uses_its_own_pixel_space_and_page_height() {
        let mut project = project();
        let desktop = project.pages[0].base_size_id();
        let phone = add_size(&mut project, "Phone", 390, 844, BoundaryKind::Page, 1000.0, 0.0);
        let tablet = add_size(&mut project, "Tablet", 600, 900, BoundaryKind::Page, 1500.0, 0.0);
        let bundle = direct_export_bundle(&project, &[]).unwrap();
        for (size, width, height) in [(desktop, 800, 600), (tablet, 600, 900), (phone, 390, 844)] {
            let layout = crate::responsive_export::layout_files("index.html", size.as_u128());
            let css = std::str::from_utf8(&bundle.files[&layout.css]).unwrap();
            assert!(css.contains(&format!("100cqw / {width}")), "{css}");
            assert!(css.contains(&format!("height:calc({height} * var(--desegnos-unit))")), "{css}");
        }
    }

    #[test]
    fn codegen_covers_element_kinds_and_layout_modes_deterministically() {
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
        elements[3].visible = false;
        let size = &mut project.pages[0].sizes[0];
        size.replace_legacy_elements(elements.into());
        size.width = 390;
        size.kind = BoundaryKind::Screen;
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![source, target].into());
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
        project.pages[0].sizes[0].legacy_elements_mut()[0].text = "New label".into();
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
        project.pages[0].sizes[0].legacy_elements_mut()[1]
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
        let project = project();
        let mut project = project
            .apply(
                project.revision,
                crate::commands::Command::AddCanvasPage {
                    name: "About".into(),
                    path: "/about".into(),
                    size: crate::StoredPageSize {
                        id: Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: BoundaryKind::Page,
                        x: 0.0,
                        y: 1000.0,
                        elements: Default::default(),
                        code: None,
                    }.into(),
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let mut own = element(ElementKind::Embed);
        own.url = Some("/about".into());
        let mut external = element(ElementKind::Embed);
        external.url = Some("https://example.test/map".into());
        let mut itself = element(ElementKind::Embed);
        itself.url = Some(project.pages[0].path.clone());
        project.pages[0].sizes[0].replace_legacy_elements(vec![own.clone(), external.clone(), itself.clone()].into());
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

    #[test]
    fn humanize_class_names_renames_legacy_d_uuid_classes_using_element_names() {
        let mut btn = element(ElementKind::Button);
        btn.name = Some("Download CTA".into());
        let unnamed = element(ElementKind::Box);
        let old_btn = class(btn.id);
        let old_box = class(unnamed.id);
        let code = crate::PageCode {
            html: format!(
                "<button class=\"{old_btn}\" data-d=\"{}\">Download</button><div class=\"{old_box}\" data-d=\"{}\"></div>",
                btn.id, unnamed.id
            ),
            css: format!(
                "[class^=\"d-\"]{{box-sizing:border-box;}}\n.{old_btn}{{background:#9ed4a8;}}\n.{old_box}{{padding:12px;}}\n"
            ),
            js: format!("document.querySelector('.{old_btn}')?.focus();"),
        };
        let (humanized, count) = humanize_class_names(&code, &[btn, unnamed]);
        assert_eq!(count, 2);
        assert!(humanized.html.contains("class=\"download-cta\""));
        assert!(humanized.html.contains("class=\"box\""));
        assert!(humanized.css.contains(".download-cta{background:#9ed4a8;}"));
        assert!(humanized.css.contains(".box{padding:12px;}"));
        assert!(humanized.css.contains(":where(.desegnos-page [data-desegnos-id]),[class^=\"d-\"]{"));
        assert!(humanized.js.contains("document.querySelector('.download-cta')"));
        assert!(!humanized.css.contains(&old_btn));
        assert!(!humanized.css.contains(&old_box));
    }

    #[test]
    fn humanize_folds_position_and_properties_blocks_into_named_class() {
        let mut btn = element(ElementKind::Button);
        btn.name = Some("Download".into());
        let id = btn.id;
        let old = class(id);
        let code = crate::PageCode {
            html: format!("<button class=\"{old}\" data-d=\"{id}\">DOWNLOAD</button>"),
            css: format!(
                "[class^=\"d-\"] {{\n  box-sizing: border-box;\n}}\n\
                 .{old} {{\n  position: absolute;\n  left: calc(376 * var(--desegnos-unit));\n  top: calc(646 * var(--desegnos-unit));\n  width: calc(248 * var(--desegnos-unit));\n  height: calc(80 * var(--desegnos-unit));\n}}\n\
                 .{old}:hover {{\n  box-shadow: 0 16px 38px rgba(255,255,255,0.16);\n}}\n\
                 /* desegnos-position:{id} */\n[data-d=\"{id}\"],\n[data-desegnos-id=\"{id}\"] {{\n  translate: 360px -102px !important;\n}}\n/* end desegnos-position */\n\
                 /* desegnos-properties */\n[data-desegnos-id=\"{id}\"],\n[data-d=\"{id}\"] {{\n  background-color: #96d1aa !important;\n  border-radius: 64px !important;\n}}\n\
                 [data-desegnos-id=\"{id}\"]:hover,\n[data-d=\"{id}\"]:hover {{\n  transform: translateY(-4px);\n}}\n"
            ),
            js: String::new(),
        };
        let (out, count) = humanize_class_names(&code, &[btn]);
        assert!(count >= 3);
        assert!(out.css.contains(":where(.desegnos-page [data-desegnos-id]),"));
        assert!(!out.css.contains("desegnos-position:"));
        assert!(!out.css.contains("desegnos-properties"));
        assert!(out.css.contains("left: calc(736 * var(--desegnos-unit));"), "{}", out.css);
        assert!(out.css.contains("top: calc(544 * var(--desegnos-unit));"), "{}", out.css);
        assert!(out.css.contains("background-color: #96d1aa;"), "{}", out.css);
        assert!(out.css.contains("border-radius: 64px;"), "{}", out.css);
        assert!(out.css.contains(".download:hover {"), "{}", out.css);
        assert!(out.css.contains("transform: translateY(-4px);"), "{}", out.css);
    }

    #[test]
    fn consolidate_folds_resized_position_block_with_min_max_resets() {
        let id = Uuid::new_v4();
        let html = format!(
            "<div class=\"text-1\" data-desegnos-layer data-d=\"{id}\" data-desegnos-id=\"{id}\">Hello</div>"
        );
        let css = format!(
            ".text-1 {{ position: absolute; left: calc(848 * var(--desegnos-unit)); top: calc(384 * var(--desegnos-unit)); width: max-content; height: auto; max-width: max(0px, calc(100% - calc(848 * var(--desegnos-unit)))); }}\n\
             /* desegnos-position:{id} */\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{translate:-20px -32px!important;box-sizing:border-box!important;width:308px!important;min-width:0!important;max-width:none!important;height:378px!important;min-height:0!important;max-height:none!important;}}\n/* end desegnos-position */\n"
        );
        let (folded, count) = consolidate_generated_blocks(&html, &css);
        assert_eq!(count, 1, "{folded}");
        assert!(!folded.contains("desegnos-position:"), "{folded}");
        assert!(folded.contains("left: calc(828 * var(--desegnos-unit));"), "{folded}");
        assert!(folded.contains("top: calc(352 * var(--desegnos-unit));"), "{folded}");
        assert!(folded.contains("width: calc(308 * var(--desegnos-unit));"), "{folded}");
        assert!(folded.contains("height: calc(378 * var(--desegnos-unit));"), "{folded}");
        assert!(!folded.contains("max-width: max(0px"), "{folded}");
    }

    #[test]
    fn materialize_and_humanize_preserve_inserted_element_styles_with_zero_specificity_reset() {
        let mut project =
            Project::untitled("Site".into(), Appearance::Light, crate::CanvasTemplate::Website)
                .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let mut btn = element(ElementKind::Button);
        btn.name = Some("Insert CTA".into());
        btn.rect = Rect {
            x: 120.,
            y: 240.,
            width: 180.,
            height: 48.,
        };
        btn.style.fill = Some("#2563eb".into());
        btn.style.text_style.color = "#ffffff".into();
        btn.style.radius = 8.;
        let btn_id = btn.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(btn.clone());

        // Case 1: Custom authored CSS without any reset or --desegnos-unit.
        let custom_code = crate::PageCode {
            html: format!(
                "<!doctype html><html><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\"><template data-d=\"{btn_id}\" data-desegnos-model></template></main></div></body></html>"
            ),
            css: ".custom-hero { background: #111; }\n".into(),
            js: String::new(),
        };
        let (mat, count) = materialize_model_slots(&project, page_id, size_id, &custom_code);
        assert_eq!(count, 1);
        assert!(
            mat.html.contains("class=\"insert-cta\" data-desegnos-layer"),
            "{}",
            mat.html
        );
        assert!(
            mat.css.contains(":where([data-desegnos-layer]){--desegnos-unit:1px;}"),
            "{}",
            mat.css
        );
        assert!(
            mat.css.contains(":where([data-desegnos-layer],[data-desegnos-layer] [data-desegnos-id]){"),
            "{}",
            mat.css
        );
        assert!(
            !mat.css.contains("\n.desegnos-page [data-desegnos-id]"),
            "materializing an inserted layer must not alter existing page elements: {}",
            mat.css
        );
        assert!(mat.css.contains(".insert-cta {"), "{}", mat.css);

        // Case 2: Self-heal an existing page that had the high-specificity reset.
        let broken_code = crate::PageCode {
            html: mat.html.clone(),
            css: ".desegnos-page [data-desegnos-id],\n[class^=\"d-\"] {\n  background: transparent;\n}\n.insert-cta {\n  background: #2563eb;\n}\n".into(),
            js: String::new(),
        };
        let (healed, healed_count) = humanize_class_names(&broken_code, &[btn]);
        assert_eq!(healed_count, 1);
        assert!(
            healed
                .css
                .contains(":where(.desegnos-page [data-desegnos-id]),\n[class^=\"d-\"] {"),
            "{}",
            healed.css
        );

        // Case 3: render_model_slots (before Format/Clean up) must also wrap its
        // reset selector in :where(...) so nested inserted children (e.g. Navbar CTA
        // and Nav Links) are not overridden by (0, 2, 0) specificity.
        let plan = crate::export::plan_export(&project, &[page_id], Uuid::new_v4()).unwrap();
        let page = project.page(page_id).unwrap();
        let layout = page.size(size_id).unwrap();
        let mut files = BTreeMap::new();
        let (_, slot_css) = render_model_slots(
            &project,
            &plan,
            WebPage {
                page,
                layout,
                html_file: "index.html",
                css_file: "index.css",
                scheme: "light",
                max_width: None,
                framed: false,
                bind_pinned_tints: false,
            },
            custom_code.html.clone(),
            &BTreeMap::new(),
            &mut files,
        );
        assert!(
            slot_css.contains(
                ":where(.desegnos-model-layer,.desegnos-model-layer [data-desegnos-id],.desegnos-model-layer [class^=\"d-\"]){"
            ),
            "render_model_slots reset must use :where() for zero specificity: {slot_css}"
        );
    }

    #[test]
    fn humanize_class_names_single_pass_avoids_partial_collisions_and_handles_edge_cases() {
        let mut hero = element(ElementKind::Box);
        hero.name = Some("Hero Card".into());
        let mut cta = element(ElementKind::Button);
        cta.name = Some("Sign Up".into());
        let unused = element(ElementKind::Text);

        let old_hero = class(hero.id);
        let old_cta = class(cta.id);
        let upper_hero = old_hero.to_ascii_uppercase();

        let code = crate::PageCode {
            html: format!(
                "<p>{old_hero}</p><section class=\"{old_hero} existing-cls\" data-d=\"{}\">\
                 <img src=\"assets/{old_hero}.png\" alt=\"{old_cta}\">\
                 <span class=\"foo-{old_hero} {old_hero}-bar _{old_hero} {old_hero}_x x{old_hero} {upper_hero} é{old_cta}\">é{old_cta}🦀</span>\
                 </section>",
                hero.id
            ),
            css: format!(
                ".{old_hero}, .{old_hero}:hover {{ color: #fff; background: url({old_hero}.png); }}\n\
                 .foo-{old_hero} {{ opacity: 0.5; }}\n\
                 .{old_cta} {{ padding: 8px; }}\n"
            ),
            js: format!(
                "const a = document.querySelector('.{old_hero}'); const b = '{old_hero}-suffix'; a.classList.add('{old_cta}'); const f = '{old_hero}.png';"
            ),
        };

        let (out, count) = humanize_class_names(&code, &[hero, cta, unused]);
        // Only hero and cta appeared in class/selector/JS literal positions; unused must not be counted.
        assert_eq!(count, 2);
        // HTML class attribute tokens are renamed, while visible text, filenames, and Unicode-prefixed text are preserved.
        assert!(out.html.contains(&format!("<p>{old_hero}</p>")), "{}", out.html);
        assert!(out.html.contains("class=\"hero-card existing-cls\""), "{}", out.html);
        assert!(out.html.contains(&format!("src=\"assets/{old_hero}.png\"")), "{}", out.html);
        assert!(out.html.contains(&format!("alt=\"{old_cta}\"")), "{}", out.html);
        assert!(out.html.contains(&format!("é{old_cta}🦀")), "{}", out.html);
        assert!(out.html.contains(&format!(" é{old_cta}\"")), "{}", out.html);
        // Substring / identifier-boundary collisions must remain untouched.
        assert!(out.html.contains(&format!("foo-{old_hero}")));
        assert!(out.html.contains(&format!("{old_hero}-bar")));
        assert!(out.html.contains(&format!("_{old_hero}")));
        assert!(out.html.contains(&format!("{old_hero}_x")));
        assert!(out.html.contains(&format!("x{old_hero}")));
        assert!(out.html.contains(&upper_hero));
        // CSS & JS exact replacements and filename/collision preservation.
        assert!(
            out.css.contains(&format!(
                ".hero-card, .hero-card:hover {{ color: #fff; background: url({old_hero}.png); }}"
            )),
            "{}",
            out.css
        );
        assert!(out.css.contains(&format!(".foo-{old_hero} {{ opacity: 0.5; }}")));
        assert!(out.css.contains(".sign-up { padding: 8px; }"));
        assert_eq!(
            out.js,
            format!(
                "const a = document.querySelector('.hero-card'); const b = '{old_hero}-suffix'; a.classList.add('sign-up'); const f = '{old_hero}.png';"
            )
        );

        // Empty and no-match inputs return unchanged with count 0.
        let empty = crate::PageCode::default();
        let (empty_out, empty_count) = humanize_class_names(&empty, &[]);
        assert_eq!(empty_count, 0);
        assert_eq!(empty_out, empty);
    }

    #[test]
    fn humanize_skips_classes_referenced_by_escaped_css_selectors() {
        let mut escaped_dash = element(ElementKind::Box);
        escaped_dash.name = Some("Alert Banner".into());
        let mut escaped_hex = element(ElementKind::Box);
        escaped_hex.name = Some("Hex Banner".into());
        let mut normal = element(ElementKind::Button);
        normal.name = Some("Normal Btn".into());

        let old_dash = class(escaped_dash.id);
        let old_hex = class(escaped_hex.id);
        let old_normal = class(normal.id);
        let dash_escaped_sel = format!(".d\\-{}", &old_dash[2..]);
        let hex_escaped_sel = format!(".\\64 {}", &old_hex[1..]);

        let code = crate::PageCode {
            html: format!(
                "<div class=\"{old_dash}\"></div><div class=\"{old_hex}\"></div><button class=\"{old_normal}\"></button>"
            ),
            css: format!(
                "{dash_escaped_sel} {{ color: red; }}\n\
                 {hex_escaped_sel} {{ color: blue; }}\n\
                 .{old_normal} {{ color: green; }}\n"
            ),
            js: format!("document.querySelector('.{old_dash}'); document.querySelector('.{old_normal}');"),
        };

        let (out, count) = humanize_class_names(&code, &[escaped_dash, escaped_hex, normal]);
        assert_eq!(count, 1, "only the unescaped class should be renamed");
        assert!(out.html.contains(&format!("class=\"{old_dash}\"")));
        assert!(out.html.contains(&format!("class=\"{old_hex}\"")));
        assert!(out.html.contains("class=\"normal-btn\""));
        assert!(out.css.contains(&dash_escaped_sel));
        assert!(out.css.contains(&hex_escaped_sel));
        assert!(out.css.contains(".normal-btn { color: green; }"));
        assert!(out.js.contains(&format!("'.{old_dash}'")));
        assert!(out.js.contains("'.normal-btn'"));
    }

    #[test]
    fn consolidate_preserves_authored_hover_and_important_when_hover_conflicts() {
        let mut btn = element(ElementKind::Button);
        btn.name = Some("Action".into());
        let id = btn.id;
        let old = class(id);

        // Case 1: Authored `[data-d="..."]:hover` with `!important` (not preceded by
        // `/* desegnos-properties */`) must NOT be folded or stripped.
        let authored_hover = crate::PageCode {
            html: format!("<button class=\"{old}\" data-d=\"{id}\">Go</button>"),
            css: format!(
                ".{old} {{ color: black; }}\n\
                 .{old}:hover {{ color: blue; }}\n\
                 [data-d=\"{id}\"]:hover {{ color: red !important; }}\n"
            ),
            js: String::new(),
        };
        let (out1, _) = humanize_class_names(&authored_hover, &[btn.clone()]);
        assert!(
            out1.css.contains(&format!("[data-d=\"{id}\"]:hover {{ color: red !important; }}")),
            "authored hover rule with !important must be preserved: {}",
            out1.css
        );

        // Case 2: Generated `/* desegnos-properties */` with `color: purple !important`
        // when authored `.action:hover { color: green; }` exists must NOT strip `!important`
        // (which would let `:hover` override `color`).
        let conflicting_props = crate::PageCode {
            html: format!("<button class=\"{old}\" data-d=\"{id}\">Go</button>"),
            css: format!(
                ".{old} {{ color: black; }}\n\
                 .{old}:hover {{ color: green; }}\n\
                 /* desegnos-properties */\n\
                 [data-d=\"{id}\"] {{ color: purple !important; }}\n"
            ),
            js: String::new(),
        };
        let (out2, _) = humanize_class_names(&conflicting_props, &[btn]);
        assert!(
            out2.css.contains("color: purple !important;"),
            "important property conflicting with authored :hover must not be stripped: {}",
            out2.css
        );
    }

    #[test]
    fn humanize_handles_multibyte_utf8_selectors_without_panicking() {
        let mut btn = element(ElementKind::Button);
        btn.name = Some("Action".into());
        let old = class(btn.id);
        let code = crate::PageCode {
            html: format!("<button class=\"{old} uáé\">Go</button><script>const s = '<ááááá';</script>"),
            css: format!(".uáé {{color:red}}\n.{old} {{ color: blue; content: \"áéíóú\"; }}\n"),
            js: String::new(),
        };
        let (out, count) = humanize_class_names(&code, &[btn]);
        assert_eq!(count, 1);
        assert!(out.css.contains(".uáé {color:red}"));
        assert!(out.css.contains(".action { color: blue;"));
        assert!(out.html.contains("class=\"action uáé\""));
    }

    #[test]
    fn humanize_skips_classes_referenced_by_attribute_selectors_or_inline_style_blocks() {
        let mut attr_el = element(ElementKind::Box);
        attr_el.name = Some("AttrBox".into());
        let mut inline_style_el = element(ElementKind::Box);
        inline_style_el.name = Some("InlineStyled".into());
        let mut normal_el = element(ElementKind::Box);
        normal_el.name = Some("Normal".into());

        let old_attr = class(attr_el.id);
        let old_inline = class(inline_style_el.id);
        let old_normal = class(normal_el.id);

        let code = crate::PageCode {
            html: format!(
                "<style>.{old_inline} {{ color: red; }}</style>\n\
                 <div class=\"{old_attr}\">A</div>\n\
                 <div class=\"{old_inline}\">B</div>\n\
                 <div class=\"{old_normal}\">C</div>"
            ),
            css: format!(
                "[class*=\"{old_attr}\"] {{ color: red; }}\n\
                 .{old_normal} {{ color: green; }}\n"
            ),
            js: String::new(),
        };
        let (out, count) = humanize_class_names(&code, &[attr_el, inline_style_el, normal_el]);
        assert_eq!(count, 1);
        assert!(out.html.contains(&format!("class=\"{old_attr}\"")));
        assert!(out.html.contains(&format!("class=\"{old_inline}\"")));
        assert!(out.html.contains("class=\"normal\""));
        assert!(out.css.contains(&format!("[class*=\"{old_attr}\"]")));
        assert!(out.css.contains(".normal { color: green; }"));
    }

    #[test]
    fn consolidate_preserves_important_against_id_media_and_inline_style() {
        let mut el = element(ElementKind::Box);
        el.name = Some("Hero".into());
        let id = el.id;
        let old = class(id);

        // Competing #id rule
        let id_conflict = crate::PageCode {
            html: format!("<div id=\"box\" class=\"{old}\" data-d=\"{id}\">Hi</div>"),
            css: format!(
                ".{old} {{ color: black; }}\n\
                 #box {{ color: blue; }}\n\
                 /* desegnos-properties */\n\
                 [data-d=\"{id}\"] {{ color: red !important; }}\n"
            ),
            js: String::new(),
        };
        let (out_id, _) = humanize_class_names(&id_conflict, &[el.clone()]);
        assert!(
            out_id.css.contains("color: red !important;"),
            "competing #id rule must preserve !important: {}",
            out_id.css
        );

        // Competing @media rule
        let media_conflict = crate::PageCode {
            html: format!("<div class=\"{old}\" data-d=\"{id}\">Hi</div>"),
            css: format!(
                ".{old} {{ color: black; }}\n\
                 @media (min-width: 1px) {{ .{old} {{ color: blue; }} }}\n\
                 /* desegnos-properties */\n\
                 [data-d=\"{id}\"] {{ color: red !important; }}\n"
            ),
            js: String::new(),
        };
        let (out_media, _) = humanize_class_names(&media_conflict, &[el.clone()]);
        assert!(
            out_media.css.contains("color: red !important;"),
            "competing @media rule must preserve !important: {}",
            out_media.css
        );

        // Competing inline style="..."
        let inline_conflict = crate::PageCode {
            html: format!("<div class=\"{old}\" style=\"color: blue\" data-d=\"{id}\">Hi</div>"),
            css: format!(
                ".{old} {{ color: black; }}\n\
                 /* desegnos-properties */\n\
                 [data-d=\"{id}\"] {{ color: red !important; }}\n"
            ),
            js: String::new(),
        };
        let (out_inline, _) = humanize_class_names(&inline_conflict, &[el]);
        assert!(
            out_inline.css.contains("color: red !important;"),
            "competing inline style must preserve !important: {}",
            out_inline.css
        );
    }

    #[test]
    fn consolidate_500_layers_folds_linearly_and_correctly() {
        let mut elements = Vec::with_capacity(500);
        let mut html = String::from("<main class=\"desegnos-page\">");
        let mut css = String::from("[class^=\"d-\"] { box-sizing: border-box; }\n");
        for i in 0..500 {
            let mut el = element(ElementKind::Box);
            el.name = Some(format!("Layer {i}"));
            let id = el.id;
            let old = class(id);
            html.push_str(&format!("<div class=\"{old}\" data-d=\"{id}\">L{i}</div>"));
            css.push_str(&format!(
                ".{old} {{ left: calc({} * var(--desegnos-unit)); top: calc({} * var(--desegnos-unit)); }}\n",
                i * 10,
                i * 5
            ));
            css.push_str(&format!(
                "/* desegnos-position:{id} */\n[data-d=\"{id}\"] {{ translate: 10px 20px !important; }}\n/* end desegnos-position */\n"
            ));
            elements.push(el);
        }
        html.push_str("</main>");

        let code = crate::PageCode {
            html,
            css,
            js: String::new(),
        };
        let started = std::time::Instant::now();
        let (out, count) = humanize_class_names(&code, &elements);
        let elapsed = started.elapsed();

        assert_eq!(count, 1000, "expected 500 renames + 500 folded position blocks");
        assert!(!out.css.contains("desegnos-position:"));
        assert!(out.css.contains(".layer-0 {"));
        assert!(out.css.contains("left: calc(10 * var(--desegnos-unit));"));
        assert!(out.css.contains("top: calc(20 * var(--desegnos-unit));"));
        assert!(out.css.contains(".layer-499 {"));
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "500-layer consolidation should run in linear time, took {elapsed:?}"
        );
    }

    #[test]
    fn materialize_model_slots_expands_template_placeholders_into_html_and_css() {
        let mut project = Project::untitled(
            "ModelSlot".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.page(page_id).unwrap().base_size_id();
        let mut about = crate::empty_element(
            ElementKind::Text,
            crate::Rect {
                x: 1299.0,
                y: 24.0,
                width: 72.0,
                height: 24.0,
            },
        );
        about.name = Some("About".into());
        about.text = "ABOUT".into();
        let about_id = about.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(about);

        let code = crate::PageCode {
            html: format!(
                "<!doctype html><html><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\">\n<template\n  data-d=\"{about_id}\"\n  data-desegnos-model\n></template>\n</main></div></body></html>"
            ),
            css: ".desegnos-page { position: relative; }\n".into(),
            js: String::new(),
        };

        let (materialized, count) = materialize_model_slots(&project, page_id, size_id, &code);
        assert_eq!(count, 1);
        assert!(!materialized.html.contains("data-desegnos-model"));
        assert!(materialized.html.contains("ABOUT"));
        assert!(materialized.html.contains(&format!("data-d=\"{about_id}\"")));
        assert!(materialized.html.contains("class=\"about\""));
        assert!(materialized.css.contains(".about {"));
        assert!(materialized.css.contains("left:"));

        // Running again is a no-op.
        let (again, count2) = materialize_model_slots(&project, page_id, size_id, &materialized);
        assert_eq!(count2, 0);
        assert_eq!(again, materialized);

        let uppercase = crate::PageCode {
            html: code.html.replace("data-desegnos-model", "DATA-DESEGNOS-MODEL"),
            ..code
        };
        assert_eq!(materialize_model_slots(&project, page_id, size_id, &uppercase), (materialized, 1));
        project.pages[0].sizes[0].replace_file_code(Some(uppercase.into()));
        let migrated = crate::prepare_document_projects(&project).unwrap();
        let layout = &migrated.pages[0].sizes[0];
        let source = layout.document_source().expect("migration retires the model placeholder");
        assert!(source.html.contains("ABOUT"));
        assert!(source.layer_index().unwrap().get(about_id).is_some());
    }

    #[test]
    fn gradient_fills_and_gradient_text_emit_valid_css() {
        let mut project = Project::untitled(
            "Gradients".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let mut card = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 240.0,
                height: 120.0,
            },
        );
        card.style.fill = Some("linear-gradient(135deg, #3b82f6 0%, #0ea5e9 100%)".into());
        let mut heading = crate::empty_element(
            ElementKind::Text,
            crate::Rect {
                x: 16.0,
                y: 16.0,
                width: 200.0,
                height: 40.0,
            },
        );
        heading.text = "Gradient Title".into();
        heading.style.text_style.color =
            "radial-gradient(circle, #f97316 0%, #ef4444 100%)".into();
        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![card, heading].into());
        project.validate().unwrap();

        let css = exported_css(&project);
        assert!(
            css.contains("background:linear-gradient(135deg, #3b82f6 0%, #0ea5e9 100%);"),
            "{css}"
        );
        assert!(
            css.contains("background:radial-gradient(circle, #f97316 0%, #ef4444 100%);"),
            "{css}"
        );
        assert!(css.contains("-webkit-background-clip:text;"), "{css}");
        assert!(css.contains("background-clip:text;"), "{css}");
        assert!(css.contains("color:transparent;"), "{css}");
    }

    #[test]
    fn effects_shadows_blur_and_blend_mode_emit_clean_css() {
        let mut project = Project::untitled(
            "Effects".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let mut card = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 20.0,
                y: 20.0,
                width: 200.0,
                height: 120.0,
            },
        );
        card.style.fill = Some("#ffffff80".into());
        card.style.shadow = crate::ElementShadow {
            x: 0.0,
            y: 8.0,
            blur: 24.0,
            spread: 2.0,
            inset: false,
            color: Some("#00000033".into()),
            color_style: None,
        };
        card.style.shadows.push(crate::ElementShadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 1.0,
            inset: true,
            color: Some("#ffffff66".into()),
            color_style: None,
        });
        card.style.layer_blur = 4.0;
        card.style.backdrop_blur = 12.0;
        card.style.blend_mode = crate::BlendMode::Multiply;
        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![card].into());
        project.validate().unwrap();

        let css = exported_css(&project);
        assert!(
            css.contains(
                "box-shadow:calc(0 * var(--desegnos-unit)) calc(8 * var(--desegnos-unit)) calc(24 * var(--desegnos-unit)) calc(2 * var(--desegnos-unit)) #00000033, inset calc(0 * var(--desegnos-unit)) calc(1 * var(--desegnos-unit)) calc(0 * var(--desegnos-unit)) calc(1 * var(--desegnos-unit)) #ffffff66;"
            ),
            "{css}"
        );
        assert!(css.contains("filter:blur(calc(4 * var(--desegnos-unit)));"), "{css}");
        assert!(
            css.contains("backdrop-filter:blur(calc(12 * var(--desegnos-unit)));"),
            "{css}"
        );
        assert!(css.contains("mix-blend-mode:multiply;"), "{css}");
    }

    #[test]
    fn corner_radii_and_per_side_dashed_borders_emit_valid_css() {
        let mut project = Project::untitled(
            "Borders".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let mut card = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 100.0,
            },
        );
        card.style.corner_radii = Some(crate::CornerRadii {
            top_left: 16.0,
            top_right: 16.0,
            bottom_right: 0.0,
            bottom_left: 4.0,
        });
        card.style.stroke = ElementStroke {
            color: Some("#334155".into()),
            width: 2.0,
            style: crate::StrokeStyle::Dashed,
            sides: crate::StrokeSides {
                top: false,
                right: false,
                bottom: true,
                left: true,
            },
        };
        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![card].into());
        project.validate().unwrap();

        let css = exported_css(&project);
        assert!(
            css.contains(
                "border-radius:calc(16 * var(--desegnos-unit)) calc(16 * var(--desegnos-unit)) calc(0 * var(--desegnos-unit)) calc(4 * var(--desegnos-unit));"
            ),
            "{css}"
        );
        assert!(
            css.contains("border-bottom:calc(2 * var(--desegnos-unit)) dashed #334155;"),
            "{css}"
        );
        assert!(
            css.contains("border-left:calc(2 * var(--desegnos-unit)) dashed #334155;"),
            "{css}"
        );
        assert!(!css.contains("border-top:"), "{css}");
        assert!(!css.contains("border-right:"), "{css}");
    }

    #[test]
    fn container_overflow_emits_visible_hidden_and_scroll() {
        let mut project = Project::untitled(
            "Overflow".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let mut clipped = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
            },
        );
        clipped.style.overflow = crate::Overflow::Hidden;
        let mut scrolled = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 220.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
            },
        );
        scrolled.style.overflow = crate::Overflow::Scroll;
        let visible = crate::empty_element(
            ElementKind::Box,
            crate::Rect {
                x: 440.0,
                y: 0.0,
                width: 200.0,
                height: 120.0,
            },
        );
        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![clipped, scrolled, visible].into());
        project.validate().unwrap();

        let css = exported_css(&project);
        assert!(css.contains("overflow:hidden;"), "{css}");
        assert!(css.contains("overflow:scroll;"), "{css}");
    }

    #[test]
    fn design_tokens_emit_css_variables_and_dark_mode_media_query() {
        let mut project = project();
        let brand_id = Uuid::new_v4();
        project.styles.colours.push(crate::ColourStyle {
            id: brand_id,
            name: "Brand Primary".into(),
            value: "#0d99ff".into(),
        });
        project = project
            .apply(
                project.revision,
                crate::Command::UpdateDesignTokens {
                    tokens: crate::DesignTokens {
                        spacing: vec![crate::TokenEntry {
                            id: Uuid::new_v4(),
                            name: "Space MD".into(),
                            value: "16px".into(),
                        }],
                        radii: vec![crate::TokenEntry {
                            id: Uuid::new_v4(),
                            name: "Card Radius".into(),
                            value: "8px".into(),
                        }],
                        shadows: vec![crate::TokenEntry {
                            id: Uuid::new_v4(),
                            name: "Card Elevation".into(),
                            value: "0 4px 12px rgba(0,0,0,0.12)".into(),
                        }],
                        dark_colours: vec![crate::ColourStyle {
                            id: brand_id,
                            name: "Brand Primary".into(),
                            value: "#38bdf8".into(),
                        }],
                    },
                },
            )
            .unwrap();

        let css = exported_css(&project);
        assert!(css.contains("--token-brand-primary:#0d99ff;"), "{css}");
        assert!(css.contains("--token-space-md:16px;"), "{css}");
        assert!(css.contains("--token-card-radius:8px;"), "{css}");
        assert!(
            css.contains("--token-card-elevation:0 4px 12px rgba(0,0,0,0.12);"),
            "{css}"
        );
        assert!(
            css.contains("@media (prefers-color-scheme: dark){:root{"),
            "{css}"
        );
        assert!(
            css.contains(&format!("--colour-{brand_id}:#38bdf8;")),
            "{css}"
        );
        assert!(css.contains("--token-brand-primary:#38bdf8;"), "{css}");
    }

    #[test]
    fn seo_favicon_opengraph_lang_and_custom_head_export() {
        let mut project = project();
        let page_id = project.pages[0].id;
        project = project
            .apply(
                project.revision,
                crate::Command::UpdateSiteSeo {
                    seo: crate::SiteSeo {
                        favicon: Some("/favicon.svg".into()),
                        lang: Some("fr".into()),
                        custom_head: Some("<meta name=\"generator\" content=\"desegnos\">".into()),
                    },
                },
            )
            .unwrap();
        project = project
            .apply(
                project.revision,
                crate::Command::UpdatePageSeo {
                    page_id,
                    seo: crate::PageSeo {
                        title: Some("Accueil & Produits".into()),
                        description: Some("Fast \"design\" tool".into()),
                        og_title: None,
                        og_description: None,
                        og_image: Some("https://example.com/share.png".into()),
                        custom_head: Some("<link rel=\"canonical\" href=\"https://example.com/\">".into()),
                    },
                },
            )
            .unwrap();

        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = String::from_utf8(bundle.files["index.html"].clone()).unwrap();
        assert!(html.contains("<html lang=\"fr\">"), "{html}");
        assert!(html.contains("<title>Accueil &amp; Produits</title>"), "{html}");
        assert!(html.contains("<link rel=\"icon\" href=\"/favicon.svg\">"), "{html}");
        assert!(
            html.contains("<meta name=\"description\" content=\"Fast &quot;design&quot; tool\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta property=\"og:title\" content=\"Accueil &amp; Produits\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta property=\"og:image\" content=\"https://example.com/share.png\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"twitter:card\" content=\"summary_large_image\">"),
            "{html}"
        );
        assert!(
            html.contains("<meta name=\"generator\" content=\"desegnos\">"),
            "{html}"
        );
        assert!(
            html.contains("<link rel=\"canonical\" href=\"https://example.com/\">"),
            "{html}"
        );

        // Give the same layout ordinary authored HTML with an unrelated author tag
        // and verify all five SEO settings still export while preserving the author tag.
        let size_id = project.pages[0].base_size_id();
        project = project
            .apply(
                project.revision,
                crate::Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: concat!(
                            "<!doctype html><html lang=\"en\"><head>",
                            "<meta charset=\"utf-8\">",
                            "<meta name=\"author\" content=\"KeepMe\">",
                            "<title>Old Author Title</title>",
                            "</head><body><main><p>Authored</p></main></body></html>"
                        )
                        .into(),
                        css: String::new(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let authored_bundle = direct_export_bundle(&project, &[]).unwrap();
        let authored_html = String::from_utf8(authored_bundle.files["index.html"].clone()).unwrap();
        assert!(authored_html.contains("<html lang=\"fr\">"), "{authored_html}");
        assert!(
            authored_html.contains("<title>Accueil &amp; Produits</title>"),
            "{authored_html}"
        );
        assert!(
            !authored_html.contains("Old Author Title"),
            "{authored_html}"
        );
        assert!(
            authored_html.contains("<link rel=\"icon\" href=\"/favicon.svg\">"),
            "{authored_html}"
        );
        assert!(
            authored_html
                .contains("<meta name=\"description\" content=\"Fast &quot;design&quot; tool\">"),
            "{authored_html}"
        );
        assert!(
            authored_html
                .contains("<meta property=\"og:title\" content=\"Accueil &amp; Produits\">"),
            "{authored_html}"
        );
        assert!(
            authored_html.contains(
                "<meta property=\"og:image\" content=\"https://example.com/share.png\">"
            ),
            "{authored_html}"
        );
        assert!(
            authored_html
                .contains("<meta name=\"twitter:card\" content=\"summary_large_image\">"),
            "{authored_html}"
        );
        assert!(
            authored_html.contains("<meta name=\"generator\" content=\"desegnos\">"),
            "{authored_html}"
        );
        assert!(
            authored_html.contains("<link rel=\"canonical\" href=\"https://example.com/\">"),
            "{authored_html}"
        );
        assert!(
            authored_html.contains("<meta name=\"author\" content=\"KeepMe\">"),
            "{authored_html}"
        );

        // Multi-layout responsive export: public entry `index.html` (the framed shell)
        // must also emit lang, title, favicon, description, OG/Twitter tags, and custom head.
        project = project
            .apply(
                project.revision,
                crate::Command::AddPageSize {
                    page_id,
                    size: crate::StoredPageSize {
                        elements: Default::default(),
                        code: None,
                        id: Uuid::new_v4(),
                        label: "Phone".into(),
                        width: 390,
                        height: 844,
                        kind: crate::BoundaryKind::Page,
                        x: 1500.0,
                        y: 0.0,
                    }.into(),
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let responsive_bundle = direct_export_bundle(&project, &[]).unwrap();
        let entry_html = String::from_utf8(responsive_bundle.files["index.html"].clone()).unwrap();
        assert!(entry_html.contains("<iframe class=\"desegnos-layout\""), "{entry_html}");
        assert!(entry_html.contains("<html lang=\"fr\">"), "{entry_html}");
        assert!(entry_html.contains("<title>Accueil &amp; Produits</title>"), "{entry_html}");
        assert!(entry_html.contains("<link rel=\"icon\" href=\"/favicon.svg\">"), "{entry_html}");
        assert!(
            entry_html.contains("<meta name=\"description\" content=\"Fast &quot;design&quot; tool\">"),
            "{entry_html}"
        );
        assert!(
            entry_html.contains("<meta property=\"og:title\" content=\"Accueil &amp; Produits\">"),
            "{entry_html}"
        );
        assert!(
            entry_html.contains("<meta property=\"og:image\" content=\"https://example.com/share.png\">"),
            "{entry_html}"
        );
        assert!(
            entry_html.contains("<meta name=\"twitter:card\" content=\"summary_large_image\">"),
            "{entry_html}"
        );
        assert!(
            entry_html.contains("<meta name=\"generator\" content=\"desegnos\">"),
            "{entry_html}"
        );
        assert!(
            entry_html.contains("<link rel=\"canonical\" href=\"https://example.com/\">"),
            "{entry_html}"
        );
    }

    #[test]
    fn semantic_tags_image_alt_and_link_controls_export() {
        let mut project = project();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();

        let mut header = element(ElementKind::Box);
        header.meta.html_tag = Some("header".into());

        let mut heading = element(ElementKind::Text);
        heading.text = "Welcome".into();
        heading.meta.html_tag = Some("h1".into());

        let mut ext_link = element(ElementKind::Link);
        ext_link.text = "Docs".into();
        ext_link.url = Some("https://example.com/docs".into());
        ext_link.meta.link_new_tab = true;

        let mut anchor_link = element(ElementKind::Link);
        anchor_link.text = "Jump".into();
        anchor_link.url = Some("#pricing".into());

        let mut mail_link = element(ElementKind::Link);
        mail_link.text = "Email".into();
        mail_link.url = Some("mailto:hi@example.com".into());

        let mut tel_link = element(ElementKind::Link);
        tel_link.text = "Call".into();
        tel_link.url = Some("tel:+15550100".into());

        let picture_id = Uuid::new_v4();
        project.pictures.insert(
            picture_id,
            crate::PictureData::from_bytes(
                "image/svg+xml",
                b"<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>".to_vec(),
            )
            .unwrap(),
        );
        let mut image = element(ElementKind::Image);
        image.image = Some(picture_id);
        image.meta.alt_text = Some("Company logo".into());

        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![
            header,
            heading,
            ext_link,
            anchor_link,
            mail_link,
            tel_link,
            image,
        ]
        .into());
        project.validate().unwrap();

        // Also exercise UpdateElementSemantics command on the heading.
        let heading_id = project.pages[0].sizes[0].elements()[1].id;
        project = project
            .apply(
                project.revision,
                crate::Command::UpdateElementSemantics {
                    page_id,
                    size_id,
                    element_id: heading_id,
                    html_tag: Some(Some("h2".into())),
                    alt_text: None,
                    link_new_tab: None,
                },
            )
            .unwrap();

        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = String::from_utf8(bundle.files["index.html"].clone()).unwrap();
        assert!(html.contains("<header "), "{html}");
        assert!(html.contains("</header>"), "{html}");
        assert!(html.contains("<h2 "), "{html}");
        assert!(html.contains("</h2>"), "{html}");
        assert!(
            html.contains("href=\"https://example.com/docs\" target=\"_blank\" rel=\"noopener noreferrer\""),
            "{html}"
        );
        assert!(html.contains("href=\"#pricing\""), "{html}");
        assert!(html.contains("href=\"mailto:hi@example.com\""), "{html}");
        assert!(html.contains("href=\"tel:+15550100\""), "{html}");
        assert!(html.contains("alt=\"Company logo\""), "{html}");
    }

    #[test]
    fn authored_markup_exports_semantic_tag_alt_text_and_link_new_tab() {
        let mut project = project();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();

        let wrapper = element(ElementKind::Box);
        let wrapper_id = wrapper.id;
        let (pic_id, pic_data) = crate::project_assets::store_picture_data(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
        )
        .unwrap();
        project.pictures.insert(pic_id, pic_data);
        let mut img_el = element(ElementKind::Image);
        img_el.image = Some(pic_id);
        img_el.meta.alt_text = Some("Hero graphic".into());
        let img_id = img_el.id;
        let mut link_el = element(ElementKind::Link);
        link_el.url = Some("https://example.com/docs".into());
        link_el.meta.link_new_tab = true;
        let link_id = link_el.id;

        project.pages[0].sizes.truncate(1);
        project.pages[0].sizes[0].replace_legacy_elements(vec![wrapper, img_el, link_el].into());
        project.validate().unwrap();

        project = project
            .apply(
                project.revision,
                crate::Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: format!(
                            concat!(
                                "<!doctype html><html><head></head><body>",
                                "<div data-d=\"{wrapper_id}\" class=\"hero\"><p>Hi</p></div>",
                                "<img data-d=\"{img_id}\" src=\"hero.png\">",
                                "<a data-d=\"{link_id}\" href=\"https://example.com/docs\">Docs</a>",
                                "</body></html>"
                            ),
                            wrapper_id = wrapper_id,
                            img_id = img_id,
                            link_id = link_id,
                        ),
                        css: String::new(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();

        project = project
            .apply(
                project.revision,
                crate::Command::UpdateElementSemantics {
                    page_id,
                    size_id,
                    element_id: wrapper_id,
                    html_tag: Some(Some("section".into())),
                    alt_text: None,
                    link_new_tab: None,
                },
            )
            .unwrap();

        let bundle = direct_export_bundle(&project, &[]).unwrap();
        let html = String::from_utf8(bundle.files["index.html"].clone()).unwrap();
        assert!(
            html.contains(&format!("<section data-d=\"{wrapper_id}\" class=\"hero\"><p>Hi</p></section>")),
            "{html}"
        );
        assert!(
            !html.contains(&format!("<div data-d=\"{wrapper_id}\"")),
            "{html}"
        );
        assert!(html.contains("alt=\"Hero graphic\""), "{html}");
        assert!(
            html.contains("target=\"_blank\"") && html.contains("rel=\"noopener noreferrer\""),
            "{html}"
        );
    }

    #[test]
    fn humanize_js_rewrites_known_selector_calls_without_mutating_page_copy() {
        let direct_id = Uuid::parse_str("12345678-1234-5678-1234-567812345678").unwrap();
        let direct_old = "d-12345678123456781234567812345678";
        let indirect_id = Uuid::parse_str("abcdef01-2345-6789-abcd-ef0123456789").unwrap();
        let indirect_old = "d-abcdef0123456789abcdef0123456789";
        let html = format!(
            r#"<button class="{direct_old}" data-d="{direct_id}">Go</button><button class="{indirect_old}" data-d="{indirect_id}">Stay</button>"#
        );
        let css = format!(".{direct_old} {{ color: red; }}\n.{indirect_old} {{ color: blue; }}");
        let js = format!(
            "const btn = document.querySelector('.{direct_old}');\n\
             btn.classList.add('{direct_old}');\n\
             const selector = '.{indirect_old}';\n\
             const button = document.querySelector(selector);\n\
             document.body.textContent = 'Token is .{indirect_old}';\n"
        );
        let mut el_direct = crate::empty_element(
            ElementKind::Button,
            crate::Rect { x: 0., y: 0., width: 120., height: 40. },
        );
        el_direct.id = direct_id;
        el_direct.name = Some("Action".to_string());
        let mut el_indirect = crate::empty_element(
            ElementKind::Button,
            crate::Rect { x: 0., y: 50., width: 120., height: 40. },
        );
        el_indirect.id = indirect_id;
        el_indirect.name = Some("Indirect".to_string());
        let code = crate::PageCode { html, css, js };
        let (out, renamed) = humanize_class_names(&code, &[el_direct, el_indirect]);
        assert_eq!(renamed, 1);
        // Direct selector/classList reference renames cleanly.
        assert!(out.html.contains(r#"class="action""#), "{}", out.html);
        assert!(out.css.contains(".action { color: red; }"), "{}", out.css);
        assert!(
            out.js.contains("document.querySelector('.action')"),
            "{}",
            out.js
        );
        assert!(out.js.contains("btn.classList.add('action')"), "{}", out.js);
        // Indirect selector variable + page copy keep the generated class in sync everywhere.
        assert!(
            out.html.contains(&format!(r#"class="{indirect_old}""#)),
            "{}",
            out.html
        );
        assert!(
            out.css.contains(&format!(".{indirect_old} {{ color: blue; }}")),
            "{}",
            out.css
        );
        assert!(
            out.js.contains(&format!("const selector = '.{indirect_old}';")),
            "{}",
            out.js
        );
        assert!(
            out.js
                .contains(&format!("document.body.textContent = 'Token is .{indirect_old}'")),
            "visible page copy must not be rewritten: {}",
            out.js
        );
    }

    #[test]
    fn humanize_skips_renaming_when_js_computes_d_selector_dynamically() {
        let btn_id = Uuid::parse_str("12345678-1234-5678-1234-567812345678").unwrap();
        let old_class = "d-12345678123456781234567812345678";
        let html = format!(
            r#"<button class="{old_class}" data-d="{btn_id}">Before</button>"#
        );
        let css = format!(".{old_class} {{ color: red; }}");
        let js = "const node = document.querySelector('button'); const selector = '.d-' + node.dataset.d.replaceAll('-', ''); const found = document.querySelector(selector); if (found) found.textContent = 'Ready';".to_string();
        let mut btn = crate::empty_element(
            ElementKind::Button,
            crate::Rect { x: 0., y: 0., width: 120., height: 40. },
        );
        btn.id = btn_id;
        btn.name = Some("Action".to_string());

        let code = crate::PageCode {
            html: html.clone(),
            css: css.clone(),
            js: js.clone(),
        };
        let (out, renamed) = humanize_class_names(&code, &[btn.clone()]);
        assert_eq!(renamed, 0);
        assert_eq!(out.html, html);
        assert_eq!(out.css, css);
        assert_eq!(out.js, js);

        let template_code = crate::PageCode {
            html: html.clone(),
            css: css.clone(),
            js: "const node = document.querySelector('button'); const found = document.querySelector(`.d-${node.dataset.d.replaceAll('-', '')}`);".to_string(),
        };
        let (tpl_out, tpl_renamed) = humanize_class_names(&template_code, &[btn]);
        assert_eq!(tpl_renamed, 0);
        assert_eq!(tpl_out.html, html);
        assert_eq!(tpl_out.css, css);
    }

    #[test]
    fn materialize_model_slots_expands_active_layout_with_duplicate_widths_while_export_rejects() {
        let mut project = Project::untitled(
            "DupWidths".into(),
            crate::Appearance::Light,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let first_size = project.pages[0].sizes[0].id;
        // Make a second layout on the same page with the exact same width (1440px).
        let mut second = project.pages[0].sizes[0].clone();
        second.id = Uuid::new_v4();
        second.label = "Desktop Alt".into();
        let second_size = second.id;
        project.pages[0].sizes = vec![project.pages[0].sizes[0].clone(), second].into();

        let mut layer_a = crate::empty_element(
            ElementKind::Text,
            crate::Rect { x: 20., y: 20., width: 200., height: 40. },
        );
        layer_a.name = Some("Hero Title".into());
        layer_a.text = "Layout A".into();
        let id_a = layer_a.id;

        let mut layer_b = crate::empty_element(
            ElementKind::Text,
            crate::Rect { x: 20., y: 20., width: 200., height: 40. },
        );
        layer_b.name = Some("Alt Title".into());
        layer_b.text = "Layout B".into();
        let id_b = layer_b.id;

        project.pages[0].sizes.as_mut()[0].replace_legacy_elements(vec![layer_a].into());
        project.pages[0].sizes.as_mut()[1].replace_legacy_elements(vec![layer_b].into());

        let code_a = crate::PageCode {
            html: format!(
                "<main><template data-d=\"{id_a}\" data-desegnos-model></template></main>"
            ),
            css: String::new(),
            js: String::new(),
        };
        let code_b = crate::PageCode {
            html: format!(
                "<main><template data-d=\"{id_b}\" data-desegnos-model></template></main>"
            ),
            css: String::new(),
            js: String::new(),
        };
        project.pages[0].sizes.as_mut()[0].replace_file_code(Some((code_a.clone()).into()));
        project.pages[0].sizes.as_mut()[1].replace_file_code(Some((code_b.clone()).into()));

        // Formatting layout A expands only layout A's slot even though layout B shares width 1440px.
        let (materialized_a, count) =
            materialize_model_slots(&project, page_id, first_size, &code_a);
        assert_eq!(count, 1);
        assert!(!materialized_a.html.contains("data-desegnos-model"));
        assert!(materialized_a.html.contains("Layout A"));
        assert!(materialized_a.css.contains(".hero-title {"));
        // Layout B remains completely untouched.
        assert_eq!(
            project.pages[0].size(second_size).unwrap().code().unwrap(),
            &code_b
        );
        // Website export must still reject duplicate widths on the page.
        assert!(direct_export_bundle(&project, &[]).is_err());
    }

    #[test]
    fn reparenting_authored_text_into_rectangle_updates_css_left_top_to_parent_relative() {
        let mut project = Project::untitled(
            "Reparent Test".into(),
            crate::Appearance::Dark,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let mut rect_el = crate::empty_element(
            ElementKind::Box,
            crate::Rect { x: 828.0, y: 352.0, width: 308.0, height: 379.0 },
        );
        rect_el.name = Some("Rectangle 1".into());
        let rect_id = rect_el.id;
        let mut text_el = crate::empty_element(
            ElementKind::Text,
            crate::Rect { x: 828.0, y: 352.0, width: 308.0, height: 379.0 },
        );
        text_el.name = Some("Text 1".into());
        text_el.text = "Hello".into();
        let text_id = text_el.id;
        project.pages[0].sizes.as_mut()[0].replace_legacy_elements(vec![rect_el, text_el].into());
        let html = format!(
            "<!doctype html><html><body><main>\n<div class=\"rectangle-1\" data-desegnos-layer data-d=\"{rect_id}\"></div>\n<div class=\"text-1\" data-desegnos-layer data-d=\"{text_id}\">Hello</div>\n</main></body></html>"
        );
        let css = ".rectangle-1 {\n  position: absolute;\n  left: calc(828 * var(--desegnos-unit));\n  top: calc(352 * var(--desegnos-unit));\n  width: calc(308 * var(--desegnos-unit));\n  height: calc(379 * var(--desegnos-unit));\n}\n.text-1 {\n  position: absolute;\n  left: calc(828 * var(--desegnos-unit));\n  top: calc(352 * var(--desegnos-unit));\n  width: calc(308 * var(--desegnos-unit));\n  height: calc(379 * var(--desegnos-unit));\n}\n".to_string();
        project.pages[0].sizes.as_mut()[0].replace_file_code(Some(crate::PageCode { html, css, js: String::new() }.into()));

        // Move Text 1 into Rectangle 1 at parent-relative (0, 0).
        project.move_elements(vec![crate::ElementMove {
            id: text_id,
            to_page_id: page_id,
            to_parent_id: Some(rect_id),
            index: 0,
            rect: crate::Rect { x: 0.0, y: 0.0, width: 308.0, height: 379.0 },
            size_id: Some(size_id),
        }]).unwrap();

        let code = project.pages[0].sizes[0].code().unwrap();
        assert!(code.css.contains(".text-1 {\n  position: absolute;\n  left: calc(0 * var(--desegnos-unit));\n  top: calc(0 * var(--desegnos-unit));"), "CSS after reparent:\n{}", code.css);

        // Move Text 1 back out to root at (828, 352).
        project.move_elements(vec![crate::ElementMove {
            id: text_id,
            to_page_id: page_id,
            to_parent_id: None,
            index: 1,
            rect: crate::Rect { x: 828.0, y: 352.0, width: 308.0, height: 379.0 },
            size_id: Some(size_id),
        }]).unwrap();

        let code = project.pages[0].sizes[0].code().unwrap();
        assert!(code.css.contains(".text-1 {\n  position: absolute;\n  left: calc(828 * var(--desegnos-unit));\n  top: calc(352 * var(--desegnos-unit));"), "CSS after unparent:\n{}", code.css);
    }

    #[test]
    fn consolidate_preserves_fixed_px_translate_when_design_unit_is_responsive_cqw() {
        let id = Uuid::new_v4();
        let html = format!(
            "<div class=\"text-1\" data-desegnos-layer data-d=\"{id}\" data-desegnos-id=\"{id}\">Line one\n  Line two</div>"
        );
        let css = format!(
            ":root {{ --desegnos-unit: calc(100cqw / 1440); }}\n\
             .text-1 {{ position: absolute; left: calc(410 * var(--desegnos-unit)); top: calc(292 * var(--desegnos-unit)); width: calc(255 * var(--desegnos-unit)); height: calc(92 * var(--desegnos-unit)); }}\n\
             /* desegnos-position:{id} */\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{translate:-20px -32px!important;}}\n/* end desegnos-position */\n"
        );
        let (folded, count) = consolidate_generated_blocks(&html, &css);
        assert_eq!(count, 0, "must not fold mixed-unit px translate into responsive cqw: {folded}");
        assert!(folded.contains("translate:-20px -32px!important;"), "{folded}");
        assert!(folded.contains("left: calc(410 * var(--desegnos-unit));"), "{folded}");
    }

    #[test]
    fn reparenting_authored_text_with_css_id_selector_updates_id_rule_and_declines_shared_selector() {
        let mut project = Project::untitled(
            "Reparent ID Test".into(),
            crate::Appearance::Dark,
            crate::CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let mut rect_el = crate::empty_element(
            ElementKind::Box,
            crate::Rect { x: 310.0, y: 220.0, width: 300.0, height: 240.0 },
        );
        rect_el.name = Some("Card".into());
        let rect_id = rect_el.id;
        let mut text_el = crate::empty_element(
            ElementKind::Text,
            crate::Rect { x: 362.0, y: 278.0, width: 160.0, height: 40.0 },
        );
        text_el.name = Some("Pink Label".into());
        text_el.text = "Hello".into();
        let text_id = text_el.id;
        project.pages[0].sizes.as_mut()[0].replace_legacy_elements(vec![rect_el, text_el].into());
        let html = format!(
            "<!doctype html><html><body><main>\n<div class=\"card\" data-desegnos-layer data-d=\"{rect_id}\"></div>\n<div id=\"custom-label\" data-desegnos-layer data-d=\"{text_id}\">Hello</div>\n</main></body></html>"
        );
        let css = ".card {\n  position: absolute;\n  left: calc(310 * var(--desegnos-unit));\n  top: calc(220 * var(--desegnos-unit));\n  width: calc(300 * var(--desegnos-unit));\n  height: calc(240 * var(--desegnos-unit));\n}\n#custom-label {\n  position: absolute;\n  left: 362px;\n  top: 278px;\n}\n".to_string();
        project.pages[0].sizes.as_mut()[0].replace_file_code(Some(crate::PageCode { html, css, js: String::new() }.into()));

        // Reparent #custom-label into .card at parent-relative (52, 58).
        project.move_elements(vec![crate::ElementMove {
            id: text_id,
            to_page_id: page_id,
            to_parent_id: Some(rect_id),
            index: 0,
            rect: crate::Rect { x: 52.0, y: 58.0, width: 160.0, height: 40.0 },
            size_id: Some(size_id),
        }]).unwrap();
        let code = project.pages[0].sizes[0].code().unwrap();
        assert!(code.css.contains("#custom-label {\n  position: absolute;\n  left: 52px;\n  top: 58px;\n}"), "CSS:\n{}", code.css);

        // Reparent back out to root at (362, 278).
        project.move_elements(vec![crate::ElementMove {
            id: text_id,
            to_page_id: page_id,
            to_parent_id: None,
            index: 1,
            rect: crate::Rect { x: 362.0, y: 278.0, width: 160.0, height: 40.0 },
            size_id: Some(size_id),
        }]).unwrap();
        let code = project.pages[0].sizes[0].code().unwrap();
        assert!(code.css.contains("#custom-label {\n  position: absolute;\n  left: 362px;\n  top: 278px;\n}"), "CSS:\n{}", code.css);

        // If positioned only by a shared class, reparenting must decline instead of jumping.
        let shared_html = format!(
            "<!doctype html><html><body><main>\n<div class=\"card\" data-desegnos-layer data-d=\"{rect_id}\"></div>\n<div class=\"shared-pos\" data-desegnos-layer data-d=\"{text_id}\">Hello</div>\n<div class=\"shared-pos\">Other</div>\n</main></body></html>"
        );
        let shared_css = ".card { position: absolute; left: 310px; top: 220px; }\n.shared-pos { position: absolute; left: 362px; top: 278px; }\n".to_string();
        project.pages[0].sizes.as_mut()[0].replace_file_code(Some(crate::PageCode { html: shared_html, css: shared_css, js: String::new() }.into()));
        assert!(project.move_elements(vec![crate::ElementMove {
            id: text_id,
            to_page_id: page_id,
            to_parent_id: Some(rect_id),
            index: 0,
            rect: crate::Rect { x: 52.0, y: 58.0, width: 160.0, height: 40.0 },
            size_id: Some(size_id),
        }]).is_err());
    }

    #[test]
    fn custom_vector_paths_and_clips_export_as_scalable_svg_with_single_step_undo() {
        use crate::{Command, ElementKind, ElementPatch, PathNode, Rect, Session, VectorPath};

        let mut project = Project::new(
            "Vector Shapes".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let sibling_id = Uuid::new_v4();
        project.pages[0].sizes.push(crate::StoredPageSize {
            id: sibling_id,
            label: "Tablet".into(),
            width: 768,
            height: 1024,
            kind: crate::BoundaryKind::Page,
            x: 1400.0,
            y: 0.0,
            elements: Default::default(),
            code: None,
        }.into());
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let desktop_id = session.project().pages[0].sizes[0].id;

        // 1. Closed irregular blob (mix of corner + cubic Bézier curve)
        let blob_nodes = vec![
            PathNode::corner(40.0, 40.0),
            PathNode {
                x: 200.0,
                y: 60.0,
                in_handle: Some([150.0, 10.0]),
                out_handle: Some([240.0, 110.0]),
            },
            PathNode::corner(120.0, 180.0),
        ];
        let (blob_rect, blob_path) = VectorPath::from_world_nodes(&blob_nodes, true).unwrap();
        let mut blob = empty_element(ElementKind::Path { path: blob_path }, blob_rect);
        blob.style.fill = Some("#2563eb".into());
        let blob_id = blob.id;

        // 2. Open squiggle
        let squiggle_nodes = vec![
            PathNode::corner(280.0, 60.0),
            PathNode {
                x: 360.0,
                y: 120.0,
                in_handle: Some([320.0, 30.0]),
                out_handle: Some([400.0, 200.0]),
            },
            PathNode::corner(460.0, 80.0),
        ];
        let (sq_rect, sq_path) = VectorPath::from_world_nodes(&squiggle_nodes, false).unwrap();
        let squiggle = empty_element(ElementKind::Path { path: sq_path }, sq_rect);
        let squiggle_id = squiggle.id;

        // 3. Linked button with custom closed clip shape
        let mut btn = empty_element(
            ElementKind::Button,
            Rect { x: 40.0, y: 240.0, width: 180.0, height: 56.0 },
        );
        btn.text = "Visit".into();
        btn.url = Some("https://example.com".into());
        let btn_id = btn.id;

        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![blob, squiggle, btn],
                    picture_data_uri: None,
                    size_id: Some(desktop_id),
                },
            )
            .unwrap();

        // Sibling layout remains untouched.
        assert!(session.project().pages[0].size(sibling_id).unwrap().elements().is_empty());

        // Apply custom clip shape to the linked button in one undoable command.
        let clip_nodes = vec![
            PathNode::corner(40.0, 240.0),
            PathNode::corner(220.0, 250.0),
            PathNode::corner(200.0, 296.0),
            PathNode::corner(50.0, 290.0),
        ];
        let clip_path = VectorPath::normalized_to_rect(
            &clip_nodes,
            Rect { x: 40.0, y: 240.0, width: 180.0, height: 56.0 },
            true,
        )
        .unwrap();
        let mut clipped_style = session.project().element(btn_id).unwrap().1.style.clone();
        clipped_style.clip_path = Some(clip_path);
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: btn_id,
                        style: Some(clipped_style),
                        size_id: Some(desktop_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();

        // Verify exported website contains crisp SVG vector paths + scalable objectBoundingBox clipPath
        // while preserving the linked button's `<a href="https://example.com">`.
        let exported = direct_export_bundle(session.project(), &[]).unwrap();
        let desktop_html_key = format!("index.desegnos-layout-{}.html", desktop_id.simple());
        let desktop_css_key = format!("index.desegnos-layout-{}.css", desktop_id.simple());
        let index_html = String::from_utf8(exported.files.get(&desktop_html_key).unwrap().clone()).unwrap();
        let index_css = String::from_utf8(exported.files.get(&desktop_css_key).unwrap().clone()).unwrap();
        assert!(index_html.contains("viewBox=\"0 0 1000 1000\""), "HTML:\n{index_html}");
        assert!(index_html.contains("vector-effect=\"non-scaling-stroke\""), "HTML:\n{index_html}");
        assert!(index_html.contains(&format!("id=\"d-clip-{btn_id}\" clipPathUnits=\"objectBoundingBox\"")), "HTML:\n{index_html}");
        assert!(index_html.contains("href=\"https://example.com\""), "HTML:\n{index_html}");
        assert!(index_css.contains(&format!("clip-path:url(#d-clip-{btn_id});")), "CSS:\n{index_css}");

        // Verify native SVG canvas render also succeeds for both paths and clipped button.
        let canvas_svg = crate::render::boundary_svg(session.project(), &session.project().pages[0], desktop_id).unwrap();
        assert!(canvas_svg.contains("<clipPath"), "Canvas SVG:\n{canvas_svg}");
        assert!(canvas_svg.contains("<path d="), "Canvas SVG:\n{canvas_svg}");

        // Edit a point on the closed blob in one Undo step.
        let mut edited_nodes = blob_nodes.clone();
        edited_nodes[0] = PathNode::corner(10.0, 20.0);
        let (edited_rect, edited_path) = VectorPath::from_world_nodes(&edited_nodes, true).unwrap();
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: blob_id,
                        rect: Some(edited_rect),
                        path: Some(edited_path),
                        size_id: Some(desktop_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        assert_eq!(session.project().element(blob_id).unwrap().1.rect.x, 10.0);

        // One Undo restores the blob's previous point; a second Undo unclips the button.
        session.undo().unwrap();
        assert_eq!(session.project().element(blob_id).unwrap().1.rect.x, blob_rect.x);
        session.undo().unwrap();
        assert!(session.project().element(btn_id).unwrap().1.style.clip_path.is_none());
        assert!(session.project().element(squiggle_id).is_some());
    }

    #[test]
    fn open_vector_path_with_preserved_fill_renders_and_exports_stroke_only_without_mutating_fill() {
        use crate::{
            Appearance, Command, ElementKind, ElementPatch, PathNode, Project, Session, VectorPath,
            Viewport, empty_element,
        };
        let project = Project::new(
            "Open Path Preserve".to_owned(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let desktop_id = session.project().pages[0].sizes[0].id;

        let nodes = vec![
            PathNode::corner(40.0, 40.0),
            PathNode::corner(200.0, 40.0),
            PathNode::corner(120.0, 180.0),
        ];
        let (rect, mut vp) = VectorPath::from_world_nodes(&nodes, true).unwrap();
        let mut shape = empty_element(ElementKind::Path { path: vp.clone() }, rect);
        shape.style.fill = Some("#f1269b".to_owned());
        shape.style.stroke.color = None;
        shape.style.stroke.width = 0.0;
        let shape_id = shape.id;

        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![shape],
                    size_id: Some(desktop_id),
                    picture_data_uri: None,
                },
            )
            .unwrap();

        // Open the path without touching style (preserving custom fill & stroke-free state).
        vp.closed = false;
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: shape_id,
                        path: Some(vp.clone()),
                        size_id: Some(desktop_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();

        // Canvas SVG and exported HTML must render stroke-only (fill="none", 2px fallback stroke).
        let open_svg =
            crate::render::boundary_svg(session.project(), &session.project().pages[0], desktop_id)
                .unwrap();
        assert!(
            !open_svg.contains("#f1269b")
                && open_svg.contains("fill=\"none\"")
                && open_svg.contains("stroke-width=\"2.000\""),
            "Open canvas SVG should omit preserved fill and draw 2px fallback stroke:\n{open_svg}"
        );
        let desktop_html_key = format!("index.desegnos-layout-{}.html", desktop_id.simple());
        let open_bundle = direct_export_bundle(session.project(), &[]).unwrap();
        let open_html = String::from_utf8(
            open_bundle
                .files
                .get(&desktop_html_key)
                .or_else(|| open_bundle.files.get("index.html"))
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert!(
            open_html.contains("fill=\"none\"") && open_html.contains("stroke-width=\"2\""),
            "Open exported HTML should have fill=\"none\" and 2px fallback stroke:\n{open_html}"
        );

        // Reclosing restores the preserved #f1269b fill with no synthesized stroke.
        vp.closed = true;
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: shape_id,
                        path: Some(vp),
                        size_id: Some(desktop_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let closed_bundle = direct_export_bundle(session.project(), &[]).unwrap();
        let closed_html = String::from_utf8(
            closed_bundle
                .files
                .get(&desktop_html_key)
                .or_else(|| closed_bundle.files.get("index.html"))
                .unwrap()
                .clone(),
        )
        .unwrap();
        assert!(
            closed_html.contains("fill=\"#f1269b\"") && !closed_html.contains("stroke-width="),
            "Reclosed exported HTML should restore #f1269b fill and remain stroke-free:\n{closed_html}"
        );
    }

    #[test]
    fn drawn_vector_rectangle_supports_corner_rounding_shadows_and_links_in_canvas_and_export() {
        use crate::{Appearance, Command, Project, Session, Viewport};
        let project = Project::new(
            "Vector Properties".to_owned(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut session = Session::new(project).unwrap();
        let page_id = session.project().pages[0].id;
        let desktop_id = session.project().pages[0].sizes[0].id;

        // Hand-drawn 4-corner rectangle (200x100) with radius=20, drop shadow, and link URL.
        let (rect, vp) = crate::elements::VectorPath::from_world_nodes(
            &[
                crate::elements::PathNode::corner(100.0, 100.0),
                crate::elements::PathNode::corner(300.0, 100.0),
                crate::elements::PathNode::corner(300.0, 200.0),
                crate::elements::PathNode::corner(100.0, 200.0),
            ],
            true,
        )
        .unwrap();
        let mut shape = crate::empty_element(ElementKind::Path { path: vp }, rect);
        shape.style.fill = Some("#2563eb".into());
        shape.style.radius = 20.0;
        shape.style.shadow = crate::elements::ElementShadow {
            x: 0.0,
            y: 8.0,
            blur: 16.0,
            spread: 0.0,
            color: Some("#00000059".into()),
            color_style: None,
            inset: false,
        };
        shape.style.shadows.push(crate::elements::ElementShadow {
            x: 2.0,
            y: 4.0,
            blur: 10.0,
            spread: 0.0,
            color: Some("#11223388".into()),
            color_style: None,
            inset: true,
        });
        shape.url = Some("https://example.com".into());

        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![shape],
                    picture_data_uri: None,
                    size_id: Some(desktop_id),
                },
            )
            .unwrap();

        // Canvas SVG should contain cubic Bézier fillet commands (`C`), drop shadow blur, and clipped inner shadow.
        let canvas_svg =
            crate::render::boundary_svg(session.project(), &session.project().pages[0], desktop_id)
                .unwrap();
        assert!(
            canvas_svg.contains("C100.000")
                && canvas_svg.contains("feGaussianBlur")
                && canvas_svg.contains("rgba(17,34,51,0.533)"),
            "Canvas SVG should render rounded corners, drop shadow, and clipped inner shadow:\n{canvas_svg}"
        );

        // Exported HTML/CSS should emit rounded SVG path (`C`), `drop-shadow(...)`, and `<a ... href="https://example.com">`.
        let bundle = direct_export_bundle(session.project(), &[]).unwrap();
        let desktop_html_key = format!("index.desegnos-layout-{}.html", desktop_id.simple());
        let html = String::from_utf8(
            bundle
                .files
                .get(&desktop_html_key)
                .or_else(|| bundle.files.get("index.html"))
                .unwrap()
                .clone(),
        )
        .unwrap();
        let css = bundle
            .files
            .iter()
            .filter(|(k, _)| k.ends_with(".css"))
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            html.contains("<a ") && html.contains("href=\"https://example.com\""),
            "Drawn vector path with URL should export as a hyperlink:\n{html}"
        );
        assert!(
            html.contains(" C ") && html.contains("d-inset-") && html.contains("feComposite"),
            "Drawn vector rectangle with radius=20 and inner shadow should export rounded Bézier corners and SVG inset filter:\n{html}"
        );
        assert!(
            css.contains("drop-shadow("),
            "Drawn vector path with shadow should export CSS drop-shadow:\n{css}"
        );
    }

    #[test]
    fn touching_seam_segments_only_cover_shared_subsegments_not_opposite_gutters() {
        let pt = |x: f64, y: f64| crate::PathNode {
            x,
            y,
            in_handle: None,
            out_handle: None,
        };
        let make_rect_path = |x: f64, y: f64, w: f64, h: f64, fill: &str| {
            let mut el = crate::empty_element(
                crate::ElementKind::Path {
                    path: crate::VectorPath {
                        nodes: vec![pt(0.0, 0.0), pt(1.0, 0.0), pt(1.0, 1.0), pt(0.0, 1.0)],
                        closed: true,
                    },
                },
                crate::Rect { x, y, width: w, height: h },
            );
            el.style.fill = Some(fill.to_owned());
            el
        };
        // Paired 0.8px gutter: green [410..430] & [430..450] touch at x=430;
        // magenta [450.8..470.8] & [470.8..490.8] touch at x=470.8.
        let g1 = make_rect_path(410.0, 420.0, 20.0, 120.0, "#17c781");
        let g2 = make_rect_path(430.0, 420.0, 20.0, 120.0, "#17c781");
        let m1 = make_rect_path(450.8, 420.0, 20.0, 120.0, "#f739b7");
        let m2 = make_rect_path(470.8, 420.0, 20.0, 120.0, "#f739b7");
        // Partial edge contact: tall [100..120, y=0..120] touches short [120..140, y=0..60] only on top half.
        let tall = make_rect_path(100.0, 0.0, 20.0, 120.0, "#17c781");
        let short = make_rect_path(120.0, 0.0, 20.0, 60.0, "#f739b7");

        let segs = super::collect_touching_seam_segments(&[g1.clone(), g2.clone(), m1.clone(), m2.clone(), tall.clone(), short.clone()]);
        // Inner green (g2) must ONLY have a seam on its left edge (x=0), never its right edge (x=1000) facing the 0.8px gutter.
        let g2_segs = segs.get(&g2.id).expect("g2 touches g1");
        assert_eq!(g2_segs.len(), 1);
        assert!((g2_segs[0].0.0 - 0.0).abs() < 1e-3 && (g2_segs[0].1.0 - 0.0).abs() < 1e-3);
        // Inner magenta (m1) must ONLY have a seam on its right edge (x=1000), never its left edge (x=0) facing the 0.8px gutter.
        let m1_segs = segs.get(&m1.id).expect("m1 touches m2");
        assert_eq!(m1_segs.len(), 1);
        assert!((m1_segs[0].0.0 - 1000.0).abs() < 1e-3 && (m1_segs[0].1.0 - 1000.0).abs() < 1e-3);
        // Partial contact on tall: seam runs ONLY y=0..500 in viewBox coords, never 500..1000.
        let tall_segs = segs.get(&tall.id).expect("tall touches short");
        assert_eq!(tall_segs.len(), 1);
        assert!((tall_segs[0].0.0 - 1000.0).abs() < 1e-3 && (tall_segs[0].1.0 - 1000.0).abs() < 1e-3);
        let y_min = tall_segs[0].0.1.min(tall_segs[0].1.1);
        let y_max = tall_segs[0].0.1.max(tall_segs[0].1.1);
        assert!((y_min - 0.0).abs() < 1e-3 && (y_max - 500.0).abs() < 1e-3, "got y={y_min}..{y_max}");
    }
}
