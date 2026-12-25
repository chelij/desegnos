use crate::{
    Result,
    elements::{Element, ElementKind, ElementLayout},
    model::{
        ColourStyle, DesignTokens, Project, ProjectStyles, ReferenceKind, TextStyle, TokenEntry,
    },
    validation::ensure,
};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtractedStyles {
    pub colours: Vec<ColourStyle>,
    pub text: Vec<TextStyle>,
    pub tokens: DesignTokens,
}

impl ExtractedStyles {
    pub fn is_empty(&self) -> bool {
        self.colours.is_empty() && self.text.is_empty() && self.tokens.is_empty()
    }
}

fn normalize_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#')?;
    let expanded = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 | 8 => hex.to_owned(),
        _ => return None,
    };
    if !expanded.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", expanded.to_ascii_lowercase()))
}

fn scan_css_value_hex_colours(value: &str, counts: &mut BTreeMap<String, usize>) {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if let Some(hex) = normalize_hex(&value[start..i]) {
                *counts.entry(hex).or_insert(0) += 1;
            }
        } else {
            i += 1;
        }
    }
}

fn parse_px(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let num = trimmed.strip_suffix("px")?.trim();
    let value: f64 = num.parse().ok()?;
    if value > 0.0 && value <= 256.0 && value.is_finite() {
        Some(value.round() as u32)
    } else {
        None
    }
}

fn first_font_family(raw: &str) -> Option<String> {
    let first = raw.split(',').next()?.trim().trim_matches(['"', '\'']).trim();
    if first.is_empty()
        || first.starts_with("var(")
        || matches!(
            first.to_ascii_lowercase().as_str(),
            "inherit" | "initial" | "unset" | "revert"
        )
    {
        None
    } else {
        Some(first.to_owned())
    }
}

fn parse_font_weight(raw: &str) -> u16 {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "bold" | "bolder" => 700,
        "normal" | "regular" => 400,
        "lighter" => 300,
        _ => trimmed.parse::<u16>().ok().filter(|&w| (100..=900).contains(&w)).unwrap_or(400),
    }
}

type TextStyleKey = (String, u32, u16, bool);
type TextStyleStats = (usize, f64, f64);
type TextStyleCounts = BTreeMap<TextStyleKey, TextStyleStats>;

fn scan_css_tokens(
    css: &str,
    colours: &mut BTreeMap<String, usize>,
    texts: &mut TextStyleCounts,
    spacing: &mut BTreeMap<u32, usize>,
    radii: &mut BTreeMap<u32, usize>,
    shadows: &mut BTreeMap<String, usize>,
) {
    for block in crate::page_code::scan_blocks(css) {
        let body = &css[block.body_start..block.body_end];
        let mut block_family: Option<String> = None;
        let mut block_size: Option<u32> = None;
        let mut block_weight: u16 = 400;
        let mut block_italic = false;
        let mut block_line_height: f64 = 1.4;
        let mut block_letter_spacing: f64 = 0.0;

        for (prop, val) in crate::page_code::parse_declarations(body) {
            let val = val.trim();
            if val.is_empty() || val.starts_with("var(") || val == "none" || val == "0" || val == "0px" {
                continue;
            }
            // Scan hex colours ONLY from declaration values, never selectors.
            if !prop.starts_with("--") {
                scan_css_value_hex_colours(val, colours);
            }
            match prop.as_str() {
                "font-family" => {
                    if let Some(family) = first_font_family(val) {
                        block_family = Some(family);
                    }
                }
                "font-size" => {
                    if let Some(px) = parse_px(val) {
                        block_size = Some(px);
                    }
                }
                "font-weight" => {
                    block_weight = parse_font_weight(val);
                }
                "font-style" => {
                    block_italic = val.eq_ignore_ascii_case("italic") || val.eq_ignore_ascii_case("oblique");
                }
                "line-height" => {
                    if let Ok(lh) = val.parse::<f64>()
                        && lh > 0.5
                        && lh <= 4.0
                    {
                        block_line_height = lh;
                    }
                }
                "letter-spacing" => {
                    if let Some(num) = val.strip_suffix("px").and_then(|s| s.trim().parse::<f64>().ok())
                        && num.is_finite()
                    {
                        block_letter_spacing = num;
                    }
                }
                "padding" | "gap" | "row-gap" | "column-gap" => {
                    for part in val.split_whitespace() {
                        if let Some(px) = parse_px(part) {
                            *spacing.entry(px).or_insert(0) += 1;
                        }
                    }
                }
                "border-radius" => {
                    if let Some(px) = parse_px(val) {
                        *radii.entry(px).or_insert(0) += 1;
                    }
                }
                "box-shadow" if !val.contains([';', '{', '}']) && val.len() <= 200 => {
                    *shadows.entry(val.to_owned()).or_insert(0) += 1;
                }
                _ => {}
            }
        }
        if let Some(size) = block_size {
            let family = block_family.unwrap_or_else(|| "sans-serif".into());
            let entry = texts
                .entry((family, size, block_weight, block_italic))
                .or_insert((0, block_line_height, block_letter_spacing));
            entry.0 += 1;
        }
    }
}

/// Extract deduplicated starter colours, text styles, and design tokens
/// (spacing, radii, shadows) from a project's pages, authored CSS, and references.
pub fn extract_project_tokens(project: &Project) -> ExtractedStyles {
    let mut colour_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut text_counts: TextStyleCounts = BTreeMap::new();
    let mut spacing_counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut radius_counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut shadow_counts: BTreeMap<String, usize> = BTreeMap::new();

    fn visit_elements(
        elements: &[Element],
        colours: &mut BTreeMap<String, usize>,
        texts: &mut TextStyleCounts,
        spacing: &mut BTreeMap<u32, usize>,
        radii: &mut BTreeMap<u32, usize>,
        shadows: &mut BTreeMap<String, usize>,
    ) {
        for el in elements {
            if let Some(fill) = &el.style.fill
                && let Some(hex) = normalize_hex(fill)
            {
                *colours.entry(hex).or_insert(0) += 2;
            }
            if let Some(color) = &el.style.stroke.color
                && let Some(hex) = normalize_hex(color)
            {
                *colours.entry(hex).or_insert(0) += 1;
            }
            if matches!(el.kind, ElementKind::Text | ElementKind::Button) {
                if let Some(hex) = normalize_hex(&el.style.text_style.color) {
                    *colours.entry(hex).or_insert(0) += 2;
                }
                let ts = &el.style.text_style;
                if !ts.font_family.trim().is_empty() && ts.size > 0.0 {
                    let key = (
                        ts.font_family.trim().to_owned(),
                        ts.size.round() as u32,
                        ts.weight,
                        ts.italic,
                    );
                    let entry = texts.entry(key).or_insert((0, ts.line_height, ts.letter_spacing));
                    entry.0 += 1;
                }
            }
            if el.style.radius > 0.5 && el.style.radius <= 256.0 {
                *radii.entry(el.style.radius.round() as u32).or_insert(0) += 1;
            }
            match &el.layout {
                ElementLayout::Stack { gap, padding, .. }
                | ElementLayout::Grid { gap, padding, .. } => {
                    if *gap > 0.5 && *gap <= 256.0 {
                        *spacing.entry(gap.round() as u32).or_insert(0) += 1;
                    }
                    if *padding > 0.5 && *padding <= 256.0 {
                        *spacing.entry(padding.round() as u32).or_insert(0) += 1;
                    }
                }
                ElementLayout::Free => {}
            }
            if let Some(pad) = &el.style.padding {
                for side in [pad.top, pad.right, pad.bottom, pad.left] {
                    if side > 0.5 && side <= 256.0 {
                        *spacing.entry(side.round() as u32).or_insert(0) += 1;
                    }
                }
            }
            let shadow = &el.style.shadow;
            if let Some(color) = shadow.color.as_deref()
                && (shadow.blur > 0.0 || shadow.x != 0.0 || shadow.y != 0.0 || shadow.spread != 0.0)
            {
                let inset = if shadow.inset { "inset " } else { "" };
                let css = format!(
                    "{inset}{}px {}px {}px {}px {color}",
                    shadow.x.round() as i32,
                    shadow.y.round() as i32,
                    shadow.blur.round() as u32,
                    shadow.spread.round() as i32
                );
                if !css.contains([';', '{', '}']) {
                    *shadows.entry(css).or_insert(0) += 1;
                }
            }
            visit_elements(&el.children, colours, texts, spacing, radii, shadows);
        }
    }

    for page in &project.pages {
        for size in &page.sizes {
            visit_elements(
                &size.elements(),
                &mut colour_counts,
                &mut text_counts,
                &mut spacing_counts,
                &mut radius_counts,
                &mut shadow_counts,
            );
            if let Some(code) = size.code() {
                scan_css_tokens(
                    &code.css,
                    &mut colour_counts,
                    &mut text_counts,
                    &mut spacing_counts,
                    &mut radius_counts,
                    &mut shadow_counts,
                );
            }
        }
    }
    for item in &project.reference {
        match &item.kind {
            ReferenceKind::Swatch { color } => {
                if let Some(hex) = normalize_hex(color) {
                    *colour_counts.entry(hex).or_insert(0) += 4;
                }
            }
            ReferenceKind::Element { element, .. } => {
                visit_elements(
                    std::slice::from_ref(element.as_ref()),
                    &mut colour_counts,
                    &mut text_counts,
                    &mut spacing_counts,
                    &mut radius_counts,
                    &mut shadow_counts,
                );
            }
            _ => {}
        }
    }

    let existing_colours: HashSet<String> = project
        .styles
        .colours
        .iter()
        .filter_map(|c| normalize_hex(&c.value))
        .collect();
    let mut ranked_colours: Vec<(String, usize)> = colour_counts
        .into_iter()
        .filter(|(hex, _)| !existing_colours.contains(hex))
        .collect();
    ranked_colours.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let colour_start = project.styles.colours.len();
    let colours: Vec<ColourStyle> = ranked_colours
        .into_iter()
        .take(8)
        .enumerate()
        .map(|(idx, (value, _))| ColourStyle {
            id: Uuid::new_v4(),
            name: format!("Brand {}", colour_start + idx + 1),
            value,
        })
        .collect();

    let existing_text: HashSet<TextStyleKey> = project
        .styles
        .text
        .iter()
        .map(|t| (t.font_family.trim().to_owned(), t.size.round() as u32, t.weight, t.italic))
        .collect();
    let mut ranked_text: Vec<(TextStyleKey, usize, f64, f64)> = text_counts
        .into_iter()
        .filter(|(k, _)| !existing_text.contains(k))
        .map(|(k, (count, lh, ls))| (k, count, lh, ls))
        .collect();
    ranked_text.sort_by(|a, b| b.0.1.cmp(&a.0.1).then_with(|| b.1.cmp(&a.1)));
    let text_labels = ["Heading", "Subheading", "Body", "Caption"];
    let text: Vec<TextStyle> = ranked_text
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(idx, ((font_family, size, weight, italic), _, line_height, letter_spacing))| {
            TextStyle {
                id: Uuid::new_v4(),
                name: text_labels
                    .get(idx)
                    .map(|s| (*s).to_owned())
                    .unwrap_or_else(|| format!("Text {}", idx + 1)),
                font_family,
                size: size as f64,
                weight,
                line_height,
                letter_spacing,
                italic,
            }
        })
        .collect();

    let existing_spacing: HashSet<String> = project
        .styles
        .tokens
        .spacing
        .iter()
        .map(|e| e.value.trim().to_ascii_lowercase())
        .collect();
    let mut top_spacing: Vec<(u32, usize)> = spacing_counts
        .into_iter()
        .filter(|(px, _)| !existing_spacing.contains(&format!("{px}px")))
        .collect();
    top_spacing.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_spacing.truncate(5);
    top_spacing.sort_by_key(|(px, _)| *px);
    let space_names = ["Space XS", "Space SM", "Space MD", "Space LG", "Space XL"];
    let spacing: Vec<TokenEntry> = top_spacing
        .into_iter()
        .enumerate()
        .map(|(idx, (px, _))| TokenEntry {
            id: Uuid::new_v4(),
            name: space_names
                .get(idx)
                .map(|s| (*s).to_owned())
                .unwrap_or_else(|| format!("Space {}", idx + 1)),
            value: format!("{px}px"),
        })
        .collect();

    let existing_radii: HashSet<String> = project
        .styles
        .tokens
        .radii
        .iter()
        .map(|e| e.value.trim().to_ascii_lowercase())
        .collect();
    let mut top_radii: Vec<(u32, usize)> = radius_counts
        .into_iter()
        .filter(|(px, _)| !existing_radii.contains(&format!("{px}px")))
        .collect();
    top_radii.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top_radii.truncate(4);
    top_radii.sort_by_key(|(px, _)| *px);
    let radius_names = ["Radius SM", "Radius MD", "Radius LG", "Radius XL"];
    let radii: Vec<TokenEntry> = top_radii
        .into_iter()
        .enumerate()
        .map(|(idx, (px, _))| TokenEntry {
            id: Uuid::new_v4(),
            name: radius_names
                .get(idx)
                .map(|s| (*s).to_owned())
                .unwrap_or_else(|| format!("Radius {}", idx + 1)),
            value: format!("{px}px"),
        })
        .collect();

    let existing_shadows: HashSet<String> = project
        .styles
        .tokens
        .shadows
        .iter()
        .map(|e| e.value.trim().to_owned())
        .collect();
    let mut top_shadows: Vec<(String, usize)> = shadow_counts
        .into_iter()
        .filter(|(val, _)| !existing_shadows.contains(val))
        .collect();
    top_shadows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let shadow_names = ["Shadow SM", "Shadow MD", "Shadow LG"];
    let shadows: Vec<TokenEntry> = top_shadows
        .into_iter()
        .take(3)
        .enumerate()
        .map(|(idx, (value, _))| TokenEntry {
            id: Uuid::new_v4(),
            name: shadow_names
                .get(idx)
                .map(|s| (*s).to_owned())
                .unwrap_or_else(|| format!("Shadow {}", idx + 1)),
            value,
        })
        .collect();

    ExtractedStyles {
        colours,
        text,
        tokens: DesignTokens {
            spacing,
            radii,
            shadows,
            dark_colours: Vec::new(),
        },
    }
}

impl Project {
    pub(crate) fn detach_style(&mut self, id: Uuid, text: bool) -> Result<()> {
        ensure(
            if text {
                self.styles.text.iter().any(|s| s.id == id)
            } else {
                self.styles.colours.iter().any(|s| s.id == id)
            },
            "This style no longer exists.",
        )?;
        fn detach(styles: &ProjectStyles, elements: &mut [Element], id: Uuid) {
            for element in elements {
                let style = &mut element.style;
                styles.resolve(style);
                for reference in [
                    &mut style.references.fill,
                    &mut style.references.stroke,
                    &mut style.references.text_colour,
                    &mut style.references.tint,
                    &mut style.references.text,
                ] {
                    if *reference == Some(id) {
                        *reference = None;
                    }
                }
                if style.shadow.color_style == Some(id) {
                    style.shadow.color_style = None;
                }
                for shadow in &mut style.shadows {
                    if shadow.color_style == Some(id) {
                        shadow.color_style = None;
                    }
                }
                detach(styles, &mut element.children, id);
            }
        }
        for page in &mut self.pages {
            for size in &mut page.sizes {
                if let Some(roots)=size.legacy_model_mut() {
                    detach(&self.styles, roots, id);
                }
            }
        }
        if !text {
            self.styles.page_backgrounds.retain(|_, style_id| *style_id != id);
        }
        for item in &mut self.reference {
            if let ReferenceKind::Element { element, .. } = &mut item.kind {
                detach(&self.styles, std::slice::from_mut(element.as_mut()), id);
            }
        }
        for definition in self.linked.values_mut() {
            detach(
                &self.styles,
                std::slice::from_mut(&mut definition.master),
                id,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, Command, PageCode, Rect, Viewport, empty_element};

    #[test]
    fn extract_project_tokens_deduplicates_and_applies_atomically() {
        let mut project = Project::new(
            "Token Extract".into(),
            Viewport {
                width: 1280,
                height: 800,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut heading = empty_element(
            ElementKind::Text,
            Rect {
                x: 40.,
                y: 40.,
                width: 400.,
                height: 60.,
            },
        );
        heading.style.text_style.font_family = "Inter".into();
        heading.style.text_style.size = 42.;
        heading.style.text_style.weight = 700;
        heading.style.text_style.color = "#0f172a".into();
        heading.style.radius = 12.;
        project.pages[0].sizes[0].replace_legacy_elements(vec![heading].into());
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: "<section class=\"hero\">Hi</section>".into(),
                css: ".hero { background: #2563eb; padding: 24px 16px; border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.12); }".into(),
                js: String::new(),
            }
            .into(),
        ));
        project.reference.push(crate::ReferenceItem {
            id: Uuid::new_v4(),
            kind: ReferenceKind::Swatch {
                color: "#f97316".into(),
            },
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 60.,
                height: 60.,
            },
        });

        let extracted = extract_project_tokens(&project);
        assert!(extracted.colours.iter().any(|c| c.value == "#2563eb"));
        assert!(extracted.colours.iter().any(|c| c.value == "#f97316"));
        assert!(extracted.colours.iter().any(|c| c.value == "#0f172a"));
        assert_eq!(extracted.text.len(), 1);
        assert_eq!(extracted.text[0].name, "Heading");
        assert!(extracted.tokens.spacing.iter().any(|t| t.value == "16px"));
        assert!(extracted.tokens.spacing.iter().any(|t| t.value == "24px"));
        assert!(extracted.tokens.radii.iter().any(|t| t.value == "8px"));
        assert!(extracted.tokens.radii.iter().any(|t| t.value == "12px"));
        assert_eq!(extracted.tokens.shadows.len(), 1);

        let updated = project
            .apply(
                project.revision,
                Command::ApplyExtractedStyles {
                    colours: extracted.colours,
                    text: extracted.text,
                    tokens: extracted.tokens,
                },
            )
            .unwrap();
        // Second extraction is idempotent — no duplicates produced.
        let second = extract_project_tokens(&updated);
        assert!(second.is_empty());
    }

    #[test]
    fn extract_project_tokens_ignores_id_selectors_and_extracts_authored_typography() {
        let mut project = Project::new(
            "Selector Regression".into(),
            Viewport {
                width: 1280,
                height: 800,
            },
            Appearance::Light,
        )
        .unwrap();
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: "<div id=\"abc\">Hello</div>".into(),
                css: "#abc { color:#123456; font-family:Georgia; font-size:37px; gap:13px; border-radius:7px; }".into(),
                js: String::new(),
            }
            .into(),
        ));
        let extracted = extract_project_tokens(&project);
        assert!(
            !extracted.colours.iter().any(|c| c.value == "#aabbcc"),
            "ID selector #abc must never be extracted as a colour"
        );
        assert!(extracted.colours.iter().any(|c| c.value == "#123456"));
        assert!(
            extracted
                .text
                .iter()
                .any(|t| t.font_family == "Georgia" && (t.size - 37.0).abs() < 0.1),
            "authored typography Georgia 37px must be extracted"
        );
        assert!(extracted.tokens.spacing.iter().any(|t| t.value == "13px"));
        assert!(extracted.tokens.radii.iter().any(|t| t.value == "7px"));
    }
}
