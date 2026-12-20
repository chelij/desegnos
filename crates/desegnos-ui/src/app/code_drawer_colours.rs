use super::code_targets::{Tab, js_call_method, node_text};
use gpui::{App, AppContext as _, Task, Window};
use gpui_component::input::{DocumentColorProvider, Rope, RopeExt as _};
use lsp_types::{Color, ColorInformation};
use std::ops::Range;
use tree_sitter::Node;

pub(super) struct CodeColours(pub Tab);

impl DocumentColorProvider for CodeColours {
    fn document_colors(
        &self,
        text: &Rope,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<ColorInformation>>> {
        let (tab, text) = (self.0, text.clone());
        let quiet = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(25));
        cx.background_spawn(async move {
            quiet.await;
            if text.len() > 2 * 1024 * 1024 {
                return Ok(vec![]);
            }
            let mut colors = vec![];
            collect(tab, &text.to_string(), 0, &mut colors);
            Ok(colors
                .into_iter()
                .map(|(span, color)| ColorInformation {
                    range: lsp_types::Range::new(
                        text.offset_to_position(span.start),
                        text.offset_to_position(span.end),
                    ),
                    color,
                })
                .collect())
        })
    }
}

fn hex(value: &str) -> Option<Color> {
    let digits = value.strip_prefix('#')?;
    if !matches!(digits.len(), 3 | 4 | 6 | 8) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut channels = [255; 4];
    let short = digits.len() <= 4;
    for (index, token) in digits
        .as_bytes()
        .chunks(if short { 1 } else { 2 })
        .enumerate()
    {
        let parsed = u8::from_str_radix(std::str::from_utf8(token).ok()?, 16).ok()?;
        channels[index] = if short { parsed * 17 } else { parsed };
    }
    let [red, green, blue, alpha] = channels.map(|channel| f32::from(channel) / 255.);
    Some(Color {
        red,
        green,
        blue,
        alpha,
    })
}

fn css_hex(node: Node<'_>, source: &str) -> bool {
    for parent in std::iter::successors(node.parent(), Node::parent) {
        match parent.kind() {
            "declaration" => return true,
            "call_expression"
                if parent
                    .named_child(0)
                    .is_some_and(|name| node_text(name, source).eq_ignore_ascii_case("url")) =>
            {
                return false;
            }
            _ => {}
        }
    }
    false
}

fn collect(tab: Tab, source: &str, base: usize, out: &mut Vec<(Range<usize>, Color)>) {
    let Some(tree) = tab.parse(source) else {
        return;
    };
    let mut stack = vec![tree.root_node()];
    // Bound decorations in giant generated stylesheets.
    while let Some(node) = stack.pop() {
        if out.len() == 4096 {
            break;
        }
        let mut literal = None;
        match (tab, node.kind()) {
            (Tab::Css, "color_value") if css_hex(node, source) => {
                literal = Some(node.byte_range());
            }
            (Tab::Js, "string" | "template_string")
                if !matches!(
                    js_call_method(node, source),
                    Some(
                        "querySelector"
                            | "querySelectorAll"
                            | "getElementById"
                            | "closest"
                            | "matches"
                    )
                ) =>
            {
                let span = node.byte_range();
                literal = Some(span.start + 1..span.end.saturating_sub(1));
            }
            (Tab::Html, "raw_text") => {
                if let Some(embedded) = match node.parent().map(|p| p.kind()) {
                    Some("style_element") => Some(Tab::Css),
                    Some("script_element") => Some(Tab::Js),
                    _ => None,
                } {
                    collect(
                        embedded,
                        node_text(node, source),
                        base + node.start_byte(),
                        out,
                    );
                }
            }
            (Tab::Html, "attribute") => {
                if let Some(name) = node.named_child(0)
                    && let Some(value) = node.named_child(1)
                {
                    let value = if value.kind() == "quoted_attribute_value" {
                        value.named_child(0)
                    } else {
                        Some(value)
                    };
                    if let Some(value) = value {
                        match node_text(name, source).to_ascii_lowercase().as_str() {
                            "style" => {
                                let wrapped = format!("x{{{}}}", node_text(value, source));
                                let mut inline = vec![];
                                collect(Tab::Css, &wrapped, 0, &mut inline);
                                out.extend(
                                    inline
                                        .into_iter()
                                        .filter_map(|(span, color)| {
                                            let start = base
                                                + value.start_byte()
                                                + span.start.checked_sub(2)?;
                                            let end = base
                                                + value.start_byte()
                                                + span.end.checked_sub(2)?;
                                            Some((start..end, color))
                                        })
                                        .take(4096 - out.len()),
                                );
                            }
                            "fill" | "stroke" | "color" | "bgcolor" | "stop-color"
                            | "flood-color" | "lighting-color" => {
                                literal = Some(value.byte_range())
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(span) = literal
            && let Some(color) = source.get(span.clone()).and_then(hex)
        {
            out.push((base + span.start..base + span.end, color));
        }
        let mut cursor = node.walk();
        let start = stack.len();
        stack.extend(node.named_children(&mut cursor));
        stack[start..].reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_hex_literals_but_not_ids_urls_comments_or_invalid_lengths() {
        for (tab, source, expected) in [
            (
                Tab::Css,
                "/* #ff0025 */ #abcdef{color:#234;--custom:#56432199;background:url(#cccccc);border-color:#12345}",
                vec!["#234", "#56432199"],
            ),
            (
                Tab::Html,
                "<style>div{fill:#623b}</style><a href='#234'>→</a><svg style='stroke:#abcdef'><rect fill='#12345678' /></svg>",
                vec!["#623b", "#abcdef", "#12345678"],
            ),
            (
                Tab::Js,
                "const color = '#f0d'; document.querySelector('#abcdef'); let invalid = '#1234567';",
                vec!["#f0d"],
            ),
        ] {
            let mut found = vec![];
            collect(tab, source, 0, &mut found);
            assert_eq!(
                found
                    .iter()
                    .map(|(span, _)| &source[span.clone()])
                    .collect::<Vec<_>>(),
                expected
            );
        }
        assert_eq!(
            hex("#623b"),
            Some(Color {
                red: 102. / 255.,
                green: 34. / 255.,
                blue: 51. / 255.,
                alpha: 187. / 255.
            })
        );
    }
}
