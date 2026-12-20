use std::{collections::BTreeSet, ops::Range, sync::OnceLock};
use tree_sitter::{Language, Node, Parser, Tree};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Tab {
    Html,
    #[default]
    Css,
    Js,
}

impl Tab {
    pub fn key(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Css => "css",
            Self::Js => "js",
        }
    }

    pub fn language_name(self) -> &'static str {
        match self {
            Self::Js => "javascript",
            _ => self.key(),
        }
    }

    fn language(self) -> Language {
        match self {
            Self::Html => tree_sitter_html::LANGUAGE.into(),
            Self::Css => tree_sitter_css::LANGUAGE.into(),
            Self::Js => tree_sitter_javascript::LANGUAGE.into(),
        }
    }

    pub(super) fn parse(self, source: &str) -> Option<Tree> {
        let mut parser = Parser::new();
        if source.len() > 2 * 1024 * 1024 || parser.set_language(&self.language()).is_err() {
            return None;
        }
        parser.parse(source, None)
    }
}

pub(super) fn register_languages() {
    use gpui_component::highlighter::{LanguageConfig, LanguageRegistry};
    static REGISTERED: OnceLock<()> = OnceLock::new();
    REGISTERED.get_or_init(|| {
        for tab in [Tab::Html, Tab::Css, Tab::Js] {
            let (highlights, injections, locals, languages) = match tab {
                Tab::Html => (
                    tree_sitter_html::HIGHLIGHTS_QUERY,
                    tree_sitter_html::INJECTIONS_QUERY,
                    "",
                    vec!["css".into(), "javascript".into()],
                ),
                Tab::Css => (tree_sitter_css::HIGHLIGHTS_QUERY, "", "", vec![]),
                Tab::Js => (
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    "",
                    tree_sitter_javascript::LOCALS_QUERY,
                    vec![],
                ),
            };
            let name = tab.language_name();
            LanguageRegistry::singleton().register(
                name,
                &LanguageConfig::new(
                    name,
                    tab.language(),
                    languages,
                    highlights,
                    injections,
                    locals,
                ),
            );
        }
    });
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Targets {
    pub ids: BTreeSet<Uuid>,
    pub selectors: BTreeSet<String>,
}

impl Targets {
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.selectors.is_empty()
    }

    fn add_selector(&mut self, selector: String) {
        // A malformed or huge unsaved buffer shouldn't enqueue an unbounded CEF command.
        if selector.is_empty() || selector.len() > 2048 || self.selectors.len() >= 256 {
            return;
        }
        if let Some(id) = direct_id(&selector) {
            self.ids.insert(id);
        } else {
            self.selectors.insert(selector);
        }
    }
}

fn trimmed_attribute(mut value: &str) -> &str {
    value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|v| v.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

fn direct_id(selector: &str) -> Option<Uuid> {
    let (name, value) = selector
        .strip_prefix('[')?
        .strip_suffix(']')?
        .split_once('=')?;
    if matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "data-d" | "data-desegnos-id"
    ) {
        Uuid::parse_str(trimmed_attribute(value)).ok()
    } else {
        None
    }
}

pub(super) fn id_selector(id: Uuid) -> String {
    format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]")
}

fn intersects(node: Node<'_>, range: &Range<usize>) -> bool {
    let bounds = node.byte_range();
    if range.is_empty() {
        bounds.contains(&range.start)
    } else {
        bounds.start < range.end && range.start < bounds.end
    }
}

pub(super) fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}

fn start_tag(node: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| matches!(child.kind(), "start_tag" | "self_closing_tag"))
}

fn attribute<'a>(tag: Node<'_>, source: &'a str, name: &str) -> Option<&'a str> {
    let mut cursor = tag.walk();
    tag.named_children(&mut cursor)
        .filter(|child| child.kind() == "attribute")
        .find_map(|child| {
            let key = child.named_child(0)?;
            let value = child.named_child(1)?;
            node_text(key, source)
                .eq_ignore_ascii_case(name)
                .then(|| trimmed_attribute(node_text(value, source)))
        })
}

fn element_id(tag: Node<'_>, source: &str) -> Option<Uuid> {
    ["data-d", "data-desegnos-id"]
        .iter()
        .filter_map(|name| attribute(tag, source, name))
        .find_map(|value| value.parse().ok())
}

fn html_hook_offset(tag: Node<'_>, source: &str, id: Uuid) -> Option<usize> {
    if element_id(tag, source) != Some(id) {
        return None;
    }
    if tag.start_position().row == tag.end_position().row {
        return Some(tag.start_byte());
    }
    // The formatter may put the opening tag's name on a line by itself.
    // Reveal the identifying attribute too, not just that bare tag name.
    let mut cursor = tag.walk();
    tag.named_children(&mut cursor)
        .find(|node| {
            node.kind() == "attribute"
                && node.named_child(0).is_some_and(|name| {
                    matches!(
                        node_text(name, source).to_ascii_lowercase().as_str(),
                        "data-d" | "data-desegnos-id"
                    )
                })
                && node.named_child(1).is_some_and(|value| {
                    trimmed_attribute(node_text(value, source)).parse::<Uuid>() == Ok(id)
                })
        })
        .map(|attribute| attribute.start_byte())
}

fn escape_identifier(text: &str) -> String {
    // CSS hex escapes safely represent digits at the start, quotes, spaces and punctuation.
    text.chars()
        .map(|ch| format!("\\{:x} ", ch as u32))
        .collect()
}

fn html_element(output: &mut Targets, source: &str, element: Node<'_>) {
    let Some(tag) = start_tag(element) else {
        return;
    };
    let Some(name) = tag_name(tag, source) else {
        return;
    };
    let name = name.to_ascii_lowercase();
    if [
        "html", "head", "body", "style", "script", "link", "meta", "title", "base",
    ]
    .contains(&name.as_str())
    {
        return;
    }
    let mut ancestor = Some(element);
    while let Some(node) = ancestor {
        if let Some(id) = start_tag(node).and_then(|tag| element_id(tag, source)) {
            output.ids.insert(id);
            return;
        }
        ancestor = node.parent();
    }
    output.add_selector(html_selector(element, source));
}

fn tag_name<'a>(tag: Node<'_>, source: &'a str) -> Option<&'a str> {
    tag.named_child(0)
        .filter(|node| node.kind() == "tag_name")
        .map(|node| node_text(node, source))
}

fn html_selector(element: Node<'_>, source: &str) -> String {
    let mut path = vec![];
    let mut next = Some(element);
    while let Some(node) = next {
        next = node.parent();
        let Some(tag) = start_tag(node) else { continue };
        if let Some(id) = attribute(tag, source, "id").filter(|id| !id.is_empty()) {
            path.push(format!("#{}", escape_identifier(id)));
            break;
        }
        let Some(name) = tag_name(tag, source) else {
            continue;
        };
        let mut nth = 1;
        let mut sibling = node.prev_named_sibling();
        while let Some(previous) = sibling {
            if start_tag(previous)
                .and_then(|tag| tag_name(tag, source))
                .is_some_and(|other| other.eq_ignore_ascii_case(name))
            {
                nth += 1;
            }
            sibling = previous.prev_named_sibling();
        }
        let name = escape_identifier(&name.to_ascii_lowercase());
        path.push(format!("{name}:nth-of-type({nth})"));
    }
    path.reverse();
    path.join(" > ")
}

// A range spanning children should not select every ancestor. Match a tag's
// own tokens or text (including its closing tag), rather than its subtree.
fn owns_html_range(element: Node<'_>, range: &Range<usize>) -> bool {
    let mut cursor = element.walk();
    element.named_children(&mut cursor).any(|node| {
        matches!(
            node.kind(),
            "start_tag" | "self_closing_tag" | "end_tag" | "text" | "entity"
        ) && intersects(node, range)
    })
}

fn css_selectors(source: &str) -> Vec<String> {
    selector_parts(source, 0)
        .into_iter()
        .map(|(part, _)| part)
        .collect()
}

fn selector_parts(source: &str, depth: usize) -> Vec<(String, bool)> {
    if depth > 24 {
        return vec![(source.to_owned(), false)];
    }
    let mut parts = vec![];
    let mut current = String::new();
    let mut transient = false;
    let mut quote = None;
    let mut escaped = false;
    let mut brackets = 0usize;
    let mut parens = 0usize;
    let mut iter = source.char_indices().peekable();
    while let Some((index, ch)) = iter.next() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if let Some(open) = quote {
            if open == ch {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '[' => brackets += 1,
                ']' => brackets = brackets.saturating_sub(1),
                '/' if source[index..].starts_with("/*") => {
                    let end = source[index + 2..]
                        .find("*/")
                        .map_or(source.len(), |i| index + i + 4);
                    while iter.peek().is_some_and(|(i, _)| *i < end) {
                        iter.next();
                    }
                    continue;
                }
                '(' if brackets == 0 => parens += 1,
                ')' if brackets == 0 => parens = parens.saturating_sub(1),
                ',' if brackets == 0 && parens == 0 => {
                    parts.push((current.trim().to_owned(), transient));
                    transient = false;
                    current.clear();
                    continue;
                }
                ':' if brackets == 0 && parens == 0 => {
                    let double = source[index..].starts_with("::");
                    let start = index + 1 + usize::from(double);
                    let end = source[start..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                        .map_or(source.len(), |end| start + end);
                    let name = source[start..end].to_ascii_lowercase();
                    let strip = double
                        || matches!(
                            name.as_str(),
                            "before"
                                | "after"
                                | "first-line"
                                | "first-letter"
                                | "hover"
                                | "focus"
                                | "focus-visible"
                                | "focus-within"
                                | "active"
                                | "visited"
                        );
                    let selector_function = matches!(name.as_str(), "is" | "where" | "has" | "not");
                    if strip || selector_function && source[end..].starts_with('(') {
                        let mut after = end;
                        if let Some(close) = function_end(&source[end..]) {
                            after += close + 1;
                            if !strip {
                                let filtered =
                                    selector_parts(&source[end + 1..end + close], depth + 1)
                                        .into_iter()
                                        .filter_map(|(part, changed)| {
                                            transient |= changed;
                                            // Negation of an interactive state is not a durable filter.
                                            (!(part.is_empty() || name == "not" && changed))
                                                .then_some(part)
                                        })
                                        .collect::<Vec<_>>();
                                if !filtered.is_empty() {
                                    current.push_str(&format!(":{name}({})", filtered.join(", ")));
                                }
                            }
                        } else if !strip {
                            current.push(ch);
                            continue;
                        }
                        while iter.peek().is_some_and(|(next, _)| *next < after) {
                            iter.next();
                        }
                        transient |= strip;
                        if current
                            .chars()
                            .next_back()
                            .is_none_or(|c| c.is_ascii_whitespace() || matches!(c, '>' | '+' | '~'))
                        {
                            current.push('*');
                        }
                        continue;
                    }
                }
                _ => {}
            }
        }
        current.push(ch);
    }
    parts.push((current.trim().to_owned(), transient));
    parts
}

fn function_end(source: &str) -> Option<usize> {
    if !source.starts_with('(') {
        return None;
    }
    let mut level = 0;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in source.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if let Some(open) = quote {
            if ch == open {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '(' => level += 1,
                ')' => {
                    level -= 1;
                    if level == 0 {
                        return Some(index);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn rule_selector(rule: Node<'_>) -> Option<Node<'_>> {
    rule.named_child(0)
        .filter(|node| node.kind() == "selectors")
}

fn css_rule(output: &mut Targets, source: &str, rule: Node<'_>) {
    let mut chain = vec![];
    let mut ancestor = Some(rule);
    while let Some(node) = ancestor {
        if node.kind() == "rule_set"
            && let Some(selector) = rule_selector(node)
        {
            chain.push(selector);
        }
        ancestor = node.parent();
    }
    let mut parent = String::new();
    while let Some(node) = chain.pop() {
        let selectors = css_selectors(node_text(node, source));
        let resolved = selectors
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(|selector| {
                if parent.is_empty() {
                    selector
                } else if let Some(rest) = selector.strip_prefix('&') {
                    format!(":is({parent}){rest}")
                } else {
                    format!(":is({parent}) {selector}")
                }
            })
            .collect::<Vec<_>>();
        if chain.is_empty() {
            for selector in resolved {
                output.add_selector(selector);
            }
        } else {
            parent = resolved.join(",");
        }
    }
}

fn owns_css_range(rule: Node<'_>, range: &Range<usize>) -> bool {
    let mut current = rule.descendant_for_byte_range(range.start, range.end);
    while let Some(node) = current {
        if node == rule {
            return true;
        }
        if node.kind() == "rule_set" {
            return false;
        }
        current = node.parent();
    }
    // When a selection only partly intersects this rule, include it.
    !range.is_empty()
}

pub(super) fn js_call_method<'a>(literal: Node<'_>, source: &'a str) -> Option<&'a str> {
    literal
        .parent()
        .filter(|node| node.kind() == "arguments" && node.named_child(0) == Some(literal))
        .and_then(|node| node.parent())
        .filter(|node| node.kind() == "call_expression")
        .and_then(|node| node.child_by_field_name("function"))
        .map(|node| node.child_by_field_name("property").unwrap_or(node))
        .map(|node| node_text(node, source))
}

fn js_literal(output: &mut Targets, source: &str, literal: Node<'_>) {
    if literal.kind() == "template_string" {
        let mut cursor = literal.walk();
        if literal
            .named_children(&mut cursor)
            .any(|node| node.kind() == "template_substitution")
        {
            return;
        }
    }
    let value = node_text(literal, source);
    let Some(value) = value.get(1..value.len().saturating_sub(1)) else {
        return;
    };
    // Best effort: common escaped quotes/backslashes in selectors, not JS evaluation.
    let mut decoded = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            decoded.push(chars.next().unwrap_or(c));
        } else {
            decoded.push(c);
        }
    }
    if let Ok(id) = decoded.parse() {
        output.ids.insert(id);
        return;
    }
    match js_call_method(literal, source) {
        Some("getElementById") => output.add_selector(format!("#{}", escape_identifier(&decoded))),
        Some("querySelector" | "querySelectorAll") => {
            for selector in css_selectors(&decoded) {
                output.add_selector(selector);
            }
        }
        _ if decoded.starts_with('#') => output.add_selector(decoded),
        _ => {}
    }
}

pub(super) fn targets(tab: Tab, source: &str, range: Range<usize>) -> Targets {
    let mut output = Targets::default();
    let Some(tree) = tab.parse(source) else {
        return output;
    };
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if !intersects(node, &range) {
            continue;
        }
        match (tab, node.kind()) {
            (Tab::Html, "element") if owns_html_range(node, &range) => {
                html_element(&mut output, source, node)
            }
            (Tab::Css, "rule_set") if owns_css_range(node, &range) => {
                css_rule(&mut output, source, node)
            }
            (Tab::Js, "string" | "template_string") => js_literal(&mut output, source, node),
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    output
}

fn position_comment_ranges(source: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while let Some(rel) = source[cursor..].find("/* desegnos-position:") {
        let start = cursor + rel;
        let end = source[start..]
            .find("/* end desegnos-position */")
            .map(|e| start + e + "/* end desegnos-position */".len())
            .unwrap_or(source.len());
        ranges.push(start..end);
        cursor = end;
    }
    ranges
}

fn html_element_hooks(html: &str, id: Uuid) -> (Option<String>, Vec<String>) {
    let Some(tree) = Tab::Html.parse(html) else {
        return (None, Vec::new());
    };
    let mut stack = vec![tree.root_node()];
    let mut found_tag = None;
    while let Some(node) = stack.pop() {
        if node.kind() == "element"
            && let Some(tag) = start_tag(node)
            && element_id(tag, html) == Some(id)
        {
            found_tag = Some((node, tag));
            break;
        }
        if matches!(node.kind(), "start_tag" | "self_closing_tag")
            && element_id(node, html) == Some(id)
        {
            found_tag = Some((node, node));
            break;
        }
        let mut cursor = node.walk();
        let start = stack.len();
        stack.extend(node.named_children(&mut cursor));
        stack[start..].reverse();
    }
    let Some((elem_node, tag)) = found_tag else {
        return (None, Vec::new());
    };
    let collect = |t: Node<'_>| {
        let html_id = attribute(t, html, "id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let classes: Vec<String> = attribute(t, html, "class")
            .map(|raw| {
                raw.split_whitespace()
                    .filter(|c| !c.is_empty() && !c.starts_with("desegnos-"))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        (html_id, classes)
    };
    let (mut html_id, mut classes) = collect(tag);
    // If the hook is a single-child wrapper (e.g. `<div data-d="..."><button class="cta">`),
    // include the child's id/classes as well.
    if html_id.is_none() && classes.is_empty() && elem_node.kind() == "element" {
        let mut cursor = elem_node.walk();
        let child_elements: Vec<_> = elem_node
            .named_children(&mut cursor)
            .filter(|n| n.kind() == "element")
            .collect();
        if let [only] = child_elements.as_slice()
            && let Some(child_tag) = start_tag(*only)
        {
            let (cid, cclasses) = collect(child_tag);
            html_id = cid;
            classes = cclasses;
        }
    }
    (html_id, classes)
}

fn css_rule_offset(source: &str, html: Option<&str>, id: Uuid) -> Option<usize> {
    let tree = Tab::Css.parse(source)?;
    let pos_ranges = position_comment_ranges(source);
    let in_position_block = |byte: usize| pos_ranges.iter().any(|r| r.contains(&byte));

    let (html_id, classes) = html.map(|h| html_element_hooks(h, id)).unwrap_or_default();

    let mut direct_visual: Option<usize> = None;
    let mut id_rule: Option<usize> = None;
    let mut class_rule: Option<usize> = None;
    let mut class_pseudo_rule: Option<usize> = None;
    let mut properties_fallback: Option<usize> = None;
    let mut position_fallback: Option<usize> = None;

    let is_properties_block = |byte: usize| {
        source[..byte]
            .trim_end()
            .ends_with("/* desegnos-properties */")
    };

    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "rule_set" {
            let start = node.start_byte();
            let mut cursor = node.walk();
            let selectors_node = node
                .named_children(&mut cursor)
                .find(|c| c.kind() == "selectors");
            if let Some(sel_node) = selectors_node {
                let sel_text = node_text(sel_node, source);
                let has_direct_id = {
                    let mut s_stack = vec![sel_node];
                    let mut hit = false;
                    while let Some(sn) = s_stack.pop() {
                        if sn.kind() == "attribute_selector"
                            && direct_id(node_text(sn, source)) == Some(id)
                        {
                            hit = true;
                            break;
                        }
                        let mut sc = sn.walk();
                        s_stack.extend(sn.named_children(&mut sc));
                    }
                    hit
                };
                if has_direct_id {
                    if in_position_block(start) {
                        position_fallback.get_or_insert(start);
                    } else if is_properties_block(start) {
                        properties_fallback.get_or_insert(start);
                    } else {
                        direct_visual.get_or_insert(start);
                    }
                } else if !in_position_block(start) {
                    let is_pseudo = sel_text.contains(':');
                    if let Some(ref hid) = html_id {
                        let needle = format!("#{hid}");
                        if sel_text.contains(&needle) {
                            id_rule.get_or_insert(start);
                        }
                    }
                    for cls in &classes {
                        let needle = format!(".{cls}");
                        if let Some(idx) = sel_text.find(&needle) {
                            let after = sel_text[idx + needle.len()..].chars().next();
                            let exact = after.is_none_or(|c| {
                                !c.is_ascii_alphanumeric() && c != '-' && c != '_'
                            });
                            if exact {
                                if is_pseudo {
                                    class_pseudo_rule.get_or_insert(start);
                                } else {
                                    class_rule.get_or_insert(start);
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        let mut cursor = node.walk();
        let start = stack.len();
        stack.extend(node.named_children(&mut cursor));
        stack[start..].reverse();
    }

    direct_visual
        .or(id_rule)
        .or(class_rule)
        .or(class_pseudo_rule)
        .or(properties_fallback)
        .or(position_fallback)
}

fn selector_has_token(selector: &str, prefix: char, name: &str) -> bool {
    let needle = format!("{prefix}{name}");
    let mut start = 0;
    while let Some(rel) = selector[start..].find(&needle) {
        let idx = start + rel;
        let after = selector[idx + needle.len()..].chars().next();
        if after.is_none_or(|c| {
            !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '\\'
        }) {
            return true;
        }
        start = idx + needle.len();
    }
    false
}

fn decode_js_string_literal(source: &str, literal: Node<'_>) -> Option<String> {
    if literal.kind() == "template_string" {
        let mut cursor = literal.walk();
        if literal
            .named_children(&mut cursor)
            .any(|node| node.kind() == "template_substitution")
        {
            return None;
        }
    }
    let value = node_text(literal, source);
    let inner = value.get(1..value.len().saturating_sub(1))?;
    let mut decoded = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            decoded.push(chars.next().unwrap_or(c));
        } else {
            decoded.push(c);
        }
    }
    Some(decoded)
}

fn js_element_offset(source: &str, html: Option<&str>, id: Uuid) -> Option<usize> {
    let tree = Tab::Js.parse(source)?;
    let (html_id, classes) = html.map(|h| html_element_hooks(h, id)).unwrap_or_default();
    let escaped_id = html_id.as_deref().map(escape_identifier);
    let escaped_classes: Vec<String> = classes.iter().map(|c| escape_identifier(c)).collect();

    let mut id_match: Option<usize> = None;
    let mut class_match: Option<usize> = None;

    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if matches!(node.kind(), "string" | "template_string") {
            let mut targets = Targets::default();
            js_literal(&mut targets, source, node);
            if targets.ids.contains(&id) {
                return Some(node.start_byte());
            }
            if (html_id.is_some() || !classes.is_empty())
                && let Some(decoded) = decode_js_string_literal(source, node)
            {
                let method = js_call_method(node, source);
                if matches!(method, Some("closest" | "matches")) {
                    for selector in css_selectors(&decoded) {
                        targets.add_selector(selector);
                    }
                }
                if id_match.is_none()
                    && let Some(hid) = html_id.as_deref()
                {
                    let hit = targets.selectors.iter().any(|sel| {
                        selector_has_token(sel, '#', hid)
                            || escaped_id
                                .as_deref()
                                .is_some_and(|esc| selector_has_token(sel, '#', esc))
                    });
                    if hit {
                        id_match = Some(node.start_byte());
                    }
                }
                if class_match.is_none() && !classes.is_empty() {
                    let hit = targets.selectors.iter().any(|sel| {
                        classes.iter().zip(&escaped_classes).any(|(cls, esc)| {
                            selector_has_token(sel, '.', cls)
                                || selector_has_token(sel, '.', esc)
                        })
                    }) || (method == Some("getElementsByClassName")
                        && decoded
                            .split_whitespace()
                            .any(|token| classes.iter().any(|cls| cls == token)));
                    if hit {
                        class_match = Some(node.start_byte());
                    }
                }
            }
        }
        let mut cursor = node.walk();
        let start = stack.len();
        stack.extend(node.named_children(&mut cursor));
        stack[start..].reverse();
    }

    id_match.or(class_match)
}

pub(super) fn element_offset(tab: Tab, source: &str, html: Option<&str>, id: Uuid) -> Option<usize> {
    if tab == Tab::Css {
        return css_rule_offset(source, html, id);
    }
    if tab == Tab::Js {
        return js_element_offset(source, html, id);
    }
    let tree = tab.parse(source)?;
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if tab == Tab::Html
            && matches!(node.kind(), "start_tag" | "self_closing_tag")
            && let Some(offset) = html_hook_offset(node, source, id)
        {
            return Some(offset);
        }
        let mut cursor = node.walk();
        let start = stack.len();
        stack.extend(node.named_children(&mut cursor));
        stack[start..].reverse();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_selected_hook_in_code_not_in_comments_or_similar_ids() {
        let id = Uuid::from_u128(42);
        let html = format!("<!-- <div data-d='{id}'> -->\nCafé <img data-desegnos-id='{id}'>");
        assert_eq!(element_offset(Tab::Html, &html, None, id), html.rfind("<img"));
        let formatted = format!("<img\n alt='Café'\n data-desegnos-id='{id}'\n/>");
        assert_eq!(
            element_offset(Tab::Html, &formatted, None, id),
            formatted.find("data-desegnos-id")
        );
        let css = format!(
            "/* [data-d='{id}'] */\n@media (min-width:1px) {{ [data-d = '{id}']:hover{{color:red}} }}"
        );
        assert_eq!(element_offset(Tab::Css, &css, None, id), css.rfind("[data-d"));
        let js = format!("/* '{id}' */\ndocument.querySelector(\"[data-d='{id}']\")");
        assert_eq!(element_offset(Tab::Js, &js, None, id), js.find("\"[data-d"));
        assert_eq!(element_offset(Tab::Html, &html, None, Uuid::nil()), None);
    }

    #[test]
    fn css_jump_prefers_visual_class_rule_over_position_block() {
        let id = Uuid::from_u128(99);
        let html = format!("<button data-d=\"{id}\" class=\"btn-download\">Download</button>");
        let css = format!(
            "/* desegnos-position:{id} */\n[data-d=\"{id}\"] {{ translate: 10px 20px !important; }}\n/* end desegnos-position */\n\n.btn-download {{ background: #9ed4a8; box-shadow: 0 8px 24px rgba(0,0,0,0.3); }}\n"
        );
        assert_eq!(
            element_offset(Tab::Css, &css, Some(&html), id),
            css.find(".btn-download")
        );
    }

    #[test]
    fn js_jump_resolves_html_id_and_class_hooks() {
        let id = Uuid::from_u128(101);
        let html = format!("<button data-d=\"{id}\" id=\"cta\" class=\"btn-primary\">Go</button>");
        let js_id = "const other = document.getElementById('cta-2');\nconst el = document.getElementById('cta');";
        assert_eq!(
            element_offset(Tab::Js, js_id, Some(&html), id),
            js_id.find("'cta'")
        );

        let js_class = "const ignore = document.querySelector('.btn-primary-alt');\nconst btn = document.querySelector('.btn-primary');";
        assert_eq!(
            element_offset(Tab::Js, js_class, Some(&html), id),
            js_class.find("'.btn-primary'")
        );

        let js_prefers_id = "document.querySelector('.btn-primary');\ndocument.querySelector('#cta');";
        assert_eq!(
            element_offset(Tab::Js, js_prefers_id, Some(&html), id),
            js_prefers_id.find("'#cta'")
        );

        let js_by_class = "document.getElementsByClassName('btn-primary');";
        assert_eq!(
            element_offset(Tab::Js, js_by_class, Some(&html), id),
            js_by_class.find("'btn-primary'")
        );
    }

    #[test]
    fn picks_html_ownership_and_selection_not_unselected_ancestors() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let source = format!(
            "<body><main data-d='{a}'><p data-desegnos-id='{b}'>Café</p><x-badge>Badge</x-badge></main><x-tile id='hero'>Hero</x-tile></body>"
        );
        let cafe = source.find("Café").unwrap();
        assert_eq!(targets(Tab::Html, &source, cafe..cafe).ids, [b].into());
        let badge = source.find("Badge").unwrap();
        assert_eq!(targets(Tab::Html, &source, badge..badge).ids, [a].into());
        assert_eq!(
            targets(Tab::Html, &source, cafe..badge + 2).ids,
            [a, b].into()
        );
        let hero = source.find("Hero").unwrap();
        assert_eq!(
            targets(Tab::Html, &source, hero..hero).selectors,
            [format!("#{}", escape_identifier("hero"))].into()
        );
    }

    #[test]
    fn html_custom_tags_without_ids_match_the_exact_sibling() {
        let source = "<main id='hero'><x-card>First</x-card><x-card>Second</x-card></main>";
        let caret = source.find("Second").unwrap();
        assert_eq!(
            targets(Tab::Html, source, caret..caret).selectors,
            [format!(
                "#{} > {}:nth-of-type(2)",
                escape_identifier("hero"),
                escape_identifier("x-card")
            )]
            .into()
        );
    }

    #[test]
    fn css_ranges_preserve_selector_lists_and_strip_transient_states() {
        let id = Uuid::from_u128(1);
        let source = format!(
            "@media (min-width: 480px) {{ [data-d='{id}']:focus-visible, .card:hover::before, h1:is(.a, .b), [title=\"x,:hover\"] {{ color: red; }} #hero > button:active {{ color: blue; }} }}"
        );
        let red = source.find("red").unwrap();
        let blue = source.find("blue").unwrap();
        let first = targets(Tab::Css, &source, red..red);
        assert_eq!(first.ids, [id].into());
        assert_eq!(
            first.selectors,
            [
                ".card".into(),
                "h1:is(.a, .b)".into(),
                r#"[title="x,:hover"]"#.to_owned()
            ]
            .into()
        );
        let both = targets(Tab::Css, &source, red..blue + 2);
        assert!(both.selectors.contains("#hero > button"));
        assert_eq!(both.selectors.len(), 4);
        let nested = ".card { &:hover > .label { color: red; } }";
        let red = nested.find("red").unwrap();
        assert_eq!(
            targets(Tab::Css, nested, red..red).selectors,
            [":is(.card) > .label".into()].into()
        );
    }

    #[test]
    fn css_keeps_selector_functions_and_ignores_transient_filters_inside_them() {
        assert_eq!(
            css_selectors(
                r#".row:is(.ready:hover, .active), .card:not(:focus, .disabled)::before, .tag/* comment */[title="x,:hover"]"#
            ),
            [
                ".row:is(.ready, .active)",
                ".card:not(.disabled)",
                r#".tag[title="x,:hover"]"#
            ]
        );
    }

    #[test]
    fn js_highlights_static_selector_strings_and_ignores_interpolation() {
        let source = "document.querySelectorAll('.card:hover'); getElementById('43:a'); const nothing = 'word';";
        for (word, expected) in [
            (".card", ".card".into()),
            ("43:a", format!("#{}", escape_identifier("43:a"))),
        ] {
            let start = source.find(word).unwrap();
            assert_eq!(
                targets(Tab::Js, source, start..start).selectors,
                [expected].into()
            );
        }
        let word = source.find("word").unwrap();
        assert!(targets(Tab::Js, source, word..word).is_empty());
    }
}
