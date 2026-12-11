use std::borrow::Cow;
use swc_common::{FileName, SourceMap, comments::SingleThreadedComments, sync::Lrc};

pub(super) fn display_source<'a>(tab: &str, source: &'a str) -> Cow<'a, str> {
    if source.trim().is_empty() || source.len() > 256 * 1024 {
        return Cow::Borrowed(source);
    }
    let formatted = match tab {
        "html" => {
            let mut options = markup_fmt::config::FormatOptions::default();
            options.language.whitespace_sensitivity = markup_fmt::config::WhitespaceSensitivity::Css;
            markup_fmt::format_text(source, markup_fmt::Language::Html, &options, |code, _| {
                Ok(Cow::Borrowed(code))
            }).ok()
        }
        "css" => malva::format_text(source, malva::Syntax::Css, &Default::default()).ok(),
        "js" => format_js(source),
        _ => None,
    };
    formatted.map_or(Cow::Borrowed(source), Cow::Owned)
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
    fn malformed_input_is_shown_without_changes() {
        for (tab, source) in [("html", "<div title=\"unfinished"), ("css", ".hero{color:"), ("js", "const a = {")] {
            assert_eq!(display_source(tab, source), source);
        }
    }
}
