use crate::{Error, Result, validation::ensure};
use quick_xml::{Reader, events::Event};
pub(crate) fn validate_svg(bytes: &[u8]) -> Result<()> {
    let source = std::str::from_utf8(bytes)
        .map_err(|_| Error("An SVG image must be UTF-8.".into()))?;
    let mut reader = Reader::from_str(source);
    let mut depth = 0_usize;
    let mut elements = 0_usize;
    let mut root_seen = false;
    let mut style: Option<(usize, String)> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|_| Error("An SVG image contains invalid XML.".into()))?;
        let is_start = matches!(event, Event::Start(_));
        match event {
            Event::Start(ref element) | Event::Empty(ref element) => {
                ensure(style.is_none(), "An SVG style block cannot contain child elements.")?;
                elements += 1;
                ensure(elements <= 20_000 && depth < 128, "An SVG image is too complex.")?;
                let name = element.name();
                let name = name.as_ref();
                if depth == 0 {
                    ensure(!root_seen && name == "svg", "An SVG image needs one SVG root.")?;
                    root_seen = true;
                }
                ensure(matches!(name,
                    "svg" | "style" | "g" | "defs" | "symbol" | "use" | "title" | "desc" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "text" | "tspan" | "textPath" | "clipPath" | "mask" | "linearGradient" | "radialGradient" | "stop" | "pattern" | "marker" | "filter" | "feBlend" | "feColorMatrix" | "feComponentTransfer" | "feComposite" | "feConvolveMatrix" | "feDiffuseLighting" | "feDisplacementMap" | "feDistantLight" | "feDropShadow" | "feFlood" | "feFuncA" | "feFuncB" | "feFuncG" | "feFuncR" | "feGaussianBlur" | "feMerge" | "feMergeNode" | "feMorphology" | "feOffset" | "fePointLight" | "feSpecularLighting" | "feSpotLight" | "feTile" | "feTurbulence" | "view"),
                    "An SVG image contains unsupported active or external content.")?;
                for attribute in element.attributes() {
                    let attribute = attribute.map_err(|_| Error("An SVG image has invalid attributes.".into()))?;
                    let name = attribute.key.as_ref().to_ascii_lowercase();
                    let value = attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|_| Error("An SVG image has an invalid attribute value.".into()))?;
                    ensure(!name.starts_with("on") && name != "xml:base", "An SVG image cannot contain event handlers or a base URL.")?;
                    if name == "xmlns" || name == "xmlns:xlink" {
                        ensure(value == "http://www.w3.org/2000/svg" || value == "http://www.w3.org/1999/xlink", "An SVG image has an unsupported namespace.")?;
                    } else if name == "href" || name == "xlink:href" {
                        ensure(value.starts_with('#') && !value.chars().any(char::is_whitespace), "An SVG image cannot reference external resources.")?;
                    } else {
                        validate_svg_paint(&value)?;
                    }
                }
                if is_start { depth += 1; }
                if name == "style" && is_start { style = Some((depth, String::new())); }
            }
            Event::End(_) => {
                if style.as_ref().is_some_and(|(style_depth, _)| *style_depth == depth) {
                    let (_, css) = style.take().ok_or_else(|| Error("Invalid SVG style block.".into()))?;
                    validate_svg_paint(&css)?;
                }
                depth = depth.checked_sub(1).ok_or_else(|| Error("An SVG image has an invalid element structure.".into()))?;
            }
            Event::Text(text) => {
                ensure(depth > 0 || text.as_ref().chars().all(char::is_whitespace), "An SVG image has content outside its root.")?;
                if let Some((_, css)) = &mut style { css.push_str(text.as_ref()); }
            }
            Event::Decl(declaration) => {
                ensure(!root_seen && declaration.version().is_ok_and(|value| value == "1.0"), "An SVG declaration must use XML 1.0 and precede the root.")?;
                if let Some(encoding) = declaration.encoding() {
                    ensure(encoding.is_ok_and(|value| value.eq_ignore_ascii_case("utf-8")), "An SVG image must declare UTF-8 encoding.")?;
                }
            },
            Event::Comment(_) => {},
            Event::CData(text) => {
                ensure(depth > 0, "An SVG image has text outside its root.")?;
                if let Some((_, css)) = &mut style { css.push_str(text.as_ref()); }
            },
            Event::GeneralRef(reference) => {
                let value = reference.as_ref();
                let character = reference.resolve_char_ref().map_err(|_| Error("Invalid SVG character reference.".into()))?;
                ensure(depth > 0 && (matches!(value, "amp" | "lt" | "gt" | "quot" | "apos") || character.is_some()), "An SVG image cannot contain custom entities.")?;
                if let Some((_, css)) = &mut style {
                    if let Some(character) = character { css.push(character); }
                    else if let Some(value) = quick_xml::escape::resolve_predefined_entity(value) { css.push_str(value); }
                }
            },
            Event::Eof => break,
            _ => return Err(Error("An SVG image cannot contain external entities, processing instructions, or document types.".into())),
        }
    }
    ensure(
        root_seen && depth == 0,
        "An SVG image has an incomplete root.",
    )
}

fn validate_svg_paint(value: &str) -> Result<()> {
    let lower = value.to_ascii_lowercase();
    ensure(
        !value.contains('\\')
            && !lower.contains("@import")
            && !lower.contains("javascript:")
            && !lower.contains("https:")
            && !lower.contains("http:")
            && !lower.contains("data:")
            && !lower.contains("//"),
        "An SVG image cannot reference external resources.",
    )?;
    let mut rest = lower.as_str();
    while let Some((_, after)) = rest.split_once("url(") {
        let (reference, tail) = after.split_once(')').ok_or_else(|| {
            Error("An SVG image contains an invalid paint reference.".into())
        })?;
        let reference = reference.trim().trim_matches(['\'', '"']);
        ensure(
            reference.starts_with('#') && !reference.chars().any(char::is_whitespace),
            "An SVG image cannot reference external resources.",
        )?;
        rest = tail;
    }
    Ok(())
}

/// Resolve saved page appearance for SVG pictures in the editor's browser bundle.
pub fn svg_for_scheme(bytes: &[u8], scheme: &str) -> Option<Vec<u8>> {
    let source = std::str::from_utf8(bytes).ok()?;
    const FEATURE: &[u8] = b"prefers-color-scheme";
    if !bytes.windows(FEATURE.len()).any(|word| word.eq_ignore_ascii_case(FEATURE)) {
        return None;
    }

    let mut reader = Reader::from_str(source);
    let mut output = String::new();
    let mut copied = 0;
    loop {
        match reader.read_event().ok()? {
            Event::Start(style) if style.name().as_ref() == "style" => {
                let start = reader.buffer_position() as usize;
                let text = reader.read_text(style.name()).ok()?;
                let raw = text.as_ref();
                let css = match raw
                    .trim()
                    .strip_prefix("<![CDATA[")
                    .and_then(|css| css.strip_suffix("]]>"))
                {
                    Some(css) => std::borrow::Cow::Borrowed(css),
                    None => quick_xml::escape::unescape(raw).ok()?,
                };
                if let Some(replacement) = stylesheet_for_scheme(&css, scheme) {
                    output.push_str(&source[copied..start]);
                    output.push_str(&quick_xml::escape::escape(replacement));
                    copied = start + raw.len();
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if copied == 0 {
        return None;
    }
    output.push_str(&source[copied..]);
    Some(output.into_bytes())
}

fn stylesheet_for_scheme(css: &str, scheme: &str) -> Option<String> {
    use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
    let mut sheet = StyleSheet::parse(css, ParserOptions::default()).ok()?;
    if !apply_scheme_to_rules(&mut sheet.rules, scheme) {
        return None;
    }
    sheet
        .to_css(PrinterOptions::default())
        .ok()
        .map(|printed| printed.code)
}

fn apply_scheme_to_rules(rules: &mut lightningcss::rules::CssRuleList<'_>, scheme: &str) -> bool {
    use lightningcss::{media_query::MediaType, rules::CssRule};
    let mut changed = false;
    for mut rule in std::mem::take(&mut rules.0) {
        let nested = match &mut rule {
            CssRule::Media(media) => {
                if let [query] = media.query.media_queries.as_slice()
                    && query.qualifier.is_none()
                    && query.media_type == MediaType::All
                    && let Some(matches) = query.condition.as_ref().and_then(|condition| {
                        scheme_condition(condition, scheme)
                    })
                {
                    if matches {
                        apply_scheme_to_rules(&mut media.rules, scheme);
                        rules.0.extend(std::mem::take(&mut media.rules.0));
                    }
                    changed = true;
                    continue;
                }
                for query in &mut media.query.media_queries {
                    if let Some(condition) = &mut query.condition {
                        changed |= apply_scheme_to_condition(condition, scheme);
                    }
                }
                &mut media.rules
            }
            CssRule::Supports(rule) => &mut rule.rules,
            CssRule::LayerBlock(rule) => &mut rule.rules,
            CssRule::Container(rule) => &mut rule.rules,
            CssRule::Scope(rule) => &mut rule.rules,
            CssRule::StartingStyle(rule) => &mut rule.rules,
            CssRule::Style(rule) => &mut rule.rules,
            CssRule::Nesting(rule) => &mut rule.style.rules,
            _ => {
                rules.0.push(rule);
                continue;
            }
        };
        changed |= apply_scheme_to_rules(nested, scheme);
        rules.0.push(rule);
    }
    changed
}

fn scheme_condition(
    condition: &lightningcss::media_query::MediaCondition<'_>,
    scheme: &str,
) -> Option<bool> {
    use lightningcss::media_query::{MediaCondition, MediaFeature, MediaFeatureId, MediaFeatureName, MediaFeatureValue};
    match condition {
        MediaCondition::Feature(MediaFeature::Plain {
            name: MediaFeatureName::Standard(MediaFeatureId::PrefersColorScheme),
            value: MediaFeatureValue::Ident(value),
        }) if value.0.eq_ignore_ascii_case("light") || value.0.eq_ignore_ascii_case("dark") => {
            Some(value.0.eq_ignore_ascii_case(scheme))
        }
        MediaCondition::Feature(MediaFeature::Boolean {
            name: MediaFeatureName::Standard(MediaFeatureId::PrefersColorScheme),
        }) => Some(true),
        MediaCondition::Not(inner) => scheme_condition(inner, scheme).map(|matches| !matches),
        _ => None,
    }
}

fn apply_scheme_to_condition(
    condition: &mut lightningcss::media_query::MediaCondition<'_>,
    scheme: &str,
) -> bool {
    use lightningcss::media_query::{
        MediaCondition, MediaFeature, MediaFeatureComparison, MediaFeatureId, MediaFeatureName,
        MediaFeatureValue,
    };
    let Some(matches) = scheme_condition(condition, scheme) else {
        return match condition {
            MediaCondition::Not(inner) => apply_scheme_to_condition(inner, scheme),
            MediaCondition::Operation { conditions, .. } => {
                let mut changed = false;
                for condition in conditions {
                    // Every condition needs rewriting, even if an earlier one matched.
                    changed |= apply_scheme_to_condition(condition, scheme);
                }
                changed
            }
            _ => false,
        };
    };
    // A viewport width cannot be negative. Leave other terms of compound queries intact.
    *condition = MediaCondition::Feature(MediaFeature::Range {
        name: MediaFeatureName::Standard(MediaFeatureId::Width),
        operator: if matches {
            MediaFeatureComparison::GreaterThanEqual
        } else {
            MediaFeatureComparison::LessThan
        },
        value: MediaFeatureValue::Length(lightningcss::values::length::Length::px(0.0)),
    });
    true
}

#[cfg(test)]
mod tests {
    use super::validate_svg;

    #[test]
    fn svg_scheme_resolution_preserves_other_media_conditions() {
        let source = br#"<svg xmlns="http://www.w3.org/2000/svg"><style><![CDATA[
            @media (prefers-color-scheme: dark) and (min-width: 40px) { rect { fill: red } }
            @media (prefers-color-scheme: light) or (prefers-color-scheme: dark) { rect { fill: blue } }
        ]]></style><rect width="100" height="20"/></svg>"#;
        for scheme in ["dark", "light"] {
            let resolved = super::svg_for_scheme(source, scheme).unwrap();
            super::validate_svg(&resolved).unwrap();
            let svg = std::str::from_utf8(&resolved).unwrap();
            assert!(!svg.contains("prefers-color-scheme"));
            assert!(svg.contains("40px"));
            assert!(svg.contains(r#"<rect width="100" height="20"/>"#));
        }
        assert_ne!(super::svg_for_scheme(source, "dark"), super::svg_for_scheme(source, "light"));
    }

    #[test]
    fn colour_scheme_styles_pass_and_imports_and_external_urls_fail() {
        let logo = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><style>.ink{fill:#f2f2f2}@media (prefers-color-scheme: light){.ink{fill:#262626}}</style><path class="ink" d="M0 0H10V10Z"/></svg>"#;
        assert!(validate_svg(logo.as_bytes()).is_ok());
        for bad in [
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>@import "x.css";</style></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><style>@IMPORT url(#a);</style></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="url(https://x.test/a)"/></svg>"#,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#,
        ] {
            assert!(validate_svg(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
