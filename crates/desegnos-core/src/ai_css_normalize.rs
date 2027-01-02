use std::collections::{BTreeMap, BTreeSet, HashSet};
use uuid::Uuid;

use crate::cascade::{CascadeLens, CascadeState};
use crate::css_ast::{CssDocument, CssRuleEntry, CssSelectorArm, css_values_equivalent};
use crate::page_code::{
    CssBlock, find_single_owner_class_block, is_single_simple_class_selector, parse_declarations,
    patch_block_declaration, patch_managed_css, scan_blocks, visit_declaration_chunks,
    without_single_literal_inline_hide,
};
use crate::{PageCode, ProjectStyles, SharedPageCode};

const ALL_CASCADE_STATES: [CascadeState; 4] = [
    CascadeState::Default,
    CascadeState::Hover,
    CascadeState::FocusVisible,
    CascadeState::Active,
];

const BACKGROUND_LONGHANDS: [&str; 8] = [
    "background-color",
    "background-image",
    "background-position",
    "background-size",
    "background-repeat",
    "background-origin",
    "background-clip",
    "background-attachment",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarEditabilityIssue {
    pub element_id: Uuid,
    pub property: String,
    pub reason: String,
    pub fix_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiCssNormalizeReport {
    pub code: PageCode,
    pub fixes: Vec<String>,
    pub accepted_steps: Vec<String>,
}

fn step_allowed(allowed_steps: Option<&BTreeSet<String>>, step_key: &str) -> bool {
    allowed_steps.is_none_or(|allowed| allowed.contains(step_key))
}

fn collect_element_ids(html: &str, filter: Option<&BTreeSet<Uuid>>) -> Vec<Uuid> {
    let doc = dom_query::Document::from(html);
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
        if !crate::layer_index::is_layer_node(node) {
            continue;
        }
        let raw = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .map(|v| v.to_string());
        if let Some(id) = raw.as_deref().and_then(|s| Uuid::parse_str(s.trim()).ok())
            && filter.is_none_or(|allowed| allowed.contains(&id))
            && seen.insert(id)
        {
            out.push(id);
        }
    }
    out
}

fn node_or_ancestor_locked(node: &dom_query::NodeRef<'_>) -> bool {
    let mut cur = Some(*node);
    while let Some(n) = cur {
        if n.attr("data-d-locked").is_some() || n.attr("data-desegnos-editor-lock").is_some() {
            return true;
        }
        cur = n.parent();
    }
    false
}

fn element_and_wrapped_child_nodes(
    doc: &dom_query::Document,
    id: Uuid,
) -> Option<HashSet<dom_query::NodeId>> {
    let sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
    let matched = doc.select(&sel);
    let [root] = matched.nodes() else {
        return None;
    };
    let mut ids = HashSet::new();
    ids.insert(root.id);
    let mut stack = vec![*root];
    while let Some(node) = stack.pop() {
        for child in node.children() {
            if !child.is_element() {
                continue;
            }
            if child.attr("data-d").is_some() || child.attr("data-desegnos-id").is_some() {
                continue;
            }
            ids.insert(child.id);
            stack.push(child);
        }
    }
    Some(ids)
}

fn prop_conflict_family(prop: &str) -> &'static str {
    if prop == "background" || prop.starts_with("background-") {
        "background"
    } else if prop == "border-radius"
        || (prop.starts_with("border-") && prop.ends_with("-radius"))
    {
        "border-radius"
    } else if prop == "border" || prop.starts_with("border-") {
        "border"
    } else if prop == "margin" || prop.starts_with("margin-") {
        "margin"
    } else if prop == "padding" || prop.starts_with("padding-") {
        "padding"
    } else if prop == "inset"
        || prop.starts_with("inset-")
        || matches!(prop, "top" | "right" | "bottom" | "left")
    {
        "inset"
    } else if prop == "font" || prop.starts_with("font-") || prop == "line-height" {
        "font"
    } else if prop == "flex" || prop.starts_with("flex-") {
        "flex"
    } else if prop == "outline" || prop.starts_with("outline-") {
        "outline"
    } else if prop == "gap" || prop == "row-gap" || prop == "column-gap" {
        "gap"
    } else if prop == "overflow" || prop.starts_with("overflow-") {
        "overflow"
    } else if prop == "text-decoration" || prop.starts_with("text-decoration-") {
        "text-decoration"
    } else if prop.starts_with("place-")
        || prop.starts_with("align-")
        || prop.starts_with("justify-")
    {
        "alignment"
    } else if prop == "grid" || prop.starts_with("grid-") {
        "grid"
    } else if prop == "transition" || prop.starts_with("transition-") {
        "transition"
    } else if prop == "animation" || prop.starts_with("animation-") {
        "animation"
    } else if prop == "mask" || prop.starts_with("mask-") || prop.starts_with("-webkit-mask") {
        "mask"
    } else if prop == "list-style" || prop.starts_with("list-style-") {
        "list-style"
    } else if prop == "columns" || prop == "column-width" || prop == "column-count" {
        "columns"
    } else if matches!(prop, "transform" | "rotate" | "scale" | "translate") {
        "transform"
    } else {
        ""
    }
}

fn props_conflict(a: &str, b: &str) -> bool {
    if a.starts_with("--") || b.starts_with("--") {
        return a == b;
    }
    let al = a.trim().to_ascii_lowercase();
    let bl = b.trim().to_ascii_lowercase();
    if al == bl || al == "all" || bl == "all" {
        return true;
    }
    let fa = prop_conflict_family(&al);
    !fa.is_empty() && fa == prop_conflict_family(&bl)
}

fn arm_could_match_nodes(
    doc: &dom_query::Document,
    target_nodes: &HashSet<dom_query::NodeId>,
    arm: &CssSelectorArm,
) -> bool {
    let base = arm.base_selector.trim();
    if base.is_empty() {
        return true;
    }
    match doc.try_select(base) {
        Some(matched) => matched.nodes().iter().any(|n| target_nodes.contains(&n.id)),
        None => true,
    }
}

fn rule_could_match_nodes(
    doc: &dom_query::Document,
    target_nodes: &HashSet<dom_query::NodeId>,
    rule: &CssRuleEntry,
) -> bool {
    rule.selectors
        .iter()
        .any(|arm| arm_could_match_nodes(doc, target_nodes, arm))
}

fn rule_is_exact_plain_selector(rule: &CssRuleEntry, expected_selector: &str) -> bool {
    if rule.has_responsive_condition() || rule.layer_rank.is_some() || rule.has_scopes() {
        return false;
    }
    let [arm] = rule.selectors.as_slice() else {
        return false;
    };
    arm.states.is_empty()
        && arm.negated_states.is_empty()
        && !arm.has_non_base_pseudo
        && !arm.has_negated_dynamic
        && arm.full_selector.trim() == expected_selector.trim()
}

fn props_resolve_equivalently_all_states(
    before: &PageCode,
    after: &PageCode,
    styles: &ProjectStyles,
    width: f64,
    ids: &[Uuid],
    props: &[String],
) -> bool {
    let before_shared = SharedPageCode::new(before.clone());
    let after_shared = SharedPageCode::new(after.clone());
    let before_lens = CascadeLens::from_shared(&before_shared, width).with_project_styles(styles);
    let after_lens = CascadeLens::from_shared(&after_shared, width).with_project_styles(styles);
    for &id in ids {
        for state in ALL_CASCADE_STATES {
            for prop in props {
                let b = before_lens.get(id, state, prop);
                let a = after_lens.get(id, state, prop);
                let ok = match (b, a) {
                    (None, None) => true,
                    (Some(bd), Some(ad)) => {
                        css_values_equivalent(prop, &bd.resolved_value, &ad.resolved_value)
                            || css_values_equivalent(prop, &bd.raw_value, &ad.raw_value)
                    }
                    _ => false,
                };
                if !ok {
                    return false;
                }
            }
        }
    }
    true
}

fn js_touches_inline_style(js: &str) -> bool {
    if js.trim().is_empty() {
        return false;
    }
    js.contains(".style")
        || js.contains("getAttribute")
        || js.contains("setAttribute")
        || js.contains("cssText")
}

fn html_has_inline_style_tag(html: &str) -> bool {
    let doc = dom_query::Document::from(html);
    !doc.select("style").nodes().is_empty()
}

fn fold_inline_styles_for_touched<F>(
    code: &mut PageCode,
    styles: &ProjectStyles,
    width: f64,
    ids: &[Uuid],
    allowed_steps: Option<&BTreeSet<String>>,
    verify: &mut F,
    fixes: &mut Vec<String>,
    accepted_steps: &mut Vec<String>,
) where
    F: FnMut(&PageCode, &PageCode, &[Uuid]) -> bool + ?Sized,
{
    if js_touches_inline_style(&code.js) {
        return;
    }
    for &id in ids {
        let step_key = format!("fold:{id}");
        if !step_allowed(allowed_steps, &step_key) {
            continue;
        }
        let doc = dom_query::Document::from(code.html.as_str());
        let sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let matched = doc.select(&sel);
        let [node] = matched.nodes() else {
            continue;
        };
        if node_or_ancestor_locked(node) {
            continue;
        }
        let Some(style_attr) = node.attr("style").map(|v| v.to_string()) else {
            continue;
        };
        let trimmed_style = style_attr.trim();
        if trimmed_style.is_empty() {
            continue;
        }
        if without_single_literal_inline_hide(trimmed_style)
            .is_some_and(|rest| rest.trim().is_empty())
        {
            continue;
        }
        let decls = parse_declarations(trimmed_style);
        if decls.is_empty() {
            continue;
        }
        let has_unsafe_decl = decls.iter().any(|(prop, val)| {
            let pl = prop.trim().to_ascii_lowercase();
            let vl = val.to_ascii_lowercase();
            pl.starts_with("--")
                || pl == "all"
                || pl == "transition"
                || pl.starts_with("transition-")
                || pl == "animation"
                || pl.starts_with("animation-")
                || vl.contains("!important")
        });
        if has_unsafe_decl {
            continue;
        }
        let Some(target_nodes) = element_and_wrapped_child_nodes(&doc, id) else {
            continue;
        };
        let single_owner = find_single_owner_class_block(&code.html, &code.css, id, None);
        let target_selector = single_owner
            .as_ref()
            .map(|(_, sel)| sel.clone())
            .unwrap_or_else(|| format!(r#"[data-d="{id}"]"#));
        let shared_before = SharedPageCode::new(code.clone());
        let ast = shared_before.combined_css_ast();
        let has_conflicting_rule = ast.rules.iter().any(|rule| {
            if !rule_could_match_nodes(&doc, &target_nodes, rule) {
                return false;
            }
            let conflicts_any_prop = rule.declarations.iter().any(|d| {
                decls
                    .iter()
                    .any(|(prop, _)| props_conflict(prop, &d.property))
            });
            if !conflicts_any_prop {
                return false;
            }
            if !rule_is_exact_plain_selector(rule, &target_selector) {
                return true;
            }
            rule.declarations.iter().any(|d| {
                d.important
                    && decls
                        .iter()
                        .any(|(prop, _)| props_conflict(prop, &d.property))
            })
        });
        if has_conflicting_rule {
            continue;
        }
        if html_has_inline_style_tag(&code.html) && single_owner.is_some() {
            continue;
        }
        let Ok(next_html) =
            crate::code_index::patch_layer_attributes(&code.html, id, &[("style", None)])
        else {
            continue;
        };
        let mut next_css = code.css.clone();
        let mut moved_props = Vec::new();
        if let Some((mut block, _)) = find_single_owner_class_block(&next_html, &next_css, id, None)
        {
            for (prop, val) in &decls {
                next_css = patch_block_declaration(&next_css, &block, prop, Some(val), false);
                moved_props.push(prop.clone());
                if let Some((updated, _)) =
                    find_single_owner_class_block(&next_html, &next_css, id, Some(prop))
                {
                    block = updated;
                }
            }
        } else {
            let patch: BTreeMap<String, Option<String>> = decls
                .iter()
                .map(|(k, v)| (k.clone(), Some(v.clone())))
                .collect();
            for (prop, _) in &decls {
                moved_props.push(prop.clone());
            }
            next_css = patch_managed_css(&next_css, &id.to_string(), None, &patch);
        }
        let candidate = PageCode {
            html: next_html,
            css: next_css,
            js: code.js.clone(),
        };
        if props_resolve_equivalently_all_states(code, &candidate, styles, width, &[id], &moved_props)
            && verify(code, &candidate, &[id])
        {
            *code = candidate;
            fixes.push(format!("Moved inline style on {id} into its CSS rule"));
            accepted_steps.push(step_key);
        }
    }
}

fn is_transparent_color(s: &str) -> bool {
    let t = s.trim();
    t.eq_ignore_ascii_case("transparent")
        || t.eq_ignore_ascii_case("#0000")
        || t.eq_ignore_ascii_case("#00000000")
        || t.eq_ignore_ascii_case("rgba(0, 0, 0, 0)")
        || t.eq_ignore_ascii_case("rgb(0 0 0 / 0)")
}

fn expand_background_shorthand_value(
    raw: &str,
    force_reset: [bool; 8],
) -> Option<Vec<(String, String)>> {
    use lightningcss::properties::{Property, PropertyId};
    use lightningcss::stylesheet::{ParserOptions, PrinterOptions};
    use lightningcss::traits::ToCss as _;
    use lightningcss::values::image::Image;
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.contains("gradient(")
        || lower.contains("!important")
        || lower.contains("var(")
        || lower.contains("env(")
    {
        return None;
    }
    let Property::Background(layers) =
        Property::parse_string(PropertyId::Background, trimmed, ParserOptions::default()).ok()?
    else {
        return None;
    };
    if layers.is_empty() || layers.iter().all(|l| matches!(l.image, Image::None)) {
        return None;
    }
    let mut images = Vec::with_capacity(layers.len());
    let mut positions = Vec::with_capacity(layers.len());
    let mut sizes = Vec::with_capacity(layers.len());
    let mut repeats = Vec::with_capacity(layers.len());
    let mut origins = Vec::with_capacity(layers.len());
    let mut clips = Vec::with_capacity(layers.len());
    let mut attachments = Vec::with_capacity(layers.len());
    for (idx, layer) in layers.iter().enumerate() {
        let color_s = layer.color.to_css_string(PrinterOptions::default()).ok()?;
        if idx + 1 < layers.len() && !is_transparent_color(&color_s) {
            return None;
        }
        images.push(
            layer
                .image
                .to_css_string(PrinterOptions::default())
                .ok()?
                .replace("#0000", "transparent"),
        );
        positions.push(layer.position.to_css_string(PrinterOptions::default()).ok()?);
        sizes.push(layer.size.to_css_string(PrinterOptions::default()).ok()?);
        repeats.push(layer.repeat.to_css_string(PrinterOptions::default()).ok()?);
        origins.push(layer.origin.to_css_string(PrinterOptions::default()).ok()?);
        clips.push(layer.clip.to_css_string(PrinterOptions::default()).ok()?);
        attachments.push(layer.attachment.to_css_string(PrinterOptions::default()).ok()?);
    }
    let raw_color = layers
        .last()?
        .color
        .to_css_string(PrinterOptions::default())
        .ok()?;
    let color_is_initial = is_transparent_color(&raw_color);
    let color_val = if color_is_initial {
        "transparent".to_owned()
    } else {
        raw_color
    };
    let pos_is_initial =
        positions.len() == 1 && matches!(positions[0].as_str(), "0 0" | "0% 0%" | "0px 0px");
    let size_is_initial =
        sizes.len() == 1 && matches!(sizes[0].as_str(), "auto" | "auto auto");
    let repeat_is_initial = repeats.len() == 1 && repeats[0] == "repeat";
    let origin_is_initial = origins.len() == 1 && origins[0] == "padding-box";
    let clip_is_initial = clips.len() == 1 && clips[0] == "border-box";
    let attach_is_initial = attachments.len() == 1 && attachments[0] == "scroll";

    let mut out = Vec::new();
    if !color_is_initial || force_reset[0] {
        out.push(("background-color".to_owned(), color_val));
    }
    out.push(("background-image".to_owned(), images.join(", ")));
    if !pos_is_initial || force_reset[2] {
        let joined = if pos_is_initial {
            "0% 0%".to_owned()
        } else {
            positions.join(", ")
        };
        out.push(("background-position".to_owned(), joined));
    }
    if !size_is_initial || force_reset[3] {
        let joined = if size_is_initial {
            "auto".to_owned()
        } else {
            sizes.join(", ")
        };
        out.push(("background-size".to_owned(), joined));
    }
    if !repeat_is_initial || force_reset[4] {
        out.push(("background-repeat".to_owned(), repeats.join(", ")));
    }
    if !origin_is_initial || force_reset[5] {
        out.push(("background-origin".to_owned(), origins.join(", ")));
    }
    if !clip_is_initial || force_reset[6] {
        out.push(("background-clip".to_owned(), clips.join(", ")));
    }
    if !attach_is_initial || force_reset[7] {
        out.push(("background-attachment".to_owned(), attachments.join(", ")));
    }
    Some(out)
}

fn mark_bg_prop_reset(prop: &str, mask: &mut [bool; 8]) {
    let lower = prop.trim().to_ascii_lowercase();
    if lower == "background" || lower == "all" {
        *mask = [true; 8];
        return;
    }
    for (idx, longhand) in BACKGROUND_LONGHANDS.iter().enumerate() {
        if lower == *longhand {
            mask[idx] = true;
        }
    }
}

fn compute_background_reset_mask(
    doc: &dom_query::Document,
    target_nodes: &HashSet<dom_query::NodeId>,
    ast: &CssDocument,
    target_selector: &str,
    prior_decls_in_block: &[(String, String)],
) -> [bool; 8] {
    let mut mask = [false; 8];
    for (prop, _) in prior_decls_in_block {
        mark_bg_prop_reset(prop, &mut mask);
    }
    for rule in &ast.rules {
        if rule_is_exact_plain_selector(rule, target_selector) {
            continue;
        }
        if !rule_could_match_nodes(doc, target_nodes, rule) {
            continue;
        }
        for decl in &rule.declarations {
            mark_bg_prop_reset(&decl.property, &mut mask);
        }
    }
    mask
}

fn replace_declaration_in_place(
    css: &str,
    block: &CssBlock,
    decl_range: std::ops::Range<usize>,
    replacements: &[(String, String)],
) -> String {
    let body = &css[block.body_start..block.body_end];
    let indent = body[..decl_range.start]
        .rsplit('\n')
        .next()
        .filter(|prefix| prefix.chars().all(|c| c == ' ' || c == '\t'))
        .unwrap_or("");
    let multiline = body.contains('\n');
    let sep = if multiline {
        format!("\n{indent}")
    } else {
        " ".to_owned()
    };
    let joined = replacements
        .iter()
        .map(|(k, v)| format!("{k}: {v};"))
        .collect::<Vec<_>>()
        .join(&sep);
    let mut next_body = body.to_owned();
    next_body.replace_range(decl_range, &joined);
    let mut next_css = css.to_owned();
    next_css.replace_range(block.body_start..block.body_end, &next_body);
    next_css
}

fn expand_background_shorthands_for_touched<F>(
    code: &mut PageCode,
    styles: &ProjectStyles,
    width: f64,
    ids: &[Uuid],
    allowed_steps: Option<&BTreeSet<String>>,
    verify: &mut F,
    fixes: &mut Vec<String>,
    accepted_steps: &mut Vec<String>,
) where
    F: FnMut(&PageCode, &PageCode, &[Uuid]) -> bool + ?Sized,
{
    for &id in ids {
        let step_key = format!("bg:{id}");
        if !step_allowed(allowed_steps, &step_key) {
            continue;
        }
        let doc = dom_query::Document::from(code.html.as_str());
        let sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let matched = doc.select(&sel);
        let [node] = matched.nodes() else {
            continue;
        };
        if node_or_ancestor_locked(node) {
            continue;
        }
        let Some((block, target_selector)) =
            find_single_owner_class_block(&code.html, &code.css, id, Some("background"))
        else {
            continue;
        };
        let body = &code.css[block.body_start..block.body_end];
        let mut bg_entries: Vec<(std::ops::Range<usize>, String, Vec<(String, String)>)> =
            Vec::new();
        let mut prior_decls: Vec<(String, String)> = Vec::new();
        visit_declaration_chunks(body, |name, val_range, decl_range| {
            let val = body[val_range].trim().to_owned();
            if name.eq_ignore_ascii_case("background") {
                bg_entries.push((decl_range, val.clone(), prior_decls.clone()));
            }
            prior_decls.push((name.to_owned(), val));
        });
        if bg_entries.len() != 1 {
            continue;
        }
        let (decl_range, bg_val, decls_before_bg) = bg_entries.remove(0);
        let Some(target_nodes) = element_and_wrapped_child_nodes(&doc, id) else {
            continue;
        };
        let shared_before = SharedPageCode::new(code.clone());
        let ast = shared_before.combined_css_ast();
        let force_reset = compute_background_reset_mask(
            &doc,
            &target_nodes,
            &ast,
            &target_selector,
            &decls_before_bg,
        );
        let Some(expanded) = expand_background_shorthand_value(&bg_val, force_reset) else {
            continue;
        };
        let next_css = replace_declaration_in_place(&code.css, &block, decl_range, &expanded);
        let candidate = PageCode {
            html: code.html.clone(),
            css: next_css,
            js: code.js.clone(),
        };
        let mut check_props = vec!["background-image".to_owned()];
        if !force_reset[0] {
            check_props.push("background-color".to_owned());
        }
        if props_resolve_equivalently_all_states(code, &candidate, styles, width, &[id], &check_props)
            && verify(code, &candidate, &[id])
        {
            *code = candidate;
            fixes.push(format!(
                "Expanded background shorthand into explicit properties on {id}"
            ));
            accepted_steps.push(step_key);
        }
    }
}

fn parse_simple_class_or_state_selector(selector: &str) -> Option<(&str, &str)> {
    let trimmed = selector.trim();
    if let Some(cls) = is_single_simple_class_selector(trimmed) {
        return Some((cls, ""));
    }
    for suffix in [
        ":hover",
        ":focus-visible",
        ":focus",
        ":active",
        ":disabled",
        ":checked",
    ] {
        if let Some(base) = trimmed.strip_suffix(suffix)
            && let Some(cls) = is_single_simple_class_selector(base)
        {
            return Some((cls, suffix));
        }
    }
    None
}

fn text_mentions_ident(text: &str, ident: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = ident.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = text[start..].find(ident) {
        let pos = start + rel;
        let end = pos + needle.len();
        let prev_ok = pos == 0
            || !(bytes[pos - 1].is_ascii_alphanumeric()
                || bytes[pos - 1] == b'-'
                || bytes[pos - 1] == b'_');
        let next_ok = end >= bytes.len()
            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-' || bytes[end] == b'_');
        if prev_ok && next_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn html_mentions_class_in_script_style_or_handlers(html: &str, cls: &str) -> bool {
    let doc = dom_query::Document::from(html);
    for node in doc.select("script, style").nodes() {
        let txt = node.text().to_string();
        if text_mentions_ident(&txt, cls) {
            return true;
        }
    }
    for node in doc.select("*").nodes() {
        for attr in node.attrs() {
            let name = attr.name.local.as_ref().to_ascii_lowercase();
            if name.starts_with("on") && text_mentions_ident(attr.value.as_ref(), cls) {
                return true;
            }
        }
    }
    false
}

fn css_mentions_class_outside_simple_rules(css: &str, cls: &str) -> bool {
    let needle = format!(".{cls}");
    let blocks = scan_blocks(css);
    let mut allowed_spans: Vec<std::ops::Range<usize>> = Vec::new();
    for b in &blocks {
        let header = css[b.header_start..b.header_end].trim();
        if let Some((found_cls, _)) = parse_simple_class_or_state_selector(header)
            && found_cls == cls
        {
            allowed_spans.push(b.header_start..b.header_end);
        }
    }
    let bytes = css.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = css[start..].find(&needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let next_ok = end >= bytes.len()
            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-' || bytes[end] == b'_');
        if next_ok && !allowed_spans.iter().any(|r| r.contains(&pos)) {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn split_shared_ai_classes_for_touched<F>(
    code: &mut PageCode,
    styles: &ProjectStyles,
    width: f64,
    touched: &BTreeSet<Uuid>,
    allowed_steps: Option<&BTreeSet<String>>,
    verify: &mut F,
    fixes: &mut Vec<String>,
    accepted_steps: &mut Vec<String>,
) where
    F: FnMut(&PageCode, &PageCode, &[Uuid]) -> bool + ?Sized,
{
    if touched.len() < 2 || code.html.trim().is_empty() || code.css.trim().is_empty() {
        return;
    }
    let mut candidate_classes: Vec<String> = Vec::new();
    let mut seen_cls = HashSet::new();
    for b in scan_blocks(&code.css) {
        let header = code.css[b.header_start..b.header_end].trim();
        if let Some(cls) = is_single_simple_class_selector(header)
            && seen_cls.insert(cls.to_owned())
        {
            candidate_classes.push(cls.to_owned());
        }
    }
    for cls in candidate_classes {
        let step_key = format!("split:{cls}");
        if !step_allowed(allowed_steps, &step_key) {
            continue;
        }
        if text_mentions_ident(&code.js, &cls)
            || html_mentions_class_in_script_style_or_handlers(&code.html, &cls)
            || css_mentions_class_outside_simple_rules(&code.css, &cls)
        {
            continue;
        }
        let doc = dom_query::Document::from(code.html.as_str());
        let sel = format!(".{cls}");
        let matched = doc.select(&sel);
        let nodes = matched.nodes();
        if nodes.len() < 2 {
            continue;
        }
        let mut target_ids: Vec<(Uuid, String)> = Vec::new();
        let mut all_touched = true;
        for node in nodes {
            if node_or_ancestor_locked(node) {
                all_touched = false;
                break;
            }
            let id = node
                .attr("data-d")
                .or_else(|| node.attr("data-desegnos-id"))
                .and_then(|v| Uuid::parse_str(v.trim()).ok());
            let Some(id) = id else {
                all_touched = false;
                break;
            };
            if !touched.contains(&id) {
                all_touched = false;
                break;
            }
            let classes = node.attr("class").map(|v| v.to_string()).unwrap_or_default();
            target_ids.push((id, classes));
        }
        if !all_touched {
            continue;
        }
        let mut existing_classes: HashSet<String> = HashSet::new();
        for el in doc.select("[class]").nodes() {
            if let Some(c) = el.attr("class") {
                for token in c.split_whitespace() {
                    existing_classes.insert(token.to_owned());
                }
            }
        }
        let mut replacements: Vec<(Uuid, String, String)> = Vec::new();
        let mut counter = 1usize;
        for (id, classes) in target_ids {
            while existing_classes.contains(&format!("{cls}-{counter}"))
                || code.css.contains(&format!(".{cls}-{counter}"))
            {
                counter += 1;
            }
            let unique_cls = format!("{cls}-{counter}");
            existing_classes.insert(unique_cls.clone());
            counter += 1;
            let joined_classes = classes
                .split_whitespace()
                .map(|tok| if tok == cls { unique_cls.as_str() } else { tok })
                .collect::<Vec<_>>()
                .join(" ");
            replacements.push((id, unique_cls, joined_classes));
        }
        let mut next_html = code.html.clone();
        let mut html_ok = true;
        for (id, _, new_class_attr) in &replacements {
            match crate::code_index::patch_layer_attributes(
                &next_html,
                *id,
                &[("class", Some(new_class_attr.as_str()))],
            ) {
                Ok(updated) => next_html = updated,
                Err(_) => {
                    html_ok = false;
                    break;
                }
            }
        }
        if !html_ok {
            continue;
        }
        let blocks = scan_blocks(&code.css);
        let matching_blocks: Vec<(&CssBlock, String)> = blocks
            .iter()
            .filter_map(|b| {
                let header = code.css[b.header_start..b.header_end].trim();
                let (found_cls, suffix) = parse_simple_class_or_state_selector(header)?;
                if found_cls == cls {
                    Some((b, suffix.to_owned()))
                } else {
                    None
                }
            })
            .collect();
        if matching_blocks.is_empty() {
            continue;
        }
        let mut split_props = Vec::new();
        let mut next_css = code.css.clone();
        for (b, suffix) in matching_blocks.into_iter().rev() {
            let body = &code.css[b.body_start..b.body_end];
            for (k, _) in parse_declarations(body) {
                if !split_props.contains(&k) {
                    split_props.push(k);
                }
            }
            let expanded_rules = replacements
                .iter()
                .map(|(_, unique_cls, _)| format!(".{unique_cls}{suffix} {{{body}}}"))
                .collect::<Vec<_>>()
                .join("\n");
            next_css.replace_range(b.header_start..b.block_end, &expanded_rules);
        }
        let affected_ids: Vec<Uuid> = replacements.iter().map(|(id, _, _)| *id).collect();
        let candidate = PageCode {
            html: next_html,
            css: next_css,
            js: code.js.clone(),
        };
        if props_resolve_equivalently_all_states(
            code,
            &candidate,
            styles,
            width,
            &affected_ids,
            &split_props,
        ) && verify(code, &candidate, &affected_ids)
        {
            *code = candidate;
            fixes.push(format!(
                "Split shared class .{cls} into per-element rules ({})",
                replacements
                    .iter()
                    .map(|(_, u, _)| format!(".{u}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            accepted_steps.push(step_key);
        }
    }
}

fn is_plain_id_selector_for(header: &str, id_str: &str) -> bool {
    let trimmed = header.trim();
    if trimmed.contains(":not(") || trimmed.contains(':') || trimmed.contains('>') || trimmed.contains(' ') {
        return false;
    }
    let d1 = format!(r#"[data-d="{id_str}"]"#);
    let d2 = format!(r#"[data-desegnos-id="{id_str}"]"#);
    trimmed == d1
        || trimmed == d2
        || trimmed
            .split(',')
            .all(|arm| {
                let a = arm.trim();
                a == d1 || a == d2
            })
}

fn block_preceded_by_marker(css: &str, header_start: usize) -> bool {
    let prefix = css[..header_start].trim_end();
    prefix.ends_with("*/")
        && prefix.rfind("/*").is_some_and(|start| {
            let comment = &prefix[start..];
            comment.contains("desegnos-")
        })
}

fn merge_duplicate_data_d_into_single_owner_class<F>(
    code: &mut PageCode,
    styles: &ProjectStyles,
    width: f64,
    ids: &[Uuid],
    allowed_steps: Option<&BTreeSet<String>>,
    verify: &mut F,
    fixes: &mut Vec<String>,
    accepted_steps: &mut Vec<String>,
) where
    F: FnMut(&PageCode, &PageCode, &[Uuid]) -> bool + ?Sized,
{
    for &id in ids {
        let step_key = format!("merge:{id}");
        if !step_allowed(allowed_steps, &step_key) {
            continue;
        }
        let doc = dom_query::Document::from(code.html.as_str());
        let sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let matched = doc.select(&sel);
        let [node] = matched.nodes() else {
            continue;
        };
        if node_or_ancestor_locked(node) {
            continue;
        }
        let id_str = id.to_string();
        let Some((_, target_selector)) =
            find_single_owner_class_block(&code.html, &code.css, id, None)
        else {
            continue;
        };
        let blocks = scan_blocks(&code.css);
        let id_blocks: Vec<CssBlock> = blocks
            .into_iter()
            .filter(|b| {
                let header = code.css[b.header_start..b.header_end].trim();
                is_plain_id_selector_for(header, &id_str)
                    && !block_preceded_by_marker(&code.css, b.header_start)
            })
            .collect();
        if id_blocks.is_empty() {
            continue;
        }
        let mut all_decls: Vec<(String, String)> = Vec::new();
        let mut has_important = false;
        for b in &id_blocks {
            let decls = parse_declarations(&code.css[b.body_start..b.body_end]);
            for (k, v) in decls {
                if v.to_ascii_lowercase().contains("!important") {
                    has_important = true;
                }
                all_decls.push((k, v));
            }
        }
        if all_decls.is_empty() || has_important {
            continue;
        }
        let Some(target_nodes) = element_and_wrapped_child_nodes(&doc, id) else {
            continue;
        };
        let shared_before = SharedPageCode::new(code.clone());
        let ast = shared_before.combined_css_ast();
        let has_conflicting_other_rule = ast.rules.iter().any(|rule| {
            if !rule_could_match_nodes(&doc, &target_nodes, rule) {
                return false;
            }
            let is_target_cls = rule_is_exact_plain_selector(rule, &target_selector);
            let is_plain_id = !rule.has_responsive_condition()
                && rule.layer_rank.is_none()
                && !rule.has_scopes()
                && rule.selectors.iter().all(|arm| {
                    arm.states.is_empty()
                        && arm.negated_states.is_empty()
                        && !arm.has_non_base_pseudo
                        && !arm.has_negated_dynamic
                        && is_plain_id_selector_for(&arm.full_selector, &id_str)
                });
            if is_target_cls || is_plain_id {
                return false;
            }
            rule.declarations.iter().any(|d| {
                all_decls
                    .iter()
                    .any(|(prop, _)| props_conflict(prop, &d.property))
            })
        });
        if has_conflicting_other_rule || html_has_inline_style_tag(&code.html) {
            continue;
        }
        let mut next_css = code.css.clone();
        for b in id_blocks.into_iter().rev() {
            let mut end = b.block_end;
            if next_css[end..].starts_with("\r\n") {
                end += 2;
            } else if next_css[end..].starts_with('\n') {
                end += 1;
            }
            next_css.replace_range(b.header_start..end, "");
        }
        let mut moved_props = Vec::new();
        for (prop, val) in &all_decls {
            if let Some((block, _)) =
                find_single_owner_class_block(&code.html, &next_css, id, Some(prop))
            {
                next_css = patch_block_declaration(&next_css, &block, prop, Some(val), false);
                moved_props.push(prop.clone());
            }
        }
        let candidate = PageCode {
            html: code.html.clone(),
            css: next_css,
            js: code.js.clone(),
        };
        if props_resolve_equivalently_all_states(code, &candidate, styles, width, &[id], &moved_props)
            && verify(code, &candidate, &[id])
        {
            *code = candidate;
            fixes.push(format!(
                "Merged duplicate [data-d=\"{id}\"] declarations into its single-owner class rule"
            ));
            accepted_steps.push(step_key);
        }
    }
}

pub fn normalize_ai_code_for_sidebar(
    code: &PageCode,
    styles: &ProjectStyles,
    width: f64,
    touched_ids: Option<&BTreeSet<Uuid>>,
) -> AiCssNormalizeReport {
    normalize_ai_code_for_sidebar_with_verifier(
        code,
        styles,
        width,
        touched_ids,
        None,
        |_, _, _| true,
    )
}

pub fn normalize_ai_code_for_sidebar_with_verifier<F>(
    code: &PageCode,
    styles: &ProjectStyles,
    width: f64,
    touched_ids: Option<&BTreeSet<Uuid>>,
    allowed_steps: Option<&BTreeSet<String>>,
    mut verify: F,
) -> AiCssNormalizeReport
where
    F: FnMut(&PageCode, &PageCode, &[Uuid]) -> bool,
{
    let ids = collect_element_ids(&code.html, touched_ids);
    if ids.is_empty() {
        return AiCssNormalizeReport {
            code: code.clone(),
            fixes: Vec::new(),
            accepted_steps: Vec::new(),
        };
    }

    // Fast pure-Rust CascadeLens planning pass across all 4 phases.
    let mut planned_code = code.clone();
    let mut planned_fixes = Vec::new();
    let mut planned_steps = Vec::new();
    let mut planned_affected = Vec::new();
    let mut planned_affected_seen = BTreeSet::new();
    {
        let mut record_only = |_: &PageCode, _: &PageCode, affected: &[Uuid]| -> bool {
            for &id in affected {
                if planned_affected_seen.insert(id) {
                    planned_affected.push(id);
                }
            }
            true
        };
        if let Some(touched) = touched_ids {
            split_shared_ai_classes_for_touched(
                &mut planned_code,
                styles,
                width,
                touched,
                allowed_steps,
                &mut record_only,
                &mut planned_fixes,
                &mut planned_steps,
            );
        }
        fold_inline_styles_for_touched(
            &mut planned_code,
            styles,
            width,
            &ids,
            allowed_steps,
            &mut record_only,
            &mut planned_fixes,
            &mut planned_steps,
        );
        expand_background_shorthands_for_touched(
            &mut planned_code,
            styles,
            width,
            &ids,
            allowed_steps,
            &mut record_only,
            &mut planned_fixes,
            &mut planned_steps,
        );
        merge_duplicate_data_d_into_single_owner_class(
            &mut planned_code,
            styles,
            width,
            &ids,
            allowed_steps,
            &mut record_only,
            &mut planned_fixes,
            &mut planned_steps,
        );
    }

    if planned_steps.is_empty() || planned_code == *code {
        return AiCssNormalizeReport {
            code: code.clone(),
            fixes: Vec::new(),
            accepted_steps: Vec::new(),
        };
    }

    if planned_steps.len() == 1 {
        return if verify(code, &planned_code, &planned_affected) {
            AiCssNormalizeReport {
                code: planned_code,
                fixes: planned_fixes,
                accepted_steps: planned_steps,
            }
        } else {
            AiCssNormalizeReport {
                code: code.clone(),
                fixes: Vec::new(),
                accepted_steps: Vec::new(),
            }
        };
    }

    // Coalesce all CascadeLens-approved steps into a single browser verification pass.
    if verify(code, &planned_code, &planned_affected) {
        return AiCssNormalizeReport {
            code: planned_code,
            fixes: planned_fixes,
            accepted_steps: planned_steps,
        };
    }

    // Fallback when the coalesced batch disagreed with the verifier: isolate per phase
    // (coalescing each phase first, then drilling down per-step only inside a rejected phase).
    let mut next = code.clone();
    let mut fixes = Vec::new();
    let mut accepted_steps = Vec::new();

    macro_rules! run_phase_with_fallback {
        ($phase_fn:expr) => {{
            let phase_base = next.clone();
            let mut phase_candidate = phase_base.clone();
            let mut phase_fixes = Vec::new();
            let mut phase_steps = Vec::new();
            let mut phase_affected = Vec::new();
            let mut phase_seen = BTreeSet::new();
            {
                let mut record = |_: &PageCode, _: &PageCode, affected: &[Uuid]| -> bool {
                    for &id in affected {
                        if phase_seen.insert(id) {
                            phase_affected.push(id);
                        }
                    }
                    true
                };
                ($phase_fn)(
                    &mut phase_candidate,
                    &mut record,
                    &mut phase_fixes,
                    &mut phase_steps,
                );
            }
            if !phase_steps.is_empty() && phase_candidate != phase_base {
                if phase_steps.len() == 1 {
                    if verify(&phase_base, &phase_candidate, &phase_affected) {
                        next = phase_candidate;
                        fixes.extend(phase_fixes);
                        accepted_steps.extend(phase_steps);
                    }
                } else if verify(&phase_base, &phase_candidate, &phase_affected) {
                    next = phase_candidate;
                    fixes.extend(phase_fixes);
                    accepted_steps.extend(phase_steps);
                } else {
                    ($phase_fn)(&mut next, &mut verify, &mut fixes, &mut accepted_steps);
                }
            }
        }};
    }

    if let Some(touched) = touched_ids {
        run_phase_with_fallback!(
            |target: &mut PageCode,
             v: &mut dyn FnMut(&PageCode, &PageCode, &[Uuid]) -> bool,
             fx: &mut Vec<String>,
             st: &mut Vec<String>| {
                split_shared_ai_classes_for_touched(
                    target,
                    styles,
                    width,
                    touched,
                    allowed_steps,
                    v,
                    fx,
                    st,
                );
            }
        );
    }
    run_phase_with_fallback!(
        |target: &mut PageCode,
         v: &mut dyn FnMut(&PageCode, &PageCode, &[Uuid]) -> bool,
         fx: &mut Vec<String>,
         st: &mut Vec<String>| {
            fold_inline_styles_for_touched(target, styles, width, &ids, allowed_steps, v, fx, st);
        }
    );
    run_phase_with_fallback!(
        |target: &mut PageCode,
         v: &mut dyn FnMut(&PageCode, &PageCode, &[Uuid]) -> bool,
         fx: &mut Vec<String>,
         st: &mut Vec<String>| {
            expand_background_shorthands_for_touched(
                target,
                styles,
                width,
                &ids,
                allowed_steps,
                v,
                fx,
                st,
            );
        }
    );
    run_phase_with_fallback!(
        |target: &mut PageCode,
         v: &mut dyn FnMut(&PageCode, &PageCode, &[Uuid]) -> bool,
         fx: &mut Vec<String>,
         st: &mut Vec<String>| {
            merge_duplicate_data_d_into_single_owner_class(
                target,
                styles,
                width,
                &ids,
                allowed_steps,
                v,
                fx,
                st,
            );
        }
    );

    AiCssNormalizeReport {
        code: next,
        fixes,
        accepted_steps,
    }
}

pub fn touched_element_ids_between(
    before: &PageCode,
    after: &PageCode,
    allowed: Option<&BTreeSet<Uuid>>,
) -> BTreeSet<Uuid> {
    let mut touched = BTreeSet::new();
    let before_doc = dom_query::Document::from(before.html.as_str());
    let after_doc = dom_query::Document::from(after.html.as_str());
    let mut before_tags: BTreeMap<Uuid, String> = BTreeMap::new();
    for node in before_doc.select("[data-d], [data-desegnos-id]").nodes() {
        if !crate::layer_index::is_layer_node(node) {
            continue;
        }
        let id = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(v.trim()).ok());
        if let Some(id) = id {
            let sig = format!(
                "{}|{}|{}",
                node.node_name().unwrap_or_default(),
                node.attr("class").unwrap_or_default(),
                node.attr("style").unwrap_or_default()
            );
            before_tags.insert(id, sig);
        }
    }
    let before_blocks: HashSet<String> = scan_blocks(&before.css)
        .into_iter()
        .map(|b| before.css[b.header_start..b.block_end].trim().to_owned())
        .collect();
    fn collect_changed_selectors(css: &str, before_blocks: &HashSet<String>, out: &mut Vec<String>) {
        for b in scan_blocks(css) {
            let full = css[b.header_start..b.block_end].trim();
            if !before_blocks.contains(full) {
                let header = css[b.header_start..b.header_end].trim();
                let lower = header.to_ascii_lowercase();
                if !header.starts_with('@') {
                    out.push(header.to_owned());
                } else if lower.starts_with("@media")
                    || lower.starts_with("@container")
                    || lower.starts_with("@supports")
                    || lower.starts_with("@layer")
                    || lower.starts_with("@scope")
                {
                    let body = &css[b.body_start..b.block_end.saturating_sub(1)];
                    collect_changed_selectors(body, before_blocks, out);
                }
            }
        }
    }
    let mut changed_selectors = Vec::new();
    collect_changed_selectors(&after.css, &before_blocks, &mut changed_selectors);
    let mut css_matched_nodes = HashSet::new();
    for sel in &changed_selectors {
        if let Some(matched) = after_doc.try_select(sel) {
            for node in matched.nodes() {
                css_matched_nodes.insert(node.id);
            }
        } else if let Some((cls, _)) = parse_simple_class_or_state_selector(sel)
            && let Some(matched) = after_doc.try_select(&format!(".{cls}"))
        {
            for node in matched.nodes() {
                css_matched_nodes.insert(node.id);
            }
        }
    }
    for node in after_doc.select("[data-d], [data-desegnos-id]").nodes() {
        if !crate::layer_index::is_layer_node(node) {
            continue;
        }
        let id = node
            .attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(v.trim()).ok());
        let Some(id) = id else {
            continue;
        };
        if let Some(set) = allowed {
            let in_allowed_subtree = set.contains(&id)
                || node.ancestors_it(None).any(|anc| {
                    anc.attr("data-d")
                        .or_else(|| anc.attr("data-desegnos-id"))
                        .and_then(|v| Uuid::parse_str(v.trim()).ok())
                        .is_some_and(|aid| set.contains(&aid))
                });
            if !in_allowed_subtree {
                continue;
            }
        }
        let sig = format!(
            "{}|{}|{}",
            node.node_name().unwrap_or_default(),
            node.attr("class").unwrap_or_default(),
            node.attr("style").unwrap_or_default()
        );
        let html_changed = before_tags.get(&id).is_none_or(|prev| prev != &sig);
        if html_changed || css_matched_nodes.contains(&node.id) {
            touched.insert(id);
        }
    }
    touched
}

pub fn audit_sidebar_editability(
    code: &SharedPageCode,
    styles: &ProjectStyles,
    width: f64,
    touched_ids: Option<&BTreeSet<Uuid>>,
) -> Vec<SidebarEditabilityIssue> {
    let ids = collect_element_ids(&code.html, touched_ids);
    if ids.is_empty() {
        return Vec::new();
    }
    let lens = CascadeLens::from_shared(code, width).with_project_styles(styles);
    let doc = dom_query::Document::from(code.html.as_str());
    let mut issues = Vec::new();
    for id in ids {
        let sel = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let matched = doc.select(&sel);
        let Some(node) = matched.nodes().first() else {
            continue;
        };
        if let Some(style_attr) = node.attr("style") {
            let trimmed = style_attr.trim();
            if !trimmed.is_empty()
                && !without_single_literal_inline_hide(trimmed)
                    .is_some_and(|rest| rest.trim().is_empty())
            {
                issues.push(SidebarEditabilityIssue {
                    element_id: id,
                    property: "style".into(),
                    reason: "Inline style attribute overrides stylesheet rules in Properties.".into(),
                    fix_hint: "Move declarations from style=\"...\" into this element's own .class-name CSS rule.".into(),
                });
            }
        }
        if let Some(bg_img) = lens.get(id, CascadeState::Default, "background-image")
            && crate::elements::extract_css_dot_pattern_color_for_background(
                &bg_img.raw_value,
                &bg_img.resolved_value,
            )
            .is_some()
            && crate::elements::plan_css_dot_pattern_edit_for_element(
                code,
                id,
                &bg_img.raw_value,
                &bg_img.resolved_value,
                "#000000",
            )
            .is_none()
        {
            issues.push(SidebarEditabilityIssue {
                element_id: id,
                property: "background-image".into(),
                reason: "Dot-pattern background falls back to 'Authored CSS' in Properties.".into(),
                fix_hint: "Write background-image: radial-gradient(circle, <color> calc(<r> * var(--desegnos-unit)), transparent calc(<r> * var(--desegnos-unit))) directly instead of an opaque var(...) shorthand.".into(),
            });
        }
        if let Some(bg_raw) = lens.get(id, CascadeState::Default, "background") {
            let raw_t = bg_raw.raw_value.trim().to_ascii_lowercase();
            if raw_t.starts_with("var(")
                && !raw_t.contains("--colour-")
                && !raw_t.contains("--token-")
            {
                issues.push(SidebarEditabilityIssue {
                    element_id: id,
                    property: "background".into(),
                    reason: "Whole-shorthand background: var(...) hides Fill controls behind 'Authored CSS'.".into(),
                    fix_hint: "Split into explicit background-color and background-image declarations using project-level var(--colour-*) tokens or concrete values.".into(),
                });
            }
        }
        let border_sides = crate::authored_geometry::resolve_border_sides_from_cascade(&lens, id);
        if let Some(bad_style) = border_sides.iter().find_map(|side| {
            let st = side.style.as_deref().unwrap_or_default().trim().to_ascii_lowercase();
            if side.width.unwrap_or(0.0) > 0.0
                && !st.is_empty()
                && !matches!(st.as_str(), "none" | "hidden" | "solid" | "dashed" | "dotted")
            {
                Some(st)
            } else {
                None
            }
        }) {
            issues.push(SidebarEditabilityIssue {
                element_id: id,
                property: "border-style".into(),
                reason: format!("Border style '{bad_style}' falls back to 'Authored CSS' in Properties."),
                fix_hint: "Use solid, dashed, or dotted for border-style so Stroke is editable in Properties.".into(),
            });
        }
        if let Some(icon_own) = crate::document_vector::document_icon_ownership(code, id)
            && (icon_own.stroke || icon_own.width)
        {
            issues.push(SidebarEditabilityIssue {
                element_id: id,
                property: "stroke".into(),
                reason: "Authored CSS overrides SVG icon stroke/stroke-width and locks Properties Stroke to 'Authored CSS'.".into(),
                fix_hint: "Set stroke/stroke-width via SVG attributes or currentColor/color on the icon element instead of CSS stroke overrides.".into(),
            });
        }
    }
    issues
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureDataDHooksReport {
    pub html: String,
    pub assigned_ids: Vec<Uuid>,
}

struct ScannedTagNode {
    tag: String,
    class: String,
    open_start: usize,
    insert_pos: usize,
    parent: Option<usize>,
    children: Vec<usize>,
    data_d: Option<Uuid>,
    data_d_val_span: Option<(usize, usize)>,
    legacy_id: Option<Uuid>,
    is_page_root: bool,
    is_tint_defs: bool,
    locked: bool,
    has_direct_text: bool,
}

fn deterministic_data_d_uuid(
    seed: Uuid,
    dom_path: &str,
    tag: &str,
    class: &str,
    used: &BTreeSet<Uuid>,
) -> Uuid {
    use sha2::{Digest, Sha256};
    let mut salt = 0u64;
    loop {
        let mut hasher = Sha256::new();
        hasher.update(seed.as_bytes());
        hasher.update(b"|");
        hasher.update(dom_path.as_bytes());
        hasher.update(b"|");
        hasher.update(tag.as_bytes());
        hasher.update(b"|");
        hasher.update(class.as_bytes());
        hasher.update(b"|");
        hasher.update(salt.to_le_bytes());
        let digest = hasher.finalize();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let candidate = Uuid::from_bytes(bytes);
        if !used.contains(&candidate) {
            return candidate;
        }
        salt = salt.saturating_add(1);
    }
}

fn is_html_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text_tag(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "textarea" | "title" | "xmp")
}

fn find_closing_raw_tag(html: &str, from: usize, tag: &str) -> usize {
    let bytes = html.as_bytes();
    let needle = format!("</{tag}");
    let mut pos = from;
    while pos + needle.len() <= bytes.len() {
        if html[pos..pos + needle.len()].eq_ignore_ascii_case(&needle) {
            let mut end = pos + needle.len();
            while end < bytes.len() && bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b'>' {
                return end + 1;
            }
        }
        pos += 1;
    }
    bytes.len()
}

struct ParsedOpeningAttrs {
    class: String,
    data_d: Option<Uuid>,
    data_d_val_span: Option<(usize, usize)>,
    legacy_id: Option<Uuid>,
    locked: bool,
    is_tint_defs: bool,
}

fn parse_opening_tag_attrs(raw: &str, raw_offset: usize) -> ParsedOpeningAttrs {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut class = String::new();
    let mut data_d = None;
    let mut data_d_val_span = None;
    let mut legacy_id = None;
    let mut locked = false;
    let mut is_tint_defs = false;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let name = raw[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let val = raw[val_start..i].to_owned();
                let span = (raw_offset + val_start, raw_offset + i);
                if i < bytes.len() {
                    i += 1;
                }
                Some((val, span))
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                Some((
                    raw[val_start..i].to_owned(),
                    (raw_offset + val_start, raw_offset + i),
                ))
            }
        } else {
            None
        };
        match name.as_str() {
            "class" => {
                if let Some((v, _)) = value {
                    class = v;
                }
            }
            "data-d" => {
                if let Some((v, span)) = value.as_ref()
                    && let Ok(id) = Uuid::parse_str(v.trim())
                {
                    data_d = Some(id);
                    data_d_val_span = Some(*span);
                }
            }
            "data-desegnos-id" => {
                if let Some((v, _)) = value.as_ref()
                    && let Ok(id) = Uuid::parse_str(v.trim())
                {
                    legacy_id = Some(id);
                }
            }
            "data-d-locked" | "data-desegnos-editor-lock" => {
                locked = !matches!(value.as_ref().map(|(v, _)| v.trim()), Some("false" | "0"));
            }
            "data-desegnos-tint-defs" | "data-d-vector-clip" => {
                is_tint_defs = true;
            }
            _ => {}
        }
    }
    ParsedOpeningAttrs {
        class,
        data_d,
        data_d_val_span,
        legacy_id,
        locked,
        is_tint_defs,
    }
}

fn scan_html_tag_tree(html: &str) -> Vec<ScannedTagNode> {
    let bytes = html.as_bytes();
    let mut nodes: Vec<ScannedTagNode> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let text_start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            if !html[text_start..i].trim().is_empty()
                && let Some(&top) = stack.last()
            {
                nodes[top].has_direct_text = true;
            }
            continue;
        }
        if html[i..].starts_with("<!--") {
            i = html[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |rel| i + 4 + rel + 3);
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j] != b'>' {
                j += 1;
            }
            i = (j + 1).min(bytes.len());
            continue;
        }
        if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let name_start = j;
            while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                j += 1;
            }
            let close_tag = html[name_start..j].to_ascii_lowercase();
            while j < bytes.len() && bytes[j] != b'>' {
                j += 1;
            }
            i = (j + 1).min(bytes.len());
            if let Some(pos) = stack.iter().rposition(|&idx| nodes[idx].tag == close_tag) {
                stack.truncate(pos);
            }
            continue;
        }
        let mut j = i + 1;
        if j >= bytes.len() || !bytes[j].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let name_start = j;
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b':')
        {
            j += 1;
        }
        let tag = html[name_start..j].to_ascii_lowercase();
        let attrs_start = j;
        let mut quote: Option<u8> = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let mut self_closing = false;
        let mut insert_pos = j;
        let mut k = j;
        while k > attrs_start && bytes[k - 1].is_ascii_whitespace() {
            k -= 1;
        }
        if k > attrs_start && bytes[k - 1] == b'/' {
            self_closing = true;
            insert_pos = k - 1;
        }
        let ParsedOpeningAttrs {
            class,
            data_d,
            data_d_val_span,
            legacy_id,
            locked,
            is_tint_defs,
        } = parse_opening_tag_attrs(&html[attrs_start..insert_pos], attrs_start);
        let is_page_root = class
            .split_ascii_whitespace()
            .any(|tok| tok == "desegnos-page" || tok == "desegnos-viewport");
        let parent = stack.last().copied();
        let idx = nodes.len();
        nodes.push(ScannedTagNode {
            tag: tag.clone(),
            class,
            open_start: i,
            insert_pos,
            parent,
            children: Vec::new(),
            data_d,
            data_d_val_span,
            legacy_id,
            is_page_root,
            is_tint_defs,
            locked,
            has_direct_text: false,
        });
        if let Some(p) = parent {
            nodes[p].children.push(idx);
        }
        i = j + 1;
        if is_raw_text_tag(&tag) && !self_closing {
            i = find_closing_raw_tag(html, i, &tag);
        } else if !self_closing && !is_html_void_tag(&tag) {
            stack.push(idx);
        }
    }
    nodes
}

fn is_block_structural_tag(tag: &str) -> bool {
    matches!(
        tag,
        "div"
            | "section"
            | "header"
            | "footer"
            | "nav"
            | "main"
            | "article"
            | "aside"
            | "ul"
            | "ol"
            | "li"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "form"
            | "figure"
            | "figcaption"
            | "blockquote"
            | "p"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "dl"
            | "dt"
            | "dd"
            | "details"
            | "fieldset"
            | "hr"
            | "pre"
            | "address"
            | "hgroup"
            | "search"
            | "dialog"
    )
}

fn is_rich_inline_formatting_tag(tag: &str) -> bool {
    matches!(
        tag,
        "strong"
            | "b"
            | "em"
            | "i"
            | "u"
            | "s"
            | "del"
            | "ins"
            | "small"
            | "sub"
            | "sup"
            | "mark"
            | "code"
            | "abbr"
            | "cite"
            | "q"
            | "time"
            | "kbd"
            | "var"
            | "samp"
            | "dfn"
            | "bdi"
            | "bdo"
            | "ruby"
            | "rt"
            | "rp"
            | "data"
    )
}

pub fn deterministic_code_draft_hook_seed(
    project_id: Uuid,
    page_id: Uuid,
    size_id: Uuid,
    html: &str,
) -> Uuid {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"desegnos-code-draft-hook-seed|");
    hasher.update(project_id.as_bytes());
    hasher.update(page_id.as_bytes());
    hasher.update(size_id.as_bytes());
    hasher.update((html.len() as u64).to_le_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

pub fn stamp_code_draft_data_d_hooks(
    before_html: &str,
    after_html: &str,
    seed: Uuid,
) -> EnsureDataDHooksReport {
    if before_html == after_html || after_html.trim().is_empty() {
        return EnsureDataDHooksReport {
            html: after_html.to_owned(),
            assigned_ids: Vec::new(),
        };
    }
    let before_bytes = before_html.as_bytes();
    let after_bytes = after_html.as_bytes();
    let min_len = before_bytes.len().min(after_bytes.len());
    let mut prefix = 0usize;
    while prefix < min_len && before_bytes[prefix] == after_bytes[prefix] {
        prefix += 1;
    }
    let max_suffix = before_bytes
        .len()
        .saturating_sub(prefix)
        .min(after_bytes.len().saturating_sub(prefix));
    let mut suffix = 0usize;
    while suffix < max_suffix
        && before_bytes[before_bytes.len() - 1 - suffix]
            == after_bytes[after_bytes.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let raw_start = prefix;
    let raw_end = after_bytes.len().saturating_sub(suffix);
    if raw_start >= raw_end {
        return EnsureDataDHooksReport {
            html: after_html.to_owned(),
            assigned_ids: Vec::new(),
        };
    }
    let mut edit_start = raw_start;
    while edit_start > 0 && after_bytes[edit_start - 1] != b'>' && after_bytes[edit_start] != b'<' {
        edit_start -= 1;
        if after_bytes[edit_start] == b'<' {
            break;
        }
    }
    let mut edit_end = raw_end;
    while edit_end < after_bytes.len() && after_bytes[edit_end] != b'<' {
        if edit_end > 0 && after_bytes[edit_end - 1] == b'>' {
            break;
        }
        edit_end += 1;
    }
    ensure_generated_data_d_hooks_inner(after_html, None, seed, Some((edit_start, edit_end)))
}

pub fn resolve_hooked_id_at_body_path(html: &str, body_path: &[usize]) -> Option<Uuid> {
    if html.trim().is_empty() || body_path.is_empty() || body_path.len() > 64 {
        return None;
    }
    let doc = dom_query::Document::from(html);
    let body = doc.select("body").nodes().first().copied()?;
    let mut current = body;
    for (depth, &step) in body_path.iter().enumerate() {
        let children: Vec<_> = current
            .children_it(false)
            .filter(|node| {
                node.is_element()
                    && (depth > 0
                        || (!node.has_attr("data-desegnos-tint-defs")
                            && !node.has_attr("data-d-vector-clip")))
            })
            .collect();
        current = *children.get(step)?;
    }
    let mut cursor = Some(current);
    while let Some(node) = cursor {
        if node.id == body.id || !node.is_element() {
            break;
        }
        let is_page_root = node.attr("class").is_some_and(|cls| {
            cls.split_ascii_whitespace()
                .any(|tok| tok == "desegnos-page" || tok == "desegnos-viewport")
        });
        if !is_page_root
            && !node.has_attr("data-desegnos-tint-defs")
            && !node.has_attr("data-d-vector-clip")
            && let Some(id) = crate::layer_index::layer_hook(&node).ok().flatten()
        {
            return Some(id);
        }
        cursor = node.parent();
    }
    None
}

pub fn ensure_generated_data_d_hooks(
    html: &str,
    allowed_elements: Option<&BTreeSet<Uuid>>,
    seed: Uuid,
) -> EnsureDataDHooksReport {
    ensure_generated_data_d_hooks_inner(html, allowed_elements, seed, None)
}

pub fn ensure_project_document_data_d_hooks(project: &crate::Project) -> Option<crate::Project> {
    let mut updated: Option<crate::Project> = None;
    for (page_idx, page) in project.pages.iter().enumerate() {
        for (size_idx, layout) in page.sizes.iter().enumerate() {
            let Some(code) = layout.document_source() else {
                continue;
            };
            if code.html.trim().is_empty() {
                continue;
            }
            let seed =
                deterministic_code_draft_hook_seed(project.id, page.id, layout.id, &code.html);
            let stamped = ensure_generated_data_d_hooks(&code.html, None, seed);
            if stamped.assigned_ids.is_empty() || stamped.html == code.html {
                continue;
            }
            let Ok(next_shared) = crate::SharedPageCode::new(crate::PageCode {
                html: stamped.html,
                css: code.css.clone(),
                js: code.js.clone(),
            })
            .with_editor_metadata(
                code.logical_groups().clone(),
                code.private_layer_metadata().clone(),
            )
            .and_then(|shared| shared.with_dormant_layers(code.dormant_layers().clone())) else {
                continue;
            };
            if next_shared.layer_index().is_err() {
                continue;
            }
            let target = updated.get_or_insert_with(|| project.clone());
            if target.pages[page_idx].sizes[size_idx]
                .try_replace_file_code(Some(next_shared))
                .is_err()
            {
                return None;
            }
        }
    }
    updated
}

fn ensure_generated_data_d_hooks_inner(
    html: &str,
    allowed_elements: Option<&BTreeSet<Uuid>>,
    seed: Uuid,
    changed_byte_window: Option<(usize, usize)>,
) -> EnsureDataDHooksReport {
    if html.trim().is_empty() {
        return EnsureDataDHooksReport {
            html: html.to_owned(),
            assigned_ids: Vec::new(),
        };
    }
    let nodes = scan_html_tag_tree(html);
    if nodes.is_empty() {
        return EnsureDataDHooksReport {
            html: html.to_owned(),
            assigned_ids: Vec::new(),
        };
    }
    let has_body = nodes.iter().any(|n| n.tag == "body");
    let mut subtree_has_text = vec![false; nodes.len()];
    let mut subtree_has_block = vec![false; nodes.len()];
    for idx in (0..nodes.len()).rev() {
        subtree_has_text[idx] = nodes[idx].has_direct_text
            || nodes[idx].children.iter().any(|&ch| {
                !matches!(nodes[ch].tag.as_str(), "svg" | "script" | "style" | "template")
                    && subtree_has_text[ch]
            });
        subtree_has_block[idx] = nodes[idx]
            .children
            .iter()
            .any(|&ch| is_block_structural_tag(&nodes[ch].tag) || subtree_has_block[ch]);
    }

    let mut used_ids = BTreeSet::new();
    for n in &nodes {
        if let Some(id) = n.data_d {
            used_ids.insert(id);
        }
        if let Some(id) = n.legacy_id {
            used_ids.insert(id);
        }
    }

    let mut effective_hooked: Vec<Option<Uuid>> = nodes
        .iter()
        .map(|n| {
            if n.is_page_root || n.is_tint_defs {
                None
            } else {
                n.data_d.or(n.legacy_id)
            }
        })
        .collect();
    let mut is_wrapped_control_child = vec![false; nodes.len()];
    let mut seen_data_d = BTreeSet::new();
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut assigned_ids: Vec<Uuid> = Vec::new();

    let node_dom_path = |idx: usize| -> String {
        let mut path_parts = Vec::new();
        let mut cursor = Some(idx);
        while let Some(c) = cursor {
            if let Some(p) = nodes[c].parent {
                let pos = nodes[p]
                    .children
                    .iter()
                    .position(|&ch| ch == c)
                    .unwrap_or(0);
                path_parts.push(pos.to_string());
                cursor = Some(p);
            } else {
                path_parts.push(c.to_string());
                break;
            }
        }
        path_parts.reverse();
        path_parts.join("/")
    };

    for (idx, node) in nodes.iter().enumerate() {
        let in_changed_window = changed_byte_window.is_none_or(|(win_start, win_end)| {
            node.insert_pos >= win_start && node.open_start < win_end
        });
        if let Some(existing_id) = node.data_d {
            if !seen_data_d.insert(existing_id)
                && changed_byte_window.is_some()
                && in_changed_window
                && !node.locked
                && let Some((val_start, val_end)) = node.data_d_val_span
            {
                let dom_path = node_dom_path(idx);
                let fresh =
                    deterministic_data_d_uuid(seed, &dom_path, &node.tag, &node.class, &used_ids);
                used_ids.insert(fresh);
                seen_data_d.insert(fresh);
                effective_hooked[idx] = Some(fresh);
                edits.push((val_start..val_end, fresh.to_string()));
                assigned_ids.push(fresh);
            }
            continue;
        }
        if node.is_page_root || node.is_tint_defs || node.locked {
            continue;
        }
        if matches!(
            node.tag.as_str(),
            "html"
                | "head"
                | "body"
                | "title"
                | "meta"
                | "link"
                | "style"
                | "script"
                | "noscript"
                | "template"
                | "base"
                | "br"
                | "wbr"
                | "source"
                | "track"
                | "option"
                | "optgroup"
                | "area"
                | "col"
                | "colgroup"
                | "param"
                | "datalist"
        ) {
            continue;
        }
        let mut inside_body = !has_body;
        let mut skip_ancestor = false;
        let mut in_allowed = allowed_elements.is_none();
        let mut nearest_owner_ancestor: Option<usize> = None;
        let mut cur = node.parent;
        while let Some(p_idx) = cur {
            let anc = &nodes[p_idx];
            if anc.tag == "body" {
                inside_body = true;
            }
            if anc.locked
                || anc.is_tint_defs
                || matches!(
                    anc.tag.as_str(),
                    "head"
                        | "script"
                        | "style"
                        | "noscript"
                        | "template"
                        | "svg"
                        | "select"
                        | "datalist"
                        | "colgroup"
                )
            {
                skip_ancestor = true;
                break;
            }
            if let Some(allowed) = allowed_elements
                && effective_hooked[p_idx].is_some_and(|id| allowed.contains(&id))
            {
                in_allowed = true;
            }
            if nearest_owner_ancestor.is_none()
                && !anc.is_page_root
                && (effective_hooked[p_idx].is_some() || is_wrapped_control_child[p_idx])
            {
                nearest_owner_ancestor = Some(p_idx);
            }
            cur = anc.parent;
        }
        if !inside_body || skip_ancestor || !in_allowed {
            continue;
        }
        if let Some(p_idx) = node.parent {
            let parent = &nodes[p_idx];
            let parent_hooked = !parent.is_page_root && effective_hooked[p_idx].is_some();
            if parent_hooked {
                let semantic_wrapped = matches!(
                    node.tag.as_str(),
                    "button"
                        | "a"
                        | "input"
                        | "textarea"
                        | "select"
                        | "img"
                        | "svg"
                        | "video"
                        | "audio"
                        | "iframe"
                        | "picture"
                );
                if semantic_wrapped
                    && ((parent.children.len() == 1
                        && !parent.has_direct_text
                        && matches!(parent.tag.as_str(), "div" | "span"))
                        || (parent.tag == "label" && node.tag == "input"))
                {
                    is_wrapped_control_child[idx] = true;
                    continue;
                }
            }
        }
        if let Some(owner_idx) = nearest_owner_ancestor {
            let anc = &nodes[owner_idx];
            let atomic_interactive_owner = anc.tag == "button"
                || anc.tag == "summary"
                || (anc.tag == "a" && !subtree_has_block[owner_idx]);
            if atomic_interactive_owner {
                continue;
            }
            let prose_block_owner = matches!(
                anc.tag.as_str(),
                "p" | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "blockquote"
                    | "figcaption"
                    | "dt"
                    | "dd"
                    | "label"
                    | "th"
                    | "td"
                    | "caption"
            ) && !subtree_has_block[owner_idx];
            if prose_block_owner {
                if is_rich_inline_formatting_tag(&node.tag) {
                    continue;
                }
                if matches!(node.tag.as_str(), "span" | "a") && subtree_has_text[idx] {
                    continue;
                }
            }
            let direct_prose_container = matches!(anc.tag.as_str(), "div" | "span" | "li")
                && anc.has_direct_text
                && !subtree_has_block[owner_idx];
            if direct_prose_container
                && (is_rich_inline_formatting_tag(&node.tag)
                    || matches!(node.tag.as_str(), "span" | "a"))
            {
                continue;
            }
        }
        if !in_changed_window {
            continue;
        }

        let dom_path = node_dom_path(idx);
        let id = node.legacy_id.unwrap_or_else(|| {
            deterministic_data_d_uuid(seed, &dom_path, &node.tag, &node.class, &used_ids)
        });
        used_ids.insert(id);
        seen_data_d.insert(id);
        effective_hooked[idx] = Some(id);
        edits.push((node.insert_pos..node.insert_pos, format!(" data-d=\"{id}\"")));
        assigned_ids.push(id);
    }

    if edits.is_empty() {
        return EnsureDataDHooksReport {
            html: html.to_owned(),
            assigned_ids,
        };
    }
    edits.sort_by_key(|(range, _)| range.start);
    let mut out = html.to_owned();
    for (range, replacement) in edits.into_iter().rev() {
        out.replace_range(range, &replacement);
    }
    EnsureDataDHooksReport {
        html: out,
        assigned_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cascade::CascadeWriter;

    #[test]
    fn dot_grid_with_desegnos_unit_is_editable_and_updates_single_owner_rule_in_place() {
        let id = Uuid::new_v4();
        let html = format!(
            r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="dot-grid" data-d="{id}" data-desegnos-id="{id}"></div></main></div>"#
        );
        let css = r#".desegnos-page {
  --desegnos-unit: 1px;
}
.dot-grid {
  position: absolute;
  left: calc(0 * var(--desegnos-unit));
  top: calc(0 * var(--desegnos-unit));
  width: calc(1440 * var(--desegnos-unit));
  height: calc(900 * var(--desegnos-unit));
  background-color: transparent;
  background-image: radial-gradient(
    circle,
    rgba(255, 255, 255, 1) calc(1.5 * var(--desegnos-unit)),
    transparent calc(1.5 * var(--desegnos-unit))
  );
  background-size: calc(64 * var(--desegnos-unit)) calc(64 * var(--desegnos-unit));
  background-position: 0 0;
  pointer-events: none;
  --desegnos-initial-display: block;
}
"#;
        let code = SharedPageCode::new(PageCode {
            html: html.clone(),
            css: css.to_owned(),
            js: String::new(),
        });
        let styles = ProjectStyles::default();
        let lens = CascadeLens::from_shared(&code, 1440.0).with_project_styles(&styles);
        let decl = lens
            .get(id, CascadeState::Default, "background-image")
            .expect("dot-grid background-image");
        assert_eq!(
            crate::elements::extract_css_dot_pattern_color_for_background(
                &decl.raw_value,
                &decl.resolved_value,
            )
            .as_deref(),
            Some("#ffffff")
        );
        let (prop, next_val) = crate::elements::plan_css_dot_pattern_edit_for_element(
            &code,
            id,
            &decl.raw_value,
            &decl.resolved_value,
            "#fb923c",
        )
        .expect("dot-grid with var(--desegnos-unit) must be editable in Properties");
        assert_eq!(prop, "background-image");
        assert!(next_val.contains("#fb923c"));
        assert!(next_val.contains("var(--desegnos-unit)"));

        let mut page = PageCode {
            html,
            css: css.to_owned(),
            js: String::new(),
        };
        let mut changes = BTreeMap::new();
        changes.insert("opacity".into(), Some("0.42".into()));
        changes.insert(prop, Some(next_val));
        CascadeWriter::apply_inspector_declarations(&mut page, id, 1440.0, changes).unwrap();
        assert!(
            !page.css.contains(&format!(r#"[data-d="{id}"]"#)),
            "single-owner .dot-grid must be edited in place without appending [data-d]:\n{}",
            page.css
        );
        assert!(page.css.contains("opacity: 0.42;"));
        assert!(page.css.contains("#fb923c"));

        let cleared = CascadeWriter::remove_or_suppress_property(
            &page.html,
            &page.css,
            id,
            1440.0,
            CascadeState::Default,
            "opacity",
            "1",
        );
        assert!(cleared.verified);
        assert!(!cleared.css.contains("opacity:"));
        assert!(!cleared.css.contains(&format!(r#"[data-d="{id}"]"#)));

        let audit = audit_sidebar_editability(&code, &styles, 1440.0, Some(&BTreeSet::from([id])));
        assert!(audit.is_empty(), "expected clean audit, got {audit:?}");
    }

    #[test]
    fn normalizer_splits_shared_ai_classes_folds_inline_styles_and_expands_background() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="card" data-d="{a}" data-desegnos-id="{a}" style="opacity: 0.8">A</div><div class="card" data-d="{b}" data-desegnos-id="{b}">B</div></main></div>"#
            ),
            css: ".desegnos-page { --desegnos-unit: 1px; }\n.card {\n  background: #112233 radial-gradient(circle, #ffffff 2px, transparent 2px) 0 0 / 16px 16px;\n}\n".into(),
            js: String::new(),
        };
        let styles = ProjectStyles::default();
        let touched = BTreeSet::from([a, b]);
        let report = normalize_ai_code_for_sidebar(&code, &styles, 1440.0, Some(&touched));
        assert!(!report.fixes.is_empty());
        assert!(report.code.html.contains(r#"class="card-1""#));
        assert!(report.code.html.contains(r#"class="card-2""#));
        assert!(!report.code.html.contains("style=\"opacity: 0.8\""));
        assert!(report.code.css.contains(".card-1 {"));
        assert!(report.code.css.contains(".card-2 {"));
        assert!(
            report.code.css.contains("background-color:"),
            "expected expanded background-color in:\n{}\nfixes: {:?}",
            report.code.css,
            report.fixes
        );
        assert!(report.code.css.contains("background-image:"));
        assert!(report.code.css.contains("opacity: 0.8;"));

        let shared = SharedPageCode::new(report.code);
        let issues = audit_sidebar_editability(&shared, &styles, 1440.0, Some(&touched));
        assert!(issues.is_empty(), "normalized AI code should pass audit: {issues:?}");
    }

    #[test]
    fn des355_normalizer_retains_inline_style_when_hover_rule_sets_same_property() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="tile" data-d="{a}" data-desegnos-id="{a}" style="opacity:0.75">A</div><div class="tile" data-d="{b}" data-desegnos-id="{b}">B</div></main></div>"#
            ),
            css: ".tile { background-color: #223344; }\n.tile:hover { opacity: 0.5; }\n".into(),
            js: String::new(),
        };
        let styles = ProjectStyles::default();
        let touched = BTreeSet::from([a, b]);
        let report = normalize_ai_code_for_sidebar(&code, &styles, 1440.0, Some(&touched));
        assert!(
            report.code.html.contains(r#"style="opacity:0.75""#),
            "inline style beating :hover must be preserved intact:\n{}",
            report.code.html
        );
        let before_shared = SharedPageCode::new(code);
        let after_shared = SharedPageCode::new(report.code);
        let before_lens = CascadeLens::from_shared(&before_shared, 1440.0);
        let after_lens = CascadeLens::from_shared(&after_shared, 1440.0);
        assert_eq!(
            before_lens.get(a, CascadeState::Hover, "opacity").map(|d| d.resolved_value),
            after_lens.get(a, CascadeState::Hover, "opacity").map(|d| d.resolved_value),
        );
        assert_eq!(
            after_lens.get(a, CascadeState::Default, "opacity").map(|d| d.resolved_value).as_deref(),
            Some("0.75"),
        );
        assert_eq!(
            after_lens.get(b, CascadeState::Hover, "opacity").map(|d| d.resolved_value).as_deref(),
            Some("0.5"),
        );
    }

    #[test]
    fn des355_background_expansion_preserves_clip_origin_and_resets_prior_longhands() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="accent" data-d="{a}" data-desegnos-id="{a}">A</div><div class="plain" data-d="{b}" data-desegnos-id="{b}">B</div><div class="after-size" data-d="{c}" data-desegnos-id="{c}">C</div></main></div>"#
            ),
            css: ".accent {\n  background: #ffeeaa linear-gradient(90deg, #ff0000, #0000ff) padding-box content-box;\n}\n.plain {\n  background-size: 42px 42px;\n  background-position: center;\n  background-repeat: no-repeat;\n  background: #ffeeaa linear-gradient(90deg, #ff0000, #0000ff);\n}\n.after-size {\n  background: #ffeeaa linear-gradient(90deg, #ff0000, #0000ff);\n  background-size: 42px 42px;\n}\n".into(),
            js: String::new(),
        };
        let styles = ProjectStyles::default();
        let touched = BTreeSet::from([a, b, c]);
        let report = normalize_ai_code_for_sidebar(&code, &styles, 1440.0, Some(&touched));
        assert!(
            report.code.css.contains("background-clip: content-box;"),
            "must preserve background-clip: content-box:\n{}",
            report.code.css
        );
        let after_shared = SharedPageCode::new(report.code.clone());
        let after_lens = CascadeLens::from_shared(&after_shared, 1440.0);
        assert_eq!(
            after_lens.get(a, CascadeState::Default, "background-clip").map(|d| d.resolved_value).as_deref(),
            Some("content-box"),
        );
        assert_eq!(
            after_lens.get(b, CascadeState::Default, "background-size").map(|d| d.resolved_value).as_deref(),
            Some("auto"),
        );
        assert_eq!(
            after_lens.get(b, CascadeState::Default, "background-repeat").map(|d| d.resolved_value).as_deref(),
            Some("repeat"),
        );
        assert_eq!(
            after_lens.get(c, CascadeState::Default, "background-size").map(|d| d.resolved_value).as_deref(),
            Some("42px 42px"),
        );
    }

    #[test]
    fn des355_normalizer_respects_verifier_rejection_and_js_class_guards() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="js-card" data-d="{a}" data-desegnos-id="{a}">A</div><div class="js-card" data-d="{b}" data-desegnos-id="{b}">B</div></main></div>"#
            ),
            css: ".js-card { background: #112233 linear-gradient(90deg, #ff0000, #0000ff); }\n".into(),
            js: "document.querySelectorAll('.js-card').forEach(el => el.dataset.ready = '1');".into(),
        };
        let styles = ProjectStyles::default();
        let touched = BTreeSet::from([a, b]);
        let report = normalize_ai_code_for_sidebar(&code, &styles, 1440.0, Some(&touched));
        assert!(
            report.code.html.contains(r#"class="js-card""#),
            "JS-referenced shared class must not be split"
        );
        let rejected = normalize_ai_code_for_sidebar_with_verifier(
            &PageCode {
                html: format!(
                    r#"<div class="desegnos-viewport"><main class="desegnos-page"><div class="solo" data-d="{a}" data-desegnos-id="{a}" style="opacity: 0.7">A</div></main></div>"#
                ),
                css: ".solo { background: #112233 linear-gradient(90deg, #ff0000, #0000ff); }\n".into(),
                js: String::new(),
            },
            &styles,
            1440.0,
            Some(&BTreeSet::from([a])),
            None,
            |_, _, _| false,
        );
        assert!(rejected.fixes.is_empty());
        assert!(rejected.accepted_steps.is_empty());
        assert!(rejected.code.html.contains(r#"style="opacity: 0.7""#));
    }

    #[test]
    fn des381_ensure_generated_data_d_hooks_stamps_decorative_spans_preserves_wrapped_controls_rich_inline_locks_and_element_scope() {
        let seed = Uuid::from_u128(0x3810_0001);
        let hero_id = Uuid::from_u128(0x3810_0002);
        let btn_wrap_id = Uuid::from_u128(0x3810_0003);
        let locked_id = Uuid::from_u128(0x3810_0004);
        let text_id = Uuid::from_u128(0x3810_0005);
        let outside_id = Uuid::from_u128(0x3810_0006);
        let html = format!(
            r#"<!doctype html><html><head><style>.a{{}}</style></head><body><div class="desegnos-viewport"><main class="desegnos-page" data-desegnos-id="{seed}">
<section data-d="{hero_id}" class="callout-tools">
  <div class="callout-tools-meta"><span class="callout-tools-line"></span><span class="callout-tools-kicker">Section 01</span></div>
  <div data-d="{btn_wrap_id}"><button type="button">Run</button></div>
  <p data-d="{text_id}">Hello <span class="accent">world</span><br/>line two</p>
  <svg viewBox="0 0 10 10"><rect width="10" height="10"/></svg>
</section>
<div data-d="{locked_id}" data-d-locked="true"><div class="locked-child">Stay</div></div>
<div data-d="{outside_id}"><div class="outside-child">Outside</div></div>
</main></div></body></html>"#
        );

        let full = ensure_generated_data_d_hooks(&html, None, seed);
        let full_repeat = ensure_generated_data_d_hooks(&html, None, seed);
        assert_eq!(full.html, full_repeat.html, "generated data-d UUIDs must be deterministic");
        assert!(full.assigned_ids.len() >= 4);

        let doc = desegnos_core_doc_index(&full.html);
        assert!(
            full.html.contains(r#"class="callout-tools-meta" data-d=""#),
            "meta container must receive data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"class="callout-tools-line" data-d=""#),
            "empty decorative span must receive data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"class="callout-tools-kicker" data-d=""#),
            "sibling span inside non-text container must receive data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<button type="button">Run</button>"#),
            "sole wrapped semantic control must stay unwrapped: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<span class="accent">world</span>"#),
            "rich inline span inside text run must not get data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<br/>"#),
            "line break must not get data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<rect width="10" height="10"/>"#),
            "SVG child primitives must not get data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<svg viewBox="0 0 10 10" data-d=""#),
            "root svg must receive data-d: {}",
            full.html
        );
        assert!(
            full.html.contains(r#"<div class="locked-child">Stay</div>"#),
            "locked subtree descendants must not be mutated: {}",
            full.html
        );
        assert!(doc > 4);

        let allowed = BTreeSet::from([hero_id]);
        let scoped = ensure_generated_data_d_hooks(&html, Some(&allowed), seed);
        assert!(
            scoped.html.contains(r#"class="callout-tools-line" data-d=""#),
            "descendant inside allowed element scope must be stamped"
        );
        assert!(
            scoped.html.contains(r#"<div class="outside-child">Outside</div>"#),
            "descendant outside allowed element scope must not be touched"
        );
    }

    #[test]
    fn des381_newly_generated_unhooked_prose_and_icon_buttons_stay_editable() {
        let seed = Uuid::from_u128(0x3810_9999);
        let raw_html = r#"<main class="desegnos-page">
<section class="hero">
  <h1><span class="muted">Build</span> <span class="accent">faster</span> with <strong>Desegnos</strong></h1>
  <p>Read our <a href="/docs">documentation</a> today.</p>
  <label class="opt"><input type="checkbox"> Remember me</label>
  <button class="cta"><svg viewBox="0 0 16 16"><path d="M0 0h16v16z"/></svg><span>Get started</span></button>
  <div class="btn-wrap"><button type="button">Wrapped CTA</button></div>
  <div class="callout-tools-meta"><span class="callout-tools-line"></span><span class="callout-tools-kicker">Section 01</span></div>
</section>
</main>"#;
        let stamped = ensure_generated_data_d_hooks(raw_html, None, seed);
        let index = crate::layer_index::LayerIndex::parse(&stamped.html).expect("valid LayerIndex");

        assert!(
            stamped.html.contains(r#"<span class="muted">Build</span>"#),
            "multi-span h1 phrasing spans must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<span class="accent">faster</span>"#),
            "multi-span h1 phrasing spans must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<strong>Desegnos</strong>"#),
            "strong inside newly stamped h1 must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<a href="/docs">documentation</a>"#),
            "inline link inside newly stamped p must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<input type="checkbox">"#),
            "wrapped input inside newly stamped label must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<svg viewBox="0 0 16 16"><path d="M0 0h16v16z"/></svg><span>Get started</span>"#),
            "icon+label inside newly stamped button must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"<button type="button">Wrapped CTA</button>"#),
            "sole button inside newly stamped wrapper div must stay unhooked: {}",
            stamped.html
        );
        assert!(
            stamped.html.contains(r#"class="callout-tools-line" data-d=""#),
            "decorative span inside non-prose container must still get data-d: {}",
            stamped.html
        );

        let h1_id = *index
            .document_order()
            .iter()
            .find(|&&id| index.get(id).is_some_and(|e| e.tag == "h1"))
            .expect("h1 layer");
        assert!(
            crate::rich_inline_source(&stamped.html, h1_id).is_some(),
            "h1 with inline spans/strong must remain rich-inline editable"
        );
        let p_id = *index
            .document_order()
            .iter()
            .find(|&&id| index.get(id).is_some_and(|e| e.tag == "p"))
            .expect("p layer");
        assert!(
            crate::rich_inline_source(&stamped.html, p_id).is_some(),
            "p with inline link must remain rich-inline editable"
        );
        let btn_id = *index
            .document_order()
            .iter()
            .find(|&&id| index.get(id).is_some_and(|e| e.tag == "button"))
            .expect("button layer");
        assert_eq!(
            crate::authored_editable_text(&stamped.html, btn_id, true),
            crate::AuthoredTextStatus::Editable("Get started".into()),
            "icon+label button must keep Properties Text editable"
        );
    }

    #[test]
    fn des397_publish_code_drafts_stamps_new_html_and_deduplicates_pasted_hooks() {
        let mut project = crate::Project::new(
            "CodeHooks".into(),
            crate::Viewport { width: 1440, height: 900 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let existing_id = Uuid::from_u128(0x3970_0001);
        let before_html = format!(
            r#"<div class="desegnos-viewport"><main class="desegnos-page"><section data-d="{existing_id}" class="card"><h3>Card 1</h3></section></main></div>"#
        );
        // Ensure existing h3 has its own hook first so only new paste/typed elements are tested
        let before_stamped = ensure_generated_data_d_hooks(&before_html, None, existing_id).html;
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: before_stamped.clone(),
                css: ".card { padding: 24px; }".into(),
                js: String::new(),
            }
            .into(),
        ));

        let user_edited = before_stamped.replace(
            "</main>",
            &format!(
                r#"<section data-d="{existing_id}" class="card"><h3>Card 1 Copy</h3></section><section class="team"><h2>Our Team</h2><button class="join"><svg viewBox="0 0 12 12"><circle cx="6" cy="6" r="5"/></svg><span>Join us</span></button></section></main>"#
            ),
        );
        let applied = project
            .apply(
                project.revision,
                crate::Command::PublishCodeDrafts {
                    layouts: vec![crate::LayoutCodeDraft {
                        page_id,
                        size_id,
                        html: Some(crate::CodeDraft {
                            expected: before_stamped,
                            text: user_edited,
                        }),
                        css: None,
                        js: None,
                    }],
                },
            )
            .expect("PublishCodeDrafts should stamp new hooks and deduplicate pasted hook");
        let after_code = applied.pages[0].sizes[0].document_source().unwrap();
        let index = after_code.layer_index().expect("LayerIndex must parse cleanly");
        assert!(index.get(existing_id).is_some(), "original card keeps its data-d");
        let h2_exists = index
            .document_order()
            .iter()
            .any(|&id| index.get(id).is_some_and(|e| e.tag == "h2" && e.text == "Our Team"));
        let button_exists = index
            .document_order()
            .iter()
            .any(|&id| index.get(id).is_some_and(|e| e.tag == "button" && e.text == "Join us"));
        assert!(h2_exists, "newly typed <h2> in Code drawer must get data-d");
        assert!(button_exists, "newly typed <button> in Code drawer must get data-d");
    }

    #[test]
    fn des380_multiline_text_sets_pre_line_roundtrips_br_and_refuses_locked_whitespace() {
        let mut project = crate::Project::new(
            "MultilineText".into(),
            crate::Viewport { width: 1440, height: 900 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let h1_id = Uuid::from_u128(0x3800_0001);
        let br_id = Uuid::from_u128(0x3800_0002);
        let wrap_btn_id = Uuid::from_u128(0x3800_0003);
        let locked_ws_id = Uuid::from_u128(0x3800_0004);
        let initial = PageCode {
            html: format!(
                r#"<div class="desegnos-viewport"><main class="desegnos-page">
<h1 data-d="{h1_id}" class="hero-title">Single line</h1>
<h2 data-d="{br_id}" class="sub-title">Welcome<br>Home</h2>
<div data-d="{wrap_btn_id}" class="cta-wrap"><button class="cta-btn">Click me</button></div>
<p data-d="{locked_ws_id}" class="locked-ws">No wrap</p>
</main></div>"#
            ),
            css: r#".hero-title { font-size: 48px; }
.cta-btn { white-space: nowrap; }
p.locked-ws, [data-d] { }
@layer force {
  .locked-ws { white-space: nowrap !important; }
}
.locked-ws { white-space: nowrap !important; }
"#
            .into(),
            js: String::new(),
        };
        project.pages[0].sizes[0].replace_file_code(Some(initial.into()));

        // 1. On-canvas <br> leaf remains editable in Properties Text as "Welcome\nHome"
        let code0 = project.pages[0].sizes[0].document_source().unwrap();
        assert_eq!(
            crate::authored_editable_text(&code0.html, br_id, true),
            crate::AuthoredTextStatus::Editable("Welcome\nHome".into())
        );

        // Editing <br>-backed heading in Properties preserves <br> line breaks cleanly
        let project = project
            .apply(
                project.revision,
                crate::Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: br_id,
                        size_id: Some(size_id),
                        text: Some("Welcome\nFriends\n2027".into()),
                        ..Default::default()
                    }],
                },
            )
            .expect("edit <br> heading");
        let code1 = project.pages[0].sizes[0].document_source().unwrap();
        assert!(
            code1.html.contains("Welcome<br>Friends<br>2027"),
            "expected <br> preservation: {}",
            code1.html
        );
        assert_eq!(
            crate::authored_editable_text(&code1.html, br_id, true),
            crate::AuthoredTextStatus::Editable("Welcome\nFriends\n2027".into())
        );

        // 2. Plain authored <h1> with default white-space: normal gets white-space: pre-line on multiline commit
        let project = project
            .apply(
                project.revision,
                crate::Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: h1_id,
                        size_id: Some(size_id),
                        text: Some("First line\nSecond line".into()),
                        ..Default::default()
                    }],
                },
            )
            .expect("commit multiline h1");
        let code2 = project.pages[0].sizes[0].document_source().unwrap();
        let lens2 = CascadeLens::for_project(&project, code2, 1440.0);
        assert_eq!(
            lens2
                .get(h1_id, CascadeState::Default, "white-space")
                .map(|d| d.resolved_value),
            Some("pre-line".into()),
            "expected white-space: pre-line on authored h1, css:\n{}",
            code2.css
        );

        // 3. Wrapped <div data-d><button class="cta-btn"> overrides child white-space: nowrap -> pre-line
        let project = project
            .apply(
                project.revision,
                crate::Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: wrap_btn_id,
                        size_id: Some(size_id),
                        text: Some("Line A\nLine B".into()),
                        ..Default::default()
                    }],
                },
            )
            .expect("commit multiline wrapped button");
        let code3 = project.pages[0].sizes[0].document_source().unwrap();
        let lens3 = CascadeLens::for_project(&project, code3, 1440.0);
        assert_eq!(
            lens3
                .get(wrap_btn_id, CascadeState::Default, "white-space")
                .map(|d| d.resolved_value),
            Some("pre-line".into()),
            "wrapped button must resolve white-space: pre-line, css:\n{}",
            code3.css
        );
    }

    fn desegnos_core_doc_index(html: &str) -> usize {
        crate::layer_index::LayerIndex::parse(html)
            .map(|idx| idx.document_order().len())
            .unwrap_or(0)
    }

    #[test]
    fn des400_coalesced_normalizer_verifies_multi_section_page_in_one_pass_and_isolates_single_rejected_step() {
        let page_id = Uuid::from_u128(0x4000_0000);
        let nav1 = Uuid::from_u128(0x4000_0001);
        let nav2 = Uuid::from_u128(0x4000_0002);
        let nav3 = Uuid::from_u128(0x4000_0003);
        let card1 = Uuid::from_u128(0x4000_0011);
        let card2 = Uuid::from_u128(0x4000_0012);
        let card3 = Uuid::from_u128(0x4000_0013);
        let foot1 = Uuid::from_u128(0x4000_0021);
        let foot2 = Uuid::from_u128(0x4000_0022);

        let before = PageCode {
            html: format!(
                r#"<!doctype html><html><body><div class="desegnos-viewport"><main class="desegnos-page" data-desegnos-id="{page_id}"></main></div></body></html>"#
            ),
            css: ".desegnos-page { position: relative; width: 1440px; height: 900px; }\n".into(),
            js: String::new(),
        };
        let after = PageCode {
            html: format!(
                concat!(
                    "<!doctype html><html><body><div class=\"desegnos-viewport\">",
                    "<main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\">",
                    "<nav><a class=\"nav-link\" href=\"#cards\" data-d=\"{nav1}\">Cards</a>",
                    "<a class=\"nav-link\" href=\"#visit\" data-d=\"{nav2}\">Visit</a>",
                    "<a class=\"nav-link\" href=\"/about\" data-d=\"{nav3}\">About</a></nav>",
                    "<section id=\"cards\">",
                    "<article class=\"card\" data-d=\"{card1}\" style=\"opacity: 0.92\">Card 1</article>",
                    "<article class=\"card\" data-d=\"{card2}\" style=\"border-radius: 18px\">Card 2</article>",
                    "<article class=\"card\" data-d=\"{card3}\">Card 3</article>",
                    "</section>",
                    "<footer id=\"visit\">",
                    "<a class=\"footer-link\" href=\"#top\" data-d=\"{foot1}\">Top</a>",
                    "<a class=\"footer-link\" href=\"/privacy\" data-d=\"{foot2}\">Privacy</a>",
                    "</footer>",
                    "</main></div></body></html>"
                ),
                page_id = page_id,
                nav1 = nav1,
                nav2 = nav2,
                nav3 = nav3,
                card1 = card1,
                card2 = card2,
                card3 = card3,
                foot1 = foot1,
                foot2 = foot2,
            ),
            css: concat!(
                ".desegnos-page { position: relative; width: 1440px; min-height: 2600px; }\n",
                ".nav-link { color: #e2e8f0; text-decoration: none; }\n",
                ".nav-link:hover { color: #38bdf8; }\n",
                ".card { padding: 24px; background: #0f172a linear-gradient(135deg, #1e293b, #0f172a); }\n",
                ".card:focus-visible { outline: 2px solid #38bdf8; }\n",
                ".footer-link { color: #94a3b8; }\n"
            )
            .into(),
            js: String::new(),
        };

        let touched = touched_element_ids_between(&before, &after, None);
        assert!(
            !touched.contains(&page_id),
            "structural main.desegnos-page must never be included in touched_element_ids_between"
        );
        assert_eq!(touched.len(), 8);

        // 1. All valid steps (3 class splits + 2 inline folds + 3 background expansions = 8 steps)
        //    must coalesce into a SINGLE verifier call (`verify_calls == 1`).
        let styles = ProjectStyles::default();
        let mut verify_calls = 0usize;
        let report = normalize_ai_code_for_sidebar_with_verifier(
            &after,
            &styles,
            1440.0,
            Some(&touched),
            None,
            |_, _, affected| {
                verify_calls += 1;
                assert!(!affected.is_empty());
                true
            },
        );
        assert_eq!(
            verify_calls, 1,
            "multi-step page normalization must coalesce into 1 browser parity verification, got {verify_calls}"
        );
        assert_eq!(report.accepted_steps.len(), 8, "expected 8 accepted steps: {:?}", report.accepted_steps);
        assert!(report.code.css.contains(".nav-link-1"));
        assert!(report.code.css.contains(".card-1"));
        assert!(report.code.css.contains(".footer-link-1"));
        assert!(report.code.css.contains("opacity: 0.92;"));
        assert!(report.code.css.contains("background-image:"));

        // 2. If the verifier rejects ONE specific step (`opacity: 0.92;` fold on card1),
        //    fallback isolates and drops ONLY that step while preserving every other split/fold/bg step!
        let partial = normalize_ai_code_for_sidebar_with_verifier(
            &after,
            &styles,
            1440.0,
            Some(&touched),
            None,
            |_, candidate, _| !candidate.css.contains("opacity: 0.92;"),
        );
        assert!(
            partial.code.html.contains("style=\"opacity: 0.92\""),
            "rejected fold step must leave card1 inline style untouched"
        );
        assert!(
            partial.code.css.contains("border-radius: 18px;"),
            "sibling valid fold step on card2 must still succeed"
        );
        assert!(
            partial.code.css.contains(".card-1") && partial.code.css.contains("background-image:"),
            "valid split and background expansion phases must still succeed"
        );
    }
}
