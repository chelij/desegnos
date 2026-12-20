use std::borrow::Cow;
use swc_common::{FileName, SourceMap, comments::SingleThreadedComments, sync::Lrc};

pub(super) fn display_source<'a>(tab: &str, source: &'a str) -> Cow<'a, str> {
    if source.trim().is_empty() || source.len() > 256 * 1024 {
        return Cow::Borrowed(source);
    }
    let formatted = match tab {
        "html" => {
            let (protected, saved) = protect_pre_wrap_leaf_text(source);
            let mut options = markup_fmt::config::FormatOptions::default();
            options.language.whitespace_sensitivity = markup_fmt::config::WhitespaceSensitivity::Css;
            markup_fmt::format_text(&protected, markup_fmt::Language::Html, &options, |code, _| {
                Ok(Cow::Borrowed(code))
            })
            .ok()
            .map(|formatted| restore_pre_wrap_leaf_text(&formatted, &saved))
        }
        "css" => malva::format_text(source, malva::Syntax::Css, &Default::default()).ok(),
        "js" => format_js(source),
        _ => None,
    };
    formatted.map_or(Cow::Borrowed(source), Cow::Owned)
}

/// Extract the exact inner text of leaf elements with `data-d` / `data-desegnos-id`
/// into opaque placeholders before running `markup_fmt`, because Desegnos elements
/// default to `white-space: pre-wrap` and `markup_fmt` would otherwise re-indent
/// multiline text or inject leading/trailing newlines and spaces.
fn protect_pre_wrap_leaf_text(html: &str) -> (String, Vec<String>) {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut saved = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' && !html[i..].starts_with("</") && !html[i..].starts_with("<!") {
            let mut j = i + 1;
            let mut quote = None;
            while j < bytes.len() {
                match quote {
                    Some(q) if bytes[j] == q => quote = None,
                    None if bytes[j] == b'"' || bytes[j] == b'\'' => quote = Some(bytes[j]),
                    None if bytes[j] == b'>' => break,
                    _ => {}
                }
                j += 1;
            }
            if j < bytes.len() {
                let open_tag = &html[i..=j];
                let has_hook =
                    open_tag.contains("data-d=") || open_tag.contains("data-desegnos-id=");
                let is_self_closing = open_tag.ends_with("/>");
                let tag_name = open_tag[1..open_tag.len() - 1]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if has_hook
                    && !is_self_closing
                    && !matches!(tag_name.as_str(), "pre" | "textarea" | "script" | "style")
                {
                    let close_pat = format!("</{tag_name}>");
                    let after_open = j + 1;
                    if let Some(next_lt) = html[after_open..].find('<') {
                        let text_end = after_open + next_lt;
                        if html[text_end..]
                            .get(..close_pat.len())
                            .is_some_and(|s| s.eq_ignore_ascii_case(&close_pat))
                        {
                            let body = &html[after_open..text_end];
                            if !body.is_empty() {
                                let idx = saved.len();
                                saved.push(body.to_owned());
                                out.push_str(open_tag);
                                out.push_str(&format!("__DESEGNOS_RAW_TEXT_{idx}__"));
                                out.push_str(&html[text_end..text_end + close_pat.len()]);
                                i = text_end + close_pat.len();
                                continue;
                            }
                        }
                    }
                }
                out.push_str(open_tag);
                i = j + 1;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, saved)
}

fn restore_pre_wrap_leaf_text(formatted: &str, saved: &[String]) -> String {
    if saved.is_empty() {
        return formatted.to_owned();
    }
    let mut out = formatted.to_owned();
    for (idx, original) in saved.iter().enumerate() {
        let token = format!("__DESEGNOS_RAW_TEXT_{idx}__");
        if let Some(pos) = out.find(&token) {
            // Strip any whitespace/newline that `markup_fmt` inserted directly
            // between `>` and the placeholder, and between the placeholder and `</`.
            let mut start = pos;
            while start > 0 && matches!(out.as_bytes()[start - 1], b' ' | b'\t' | b'\n' | b'\r') {
                start -= 1;
            }
            if start == 0 || out.as_bytes()[start - 1] != b'>' {
                start = pos;
            }
            let mut end = pos + token.len();
            while end < out.len() && matches!(out.as_bytes()[end], b' ' | b'\t' | b'\n' | b'\r') {
                end += 1;
            }
            if !out[end..].starts_with("</") {
                end = pos + token.len();
            }
            out.replace_range(start..end, original);
        }
    }
    out
}

fn format_js(source: &str) -> Option<String> {
    let map = Lrc::<SourceMap>::default();
    let file = map.new_source_file(FileName::Custom("page.js".into()).into(), source.to_owned());
    let comments = SingleThreadedComments::default();
    let mut errors = Vec::new();
    let program = swc_ecma_parser::parse_file_as_program(
        &file,
        swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(),
        Some(&comments),
        &mut errors,
    ).ok()?;
    errors.is_empty().then(|| swc_ecma_codegen::to_code_default(map, Some(&comments), &program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_layout_keeps_sensitive_text_and_values() {
        let html = display_source("html", r#"<!doctype html><html><body><div><span>Hello</span><span>world</span><pre>  a
  b</pre></div></body></html>"#);
        assert!(html.contains("<span>Hello</span><span>world</span>"), "{html}");
        assert!(html.contains("<pre>  a\n  b</pre>"), "{html}");
        assert!(html.lines().count() > 2, "{html}");

        let css = display_source("css", r#"/* keep */@media(min-width:500px){.hero::before{content:"{;}";background:linear-gradient(#000,#fff);mask-image:url("data:image/svg+xml,%3Csvg%3E")}}"#);
        assert!(css.contains("/* keep */") && css.contains("content: \"{;}\";"), "{css}");
        assert!(css.contains("data:image/svg+xml,%3Csvg%3E") && css.lines().count() > 4, "{css}");

        let js = display_source("js", "/* keep */function sample(){return\n{value:1}}const re=/[{};]/g;const s=` a  b `;");
        assert!(js.contains("/* keep */") && js.contains("return;"), "{js}");
        assert!(js.contains("/[{};]/g") && js.contains("` a  b `") && js.lines().count() > 4, "{js}");
    }

    #[test]
    fn html_format_does_not_inject_whitespace_into_pre_wrap_elements() {
        let input = r#"<!doctype html><html><body><div class="desegnos-viewport"><main class="desegnos-page"><div class="tagline" data-d="da0885cc-735f-4379-8d99-3690b1a7a738" data-desegnos-id="da0885cc-735f-4379-8d99-3690b1a7a738">NEXT GENERATION DESIGN SOFTWARE</div><div class="text-1" data-desegnos-layer data-d="15026ca5-1cfa-42c7-b21a-2096fc9c04ab" data-desegnos-id="15026ca5-1cfa-42c7-b21a-2096fc9c04ab">Infinite Canvas &amp; Boundaries
Spatial AI Requests</div></main></div></body></html>"#;
        let formatted = display_source("html", input);
        assert!(
            formatted.contains(">NEXT GENERATION DESIGN SOFTWARE</div>"),
            "HTML formatter must not inject newlines/indentation around pre-wrap element text:\n{formatted}"
        );
        assert!(
            formatted.contains(">Infinite Canvas &amp; Boundaries\nSpatial AI Requests</div>"),
            "HTML formatter must preserve multiline pre-wrap text byte-for-byte:\n{formatted}"
        );
    }

    #[test]
    fn malformed_input_is_shown_without_changes() {
        for (tab, source) in [("html", "<div title=\"unfinished"), ("css", ".hero{color:"), ("js", "const a = {")] {
            assert_eq!(display_source(tab, source), source);
        }
    }
}
