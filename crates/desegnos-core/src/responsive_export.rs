//! CSS-only layout selection for public website exports, not editor documents.

use crate::{Error, Page, Result};
use std::{collections::BTreeMap, fmt::Write as _};

pub(super) const NAVIGATION_PATH: &str = "scripts/desegnos-responsive-navigation.js";
pub(super) const NAVIGATION_SCRIPT: &[u8] = include_bytes!("responsive_navigation.js");

pub(super) fn navigation_tag() -> String {
    format!("<script src=\"{NAVIGATION_PATH}\"></script>")
}

/// Generated markup already has correct outgoing links. Insert before its
/// first script without parsing or reserializing the generated artwork.
pub(super) fn add_navigation_to_generated_head(mut html: String) -> String {
    if let Some(head_end) = html.find("</head>") {
        let at = html[..head_end].find("<script").unwrap_or(head_end);
        html.insert_str(at, &navigation_tag());
    }
    html
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Breakpoint {
    pub width: u32,
    pub index: usize,
}

/// Each public layout needs its own width. Equal widths are valid in the
/// editor but cannot pick between two variants in a browser.
pub(super) fn check_unique_widths(page: &Page) -> Result<()> {
    let mut by_width = BTreeMap::new();
    for layout in &page.sizes {
        if let Some(previous) = by_width.insert(layout.width, layout.label.as_str()) {
            return Err(Error(format!(
                "On \"{}\", \"{}\" and \"{}\" are both {} px wide. Give the layouts different widths in Properties or remove one before exporting.",
                page.name, previous, layout.label, layout.width,
            )));
        }
    }
    Ok(())
}

/// Use the smallest layout below the first width, and otherwise use the
/// widest layout that fits. Callers have checked that the widths are unique.
pub(super) fn breakpoints(widths: impl IntoIterator<Item = u32>) -> Vec<Breakpoint> {
    let mut points: Vec<_> = widths
        .into_iter()
        .enumerate()
        .map(|(index, width)| Breakpoint { width, index })
        .collect();
    points.sort_unstable_by_key(|point| point.width);
    points
}

pub(super) fn layout_dom_id(index: usize) -> String {
    format!("desegnos-layout-{index}")
}

/// Switch one wrapper at a time. Ascending min-width rules keep fractional
/// viewport widths contiguous without requiring Media Queries Level 4.
pub(super) fn visibility_css(points: &[Breakpoint]) -> String {
    let Some(first) = points.first() else {
        return String::new();
    };
    let mut previous = layout_dom_id(first.index);
    let mut css = format!(".desegnos-layout{{display:none}}\n#{previous}{{display:block}}\n");
    for point in &points[1..] {
        let next = layout_dom_id(point.index);
        writeln!(
            css,
            "@media (min-width:{}px){{#{previous}{{display:none}}#{next}{{display:block}}}}",
            point.width,
        )
        .expect("writing to string");
        previous = next;
    }
    css
}

pub(super) struct LayoutFiles {
    pub html: String,
    pub css: String,
    pub js: String,
}

/// Siblings keep relative URLs rooted at the public page's directory. The
/// middle dot-delimited suffix occupies a namespace public page stems cannot
/// use (`file_stem` keeps only alphanumerics and hyphens).
pub(super) fn layout_files(public_html: &str, layout_id: u128) -> LayoutFiles {
    let stem = public_html.strip_suffix(".html").unwrap_or(public_html);
    let stem = format!("{stem}.desegnos-layout-{layout_id:032x}");
    LayoutFiles {
        html: format!("{stem}.html"),
        css: format!("{stem}.css"),
        js: format!("{stem}.js"),
    }
}

pub(super) struct Frame<'a> {
    pub label: &'a str,
    pub file: &'a str,
    pub scheme_css: String,
}

pub(super) struct Shell {
    pub html: String,
    pub css: String,
}

/// Authored pages need document isolation for global styles and scripts.
/// The host has no script or responsive navigation logic.
pub(super) fn framed_shell(
    title: &str,
    scheme: &str,
    stylesheet: &str,
    points: &[Breakpoint],
    frames: &[Frame<'_>],
) -> Shell {
    let mut html = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"{}\"><title>{}</title><link rel=\"stylesheet\" href=\"{}\"></head><body>\n",
        escape_html(scheme),
        escape_html(title),
        escape_html(stylesheet),
    );
    for point in points {
        let frame = &frames[point.index];
        writeln!(
            html,
            "<iframe class=\"desegnos-layout\" id=\"{}\" title=\"{}\" src=\"{}\" loading=\"lazy\"></iframe>",
            layout_dom_id(point.index),
            escape_html(frame.label),
            escape_html(frame.file),
        )
        .expect("writing to string");
    }
    html.push_str("</body></html>\n");
    let mut css = "html,body{width:100%;height:100%;margin:0;overflow:hidden}\n.desegnos-layout{width:100%;height:100%;border:0}\n".to_owned();
    css.push_str(&visibility_css(points));
    for point in points {
        let extra = &frames[point.index].scheme_css;
        if !extra.is_empty() {
            css.push_str(extra);
        }
    }
    Shell { html, css }
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evaluate the emitted ascending min-width rules, including the default
    // visibility. End-to-end rendering should also test this in a browser.
    fn visible_at(css: &str, width: f64, count: usize) -> Vec<usize> {
        let mut visible = vec![false; count];
        for line in css.lines() {
            let rules = if let Some(rest) = line.strip_prefix("@media (min-width:") {
                let (threshold, rules) = rest.split_once("px){").unwrap();
                if width < threshold.parse::<f64>().unwrap() {
                    continue;
                }
                rules
            } else {
                line
            };
            for rule in rules.split('}') {
                if let Some(rule) = rule.strip_prefix("#desegnos-layout-") {
                    let (index, declaration) = rule.split_once('{').unwrap();
                    visible[index.parse::<usize>().unwrap()] = declaration == "display:block";
                }
            }
        }
        visible
            .into_iter()
            .enumerate()
            .filter_map(|(index, active)| active.then_some(index))
            .collect()
    }

    #[test]
    fn viewport_selection_has_no_gaps_or_duplicate_frames() {
        let widths = [1440, 390, 768];
        let points = breakpoints(widths);
        let css = visibility_css(&points);
        for (width, winner) in [
            (1.0, 1),
            (389.9, 1),
            (390.0, 1),
            (767.999, 1),
            (768.0, 2),
            (768.25, 2),
            (1439.75, 2),
            (1440.0, 0),
            (2000.0, 0),
        ] {
            assert_eq!(visible_at(&css, width, widths.len()), [winner], "{width}px");
        }
    }

    #[test]
    fn documents_keep_relative_url_base_and_shell_escapes_markup() {
        let files = layout_files("nested/shop.html", 42);
        assert_eq!(
            files.html,
            "nested/shop.desegnos-layout-0000000000000000000000000000002a.html"
        );
        assert_eq!(files.html.rsplit_once('/').unwrap().0, "nested");
        assert_eq!(files.css.rsplit_once('/').unwrap().0, "nested");
        assert_eq!(files.js.rsplit_once('/').unwrap().0, "nested");
        let points = breakpoints([1440, 390]);
        let shell = framed_shell(
            "Products & <Services>",
            "dark",
            "shop.css",
            &points,
            &[
                Frame {
                    label: "Desktop",
                    file: &files.html,
                    scheme_css: String::new(),
                },
                Frame {
                    label: "Phone \"compact\"",
                    file: "phone.html",
                    scheme_css: String::new(),
                },
            ],
        );
        assert!(shell.html.contains("Products &amp; &lt;Services&gt;"));
        assert!(shell.html.contains("Phone &quot;compact&quot;"));
        assert!(!shell.html.contains("<script"));
        assert_eq!(visible_at(&shell.css, 390.0, 2), [1]);
        assert_eq!(visible_at(&shell.css, 1440.0, 2), [0]);
    }
}
