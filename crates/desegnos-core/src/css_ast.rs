
use crate::page_code::{patch_managed_css, read_managed_css};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::media_query::{
    MediaCondition, MediaFeatureComparison, MediaFeatureId, MediaFeatureName, MediaFeatureValue,
    MediaList, MediaQuery, MediaType, Operator, Qualifier, QueryFeature,
};
use lightningcss::properties::custom::{CustomPropertyName, TokenList, TokenOrValue};
use lightningcss::properties::{Property, PropertyId};
use lightningcss::rules::container::{ContainerCondition, ContainerSizeFeatureId};
use lightningcss::rules::supports::SupportsCondition;
use lightningcss::rules::CssRule;
use lightningcss::selector::{Component, PseudoClass, PseudoElement, Selector, SelectorList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleAttribute, StyleSheet};
use lightningcss::traits::ToCss;
use lightningcss::values::length::LengthValue;
use parcel_selectors::attr::{AttrSelectorOperator, ParsedAttrSelectorOperation};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const HIGH_SPECIFICITY_SELECTOR_SUFFIX: &str = ":not(#_):not(#_):not(#_)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InteractionState {
    Hover,
    Focus,
    FocusVisible,
    Active,
    Disabled,
    Checked,
}

impl InteractionState {
    pub fn from_str_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hover" | ":hover" => Some(Self::Hover),
            "focus" | ":focus" => Some(Self::Focus),
            "focus-visible" | ":focus-visible" => Some(Self::FocusVisible),
            "active" | ":active" => Some(Self::Active),
            "disabled" | ":disabled" | "[aria-disabled=\"true\"]" | "[aria-disabled='true']" => {
                Some(Self::Disabled)
            }
            "checked" | ":checked" | "[aria-checked=\"true\"]" | "[aria-checked='true']" => {
                Some(Self::Checked)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CssDeclaration {
    pub property: String,
    pub value: String,
    pub important: bool,
}

pub type Specificity = (u32, u32, u32);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CssSelectorArm {
    pub full_selector: String,
    pub base_selector: String,
    pub specificity: Specificity,
    pub is_root: bool,
    pub states: Vec<InteractionState>,
    pub negated_states: Vec<InteractionState>,
    pub has_non_base_pseudo: bool,
    pub has_negated_dynamic: bool,
    pub inspector_visual_id: Option<Uuid>,
    pub placement_id: Option<Uuid>,
    pub state_placement_id: Option<Uuid>,
    pub inspector_layer_suffix_match: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaTypeKind {
    All,
    Screen,
    Print,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tri {
    True,
    False,
    Unknown,
}

impl Tri {
    fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    fn or(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone)]
enum MediaQueryNode {
    Always(bool),
    Single {
        negated: bool,
        media_type: MediaTypeKind,
        condition: Option<MediaCondNode>,
    },
    Any(Vec<MediaQueryNode>),
    Container { name: Option<String>, condition: MediaCondNode },
}

#[derive(Debug, Clone)]
enum MediaCondNode {
    WidthRange { op: MediaFeatureComparison, px: f64 },
    WidthInterval { start_op: MediaFeatureComparison, start_px: f64, end_op: MediaFeatureComparison, end_px: f64 },
    Feature { name: String, value: String },
    Not(Box<MediaCondNode>),
    Operation { op: Operator, items: Vec<MediaCondNode> },
    Unknown,
    Unsupported,
}

impl MediaCondNode {
    fn supported(&self) -> bool {
        match self {
            Self::Unsupported => false,
            Self::Not(inner) => inner.supported(),
            Self::Operation { items, .. } => items.iter().all(Self::supported),
            _ => true,
        }
    }

    fn eval_tri(&self, viewport_width_px: f64, env: &[(&str, &str)]) -> Tri {
        match self {
            Self::WidthRange { op, px } => {
                if compare_width(viewport_width_px, *op, *px) {
                    Tri::True
                } else {
                    Tri::False
                }
            }
            Self::WidthInterval { start_op, start_px, end_op, end_px } => {
                if compare_width(*start_px, *start_op, viewport_width_px)
                    && compare_width(viewport_width_px, *end_op, *end_px)
                {
                    Tri::True
                } else {
                    Tri::False
                }
            }
            Self::Feature { name, value } => {
                if let Some((_, env_val)) = env.iter().find(|(k, _)| *k == name.as_str()) {
                    if *env_val == value.as_str() {
                        Tri::True
                    } else {
                        Tri::False
                    }
                } else {
                    Tri::Unknown
                }
            }
            Self::Not(inner) => inner.eval_tri(viewport_width_px, env).not(),
            Self::Operation { op, items } => match op {
                Operator::And => items
                    .iter()
                    .fold(Tri::True, |acc, item| acc.and(item.eval_tri(viewport_width_px, env))),
                Operator::Or => items
                    .iter()
                    .fold(Tri::False, |acc, item| acc.or(item.eval_tri(viewport_width_px, env))),
            },
            Self::Unsupported => Tri::False,
            Self::Unknown => Tri::Unknown,
        }
    }

    fn eval(&self, viewport_width_px: f64) -> bool {
        self.eval_tri(viewport_width_px, &[]) != Tri::False
    }

    fn collect_features(&self, out: &mut std::collections::BTreeMap<String, std::collections::BTreeSet<String>>) {
        match self {
            Self::Feature { name, value } => {
                out.entry(name.clone()).or_default().insert(value.clone());
            }
            Self::Not(inner) => inner.collect_features(out),
            Self::Operation { items, .. } => {
                for item in items {
                    item.collect_features(out);
                }
            }
            _ => {}
        }
    }
}

impl MediaQueryNode {
    fn eval_tri(&self, viewport_width_px: f64, env: &[(&str, &str)]) -> Tri {
        match self {
            Self::Always(true) => Tri::True,
            Self::Always(false) => Tri::False,
            Self::Single {
                negated,
                media_type,
                condition,
            } => {
                let type_tri = match media_type {
                    MediaTypeKind::All => Tri::True,
                    MediaTypeKind::Screen => {
                        if let Some((_, v)) = env.iter().find(|(k, _)| *k == "media-type") {
                            if *v == "screen" { Tri::True } else { Tri::False }
                        } else {
                            Tri::True
                        }
                    }
                    MediaTypeKind::Print => {
                        if let Some((_, v)) = env.iter().find(|(k, _)| *k == "media-type") {
                            if *v == "print" { Tri::True } else { Tri::False }
                        } else {
                            Tri::False
                        }
                    }
                    MediaTypeKind::Other => Tri::False,
                };
                let cond_tri = condition
                    .as_ref()
                    .map_or(Tri::True, |cond| cond.eval_tri(viewport_width_px, env));
                let raw = type_tri.and(cond_tri);
                if *negated { raw.not() } else { raw }
            }
            Self::Container { .. } => Tri::True,
            Self::Any(branches) => branches
                .iter()
                .fold(Tri::False, |acc, b| acc.or(b.eval_tri(viewport_width_px, env))),
        }
    }

    fn eval(&self, viewport_width_px: f64) -> bool {
        self.eval_tri(viewport_width_px, &[]) != Tri::False
    }

    fn collect_features(&self, out: &mut std::collections::BTreeMap<String, std::collections::BTreeSet<String>>) {
        match self {
            Self::Single { media_type, condition, .. } => {
                if matches!(media_type, MediaTypeKind::Screen | MediaTypeKind::Print) {
                    let set = out.entry("media-type".into()).or_default();
                    set.insert("screen".into());
                    set.insert("print".into());
                }
                if let Some(cond) = condition {
                    cond.collect_features(out);
                }
            }
            Self::Any(branches) => {
                for b in branches {
                    b.collect_features(out);
                }
            }
            _ => {}
        }
    }
}

fn compare_width(lhs: f64, op: MediaFeatureComparison, rhs: f64) -> bool {
    match op {
        MediaFeatureComparison::Equal => (lhs - rhs).abs() < 1e-6,
        MediaFeatureComparison::GreaterThan => lhs > rhs,
        MediaFeatureComparison::GreaterThanEqual => lhs >= rhs,
        MediaFeatureComparison::LessThan => lhs < rhs,
        MediaFeatureComparison::LessThanEqual => lhs <= rhs,
    }
}

#[derive(Debug, Clone)]
pub struct CssRuleEntry {
    pub selectors: Vec<CssSelectorArm>,
    media: Vec<MediaQueryNode>,
    pub(crate) media_conditions: Vec<String>,
    pub layer_rank: Option<usize>,
    pub(crate) scopes: Vec<CssScopeContext>,
    pub declarations: Vec<CssDeclaration>,
}

#[derive(Debug, Clone)]
pub(crate) struct CssScopeContext { pub root: String, pub limit: Option<String> }

impl CssRuleEntry {
    pub(crate) fn has_scopes(&self) -> bool { !self.scopes.is_empty() }
    pub(crate) fn has_responsive_condition(&self) -> bool {
        !self.media.is_empty()
    }

    pub(crate) fn has_container_query(&self) -> bool {
        self.media.iter().any(|query| matches!(query, MediaQueryNode::Container { .. }))
    }

    pub(crate) fn container_queries_apply(
        &self,
        mut find_width: impl FnMut(Option<&str>) -> Option<f64>,
    ) -> bool {
        self.media.iter().all(|query| match query {
            MediaQueryNode::Container { name, condition } => condition.supported()
                && find_width(name.as_deref()).is_some_and(|width| condition.eval(width)),
            _ => true,
        })
    }

    pub(crate) fn visibility_media_is_known(&self) -> bool {
        fn known(query: &MediaQueryNode) -> bool {
            match query {
                MediaQueryNode::Always(_) => true,
                MediaQueryNode::Single { condition, .. } =>
                    condition.as_ref().is_none_or(MediaCondNode::supported),
                MediaQueryNode::Any(branches) => branches.iter().all(known),
                MediaQueryNode::Container { .. } => false,
            }
        }
        self.media.iter().all(known)
    }

    pub fn media_applies(&self, viewport_width_px: f64) -> bool {
        self.media.iter().all(|mq| mq.eval(viewport_width_px))
    }

    pub fn media_conditions(&self) -> &[String] {
        &self.media_conditions
    }
}

fn parse_media_query_node(cond: &str) -> Option<MediaQueryNode> {
    let trimmed = cond.trim();
    if trimmed.is_empty() {
        return Some(MediaQueryNode::Always(true));
    }
    let sheet_src = format!("@media {trimmed} {{ a {{ color: red; }} }}");
    let sheet = StyleSheet::parse(&sheet_src, stylesheet_parser_options()).ok()?;
    for rule in &sheet.rules.0 {
        if let CssRule::Media(media_rule) = rule {
            return Some(convert_media_list(&media_rule.query));
        }
    }
    None
}

fn known_discrete_feature_domain(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "prefers-color-scheme" => Some(&["light", "dark"]),
        "prefers-reduced-motion" => Some(&["no-preference", "reduce"]),
        "prefers-contrast" => Some(&["no-preference", "more", "less", "custom"]),
        "forced-colors" => Some(&["none", "active"]),
        "orientation" => Some(&["landscape", "portrait"]),
        "hover" | "any-hover" => Some(&["none", "hover"]),
        "pointer" | "any-pointer" => Some(&["none", "coarse", "fine"]),
        "display-mode" => Some(&["browser", "standalone", "minimal-ui", "fullscreen"]),
        "inverted-colors" => Some(&["none", "inverted"]),
        "media-type" => Some(&["screen", "print"]),
        _ => None,
    }
}

fn enumerate_media_envs(
    nodes_a: &[MediaQueryNode],
    nodes_b: &[MediaQueryNode],
) -> Option<Vec<Vec<(String, String)>>> {
    let mut feat_map = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for n in nodes_a.iter().chain(nodes_b.iter()) {
        n.collect_features(&mut feat_map);
    }
    let mut envs: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for (k, seen) in feat_map {
        let mut vals: std::collections::BTreeSet<String> = seen;
        if let Some(domain) = known_discrete_feature_domain(&k) {
            for &d in domain {
                vals.insert(d.to_owned());
            }
        } else {
            vals.insert("__other__".into());
        }
        if envs.len().saturating_mul(vals.len()) > 128 {
            return None;
        }
        let mut next = Vec::with_capacity(envs.len() * vals.len());
        for env in &envs {
            for v in &vals {
                let mut e = env.clone();
                e.push((k.clone(), v.clone()));
                next.push(e);
            }
        }
        envs = next;
    }
    Some(envs)
}

fn collect_media_width_probes(texts: &[&str]) -> Vec<f64> {
    let mut probes: Vec<f64> = vec![0.0, 1.0, 200.0, 320.0, 390.0, 500.0, 768.0, 1024.0, 1440.0, 10000.0];
    for text in texts {
        for tok in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
            let px_opt = if let Some(num) = tok.strip_suffix("px") {
                num.parse::<f64>().ok()
            } else if let Some(num) = tok.strip_suffix("rem").or_else(|| tok.strip_suffix("em")) {
                num.parse::<f64>().ok().map(|v| v * 16.0)
            } else {
                None
            };
            if let Some(px) = px_opt && px.is_finite() && px >= 0.0 {
                for p in [(px - 0.5).max(0.0), px, px + 0.5] {
                    if !probes.iter().any(|x| (*x - p).abs() < 1e-4) {
                        probes.push(p);
                    }
                }
            }
        }
    }
    probes
}

pub fn css_media_conditions_overlap(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() || a == b {
        return true;
    }
    let Some(nodes_a) = a.iter().map(|s| parse_media_query_node(s)).collect::<Option<Vec<_>>>() else {
        return true;
    };
    let Some(nodes_b) = b.iter().map(|s| parse_media_query_node(s)).collect::<Option<Vec<_>>>() else {
        return true;
    };
    let Some(envs) = enumerate_media_envs(&nodes_a, &nodes_b) else {
        return true;
    };
    let all_texts: Vec<&str> = a.iter().chain(b.iter()).map(String::as_str).collect();
    let probes = collect_media_width_probes(&all_texts);
    for env in &envs {
        let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for &w in &probes {
            let a_ok = nodes_a.iter().all(|n| n.eval_tri(w, &env_refs) != Tri::False);
            if a_ok && nodes_b.iter().all(|n| n.eval_tri(w, &env_refs) != Tri::False) {
                return true;
            }
        }
    }
    false
}

pub fn css_media_conditions_cover(shadow_media: &[String], target_media: &[String]) -> bool {
    if shadow_media.is_empty() || shadow_media == target_media {
        return true;
    }
    let Some(nodes_s) = shadow_media.iter().map(|s| parse_media_query_node(s)).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let Some(nodes_t) = target_media.iter().map(|s| parse_media_query_node(s)).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let Some(envs) = enumerate_media_envs(&nodes_s, &nodes_t) else {
        return false;
    };
    let all_texts: Vec<&str> = shadow_media.iter().chain(target_media.iter()).map(String::as_str).collect();
    let probes = collect_media_width_probes(&all_texts);
    for env in &envs {
        let env_refs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        for &w in &probes {
            let target_active = nodes_t.iter().all(|n| n.eval_tri(w, &env_refs) != Tri::False);
            if target_active && !nodes_s.iter().all(|n| n.eval_tri(w, &env_refs) == Tri::True) {
                return false;
            }
        }
    }
    true
}

pub fn filter_css_for_media_env(css: &str, env_features: &[(&str, &str)], width_px: Option<f64>) -> String {
    if !css.to_ascii_lowercase().contains("@media") {
        return css.to_owned();
    }
    fn walk(src: &str, env: &[(&str, &str)], width_px: Option<f64>) -> String {
        let mut out = String::with_capacity(src.len());
        let mut cursor = 0usize;
        for block in crate::page_code::scan_blocks(src) {
            out.push_str(&src[cursor..block.header_start]);
            let header = src[block.header_start..block.header_end].trim();
            let body = &src[block.body_start..block.body_end];
            let lower = header.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("@media")
                && rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '(')
            {
                let cond = header[header.len() - rest.len()..].trim();
                let ast = parse_media_query_node(cond);
                if let Some(w) = width_px {
                    let active = ast
                        .as_ref()
                        .is_none_or(|n| n.eval_tri(w, env) != Tri::False);
                    if active {
                        let inner = walk(body, env, width_px);
                        out.push_str(&inner);
                    }
                } else {
                    let probes = collect_media_width_probes(&[cond]);
                    let active = ast.as_ref().is_none_or(|n| {
                        probes.iter().any(|&w| n.eval_tri(w, env) != Tri::False)
                    });
                    if active {
                        let inner = walk(body, env, width_px);
                        out.push_str(&src[block.header_start..block.body_start]);
                        out.push_str(&inner);
                        out.push('}');
                    }
                }
            } else if header.starts_with('@') {
                let inner = walk(body, env, width_px);
                out.push_str(&src[block.header_start..block.body_start]);
                out.push_str(&inner);
                out.push('}');
            } else {
                out.push_str(&src[block.header_start..block.block_end]);
            }
            cursor = block.block_end;
        }
        out.push_str(&src[cursor..]);
        out
    }
    walk(css, env_features, width_px)
}

#[derive(Debug, Clone, Default)]
pub struct CssDocument {
    pub layer_order: Vec<String>,
    pub rules: Vec<CssRuleEntry>,
    pub(crate) keyframes: BTreeMap<String, Vec<CssDeclaration>>,
}

pub(crate) fn stylesheet_parser_options<'a>() -> ParserOptions<'a> {
    ParserOptions {error_recovery:true,..Default::default()}
}

fn attr_op_matches(
    actual: &str,
    expected: &str,
    op: AttrSelectorOperator,
    case_insensitive: bool,
) -> bool {
    let (a, e): (std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>) = if case_insensitive {
        (actual.to_ascii_lowercase().into(), expected.to_ascii_lowercase().into())
    } else {
        (actual.into(), expected.into())
    };
    match op {
        AttrSelectorOperator::Equal => a == e,
        AttrSelectorOperator::Includes => !e.is_empty() && a.split_ascii_whitespace().any(|tok| tok == e),
        AttrSelectorOperator::DashMatch => a == e || a.strip_prefix(e.as_ref()).is_some_and(|r| r.starts_with('-')),
        AttrSelectorOperator::Prefix => !e.is_empty() && a.starts_with(e.as_ref()),
        AttrSelectorOperator::Suffix => !e.is_empty() && a.ends_with(e.as_ref()),
        AttrSelectorOperator::Substring => !e.is_empty() && a.contains(e.as_ref()),
    }
}

fn selector_ast_matches_node(
    selector: &Selector<'_>,
    node: dom_query::NodeRef<'_>,
    html_parent: Option<dom_query::NodeRef<'_>>,
    is_root: bool,
) -> bool {
    use parcel_selectors::attr::ParsedCaseSensitivity;
    use parcel_selectors::parser::Combinator;

    let mut cur_node = node;
    let mut cur_is_root = is_root;
    let mut cur_parent = html_parent;
    let mut iter = selector.iter_raw_match_order();
    while let Some(component) = iter.next() {
        match component {
            Component::Combinator(comb) => {
                if cur_is_root {
                    return false;
                }
                match comb {
                    Combinator::Child | Combinator::Descendant => {
                        let Some(parent) = cur_parent.take() else {
                            return false;
                        };
                        cur_node = parent;
                        cur_is_root = true;
                    }
                    _ => return false,
                }
            }
            Component::Root => {
                if !cur_is_root {
                    return false;
                }
            }
            Component::ExplicitUniversalType | Component::ExplicitAnyNamespace => {}
            Component::LocalName(name) => {
                if !cur_node
                    .node_name()
                    .is_some_and(|tag| tag.eq_ignore_ascii_case(name.lower_name.as_ref()))
                {
                    return false;
                }
            }
            Component::ID(id) => {
                if !cur_node.attr("id").is_some_and(|v| v.as_ref() == id.as_ref()) {
                    return false;
                }
            }
            Component::Class(class) => {
                if !cur_node
                    .attr("class")
                    .is_some_and(|v| v.split_ascii_whitespace().any(|tok| tok == class.as_ref()))
                {
                    return false;
                }
            }
            Component::AttributeInNoNamespaceExists { local_name_lower, .. } => {
                if !cur_node.has_attr(local_name_lower.as_ref()) {
                    return false;
                }
            }
            Component::AttributeInNoNamespace {
                local_name,
                operator,
                value,
                case_sensitivity,
                ..
            } => {
                let ci = !matches!(case_sensitivity, ParsedCaseSensitivity::CaseSensitive);
                let Some(actual) = cur_node.attr(local_name.as_ref()) else {
                    return false;
                };
                if !attr_op_matches(&actual, value.as_ref(), *operator, ci) {
                    return false;
                }
            }
            Component::Where(list) | Component::Is(list) => {
                if !list
                    .iter()
                    .any(|inner| selector_ast_matches_node(inner, cur_node, cur_parent, cur_is_root))
                {
                    return false;
                }
            }
            Component::Negation(list) => {
                if list
                    .iter()
                    .any(|inner| selector_ast_matches_node(inner, cur_node, cur_parent, cur_is_root))
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(crate) fn selector_matches_html(
    dom: &dom_query::Document,
    html_node: Option<dom_query::NodeRef<'_>>,
    selector: &str,
) -> bool {
    let Some(root) = html_node else {
        return false;
    };
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return false;
    }
    if dom
        .select(trimmed)
        .nodes()
        .iter()
        .any(|matched| matched.id == root.id)
    {
        return true;
    }
    let raw = format!("{trimmed} {{}}");
    let Ok(sheet) = StyleSheet::parse(&raw, stylesheet_parser_options()) else {
        return false;
    };
    let Some(CssRule::Style(style)) = sheet.rules.0.first() else {
        return false;
    };
    style
        .selectors
        .0
        .iter()
        .any(|sel| selector_ast_matches_node(sel, root, None, true))
}

pub(crate) fn selector_matches_body(
    dom: &dom_query::Document,
    html_node: Option<dom_query::NodeRef<'_>>,
    body_node: Option<dom_query::NodeRef<'_>>,
    selector: &str,
) -> bool {
    let Some(body) = body_node else {
        return false;
    };
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return false;
    }
    if dom
        .select(trimmed)
        .nodes()
        .iter()
        .any(|matched| matched.id == body.id)
    {
        return true;
    }
    let raw = format!("{trimmed} {{}}");
    let Ok(sheet) = StyleSheet::parse(&raw, stylesheet_parser_options()) else {
        return false;
    };
    let Some(CssRule::Style(style)) = sheet.rules.0.first() else {
        return false;
    };
    style
        .selectors
        .0
        .iter()
        .any(|sel| selector_ast_matches_node(sel, body, html_node, false))
}
impl CssDocument {
    pub fn parse(css: &str) -> Self { Self::parse_with_implicit_scope(css, None) }
    pub(crate) fn from_parsed_sheet(sheet:&StyleSheet<'_>,css:&str)->Self {
        let mut doc=Self::default();
        doc.ingest_rules(&sheet.rules.0,&[],&[],None,None,&[],None,None,css);
        doc
    }


    pub(crate) fn parse_with_implicit_scope(css: &str, implicit_scope_root: Option<&str>) -> Self {
        let mut doc = Self::default();
        if css.trim().is_empty() {
            return doc;
        }
        let Ok(sheet) = StyleSheet::parse(css, stylesheet_parser_options()) else {
            return doc;
        };
        doc.ingest_rules(&sheet.rules.0, &[], &[], None, None, &[], None, implicit_scope_root, css);
        doc
    }

    pub fn merge_ordered<'a>(docs: impl IntoIterator<Item = &'a CssDocument>) -> Self {
        let mut merged = Self::default();
        for doc in docs {
            let mut rank_remap: Vec<usize> = Vec::with_capacity(doc.layer_order.len());
            for name in &doc.layer_order {
                let rank = if name.starts_with("__anon_") {
                    let anon = format!("__anon_{}", merged.layer_order.len());
                    register_layer_name(&mut merged.layer_order, &anon)
                } else {
                    register_layer_name(&mut merged.layer_order, name)
                };
                rank_remap.push(rank);
            }
            for (name, declarations) in &doc.keyframes {
                merged.keyframes.entry(name.clone()).or_default().extend(declarations.iter().cloned());
            }
            for rule in &doc.rules {
                let mut cloned = rule.clone();
                cloned.layer_rank = rule.layer_rank.and_then(|r| rank_remap.get(r).copied());
                merged.rules.push(cloned);
            }
        }
        merged
    }

    #[allow(clippy::too_many_arguments)]
    fn ingest_rules(
        &mut self,
        rules: &[CssRule<'_>],
        media_stack: &[MediaQueryNode],
        media_conditions: &[String],
        layer_prefix: Option<&str>,
        layer_rank: Option<usize>,
        scopes: &[CssScopeContext],
        parent: Option<&str>,
        implicit_scope_root: Option<&str>,
        source: &str,
    ) {
        for rule in rules {
            match rule {
                CssRule::LayerStatement(stmt) => {
                    for name in &stmt.names {
                        let full = qualify_layer_name(layer_prefix, &layer_name_to_string(name));
                        register_layer_name(&mut self.layer_order, &full);
                    }
                }
                CssRule::LayerBlock(block) => {
                    let full = match &block.name {
                        Some(name) => qualify_layer_name(layer_prefix, &layer_name_to_string(name)),
                        None => qualify_layer_name(layer_prefix, &format!("__anon_{}", self.layer_order.len())),
                    };
                    let rank = register_layer_name(&mut self.layer_order, &full);
                    self.ingest_rules(&block.rules.0, media_stack, media_conditions, Some(&full), Some(rank), scopes, parent, implicit_scope_root, source);
                }
                CssRule::Media(media) => {
                    let mut next = media_stack.to_vec(); next.push(convert_media_list(&media.query));
                    let mut next_conds = media_conditions.to_vec();
                    if let Ok(cond) = media.query.to_css_string(PrinterOptions::default()) {
                        let trimmed = cond.trim();
                        if !trimmed.is_empty() {
                            next_conds.push(trimmed.to_owned());
                        }
                    }
                    self.ingest_rules(&media.rules.0, &next, &next_conds, layer_prefix, layer_rank, scopes, parent, implicit_scope_root, source);
                }
                CssRule::Supports(supports) => {
                    if eval_supports_condition(&supports.condition) {
                        self.ingest_rules(&supports.rules.0, media_stack, media_conditions, layer_prefix, layer_rank, scopes, parent, implicit_scope_root, source);
                    }
                }
                CssRule::Container(container) => {
                    let mut next = media_stack.to_vec();
                    if let Some(condition) = &container.condition {
                        next.push(MediaQueryNode::Container {
                            name: container.name.as_ref().and_then(|name| name.to_css_string(PrinterOptions::default()).ok()),
                            condition: convert_container_condition(condition),
                        });
                    }
                    self.ingest_rules(&container.rules.0, &next, media_conditions, layer_prefix, layer_rank, scopes, parent, implicit_scope_root, source);
                }
                CssRule::Scope(scope) => {
                    let root = if let Some(start) = &scope.scope_start {
                        let text = selector_list_to_string(start);
                        resolve_scope_start(&text, parent, !scopes.is_empty())
                    } else if let Some(root) = implicit_scope_root {
                        root.to_owned()
                    } else {
                        continue;
                    };
                    let limit = scope.scope_end.as_ref().map(selector_list_to_string);
                    let mut next = scopes.to_vec(); next.push(CssScopeContext { root, limit });
                    self.ingest_rules(&scope.rules.0, media_stack, media_conditions, layer_prefix, layer_rank, &next, None, implicit_scope_root, source);
                }
                CssRule::Keyframes(rule) => {
                    use lightningcss::rules::keyframes::KeyframesName;
                    let name = match &rule.name {
                        KeyframesName::Ident(name) => name.0.to_string(),
                        KeyframesName::Custom(name) => name.to_string(),
                    };
                    self.keyframes.entry(name).or_default().extend(
                        rule.keyframes.iter().flat_map(|frame| extract_declaration_block(&frame.declarations)),
                    );
                }
                CssRule::StartingStyle(_) => {}
                CssRule::NestedDeclarations(declarations) => {
                    let selector = parent.or_else(|| (!scopes.is_empty()).then_some(":where(:scope)"));
                    if let Some(selector) = selector {
                        self.push_resolved_rule(selector, extract_declaration_block(&declarations.declarations), media_stack, media_conditions, layer_rank, scopes);
                    }
                }
                CssRule::Style(style) => {
                    if parent.is_none() && scopes.is_empty() && style.rules.0.is_empty() {
                        let selectors: Vec<_> = style.selectors.0.iter().map(convert_selector_arm).collect();
                        let declarations = extract_declaration_block(&style.declarations);
                        if !selectors.is_empty() && !declarations.is_empty() {
                            self.rules.push(CssRuleEntry { selectors, media: media_stack.to_vec(), media_conditions: media_conditions.to_vec(), layer_rank, scopes: Vec::new(), declarations });
                        }
                        continue;
                    }
                    let normalized = selector_list_to_string(&style.selectors);
                    let raw = if parent.is_none() && !scopes.is_empty() {
                        source_selector_header(source, style.loc).unwrap_or(&normalized).to_owned()
                    } else { normalized };
                    let resolved = if let Some(parent) = parent {
                        compose_nested_selectors(&raw, parent)
                    } else if !scopes.is_empty() {
                        split_top_level_commas(&raw).into_iter().map(|selector| {
                            let selector = selector.trim();
                            scope_rule_arm(selector)
                        }).collect::<Vec<_>>().join(", ")
                    } else { raw };
                    let declarations = extract_declaration_block(&style.declarations);
                    if !declarations.is_empty() {
                        self.push_resolved_rule(&resolved, declarations, media_stack, media_conditions, layer_rank, scopes);
                    }
                    if !style.rules.0.is_empty() {
                        self.ingest_rules(&style.rules.0, media_stack, media_conditions, layer_prefix, layer_rank, scopes, Some(&resolved), implicit_scope_root, source);
                    }
                }
                _ => {}
            }
        }
    }

    fn push_resolved_rule(&mut self, selector: &str, declarations: Vec<CssDeclaration>, media: &[MediaQueryNode], media_conditions: &[String], layer_rank: Option<usize>, scopes: &[CssScopeContext]) {
        if declarations.is_empty() { return; }
        let raw = format!("{selector} {{}}");
        if let Ok(sheet) = StyleSheet::parse(&raw, ParserOptions { error_recovery: true, ..Default::default() })
            && let Some(CssRule::Style(style)) = sheet.rules.0.first()
        {
            let selectors: Vec<_> = style.selectors.0.iter().map(convert_selector_arm).collect();
            if !selectors.is_empty() {
                self.rules.push(CssRuleEntry { selectors, media: media.to_vec(), media_conditions: media_conditions.to_vec(), layer_rank, scopes: scopes.to_vec(), declarations });
            }
        }
    }
}

pub(crate) fn substitute_scope_selector_tokens(selector: &str, scope: Option<&str>, nesting: Option<&str>, document_root: Option<&str>) -> String {
    let mut out = String::with_capacity(selector.len()); let mut i = 0; let mut quote = None; let mut brackets = 0usize;
    while i < selector.len() {
        let ch = selector[i..].chars().next().expect("selector index");
        if ch == '\\' {
            out.push(ch); i += 1;
            if let Some(next) = selector[i..].chars().next() { out.push(next); i += next.len_utf8(); }
            continue;
        }
        if let Some(q) = quote {
            out.push(ch); i += ch.len_utf8(); if ch == q { quote = None; } continue;
        }
        if ch == '\'' || ch == '"' { quote = Some(ch); }
        if ch == '[' { brackets += 1; }
        if ch == ']' { brackets = brackets.saturating_sub(1); }
        if brackets == 0 {
            if ch == '&' && let Some(value) = nesting { out.push_str(value); i += 1; continue; }
            if let Some(value) = document_root && selector[i..].starts_with(":root")
                && selector.as_bytes().get(i+5).is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'-' && *b != b'_')
            { out.push_str(value); i += 5; continue; }
            if let Some(value) = scope && selector[i..].starts_with(":scope")
                && selector.as_bytes().get(i+6).is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'-' && *b != b'_')
            { out.push_str(value); i += 6; continue; }
        }
        out.push(ch); i += ch.len_utf8();
    }
    out
}

fn source_selector_header(source: &str, location: lightningcss::rules::Location) -> Option<&str> {
    let line_start = source.split_inclusive('\n').take(location.line as usize).map(str::len).sum::<usize>();
    let line = source.get(line_start..)?;
    let mut units = 1u32; let mut start = None;
    for (offset, ch) in line.char_indices() {
        if units == location.column { start = Some(offset); break; }
        units += ch.len_utf16() as u32;
    }
    let raw = line.get(start?..)?;
    let mut i=0; let mut quote=None; let mut depth=0usize; let mut brackets=0usize;
    while i<raw.len() {
        let ch=raw[i..].chars().next()?;
        if ch=='\\' { i+=1; if let Some(next)=raw[i..].chars().next() {i+=next.len_utf8();} continue; }
        if let Some(q)=quote { if ch==q {quote=None;} i+=ch.len_utf8();continue; }
        if raw[i..].starts_with("/*") { i+=raw[i+2..].find("*/")?+4;continue; }
        match ch {
            '\''|'"'=>quote=Some(ch),'('=>depth+=1,')'=>depth=depth.saturating_sub(1),'['=>brackets+=1,']'=>brackets=brackets.saturating_sub(1),
            '{' if depth==0&&brackets==0=>return Some(raw[..i].trim()),
            ';'|'}' if depth==0&&brackets==0=>return None,
            _=>{}
        }
        i+=ch.len_utf8();
    }
    None
}

fn scope_rule_arm(selector: &str) -> String {
    let arm = substitute_scope_selector_tokens(selector, None, Some(":where(:scope)"), None);
    let bound = substitute_scope_selector_tokens(&arm, Some(":where(._desegnos_scope_test)"), None, None);
    if bound == arm || arm.starts_with(['>', '+', '~']) {
        format!(":where(:scope) {arm}")
    } else { arm }
}

fn resolve_scope_start(start: &str, parent: Option<&str>, already_scoped: bool) -> String {
    match parent {
        Some(_) if already_scoped => compose_nested_selectors(start, ":where(:scope)"),
        Some(parent) => compose_nested_selectors(start, parent),
        None => start.to_owned(),
    }
}

fn compose_nested_selectors(child: &str, parent: &str) -> String {
    let parent = format!(":is({parent})");
    split_top_level_commas(child).into_iter().map(|arm| {
        let arm = arm.trim();
        let replaced = substitute_scope_selector_tokens(arm, None, Some(&parent), None);
        if replaced != arm { replaced } else { format!("{parent} {arm}") }
    }).collect::<Vec<_>>().join(", ")
}

fn eval_supports_condition(condition: &SupportsCondition<'_>) -> bool {
    match condition {
        SupportsCondition::Not(inner) => !eval_supports_condition(inner),
        SupportsCondition::And(items) => {
            !items.is_empty() && items.iter().all(eval_supports_condition)
        }
        SupportsCondition::Or(items) => items.iter().any(eval_supports_condition),
        SupportsCondition::Declaration { property_id, value } => {
            eval_supports_declaration(property_id, value)
        }
        SupportsCondition::Selector(raw) => eval_supports_selector(raw),
        SupportsCondition::Unknown(_) => false,
    }
}

pub fn valid_css_property_value(property: &str, value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || strip_css_important(value) != value
        || !eval_supports_declaration(&PropertyId::from(property), value) {
        return false;
    }
    let declaration = format!("{property}:{value};");
    DeclarationBlock::parse_string(&declaration, ParserOptions { error_recovery: false, ..Default::default() })
        .is_ok_and(|block| block.important_declarations.is_empty()
            && block.declarations.len() == 1
            && block.declarations[0].property_id() == PropertyId::from(property))
}

pub(crate) fn css_shorthand_longhand(shorthand: &str, raw: &str, longhand: &str) -> Option<String> {
    let property = Property::parse_string(PropertyId::from(shorthand), raw, ParserOptions::default()).ok()?;
    property.longhand(&PropertyId::from(longhand))?.value_to_css_string(PrinterOptions::default()).ok()
}

fn eval_supports_declaration(property_id: &PropertyId<'_>, value: &str) -> bool {
    if matches!(property_id, PropertyId::Custom(CustomPropertyName::Unknown(_))) {
        return false;
    }
    let trimmed = strip_css_important(value);
    if matches!(property_id, PropertyId::Custom(CustomPropertyName::Custom(_))) {
        return Property::parse_string(property_id.clone(), trimmed, ParserOptions::default())
            .is_ok();
    }
    if trimmed.is_empty() {
        return false;
    }
    if matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    ) {
        return true;
    }
    match Property::parse_string(property_id.clone(), trimmed, ParserOptions::default()) {
        Ok(Property::Unparsed(unparsed)) => token_list_has_var_or_env(&unparsed.value),
        Ok(_) => true,
        Err(_) => false,
    }
}

fn token_list_has_var_or_env(list: &TokenList<'_>) -> bool {
    list.0.iter().any(|item| match item {
        TokenOrValue::Var(_) | TokenOrValue::Env(_) => true,
        TokenOrValue::Function(func) => token_list_has_var_or_env(&func.arguments),
        _ => false,
    })
}

pub(crate) fn css_variable_references(value: &str) -> Vec<String> {
    use lightningcss::properties::custom::UnresolvedColor;

    fn collect(tokens: &TokenList<'_>, names: &mut Vec<String>) {
        for token in &tokens.0 {
            match token {
                TokenOrValue::Var(var) => {
                    names.push(var.name.ident.0.to_string());
                    if let Some(fallback) = &var.fallback {
                        collect(fallback, names);
                    }
                }
                TokenOrValue::Function(function) => {
                    if function.name.0.eq_ignore_ascii_case("var")
                        && let Some(TokenOrValue::DashedIdent(name)) = function.arguments.0.iter()
                            .find(|token| !token.is_whitespace())
                    {
                        names.push(name.0.to_string());
                    }
                    collect(&function.arguments, names);
                }
                TokenOrValue::Env(env) => {
                    if let Some(fallback) = &env.fallback {
                        collect(fallback, names);
                    }
                }
                TokenOrValue::UnresolvedColor(UnresolvedColor::RGB { alpha, .. }
                    | UnresolvedColor::HSL { alpha, .. }) => collect(alpha, names),
                TokenOrValue::UnresolvedColor(UnresolvedColor::LightDark { light, dark }) => {
                    collect(light, names);
                    collect(dark, names);
                }
                _ => {}
            }
        }
    }

    let mut names = Vec::new();
    if let Ok(Property::Custom(property)) =
        Property::parse_string(PropertyId::from("--dependency"), value, ParserOptions::default())
    {
        collect(&property.value, &mut names);
    }
    names
}

pub fn layered_print_paint(html: &str, css: &str) -> bool {
    fn has_crossfade(list: &TokenList<'_>) -> bool {
        list.0.iter().any(|token| match token {
            TokenOrValue::Function(function) => {
                function.name.0.eq_ignore_ascii_case("-webkit-cross-fade")
                    || function.name.0.eq_ignore_ascii_case("cross-fade")
                    || has_crossfade(&function.arguments)
            }
            TokenOrValue::Var(var) => var.fallback.as_ref().is_some_and(has_crossfade),
            TokenOrValue::Env(env) => env.fallback.as_ref().is_some_and(has_crossfade),
            _ => false,
        })
    }
    fn has_blend(list: &TokenList<'_>) -> bool {
        use lightningcss::properties::custom::Token;
        list.0.iter().any(|token| match token {
            TokenOrValue::Token(Token::Ident(name)) => matches!(name.to_ascii_lowercase().as_str(),
                "multiply" | "screen" | "overlay" | "darken" | "lighten" | "color-dodge" |
                "color-burn" | "hard-light" | "soft-light" | "difference" | "exclusion" |
                "hue" | "saturation" | "color" | "luminosity" | "plus-darker" | "plus-lighter"),
            TokenOrValue::Var(_) | TokenOrValue::Env(_) => true,
            TokenOrValue::Function(function) => function.name.0.eq_ignore_ascii_case("var")
                || function.name.0.eq_ignore_ascii_case("env"),
            _ => false,
        })
    }
    fn blend(value: &str) -> bool {
        match Property::parse_string(PropertyId::from("--paint"), value, ParserOptions::default()) {
            Ok(Property::Custom(property)) => has_blend(&property.value),
            _ => false,
        }
    }
    fn crossfade(value: &str) -> bool {
        match Property::parse_string(PropertyId::from("--paint"), value, ParserOptions::default()) {
            Ok(Property::Custom(property)) => has_crossfade(&property.value),
            _ => false,
        }
    }
    fn append_stylesheet(declarations: &mut Vec<CssDeclaration>, css: &str) {
        let doc = CssDocument::parse(css);
        for rule in doc.rules {
            declarations.extend(rule.declarations);
        }
        declarations.extend(doc.keyframes.into_values().flatten());
    }

    let mut declarations = Vec::new();
    append_stylesheet(&mut declarations, css);
    let document = dom_query::Document::from(html);
    for node in document.select("style").nodes() {
        append_stylesheet(&mut declarations, &node.text());
    }
    for node in document.select("[style]").nodes() {
        if let Some(style) = node.attr("style") {
            declarations.extend(parse_inline_style_declarations(&style));
        }
    }
    let mut dependencies = Vec::new();
    let mut custom = BTreeMap::<&str, Vec<&str>>::new();
    for decl in &declarations {
        match decl.property.as_str() {
            "background-clip" | "-webkit-background-clip" if decl.value.split(',').any(|v|v.trim().eq_ignore_ascii_case("text")) => return true,
            "background-blend-mode" => {
                if blend(&decl.value) {
                    return true;
                }
            }
            "background" | "background-image" => {
                if crossfade(&decl.value) { return true; }
                dependencies.extend(css_variable_references(&decl.value));
            }
            name if name.starts_with("--") => custom.entry(name).or_default().push(&decl.value),
            _ => {}
        }
    }
    let mut visited = std::collections::BTreeSet::new();
    while let Some(name) = dependencies.pop() {
        if !visited.insert(name.clone()) { continue; }
        for value in custom.get(name.as_str()).into_iter().flatten() {
            if crossfade(value) { return true; }
            dependencies.extend(css_variable_references(value));
        }
    }
    false
}

pub(crate) fn css_animation_names(property: &str, value: &str) -> Option<Vec<String>> {
    use lightningcss::properties::animation::AnimationName;

    let names = match Property::parse_string(
        PropertyId::from(property), value, ParserOptions::default(),
    ).ok()? {
        Property::AnimationName(names, _) => names,
        Property::Animation(animations, _) => animations.into_iter().map(|animation| animation.name).collect(),
        _ => return None,
    };
    Some(names.into_iter().filter_map(|name| match name {
        AnimationName::Ident(name) => Some(name.0.to_string()),
        AnimationName::String(name) => Some(name.0.to_string()),
        AnimationName::None => None,
    }).collect())
}

fn eval_supports_selector(raw: &str) -> bool {
    let probe = format!("{raw} {{}}");
    let Ok(sheet) = StyleSheet::parse(
        &probe,
        ParserOptions {
            error_recovery: false,
            ..Default::default()
        },
    ) else {
        return false;
    };
    let Some(CssRule::Style(style)) = sheet.rules.0.first() else {
        return false;
    };
    !style.selectors.0.is_empty() && style.selectors.0.iter().all(selector_is_supported)
}

fn selector_is_supported(selector: &Selector<'_>) -> bool {
    selector.iter_raw_parse_order_from(0).all(|component| match component {
        Component::NonTSPseudoClass(pseudo) => !matches!(
            pseudo,
            PseudoClass::Custom { .. } | PseudoClass::CustomFunction { .. }
        ),
        Component::PseudoElement(elem) => !matches!(
            elem,
            PseudoElement::Custom { .. } | PseudoElement::CustomFunction { .. }
        ),
        Component::Negation(list)
        | Component::Is(list)
        | Component::Where(list)
        | Component::Any(_, list) => list.iter().all(selector_is_supported),
        Component::Has(rel) => rel.iter().all(selector_is_supported),
        Component::Host(Some(inner)) | Component::Slotted(inner) => selector_is_supported(inner),
        _ => true,
    })
}

fn qualify_layer_name(prefix: Option<&str>, name: &str) -> String {
    match prefix {
        Some(parent) if !parent.is_empty() && !name.is_empty() => format!("{parent}.{name}"),
        _ => name.to_owned(),
    }
}

fn layer_name_to_string(name: &lightningcss::rules::layer::LayerName<'_>) -> String {
    name.to_css_string(PrinterOptions::default())
        .unwrap_or_default()
}

fn register_layer_name(layer_order: &mut Vec<String>, name: &str) -> usize {
    if let Some(pos) = layer_order.iter().position(|existing| existing == name) {
        pos
    } else {
        layer_order.push(name.to_owned());
        layer_order.len() - 1
    }
}

fn selector_list_to_string(list: &SelectorList<'_>) -> String {
    list.0
        .iter()
        .filter_map(|sel| sel.to_css_string(PrinterOptions::default()).ok())
        .collect::<Vec<_>>()
        .join(", ")
}

fn unpack_specificity(raw: u32) -> Specificity {
    ((raw >> 20) & 0x3ff, (raw >> 10) & 0x3ff, raw & 0x3ff)
}

fn convert_selector_arm(selector: &Selector<'_>) -> CssSelectorArm {
    let full_selector = selector
        .to_css_string(PrinterOptions::default())
        .unwrap_or_default();
    let specificity = unpack_specificity(selector.specificity());
    let trimmed = full_selector.trim();
    let is_root = matches!(trimmed, ":root" | "html" | "body");

    let mut states = Vec::new();
    let mut negated_states = Vec::new();
    let mut has_non_base_pseudo = selector.has_pseudo_element();
    let mut has_negated_dynamic = false;
    for component in selector.iter_raw_match_order() {
        inspect_component_states(
            component,
            &mut states,
            &mut negated_states,
            &mut has_non_base_pseudo,
            &mut has_negated_dynamic,
            0,
        );
    }

    let base_selector = if states.is_empty()
        && negated_states.is_empty()
        && !has_non_base_pseudo
        && !has_negated_dynamic
        && !full_selector.contains(":not(")
    {
        full_selector.clone()
    } else {
        strip_interaction_from_selector_css(&full_selector)
    };

    let inspector_visual_id = parse_inspector_visual_id(trimmed);
    let state_placement_id = parse_placement_id(&base_selector);
    let placement_id = if states.is_empty()
        && negated_states.is_empty()
        && !has_non_base_pseudo
        && !has_negated_dynamic
    {
        state_placement_id
    } else {
        None
    };
    let inspector_layer_suffix_match = inspector_visual_id.is_some();

    CssSelectorArm {
        full_selector,
        base_selector,
        specificity,
        is_root,
        states,
        negated_states,
        has_non_base_pseudo,
        has_negated_dynamic,
        inspector_visual_id,
        placement_id,
        state_placement_id,
        inspector_layer_suffix_match,
    }
}

fn interaction_state_from_component(component: &Component<'_>) -> Option<InteractionState> {
    match component {
        Component::NonTSPseudoClass(pseudo) => match pseudo {
            PseudoClass::Hover => Some(InteractionState::Hover),
            PseudoClass::Focus => Some(InteractionState::Focus),
            PseudoClass::FocusVisible => Some(InteractionState::FocusVisible),
            PseudoClass::Active => Some(InteractionState::Active),
            PseudoClass::Disabled => Some(InteractionState::Disabled),
            PseudoClass::Checked => Some(InteractionState::Checked),
            _ => None,
        },
        Component::AttributeInNoNamespace {
            local_name,
            operator: AttrSelectorOperator::Equal,
            value,
            ..
        } if value.as_ref().eq_ignore_ascii_case("true") => {
            if local_name.as_ref().eq_ignore_ascii_case("aria-disabled") {
                Some(InteractionState::Disabled)
            } else if local_name.as_ref().eq_ignore_ascii_case("aria-checked") {
                Some(InteractionState::Checked)
            } else {
                None
            }
        }
        Component::AttributeOther(attr) if attr.namespace.is_none() => {
            if let ParsedAttrSelectorOperation::WithValue {
                operator: AttrSelectorOperator::Equal,
                expected_value,
                ..
            } = &attr.operation
                && expected_value.as_ref().eq_ignore_ascii_case("true")
            {
                if attr.local_name_lower.as_ref() == "aria-disabled" {
                    return Some(InteractionState::Disabled);
                }
                if attr.local_name_lower.as_ref() == "aria-checked" {
                    return Some(InteractionState::Checked);
                }
            }
            None
        }
        _ => None,
    }
}

const DYNAMIC_STATE_PSEUDO_TOKENS: &[&str] = &[
    ":placeholder-shown",
    ":focus-visible",
    ":focus-within",
    ":indeterminate",
    ":popover-open",
    ":user-invalid",
    ":out-of-range",
    ":user-valid",
    ":fullscreen",
    ":read-write",
    ":read-only",
    ":autofill",
    ":disabled",
    ":in-range",
    ":optional",
    ":required",
    ":visited",
    ":checked",
    ":enabled",
    ":invalid",
    ":default",
    ":active",
    ":target",
    ":hover",
    ":focus",
    ":valid",
    ":modal",
    ":open",
];

const DYNAMIC_STATE_ATTR_PREFIXES: &[&str] = &[
    "[aria-disabled=",
    "[aria-checked=",
    "[aria-expanded=",
    "[aria-selected=",
    "[aria-pressed=",
    "[aria-current=",
    "[aria-invalid=",
    "[data-state=",
    "[data-open=",
    "[data-active=",
];

fn is_dynamic_pseudo_class(pseudo: &PseudoClass<'_>) -> bool {
    matches!(
        pseudo,
        PseudoClass::Hover
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin
            | PseudoClass::Active
            | PseudoClass::Visited
            | PseudoClass::Disabled
            | PseudoClass::Enabled
            | PseudoClass::Checked
            | PseudoClass::Indeterminate
            | PseudoClass::Valid
            | PseudoClass::Invalid
            | PseudoClass::UserValid
            | PseudoClass::UserInvalid
            | PseudoClass::Required
            | PseudoClass::Optional
            | PseudoClass::ReadOnly(_)
            | PseudoClass::ReadWrite(_)
            | PseudoClass::PlaceholderShown(_)
            | PseudoClass::Autofill(_)
            | PseudoClass::Target
            | PseudoClass::Fullscreen(_)
            | PseudoClass::Modal
            | PseudoClass::PopoverOpen
            | PseudoClass::Default
            | PseudoClass::InRange
            | PseudoClass::OutOfRange
    )
}

fn selector_contains_dynamic_state(lower: &str) -> bool {
    DYNAMIC_STATE_PSEUDO_TOKENS
        .iter()
        .chain(DYNAMIC_STATE_ATTR_PREFIXES.iter())
        .any(|tok| lower.contains(tok))
}

fn is_dynamic_state_attr_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "aria-disabled"
            | "aria-checked"
            | "aria-expanded"
            | "aria-selected"
            | "aria-pressed"
            | "aria-current"
            | "aria-invalid"
            | "data-state"
            | "data-open"
            | "data-active"
    )
}

fn strip_dynamic_attr_selectors_outside_not(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    let mut not_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if not_depth == 0
            && selector[i..].len() >= 5
            && selector[i..i + 5].eq_ignore_ascii_case(":not(")
        {
            out.push_str(&selector[i..i + 5]);
            not_depth = 1;
            paren_depth = 1;
            i += 5;
            continue;
        }
        if not_depth > 0 {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => paren_depth += 1,
                b')' => {
                    paren_depth = paren_depth.saturating_sub(1);
                    if paren_depth == 0 {
                        not_depth = 0;
                    }
                }
                _ => {}
            }
            let ch = selector[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'[' {
            let mut j = i + 1;
            let mut aq: Option<u8> = None;
            while j < bytes.len() {
                let c = bytes[j];
                if let Some(q) = aq {
                    if c == b'\\' && j + 1 < bytes.len() {
                        j += 2;
                        continue;
                    }
                    if c == q {
                        aq = None;
                    }
                } else if c == b'"' || c == b'\'' {
                    aq = Some(c);
                } else if c == b']' {
                    break;
                }
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b']' {
                let inner = selector[i + 1..j].trim();
                let attr_name = inner
                    .split(|c: char| matches!(c, '=' | '~' | '|' | '^' | '$' | '*' | ' ' | '\t'))
                    .next()
                    .unwrap_or("");
                if is_dynamic_state_attr_name(attr_name) {
                    i = j + 1;
                    continue;
                }
            }
        }
        let ch = selector[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn inspect_component_states<'i>(
    component: &Component<'i>,
    states: &mut Vec<InteractionState>,
    negated_states: &mut Vec<InteractionState>,
    has_non_base_pseudo: &mut bool,
    has_negated_dynamic: &mut bool,
    negation_depth: usize,
) {
    if let Some(state) = interaction_state_from_component(component) {
        if negation_depth == 0 {
            *has_non_base_pseudo = true;
            if !states.contains(&state) {
                states.push(state);
            }
        } else if negation_depth == 1 {
            *has_negated_dynamic = true;
            if !negated_states.contains(&state) {
                negated_states.push(state);
            }
        }
    }
    match component {
        Component::PseudoElement(_) => *has_non_base_pseudo = true,
        Component::NonTSPseudoClass(pseudo) if is_dynamic_pseudo_class(pseudo) => {
            if negation_depth == 0 {
                *has_non_base_pseudo = true;
            } else if negation_depth == 1 {
                *has_negated_dynamic = true;
            }
        }
        Component::AttributeInNoNamespace { local_name, .. }
            if is_dynamic_state_attr_name(local_name.as_ref()) =>
        {
            if negation_depth == 0 {
                *has_non_base_pseudo = true;
            } else if negation_depth == 1 {
                *has_negated_dynamic = true;
            }
        }
        Component::AttributeOther(attr)
            if attr.namespace.is_none()
                && is_dynamic_state_attr_name(attr.local_name_lower.as_ref()) =>
        {
            if negation_depth == 0 {
                *has_non_base_pseudo = true;
            } else if negation_depth == 1 {
                *has_negated_dynamic = true;
            }
        }
        Component::Negation(list) => {
            for sel in list.iter() {
                for inner in sel.iter_raw_match_order() {
                    inspect_component_states(
                        inner,
                        states,
                        negated_states,
                        has_non_base_pseudo,
                        has_negated_dynamic,
                        negation_depth + 1,
                    );
                }
            }
        }
        Component::Is(list) | Component::Where(list) | Component::Has(list) => {
            for sel in list.iter() {
                for inner in sel.iter_raw_match_order() {
                    inspect_component_states(
                        inner,
                        states,
                        negated_states,
                        has_non_base_pseudo,
                        has_negated_dynamic,
                        negation_depth,
                    );
                }
            }
        }
        _ => {}
    }
}

fn strip_negated_interaction_clauses(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if selector[i..].len() >= 5 && selector[i..i + 5].eq_ignore_ascii_case(":not(") {
            let mut depth = 1usize;
            let mut j = i + 5;
            let mut quote: Option<u8> = None;
            while j < bytes.len() && depth > 0 {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == b'\\' {
                        j = (j + 2).min(bytes.len());
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                } else {
                    match b {
                        b'"' | b'\'' => quote = Some(b),
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
                j += 1;
            }
            if depth == 0 {
                let inner_lower = selector[i + 5..j - 1].to_ascii_lowercase();
                if selector_contains_dynamic_state(&inner_lower) {
                    i = j;
                    continue;
                }
            }
        }
        let ch = selector[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_interaction_from_selector_css(normalized: &str) -> String {
    let mut out = strip_negated_interaction_clauses(normalized);
    out = strip_dynamic_attr_selectors_outside_not(&out);
    for suffix in DYNAMIC_STATE_PSEUDO_TOKENS.iter().copied() {
        out = remove_token_outside_not(&out, suffix);
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        normalized.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn remove_token_outside_not(selector: &str, needle: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut not_depth: Option<usize> = None;
    let bytes = selector.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&selector[start..i]);
            continue;
        }
        if not_depth.is_none()
            && selector[i..].len() >= needle.len()
            && selector[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            let after = bytes.get(i + needle.len()).copied();
            let valid_boundary = !needle.starts_with(':')
                || after.is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'-' && b != b'_');
            if valid_boundary {
                if out.is_empty() || out.ends_with(|c:char| c.is_whitespace() || matches!(c,'(' | ',' | '>' | '+' | '~')) {
                    out.push('*');
                }
                i += needle.len();
                continue;
            }
        }
        let ch = selector[i..].chars().next().expect("in range");
        if ch == '(' {
            paren_depth += 1;
            if not_depth.is_none() && out.ends_with(":not") {
                not_depth = Some(paren_depth);
            }
        } else if ch == ')' {
            if not_depth == Some(paren_depth) {
                not_depth = None;
            }
            paren_depth = paren_depth.saturating_sub(1);
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn parse_inspector_visual_id(selector: &str) -> Option<Uuid> {
    if let Some(id) = crate::page_code::inspector_visual_selector_id(selector) {
        return Some(id);
    }
    for attr in ["data-d", "data-desegnos-id"] {
        let prefix = format!("[{attr}=\"");
        if let Some(after) = selector.strip_prefix(&prefix) {
            if let Some(uuid_str) = after.strip_suffix("\"]:not(#_):not(#_):not(#_)")
                && let Ok(id) = Uuid::parse_str(uuid_str)
            {
                return Some(id);
            }
            if let Some((uuid_str, rest)) = after.split_once("\"]:not(:has(")
                && rest.ends_with("))")
                && let Ok(id) = Uuid::parse_str(uuid_str)
            {
                return Some(id);
            }
        }
    }
    None
}

fn parse_placement_id(selector: &str) -> Option<Uuid> {
    for attr in ["data-d", "data-desegnos-id"] {
        let prefix = format!("[{attr}=\"");
        if let Some(after) = selector.strip_prefix(&prefix)
            && let Some(uuid_str) = after.strip_suffix("\"]")
            && let Ok(id) = Uuid::parse_str(uuid_str)
        {
            return Some(id);
        }
    }
    None
}

fn format_property_value(prop: &Property<'_>) -> String {
    match prop {
        Property::Color(lightningcss::values::color::CssColor::RGBA(rgba))
        | Property::BackgroundColor(lightningcss::values::color::CssColor::RGBA(rgba))
            if rgba.alpha == 255 =>
        {
            format!("#{:02x}{:02x}{:02x}", rgba.red, rgba.green, rgba.blue)
        }
        _ => normalize_printer_value(
            &prop
                .value_to_css_string(PrinterOptions::default())
                .unwrap_or_default(),
        ),
    }
}

fn extract_declaration_block(block: &lightningcss::declaration::DeclarationBlock<'_>) -> Vec<CssDeclaration> {
    let mut out = Vec::with_capacity(block.declarations.len() + block.important_declarations.len());
    let push_prop = |prop: &Property<'_>, important: bool, dest: &mut Vec<CssDeclaration>| {
        let property = property_css_name(prop);
        let value = format_property_value(prop);
        if !property.is_empty() && !value.is_empty() {
            dest.push(CssDeclaration {
                property,
                value,
                important,
            });
        }
    };
    for prop in &block.declarations {
        push_prop(prop, false, &mut out);
    }
    for prop in &block.important_declarations {
        push_prop(prop, true, &mut out);
    }
    out
}

fn property_css_name(prop: &Property<'_>) -> String {
    let name = prop.property_id()
        .to_css_string(PrinterOptions::default())
        .unwrap_or_else(|_| prop.property_id().name().to_owned());
    if name.starts_with("--") { name } else { name.to_ascii_lowercase() }
}

fn normalize_printer_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + 8);
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'#' {
            let mut end = i + 1;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let digits = &raw[i + 1..end];
            let next_ok = end == bytes.len()
                || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'-' && bytes[end] != b'_');
            if next_ok && digits.len() == 3 {
                out.push('#');
                for ch in digits.chars() {
                    out.push(ch);
                    out.push(ch);
                }
                i = end;
                continue;
            }
        }
        if b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let prev_is_delim = i == 0
                || (!bytes[i - 1].is_ascii_alphanumeric()
                    && bytes[i - 1] != b'.'
                    && bytes[i - 1] != b'_');
            let is_ident_dash = bytes.get(i.wrapping_sub(1)) == Some(&b'-')
                && i >= 2
                && (bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'-' || bytes[i - 2] == b'_');
            if prev_is_delim && !is_ident_dash {
                out.push_str("0.");
                i += 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().expect("in range");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(crate) fn exclude_authored_state_property(
    html: &str,
    css: &str,
    id: Uuid,
    state: InteractionState,
    property: &str,
    marker: &str,
) -> Result<Option<String>, String> {
    use lightningcss::declaration::DeclarationBlock;
    let doc = dom_query::Document::from(html);
    let layer = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
    let layer_selection = doc.select(&layer);
    let Some(target) = layer_selection.nodes().first() else { return Ok(None); };
    let wrapped = crate::page_code::is_wrapped_control_html(html, id);
    let marker_selector = format!(r#"[data-desegnos-state-off~="{marker}"]"#);
    let target_selector = if matches!(property,"opacity"|"transform"|"scale"|"translate"|"rotate") || crate::page_code::is_wrapped_control_visual_property(property) {
        format!("{marker_selector}, {marker_selector} > :is(button,a,input,select,textarea):only-child:not([data-d],[data-desegnos-id])")
    } else { marker_selector };
    let exclude = format!(":where(:not({target_selector}))");
    let include = format!(":where({target_selector})");
    let state_conditions: &[&str] = match state {
        InteractionState::Hover => &[":hover"], InteractionState::Focus => &[":focus"],
        InteractionState::FocusVisible => &[":focus-visible"], InteractionState::Active => &[":active"],
        InteractionState::Disabled => &[":disabled", "[aria-disabled=\"true\"]", "[aria-disabled='true']"],
        InteractionState::Checked => &[":checked", "[aria-checked=\"true\"]", "[aria-checked='true']"],
    };
    fn restore_negative(arm: &str, conditions: &[&str], exclude: &str) -> Option<String> {
        let mut depth = 0usize; let mut brackets = 0usize; let mut quote = None;
        let mut escaped = false; let mut subject = 0;
        for (pos, ch) in arm.char_indices() {
            if escaped { escaped = false; continue; }
            if ch == '\\' { escaped = true; continue; }
            if let Some(q) = quote { if ch == q { quote = None; } continue; }
            if ch == '\'' || ch == '"' { quote = Some(ch); continue; }
            match ch {
                '[' => brackets += 1, ']' => brackets = brackets.saturating_sub(1),
                '(' if brackets == 0 => depth += 1, ')' if brackets == 0 => depth = depth.saturating_sub(1),
                '>' | '+' | '~' if depth == 0 && brackets == 0 => subject = pos + 1,
                c if c.is_whitespace() && depth == 0 && brackets == 0 => subject = pos + c.len_utf8(),
                _ => {}
            }
        }
        let mut out = arm.to_owned(); let mut changed = false;
        let mut offset = subject;
        while let Some(relative) = out[offset..].find(":not(") {
            let open = offset + relative + 5;
            let mut depth = 1; let mut close = None; let mut quote = None;
            for (pos, ch) in out[open..].char_indices() {
                if let Some(q) = quote { if ch == q { quote = None; } continue; }
                if ch == '\'' || ch == '"' { quote = Some(ch); continue; }
                if ch == '(' { depth += 1; }
                if ch == ')' { depth -= 1; if depth == 0 { close = Some(open + pos); break; } }
            }
            let Some(close) = close else { break; };
            let mut members = Vec::new(); let mut local = false;
            for member in split_top_level_commas(&out[open..close]) {
                if conditions.iter().any(|c| member.trim() == *c) {
                    local = true; members.push(format!("{}{exclude}", member.trim()));
                } else { members.push(member.to_owned()); }
            }
            if local {
                let joined = members.join(","); out.replace_range(open..close, &joined);
                offset = open + joined.len() + 1; changed = true;
            } else { offset = close + 1; }
        }
        changed.then_some(out)
    }
    let matches = |selector: &str, scopes: &[CssScopeContext]| -> (bool, bool, bool) {
        let parsed = CssDocument::parse(&format!("{selector} {{ opacity: 1; }}"));
        let mut relevant = false;
        let mut other = false;
        let mut negative = false;
        for arm in parsed.rules.iter().flat_map(|rule| &rule.selectors) {
            if arm.full_selector.contains("::") || arm.full_selector.ends_with(":before") || arm.full_selector.ends_with(":after") { continue; }
            let base = if arm.base_selector.trim() == arm.full_selector.trim() && !arm.states.is_empty() {
                if arm.full_selector.starts_with(':') { "*" } else { &arm.base_selector }
            } else { arm.base_selector.as_str() };
            let mut repaired = String::with_capacity(base.len());
            let mut quote = None; let mut escaped = false; let mut previous = None;
            for ch in base.chars() {
                if escaped { repaired.push(ch); escaped = false; continue; }
                if ch == '\\' { repaired.push(ch); escaped = true; continue; }
                if let Some(delimiter) = quote {
                    repaired.push(ch); if ch == delimiter { quote = None; }
                    continue;
                }
                if ch == '"' || ch == '\'' { quote = Some(ch); repaired.push(ch); previous = Some(ch); continue; }
                if matches!(ch, ',' | ')') && matches!(previous, Some('(' | ',')) { repaired.push('*'); }
                repaired.push(ch);
                if !ch.is_whitespace() { previous = Some(ch); }
            }
            let visual = wrapped && (matches!(property,"opacity"|"transform"|"scale"|"translate"|"rotate") || crate::page_code::is_wrapped_control_visual_property(property));
            let hits = if !scopes.is_empty() {
                crate::authored_geometry::scoped_selector_matches_hook(html, scopes, &repaired, id, visual)
            } else {
                let Some(selected) = doc.try_select(&repaired) else { continue; };
                selected.nodes().iter().any(|node| node.id == target.id || (visual
                    && node.parent().is_some_and(|parent| parent.id == target.id)
                    && ["button","a","input","select","textarea"].iter().any(|tag| node.has_name(tag))))
            };
            if hits {
                negative |= restore_negative(&arm.full_selector, state_conditions, &exclude).is_some();
                if arm.states.contains(&state) {
                    relevant = true;
                    other |= arm.states.iter().any(|value| *value != state);
                    for function in [":is(", ":where(", ":has("] {
                        for (start, _) in arm.full_selector.match_indices(function) {
                            let content = &arm.full_selector[start + function.len()..];
                            let mut depth = 1; let mut end = content.len();
                            for (index, ch) in content.char_indices() {
                                if ch == '(' { depth += 1; }
                                if ch == ')' { depth -= 1; if depth == 0 { end = index; break; } }
                            }
                            let content = &content[..end];
                            let stateful = [":hover", ":focus", ":active", ":disabled", ":checked", "aria-checked=", "aria-disabled="].iter().any(|s| content.contains(s));
                            if stateful && content.contains(',') { other = true; }
                        }
                    }
                } else { other = true; }
            }
        }
        (relevant, other, negative)
    };
    fn resolved(arm: &str, parents: &[String], scopes: &[CssScopeContext]) -> Vec<String> {
        if parents.is_empty() {
            if scopes.is_empty() { return vec![arm.to_owned()]; }
            return vec![scope_rule_arm(arm)];
        }
        vec![compose_nested_selectors(arm, &parents.join(", "))]
    }
    fn partition(raw: &str, property: &str) -> Result<Option<String>, String> {
        let Ok(mut declarations) = DeclarationBlock::parse_string(raw, ParserOptions { error_recovery: false, ..Default::default() }) else { return Ok(None); };
        let original = declarations.clone();
        let property_id = PropertyId::from(property);
        declarations.remove(&property_id);
        if declarations == original { return Ok(None); }
        let mut kept_any_split_var = false;
        for decl in original.declarations.iter().chain(&original.important_declarations) {
            let decl_id = decl.property_id();
            if decl_id != property_id
                && property_id.longhands().is_none()
                && let Some(longhands) = decl_id.longhands()
                && longhands.contains(&property_id)
                && longhands.iter().any(|longhand| *longhand != property_id && decl.longhand(longhand).is_none())
            {
                let is_single_var_bg = property_id == PropertyId::from("background-color")
                    && decl_id == PropertyId::from("background")
                    && decl
                        .value_to_css_string(PrinterOptions::default())
                        .ok()
                        .is_some_and(|v| {
                            let t = v.trim();
                            t.starts_with("var(") && t.ends_with(')') && !t.contains(',')
                        });
                if is_single_var_bg {
                    kept_any_split_var = true;
                    continue;
                }
                return Err("This variable shorthand cannot be split safely.".into());
            }
        }
        if kept_any_split_var {
            declarations.declarations.retain(|d| d.property_id() != PropertyId::from("background"));
            declarations.important_declarations.retain(|d| d.property_id() != PropertyId::from("background"));
        }
        declarations.to_css_string(PrinterOptions::default()).map(Some).map_err(|_| "Could not retain the remaining CSS declarations.".into())
    }
    fn only_property(raw: &str, property: &str) -> Result<String, String> {
        let original = DeclarationBlock::parse_string(raw, ParserOptions::default())
            .map_err(|_| "Could not read the resting declarations.".to_owned())?;
        let id = PropertyId::from(property);
        fn select<'i>(list: &[Property<'i>], id: &PropertyId<'_>) -> Result<Vec<Property<'i>>, String> {
            let mut out = Vec::new();
            for decl in list {
                let decl_id = decl.property_id();
                if decl_id == *id || id.longhands().is_some_and(|props| props.contains(&decl_id)) { out.push(decl.clone()); }
                else if decl_id.longhands().is_some_and(|props| props.contains(id)) {
                    out.push(decl.longhand(id).ok_or_else(|| "This variable shorthand cannot be split safely.".to_owned())?);
                }
            }
            Ok(out)
        }
        let kept = DeclarationBlock { declarations: select(&original.declarations, &id)?, important_declarations: select(&original.important_declarations, &id)? };
        kept.to_css_string(PrinterOptions::default()).map_err(|_| "Could not restore the resting declarations.".into())
    }
    fn split_rule(
        raw_header: &str, body: &str, parents: &[String], scopes: &[CssScopeContext], property: &str,
        exclude: &str, include: &str, conditions: &[&str], matches: &impl Fn(&str,&[CssScopeContext])->(bool,bool,bool),
    ) -> Result<Option<String>, String> {
        let mut shared = Vec::new(); let mut local = Vec::new(); let mut rest = Vec::new();
        let mut mixed_states = false; let mut unsupported_negative = false;
        for arm in split_top_level_commas(raw_header) {
            let arm = arm.trim();
            let mut hit = false; let mut other = false; let mut negative = false;
            for full in resolved(arm, parents, scopes) {
                let (relevant, different, negated) = matches(&full, scopes); hit |= relevant; other |= different; negative |= negated;
            }
            if hit && !arm.contains(exclude) && !arm.contains(include) {
                mixed_states |= other;
                shared.push(format!("{arm}{exclude}"));
                local.push(format!("{arm}{include}"));
            } else if negative && !hit && !arm.contains(exclude) && !arm.contains(include) {
                if let Some(adapted) = restore_negative(arm, conditions, exclude) {
                    shared.push(format!("{arm}{exclude}"));
                    local.push(format!("{arm}{include}"));
                    rest.push(format!("{adapted}{include}"));
                } else { unsupported_negative = true; shared.push(arm.to_owned()); }
            } else { shared.push(arm.to_owned()); }
        }
        if local.is_empty() && rest.is_empty() && !unsupported_negative { return Ok(None); }
        let Some(retained) = partition(body, property)? else { return Ok(None); };
        if mixed_states && !unsupported_negative {
            let mut rewritten_local = Vec::new();
            let mut all_rewritable = true;
            for arm in &local {
                let mut stripped = arm.clone();
                for cond in conditions {
                    stripped = stripped
                        .replace(&format!("{cond},"), "")
                        .replace(&format!(", {cond}"), "")
                        .replace(&format!(",{cond}"), "");
                }
                if stripped != *arm {
                    rewritten_local.push(stripped);
                } else {
                    all_rewritable = false;
                }
            }
            if all_rewritable && !rewritten_local.is_empty() {
                let mut output = format!("{} {{{body}}}", shared.join(", "));
                if !retained.trim().is_empty() {
                    output.push_str(&format!("\n{} {{ {retained}; }}", local.join(", ")));
                }
                let kept = only_property(body, property)?;
                if !kept.trim().is_empty() {
                    output.push_str(&format!("\n{} {{ {kept}; }}", rewritten_local.join(", ")));
                }
                return Ok(Some(output));
            }
        }
        if mixed_states || unsupported_negative { return Err("This selector combines interacting states; edit its CSS to separate them.".into()); }
        let mut output = if local.is_empty() { format!("{raw_header}{{{body}}}") } else { format!("{} {{{body}}}", shared.join(", ")) };
        if !local.is_empty() && !retained.trim().is_empty() { output.push_str(&format!("\n{} {{ {retained}; }}", local.join(", "))); }
        if !rest.is_empty() {
            let kept = only_property(body, property)?;
            if !kept.trim().is_empty() { output.push_str(&format!("\n{} {{ {kept}; }}", rest.join(", "))); }
        }
        Ok(Some(output))
    }
    fn rewrite(
        source: &str, parents: &[String], scopes: &[CssScopeContext], property: &str, exclude: &str, include: &str,
        conditions: &[&str], matches: &impl Fn(&str,&[CssScopeContext])->(bool,bool,bool),
    ) -> Result<String, String> {
        let blocks = crate::page_code::scan_blocks(source);
        let mut out = String::with_capacity(source.len()); let mut cursor = 0;
        let chunk = |raw: &str, out: &mut String| -> Result<(),String> {
            if !parents.is_empty() || !scopes.is_empty() {
                if let Some(next) = split_rule("&", raw, parents, scopes, property, exclude, include, conditions, matches)? {
                    out.push_str(&next); return Ok(());
                }
            }
            out.push_str(raw); Ok(())
        };
        for block in blocks {
            chunk(&source[cursor..block.header_start], &mut out)?;
            let header = &source[block.header_start..block.header_end];
            let body = &source[block.body_start..block.body_end];
            let h = header.trim();
            if h.starts_with("@scope") {
                let fake = format!("{h} {{ ._desegnos_scope_probe {{ opacity: 1 }} }}");
                let fake = if parents.is_empty() { fake } else { format!("{} {{{fake}}}", parents.join(",")) };
                let fake = if scopes.is_empty() { fake } else { format!("@scope (._desegnos_context) {{{fake}}}") };
                let parsed = CssDocument::parse(&fake);
                if let Some(scope) = parsed.rules.first().and_then(|rule| rule.scopes.last()) {
                    let mut next_scopes=scopes.to_vec(); next_scopes.push(scope.clone());
                    let next = rewrite(body, &[], &next_scopes, property, exclude, include, conditions, matches)?;
                    out.push_str(header); out.push('{'); out.push_str(&next); out.push('}');
                } else { out.push_str(&source[block.header_start..block.block_end]); }
            } else if ["@container", "@media", "@supports", "@layer"].iter().any(|at| h.starts_with(at)) {
                let next = rewrite(body, parents, scopes, property, exclude, include, conditions, matches)?;
                out.push_str(header); out.push('{'); out.push_str(&next); out.push('}');
            } else if !h.starts_with('@') {
                if crate::page_code::scan_blocks(body).is_empty() {
                    if let Some(next) = split_rule(header, body, parents, scopes, property, exclude, include, conditions, matches)? { out.push_str(&next); }
                    else { out.push_str(&source[block.header_start..block.block_end]); }
                } else {
                    let next_parents: Vec<_> = split_top_level_commas(header).into_iter().flat_map(|arm| resolved(arm.trim(), parents, scopes)).collect();
                    let next = rewrite(body, &next_parents, scopes, property, exclude, include, conditions, matches)?;
                    out.push_str(header); out.push('{'); out.push_str(&next); out.push('}');
                }
            } else { out.push_str(&source[block.header_start..block.block_end]); }
            cursor = block.block_end;
        }
        chunk(&source[cursor..], &mut out)?;
        Ok(out)
    }
    let next = rewrite(css, &[], &[], property, &exclude, &include, state_conditions, &matches)?;
    Ok((next != css).then_some(next))
}

fn rest_override_guard(id: Uuid, child: bool) -> String {
    let hook = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
    let subject = if child {
        format!(":is({hook}){}", crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX)
    } else { hook };
    format!(":where({subject}):where(*)")
}

pub fn css_properties_overlap(a: &str, b: &str) -> bool {
    declaration_covers_property(a, b)
}

pub(crate) fn strip_pseudo_element_for_dom_match(selector: &str) -> String {
    let bytes = selector.as_bytes();
    let mut out = String::with_capacity(selector.len());
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            out.push(b as char);
            if b == b'\\' && i + 1 < bytes.len() {
                i += 1;
                out.push(bytes[i] as char);
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
            out.push('(');
            i += 1;
            continue;
        }
        if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
            out.push(')');
            i += 1;
            continue;
        }
        if b == b'[' {
            bracket_depth += 1;
            out.push('[');
            i += 1;
            continue;
        }
        if b == b']' {
            bracket_depth = bracket_depth.saturating_sub(1);
            out.push(']');
            i += 1;
            continue;
        }
        if paren_depth == 0 && bracket_depth == 0 && b == b':' {
            let is_double = bytes.get(i + 1) == Some(&b':');
            let legacy_len = if !is_double {
                [":before", ":after", ":first-line", ":first-letter"]
                    .iter()
                    .find_map(|tok| {
                        let rest = selector.get(i..)?;
                        if rest.len() >= tok.len()
                            && rest[..tok.len()].eq_ignore_ascii_case(tok)
                            && rest.as_bytes().get(tok.len()).is_none_or(|next| {
                                !next.is_ascii_alphanumeric() && *next != b'-' && *next != b'_'
                            })
                        {
                            Some(tok.len())
                        } else {
                            None
                        }
                    })
            } else {
                None
            };
            if is_double {
                i += 2;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'(') {
                    let mut depth = 1usize;
                    i += 1;
                    while i < bytes.len() && depth > 0 {
                        match bytes[i] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                }
                if out.trim().is_empty() {
                    out.push('*');
                }
                continue;
            }
            if let Some(len) = legacy_len {
                i += len;
                if out.trim().is_empty() {
                    out.push('*');
                }
                continue;
            }
        }
        let ch = selector[i..].chars().next().expect("in range");
        out.push(ch);
        i += ch.len_utf8();
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "*".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn selector_pseudo_element_tag(full_selector: &str) -> Option<String> {
    let lower = full_selector.to_ascii_lowercase();
    if let Some(idx) = lower.rfind("::") {
        let name: String = lower[idx + 2..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            return Some(name);
        }
    }
    for (tok, norm) in [
        (":before", "before"),
        (":after", "after"),
        (":first-line", "first-line"),
        (":first-letter", "first-letter"),
    ] {
        if lower.ends_with(tok) {
            return Some(norm.to_owned());
        }
    }
    None
}

fn match_arm_nodes(
    dom: &dom_query::Document,
    arm: &CssSelectorArm,
) -> Option<std::collections::HashSet<dom_query::NodeId>> {
    let base = strip_pseudo_element_for_dom_match(arm.base_selector.trim());
    if base.is_empty() {
        return None;
    }
    let matcher = dom_query::Matcher::new(&base).ok()?;
    Some(dom.select_matcher(&matcher).nodes().iter().map(|n| n.id).collect())
}

pub fn css_selectors_overlap(html: &str, sel_a: &str, sel_b: &str) -> bool {
    let dom = dom_query::Document::from(html);
    let match_nodes = |sel: &str| -> Option<std::collections::HashSet<dom_query::NodeId>> {
        let parsed = CssDocument::parse(&format!("{sel} {{ color: red; }}"));
        if parsed.rules.is_empty() {
            return None;
        }
        let mut ids = std::collections::HashSet::new();
        for arm in &parsed.rules[0].selectors {
            ids.extend(match_arm_nodes(&dom, arm)?);
        }
        Some(ids)
    };
    match (match_nodes(sel_a), match_nodes(sel_b)) {
        (Some(a), Some(b)) => a.iter().any(|id| b.contains(id)),
        _ => true,
    }
}

pub fn css_selectors_overlap_for_props(html: &str, sel_a: &str, sel_b: &str) -> bool {
    let dom = dom_query::Document::from(html);
    let parsed_a = CssDocument::parse(&format!("{sel_a} {{ color: red; }}"));
    let parsed_b = CssDocument::parse(&format!("{sel_b} {{ color: red; }}"));
    if parsed_a.rules.is_empty() || parsed_b.rules.is_empty() {
        return true;
    }
    for arm_a in &parsed_a.rules[0].selectors {
        let Some(nodes_a) = match_arm_nodes(&dom, arm_a) else {
            return true;
        };
        let a_rest = arm_a.states.is_empty() && !arm_a.has_non_base_pseudo && !arm_a.has_negated_dynamic;
        let a_pseudo = selector_pseudo_element_tag(&arm_a.full_selector);
        for arm_b in &parsed_b.rules[0].selectors {
            let Some(nodes_b) = match_arm_nodes(&dom, arm_b) else {
                return true;
            };
            if !nodes_a.iter().any(|id| nodes_b.contains(id)) {
                continue;
            }
            if a_pseudo != selector_pseudo_element_tag(&arm_b.full_selector) {
                continue;
            }
            let b_rest = arm_b.states.is_empty() && !arm_b.has_non_base_pseudo && !arm_b.has_negated_dynamic;
            if a_rest != b_rest {
                continue;
            }
            if !a_rest
                && !arm_a.has_non_base_pseudo
                && !arm_a.has_negated_dynamic
                && !arm_b.has_non_base_pseudo
                && !arm_b.has_negated_dynamic
                && arm_a.states != arm_b.states
            {
                continue;
            }
            return true;
        }
    }
    false
}

pub fn css_var_rule_reaches_selector(html: &str, var_sel: &str, target_sel: &str) -> bool {
    let dom = dom_query::Document::from(html);
    let parsed_v = CssDocument::parse(&format!("{var_sel} {{ color: red; }}"));
    let parsed_t = CssDocument::parse(&format!("{target_sel} {{ color: red; }}"));
    if parsed_v.rules.is_empty() || parsed_t.rules.is_empty() {
        return true;
    }
    let mut var_nodes = std::collections::HashSet::new();
    for arm in &parsed_v.rules[0].selectors {
        if arm.is_root || arm.base_selector.trim() == "*" {
            return true;
        }
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        var_nodes.extend(nodes);
    }
    let mut target_nodes = std::collections::HashSet::new();
    for arm in &parsed_t.rules[0].selectors {
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        target_nodes.extend(nodes);
    }
    for tid in target_nodes {
        if var_nodes.contains(&tid) {
            return true;
        }
        let mut cur = dom.tree.get(&tid).and_then(|n| n.parent());
        while let Some(p) = cur {
            if var_nodes.contains(&p.id) {
                return true;
            }
            cur = p.parent();
        }
    }
    false
}

fn is_non_inherited_var_value(raw: &str) -> bool {
    let clean = strip_css_important(raw).trim().to_ascii_lowercase();
    !clean.is_empty()
        && !matches!(
            clean.as_str(),
            "inherit" | "unset" | "revert" | "revert-layer"
        )
}

pub fn css_var_source_reaches_consumer_unshadowed(
    html: &str,
    css: &str,
    var_sel: &str,
    target_sel: &str,
    var_name: &str,
    target_media: &[String],
) -> bool {
    let dom = dom_query::Document::from(html);
    let parsed_v = CssDocument::parse(&format!("{var_sel} {{ color: red; }}"));
    let parsed_t = CssDocument::parse(&format!("{target_sel} {{ color: red; }}"));
    if parsed_v.rules.is_empty() || parsed_t.rules.is_empty() {
        return true;
    }
    let mut var_is_root = false;
    let mut var_nodes = std::collections::HashSet::new();
    for arm in &parsed_v.rules[0].selectors {
        if arm.is_root || arm.base_selector.trim() == "*" {
            var_is_root = true;
            continue;
        }
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        var_nodes.extend(nodes);
    }
    let mut target_nodes = std::collections::HashSet::new();
    for arm in &parsed_t.rules[0].selectors {
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        target_nodes.extend(nodes);
    }
    if target_nodes.is_empty() {
        return false;
    }
    let mut combined_css = css.to_owned();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let doc = CssDocument::parse(&combined_css);
    let mut shadow_nodes = std::collections::HashSet::new();
    for node in dom.select("[style]").nodes() {
        if let Some(st) = node.attr("style")
            && parse_inline_style_declarations(&st)
                .iter()
                .any(|d| d.property == var_name && is_non_inherited_var_value(&d.value))
        {
            shadow_nodes.insert(node.id);
        }
    }
    for rule in &doc.rules {
        if !css_media_conditions_cover(&rule.media_conditions, target_media) {
            continue;
        }
        if !rule
            .declarations
            .iter()
            .any(|d| d.property == var_name && is_non_inherited_var_value(&d.value))
        {
            continue;
        }
        for arm in &rule.selectors {
            if !arm.states.is_empty() || arm.has_non_base_pseudo {
                continue;
            }
            if arm.is_root || arm.base_selector.trim() == "*" {
                continue;
            }
            if let Some(nodes) = match_arm_nodes(&dom, arm) {
                shadow_nodes.extend(nodes);
            }
        }
    }
    for tid in target_nodes {
        let mut cur = dom.tree.get(&tid);
        let mut shadowed = false;
        while let Some(node) = cur {
            if node.is_element() {
                if !var_is_root && var_nodes.contains(&node.id) {
                    return true;
                }
                if shadow_nodes.contains(&node.id) {
                    shadowed = true;
                    break;
                }
            }
            cur = node.parent();
        }
        if !shadowed && var_is_root {
            return true;
        }
    }
    false
}

pub fn css_subtree_uses_any_var(
    html: &str,
    css: &str,
    root_sel: &str,
    vars: &std::collections::BTreeSet<String>,
    target_media: &[String],
) -> bool {
    if vars.is_empty() {
        return false;
    }
    let dom = dom_query::Document::from(html);
    let parsed_r = CssDocument::parse(&format!("{root_sel} {{ color: red; }}"));
    if parsed_r.rules.is_empty() {
        return true;
    }
    let mut subtree = std::collections::HashSet::new();
    for arm in &parsed_r.rules[0].selectors {
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        for nid in nodes {
            if subtree.insert(nid)
                && let Some(n) = dom.tree.get(&nid)
            {
                for desc in n.descendants_it() {
                    if desc.is_element() {
                        subtree.insert(desc.id);
                    }
                }
            }
        }
    }
    if subtree.is_empty() {
        return false;
    }
    for nid in &subtree {
        if let Some(st) = dom.tree.get(nid).and_then(|n| n.attr("style"))
            && css_value_references_any_var(&st, vars)
        {
            return true;
        }
    }
    let mut combined_css = css.to_owned();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let doc = CssDocument::parse(&combined_css);
    for rule in &doc.rules {
        if !css_media_conditions_overlap(&rule.media_conditions, target_media) {
            continue;
        }
        if !rule
            .declarations
            .iter()
            .any(|d| css_value_references_any_var(&d.value, vars))
        {
            continue;
        }
        for arm in &rule.selectors {
            if arm.is_root || arm.base_selector.trim() == "*" {
                return true;
            }
            let Some(nodes) = match_arm_nodes(&dom, arm) else {
                return true;
            };
            if nodes.iter().any(|nid| subtree.contains(nid)) {
                return true;
            }
        }
    }
    false
}

pub fn css_value_references_any_var(
    value: &str,
    vars: &std::collections::BTreeSet<String>,
) -> bool {
    if vars.is_empty() || !value.contains("--") {
        return false;
    }
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if &bytes[i..i + 2] == b"--" {
            let preceded_by_ident = i > 0
                && (bytes[i - 1].is_ascii_alphanumeric()
                    || matches!(bytes[i - 1], b'-' | b'_'));
            let start = i;
            i += 2;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_'))
            {
                i += 1;
            }
            if !preceded_by_ident && i > start + 2 && vars.contains(&value[start..i]) {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

pub fn css_inline_style_uses_var(
    html: &str,
    prop_sel: &str,
    prop_name: &str,
    vars: &std::collections::BTreeSet<String>,
) -> bool {
    if !html.contains("style=") || vars.is_empty() {
        return false;
    }
    let dom = dom_query::Document::from(html);
    let parsed = CssDocument::parse(&format!("{prop_sel} {{ color: red; }}"));
    if parsed.rules.is_empty() {
        return true;
    }
    for arm in &parsed.rules[0].selectors {
        let Some(nodes) = match_arm_nodes(&dom, arm) else {
            return true;
        };
        for nid in nodes {
            if let Some(st) = dom.tree.get(&nid).and_then(|n| n.attr("style")) {
                for decl in parse_inline_style_declarations(&st) {
                    if declaration_covers_property(&decl.property, prop_name)
                        && css_value_references_any_var(&decl.value, vars)
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub(crate) fn declaration_covers_property(decl: &str, property: &str) -> bool {
    if decl == property || decl == "all" {
        return true;
    }
    let shorthand_covers = |sh: &str, lh: &str| -> bool {
        match sh {
            "background" => matches!(
                lh,
                "background-color"
                    | "background-image"
                    | "background-position"
                    | "background-position-x"
                    | "background-position-y"
                    | "background-size"
                    | "background-repeat"
                    | "background-attachment"
                    | "background-origin"
                    | "background-clip"
            ),
            "background-position" => matches!(lh, "background-position-x" | "background-position-y"),
            "font" => matches!(
                lh,
                "font-style"
                    | "font-variant"
                    | "font-variant-numeric"
                    | "font-weight"
                    | "font-stretch"
                    | "font-size"
                    | "line-height"
                    | "font-family"
                    | "font-feature-settings"
            ),
            "font-variant" => lh == "font-variant-numeric",
            "border" => lh.starts_with("border-") && !lh.contains("radius"),
            "border-top" => lh.starts_with("border-top-"),
            "border-right" => lh.starts_with("border-right-"),
            "border-bottom" => lh.starts_with("border-bottom-"),
            "border-left" => lh.starts_with("border-left-"),
            "border-width" => matches!(lh, "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width"),
            "border-style" => matches!(lh, "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style"),
            "border-color" => matches!(lh, "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color"),
            "border-radius" => matches!(lh, "border-top-left-radius" | "border-top-right-radius" | "border-bottom-right-radius" | "border-bottom-left-radius"),
            "padding" => matches!(lh, "padding-top" | "padding-right" | "padding-bottom" | "padding-left" | "padding-inline" | "padding-block" | "padding-inline-start" | "padding-inline-end" | "padding-block-start" | "padding-block-end"),
            "padding-inline" => matches!(lh, "padding-left" | "padding-right" | "padding-inline-start" | "padding-inline-end"),
            "padding-block" => matches!(lh, "padding-top" | "padding-bottom" | "padding-block-start" | "padding-block-end"),
            "padding-inline-start" => lh == "padding-left",
            "padding-inline-end" => lh == "padding-right",
            "padding-block-start" => lh == "padding-top",
            "padding-block-end" => lh == "padding-bottom",
            "margin" => matches!(lh, "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "margin-inline" | "margin-block" | "margin-inline-start" | "margin-inline-end" | "margin-block-start" | "margin-block-end"),
            "margin-inline" => matches!(lh, "margin-left" | "margin-right" | "margin-inline-start" | "margin-inline-end"),
            "margin-block" => matches!(lh, "margin-top" | "margin-bottom" | "margin-block-start" | "margin-block-end"),
            "margin-inline-start" => lh == "margin-left",
            "margin-inline-end" => lh == "margin-right",
            "margin-block-start" => lh == "margin-top",
            "margin-block-end" => lh == "margin-bottom",
            "inset" => matches!(lh, "top" | "right" | "bottom" | "left"),
            "inset-inline" => matches!(lh, "left" | "right"),
            "inset-block" => matches!(lh, "top" | "bottom"),
            "gap" => matches!(lh, "row-gap" | "column-gap"),
            "overflow" => matches!(lh, "overflow-x" | "overflow-y"),
            "flex" => matches!(lh, "flex-grow" | "flex-shrink" | "flex-basis"),
            "flex-flow" => matches!(lh, "flex-direction" | "flex-wrap"),
            "grid" => lh.starts_with("grid-template") || lh.starts_with("grid-auto"),
            "grid-template" => matches!(lh, "grid-template-columns" | "grid-template-rows" | "grid-template-areas"),
            "grid-column" => matches!(lh, "grid-column-start" | "grid-column-end"),
            "grid-row" => matches!(lh, "grid-row-start" | "grid-row-end"),
            "list-style" => matches!(lh, "list-style-type" | "list-style-position" | "list-style-image"),
            "text-decoration" => matches!(lh, "text-decoration-line" | "text-decoration-color" | "text-decoration-style" | "text-decoration-thickness"),
            "text-wrap" => matches!(lh, "text-wrap-mode" | "text-wrap-style"),
            "white-space" => lh == "text-wrap-mode",
            "outline" => matches!(lh, "outline-width" | "outline-style" | "outline-color"),
            "place-items" => matches!(lh, "align-items" | "justify-items"),
            "place-content" => matches!(lh, "align-content" | "justify-content"),
            "place-self" => matches!(lh, "align-self" | "justify-self"),
            _ => false,
        }
    };
    if shorthand_covers(decl, property) || shorthand_covers(property, decl) {
        return true;
    }
    let decl_id = PropertyId::from(decl);
    let prop_id = PropertyId::from(property);
    decl_id.longhands().is_some_and(|props| props.contains(&prop_id))
        || prop_id.longhands().is_some_and(|props| props.contains(&decl_id))
}

pub(crate) enum AncestorStateVars {
    None,
    Selectors(Vec<String>),
    Unsupported,
}

fn collect_mutated_var_closure<'a>(
    doc: &'a CssDocument,
    seed_vars: &std::collections::BTreeSet<&'a str>,
) -> std::collections::BTreeSet<&'a str> {
    let mut closure = seed_vars.clone();
    loop {
        let before = closure.len();
        for rule in &doc.rules {
            for d in &rule.declarations {
                if d.property.starts_with("--")
                    && !closure.contains(d.property.as_str())
                    && closure.iter().any(|v| d.value.contains(v))
                {
                    closure.insert(d.property.as_str());
                }
            }
        }
        if closure.len() == before {
            break;
        }
    }
    closure
}

fn selector_has_non_subject_state(full_selector: &str) -> bool {
    let bytes = full_selector.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut last_comb_end = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i = (i + 2).min(bytes.len());
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                b' ' | b'\t' | b'>' | b'+' | b'~' if depth == 0 => {
                    let mut j = i + 1;
                    while j < bytes.len()
                        && matches!(bytes[j], b' ' | b'\t' | b'>' | b'+' | b'~')
                    {
                        j += 1;
                    }
                    if j < bytes.len() {
                        last_comb_end = Some(i);
                    }
                    i = j;
                    continue;
                }
                _ => {}
            }
        }
        i += 1;
    }
    let Some(comb_pos) = last_comb_end else {
        return false;
    };
    let prefix_lower = full_selector[..comb_pos].to_ascii_lowercase();
    selector_contains_dynamic_state(&prefix_lower)
}

fn is_inherited_css_wide_keyword(value: &str) -> bool {
    let clean = strip_css_important(value).trim();
    clean.eq_ignore_ascii_case("inherit")
        || clean.eq_ignore_ascii_case("unset")
        || clean.eq_ignore_ascii_case("revert")
        || clean.eq_ignore_ascii_case("revert-layer")
}

type VarCascadePriority = (bool, bool, i64, (u32, u32, u32), usize);

fn var_cascade_priority(
    important: bool,
    inline: bool,
    layer_rank: Option<usize>,
    specificity: (u32, u32, u32),
    order: usize,
) -> VarCascadePriority {
    let layer_prio = match (important, layer_rank) {
        (false, None) => i64::MAX,
        (false, Some(rank)) => rank as i64,
        (true, None) => i64::MIN,
        (true, Some(rank)) => -(rank as i64),
    };
    (important, inline, layer_prio, specificity, order)
}

fn node_inline_var_decl(node: dom_query::NodeRef<'_>, var_name: &str) -> Option<(bool, bool)> {
    let style_attr = node.attr("style")?;
    let mut best: Option<(bool, bool)> = None;
    for d in parse_inline_style_declarations(&style_attr) {
        if d.property == var_name {
            let cand = (d.important, !is_inherited_css_wide_keyword(&d.value));
            if best.is_none_or(|prev| cand.0 >= prev.0) {
                best = Some(cand);
            }
        }
    }
    best
}

fn var_shadowed_between(
    doc: &CssDocument,
    dom: &dom_query::Document,
    chain: &[dom_query::NodeRef<'_>],
    stop_before_idx: Option<usize>,
    var_name: &str,
    viewport_width_px: f64,
) -> bool {
    let limit = stop_before_idx.unwrap_or(chain.len());
    let inline_order = doc.rules.len();
    for node in &chain[..limit] {
        let mut winning_rest: Option<(VarCascadePriority, bool)> =
            node_inline_var_decl(*node, var_name).map(|(imp, non_inherited)| {
                (
                    var_cascade_priority(imp, true, None, (0, 0, 0), inline_order),
                    non_inherited,
                )
            });
        let mut best_state_prio: Option<VarCascadePriority> = None;
        for (rule_idx, rule) in doc.rules.iter().enumerate() {
            if !rule.media_applies(viewport_width_px) {
                continue;
            }
            let mut best_decl: Option<(bool, bool)> = None;
            for d in &rule.declarations {
                if d.property == var_name {
                    let cand = (d.important, !is_inherited_css_wide_keyword(&d.value));
                    if best_decl.is_none_or(|prev| cand.0 >= prev.0) {
                        best_decl = Some(cand);
                    }
                }
            }
            let Some((important, non_inherited_def)) = best_decl else {
                continue;
            };
            for arm in &rule.selectors {
                let base = arm.base_selector.trim();
                if base.is_empty() {
                    continue;
                }
                if dom
                    .try_select(base)
                    .is_some_and(|set| set.nodes().iter().any(|n| n.id == node.id))
                {
                    let key = var_cascade_priority(
                        important,
                        false,
                        rule.layer_rank,
                        arm.specificity,
                        rule_idx,
                    );
                    if arm.states.is_empty() && !arm.has_non_base_pseudo && !arm.has_negated_dynamic {
                        if winning_rest.is_none_or(|(prev, _)| key >= prev) {
                            winning_rest = Some((key, non_inherited_def));
                        }
                    } else if best_state_prio.is_none_or(|prev| key >= prev) {
                        best_state_prio = Some(key);
                    }
                }
            }
        }
        if let Some((rest_prio, true)) = winning_rest
            && best_state_prio.is_none_or(|sp| sp < rest_prio)
        {
            return true;
        }
    }
    false
}

fn eval_dynamic_component_at_rest<'i>(
    component: &Component<'i>,
    nodes: &[dom_query::NodeRef<'_>],
) -> Option<bool> {
    match component {
        Component::PseudoElement(_) => Some(true),
        Component::NonTSPseudoClass(pseudo) => match pseudo {
            PseudoClass::Hover
            | PseudoClass::Focus
            | PseudoClass::FocusVisible
            | PseudoClass::FocusWithin
            | PseudoClass::Active
            | PseudoClass::Visited
            | PseudoClass::Target
            | PseudoClass::UserValid
            | PseudoClass::UserInvalid
            | PseudoClass::PlaceholderShown(_)
            | PseudoClass::Autofill(_)
            | PseudoClass::Fullscreen(_)
            | PseudoClass::Modal
            | PseudoClass::PopoverOpen
            | PseudoClass::Indeterminate => Some(false),
            PseudoClass::Checked => Some(nodes.iter().any(|n| n.has_attr("checked"))),
            PseudoClass::Disabled => Some(nodes.iter().any(|n| n.has_attr("disabled"))),
            PseudoClass::Enabled => Some(nodes.iter().all(|n| !n.has_attr("disabled"))),
            PseudoClass::Required => Some(nodes.iter().any(|n| n.has_attr("required"))),
            PseudoClass::Optional => Some(nodes.iter().all(|n| !n.has_attr("required"))),
            PseudoClass::ReadOnly(_) => Some(nodes.iter().any(|n| n.has_attr("readonly"))),
            PseudoClass::ReadWrite(_) => Some(nodes.iter().all(|n| !n.has_attr("readonly"))),
            p if is_dynamic_pseudo_class(p) => None,
            _ => Some(true),
        },
        Component::AttributeInNoNamespaceExists { local_name, .. }
            if is_dynamic_state_attr_name(local_name.as_ref()) =>
        {
            Some(nodes.iter().any(|n| n.has_attr(local_name.as_ref())))
        }
        Component::AttributeInNoNamespace {
            local_name,
            operator,
            value,
            case_sensitivity,
            ..
        } if is_dynamic_state_attr_name(local_name.as_ref()) => {
            let ci = !matches!(
                case_sensitivity,
                parcel_selectors::attr::ParsedCaseSensitivity::CaseSensitive
            );
            Some(nodes.iter().any(|n| {
                n.attr(local_name.as_ref())
                    .is_some_and(|v| attr_op_matches(&v, value.as_ref(), *operator, ci))
            }))
        }
        Component::AttributeOther(attr)
            if attr.namespace.is_none()
                && is_dynamic_state_attr_name(attr.local_name_lower.as_ref()) =>
        {
            let name = attr.local_name_lower.as_ref();
            Some(nodes.iter().any(|n| match &attr.operation {
                parcel_selectors::attr::ParsedAttrSelectorOperation::Exists => n.has_attr(name),
                parcel_selectors::attr::ParsedAttrSelectorOperation::WithValue {
                    operator,
                    case_sensitivity,
                    expected_value,
                } => {
                    let ci = !matches!(
                        case_sensitivity,
                        parcel_selectors::attr::ParsedCaseSensitivity::CaseSensitive
                    );
                    n.attr(name)
                        .is_some_and(|v| attr_op_matches(&v, expected_value.as_ref(), *operator, ci))
                }
            }))
        }
        Component::Negation(list) => {
            let mut any_unknown = false;
            for sel in list.iter() {
                match eval_selector_at_rest(sel, nodes) {
                    Some(true) => return Some(false),
                    Some(false) => {}
                    None => any_unknown = true,
                }
            }
            if any_unknown { None } else { Some(true) }
        }
        Component::Is(list) | Component::Where(list) => {
            let mut any_unknown = false;
            for sel in list.iter() {
                match eval_selector_at_rest(sel, nodes) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => any_unknown = true,
                }
            }
            if any_unknown { None } else { Some(false) }
        }
        Component::Has(list) => {
            let mut all_false = true;
            for sel in list.iter() {
                let mut inner_always_false = false;
                for comp in sel.iter_raw_match_order() {
                    if matches!(
                        comp,
                        Component::NonTSPseudoClass(
                            PseudoClass::Hover
                                | PseudoClass::Focus
                                | PseudoClass::FocusVisible
                                | PseudoClass::FocusWithin
                                | PseudoClass::Active
                                | PseudoClass::Target
                        )
                    ) {
                        inner_always_false = true;
                        break;
                    }
                }
                if !inner_always_false {
                    all_false = false;
                    break;
                }
            }
            if all_false { Some(false) } else { None }
        }
        _ => Some(true),
    }
}

fn eval_selector_at_rest<'i>(
    selector: &lightningcss::selector::Selector<'i>,
    nodes: &[dom_query::NodeRef<'_>],
) -> Option<bool> {
    let mut all_true = true;
    for comp in selector.iter_raw_match_order() {
        match eval_dynamic_component_at_rest(comp, nodes) {
            Some(false) => return Some(false),
            Some(true) => {}
            None => all_true = false,
        }
    }
    if all_true { Some(true) } else { None }
}

fn selector_css_rest_truth(
    full_selector: &str,
    nodes: &[dom_query::NodeRef<'_>],
) -> Option<bool> {
    let css = format!("{full_selector} {{ color: red; }}");
    let Ok(sheet) = StyleSheet::parse(&css, stylesheet_parser_options()) else {
        return None;
    };
    let Some(CssRule::Style(style)) = sheet.rules.0.first() else {
        return None;
    };
    let mut any_unknown = false;
    for sel in style.selectors.0.iter() {
        match eval_selector_at_rest(sel, nodes) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => any_unknown = true,
        }
    }
    if any_unknown { None } else { Some(false) }
}

fn arm_active_at_rest_for_nodes(
    arm: &CssSelectorArm,
    nodes: &[dom_query::NodeRef<'_>],
) -> bool {
    if !arm.states.is_empty() || arm.has_non_base_pseudo || !arm.has_negated_dynamic {
        return false;
    }
    if let Some(truth) = selector_css_rest_truth(&arm.full_selector, nodes) {
        return truth;
    }
    if arm.negated_states.is_empty() {
        return false;
    }
    arm.negated_states.iter().all(|st| match st {
        InteractionState::Hover
        | InteractionState::Focus
        | InteractionState::FocusVisible
        | InteractionState::Active => true,
        InteractionState::Checked => nodes.iter().all(|n| !n.has_attr("checked")),
        InteractionState::Disabled => nodes.iter().all(|n| !n.has_attr("disabled")),
    })
}

pub(crate) fn ancestor_state_var_selectors(
    html: &str,
    css: &str,
    id: Uuid,
    property: &str,
    viewport_width_px: f64,
) -> AncestorStateVars {
    if html.trim().is_empty() || css.trim().is_empty() {
        return AncestorStateVars::None;
    }
    let mut combined_css = css.to_owned();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let doc = CssDocument::parse(&combined_css);
    let dom = dom_query::Document::from(html);
    let wrapped = crate::page_code::is_wrapped_control_html(html, id)
        && crate::page_code::is_wrapped_control_visual_property(property);
    let subject_sel = if wrapped {
        format!(
            r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
        )
    } else {
        format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)
    };
    let subject_nodes = dom.select(&subject_sel);
    let Some(&subject) = subject_nodes.nodes().first() else {
        return AncestorStateVars::None;
    };
    let mut chain = vec![subject];
    let mut cur = subject.parent();
    while let Some(p) = cur {
        if p.is_element() {
            chain.push(p);
        }
        cur = p.parent();
    }
    let ancestor_index: std::collections::HashMap<_, usize> = chain
        .iter()
        .enumerate()
        .skip(1)
        .map(|(idx, n)| (n.id, idx))
        .collect();

    let mut direct_non_subject_clauses: Vec<String> = Vec::new();
    let mut candidate_rules: Vec<(&CssRuleEntry, Vec<(String, Option<usize>)>)> = Vec::new();
    let mut seed_vars = std::collections::BTreeSet::new();
    for rule in &doc.rules {
        if !rule.media_applies(viewport_width_px) {
            continue;
        }
        let covers_prop = rule
            .declarations
            .iter()
            .any(|d| declaration_covers_property(&d.property, property));
        let declares_var = rule.declarations.iter().any(|d| d.property.starts_with("--"));
        if !covers_prop && !declares_var {
            continue;
        }
        let mut matched_clauses: Vec<(String, Option<usize>)> = Vec::new();
        for arm in &rule.selectors {
            if arm.states.is_empty() && !arm.has_non_base_pseudo && !arm.has_negated_dynamic {
                continue;
            }
            let base = arm.base_selector.trim();
            if base.is_empty() {
                continue;
            }
            let Some(set) = dom.try_select(base) else {
                continue;
            };
            let full = arm.full_selector.trim();
            let non_subj = selector_has_non_subject_state(full);
            let matches_subj_node = set.nodes().iter().any(|n| n.id == subject.id);
            let matches_subj = non_subj
                && matches_subj_node
                && !arm_active_at_rest_for_nodes(arm, &chain);
            let is_direct_extended_dynamic = matches_subj_node
                && !non_subj
                && !arm_active_at_rest_for_nodes(arm, &[subject])
                && ((arm.has_non_base_pseudo && arm.states.is_empty()) || arm.has_negated_dynamic);
            if covers_prop
                && (matches_subj || is_direct_extended_dynamic)
                && !direct_non_subject_clauses.iter().any(|s| s == full)
            {
                direct_non_subject_clauses.push(full.to_owned());
            }
            if declares_var {
                if let Some(anc_idx) = set
                    .nodes()
                    .iter()
                    .filter(|n| !arm_active_at_rest_for_nodes(arm, &[**n]))
                    .filter_map(|n| ancestor_index.get(&n.id).copied())
                    .min()
                {
                    let anc_slice = &chain[anc_idx..];
                    if !arm_active_at_rest_for_nodes(arm, anc_slice) {
                        matched_clauses.push((format!("{full} *"), Some(anc_idx)));
                    }
                }
                if matches_subj || is_direct_extended_dynamic {
                    matched_clauses.push((full.to_owned(), None));
                }
            }
        }
        if !matched_clauses.is_empty() {
            for d in &rule.declarations {
                if d.property.starts_with("--") {
                    seed_vars.insert(d.property.as_str());
                }
            }
            candidate_rules.push((rule, matched_clauses));
        }
    }
    let mut selectors = Vec::new();
    for sel in direct_non_subject_clauses {
        let lower = sel.to_ascii_lowercase();
        if lower.contains("::") || lower.contains(":before") || lower.contains(":after") {
            return AncestorStateVars::Unsupported;
        }
        if !selectors.contains(&sel) {
            selectors.push(sel);
        }
    }
    if seed_vars.is_empty() {
        return if selectors.is_empty() {
            AncestorStateVars::None
        } else {
            AncestorStateVars::Selectors(selectors)
        };
    }

    let mut effective_seed_vars = std::collections::BTreeSet::new();
    let mut active_rules: Vec<(&CssRuleEntry, Vec<String>)> = Vec::new();
    let decl_beats_inline = |var_name: &str, decl_important: bool| -> bool {
        match node_inline_var_decl(subject, var_name) {
            None => true,
            Some((_, false)) => true,
            Some((inline_imp, true)) => decl_important && !inline_imp,
        }
    };
    for (rule, clauses) in candidate_rules {
        let mut kept_clauses = Vec::new();
        for (clause, anc_idx) in clauses {
            let any_unshadowed = rule.declarations.iter().any(|d| {
                if !d.property.starts_with("--") {
                    return false;
                }
                match anc_idx {
                    Some(idx) => !var_shadowed_between(
                        &doc,
                        &dom,
                        &chain,
                        Some(idx),
                        &d.property,
                        viewport_width_px,
                    ),
                    None => decl_beats_inline(&d.property, d.important),
                }
            });
            if any_unshadowed {
                for d in &rule.declarations {
                    if d.property.starts_with("--") {
                        let ok = match anc_idx {
                            Some(idx) => !var_shadowed_between(
                                &doc,
                                &dom,
                                &chain,
                                Some(idx),
                                &d.property,
                                viewport_width_px,
                            ),
                            None => decl_beats_inline(&d.property, d.important),
                        };
                        if ok {
                            effective_seed_vars.insert(d.property.as_str());
                        }
                    }
                }
                kept_clauses.push(clause);
            }
        }
        if !kept_clauses.is_empty() {
            active_rules.push((rule, kept_clauses));
        }
    }
    if effective_seed_vars.is_empty() {
        return if selectors.is_empty() {
            AncestorStateVars::None
        } else {
            AncestorStateVars::Selectors(selectors)
        };
    }

    let all_vars = collect_mutated_var_closure(&doc, &effective_seed_vars);
    let inline_uses_var = subject.attr("style").is_some_and(|st| {
        crate::page_code::parse_declarations(&st).into_iter().any(|(k, v)| {
            declaration_covers_property(&k, property) && all_vars.iter().any(|var| v.contains(var))
        })
    });
    let rule_uses_var = doc.rules.iter().any(|rule| {
        if !rule.media_applies(viewport_width_px) {
            return false;
        }
        let uses_decl = rule.declarations.iter().any(|d| {
            declaration_covers_property(&d.property, property)
                && all_vars.iter().any(|v| d.value.contains(v))
        });
        uses_decl
            && rule.selectors.iter().any(|arm| {
                let base = arm.base_selector.trim();
                !base.is_empty()
                    && dom
                        .try_select(base)
                        .is_some_and(|set| set.nodes().iter().any(|n| n.id == subject.id))
            })
    });
    if inline_uses_var || rule_uses_var {
        for (rule, matched_sels) in active_rules {
            if !rule
                .declarations
                .iter()
                .any(|d| d.property.starts_with("--") && all_vars.contains(d.property.as_str()))
            {
                continue;
            }
            for sel in matched_sels {
                let lower = sel.to_ascii_lowercase();
                if lower.contains("::") || lower.contains(":before") || lower.contains(":after") {
                    return AncestorStateVars::Unsupported;
                }
                if !selectors.contains(&sel) {
                    selectors.push(sel);
                }
            }
        }
    }
    if selectors.is_empty() {
        AncestorStateVars::None
    } else {
        AncestorStateVars::Selectors(selectors)
    }
}

pub(crate) fn target_has_own_state_var_or_decl(
    html: &str,
    css: &str,
    id: Uuid,
    state: InteractionState,
    property: &str,
    viewport_width_px: f64,
) -> bool {
    let mut combined_css = css.to_owned();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let doc = CssDocument::parse(&combined_css);
    let dom = dom_query::Document::from(html);
    let wrapped = crate::page_code::is_wrapped_control_html(html, id)
        && crate::page_code::is_wrapped_control_visual_property(property);
    let subject_sel = if wrapped {
        format!(
            r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
        )
    } else {
        format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)
    };
    let subject_nodes = dom.select(&subject_sel);
    let Some(&subject) = subject_nodes.nodes().first() else {
        return false;
    };
    for rule in &doc.rules {
        if !rule.media_applies(viewport_width_px) {
            continue;
        }
        let touches = rule.declarations.iter().any(|d| {
            declaration_covers_property(&d.property, property) || d.property.starts_with("--")
        });
        if !touches {
            continue;
        }
        for arm in &rule.selectors {
            if !arm.states.contains(&state) {
                continue;
            }
            if selector_has_non_subject_state(&arm.full_selector) {
                continue;
            }
            let base = arm.base_selector.trim();
            if !base.is_empty()
                && dom
                    .try_select(base)
                    .is_some_and(|set| set.nodes().iter().any(|n| n.id == subject.id))
            {
                return true;
            }
        }
    }
    false
}

pub(crate) fn has_state_dependent_property_for_element(
    html: &str,
    css: &str,
    id: Uuid,
    property: &str,
    viewport_width_px: f64,
) -> bool {
    let mut combined_css = css.to_owned();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let doc = CssDocument::parse(&combined_css);
    let mut has_direct = false;
    let mut state_var_rules = Vec::new();
    for rule in &doc.rules {
        if !rule.media_applies(viewport_width_px) {
            continue;
        }
        if !rule
            .selectors
            .iter()
            .any(|arm| !arm.states.is_empty() || arm.has_non_base_pseudo || arm.has_negated_dynamic)
        {
            continue;
        }
        if rule.declarations.iter().any(|d| declaration_covers_property(&d.property, property)) {
            has_direct = true;
            break;
        }
        if rule.declarations.iter().any(|d| d.property.starts_with("--")) {
            state_var_rules.push(rule);
        }
    }
    if has_direct {
        return true;
    }
    if state_var_rules.is_empty() || html.trim().is_empty() {
        return false;
    }
    if !matches!(
        ancestor_state_var_selectors(html, css, id, property, viewport_width_px),
        AncestorStateVars::None
    ) {
        return true;
    }
    let dom = dom_query::Document::from(html);
    let wrapped = crate::page_code::is_wrapped_control_html(html, id)
        && crate::page_code::is_wrapped_control_visual_property(property);
    let subject_sel = if wrapped {
        format!(
            r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
        )
    } else {
        format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)
    };
    let subject_nodes = dom.select(&subject_sel);
    let Some(&subject) = subject_nodes.nodes().first() else {
        return false;
    };
    let mut mutated_vars = std::collections::BTreeSet::new();
    for rule in state_var_rules {
        let matches_subject_directly = rule.selectors.iter().any(|arm| {
            !selector_has_non_subject_state(&arm.full_selector) && {
                let base = arm.base_selector.trim();
                !base.is_empty()
                    && dom
                        .try_select(base)
                        .is_some_and(|set| set.nodes().iter().any(|n| n.id == subject.id))
            }
        });
        if matches_subject_directly {
            for d in &rule.declarations {
                if d.property.starts_with("--") {
                    let blocked_by_inline = node_inline_var_decl(subject, &d.property)
                        .is_some_and(|(inline_imp, non_inherited)| {
                            non_inherited && (inline_imp || !d.important)
                        });
                    if !blocked_by_inline {
                        mutated_vars.insert(d.property.as_str());
                    }
                }
            }
        }
    }
    if mutated_vars.is_empty() {
        return false;
    }
    let all_vars = collect_mutated_var_closure(&doc, &mutated_vars);
    let inline_uses = subject.attr("style").is_some_and(|st| {
        crate::page_code::parse_declarations(&st).into_iter().any(|(k, v)| {
            declaration_covers_property(&k, property) && all_vars.iter().any(|var| v.contains(var))
        })
    });
    inline_uses
        || doc.rules.iter().any(|rule| {
            rule.media_applies(viewport_width_px)
                && rule.declarations.iter().any(|d| {
                    declaration_covers_property(&d.property, property)
                        && all_vars.iter().any(|var| d.value.contains(var))
                })
        })
}

pub(crate) fn rest_priority_override_values(css: &str, id: Uuid) -> BTreeMap<String,String> {
    if !css.contains("@layer desegnos-rest-default") {return BTreeMap::new();}
    let guards=[rest_override_guard(id,false),rest_override_guard(id,true)];
    let mut out=BTreeMap::new();
    for block in crate::page_code::scan_blocks(css) {
        if css[block.header_start..block.header_end].trim()!="@layer desegnos-rest-default" {continue;}
        let body=&css[block.body_start..block.body_end];
        for b in crate::page_code::scan_blocks(body) {
            if guards.iter().any(|g|body[b.header_start..b.header_end].trim()==g)
                && let Ok(decls)=DeclarationBlock::parse_string(&body[b.body_start..b.body_end],ParserOptions::default())
            { for d in extract_declaration_block(&decls) {out.insert(d.property,d.value);} }
        }
    }
    out
}

pub(crate) fn remove_rest_priority_override(css: &str, id: Uuid, property: &str) -> String {
    if !css.contains(":where(*)") || !css.contains(&id.to_string()) {return css.to_owned();}
    let guards = [rest_override_guard(id,false),rest_override_guard(id,true)];
    fn walk(source: &str, guards: &[String], property: &str) -> String {
        let mut out=String::new(); let mut cursor=0;
        for block in crate::page_code::scan_blocks(source) {
            let header=&source[block.header_start..block.header_end];
            let body=&source[block.body_start..block.body_end];
            let owned = guards.iter().any(|g| header.trim_end().ends_with(g))
                && DeclarationBlock::parse_string(body,ParserOptions::default()).is_ok_and(|decls| {
                    let props=extract_declaration_block(&decls); props.len()==1 && props[0].property==property
                });
            out.push_str(&source[cursor..block.header_start]);
            if !owned {
                let next=walk(body,guards,property);
                if !header.trim().eq("@layer desegnos-rest-default") || !next.trim().is_empty() {
                    out.push_str(header);out.push('{');out.push_str(&next);out.push('}');
                }
            }
            cursor=block.block_end;
        }
        out.push_str(&source[cursor..]);out
    }
    let next=walk(css,&guards,property);
    if next.contains("@layer desegnos-rest-default {") {next}
    else {next.replace("@layer desegnos-rest-default;\n","")}
}

pub(crate) fn write_rest_priority_override(html:&str, css:&str, id:Uuid, property:&str, value:&str, wrapped:bool) -> Option<String> {
    let outer=rest_override_guard(id,false);
    let child=rest_override_guard(id,true);
    let mut selected=[false,false];
    struct Context<'a> { html:&'a str, id:Uuid, property:&'a str, value:&'a str, guards:[&'a str;2], wrapped:bool }
    fn match_subject(cx:&Context<'_>, selector:&str, scopes:&[CssScopeContext], child:bool)->bool {
        crate::authored_geometry::scoped_selector_matches_hook(cx.html,scopes,
            &format!("{selector}{}",cx.guards[usize::from(child)]),cx.id,child)
    }
    fn rest_rules(cx:&Context<'_>, raw:&str, selector:&str, parent:Option<&str>, scopes:&[CssScopeContext], selected:&mut[bool;2])->String {
        let Ok(decls)=DeclarationBlock::parse_string(raw,ParserOptions{error_recovery:false,..Default::default()}) else {return String::new()};
        let decls=extract_declaration_block(&decls);
        let Some(important)=decls.iter().filter(|d|declaration_covers_property(&d.property,cx.property)).map(|d|d.important).max() else{return String::new()};
        let mut out=String::new();
        for arm in split_top_level_commas(selector) {
            let arm=arm.trim();
            let full=if let Some(parent)=parent {compose_nested_selectors(arm,parent)}
                else if !scopes.is_empty(){scope_rule_arm(arm)}else{arm.to_owned()};
            let parsed=CssDocument::parse(&format!("{full}{{opacity:1}}"));
            if !parsed.rules.iter().any(|r|r.selectors.iter().any(|s|s.states.is_empty()&&!s.has_non_base_pseudo)) {continue;}
            for child in [false,true] {
                if child&&!cx.wrapped {continue}
                if match_subject(cx,&full,scopes,child) {
                    selected[usize::from(child)]=true;
                    out.push_str(&format!("\n{arm}{} {{ {}: {}{}; }}\n",cx.guards[usize::from(child)],cx.property,cx.value,if important{" !important"}else{""}));
                }
            }
        }
        out
    }
    fn walk(cx:&Context<'_>, source:&str, parent:Option<&str>, scopes:&[CssScopeContext], selected:&mut[bool;2], in_style:bool)->Option<String> {
        let mut out=String::new();let mut cursor=0;
        let chunk=|part:&str,out:&mut String,selected:&mut[bool;2]| {
            out.push_str(part);
            if in_style {
                let rules=rest_rules(cx,part,"&",parent,scopes,selected);
                if !rules.is_empty() && !part.trim_end().ends_with(';') {out.push(';');}
                out.push_str(&rules);
            }
        };
        for block in crate::page_code::scan_blocks(source) {
            chunk(&source[cursor..block.header_start],&mut out,selected);
            let header=&source[block.header_start..block.header_end];
            let body=&source[block.body_start..block.body_end];
            let h=header.trim();
            if h.starts_with("@scope") {
                let fake=format!("{h}{{._desegnos_scope_probe{{opacity:1}}}}");
                let fake=if let Some(p)=parent{format!("{p}{{{fake}}}")}else{fake};
                let fake=if scopes.is_empty(){fake}else{format!("@scope(._desegnos_context){{{fake}}}")};
                let parsed=CssDocument::parse(&fake);
                let scope=parsed.rules.first().and_then(|r|r.scopes.last())?;
                let mut next=scopes.to_vec();next.push(scope.clone());
                let body=walk(cx,body,None,&next,selected,false)?;
                out.push_str(header);out.push('{');out.push_str(&body);out.push('}');
            } else if ["@media","@container","@supports","@layer"].iter().any(|at|h.starts_with(at)) {
                let body=walk(cx,body,parent,scopes,selected,in_style)?;
                out.push_str(header);out.push('{');out.push_str(&body);out.push('}');
            } else if h.starts_with('@') {out.push_str(&source[block.header_start..block.block_end]);}
            else if crate::page_code::scan_blocks(body).is_empty() {
                out.push_str(&source[block.header_start..block.block_end]);
                out.push_str(&rest_rules(cx,body,h,parent,scopes,selected));
            } else {
                let full=if let Some(parent)=parent{compose_nested_selectors(h,parent)}
                    else if !scopes.is_empty(){split_top_level_commas(h).into_iter().map(|a|scope_rule_arm(a.trim())).collect::<Vec<_>>().join(", ")}
                    else{h.to_owned()};
                let body=walk(cx,body,Some(&full),scopes,selected,true)?;
                out.push_str(header);out.push('{');out.push_str(&body);out.push('}');
            }
            cursor=block.block_end;
        }
        chunk(&source[cursor..],&mut out,selected);
        Some(out)
    }
    let cx=Context{html,id,property,value,guards:[&outer,&child],wrapped};
    let mut out=walk(&cx,css,None,&[],&mut selected,false)?;
    if wrapped&&property=="opacity"&&selected==[true,true] {return None}
    let fallback=if wrapped&&!selected[0]{&child}else{&outer};
    let declaration="@layer desegnos-rest-default;";
    if !out.contains(declaration){out=crate::page_code::prepend_layer_declaration(&out,declaration);}
    out.push_str(&format!("\n@layer desegnos-rest-default {{ {fallback} {{ {property}: {value}; }} }}\n"));
    Some(out)
}

pub fn parse_inline_style_declarations(inline_css: &str) -> Vec<CssDeclaration> {
    if inline_css.trim().is_empty() {
        return Vec::new();
    }
    let options = ParserOptions {
        error_recovery: true,
        ..Default::default()
    };
    let Ok(attr) = StyleAttribute::parse(inline_css, options) else {
        return Vec::new();
    };
    extract_declaration_block(&attr.declarations)
}

fn convert_media_list(list: &MediaList<'_>) -> MediaQueryNode {
    if list.media_queries.is_empty() {
        return MediaQueryNode::Always(true);
    }
    MediaQueryNode::Any(list.media_queries.iter().map(convert_media_query).collect())
}

fn convert_media_query(mq: &MediaQuery<'_>) -> MediaQueryNode {
    let media_type = match mq.media_type {
        MediaType::All => MediaTypeKind::All,
        MediaType::Screen => MediaTypeKind::Screen,
        MediaType::Print => MediaTypeKind::Print,
        MediaType::Custom(_) => MediaTypeKind::Other,
    };
    let negated = mq.qualifier == Some(Qualifier::Not);
    let condition = mq.condition.as_ref().map(convert_media_condition);
    MediaQueryNode::Single {
        negated,
        media_type,
        condition,
    }
}

fn convert_container_condition(cond: &ContainerCondition<'_>) -> MediaCondNode {
    match cond {
        ContainerCondition::Feature(feature) => match feature {
            QueryFeature::Range { name, operator, value }
                if matches!(
                    name,
                    MediaFeatureName::Standard(
                        ContainerSizeFeatureId::Width | ContainerSizeFeatureId::InlineSize
                    )
                ) =>
            {
                length_to_px(value).map_or(MediaCondNode::Unsupported, |px| {
                    MediaCondNode::WidthRange { op: *operator, px }
                })
            }
            QueryFeature::Plain { name, value }
                if matches!(
                    name,
                    MediaFeatureName::Standard(
                        ContainerSizeFeatureId::Width | ContainerSizeFeatureId::InlineSize
                    )
                ) =>
            {
                length_to_px(value).map_or(MediaCondNode::Unsupported, |px| {
                    MediaCondNode::WidthRange {
                        op: MediaFeatureComparison::Equal,
                        px,
                    }
                })
            }
            QueryFeature::Interval {
                name,
                start,
                start_operator,
                end,
                end_operator,
            } if matches!(
                name,
                MediaFeatureName::Standard(
                    ContainerSizeFeatureId::Width | ContainerSizeFeatureId::InlineSize
                )
            ) =>
            {
                match (length_to_px(start), length_to_px(end)) {
                    (Some(start_px), Some(end_px)) => MediaCondNode::WidthInterval {
                        start_op: *start_operator,
                        start_px,
                        end_op: *end_operator,
                        end_px,
                    },
                    _ => MediaCondNode::Unsupported,
                }
            }
            _ => MediaCondNode::Unsupported,
        },
        ContainerCondition::Not(inner) => {
            MediaCondNode::Not(Box::new(convert_container_condition(inner)))
        }
        ContainerCondition::Operation { operator, conditions } => MediaCondNode::Operation {
            op: *operator,
            items: conditions.iter().map(convert_container_condition).collect(),
        },
        _ => MediaCondNode::Unsupported,
    }
}

fn convert_media_condition(cond: &MediaCondition<'_>) -> MediaCondNode {
    match cond {
        MediaCondition::Feature(feature) => convert_media_feature(feature),
        MediaCondition::Not(inner) => MediaCondNode::Not(Box::new(convert_media_condition(inner))),
        MediaCondition::Operation { operator, conditions } => MediaCondNode::Operation {
            op: *operator,
            items: conditions.iter().map(convert_media_condition).collect(),
        },
        MediaCondition::Unknown(_) => MediaCondNode::Unknown,
    }
}

fn length_to_px(value: &MediaFeatureValue<'_>) -> Option<f64> {
    let MediaFeatureValue::Length(len) = value else {
        return None;
    };
    match len {
        lightningcss::values::length::Length::Value(lv) => match lv {
            LengthValue::Px(v) => Some(f64::from(*v)),
            LengthValue::Rem(v) | LengthValue::Em(v) => Some(f64::from(*v) * 16.0),
            _ => None,
        },
        _ => None,
    }
}

fn convert_media_feature(feature: &QueryFeature<'_, MediaFeatureId>) -> MediaCondNode {
    match feature {
        QueryFeature::Range { name, operator, value }
            if matches!(name, MediaFeatureName::Standard(MediaFeatureId::Width)) =>
        {
            length_to_px(value).map_or(MediaCondNode::Unknown, |px| MediaCondNode::WidthRange {
                op: *operator,
                px,
            })
        }
        QueryFeature::Plain { name, value }
            if matches!(name, MediaFeatureName::Standard(MediaFeatureId::Width)) =>
        {
            length_to_px(value).map_or(MediaCondNode::Unknown, |px| MediaCondNode::WidthRange {
                op: MediaFeatureComparison::Equal,
                px,
            })
        }
        QueryFeature::Plain { name, value } => {
            let Ok(raw_name) = name.to_css_string(PrinterOptions::default()) else {
                return MediaCondNode::Unknown;
            };
            let Ok(raw_val) = value.to_css_string(PrinterOptions::default()) else {
                return MediaCondNode::Unknown;
            };
            let canon_name = raw_name.trim().to_ascii_lowercase();
            let canon_val = raw_val.trim().to_ascii_lowercase();
            if known_discrete_feature_domain(&canon_name).is_some() && !canon_val.is_empty() {
                MediaCondNode::Feature {
                    name: canon_name,
                    value: canon_val,
                }
            } else {
                MediaCondNode::Unknown
            }
        }
        QueryFeature::Interval {
            name,
            start,
            start_operator,
            end,
            end_operator,
        } if matches!(name, MediaFeatureName::Standard(MediaFeatureId::Width)) => {
            match (length_to_px(start), length_to_px(end)) {
                (Some(start_px), Some(end_px)) => MediaCondNode::WidthInterval {
                    start_op: *start_operator,
                    start_px,
                    end_op: *end_operator,
                    end_px,
                },
                _ => MediaCondNode::Unknown,
            }
        }
        _ => MediaCondNode::Unknown,
    }
}


pub fn strip_css_important(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((before, after)) = trimmed.rsplit_once('!')
        && after.trim().eq_ignore_ascii_case("important")
    {
        return before.trim();
    }
    trimmed
}

pub fn ensure_important(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.to_ascii_lowercase().ends_with("!important") {
        trimmed.to_owned()
    } else {
        format!("{trimmed} !important")
    }
}

fn parse_css_seconds(raw: &str) -> Option<f64> {
    let lower = raw.trim().to_ascii_lowercase();
    if let Some(ms) = lower.strip_suffix("ms") {
        ms.parse::<f64>().ok().map(|v| v / 1000.0)
    } else if let Some(s) = lower.strip_suffix('s') {
        s.parse::<f64>().ok()
    } else {
        None
    }
}

fn parse_px_token(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("px") {
        n.trim().parse::<f64>().ok().filter(|v| v.is_finite())
    } else if s == "0" {
        Some(0.0)
    } else {
        None
    }
}

pub fn parse_animation_fields(raw: &str) -> (String, f64, f64, &'static str, bool) {
    let first_anim = split_top_level_commas(raw).into_iter().next().unwrap_or(raw);
    let mut name = String::new();
    let mut times = Vec::new();
    let mut easing = "ease";
    let mut loop_forever = false;
    for tok in split_top_level_whitespace(first_anim) {
        let lower = tok.to_ascii_lowercase();
        if let Some(sec) = parse_css_seconds(&lower) {
            times.push(sec);
            continue;
        }
        match lower.as_str() {
            "ease" => easing = "ease",
            "ease-in" => easing = "ease-in",
            "ease-out" => easing = "ease-out",
            "ease-in-out" => easing = "ease-in-out",
            "linear" => easing = "linear",
            "infinite" => loop_forever = true,
            "normal" | "reverse" | "alternate" | "alternate-reverse" | "none" | "forwards"
            | "backwards" | "both" | "running" | "paused" => {}
            _ if lower.parse::<f64>().is_ok()
                || lower.starts_with("cubic-bezier(")
                || lower.starts_with("steps(") => {}
            _ if name.is_empty() => name = tok.to_owned(),
            _ => {}
        }
    }
    let dur = times.first().copied().unwrap_or(1.2);
    let delay = times.get(1).copied().unwrap_or(0.0);
    (name, dur, delay, easing, loop_forever)
}

pub fn format_animation_declaration(
    name: &str,
    dur: f64,
    delay: f64,
    easing: &str,
    loop_forever: bool,
) -> String {
    let fmt = |v: f64| {
        let rounded = (v * 100.0).round() / 100.0;
        if (rounded - rounded.round()).abs() < 0.005 {
            format!("{}s", rounded.round() as i64)
        } else {
            format!("{rounded}s")
        }
    };
    let tail = if loop_forever { "infinite" } else { "both" };
    format!("{name} {} {easing} {} {tail}", fmt(dur), fmt(delay))
}

pub fn parse_state_transform(
    decls: &BTreeMap<String, String>,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut scale_pct = None;
    let mut move_x = None;
    let mut move_y = None;
    if let Some(sc) = decls.get("scale") {
        let first = sc.split_whitespace().next().unwrap_or("");
        if let Some(pct) = first.strip_suffix('%') {
            if let Ok(v) = pct.parse::<f64>() {
                scale_pct = Some(v.round());
            }
        } else if let Ok(v) = first.parse::<f64>() {
            scale_pct = Some((v * 100.0).round());
        }
    }
    if let Some(tr) = decls.get("translate") {
        let mut parts = tr.split_whitespace();
        if let Some(px) = parts.next().and_then(parse_px_token) {
            move_x = Some(px);
        }
        if let Some(py) = parts.next().and_then(parse_px_token) {
            move_y = Some(py);
        }
    }
    if let Some(tf) = decls.get("transform") {
        let mut rest = tf.as_str();
        while let Some(open) = rest.find('(') {
            let fn_name = rest[..open]
                .split_whitespace()
                .last()
                .unwrap_or("")
                .to_ascii_lowercase();
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find(')') else {
                break;
            };
            let args = &after_open[..close];
            match fn_name.as_str() {
                "scale" | "scalex" | "scaley" => {
                    if let Some(first) = args.split(',').next()
                        && let Ok(v) = first.trim().parse::<f64>()
                    {
                        scale_pct = Some((v * 100.0).round());
                    }
                }
                "translatex" => {
                    if let Some(px) = parse_px_token(args) {
                        move_x = Some(px);
                    }
                }
                "translatey" => {
                    if let Some(py) = parse_px_token(args) {
                        move_y = Some(py);
                    }
                }
                "translate" => {
                    let mut parts = args.split(',');
                    if let Some(px) = parts.next().and_then(parse_px_token) {
                        move_x = Some(px);
                    }
                    if let Some(py) = parts.next().and_then(parse_px_token) {
                        move_y = Some(py);
                    }
                }
                _ => {}
            }
            rest = &after_open[close + 1..];
        }
    }
    (scale_pct, move_x, move_y)
}

pub fn format_state_transform(
    scale_pct: Option<f64>,
    move_x: Option<f64>,
    move_y: Option<f64>,
) -> Option<String> {
    let mut parts = Vec::new();
    let x = move_x.unwrap_or(0.0);
    let y = move_y.unwrap_or(0.0);
    if x.abs() >= 0.05 && y.abs() >= 0.05 {
        parts.push(format!("translate({}px, {}px)", x.round() as i64, y.round() as i64));
    } else if x.abs() >= 0.05 {
        parts.push(format!("translateX({}px)", x.round() as i64));
    } else if y.abs() >= 0.05 {
        parts.push(format!("translateY({}px)", y.round() as i64));
    }
    if let Some(pct) = scale_pct {
        let factor = (pct / 100.0 * 100.0).round() / 100.0;
        parts.push(format!("scale({factor})"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

pub fn parse_transition_fields(raw: &str) -> (&'static str, f64, &'static str) {
    let lower = raw.trim().to_ascii_lowercase();
    let prop = if lower.contains("background-color") || lower.contains("border-color") {
        "colors"
    } else if lower.contains("transform") && !lower.contains("opacity") {
        "transform"
    } else if lower.contains("opacity") && !lower.contains("transform") {
        "opacity"
    } else {
        "all"
    };
    let mut dur = 0.2f64;
    for tok in lower.split(|c: char| c.is_whitespace() || c == ',') {
        let tok = tok.trim();
        if let Some(ms) = tok.strip_suffix("ms").and_then(|v| v.parse::<f64>().ok()) {
            dur = (ms / 1000.0).clamp(0.05, 10.0);
            break;
        }
        if let Some(s) = tok.strip_suffix('s').and_then(|v| v.parse::<f64>().ok()) {
            dur = s.clamp(0.05, 10.0);
            break;
        }
    }
    let easing = if lower.contains("ease-in-out") {
        "ease-in-out"
    } else if lower.contains("ease-in") {
        "ease-in"
    } else if lower.contains("ease-out") {
        "ease-out"
    } else if lower.contains("linear") {
        "linear"
    } else {
        "ease"
    };
    (prop, dur, easing)
}

pub fn split_top_level_commas(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let piece = raw[start..idx].trim();
                if !piece.is_empty() {
                    parts.push(piece);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = raw[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn split_top_level_whitespace(raw: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut depth = 0usize;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    tokens.push(&raw[s..idx]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&raw[s..]);
    }
    tokens
}

fn is_css_time_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    if let Some(ms) = lower.strip_suffix("ms") {
        ms.parse::<f64>().is_ok_and(f64::is_finite)
    } else if let Some(s) = lower.strip_suffix('s') {
        s.parse::<f64>().is_ok_and(f64::is_finite)
    } else {
        false
    }
}

fn is_custom_timing_fn_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    lower.starts_with("steps(")
        || lower.starts_with("cubic-bezier(")
        || lower.starts_with("linear(")
}

fn is_timing_fn_token(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "ease" | "ease-in" | "ease-out" | "ease-in-out" | "linear" | "step-start" | "step-end"
    ) || is_custom_timing_fn_token(&lower)
}

pub fn parse_transition_custom_easing(raw: &str) -> Option<String> {
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.len() != 1 {
        return None;
    }
    for tok in split_top_level_whitespace(entries[0]) {
        if is_custom_timing_fn_token(tok) {
            return Some(tok.to_owned());
        }
    }
    None
}

pub fn replace_transition_duration_in_raw(raw: &str, new_dur: f64) -> String {
    let dur_str = format!("{}s", (new_dur * 100.0).round() / 100.0);
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.is_empty() {
        return format_transition_declaration("all", new_dur, "ease");
    }
    entries
        .into_iter()
        .map(|entry| {
            let mut tokens: Vec<String> = split_top_level_whitespace(entry)
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(pos) = tokens.iter().position(|t| is_css_time_token(t)) {
                tokens[pos] = dur_str.clone();
            } else if !tokens.is_empty() {
                tokens.insert(1, dur_str.clone());
            } else {
                tokens.push(dur_str.clone());
            }
            tokens.join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn replace_transition_easing_in_raw(raw: &str, new_easing: &str) -> String {
    let entries = split_top_level_commas(strip_css_important(raw));
    if entries.is_empty() {
        return format_transition_declaration("all", 0.2, new_easing);
    }
    entries
        .into_iter()
        .map(|entry| {
            let mut tokens: Vec<String> = split_top_level_whitespace(entry)
                .into_iter()
                .map(str::to_owned)
                .collect();
            if let Some(pos) = tokens.iter().position(|t| is_timing_fn_token(t)) {
                tokens[pos] = new_easing.to_owned();
            } else {
                tokens.push(new_easing.to_owned());
            }
            tokens.join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn format_transition_declaration(prop: &str, dur: f64, easing: &str) -> String {
    let dur_str = format!("{}s", (dur * 100.0).round() / 100.0);
    match prop {
        "colors" => format!(
            "background-color {dur_str} {easing}, color {dur_str} {easing}, border-color {dur_str} {easing}"
        ),
        "transform" => format!("transform {dur_str} {easing}"),
        "opacity" => format!("opacity {dur_str} {easing}"),
        _ => format!("all {dur_str} {easing}"),
    }
}

pub fn parse_outline_colour(raw: &str) -> Option<String> {
    if is_neutralized_css_value(raw) {
        return None;
    }
    let clean = strip_css_important(raw);
    for tok in clean.split_whitespace().rev() {
        if tok.starts_with('#')
            || tok.starts_with("rgb")
            || tok.starts_with("hsl")
            || tok.starts_with("var(")
        {
            return Some(tok.to_owned());
        }
    }
    Some(clean.to_owned())
}

pub fn is_neutralized_css_value(raw: &str) -> bool {
    let clean = strip_css_important(raw);
    clean.is_empty()
        || clean.eq_ignore_ascii_case("none")
        || clean.eq_ignore_ascii_case("unset")
        || clean.eq_ignore_ascii_case("initial")
}

pub fn neutral_value_for_state_prop(prop: &str, style: &crate::ElementStyle) -> String {
    match prop {
        "transform" | "box-shadow" | "outline" => "none".to_owned(),
        "opacity" => format!("{:.2}", style.opacity.clamp(0.0, 1.0)),
        "background-color" | "background" => style
            .fill
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("transparent")
            .to_owned(),
        "color" => {
            if !style.text_style.color.trim().is_empty() {
                style.text_style.color.clone()
            } else {
                "inherit".to_owned()
            }
        }
        "border-color" => style
            .stroke
            .color
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or("transparent")
            .to_owned(),
        _ => "unset".to_owned(),
    }
}

fn filter_values_equivalent(left: &str, right: &str) -> bool {
    use lightningcss::properties::effects::{Filter, FilterList};
    use lightningcss::values::percentage::NumberOrPercentage;

    fn normalized_filter(value: &str) -> Option<FilterList<'_>> {
        let Property::Filter(mut list, _) = Property::parse_string(
            PropertyId::from("filter"), value, ParserOptions::default(),
        ).ok()? else { return None; };
        if let FilterList::Filters(filters) = &mut list {
            for filter in filters {
                let ratio = match filter {
                    Filter::Brightness(value) | Filter::Contrast(value) | Filter::Grayscale(value)
                    | Filter::Invert(value) | Filter::Opacity(value) | Filter::Saturate(value)
                    | Filter::Sepia(value) => value,
                    _ => continue,
                };
                *ratio = NumberOrPercentage::Number((&*ratio).into());
            }
        }
        Some(list)
    }

    matches!((normalized_filter(left), normalized_filter(right)), (Some(a), Some(b)) if a == b)
}

pub(crate) fn css_values_equivalent(prop: &str, lhs: &str, rhs: &str) -> bool {
    let a = strip_css_important(lhs).trim();
    let b = strip_css_important(rhs).trim();
    if a == b {
        return true;
    }
    if matches!(prop, "filter" | "backdrop-filter" | "-webkit-backdrop-filter")
        && !a.contains("var(") && !b.contains("var(")
    {
        return filter_values_equivalent(a, b);
    }
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    if let (Ok(na), Ok(nb)) = (a.parse::<f64>(), b.parse::<f64>())
        && (na - nb).abs() < 1e-6
    {
        return true;
    }
    let parse_single = |val: &str| {
        let decl = format!("{prop}: {val}");
        parse_inline_style_declarations(&decl)
            .into_iter()
            .next()
            .map(|d| d.value)
    };
    matches!((parse_single(a), parse_single(b)), (Some(pa), Some(pb)) if pa.eq_ignore_ascii_case(&pb))
}

pub(crate) fn managed_selector_prefix(html: &str, id: Uuid) -> &'static str {
    let id_str = id.to_string();
    let has_data_d = html.contains(&format!("data-d=\"{id_str}\""))
        || html.contains(&format!("data-d='{id_str}'"));
    let has_legacy = html.contains(&format!("data-desegnos-id=\"{id_str}\""))
        || html.contains(&format!("data-desegnos-id='{id_str}'"));
    if !has_data_d && has_legacy {
        "desegnos:"
    } else {
        ""
    }
}

pub fn apply_base_css_override(
    html: &str,
    css: &str,
    id: Uuid,
    prop: &str,
    size_width: f64,
    value: &str,
) -> (String, String, Option<String>) {
    let clean = strip_css_important(value).to_owned();
    let prefix = managed_selector_prefix(html, id);
    let base_selector = format!("{prefix}{id}");
    let hi_selector = format!("{prefix}{id}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
    let hi_active = read_managed_css(css, &hi_selector, None).contains_key(prop);
    let matches_clean = |resolved: Option<String>| {
        resolved
            .as_deref()
            .is_some_and(|v| css_values_equivalent(prop, v, &clean))
    };

    if !hi_active {
        let mut plain_patch = BTreeMap::new();
        plain_patch.insert(prop.to_owned(), Some(clean.clone()));
        let plain_css = patch_managed_css(css, &base_selector, None, &plain_patch);
        let resolved_plain = crate::authored_geometry::resolve_element_css_property_for_width(
            html,
            &plain_css,
            id,
            prop,
            size_width,
        );
        if html.is_empty() || matches_clean(resolved_plain) {
            return (plain_css, base_selector, Some(clean));
        }

        let imp = ensure_important(&clean);
        let mut imp_patch = BTreeMap::new();
        imp_patch.insert(prop.to_owned(), Some(imp.clone()));
        let imp_css = patch_managed_css(css, &base_selector, None, &imp_patch);
        let resolved_imp = crate::authored_geometry::resolve_element_css_property_for_width(
            html,
            &imp_css,
            id,
            prop,
            size_width,
        );
        if matches_clean(resolved_imp) {
            return (imp_css, base_selector, Some(imp));
        }
    }

    let imp = ensure_important(&clean);
    let mut hi_patch = BTreeMap::new();
    hi_patch.insert(prop.to_owned(), Some(imp.clone()));
    let hi_css = patch_managed_css(css, &hi_selector, None, &hi_patch);
    (hi_css, hi_selector, Some(imp))
}

pub fn remove_base_css_override(
    html: &str,
    css: &str,
    id: Uuid,
    prop: &str,
    size_width: f64,
    neutral_value: &str,
) -> (String, String, Option<String>) {
    let base_selector = id.to_string();
    let hi_selector = format!("{id}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
    let had_hi = read_managed_css(css, &hi_selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    if had_hi {
        let mut remove_patch = BTreeMap::new();
        remove_patch.insert(prop.to_owned(), None);
        let after_remove = patch_managed_css(css, &hi_selector, None, &remove_patch);
        return (after_remove, hi_selector, None);
    }

    let had_managed = read_managed_css(css, &base_selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    let mut remove_patch = BTreeMap::new();
    remove_patch.insert(prop.to_owned(), None);
    let after_remove = patch_managed_css(css, &base_selector, None, &remove_patch);
    if had_managed {
        return (after_remove, base_selector, None);
    }

    let remaining = crate::authored_geometry::resolve_element_css_property_for_width(
        html,
        &after_remove,
        id,
        prop,
        size_width,
    );
    if remaining
        .as_deref()
        .is_some_and(|val| !is_neutralized_css_value(val))
    {
        let val = ensure_important(neutral_value);
        let mut neutral_patch = BTreeMap::new();
        neutral_patch.insert(prop.to_owned(), Some(val.clone()));
        let neutralized_base =
            patch_managed_css(&after_remove, &base_selector, None, &neutral_patch);
        let resolved_base = crate::authored_geometry::resolve_element_css_property_for_width(
            html,
            &neutralized_base,
            id,
            prop,
            size_width,
        );
        if resolved_base
            .as_deref()
            .is_none_or(is_neutralized_css_value)
        {
            return (neutralized_base, base_selector, Some(val));
        }
        let neutralized_hi = patch_managed_css(&after_remove, &hi_selector, None, &neutral_patch);
        (neutralized_hi, hi_selector, Some(val))
    } else {
        (after_remove, base_selector, None)
    }
}

pub fn remove_state_override_css(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
    prop: &str,
    neutral_value: &str,
) -> String {
    remove_state_override_css_with_suffix(
        html,
        css,
        id,
        state,
        &format!(":{state}"),
        prop,
        neutral_value,
    )
}

pub fn remove_state_override_css_with_suffix(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
    suffix: &str,
    prop: &str,
    neutral_value: &str,
) -> String {
    let selector = format!("{id}{suffix}");
    let had_managed = read_managed_css(css, &selector, None)
        .get(prop)
        .is_some_and(|v| !is_neutralized_css_value(v));
    let mut remove_patch = BTreeMap::new();
    remove_patch.insert(prop.to_owned(), None);
    let after_remove = patch_managed_css(css, &selector, None, &remove_patch);
    if had_managed {
        return after_remove;
    }
    let remaining = crate::authored_geometry::read_state_declarations(html, &after_remove, id, state);
    if remaining
        .get(prop)
        .is_some_and(|val| !is_neutralized_css_value(val))
    {
        let mut neutral_patch = BTreeMap::new();
        neutral_patch.insert(prop.to_owned(), Some(ensure_important(neutral_value)));
        patch_managed_css(&after_remove, &selector, None, &neutral_patch)
    } else {
        after_remove
    }
}

pub fn state_override_summary(decls: &BTreeMap<String, String>) -> String {
    let mut items = Vec::new();
    if decls
        .get("background-color")
        .or_else(|| decls.get("background"))
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Fill");
    }
    if decls
        .get("color")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Text");
    }
    if decls
        .get("border-color")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Border");
    }
    if decls
        .get("outline")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Outline");
    }
    let (scale_pct, move_x, move_y) = parse_state_transform(decls);
    if scale_pct.is_some() {
        items.push("Scale");
    }
    if move_x.is_some() {
        items.push("Move X");
    }
    if move_y.is_some() {
        items.push("Move Y");
    }
    if decls
        .get("opacity")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Opacity");
    }
    if decls
        .get("box-shadow")
        .is_some_and(|v| !is_neutralized_css_value(v))
    {
        items.push("Shadow");
    }
    items.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_ratio_normalization_preserves_function_order_and_url_case() {
        assert!(css_values_equivalent("filter", "grayscale(.3) saturate(2)", "grayscale(30%) saturate(200%)"));
        assert!(!css_values_equivalent("filter", "grayscale(.3) saturate(2)", "saturate(200%) grayscale(30%)"));
        assert!(!css_values_equivalent("filter", "url(#Tint)", "url(#tint)"));
    }

    #[test]
    fn error_recovery_preserves_valid_rules_around_syntax_error() {
        let css = r#"
            .valid-before { background-color: #112233; }
            .broken { color: ; ; ??? }
            @media (min-width: 768px) {
                .valid-after { opacity: 0.75; }
            }
        "#;
        let doc = CssDocument::parse(css);
        assert!(doc.rules.iter().any(|r| r
            .selectors
            .iter()
            .any(|s| s.full_selector == ".valid-before")
            && r.declarations
                .iter()
                .any(|d| d.property == "background-color" && d.value == "#112233")));
        let after_rule = doc
            .rules
            .iter()
            .find(|r| r.selectors.iter().any(|s| s.full_selector == ".valid-after"))
            .expect("rule after syntax error must survive");
        assert!(!after_rule.media_applies(600.0));
        assert!(after_rule.media_applies(800.0));
    }

    #[test]
    fn interaction_states_and_aria_selectors_strip_cleanly() {
        let css = r#"
            .btn:hover > .label { color: #ffffff; }
            [role="switch"][aria-checked="true"] { background-color: #0d99ff; }
            button:disabled { opacity: 0.4; }
            .card:not(:disabled) { opacity: 1; }
        "#;
        let doc = CssDocument::parse(css);
        let btn = &doc.rules[0].selectors[0];
        assert_eq!(btn.states, vec![InteractionState::Hover]);
        assert_eq!(btn.base_selector, ".btn > .label");

        let sw = &doc.rules[1].selectors[0];
        assert_eq!(sw.states, vec![InteractionState::Checked]);
        assert_eq!(sw.base_selector, "[role=\"switch\"]");

        let dis = &doc.rules[2].selectors[0];
        assert_eq!(dis.states, vec![InteractionState::Disabled]);
        assert_eq!(dis.base_selector, "button");

        let not_dis = &doc.rules[3].selectors[0];
        assert!(not_dis.states.is_empty());
        assert!(!not_dis.has_non_base_pseudo);
    }

    #[test]
    fn transition_and_animation_shorthands_preserve_custom_timing() {
        assert_eq!(
            replace_transition_duration_in_raw("opacity 1.43s steps(2, end) 0.1s", 0.75),
            "opacity 0.75s steps(2, end) 0.1s"
        );
        assert_eq!(
            parse_transition_custom_easing("transform 300ms cubic-bezier(0.22, 1, 0.36, 1) !important")
                .as_deref(),
            Some("cubic-bezier(0.22, 1, 0.36, 1)")
        );
        let (name, dur, delay, easing, loop_forever) =
            parse_animation_fields("shimmer 2.5s ease-in-out 200ms infinite");
        assert_eq!(name, "shimmer");
        assert!((dur - 2.5).abs() < 1e-6);
        assert!((delay - 0.2).abs() < 1e-6);
        assert_eq!(easing, "ease-in-out");
        assert!(loop_forever);
    }

    #[test]
    fn shared_page_code_cache_tracks_snapshot_and_invalidates_across_edits_and_undo() {
        let id = Uuid::new_v4();
        let html = format!(r#"<div class="box" data-d="{id}">Item</div>"#);
        let mut live = crate::SharedPageCode::new(crate::PageCode {
            html: html.clone(),
            css: ".box { background-color: #112233; opacity: 0.4; }".into(),
            js: String::new(),
        });
        let base = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 },
        )
        .style;

        let ast_before = live.css_ast();
        assert!(std::sync::Arc::ptr_eq(&ast_before, &live.css_ast()));
        let v1 = live.version();
        let s1 = crate::resolve_element_style_from_shared_code_for_width(&live, id, &base, 1280.0);
        assert_eq!(s1.fill.as_deref(), Some("#112233"));

        let undo_snap = live.clone();
        assert!(live.same_snapshot(&undo_snap));
        let v_before_mut = live.version();
        live.css = ".box { background-color: #aa1122; opacity: 0.9; }".into();
        assert_ne!(live.version(), v1);
        assert_eq!(undo_snap.version(), v_before_mut);
        assert!(!live.same_snapshot(&undo_snap));

        let s2 = crate::resolve_element_style_from_shared_code_for_width(&live, id, &base, 1280.0);
        assert_eq!(s2.fill.as_deref(), Some("#aa1122"));
        assert!((s2.opacity - 0.9).abs() < 1e-6);

        live.css = ".box { background-color: #336699; opacity: 0.5; }".into();
        let s3 = crate::resolve_element_style_from_shared_code_for_width(&live, id, &base, 1280.0);
        assert_eq!(s3.fill.as_deref(), Some("#336699"));

        let restored = crate::resolve_element_style_from_shared_code_for_width(&undo_snap, id, &base, 1280.0);
        assert_eq!(restored, s1);
    }

    #[test]
    fn layered_important_aria_states_and_responsive_media_ranges_cascade_correctly() {
        let box_id = Uuid::new_v4();
        let switch_id = Uuid::new_v4();
        let html = format!(
            r#"<div class="card" data-d="{box_id}">Card</div>
               <div role="switch" aria-checked="false" aria-disabled="true" class="sw" data-d="{switch_id}">Sw</div>"#
        );
        let css = r#"
            @layer base, theme;
            @layer base {
                .card { background-color: #111111 !important; opacity: 0.2; }
                .sw[aria-checked="true"] { background-color: #0d99ff !important; }
            }
            @layer theme {
                .card { background-color: #222222 !important; opacity: 0.5; }
                .sw[aria-checked="true"] { background-color: #999999 !important; }
            }
            .card { background-color: #333333 !important; opacity: 0.8; }
            @media (width >= 900px) {
                .card { letter-spacing: 2px; }
            }
            @media (320px <= width <= 768px) {
                .card { letter-spacing: 6px; }
            }
            .sw[aria-disabled="true"] { opacity: 0.35; }
        "#;
        let code = crate::SharedPageCode::new(crate::PageCode {
            html,
            css: css.into(),
            js: String::new(),
        });
        let base = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 },
        )
        .style;
        let desktop = crate::resolve_element_style_from_shared_code_for_width(&code, box_id, &base, 1280.0);
        assert_eq!(desktop.fill.as_deref(), Some("#111111"));
        assert!((desktop.opacity - 0.8).abs() < 1e-6);
        assert!((desktop.text_style.letter_spacing - 2.0).abs() < 1e-6);

        let mobile = crate::resolve_element_style_from_shared_code_for_width(&code, box_id, &base, 390.0);
        assert!((mobile.text_style.letter_spacing - 6.0).abs() < 1e-6);

        let checked = crate::read_state_declarations_from_shared_code(&code, switch_id, "checked", 1280.0);
        assert_eq!(checked.get("background-color").map(String::as_str), Some("#0d99ff"));
        let disabled = crate::read_state_declarations_from_shared_code(&code, switch_id, "disabled", 1280.0);
        assert_eq!(disabled.get("opacity").map(String::as_str), Some("0.35"));
    }

    #[test]
    fn single_property_edit_preserves_comments_keyframes_and_unrelated_rules() {
        let id = Uuid::new_v4();
        let html = format!(r#"<a class="cta" data-d="{id}">Go</a>"#);
        let original = concat!(
            "/* Header band comment */\n",
            "@keyframes pulse-glow { from { opacity: 0.6; } to { opacity: 1; } }\n",
            ":root { --brand: oklch(0.65 0.2 250); }\n",
            ".cta { transition: opacity 0.4s steps(2, end) !important; color: var(--brand); }\n"
        );
        let (edited, _, _) = apply_base_css_override(
            &html,
            original,
            id,
            "transition",
            1280.0,
            "opacity 0.75s cubic-bezier(0.22, 1, 0.36, 1)",
        );
        assert!(edited.contains("/* Header band comment */"), "{edited}");
        assert!(edited.contains("@keyframes pulse-glow { from { opacity: 0.6; } to { opacity: 1; } }"), "{edited}");
        assert!(edited.contains("--brand: oklch(0.65 0.2 250);"), "{edited}");
        assert!(edited.contains(".cta { transition: opacity 0.4s steps(2, end) !important; color: var(--brand); }"), "{edited}");

        let resolved = crate::authored_geometry::resolve_element_css_property_for_width(
            &html,
            &edited,
            id,
            "transition",
            1280.0,
        )
        .expect("resolved transition");
        assert!(resolved.contains("cubic-bezier(0.22, 1, 0.36, 1)"), "{resolved}");
    }

    #[test]
    fn supports_conditions_and_starting_style_match_chromium_resting_cascade() {
        let cta_id = Uuid::new_v4();
        let card_id = Uuid::new_v4();
        let html = format!(
            r#"<button class="cta" data-d="{cta_id}">Go</button>
               <div class="card" data-d="{card_id}">Card</div>"#
        );
        let css = r#"
            .cta { transition: opacity .2s; }
            @supports (display: definitely-not-valid) {
                .cta { transition: opacity 3s; }
            }
            @supports (definitely-not-a-prop: foo) {
                .cta { transition: opacity 4s; }
            }
            @supports selector(:definitely-not-valid) {
                .cta { transition: opacity 5s; }
            }
            @supports not (display: definitely-not-valid) {
                .cta { opacity: 0.9; }
            }
            @supports (display: grid) {
                .cta { letter-spacing: 1px; }
            }
            .card {
                opacity: .8;
                @starting-style { opacity: .15; }
                @supports (display: definitely-not-valid) { opacity: .1; }
            }
            @starting-style {
                .card { opacity: .2; background-color: #ff0000; }
            }
        "#;
        let code = crate::SharedPageCode::new(crate::PageCode {
            html,
            css: css.into(),
            js: String::new(),
        });
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_from_shared_code_for_width(
                &code,
                cta_id,
                "transition",
                1280.0,
            )
            .as_deref(),
            Some("opacity 0.2s")
        );
        let base = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 },
        )
        .style;
        let cta_style =
            crate::resolve_element_style_from_shared_code_for_width(&code, cta_id, &base, 1280.0);
        assert!((cta_style.opacity - 0.9).abs() < 1e-6);
        assert!((cta_style.text_style.letter_spacing - 1.0).abs() < 1e-6);

        let card_style =
            crate::resolve_element_style_from_shared_code_for_width(&code, card_id, &base, 1280.0);
        assert!((card_style.opacity - 0.8).abs() < 1e-6);
        assert_eq!(card_style.fill, base.fill);
    }
}
