
use crate::authored_geometry::{
    cascade_declarations_for_state, cascade_declarations_for_width,
    cascade_declarations_priorities_and_vars_for_state,
    cascade_declarations_priorities_and_vars_for_width,
    layer_base_declarations_priorities_and_vars, ranked_layer_states_for_width,
    read_ranked_layer_states_for_width, resolve_css_vars, has_css_var_function,
    resolve_element_style_from_code_for_width,
    resolve_element_style_from_shared_code_for_width, CascadePriority,
};
use crate::css_ast::{
    apply_base_css_override, css_values_equivalent, managed_selector_prefix, strip_css_important,
    InteractionState, HIGH_SPECIFICITY_SELECTOR_SUFFIX,
};
use crate::page_code::{patch_managed_css, read_managed_css, remove_inspector_css_property};
use crate::{ElementStyle, SharedPageCode};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(crate) fn simplify_desegnos_unit_calc(value: &str) -> String {
    let trimmed = value.trim();
    if !trimmed.to_ascii_lowercase().contains("calc(") {
        return value.to_owned();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut rest = trimmed;
    while let Some(idx) = rest.to_ascii_lowercase().find("calc(") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 5..];
        let mut depth = 1usize;
        let mut end = None;
        for (i, ch) in after.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            out.push_str(&rest[idx..]);
            rest = "";
            break;
        };
        let inner = after[..end].trim();
        let simplified = inner.split_once('*').and_then(|(a, b)| {
            let (a, b) = (a.trim(), b.trim());
            if let (Ok(n), Some(u)) = (a.parse::<f64>(), b.strip_suffix("px").and_then(|s| s.parse::<f64>().ok())) {
                Some(format!("{}px", n * u))
            } else if let (Some(u), Ok(n)) = (a.strip_suffix("px").and_then(|s| s.parse::<f64>().ok()), b.parse::<f64>()) {
                Some(format!("{}px", n * u))
            } else {
                None
            }
        });
        if let Some(px_val) = simplified {
            out.push_str(&px_val);
        } else {
            out.push_str(&rest[idx..idx + 5 + end + 1]);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn radius_shorthand_corner(value: &str, property: &str) -> Option<String> {
    let corner = match property {
        "border-top-left-radius" => 0,
        "border-top-right-radius" => 1,
        "border-bottom-right-radius" => 2,
        "border-bottom-left-radius" => 3,
        _ => return None,
    };
    let mut depth = 0usize;
    let mut slash = None;
    for (offset, c) in value.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '/' if depth == 0 => {
                if slash.replace(offset).is_some() { return None; }
            }
            _ => {}
        }
    }
    let (horizontal, vertical) = slash.map_or((value, value), |i| (&value[..i], &value[i + 1..]));
    let pick = |tokens: Vec<&str>| -> Option<String> {
        let i = match tokens.len() {
            1 => 0,
            2 => corner % 2,
            3 => if corner == 3 { 1 } else { corner },
            4 => corner,
            _ => return None,
        };
        Some(tokens[i].to_owned())
    };
    let x = pick(crate::authored_geometry::split_css_tokens(horizontal))?;
    let y = pick(crate::authored_geometry::split_css_tokens(vertical))?;
    Some(if x == y { x } else { format!("{x} {y}") })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CascadeState {
    Default,
    Hover,
    Focus,
    FocusVisible,
    Active,
    Disabled,
    Checked,
}

impl CascadeState {
    pub fn from_interaction(state: InteractionState) -> Self {
        match state {
            InteractionState::Hover => Self::Hover,
            InteractionState::Focus => Self::Focus,
            InteractionState::FocusVisible => Self::FocusVisible,
            InteractionState::Active => Self::Active,
            InteractionState::Disabled => Self::Disabled,
            InteractionState::Checked => Self::Checked,
        }
    }

    pub fn to_interaction(self) -> Option<InteractionState> {
        match self {
            Self::Default => None,
            Self::Hover => Some(InteractionState::Hover),
            Self::Focus => Some(InteractionState::Focus),
            Self::FocusVisible => Some(InteractionState::FocusVisible),
            Self::Active => Some(InteractionState::Active),
            Self::Disabled => Some(InteractionState::Disabled),
            Self::Checked => Some(InteractionState::Checked),
        }
    }

    fn state_suffix(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Hover => Some(":hover"),
            Self::Focus => Some(":focus"),
            Self::FocusVisible => Some(":focus-visible"),
            Self::Active => Some(":active"),
            Self::Disabled => Some(":disabled"),
            Self::Checked => Some(":checked"),
        }
    }

    fn state_suffix_for_html(self, html: &str, id: Uuid) -> &'static str {
        if html.trim().is_empty() {
            return self.state_suffix().unwrap_or_default();
        }
        let state_name = match self {
            Self::Default => return "",
            Self::Hover => "hover",
            Self::Focus => "focus",
            Self::FocusVisible => "focus-visible",
            Self::Active => "active",
            Self::Disabled => "disabled",
            Self::Checked => "checked",
        };
        crate::authored_geometry::element_html_control_capabilities(html, id)
            .selector_suffix(state_name)
    }

    fn all_state_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Default => &[""],
            Self::Hover => &[":hover"],
            Self::Focus => &[":focus"],
            Self::FocusVisible => &[":focus-visible"],
            Self::Active => &[":active"],
            Self::Disabled => &[":disabled", "[aria-disabled=\"true\"]"],
            Self::Checked => &[":checked", "[aria-checked=\"true\"]"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleOrigin {
    AuthorRule {
        layer_rank: Option<i64>,
        specificity: (u32, u32, u32),
        important: bool,
    },
    InlineStyle {
        important: bool,
    },
    ManagedOverride {
        high_specificity: bool,
        important: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CascadeDeclaration {
    pub property: String,
    pub raw_value: String,
    pub resolved_value: String,
    pub origin: RuleOrigin,
}

impl CascadeDeclaration {
    pub fn var_token(&self) -> Option<&str> {
        has_css_var_function(&self.raw_value)
            .then_some(self.raw_value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CascadeWriteResult {
    pub css: String,
    pub selector: String,
    pub applied_value: Option<String>,
    pub verified: bool,
}

enum LensSource<'a> {
    Borrowed { html: &'a str, css: &'a str },
    Shared(&'a SharedPageCode),
}

pub struct CascadeLens<'a> {
    source: LensSource<'a>,
    viewport_width_px: f64,
    container_geometry: Option<&'a crate::BrowserLayerContainers>,
    project_styles: Option<&'a crate::ProjectStyles>,
}

impl<'a> CascadeLens<'a> {
    pub fn new(html: &'a str, css: &'a str, viewport_width_px: f64) -> Self {
        Self {
            source: LensSource::Borrowed { html, css },
            viewport_width_px,
            container_geometry: None,
            project_styles: None,
        }
    }

    pub fn from_shared(code: &'a SharedPageCode, viewport_width_px: f64) -> Self {
        Self {
            source: LensSource::Shared(code),
            viewport_width_px,
            container_geometry: None,
            project_styles: None,
        }
    }

    pub fn for_project(
        project: &'a crate::Project,
        code: &'a SharedPageCode,
        viewport_width_px: f64,
    ) -> Self {
        Self::from_shared(code, viewport_width_px).with_project_styles(&project.styles)
    }

    pub fn with_project_styles(mut self, styles: &'a crate::ProjectStyles) -> Self {
        self.project_styles = Some(styles);
        self
    }

    pub fn with_container_geometry(mut self, geometry: &'a crate::BrowserLayerContainers) -> Self {
        if let LensSource::Shared(code) = self.source
            && !code.has_container_queries()
        {
            return self;
        }
        self.container_geometry = Some(geometry);
        self
    }

    pub(crate) fn merge_project_vars(&self, mut vars: BTreeMap<String, String>) -> BTreeMap<String, String> {
        vars.entry("--desegnos-unit".into())
            .or_insert_with(|| "1px".into());
        if let Some(styles) = self.project_styles {
            for colour in &styles.colours {
                vars.entry(format!("--colour-{}", colour.id))
                    .or_insert_with(|| colour.value.clone());
                vars.entry(format!(
                    "--token-{}",
                    crate::web_codegen::token_slug(&colour.name)
                ))
                .or_insert_with(|| colour.value.clone());
            }
            for entry in styles
                .tokens
                .spacing
                .iter()
                .chain(styles.tokens.radii.iter())
                .chain(styles.tokens.shadows.iter())
            {
                vars.entry(format!(
                    "--token-{}",
                    crate::web_codegen::token_slug(&entry.name)
                ))
                .or_insert_with(|| entry.value.trim().to_owned());
            }
            for text in &styles.text {
                let family = if text.font_family.trim().is_empty() {
                    "sans-serif".to_owned()
                } else if text.font_family.contains(',') {
                    text.font_family.clone()
                } else {
                    format!("\"{}\", sans-serif", text.font_family.replace('"', ""))
                };
                vars.entry(format!("--text-{}-font-family", text.id))
                    .or_insert(family);
                vars.entry(format!("--text-{}-font-size", text.id))
                    .or_insert_with(|| format!("{}px", text.size));
                vars.entry(format!("--text-{}-font-weight", text.id))
                    .or_insert_with(|| text.weight.to_string());
                vars.entry(format!("--text-{}-line-height", text.id))
                    .or_insert_with(|| text.line_height.to_string());
                vars.entry(format!("--text-{}-letter-spacing", text.id))
                    .or_insert_with(|| format!("{}px", text.letter_spacing));
                vars.entry(format!("--text-{}-font-style", text.id))
                    .or_insert_with(|| if text.italic { "italic" } else { "normal" }.to_owned());
            }
        }
        vars
    }

    fn raw_layer_declarations(&self, id: Uuid) -> BTreeMap<String, String> {
        if let LensSource::Shared(code) = self.source {
            if let Some(geometry) = self.container_geometry {
                return code
                    .cached_measured_cascade(id, self.viewport_width_px, geometry)
                    .raw
                    .clone();
            }
            return code
                .cached_base_cascade(self.viewport_width_px)
                .raw
                .get(&id)
                .cloned()
                .unwrap_or_default();
        }
        let (html, css) = self.html_css();
        cascade_declarations_for_width(html, css, self.viewport_width_px, false)
            .remove(&id).unwrap_or_default()
    }

    fn html_css(&self) -> (&'a str, &'a str) {
        match self.source {
            LensSource::Borrowed { html, css } => (html, css),
            LensSource::Shared(code) => (&code.html, &code.css),
        }
    }

    fn origin_for(
        css: &str,
        id: Uuid,
        state: CascadeState,
        property: &str,
        priority: Option<CascadePriority>,
    ) -> RuleOrigin {
        let id_str = id.to_string();
        if css.contains(&id_str) {
            for prefix in ["", "desegnos:"] {
                for suffix in state.all_state_suffixes() {
                    let hi_sel = format!("{prefix}{id_str}{suffix}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
                    if let Some(val) = read_managed_css(css, &hi_sel, None).get(property) {
                        return RuleOrigin::ManagedOverride {
                            high_specificity: true,
                            important: val.to_ascii_lowercase().contains("!important"),
                        };
                    }
                    let base_sel = format!("{prefix}{id_str}{suffix}");
                    if let Some(val) = read_managed_css(css, &base_sel, None).get(property) {
                        return RuleOrigin::ManagedOverride {
                            high_specificity: false,
                            important: val.to_ascii_lowercase().contains("!important"),
                        };
                    }
                }
            }
        }
        if let Some((important, inline, layer_prio, specificity, _proximity, _order)) = priority {
            if inline {
                return RuleOrigin::InlineStyle { important };
            }
            let layer_rank = match (important, layer_prio) {
                (false, i64::MAX) | (true, i64::MIN) => None,
                (_, rank) => Some(rank),
            };
            return RuleOrigin::AuthorRule {
                layer_rank,
                specificity,
                important,
            };
        }
        RuleOrigin::AuthorRule {
            layer_rank: None,
            specificity: (0, 0, 0),
            important: false,
        }
    }

    fn build_state_vars(
        base_vars: &BTreeMap<String, String>,
        base_priorities: &BTreeMap<String, CascadePriority>,
        state_decls: &BTreeMap<String, (CascadePriority, String)>,
    ) -> BTreeMap<String, String> {
        let mut vars = base_vars.clone();
        for (prop, (state_prio, raw_val)) in state_decls {
            if prop.starts_with("--")
                && base_priorities
                    .get(prop)
                    .is_none_or(|&base_prio| *state_prio >= base_prio)
            {
                vars.insert(prop.clone(), strip_css_important(raw_val).to_owned());
            }
        }
        vars
    }

    fn shorthand_for_longhand(longhand: &str) -> Option<&'static str> {
        match longhand {
            "background-position-x" | "background-position-y" => Some("background-position"),
            "background-color" | "background-image" | "background-position" | "background-size"
            | "background-repeat" | "background-attachment" | "background-origin" | "background-clip" => Some("background"),
            "text-decoration-line" => Some("text-decoration"),
            "row-gap" | "column-gap" => Some("gap"),
            "overflow-x" | "overflow-y" => Some("overflow"),
            "margin-block-start" | "margin-block-end" => Some("margin-block"),
            "top" | "right" | "bottom" | "left" => Some("inset"),
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => Some("margin"),
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => Some("padding"),
            "list-style-type" | "list-style-position" => Some("list-style"),
            "flex-direction" | "flex-wrap" => Some("flex-flow"),
            "grid-template-columns" | "grid-template-rows" => Some("grid-template"),
            "grid-column-start" | "grid-column-end" => Some("grid-column"),
            "grid-row-start" | "grid-row-end" => Some("grid-row"),
            "border-color" | "border-width" => Some("border"),
            "border-top-left-radius" | "border-top-right-radius"
            | "border-bottom-right-radius" | "border-bottom-left-radius" => Some("border-radius"),
            "font-size" | "font-family" | "font-weight" | "font-style" | "line-height" => {
                Some("font")
            }
            _ => None,
        }
    }

    fn shorthand_sources(longhand: &str) -> impl Iterator<Item=&'static str> {
        Self::shorthand_for_longhand(longhand).into_iter()
            .chain(matches!(longhand, "background-position-x" | "background-position-y").then_some("background"))
            .chain(matches!(longhand, "grid-template-columns" | "grid-template-rows").then_some("grid"))
            .chain(matches!(longhand, "text-wrap-mode" | "text-wrap-style").then_some("text-wrap"))
            .chain((longhand == "text-wrap-mode").then_some("white-space"))
            .chain((longhand == "font-variant-numeric").then_some("font-variant"))
            .chain(matches!(longhand,"font-variant-numeric"|"font-feature-settings").then_some("font"))
            .chain(matches!(longhand, "padding-top" | "padding-bottom").then_some("padding-block"))
            .chain((longhand == "padding-top").then_some("padding-block-start"))
            .chain((longhand == "padding-bottom").then_some("padding-block-end"))
            .chain(matches!(longhand, "padding-left" | "padding-right").then_some("padding-inline"))
            .chain((longhand == "padding-left").then_some("padding-inline-start"))
            .chain((longhand == "padding-right").then_some("padding-inline-end"))
    }

    fn extract_from_shorthand(longhand:&str, shorthand:&str, value:&str)->Option<String>{
        let clean=strip_css_important(value).trim();
        if matches!(longhand,"text-wrap-mode"|"text-wrap-style"|"font-variant-numeric"){
            if has_css_var_function(clean)||matches!(clean,"inherit"|"initial"|"unset"|"revert"|"revert-layer"){return Some(clean.to_owned());}
        }
        match (shorthand,longhand){
            ("text-wrap","text-wrap-mode")=>Some(if clean.split_ascii_whitespace().any(|s|s=="nowrap"){"nowrap"}else{"wrap"}.into()),
            ("text-wrap","text-wrap-style")=>Some(clean.split_ascii_whitespace().find(|s|matches!(*s,"balance"|"pretty"|"stable")).unwrap_or("auto").into()),
            ("white-space","text-wrap-mode")=>Some(if clean.split_ascii_whitespace().any(|s|matches!(s,"pre"|"nowrap")){"nowrap"}else{"wrap"}.into()),
            ("font-variant","font-variant-numeric")=>{
                let tokens=clean.split_ascii_whitespace().filter(|s|matches!(*s,"lining-nums"|"oldstyle-nums"|"proportional-nums"|"tabular-nums"|"diagonal-fractions"|"stacked-fractions"|"ordinal"|"slashed-zero")).collect::<Vec<_>>();
                Some(if tokens.is_empty(){"normal".into()}else{tokens.join(" ")})
            }
            ("font","font-variant-numeric"|"font-feature-settings")=>Some("normal".into()),
            ("grid",_)=>crate::css_ast::css_shorthand_longhand(shorthand,value,longhand),
            ("background" | "background-position", "background-image" | "background-position" | "background-position-x" | "background-position-y" | "background-size" | "background-repeat" | "background-attachment" | "background-origin" | "background-clip") =>
                crate::css_ast::css_shorthand_longhand(shorthand,clean,longhand),
            ("padding-block", "padding-top" | "padding-bottom") => {
                let parts = crate::authored_geometry::split_css_tokens(clean);
                let first = *parts.first()?;
                Some(if longhand == "padding-top" { first } else { parts.get(1).copied().unwrap_or(first) }.to_owned())
            }
            ("padding-block-start", "padding-top")
            | ("padding-block-end", "padding-bottom")
            | ("padding-inline-start", "padding-left")
            | ("padding-inline-end", "padding-right") => Some(clean.to_owned()),
            ("padding-inline", "padding-left" | "padding-right") => {
                let parts = crate::authored_geometry::split_css_tokens(clean);
                let first = *parts.first()?;
                Some(if longhand == "padding-left" { first } else { parts.get(1).copied().unwrap_or(first) }.to_owned())
            }
            ("list-style", "list-style-type") => {
                let tokens = crate::authored_geometry::split_css_tokens(clean);
                tokens.iter().find_map(|tok| {
                    let lower = tok.to_ascii_lowercase();
                    matches!(
                        lower.as_str(),
                        "none"
                            | "disc"
                            | "circle"
                            | "square"
                            | "decimal"
                            | "decimal-leading-zero"
                            | "lower-roman"
                            | "upper-roman"
                            | "lower-alpha"
                            | "upper-alpha"
                            | "lower-latin"
                            | "upper-latin"
                    )
                    .then_some(lower)
                })
            }
            ("list-style", "list-style-position") => {
                let tokens = crate::authored_geometry::split_css_tokens(clean);
                tokens
                    .iter()
                    .find_map(|tok| {
                        let lower = tok.to_ascii_lowercase();
                        matches!(lower.as_str(), "inside" | "outside").then_some(lower)
                    })
                    .or_else(|| Some("outside".into()))
            }
            _=>Self::extract_shorthand_longhand(longhand,value),
        }
    }

    fn extract_shorthand_longhand(longhand: &str, shorthand_val: &str) -> Option<String> {
        let clean = strip_css_important(shorthand_val).trim();
        if clean.is_empty() {
            return None;
        }
        match longhand {
            "row-gap" | "column-gap" | "overflow-x" | "overflow-y" | "margin-block-start" | "margin-block-end" => {
                let parts = crate::authored_geometry::split_css_tokens(clean);
                if parts.len() > 2 { return None; }
                let first = parts.first()?;
                Some(if matches!(longhand,"row-gap"|"overflow-x"|"margin-block-start") { *first } else { parts.get(1).copied().unwrap_or(first) }.to_owned())
            }
            "top" | "right" | "bottom" | "left" |
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" |
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" |
            "flex-direction" | "flex-wrap" |
            "grid-template-columns" | "grid-template-rows" |
            "grid-column-start" | "grid-column-end" |
            "grid-row-start" | "grid-row-end" => {
                let shorthand = Self::shorthand_for_longhand(longhand)?;
                crate::css_ast::css_shorthand_longhand(shorthand, clean, longhand)
                    .or_else(|| if has_css_var_function(clean) { Some(clean.to_owned()) } else { None })
            }
            "border-top-left-radius" | "border-top-right-radius"
            | "border-bottom-right-radius" | "border-bottom-left-radius" => {
                if has_css_var_function(clean) {
                    return Some(clean.to_owned());
                }
                radius_shorthand_corner(clean, longhand)
            }
            "background-color" => {
                let lower = clean.to_ascii_lowercase();
                if lower == "none" || lower == "transparent" {
                    return Some("transparent".to_owned());
                }
                if clean.get(..4).is_some_and(|v| v.eq_ignore_ascii_case("var(")) && clean.ends_with(')') && !lower.contains("gradient(")
                {
                    return Some(clean.to_owned());
                }
                if lower.contains("gradient(") || lower.contains("url(") {
                    for token in crate::authored_geometry::split_css_tokens(clean).into_iter().rev()
                    {
                        let tl = token.to_ascii_lowercase();
                        if tl.contains("gradient(")
                            || tl.starts_with("url(")
                            || matches!(
                                tl.as_str(),
                                "no-repeat"
                                    | "repeat"
                                    | "repeat-x"
                                    | "repeat-y"
                                    | "center"
                                    | "top"
                                    | "bottom"
                                    | "left"
                                    | "right"
                                    | "cover"
                                    | "contain"
                                    | "fixed"
                                    | "scroll"
                                    | "local"
                                    | "border-box"
                                    | "padding-box"
                                    | "content-box"
                                    | "/"
                            )
                            || tl == "0"
                            || tl.ends_with('%')
                            || tl.ends_with("px")
                            || tl.ends_with("rem")
                            || tl.ends_with("em")
                            || tl.starts_with("calc(")
                        {
                            continue;
                        }
                        return Some(token.to_owned());
                    }
                    return Some("transparent".to_owned());
                }
                Some(clean.to_owned())
            }
            "font-size" | "font-family" | "font-weight" | "font-style" | "line-height" => {
                let tokens: Vec<&str> = clean.split_whitespace().collect();
                let mut font_style = "normal";
                let mut font_weight = "400";
                for (i, tok) in tokens.iter().enumerate() {
                    if tok.eq_ignore_ascii_case("italic") || tok.eq_ignore_ascii_case("oblique") {
                        font_style = *tok;
                    } else if tok.eq_ignore_ascii_case("bold")
                        || tok.parse::<u16>().is_ok_and(|w| (100..=900).contains(&w))
                    {
                        font_weight = *tok;
                    } else {
                        let (size_tok, mut lh_tok) = match tok.split_once('/') {
                            Some((s, l)) => (s, Some(l)),
                            None => (*tok, None),
                        };
                        let sl = size_tok.to_ascii_lowercase();
                        if sl.ends_with("px")
                            || sl.ends_with("rem")
                            || sl.ends_with("em")
                            || sl.ends_with("pt")
                            || sl.ends_with('%')
                        {
                            let mut family_start = i + 1;
                            if lh_tok == Some("") {
                                if let Some(next_lh) = tokens.get(i + 1) {
                                    lh_tok = Some(*next_lh);
                                    family_start = i + 2;
                                }
                            } else if lh_tok.is_none() {
                                if tokens.get(i + 1) == Some(&"/")
                                    && let Some(next_lh) = tokens.get(i + 2)
                                {
                                    lh_tok = Some(*next_lh);
                                    family_start = i + 3;
                                } else if let Some(stripped) =
                                    tokens.get(i + 1).and_then(|t| t.strip_prefix('/'))
                                    && !stripped.is_empty()
                                {
                                    lh_tok = Some(stripped);
                                    family_start = i + 2;
                                }
                            }
                            let family = tokens.get(family_start..).unwrap_or(&[]).join(" ");
                            return match longhand {
                                "font-size" => Some(size_tok.to_owned()),
                                "line-height" => Some(lh_tok.unwrap_or("normal").to_owned()),
                                "font-weight" => Some(font_weight.to_owned()),
                                "font-style" => Some(font_style.to_owned()),
                                "font-family" if !family.is_empty() => Some(family),
                                _ => None,
                            };
                        }
                    }
                }
                None
            }
            "background-image" => {
                let lower = clean.to_ascii_lowercase();
                if lower.contains("gradient(") || lower.contains("url(") {
                    Some(clean.to_owned())
                } else {
                    None
                }
            }
            "text-decoration-line" => {
                let mut lines = Vec::new();
                for token in clean.split_whitespace() {
                    let lower = token.to_ascii_lowercase();
                    if matches!(
                        lower.as_str(),
                        "none" | "underline" | "overline" | "line-through"
                    ) {
                        lines.push(lower);
                    }
                }
                if lines.is_empty() {
                    None
                } else {
                    Some(lines.join(" "))
                }
            }
            "border-color" => {
                for token in clean.split_whitespace().rev() {
                    let lower = token.to_ascii_lowercase();
                    if matches!(
                        lower.as_str(),
                        "solid" | "dashed" | "dotted" | "double" | "none" | "hidden" | "thin"
                            | "medium" | "thick"
                    ) || lower.ends_with("px")
                        || lower.ends_with("rem")
                        || lower.ends_with("em")
                    {
                        continue;
                    }
                    return Some(token.to_owned());
                }
                None
            }
            "border-width" => {
                for token in clean.split_whitespace() {
                    let lower = token.to_ascii_lowercase();
                    if lower == "0"
                        || lower.ends_with("px")
                        || lower.ends_with("rem")
                        || lower.ends_with("em")
                        || matches!(lower.as_str(), "thin" | "medium" | "thick")
                    {
                        return Some(token.to_owned());
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub(crate) fn declarations_with_priorities(
        &self,
        id: Uuid,
    ) -> (
        BTreeMap<String, CascadeDeclaration>,
        BTreeMap<String, CascadePriority>,
    ) {
        let (html, css) = self.html_css();
        let (resolved_map, raw_map, priorities, local_vars) = match self.source {
            LensSource::Shared(code) if self.container_geometry.is_none() => {
                let cached = code.cached_base_cascade(self.viewport_width_px);
                (
                    cached.resolved.get(&id).cloned().unwrap_or_default(),
                    cached.raw.get(&id).cloned().unwrap_or_default(),
                    cached.priorities.get(&id).cloned().unwrap_or_default(),
                    cached.vars.get(&id).cloned().unwrap_or_default(),
                )
            }
            LensSource::Shared(code) => {
                let geometry = self.container_geometry.expect("geometry checked above");
                let cached = code.cached_measured_cascade(id, self.viewport_width_px, geometry);
                (
                    cached.resolved.clone(),
                    cached.raw.clone(),
                    cached.priorities.clone(),
                    cached.vars.clone(),
                )
            }
            LensSource::Borrowed { .. } => {
                let (mut vals, mut prios, mut vars) =
                    cascade_declarations_priorities_and_vars_for_width(
                        html,
                        css,
                        self.viewport_width_px,
                    );
                (
                    vals.remove(&id).unwrap_or_default(),
                    self.raw_layer_declarations(id),
                    prios.remove(&id).unwrap_or_default(),
                    vars.remove(&id).unwrap_or_default(),
                )
            }
        };
        let local_vars = self.merge_project_vars(local_vars);
        let mut out = BTreeMap::new();
        for (prop, val) in resolved_map {
            let raw_value = raw_map.get(&prop).cloned().unwrap_or_else(|| val.clone());
            let resolved_value = if has_css_var_function(&val) {
                resolve_css_vars(&val, &local_vars)
            } else {
                val
            };
            let resolved_value = simplify_desegnos_unit_calc(&resolved_value);
            let origin = Self::origin_for(
                css,
                id,
                CascadeState::Default,
                &prop,
                priorities.get(&prop).copied(),
            );
            out.insert(
                prop.clone(),
                CascadeDeclaration {
                    property: prop,
                    raw_value: strip_css_important(&raw_value).to_owned(),
                    resolved_value: strip_css_important(&resolved_value).to_owned(),
                    origin,
                },
            );
        }
        (out, priorities)
    }

    pub fn declarations(&self, id: Uuid, state: CascadeState) -> BTreeMap<String, CascadeDeclaration> {
        let Some(interaction) = state.to_interaction() else {
            return self.declarations_with_priorities(id).0;
        };
        let (html, css) = self.html_css();
        if let LensSource::Shared(code) = self.source {
            let ast = code.combined_css_ast();
            if !ast
                .rules
                .iter()
                .any(|r| r.selectors.iter().any(|s| s.states.contains(&interaction)))
            {
                return BTreeMap::new();
            }
        }
        let ids = BTreeSet::from([id]);
        let mut all_states = match self.source {
            LensSource::Shared(code) => self.container_geometry.map_or_else(
                || ranked_layer_states_for_width(code, &ids, self.viewport_width_px),
                |geometry| {
                    crate::authored_geometry::measured_ranked_layer_states(
                        code,
                        id,
                        self.viewport_width_px,
                        geometry,
                    )
                },
            ),
            LensSource::Borrowed { .. } => {
                read_ranked_layer_states_for_width(html, css, &ids, self.viewport_width_px)
            }
        };
        let state_decls = all_states.remove(&(id, interaction)).unwrap_or_default();
        if state_decls.is_empty() {
            return BTreeMap::new();
        }
        let (priorities, local_vars, has_negated_state) = match self.source {
            LensSource::Shared(code) => {
                if let Some(geometry) = self.container_geometry {
                    let (_, mut prios, mut vars) =
                        crate::authored_geometry::measured_layer_declarations(
                            code,
                            id,
                            self.viewport_width_px,
                            geometry,
                        );
                    (
                        prios.remove(&id).unwrap_or_default(),
                        vars.remove(&id).unwrap_or_default(),
                        true,
                    )
                } else {
                    let has_negated = code.combined_css_ast().rules.iter().any(|r| {
                        r.selectors
                            .iter()
                            .any(|s| s.negated_states.contains(&interaction))
                    });
                    if !has_negated {
                        let cached = code.cached_base_cascade(self.viewport_width_px);
                        (
                            cached.priorities.get(&id).cloned().unwrap_or_default(),
                            cached.vars.get(&id).cloned().unwrap_or_default(),
                            false,
                        )
                    } else {
                        let (_, mut prios, mut vars) = crate::authored_geometry::layer_base_declarations_priorities_and_vars_from_shared_for_state(
                            code,
                            self.viewport_width_px,
                            interaction,
                        );
                        (
                            prios.remove(&id).unwrap_or_default(),
                            vars.remove(&id).unwrap_or_default(),
                            true,
                        )
                    }
                }
            }
            LensSource::Borrowed { .. } => {
                let (_, mut prios, mut vars) = cascade_declarations_priorities_and_vars_for_state(
                    html,
                    css,
                    self.viewport_width_px,
                    Some(interaction),
                );
                (
                    prios.remove(&id).unwrap_or_default(),
                    vars.remove(&id).unwrap_or_default(),
                    true,
                )
            }
        };
        let local_vars = self.merge_project_vars(local_vars);
        let mut out = BTreeMap::new();
        let state_vars = Self::build_state_vars(&local_vars, &priorities, &state_decls);
        let vars_changed = state_vars != local_vars;
        for (prop, (state_prio, raw_val)) in &state_decls {
            if let Some(&base_prio) = priorities.get(prop)
                && base_prio > *state_prio
            {
                continue;
            }
            let clean_raw = strip_css_important(raw_val).to_owned();
            let resolved_value = if has_css_var_function(&clean_raw) {
                resolve_css_vars(&clean_raw, &state_vars)
            } else {
                clean_raw.clone()
            };
            let origin = Self::origin_for(css, id, state, prop, Some(*state_prio));
            out.insert(
                prop.clone(),
                CascadeDeclaration {
                    property: prop.clone(),
                    raw_value: clean_raw,
                    resolved_value,
                    origin,
                },
            );
        }
        if vars_changed {
            let raw_base = match self.source {
                LensSource::Shared(code) if !has_negated_state && self.container_geometry.is_none() => {
                    code.cached_base_cascade(self.viewport_width_px)
                        .raw
                        .get(&id)
                        .cloned()
                        .unwrap_or_default()
                }
                LensSource::Shared(code) if self.container_geometry.is_none() => {
                    crate::authored_geometry::raw_layer_declarations_from_shared_for_state(
                        code,
                        self.viewport_width_px,
                        interaction,
                    )
                    .remove(&id)
                    .unwrap_or_default()
                }
                _ => cascade_declarations_for_state(
                    html,
                    css,
                    self.viewport_width_px,
                    false,
                    Some(interaction),
                )
                .remove(&id)
                .unwrap_or_default(),
            };
            for (prop, raw_val) in raw_base {
                if prop.starts_with("--") || out.contains_key(&prop) || !has_css_var_function(&raw_val) {
                    continue;
                }
                let clean_raw = strip_css_important(&raw_val).to_owned();
                let base_resolved = resolve_css_vars(&clean_raw, &local_vars);
                let state_resolved = resolve_css_vars(&clean_raw, &state_vars);
                if !state_resolved.eq_ignore_ascii_case(&base_resolved) {
                    let origin = Self::origin_for(css, id, state, &prop, priorities.get(&prop).copied());
                    out.insert(
                        prop.clone(),
                        CascadeDeclaration {
                            property: prop,
                            raw_value: clean_raw,
                            resolved_value: state_resolved,
                            origin,
                        },
                    );
                }
            }
        }
        out
    }

    pub fn state_preview_declarations(&self,id:Uuid,state:CascadeState)
        -> (BTreeMap<String,String>,BTreeMap<String,String>)
    {
        let (html, css)=self.html_css();
        let decls=self.declarations(id,state);
        let mut outer=BTreeMap::new();let mut inner=BTreeMap::new();
        if let Some(interaction)=state.to_interaction()
            && crate::page_code::is_wrapped_control_html(html,id)
        {
            let temporary;
            let code=match self.source {
                LensSource::Shared(code)=>code,
                LensSource::Borrowed{..}=>{
                    temporary=SharedPageCode::new(crate::PageCode{html:html.to_owned(),css:css.to_owned(),js:String::new()});
                    &temporary
                }
            };
            let (outer_rank,child_rank)=crate::authored_geometry::wrapped_state_subjects(code,id,interaction,self.viewport_width_px,self.container_geometry);
            let child_vars=child_rank.keys().any(|p|p.starts_with("--"));
            for (prop,decl) in decls {
                let child=match (outer_rank.get(&prop),child_rank.get(&prop)) {
                    (Some((a,_)),Some((b,_)))=>b>=a,
                    (None,Some(_))=>true,
                    (Some(_),None)=>false,
                    (None,None)=>child_vars&&crate::page_code::is_wrapped_control_visual_property(&prop),
                };
                (if child {&mut inner}else{&mut outer}).insert(prop,decl.resolved_value);
            }
        } else {
            outer.extend(decls.into_iter().map(|(prop,decl)|(prop,decl.resolved_value)));
        }
        (outer,inner)
    }

    pub fn state_effect_declarations(
        &self, id: Uuid, state: CascadeState, resting_style: &ElementStyle,
    ) -> BTreeMap<String, CascadeDeclaration> {
        let (html, css) = self.html_css();
        let owned = CascadeWriter::scoped_state_properties(css, id, state);
        self.declarations(id, state).into_iter().filter(|(prop, decl)| {
            let rest = self.get(id, CascadeState::Default, prop)
                .map(|v| v.resolved_value)
                .unwrap_or_else(|| crate::css_ast::neutral_value_for_state_prop(prop, resting_style));
            if !owned.contains(prop) || !css_values_equivalent(prop, &decl.resolved_value, &rest) {
                return true;
            }
            let stripped = CascadeWriter::remove_scoped_property(css, id, state, prop);
            let shared = SharedPageCode::new(crate::PageCode { html: html.to_owned(), css: stripped, js: String::new() });
            let lens = CascadeLens::from_shared(&shared, self.viewport_width_px);
            let lens = if let Some(geometry) = self.container_geometry { lens.with_container_geometry(geometry) } else { lens };
            !lens.get(id, state, prop).is_some_and(|d| !css_values_equivalent(prop, &d.resolved_value, &rest))
        }).collect()
    }

    pub fn inspector_declarations(
        &self,
        id: Uuid,
        state: CascadeState,
    ) -> BTreeMap<String, CascadeDeclaration> {
        let mut decls = self.declarations(id, state);
        const VISUAL_HOST_PROPS: &[&str] = &["clip-path", "object-fit", "object-position"];
        const SHORTHAND_EXPANSIONS: &[(&str, &[&str])] = &[
            ("list-style", &["list-style-type", "list-style-position"]),
            ("padding", &["padding-top", "padding-right", "padding-bottom", "padding-left"]),
            ("padding-block", &["padding-top", "padding-bottom"]),
            ("padding-inline", &["padding-left", "padding-right"]),
            ("padding-block-start", &["padding-top"]),
            ("padding-block-end", &["padding-bottom"]),
            ("padding-inline-start", &["padding-left"]),
            ("padding-inline-end", &["padding-right"]),
            ("margin", &["margin-top", "margin-right", "margin-bottom", "margin-left"]),
            ("gap", &["row-gap", "column-gap"]),
            ("overflow", &["overflow-x", "overflow-y"]),
            ("flex-flow", &["flex-direction", "flex-wrap"]),
            ("grid-column", &["grid-column-start", "grid-column-end"]),
            ("grid-row", &["grid-row-start", "grid-row-end"]),
            ("border", &["border-color", "border-width"]),
            (
                "border-radius",
                &[
                    "border-top-left-radius",
                    "border-top-right-radius",
                    "border-bottom-right-radius",
                    "border-bottom-left-radius",
                ],
            ),
            ("font", &["font-size", "font-family", "font-weight", "font-style", "line-height"]),
            ("text-decoration", &["text-decoration-line"]),
            (
                "background",
                &[
                    "background-color",
                    "background-image",
                    "background-position",
                    "background-size",
                    "background-repeat",
                    "background-clip",
                ],
            ),
        ];
        for &prop in VISUAL_HOST_PROPS {
            if !decls.contains_key(prop)
                && let Some(decl) = self.get(id, state, prop)
            {
                decls.insert(prop.to_owned(), decl);
            }
        }
        for &(shorthand, longhands) in SHORTHAND_EXPANSIONS {
            if decls.contains_key(shorthand) {
                for &longhand in longhands {
                    if !decls.contains_key(longhand)
                        && let Some(decl) = self.get(id, state, longhand)
                    {
                        decls.insert(longhand.to_owned(), decl);
                    }
                }
            }
        }
        decls
    }

    pub fn get(&self, id: Uuid, state: CascadeState, property: &str) -> Option<CascadeDeclaration> {
        let key = property.to_ascii_lowercase();
        let (html, css) = self.html_css();
        if let Some(interaction) = state.to_interaction() {
            if let LensSource::Shared(code) = self.source {
                let ast = code.combined_css_ast();
                if !ast
                    .rules
                    .iter()
                    .any(|r| r.selectors.iter().any(|s| s.states.contains(&interaction)))
                {
                    return None;
                }
            }
            let ids = BTreeSet::from([id]);
            let mut all_states = match self.source {
                LensSource::Shared(code) => {
                    self.container_geometry.map_or_else(
                        || ranked_layer_states_for_width(code, &ids, self.viewport_width_px),
                        |geometry| crate::authored_geometry::measured_ranked_layer_states(code, id, self.viewport_width_px, geometry),
                    )
                }
                LensSource::Borrowed { .. } => {
                    read_ranked_layer_states_for_width(html, css, &ids, self.viewport_width_px)
                }
            };
            let state_decls = all_states.remove(&(id, interaction))?;
            let (priorities, local_vars, has_negated_state) = match self.source {
                LensSource::Shared(code) => {
                    if let Some(geometry) = self.container_geometry {
                        let (_, mut prios, mut vars) =
                            crate::authored_geometry::measured_layer_declarations(
                                code,
                                id,
                                self.viewport_width_px,
                                geometry,
                            );
                        (
                            prios.remove(&id).unwrap_or_default(),
                            vars.remove(&id).unwrap_or_default(),
                            true,
                        )
                    } else {
                        let has_negated = code.combined_css_ast().rules.iter().any(|r| {
                            r.selectors
                                .iter()
                                .any(|s| s.negated_states.contains(&interaction))
                        });
                        if !has_negated {
                            let cached = code.cached_base_cascade(self.viewport_width_px);
                            (
                                cached.priorities.get(&id).cloned().unwrap_or_default(),
                                cached.vars.get(&id).cloned().unwrap_or_default(),
                                false,
                            )
                        } else {
                            let (_, mut prios, mut vars) = crate::authored_geometry::layer_base_declarations_priorities_and_vars_from_shared_for_state(
                                code,
                                self.viewport_width_px,
                                interaction,
                            );
                            (
                                prios.remove(&id).unwrap_or_default(),
                                vars.remove(&id).unwrap_or_default(),
                                true,
                            )
                        }
                    }
                }
                LensSource::Borrowed { .. } => {
                    let (_, mut prios, mut vars) =
                        cascade_declarations_priorities_and_vars_for_state(
                            html,
                            css,
                            self.viewport_width_px,
                            Some(interaction),
                        );
                    (
                        prios.remove(&id).unwrap_or_default(),
                        vars.remove(&id).unwrap_or_default(),
                        true,
                    )
                }
            };
            let local_vars = self.merge_project_vars(local_vars);
            let state_vars = Self::build_state_vars(&local_vars, &priorities, &state_decls);
            let direct = state_decls
                .get(&key)
                .map(|(prio, raw)| (*prio, strip_css_important(raw).to_owned(), key.as_str()));
            let shorthand = Self::shorthand_sources(&key).filter_map(|sh| {
                let (prio, raw) = state_decls.get(sh)?;
                let extracted = Self::extract_from_shorthand(&key, sh, raw)?;
                Some((*prio, extracted, sh))
            }).max_by_key(|candidate|candidate.0);
            let (state_prio, clean_raw, origin_prop) = match (direct, shorthand) {
                (Some(d), Some(s)) => {
                    if s.0 > d.0 {
                        s
                    } else {
                        d
                    }
                }
                (Some(d), None) => d,
                (None, Some(s)) => s,
                (None, None) => {
                    if state_vars != local_vars {
                        let raw_base = match self.source {
                            LensSource::Shared(code) if !has_negated_state && self.container_geometry.is_none() => {
                                code.cached_base_cascade(self.viewport_width_px)
                                    .raw
                                    .get(&id)
                                    .cloned()
                                    .unwrap_or_default()
                            }
                            LensSource::Shared(code) if self.container_geometry.is_none() => {
                                crate::authored_geometry::raw_layer_declarations_from_shared_for_state(
                                    code,
                                    self.viewport_width_px,
                                    interaction,
                                )
                                .remove(&id)
                                .unwrap_or_default()
                            }
                            _ => cascade_declarations_for_state(
                                html,
                                css,
                                self.viewport_width_px,
                                false,
                                Some(interaction),
                            )
                            .remove(&id)
                            .unwrap_or_default(),
                        };
                        let base_raw = raw_base.get(&key).cloned().or_else(|| {
                            Self::shorthand_sources(&key).find_map(|sh| raw_base.get(sh).and_then(|v|Self::extract_from_shorthand(&key,sh,v)))
                        });
                        if let Some(raw_val) = base_raw
                            && has_css_var_function(&raw_val)
                        {
                            let clean_raw = strip_css_important(&raw_val).to_owned();
                            let base_resolved = resolve_css_vars(&clean_raw, &local_vars);
                            let state_resolved = resolve_css_vars(&clean_raw, &state_vars);
                            if !state_resolved.eq_ignore_ascii_case(&base_resolved) {
                                return Some(CascadeDeclaration {
                                    property: key.clone(),
                                    raw_value: clean_raw,
                                    resolved_value: state_resolved,
                                    origin: Self::origin_for(
                                        css,
                                        id,
                                        state,
                                        &key,
                                        priorities.get(&key).copied(),
                                    ),
                                });
                            }
                        }
                    }
                    return None;
                }
            };
            let base_blocker = priorities
                .get(&key)
                .copied()
                .into_iter()
                .chain(
                    Self::shorthand_sources(&key).filter_map(|sh| priorities.get(sh).copied()),
                )
                .max();
            if let Some(base_prio) = base_blocker
                && base_prio > state_prio
            {
                return None;
            }
            let resolved_value = if has_css_var_function(&clean_raw) {
                let value = resolve_css_vars(&clean_raw, &state_vars);
                if origin_prop == "border-radius" && key != "border-radius" {
                    radius_shorthand_corner(&value, &key).unwrap_or(value)
                } else if origin_prop!=key && matches!(key.as_str(),"text-wrap-mode"|"text-wrap-style"|"font-variant-numeric") {
                    Self::extract_from_shorthand(&key,origin_prop,&value).unwrap_or(value)
                } else { value }
            } else {
                clean_raw.clone()
            };
            return Some(CascadeDeclaration {
                property: key.clone(),
                raw_value: clean_raw,
                resolved_value,
                origin: Self::origin_for(css, id, state, origin_prop, Some(state_prio)),
            });
        }
        let (resolved_map, raw_decls, priorities, local_vars) = match self.source {
            LensSource::Shared(code) if self.container_geometry.is_none() => {
                let cached = code.cached_base_cascade(self.viewport_width_px);
                (
                    cached.resolved.get(&id).cloned().unwrap_or_default(),
                    cached.raw.get(&id).cloned().unwrap_or_default(),
                    cached.priorities.get(&id).cloned().unwrap_or_default(),
                    cached.vars.get(&id).cloned().unwrap_or_default(),
                )
            }
            LensSource::Shared(code) => {
                let geometry = self.container_geometry.expect("geometry checked above");
                let cached = code.cached_measured_cascade(id, self.viewport_width_px, geometry);
                (
                    cached.resolved.clone(),
                    cached.raw.clone(),
                    cached.priorities.clone(),
                    cached.vars.clone(),
                )
            }
            LensSource::Borrowed { .. } => {
                let (mut vals, mut prios, mut vars) =
                    cascade_declarations_priorities_and_vars_for_state(
                        html,
                        css,
                        self.viewport_width_px,
                        None,
                    );
                (
                    vals.remove(&id).unwrap_or_default(),
                    self.raw_layer_declarations(id),
                    prios.remove(&id).unwrap_or_default(),
                    vars.remove(&id).unwrap_or_default(),
                )
            }
        };
        let local_vars = self.merge_project_vars(local_vars);
        let (raw_value,resolved_value,priority,origin_prop)=Self::default_value(&key,&raw_decls,&resolved_map,&priorities,&local_vars)?;
        Some(CascadeDeclaration {
            property:key,
            raw_value,
            resolved_value,
            origin:Self::origin_for(css,id,CascadeState::Default,&origin_prop,priority),
        })
    }

    fn default_value(
        key:&str, raw_decls:&BTreeMap<String,String>, resolved_map:&BTreeMap<String,String>,
        priorities:&BTreeMap<String,CascadePriority>, local_vars:&BTreeMap<String,String>,
    )->Option<(String,String,Option<CascadePriority>,String)> {
        let direct_raw = raw_decls.get(key).cloned();
        let direct_resolved = resolved_map.get(key).cloned();
        let direct_prio = priorities.get(key).copied();
        let shorthand_candidate = Self::shorthand_sources(key)
            .filter_map(|sh| {
                let raw_sh = raw_decls.get(sh).or_else(|| resolved_map.get(sh))?;
                let extract = |value: &str| {
                    Self::extract_from_shorthand(key,sh,value)
                };
                let extracted_resolved = resolved_map.get(sh)
                    .and_then(|v| {
                        if matches!(sh, "border-radius" | "gap" | "grid" | "grid-template" | "grid-column" | "grid-row" | "inset" | "margin" | "padding" | "flex-flow" | "margin-block" | "overflow" | "text-wrap" | "white-space" | "font-variant")
                            && has_css_var_function(v) {
                            extract(&resolve_css_vars(v, local_vars))
                        } else { extract(v) }
                    });
                let extracted_raw = extract(raw_sh).or_else(|| extracted_resolved.clone())?;
                let extracted_resolved = extracted_resolved.unwrap_or_else(|| extracted_raw.clone());
                Some((priorities.get(sh).copied(), extracted_raw, extracted_resolved, sh))
            })
            .max_by_key(|candidate| candidate.0);
        let use_shorthand = match (direct_raw.is_some() || direct_resolved.is_some(), &shorthand_candidate) {
            (false, Some(_)) => true,
            (true, Some((Some(sh_prio), _, _, _))) => {
                direct_prio.is_none_or(|d_prio| *sh_prio > d_prio)
            }
            _ => false,
        };
        let (raw_value, resolved_raw, priority, origin_prop) = if use_shorthand {
            let (sh_prio, sh_raw, sh_res, sh_name) = shorthand_candidate?;
            (sh_raw, sh_res, sh_prio, sh_name)
        } else {
            let resolved_raw = direct_resolved.or_else(|| direct_raw.clone())?;
            let raw_value = direct_raw.unwrap_or_else(|| resolved_raw.clone());
            (raw_value, resolved_raw, direct_prio, key)
        };
        let resolved_value = if has_css_var_function(&resolved_raw) {
            resolve_css_vars(&resolved_raw, local_vars)
        } else {
            resolved_raw
        };
        Some((strip_css_important(&raw_value).to_owned(),strip_css_important(&resolved_value).to_owned(),priority,origin_prop.to_owned()))
    }

    pub(crate) fn document_base_fills(code:&SharedPageCode,width:f64)->BTreeMap<Uuid,crate::document_fills::BaseFillProjection>{
        if !code.css.contains("--desegnos-fill-base-") && !code.html.contains("--desegnos-fill-base-"){return BTreeMap::new();}
        let raw=crate::authored_geometry::raw_layer_declarations_from_shared(code,width);
        if !raw.values().any(|map|map.get("background-image").is_some_and(|v|v.contains("--desegnos-fill-base-"))){ return BTreeMap::new(); }
        let (resolved,priorities,vars)=layer_base_declarations_priorities_and_vars(code,width);
        raw.iter().filter_map(|(&id,raw_decls)|{
            if !raw_decls.get("background-image").is_some_and(|v|v.contains("--desegnos-fill-base-")){return None;}
            let resolved_map=resolved.get(&id)?;
            let empty=BTreeMap::new();
            let empty_prio=BTreeMap::new();
            let priorities=priorities.get(&id).unwrap_or(&empty_prio);
            let vars=vars.get(&id).unwrap_or(&empty);
            let (im_raw,im_res,_,_)=Self::default_value("background-image",raw_decls,resolved_map,priorities,vars)?;
            let colour=Self::default_value("background-color",raw_decls,resolved_map,priorities,vars).map(|(raw,resolved,_,_)|(raw,resolved));
            crate::document_fills::BaseFillProjection::from_values(&im_raw,&im_res,colour).map(|projection|(id,projection))
        }).collect()
    }

    pub fn var_token(&self, id: Uuid, state: CascadeState, property: &str) -> Option<String> {
        self.get(id, state, property)
            .and_then(|decl| decl.var_token().map(str::to_owned))
    }

    pub fn element_style(&self, id: Uuid, base: &ElementStyle) -> ElementStyle {
        if let (LensSource::Shared(code), Some(geometry)) = (&self.source, self.container_geometry) {
            let (mut values, mut prios, _) = crate::authored_geometry::measured_layer_declarations(
                code, id, self.viewport_width_px, geometry,
            );
            let mut style = base.clone();
            let values = values.remove(&id).unwrap_or_default();
            let id_prios = prios.remove(&id);
            if let Some(static_values) = code.cached_declarations_for_width(self.viewport_width_px).get(&id) {
                let mut defaults = crate::empty_element(crate::ElementKind::Box,
                    crate::Rect { x: 0., y: 0., width: 0., height: 0. });
                defaults.style.fill = None;
                let mut resets = crate::sidebar_style(&defaults);
                resets.retain(|property, _| static_values.contains_key(property) && !values.contains_key(property));
                crate::authored_geometry::apply_css_style_changes(None, &resets, &mut style, None);
            }
            crate::authored_geometry::apply_css_style_changes_with_priorities(None, &values, id_prios.as_ref(), &mut style, None);
            if self.html_css().1.contains("--desegnos-fill-base-"){crate::document_fills::project_base_fill(self,id,&mut style);}
            return style;
        }
        let mut style = match self.source {
            LensSource::Shared(code) => resolve_element_style_from_shared_code_for_width(
                code,
                id,
                base,
                self.viewport_width_px,
            ),
            LensSource::Borrowed { html, css } => resolve_element_style_from_code_for_width(
                html,
                css,
                id,
                base,
                self.viewport_width_px,
            ),
        };
        if style.references.fill.is_some() || style.references.stroke.is_some()
            || style.references.text_colour.is_some()
        {
            let (mut declarations, mut prios, _) = match self.source {
                LensSource::Shared(code) => {
                    layer_base_declarations_priorities_and_vars(code, self.viewport_width_px)
                }
                LensSource::Borrowed { html, css } => {
                    cascade_declarations_priorities_and_vars_for_width(html, css, self.viewport_width_px)
                }
            };
            let id_prios = prios.remove(&id);
            if let Some(mut values) = declarations.remove(&id) {
                values.retain(|property, _| matches!(property.as_str(),
                    "background" | "background-color" | "background-image" | "border-color"
                    | "border-top-color" | "border-right-color" | "border-bottom-color"
                    | "border-left-color" | "border" | "border-top" | "border-right"
                    | "border-bottom" | "border-left" | "border-style" | "border-top-style"
                    | "border-right-style" | "border-bottom-style" | "border-left-style"
                    | "border-width" | "border-top-width" | "border-right-width"
                    | "border-bottom-width" | "border-left-width" | "color"
                ));
                crate::authored_geometry::apply_css_style_changes_with_priorities(None, &values, id_prios.as_ref(), &mut style, None);
            }
        }
        if self.html_css().1.contains("--desegnos-fill-base-"){crate::document_fills::project_base_fill(self,id,&mut style);}
        style
    }
}

pub(crate) struct DefaultCascadeSnapshot {
    raw:BTreeMap<Uuid,BTreeMap<String,String>>,
    values:BTreeMap<Uuid,BTreeMap<String,String>>,
    priorities:BTreeMap<Uuid,BTreeMap<String,CascadePriority>>,
    vars:BTreeMap<Uuid,BTreeMap<String,String>>,
}
pub(crate) struct DefaultCascadeTerm {
    pub raw_value:String,
    pub resolved_value:String,
    pub inline_important:bool,
}
impl DefaultCascadeSnapshot {
    pub(crate) fn new(code:&SharedPageCode,width:f64)->Self{
        let raw=crate::authored_geometry::raw_layer_declarations_from_shared(code,width);
        let (values,priorities,vars)=layer_base_declarations_priorities_and_vars(code,width);
        Self{raw,values,priorities,vars}
    }
    pub(crate) fn get(&self,id:Uuid,prop:&str)->Option<DefaultCascadeTerm>{
        let empty=BTreeMap::new();let empty_priorities=BTreeMap::new();
        let (raw_value,resolved_value,priority,_)=CascadeLens::default_value(prop,
            self.raw.get(&id).unwrap_or(&empty),self.values.get(&id).unwrap_or(&empty),
            self.priorities.get(&id).unwrap_or(&empty_priorities),self.vars.get(&id).unwrap_or(&empty))?;
        Some(DefaultCascadeTerm{raw_value,resolved_value,inline_important:priority.is_some_and(|(important,inline,..)|important&&inline)})
    }
    pub(crate) fn verifies(&self,id:Uuid,prop:&str,value:&str)->bool{
        !self.get(id,"all").is_some_and(|d|d.inline_important)
            &&self.get(id,prop).is_some_and(|d|!d.inline_important
                &&(css_values_equivalent(prop,&d.raw_value,value)||css_values_equivalent(prop,&d.resolved_value,value)))
    }
}

pub(crate) fn modifier_source(code:&crate::PageCode,css:&str)->SharedPageCode {
    SharedPageCode::new(crate::PageCode {html:code.html.clone(),css:css.to_owned(),js:code.js.clone()})
}

pub(crate) fn verify_modifier_value(shared:&SharedPageCode,width:f64,target:Uuid,prop:&str,value:&str,
    geometry:Option<&crate::BrowserLayerContainers>) -> bool {
    let lens=CascadeLens::from_shared(shared,width);
    let lens=if let Some(geometry)=geometry {lens.with_container_geometry(geometry)} else {lens};
    if lens.get(target,CascadeState::Default,"all").is_some_and(|d| matches!(d.origin,crate::RuleOrigin::InlineStyle{important:true})) {
        return false;
    }
    lens.get(target,CascadeState::Default,prop).is_some_and(|d|
        !matches!(d.origin,crate::RuleOrigin::InlineStyle{important:true}) &&
        (crate::css_ast::css_values_equivalent(prop,&d.raw_value,value)
            || crate::css_ast::css_values_equivalent(prop,&d.resolved_value,value)))
}

pub struct CascadeWriter;

fn css_has_conditional_override_risk(css: &str, prop: &str) -> bool {
    let lower = css.to_ascii_lowercase();
    (lower.contains("@container") || lower.contains("@scope"))
        && (lower.contains(prop) || lower.contains("all:")
            || CascadeLens::shorthand_sources(prop).any(|shorthand| lower.contains(shorthand)))
}

pub(crate) fn inline_shorthand_covers_property(decl_prop: &str, prop: &str) -> bool {
    decl_prop.eq_ignore_ascii_case(prop)
        || CascadeLens::shorthand_sources(prop).any(|shorthand|decl_prop.eq_ignore_ascii_case(shorthand))
        || decl_prop.eq_ignore_ascii_case("all")
        || (decl_prop.eq_ignore_ascii_case("background")
            && matches!(prop, "background-color" | "background-image"))
        || (decl_prop.eq_ignore_ascii_case("font")
            && matches!(
                prop,
                "font-family" | "font-size" | "font-weight" | "font-style" | "line-height"
            ))
        || (decl_prop.eq_ignore_ascii_case("border")
            && matches!(
                prop,
                "border-color"
                    | "border-width"
                    | "border-style"
                    | "border-top"
                    | "border-right"
                    | "border-bottom"
                    | "border-left"
            ))
        || (decl_prop.eq_ignore_ascii_case("padding")
            && matches!(
                prop,
                "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
            ))
        || (decl_prop.eq_ignore_ascii_case("gap") && matches!(prop, "row-gap" | "column-gap"))
        || (decl_prop.eq_ignore_ascii_case("inset") && matches!(prop, "top" | "right" | "bottom" | "left"))
        || (decl_prop.eq_ignore_ascii_case("margin") && matches!(prop, "margin-top" | "margin-right" | "margin-bottom" | "margin-left"))
        || (matches!(decl_prop, "grid" | "grid-template") && matches!(prop, "grid-template-columns" | "grid-template-rows"))
        || (decl_prop.eq_ignore_ascii_case("grid-column") && matches!(prop, "grid-column-start" | "grid-column-end"))
        || (decl_prop.eq_ignore_ascii_case("grid-row") && matches!(prop, "grid-row-start" | "grid-row-end"))
        || (decl_prop.eq_ignore_ascii_case("text-decoration")
            && matches!(prop, "text-decoration-line" | "text-decoration-color"))
}

fn wrapped_child_has_inline_important(html: &str, id: Uuid, prop: &str) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    let doc = dom_query::Document::from(html);
    let sel = format!(
        r#"[data-d="{id}"] > button:only-child, [data-d="{id}"] > a:only-child, [data-d="{id}"] > input:only-child, [data-d="{id}"] > select:only-child, [data-d="{id}"] > textarea:only-child, [data-desegnos-id="{id}"] > button:only-child, [data-desegnos-id="{id}"] > a:only-child, [data-desegnos-id="{id}"] > input:only-child, [data-desegnos-id="{id}"] > select:only-child, [data-desegnos-id="{id}"] > textarea:only-child"#
    );
    for node in doc.select(&sel).nodes() {
        if let Some(style) = node.attr("style") {
            for decl in crate::css_ast::parse_inline_style_declarations(&style) {
                if decl.important && inline_shorthand_covers_property(&decl.property, prop) {
                    return true;
                }
            }
        }
    }
    false
}

fn border_has_no_width(value: &str) -> bool {
    use lightningcss::properties::border::{Border, BorderSideWidth, LineStyle};
    use lightningcss::traits::{Parse, Zero};

    Border::parse_string(value).is_ok_and(|border| {
        matches!(border.style, LineStyle::None | LineStyle::Hidden)
            || matches!(border.width, BorderSideWidth::Length(length) if length.is_zero())
    })
}

impl CascadeWriter {
    pub fn write_scoped_property(
        html: &str,
        css: &str,
        id: Uuid,
        viewport_width_px: f64,
        state: CascadeState,
        property: &str,
        value: &str,
    ) -> CascadeWriteResult {
        Self::write_scoped_property_with_geometry(
            html, css, id, viewport_width_px, state, property, value, None,
        )
    }

    pub fn write_scoped_property_with_geometry(
        html: &str,
        css: &str,
        id: Uuid,
        viewport_width_px: f64,
        state: CascadeState,
        property: &str,
        value: &str,
        geometry: Option<&crate::BrowserLayerContainers>,
    ) -> CascadeWriteResult {
        let prop = if property.starts_with("--") {
            property.to_owned()
        } else {
            property.to_ascii_lowercase()
        };
        let clean = strip_css_important(value).trim().to_owned();
        let candidate_decl = |candidate: &str, cstate: CascadeState| {
            if let Some(geometry) = geometry {
                let code = SharedPageCode::new(crate::PageCode {
                    html: html.to_owned(), css: candidate.to_owned(), js: String::new(),
                });
                CascadeLens::from_shared(&code, viewport_width_px)
                    .with_container_geometry(geometry)
                    .get(id, cstate, &prop)
            } else {
                CascadeLens::new(html, candidate, viewport_width_px).get(id, cstate, &prop)
            }
        };
        if state == CascadeState::Default {
            if prop == "background-image"
                && crate::document_fills::find_inline_stack_span(css, id).is_some()
            {
                let mut page = crate::PageCode {
                    html: html.to_owned(),
                    css: css.to_owned(),
                    js: String::new(),
                };
                if let Ok(true) = crate::document_fills::try_patch_inline_stack_background_image(
                    &mut page,
                    None,
                    id,
                    viewport_width_px,
                    &clean,
                    geometry,
                ) {
                    return CascadeWriteResult {
                        css: page.css,
                        selector: id.to_string(),
                        applied_value: Some(clean),
                        verified: true,
                    };
                }
            }
            let mut cleaned_css = css.to_owned();
            remove_inspector_css_property(&mut cleaned_css, id, &prop);
            let pre_lens = CascadeLens::new(html, &cleaned_css, viewport_width_px);
            let inline_all_important = pre_lens
                .get(id, CascadeState::Default, "all")
                .is_some_and(|d| matches!(d.origin, RuleOrigin::InlineStyle { important: true }));
            if inline_all_important {
                return CascadeWriteResult {
                    css: css.to_owned(),
                    selector: id.to_string(),
                    applied_value: None,
                    verified: false,
                };
            }
            let force_hi_layer = pre_lens.get(id, CascadeState::Default, "all").is_some()
                || css_has_conditional_override_risk(&cleaned_css, &prop);
            let matches_default = |candidate: &str| {
                html.trim().is_empty()
                    || candidate_decl(candidate, CascadeState::Default)
                        .is_some_and(|decl| {
                            css_values_equivalent(&prop, &decl.raw_value, &clean)
                                || css_values_equivalent(&prop, &decl.resolved_value, &clean)
                        })
            };
            let prefix = managed_selector_prefix(html, id);
            let base_selector = format!("{prefix}{id}");
            let hi_selector = format!("{prefix}{id}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
            const STATES: [CascadeState; 6] = [CascadeState::Hover,CascadeState::Focus,CascadeState::FocusVisible,CascadeState::Active,CascadeState::Disabled,CascadeState::Checked];
            let source_stripped = Self::remove_scoped_property(&cleaned_css, id, CascadeState::Default, &prop);
            let state_sensitive = crate::css_ast::has_state_dependent_property_for_element(
                html,
                &source_stripped,
                id,
                &prop,
                viewport_width_px,
            );
            let wrapped_visual = crate::page_code::is_wrapped_control_html(html, id)
                && crate::page_code::is_wrapped_control_visual_property(&prop);
            if !html.trim().is_empty()
                && !force_hi_layer
                && !wrapped_visual
                && prop != "all"
                && let Some((block, selector)) = crate::page_code::find_single_owner_class_block(
                    html,
                    &source_stripped,
                    id,
                    Some(&prop),
                )
            {
                let before_states = state_sensitive.then(|| {
                    STATES.map(|st| candidate_decl(&source_stripped, st))
                });
                let states_ok = |candidate: &str| match &before_states {
                    None => true,
                    Some(before) => STATES.iter().zip(before.iter()).all(|(st, old)| {
                        match (old, candidate_decl(candidate, *st)) {
                            (None, None) => true,
                            (Some(old), Some(new)) => {
                                css_values_equivalent(&prop, &old.raw_value, &new.raw_value)
                                    && css_values_equivalent(
                                        &prop,
                                        &old.resolved_value,
                                        &new.resolved_value,
                                    )
                            }
                            _ => false,
                        }
                    }),
                };
                for move_to_end in [false, true] {
                    let cand = crate::page_code::patch_block_declaration(
                        &source_stripped,
                        &block,
                        &prop,
                        Some(&clean),
                        move_to_end,
                    );
                    if matches_default(&cand) && states_ok(&cand) {
                        return CascadeWriteResult {
                            css: cand,
                            selector,
                            applied_value: Some(clean),
                            verified: true,
                        };
                    }
                }
            }
            if state_sensitive && !html.trim().is_empty() {
                let source = source_stripped;
                let before = STATES.map(|state|candidate_decl(&source,state));
                let wrapped = crate::page_code::is_wrapped_control_visual_property(&prop)
                    && crate::page_code::is_wrapped_control_html(html,id);
                let states_match = |candidate: &str| {
                    STATES.iter().zip(before.iter()).all(|(state,old)| {
                        match (old,candidate_decl(candidate,*state)) {
                            (None,None)=>true,
                            (Some(old),Some(new))=>css_values_equivalent(&prop,&old.raw_value,&new.raw_value)
                                && css_values_equivalent(&prop,&old.resolved_value,&new.resolved_value),
                            _=>false,
                        }
                    })
                };
                let ancestor_vars = crate::css_ast::ancestor_state_var_selectors(
                    html,
                    &source,
                    id,
                    &prop,
                    viewport_width_px,
                );
                if matches!(ancestor_vars, crate::css_ast::AncestorStateVars::Unsupported) {
                    return CascadeWriteResult {
                        css: css.to_owned(),
                        selector: base_selector,
                        applied_value: None,
                        verified: false,
                    };
                }
                let has_ancestor_vars = matches!(
                    ancestor_vars,
                    crate::css_ast::AncestorStateVars::Selectors(_)
                );
                if !has_ancestor_vars {
                    let rest = crate::css_ast::write_rest_priority_override(
                        html, &source, id, &prop, &clean, wrapped,
                    );
                    if let Some(rest) = rest
                        && matches_default(&rest)
                        && states_match(&rest)
                    {
                        return CascadeWriteResult {
                            css: rest,
                            selector: base_selector,
                            applied_value: Some(clean),
                            verified: true,
                        };
                    }
                }
                let base_before = candidate_decl(&source, CascadeState::Default);
                let mut negations = String::new();
                for (st, old) in STATES.iter().zip(before.iter()) {
                    let differs_from_rest = match (&base_before, old) {
                        (Some(r), Some(s)) => {
                            !css_values_equivalent(&prop, &r.resolved_value, &s.resolved_value)
                        }
                        (None, Some(_)) => true,
                        _ => false,
                    };
                    if differs_from_rest
                        && let Some(interaction) = st.to_interaction()
                        && crate::css_ast::target_has_own_state_var_or_decl(
                            html,
                            &source,
                            id,
                            interaction,
                            &prop,
                            viewport_width_px,
                        )
                        && let Some(suf) = st.state_suffix()
                    {
                        negations.push_str(&format!(":not({suf})"));
                    }
                }
                if let crate::css_ast::AncestorStateVars::Selectors(anc_sels) = ancestor_vars {
                    for clause in anc_sels {
                        negations.push_str(&format!(":not({clause})"));
                    }
                }
                if !negations.is_empty() {
                    let child = if wrapped {
                        crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX
                    } else {
                        ""
                    };
                    let neg_sel = format!("{prefix}{id}{child}{negations}");
                    let neg_hi = format!("{prefix}{id}{child}{negations}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
                    let plain_patch = BTreeMap::from([(prop.clone(), Some(clean.clone()))]);
                    let imp_val = format!("{clean}!important");
                    let imp_patch = BTreeMap::from([(prop.clone(), Some(imp_val.clone()))]);
                    for (sel, patch_map, applied) in [
                        (&neg_sel, &plain_patch, &clean),
                        (&neg_hi, &plain_patch, &clean),
                        (&neg_sel, &imp_patch, &imp_val),
                        (&neg_hi, &imp_patch, &imp_val),
                    ] {
                        let cand = patch_managed_css(&source, sel, None, patch_map);
                        if matches_default(&cand) && states_match(&cand) {
                            return CascadeWriteResult {
                                css: cand,
                                selector: sel.clone(),
                                applied_value: Some(applied.clone()),
                                verified: true,
                            };
                        }
                    }
                }
                return CascadeWriteResult {css:css.to_owned(),selector:base_selector,applied_value:None,verified:false};
            }
            if force_hi_layer {
                let imp = format!("{clean}!important");
                let mut without_base = BTreeMap::new();
                without_base.insert(prop.clone(), None);
                let base_cleaned = patch_managed_css(&cleaned_css, &base_selector, None, &without_base);
                let mut imp_patch = BTreeMap::new();
                imp_patch.insert(prop.clone(), Some(imp.clone()));
                let hi_css = patch_managed_css(&base_cleaned, &hi_selector, None, &imp_patch);
                if matches_default(&hi_css) {
                    return CascadeWriteResult {
                        css: hi_css,
                        selector: hi_selector,
                        applied_value: Some(imp),
                        verified: true,
                    };
                }
                return CascadeWriteResult {
                    css: css.to_owned(),
                    selector: hi_selector,
                    applied_value: None,
                    verified: false,
                };
            }
            let (next_css, selector, applied_value) =
                apply_base_css_override(html, &cleaned_css, id, &prop, viewport_width_px, &clean);
            if matches_default(&next_css) {
                return CascadeWriteResult {
                    css: next_css,
                    selector,
                    applied_value,
                    verified: true,
                };
            }
            if selector != hi_selector {
                let imp = format!("{clean}!important");
                let mut imp_patch = BTreeMap::new();
                imp_patch.insert(prop.clone(), Some(imp.clone()));
                let imp_css = patch_managed_css(&cleaned_css, &base_selector, None, &imp_patch);
                if matches_default(&imp_css) {
                    return CascadeWriteResult {
                        css: imp_css,
                        selector: base_selector,
                        applied_value: Some(imp),
                        verified: true,
                    };
                }
                let mut without_base = BTreeMap::new();
                without_base.insert(prop.clone(), None);
                let base_cleaned = patch_managed_css(&cleaned_css, &base_selector, None, &without_base);
                let hi_css = patch_managed_css(&base_cleaned, &hi_selector, None, &imp_patch);
                if matches_default(&hi_css) {
                    return CascadeWriteResult {
                        css: hi_css,
                        selector: hi_selector,
                        applied_value: Some(imp),
                        verified: true,
                    };
                }
            }
            return CascadeWriteResult {
                css: css.to_owned(),
                selector,
                applied_value: None,
                verified: false,
            };
        }

        let suffix = state.state_suffix_for_html(html, id);
        let prefix = managed_selector_prefix(html, id);
        let use_child = if crate::page_code::is_wrapped_control_html(html,id)
            && let Some(interaction)=state.to_interaction()
        {
            let code=SharedPageCode::new(crate::PageCode{html:html.to_owned(),css:css.to_owned(),js:String::new()});
            let (outer,child)=crate::authored_geometry::wrapped_state_subjects(&code,id,interaction,viewport_width_px,geometry);
            match (outer.get(&prop),child.get(&prop)) {
                (Some((a,_)),Some((b,_)))=>b>=a,
                (None,Some(_))=>true,
                (Some(_),None)=>false,
                (None,None)=>crate::page_code::is_wrapped_control_visual_property(&prop),
            }
        } else {false};
        let child = if use_child {
            if wrapped_child_has_inline_important(html, id, &prop) {
                return CascadeWriteResult {
                    css: css.to_owned(),
                    selector: id.to_string(),
                    applied_value: None,
                    verified: false,
                };
            }
            crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX
        } else {
            ""
        };
        let base_selector = format!("{prefix}{id}{child}{suffix}");
        let mut patch = BTreeMap::new();
        patch.insert(prop.clone(), Some(clean.clone()));
        let cleaned_css = Self::remove_scoped_property(css, id, state, &prop);
        let plain_css = patch_managed_css(&cleaned_css, &base_selector, None, &patch);
        let matches = |candidate: &str| {
            candidate_decl(candidate, state)
                .is_some_and(|decl| {
                    css_values_equivalent(&prop, &decl.raw_value, &clean)
                        || css_values_equivalent(&prop, &decl.resolved_value, &clean)
                })
        };
        let conditional_risk = css_has_conditional_override_risk(css, &prop);
        if html.is_empty() || (!conditional_risk && matches(&plain_css)) {
            return CascadeWriteResult {
                css: plain_css,
                selector: base_selector,
                applied_value: Some(clean),
                verified: true,
            };
        }

        let important = format!("{clean}!important");
        patch.insert(prop.clone(), Some(important.clone()));
        let hi_selector = format!("{base_selector}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
        let mut without_base = BTreeMap::new();
        without_base.insert(prop.clone(), None);
        let base_cleaned = patch_managed_css(&cleaned_css, &base_selector, None, &without_base);
        let hi_css = patch_managed_css(&base_cleaned, &hi_selector, None, &patch);
        let verified = matches(&hi_css);
        CascadeWriteResult {
            css: if verified { hi_css } else { css.to_owned() },
            selector: hi_selector,
            applied_value: if verified { Some(important) } else { None },
            verified,
        }
    }

    pub fn scoped_state_properties(css: &str, id: Uuid, state: CascadeState) -> BTreeSet<String> {
        let mut props = BTreeSet::new();
        for prefix in ["", "desegnos:"] {
            for suffix in state.all_state_suffixes() {
                for child in ["", crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX] {
                    let base = format!("{prefix}{id}{child}{suffix}");
                    for selector in [base.clone(), format!("{base}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}")] {
                        props.extend(read_managed_css(css, &selector, None).into_keys());
                    }
                }
            }
        }
        props
    }

    pub fn remove_scoped_property(
        css: &str,
        id: Uuid,
        state: CascadeState,
        property: &str,
    ) -> String {
        let prop = if property.starts_with("--") {
            property.to_owned()
        } else {
            property.to_ascii_lowercase()
        };
        let mut patch = BTreeMap::new();
        patch.insert(prop.clone(), None);
        let mut next = css.to_owned();
        for prefix in ["", "desegnos:"] {
            for suffix in state.all_state_suffixes() {
                let base_selector = format!("{prefix}{id}{suffix}");
                let hi_selector = format!("{base_selector}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
                next = patch_managed_css(&next, &base_selector, None, &patch);
                next = patch_managed_css(&next, &hi_selector, None, &patch);
                let child = crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX;
                let wrapped_base = format!("{prefix}{id}{child}{suffix}");
                let wrapped_hi = format!("{wrapped_base}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
                next = patch_managed_css(&next, &wrapped_base, None, &patch);
                next = patch_managed_css(&next, &wrapped_hi, None, &patch);
            }
        }
        if state == CascadeState::Default {
            remove_inspector_css_property(&mut next, id, &prop);
            let id_str = id.to_string();
            let negated_keys: Vec<String> = crate::page_code::scan_blocks(&next)
                .into_iter()
                .filter_map(|block| {
                    let sel = next[block.header_start..block.header_end].trim();
                    if sel.contains(&id_str) && sel.contains(":not(") {
                        sel.split(',').find_map(|arm| {
                            let trimmed = arm.trim();
                            if !trimmed.contains(&id_str) || !trimmed.contains(":not(") {
                                return None;
                            }
                            if let Some(rest) = trimmed.strip_prefix("[data-d=\"") {
                                rest.strip_prefix(&id_str)
                                    .and_then(|s| s.strip_prefix("\"]"))
                                    .map(|suffix| format!("{id_str}{suffix}"))
                            } else if let Some(rest) = trimmed.strip_prefix("[data-desegnos-id=\"") {
                                rest.strip_prefix(&id_str)
                                    .and_then(|s| s.strip_prefix("\"]"))
                                    .map(|suffix| format!("data-desegnos-id:{id_str}{suffix}"))
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    }
                })
                .collect();
            for key_sel in negated_keys {
                let mut rm = BTreeMap::new();
                rm.insert(prop.clone(), None);
                next = patch_managed_css(&next, &key_sel, None, &rm);
            }
        }
        next
    }

    pub fn remove_or_suppress_property(
        html: &str,
        css: &str,
        id: Uuid,
        viewport_width_px: f64,
        state: CascadeState,
        property: &str,
        neutral_value: &str,
    ) -> CascadeWriteResult {
        Self::remove_or_suppress_property_with_geometry(
            html, css, id, viewport_width_px, state, property, neutral_value, None, false,
        )
    }

    pub fn remove_document_state_property(
        code: &mut crate::PageCode, id: Uuid, viewport_width_px: f64,
        state: CascadeState, property: &str, geometry: Option<&crate::BrowserLayerContainers>,
    ) -> crate::Result<()> {
        let prop = if property.starts_with("--") {
            property.to_owned()
        } else {
            property.to_ascii_lowercase()
        };
        let Some(interaction) = state.to_interaction() else {
            return Err(crate::Error("The selected modifier has no interaction state.".into()));
        };
        if Self::scoped_state_properties(&code.css, id, state).contains(&prop) {
            code.css = Self::remove_scoped_property(&code.css, id, state, &prop);
            return Ok(());
        }
        let marker = format!("{}:{prop}", state.state_suffix().unwrap_or_default().trim_start_matches(':'));
        let dom = dom_query::Document::from(code.html.as_str());
        let selector = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let selection = dom.select(&selector);
        let [node] = selection.nodes() else { return Err(crate::Error("The selected layer is no longer available.".into())); };
        let existing = node.attr("data-desegnos-state-off").map(|value| value.to_string()).unwrap_or_default();
        let mut markers: BTreeSet<_> = existing.split_whitespace().map(str::to_owned).collect();
        markers.insert(marker.clone());
        let mut candidate = code.clone();
        if let Some(css) = crate::css_ast::exclude_authored_state_property(&code.html, &code.css, id, interaction, &prop, &marker)
            .map_err(crate::Error)? { candidate.css = css; }
        let marker_value = markers.into_iter().collect::<Vec<_>>().join(" ");
        candidate.html = crate::code_index::patch_layer_attributes(&code.html, id, &[("data-desegnos-state-off", Some(&marker_value))])?;
        let old_raw = SharedPageCode::new(code.clone());
        let old = crate::document_box_stroke_base(&old_raw, id).unwrap_or(old_raw);
        let old_lens = CascadeLens::from_shared(&old, viewport_width_px);
        let old_lens = if let Some(geometry) = geometry { old_lens.with_container_geometry(geometry) } else { old_lens };
        let new_raw = SharedPageCode::new(candidate.clone());
        let new = crate::document_box_stroke_base(&new_raw, id).unwrap_or(new_raw);
        let lens = CascadeLens::from_shared(&new, viewport_width_px);
        let lens = if let Some(geometry) = geometry { lens.with_container_geometry(geometry) } else { lens };
        if lens.get(id, state, &prop).is_some() {
            let mut isolated_var = false;
            if let Some(rest_decl) = old_lens.get(id, CascadeState::Default, &prop)
                && crate::authored_geometry::has_css_var_function(&rest_decl.raw_value)
            {
                let mut ref_vars = Vec::new();
                let mut search_from = 0usize;
                let raw_lower = rest_decl.raw_value.to_ascii_lowercase();
                while let Some(rel) = raw_lower[search_from..].find("var(") {
                    let start = search_from + rel + 4;
                    let slice = &rest_decl.raw_value[start..];
                    let trimmed = slice.trim_start();
                    let var_len = trimmed
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
                        .count();
                    if var_len > 2 && trimmed.starts_with("--") {
                        let name = trimmed[..var_len].to_owned();
                        if !ref_vars.contains(&name) {
                            ref_vars.push(name);
                        }
                    }
                    search_from = start;
                }
                let all_rest = old_lens.declarations(id, CascadeState::Default);
                let mut var_candidate = candidate.clone();
                let mut touched_any = false;
                for var_name in &ref_vars {
                    let used_by_other_prop = all_rest.iter().any(|(other_p, other_d)| {
                        !crate::css_ast::declaration_covers_property(other_p, &prop)
                            && !crate::css_ast::declaration_covers_property(&prop, other_p)
                            && other_d.raw_value.contains(var_name.as_str())
                    });
                    if used_by_other_prop {
                        continue;
                    }
                    if let Ok(Some(next_css)) = crate::css_ast::exclude_authored_state_property(
                        &var_candidate.html,
                        &var_candidate.css,
                        id,
                        interaction,
                        var_name,
                        &marker,
                    ) {
                        var_candidate.css = next_css;
                        touched_any = true;
                    }
                }
                if touched_any {
                    let check_raw = SharedPageCode::new(var_candidate.clone());
                    let check = crate::document_box_stroke_base(&check_raw, id).unwrap_or(check_raw);
                    let check_lens = CascadeLens::from_shared(&check, viewport_width_px);
                    let check_lens = if let Some(geometry) = geometry {
                        check_lens.with_container_geometry(geometry)
                    } else {
                        check_lens
                    };
                    let after_state = check_lens.get(id, state, &prop);
                    let after_rest = check_lens.get(id, CascadeState::Default, &prop);
                    let cleared = match (after_state, after_rest) {
                        (None, _) => true,
                        (Some(s), Some(r)) => {
                            css_values_equivalent(&prop, &s.resolved_value, &r.resolved_value)
                        }
                        _ => false,
                    };
                    if cleared {
                        candidate = var_candidate;
                        isolated_var = true;
                    }
                }
            }
            if !isolated_var {
                return Err(crate::Error(format!(
                    "Could not isolate {prop} in this authored state. Edit its CSS instead."
                )));
            }
        } else if old_lens.get(id, state, &prop).is_none() && candidate.css == code.css {
            return Ok(());
        }
        *code = candidate;
        Ok(())
    }

    pub fn state_suppression_requires_code(
        html: &str, css: &str, id: Uuid, state: CascadeState, prop: &str,
    ) -> bool {
        let Some(interaction) = state.to_interaction() else { return false; };
        let doc = dom_query::Document::from(html);
        let target_selector = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
        let target_selection = doc.select(&target_selector);
        let Some(target) = target_selection.nodes().first() else { return false; };
        let shared = SharedPageCode::new(crate::PageCode { html: html.to_owned(), css: css.to_owned(), js: String::new() });
        let mut ancestors = std::collections::HashSet::new();
        let mut ancestor = target.parent();
        while let Some(node) = ancestor {
            ancestors.insert(node.id);
            ancestor = node.parent();
        }
        shared.combined_css_ast().rules.iter().any(|rule| {
            if !rule.has_responsive_condition() { return false; }
            rule.declarations.iter().any(|decl| {
                let variable = decl.property.starts_with("--");
                if !variable && !inline_shorthand_covers_property(&decl.property, prop) { return false; }
                rule.selectors.iter().any(|arm| {
                    if !arm.states.is_empty() && !arm.states.contains(&interaction) { return false; }
                    let selector = if arm.states.is_empty() { &arm.full_selector } else { &arm.base_selector };
                    let Some(selected) = doc.try_select(selector) else { return false; };
                    selected.nodes().iter().any(|node| {
                        node.id == target.id
                            || (ancestors.contains(&node.id) && (variable || prop == "color"))
                            || (node.parent().is_some_and(|parent| parent.id == target.id)
                                && crate::page_code::is_wrapped_control_html(html, id)
                                && (variable || prop == "opacity" || crate::page_code::is_wrapped_control_visual_property(prop)))
                    })
                })
            })
        })
    }

    pub fn remove_or_suppress_property_with_geometry(
        html: &str, css: &str, id: Uuid, viewport_width_px: f64, state: CascadeState,
        property: &str, neutral_value: &str, geometry: Option<&crate::BrowserLayerContainers>,
        reveal_owned: bool,
    ) -> CascadeWriteResult {
        let prop = if property.starts_with("--") {
            property.to_owned()
        } else {
            property.to_ascii_lowercase()
        };
        let after_delete = Self::remove_scoped_property(css, id, state, &prop);
        let reveal = reveal_owned && Self::scoped_state_properties(css, id, state).contains(&prop);
        if html.trim().is_empty() || reveal {
            return CascadeWriteResult {
                css: after_delete,
                selector: format!("{id}{}", state.state_suffix().unwrap_or_default()),
                applied_value: None,
                verified: true,
            };
        }
        let shared = SharedPageCode::new(crate::PageCode { html: html.to_owned(), css: after_delete.clone(), js: String::new() });
        let lens = CascadeLens::from_shared(&shared, viewport_width_px);
        let lens = if let Some(geometry) = geometry { lens.with_container_geometry(geometry) } else { lens };
        let neutral_value = if state != CascadeState::Default {
            lens.get(id, CascadeState::Default, &prop)
                .map(|d| d.resolved_value).unwrap_or_else(|| neutral_value.to_owned())
        } else { neutral_value.to_owned() };
        let underlying = lens.get(id, state, &prop);
        let is_clear = match underlying {
            None => true,
            Some(decl) => {
                css_values_equivalent(&prop, &decl.raw_value, &neutral_value)
                    || css_values_equivalent(&prop, &decl.resolved_value, &neutral_value)
                    || (neutral_value == "none"
                        && matches!(prop.as_str(), "border" | "border-top" | "border-right" | "border-bottom" | "border-left")
                        && border_has_no_width(&decl.resolved_value))
            }
        };
        if is_clear {
            return CascadeWriteResult {
                css: after_delete,
                selector: format!("{id}{}", state.state_suffix().unwrap_or_default()),
                applied_value: None,
                verified: true,
            };
        }
        if state == CascadeState::Default
            && !reveal_owned
            && !(crate::page_code::is_wrapped_control_html(html, id)
                && crate::page_code::is_wrapped_control_visual_property(&prop))
            && let Some((block, selector)) = crate::page_code::find_single_owner_class_block(
                html,
                &after_delete,
                id,
                Some(&prop),
            )
            && crate::page_code::block_has_declaration(&after_delete, &block, &prop)
        {
            let cand = crate::page_code::patch_block_declaration(
                &after_delete,
                &block,
                &prop,
                None,
                false,
            );
            let cand_shared = SharedPageCode::new(crate::PageCode {
                html: html.to_owned(),
                css: cand.clone(),
                js: String::new(),
            });
            let cand_lens = CascadeLens::from_shared(&cand_shared, viewport_width_px);
            let cand_lens = if let Some(geometry) = geometry {
                cand_lens.with_container_geometry(geometry)
            } else {
                cand_lens
            };
            let after_underlying = cand_lens.get(id, state, &prop);
            let now_clear = match after_underlying {
                None => true,
                Some(decl) => {
                    css_values_equivalent(&prop, &decl.raw_value, &neutral_value)
                        || css_values_equivalent(&prop, &decl.resolved_value, &neutral_value)
                        || (neutral_value == "none"
                            && matches!(
                                prop.as_str(),
                                "border"
                                    | "border-top"
                                    | "border-right"
                                    | "border-bottom"
                                    | "border-left"
                            )
                            && border_has_no_width(&decl.resolved_value))
                }
            };
            if now_clear {
                return CascadeWriteResult {
                    css: cand,
                    selector,
                    applied_value: None,
                    verified: true,
                };
            }
        }
        if Self::state_suppression_requires_code(html, &after_delete, id, state, &prop) {
            return CascadeWriteResult {
                css: css.to_owned(), selector: format!("{id}{}", state.state_suffix().unwrap_or_default()),
                applied_value: None, verified: false,
            };
        }
        let mut result = Self::write_scoped_property_with_geometry(
            html, &after_delete, id, viewport_width_px, state, &prop, &neutral_value, geometry,
        );
        if !result.verified { result.css = css.to_owned(); }
        result
    }

    pub fn apply_inspector_declarations(
        code: &mut crate::PageCode,
        id: Uuid,
        viewport_width_px: f64,
        changes: BTreeMap<String, Option<String>>,
    ) -> crate::Result<()> {
        Self::apply_inspector_declarations_with_geometry(code, id, viewport_width_px, changes, None)
    }

    pub fn apply_inspector_declarations_with_geometry(
        code: &mut crate::PageCode, id: Uuid, viewport_width_px: f64,
        changes: BTreeMap<String, Option<String>>,
        geometry: Option<&crate::BrowserLayerContainers>,
    ) -> crate::Result<()> {
        if crate::has_text_clip(code,id) {
            let mut next=code.clone();
            next.html=crate::document_mask::unclip_text_html(&next.html,id,false)?;
            Self::apply_inspector_declarations_with_geometry(&mut next,id,viewport_width_px,changes,geometry)?;
            next.html=crate::document_mask::unclip_text_html(&next.html,id,true)?;
            *code=next;
            return Ok(());
        }
        if changes.len() == 1
            && let Some(Some(bg_img)) = changes.get("background-image")
            && crate::document_fills::find_inline_stack_span(&code.css, id).is_some()
            && crate::document_fills::try_patch_inline_stack_background_image(
                code,
                None,
                id,
                viewport_width_px,
                bg_img,
                geometry,
            )?
        {
            return Ok(());
        }
        let mut changes = changes;
        crate::document_fills::merge_base_fill(code,id,viewport_width_px,&mut changes,geometry)?;
        let read = |html: &str, css: &str, prop: &str| {
            if let Some(geometry) = geometry {
                let shared = SharedPageCode::new(crate::PageCode { html:html.to_owned(), css:css.to_owned(), js:String::new() });
                CascadeLens::from_shared(&shared, viewport_width_px).with_container_geometry(geometry).get(id,CascadeState::Default,prop)
            } else { CascadeLens::new(html, css, viewport_width_px).get(id,CascadeState::Default,prop) }
        };
        if changes.is_empty() {
            return Ok(());
        }
        let wrapped = crate::page_code::is_wrapped_control_html(&code.html, id);
        let picture_wrapped = crate::page_code::is_picture_wrapper_html(&code.html, id);
        let mut wrapped_visual = BTreeMap::new();
        let mut picture_visual = BTreeMap::new();
        let mut next_css = code.css.clone();
        let has_explicit_bg_image = changes.keys().any(|k| {
            k.eq_ignore_ascii_case("background") || k.eq_ignore_ascii_case("background-image")
        });

        for (raw_prop, value) in changes {
            let prop = raw_prop.to_ascii_lowercase();
            if picture_wrapped && matches!(prop.as_str(), "object-fit" | "object-position" | "clip-path") {
                picture_visual.insert(prop, value);
                continue;
            }
            if wrapped && (crate::page_code::is_wrapped_control_visual_property(&prop) || prop == "opacity") {
                if wrapped_child_has_inline_important(&code.html, id, &prop) {
                    return Err(crate::Error(format!(
                        "Could not override {prop}: a stronger inline !important rule on the inner control wins."
                    )));
                }
                if crate::page_code::is_wrapped_control_visual_property(&prop) {
                    wrapped_visual.insert(prop, value);
                    continue;
                }
            }
            let neutral_reset = value.as_deref().and_then(|v| {
                let clean = strip_css_important(v).trim();
                let compact = clean.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                match prop.as_str() {
                    "min-width" | "min-height"
                        if compact == "0" || compact == "0px" || compact == "auto" =>
                    {
                        Some(clean.to_owned())
                    }
                    "max-width" | "max-height" | "filter" | "backdrop-filter"
                    | "-webkit-backdrop-filter" | "box-shadow"
                        if compact == "none" =>
                    {
                        Some("none".to_owned())
                    }
                    "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
                        if compact == "none"
                            || compact == "0 solid transparent"
                            || compact == "0px solid transparent" =>
                    {
                        Some("none".to_owned())
                    }
                    _ => None,
                }
            });
            match (value, neutral_reset) {
                (_, Some(neutral)) => {
                    let res = Self::remove_or_suppress_property_with_geometry(
                        &code.html,
                        &next_css,
                        id,
                        viewport_width_px,
                        CascadeState::Default,
                        &prop,
                        &neutral,
                        geometry, false,
                    );
                    if !res.verified {
                        return Err(crate::Error(format!(
                            "Could not override {prop}: a stronger rule wins."
                        )));
                    }
                    next_css = res.css;
                    if prop == "backdrop-filter" {
                        let wk = Self::remove_or_suppress_property_with_geometry(
                            &code.html,
                            &next_css,
                            id,
                            viewport_width_px,
                            CascadeState::Default,
                            "-webkit-backdrop-filter",
                            "none",
                            geometry, false,
                        );
                        if wk.verified {
                            next_css = wk.css;
                        }
                    }
                }
                (Some(val), None) => {
                    let had_gradient = prop == "background-color"
                        && !has_explicit_bg_image
                        && read(&code.html, &next_css, "background-image").is_some_and(|d| {
                            let v = d.resolved_value.trim();
                            !v.eq_ignore_ascii_case("none")
                                && !crate::elements::is_css_dot_pattern(v)
                                && crate::css_ast::split_top_level_commas(v).len() == 1
                                && crate::elements::CssGradient::parse(v).is_some()
                        });
                    let res = Self::write_scoped_property_with_geometry(
                        &code.html,
                        &next_css,
                        id,
                        viewport_width_px,
                        CascadeState::Default,
                        &prop,
                        &val,
                        geometry,
                    );
                    if !res.verified {
                        return Err(crate::Error(format!(
                            "Could not override {prop}: a stronger rule wins."
                        )));
                    }
                    next_css = res.css;
                    if had_gradient {
                        let clear_img = Self::write_scoped_property_with_geometry(
                            &code.html,
                            &next_css,
                            id,
                            viewport_width_px,
                            CascadeState::Default,
                            "background-image",
                            "none",
                            geometry,
                        );
                        if clear_img.verified {
                            next_css = clear_img.css;
                        }
                    }
                }
                (None, None) => {
                    if let Some(neutral) = css_initial_neutral_value(&prop) {
                        let res = Self::remove_or_suppress_property_with_geometry(
                            &code.html,
                            &next_css,
                            id,
                            viewport_width_px,
                            CascadeState::Default,
                            &prop,
                            neutral,
                            geometry, false,
                        );
                        if !res.verified {
                            return Err(crate::Error(format!(
                                "Could not clear {prop}: a stronger rule wins."
                            )));
                        }
                        next_css = res.css;
                        if prop == "backdrop-filter" {
                            let wk = Self::remove_or_suppress_property_with_geometry(
                                &code.html,
                                &next_css,
                                id,
                                viewport_width_px,
                                CascadeState::Default,
                                "-webkit-backdrop-filter",
                                "none",
                                geometry, false,
                            );
                            if wk.verified {
                                next_css = wk.css;
                            }
                        }
                    } else {
                        next_css = Self::remove_scoped_property(
                            &next_css,
                            id,
                            CascadeState::Default,
                            &prop,
                        );
                    }
                }
            }
        }
        let mut work = code.clone();
        work.css = next_css;
        if !wrapped_visual.is_empty() {
            let prefix = managed_selector_prefix(&work.html, id);
            let wrapped_hi_selector = format!(
                "{prefix}{id}{}{HIGH_SPECIFICITY_SELECTOR_SUFFIX}",
                crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX
            );
            for (prop, value) in wrapped_visual {
                let neutral_reset = value.as_deref().and_then(|v| {
                    let clean = strip_css_important(v).trim();
                    let compact = clean
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_ascii_lowercase();
                    match prop.as_str() {
                        "filter" | "backdrop-filter" | "-webkit-backdrop-filter" | "box-shadow"
                            if compact == "none" =>
                        {
                            Some("none".to_owned())
                        }
                        "border" | "border-top" | "border-right" | "border-bottom" | "border-left"
                            if compact == "none"
                                || compact == "0 solid transparent"
                                || compact == "0px solid transparent" =>
                        {
                            Some("none".to_owned())
                        }
                        _ => None,
                    }
                });
                let desired = match (&value, &neutral_reset) {
                    (None, _) | (_, Some(_)) => {
                        work.css = Self::remove_scoped_property(
                            &work.css,
                            id,
                            CascadeState::Default,
                            &prop,
                        );
                        let neutral = neutral_reset
                            .as_deref()
                            .or_else(|| css_initial_neutral_value(&prop));
                        let Some(neutral) = neutral else {
                            continue;
                        };
                        let underlying = read(&work.html, &work.css, &prop);
                        let is_clear = match underlying {
                            None => true,
                            Some(decl) => {
                                css_values_equivalent(&prop, &decl.raw_value, neutral)
                                    || css_values_equivalent(&prop, &decl.resolved_value, neutral)
                            }
                        };
                        if is_clear {
                            continue;
                        }
                        neutral.to_owned()
                    }
                    (Some(val), None) => strip_css_important(val).trim().to_owned(),
                };
                if crate::css_ast::has_state_dependent_property_for_element(
                    &work.html,
                    &work.css,
                    id,
                    &prop,
                    viewport_width_px,
                ) {
                    let res = Self::write_scoped_property_with_geometry(&work.html,&work.css,id,viewport_width_px,CascadeState::Default,&prop,&desired,geometry);
                    if !res.verified {
                        return Err(crate::Error(format!("Could not edit {prop} without changing an authored interaction. Edit its CSS directly.")));
                    }
                    work.css=res.css;
                    continue;
                }
                let mut clear_patch = BTreeMap::new();
                clear_patch.insert(prop.clone(), None);
                work.css = patch_managed_css(&work.css, &wrapped_hi_selector, None, &clear_patch);

                let mut single = BTreeMap::new();
                single.insert(prop.clone(), Some(desired.clone()));
                let mut candidate = work.clone();
                crate::page_code::patch_inspector_code(&mut candidate, id, single);
                let matches_wrapped = |css_str: &str| {
                    work.html.trim().is_empty()
                        || read(&work.html, css_str, &prop)
                            .is_some_and(|decl| {
                                css_values_equivalent(&prop, &decl.raw_value, &desired)
                                    || css_values_equivalent(&prop, &decl.resolved_value, &desired)
                            })
                };
                if matches_wrapped(&candidate.css) {
                    work = candidate;
                    continue;
                }
                remove_inspector_css_property(&mut work.css, id, &prop);
                let mut hi_patch = BTreeMap::new();
                hi_patch.insert(prop.clone(), Some(format!("{desired}!important")));
                let hi_css = patch_managed_css(&work.css, &wrapped_hi_selector, None, &hi_patch);
                if matches_wrapped(&hi_css) {
                    work.css = hi_css;
                    continue;
                }
                return Err(crate::Error(format!(
                    "Could not override {prop}: a stronger rule on the inner control wins."
                )));
            }
        }
        if !picture_visual.is_empty() {
            let prefix = managed_selector_prefix(&work.html, id);
            let pic_sel = format!("{prefix}{id} > img");
            let pic_hi = format!("{prefix}{id} > img{HIGH_SPECIFICITY_SELECTOR_SUFFIX}");
            for (prop, value) in picture_visual {
                work.css = Self::remove_scoped_property(&work.css, id, CascadeState::Default, &prop);
                let desired = match value {
                    None => {
                        let mut rm = BTreeMap::new();
                        rm.insert(prop.clone(), None);
                        work.css = patch_managed_css(&work.css, &pic_sel, None, &rm);
                        work.css = patch_managed_css(&work.css, &pic_hi, None, &rm);
                        let Some(neutral) = css_initial_neutral_value(&prop) else {
                            continue;
                        };
                        let underlying = read(&work.html, &work.css, &prop);
                        let is_clear = match underlying {
                            None => true,
                            Some(decl) => {
                                css_values_equivalent(&prop, &decl.raw_value, neutral)
                                    || css_values_equivalent(&prop, &decl.resolved_value, neutral)
                            }
                        };
                        if is_clear {
                            continue;
                        }
                        neutral.to_owned()
                    }
                    Some(val) => strip_css_important(&val).trim().to_owned(),
                };
                let mut plain = BTreeMap::new();
                plain.insert(prop.clone(), Some(desired.clone()));
                let cand = patch_managed_css(&work.css, &pic_sel, None, &plain);
                let matches_pic = |css_str: &str| {
                    read(&work.html, css_str, &prop).is_some_and(|decl| {
                        css_values_equivalent(&prop, &decl.raw_value, &desired)
                            || css_values_equivalent(&prop, &decl.resolved_value, &desired)
                    })
                };
                if matches_pic(&cand) {
                    work.css = cand;
                    continue;
                }
                let mut imp = BTreeMap::new();
                imp.insert(prop.clone(), Some(format!("{desired}!important")));
                let hi_css = patch_managed_css(&work.css, &pic_hi, None, &imp);
                if matches_pic(&hi_css) {
                    work.css = hi_css;
                    continue;
                }
                return Err(crate::Error(format!(
                    "Could not override {prop}: a stronger rule on the inner image wins."
                )));
            }
        }
        *code = work;
        Ok(())
    }
}

pub(crate) fn css_initial_neutral_value(property: &str) -> Option<&'static str> {
    match property {
        "background-color" | "border-color" => Some("transparent"),
        "background"
        | "background-image"
        | "box-shadow"
        | "filter"
        | "backdrop-filter"
        | "-webkit-backdrop-filter"
        | "max-width"
        | "max-height"
        | "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-style"
        | "outline"
        | "text-decoration"
        | "text-transform"
        | "text-shadow"
        | "list-style"
        | "list-style-type"
        | "clip-path"
        | "mask"
        | "mask-image"
        | "-webkit-mask-image"
        | "transform"
        | "rotate"
        | "scale"
        | "translate"
        | "transition"
        | "animation" => Some("none"),
        "list-style-position" => Some("outside"),
        "position" => Some("static"),
        "top"
        | "right"
        | "bottom"
        | "left"
        | "inset"
        | "z-index"
        | "aspect-ratio"
        | "background-size"
        | "isolation"
        | "cursor"
        | "pointer-events" => Some("auto"),
        "min-width"
        | "min-height"
        | "border-radius"
        | "border-width"
        | "padding"
        | "padding-top"
        | "padding-right"
        | "padding-bottom"
        | "padding-left"
        | "margin"
        | "margin-top"
        | "margin-right"
        | "margin-bottom"
        | "margin-left"
        | "gap"
        | "row-gap"
        | "column-gap" => Some("0px"),
        "opacity" => Some("1"),
        "mix-blend-mode"
        | "background-blend-mode"
        | "font-style"
        | "letter-spacing"
        | "line-height"
        | "white-space"
        | "word-spacing"
        | "align-items"
        | "justify-content" => Some("normal"),
        "font-weight" => Some("400"),
        "text-align" => Some("start"),
        "overflow" | "overflow-x" | "overflow-y" => Some("visible"),
        "background-position" => Some("0% 0%"),
        "background-repeat" => Some("repeat"),
        "background-clip" => Some("border-box"),
        "background-origin" => Some("padding-box"),
        "transform-origin" | "object-position" => Some("50% 50%"),
        "object-fit" => Some("fill"),
        "order" => Some("0"),
        "flex-wrap" => Some("nowrap"),
        _ => None,
    }
}

pub struct StyleBinding<'p, T> {
    pub css_property: &'p str,
    pub state: CascadeState,
    read_fn: fn(&CascadeDeclaration) -> Option<T>,
    write_fn: fn(&T) -> String,
}

impl<'p, T> StyleBinding<'p, T> {
    pub const fn new(
        css_property: &'p str,
        state: CascadeState,
        read_fn: fn(&CascadeDeclaration) -> Option<T>,
        write_fn: fn(&T) -> String,
    ) -> Self {
        Self {
            css_property,
            state,
            read_fn,
            write_fn,
        }
    }

    pub fn read(&self, lens: &CascadeLens<'_>, id: Uuid) -> Option<T> {
        let decl = lens.get(id, self.state, self.css_property)?;
        (self.read_fn)(&decl)
    }

    pub fn write(
        &self,
        html: &str,
        css: &str,
        id: Uuid,
        viewport_width_px: f64,
        value: &T,
    ) -> CascadeWriteResult {
        self.write_with_geometry(html, css, id, viewport_width_px, value, None)
    }

    pub fn write_with_geometry(
        &self, html: &str, css: &str, id: Uuid, viewport_width_px: f64,
        value: &T, geometry: Option<&crate::BrowserLayerContainers>,
    ) -> CascadeWriteResult {
        let raw = (self.write_fn)(value);
        CascadeWriter::write_scoped_property_with_geometry(
            html, css, id, viewport_width_px, self.state, self.css_property, &raw, geometry,
        )
    }
}

impl<'p> StyleBinding<'p, String> {
    pub const fn raw(property: &'p str, state: CascadeState) -> Self {
        Self::new(
            property, state,
            |decl| Some(decl.var_token().unwrap_or(&decl.resolved_value).to_owned()),
            |value| value.clone(),
        )
    }

    pub const fn resolved(property: &'p str, state: CascadeState) -> Self {
        Self::new(property, state, |decl| Some(decl.resolved_value.clone()), |value| value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_track_gap_and_line_shorthands_follow_cascade_and_isolate_writes() {
        let grid = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let card = Uuid::new_v4();
        let html = format!(r#"<main><div class="grid" data-d="{grid}"><div class="card" data-d="{card}"></div></div><div class="grid" data-d="{sibling}"></div></main>"#);
        let css = ":root{--gaps:12px 24px}.grid{display:grid;grid-template:120px auto / repeat(3,minmax(0,1fr));gap:var(--gaps);row-gap:18px}.grid.grid{gap:var(--gaps)!important}.card{grid-column:2 / span 2}";
        let lens = CascadeLens::new(&html,css,1440.);
        assert_eq!(lens.get(grid,CascadeState::Default,"row-gap").unwrap().resolved_value,"12px");
        assert_eq!(lens.get(grid,CascadeState::Default,"column-gap").unwrap().resolved_value,"24px");
        assert!(lens.get(grid,CascadeState::Default,"grid-template-columns").unwrap().raw_value.contains("repeat("));
        assert_eq!(lens.get(card,CascadeState::Default,"grid-column-start").unwrap().resolved_value,"2");
        assert_eq!(lens.get(card,CascadeState::Default,"grid-column-end").unwrap().resolved_value,"span 2");
        let write = CascadeWriter::write_scoped_property(&html, css, grid, 1440., CascadeState::Default, "row-gap", "31px");
        assert!(write.verified);
        let lens = CascadeLens::new(&html,&write.css,1440.);
        assert_eq!(lens.get(grid,CascadeState::Default,"row-gap").unwrap().resolved_value,"31px");
        assert_eq!(lens.get(grid,CascadeState::Default,"column-gap").unwrap().resolved_value,"24px");
        assert_eq!(lens.get(sibling,CascadeState::Default,"row-gap").unwrap().resolved_value,"12px");
    }

    #[test]
    fn cascade_lens_preserves_var_token_and_resolves_value() {
        let cta_a = Uuid::new_v4();
        let html = format!(r#"<button class="cta-btn" data-d="{cta_a}">Buy</button>"#);
        let css = r#"
            :root { --brand: #1166ff; }
            .cta-btn { background-color: var(--brand); color: #ffffff; }
        "#;
        let lens = CascadeLens::new(&html, css, 1440.0);
        let bg = lens
            .get(cta_a, CascadeState::Default, "background-color")
            .expect("background-color declaration");
        assert_eq!(bg.raw_value, "var(--brand)");
        assert_eq!(bg.resolved_value, "#1166ff");
        assert_eq!(bg.var_token(), Some("var(--brand)"));
        assert!(matches!(bg.origin, RuleOrigin::AuthorRule { .. }));
    }

    #[test]
    fn css_var_functions_are_case_insensitive_but_property_names_are_not() {
        let id = Uuid::new_v4();
        let html = format!(r#"<div data-d="{id}" class="probe"></div>"#);
        let css = ":root{--token-radius:40%;--TOKEN-radius:30%;--gap:12px;--shadow:0 0 0 8px green}.probe{border-radius:VAR(--token-radius);padding:Var(--gap);box-shadow:vAr(--shadow);opacity:var(--missing,.8);color:VAR(--missing,blue);}";
        let lens = CascadeLens::new(&html, css, 1440.);
        let read = |p| StyleBinding::resolved(p,CascadeState::Default).read(&lens,id).unwrap();
        assert_eq!(read("border-radius"), "40%");
        assert_eq!(read("border-top-right-radius"), "40%");
        assert_eq!(read("padding"), "12px");
        assert_eq!(read("box-shadow"), "0 0 0 8px green");
        assert_eq!(read("opacity").parse::<f64>().unwrap(), 0.8);
        assert_eq!(read("color"), "blue");
        assert_eq!(StyleBinding::raw("border-radius",CascadeState::Default).read(&lens,id).as_deref(),Some("VAR(--token-radius)"));
        let other = css.replace("VAR(--token-radius)", "VAR(--TOKEN-radius)");
        assert_eq!(StyleBinding::resolved("border-radius",CascadeState::Default)
            .read(&CascadeLens::new(&html,&other,1440.),id).as_deref(),Some("30%"));
        assert_eq!(resolve_css_vars(r#""VAR(--gap)" /* var(--gap) */ other-var(--gap)"#,&BTreeMap::from([("--gap".into(),"12px".into())])),
            r#""VAR(--gap)" /* var(--gap) */ other-var(--gap)"#);
    }

    #[test]
    fn functional_document_root_inherits_materialized_project_tokens() {
        let a = Uuid::new_v4(); let b = Uuid::new_v4();
        let html = format!(r#"<!doctype html><html><body><div class="probe scoped" data-d="{a}"></div><div class="probe" data-d="{b}"></div></body></html>"#);
        let css = ":where(:root){--token-small:20%;--token-gap:12px}:root{--token-gap:16px}.scoped{--token-small:10%}.probe{border-radius:var(--token-small);padding:var(--token-gap)}:is(:root) .probe{opacity:.8}:not(:root).probe{outline:2px solid red}";
        let source=SharedPageCode::new(crate::PageCode{html,css:css.into(),js:String::new()});
        let lens=CascadeLens::from_shared(&source,1440.);
        let read=|id,p|StyleBinding::resolved(p,CascadeState::Default).read(&lens,id).unwrap();
        assert_eq!(read(a,"border-radius"),"10%");
        assert_eq!(read(b,"border-radius"),"20%");
        assert_eq!(read(a,"padding"),"16px");
        assert_eq!(read(b,"padding"),"16px");
        assert_eq!(read(a,"opacity").parse::<f64>().unwrap(),0.8);
        assert_eq!(read(b,"outline"),"2px solid red");
    }

    #[test]
    fn cascade_writer_isolates_sibling_class_across_viewports_and_important_rules() {
        let cta_1 = Uuid::new_v4();
        let cta_2 = Uuid::new_v4();
        let html = format!(
            r#"<header><button class="cta-btn" data-d="{cta_1}">One</button><button class="cta-btn" data-d="{cta_2}">Two</button></header>"#
        );
        let css = r#"
            @layer base, components;
            @layer base {
                header > .cta-btn { background-color: #112233 !important; opacity: 1; }
            }
            @layer components {
                .cta-btn { color: #eeeeee; }
            }
            @media (max-width: 600px) {
                header > .cta-btn { opacity: 0.9; }
            }
            .cta-btn:hover { transform: scale(1.02); }
        "#;
        let res = CascadeWriter::write_scoped_property(
            &html,
            css,
            cta_1,
            1440.0,
            CascadeState::Default,
            "background-color",
            "#ff0055",
        );
        assert!(res.verified, "scoped override must win cascade on CTA 1");
        assert!(res.css.contains(".cta-btn { color: #eeeeee; }"));
        assert!(res.css.contains("header > .cta-btn { background-color: #112233 !important;"));

        for width in [1440.0, 390.0] {
            let lens = CascadeLens::new(&html, &res.css, width);
            assert_eq!(
                lens.get(cta_1, CascadeState::Default, "background-color")
                    .map(|d| d.resolved_value),
                Some("#ff0055".into())
            );
            assert_eq!(
                lens.get(cta_2, CascadeState::Default, "background-color")
                    .map(|d| d.resolved_value),
                Some("#112233".into())
            );
        }

        let hover_res = CascadeWriter::write_scoped_property(
            &html,
            &res.css,
            cta_1,
            1440.0,
            CascadeState::Hover,
            "transform",
            "scale(1.1)",
        );
        assert!(hover_res.verified);
        let lens = CascadeLens::new(&html, &hover_res.css, 1440.0);
        assert_eq!(
            lens.get(cta_1, CascadeState::Hover, "transform")
                .map(|d| d.raw_value),
            Some("scale(1.1)".into())
        );
        assert_eq!(
            lens.get(cta_2, CascadeState::Hover, "transform")
                .map(|d| d.raw_value),
            Some("scale(1.02)".into())
        );

        let reverted = CascadeWriter::remove_scoped_property(
            &res.css,
            cta_1,
            CascadeState::Default,
            "background-color",
        );
        assert_eq!(
            CascadeLens::new(&html, &reverted, 1440.0)
                .get(cta_1, CascadeState::Default, "background-color")
                .map(|d| d.resolved_value),
            Some("#112233".into())
        );
    }

    #[test]
    fn cascade_lens_reads_nth_child_after_script_and_style_binding_round_trips() {
        let btn = Uuid::new_v4();
        let html = format!(
            r#"<div><script>const x = 1;</script><button class="coupon" data-d="{btn}">Use</button></div>"#
        );
        let css = r#"
            button.coupon:nth-child(2) { text-decoration: none; opacity: 0.85; }
            button.coupon:nth-child(2):hover { text-decoration: underline; opacity: 1; }
        "#;
        let opacity_binding = StyleBinding::new(
            "opacity",
            CascadeState::Default,
            |d| d.resolved_value.parse::<f64>().ok(),
            |v| format!("{v}"),
        );
        let lens = CascadeLens::new(&html, css, 1440.0);
        assert_eq!(opacity_binding.read(&lens, btn), Some(0.85));
        assert_eq!(
            lens.get(btn, CascadeState::Hover, "text-decoration")
                .map(|d| d.raw_value),
            Some("underline".into())
        );
        let written = opacity_binding.write(&html, css, btn, 1440.0, &0.5);
        assert!(written.verified);
        let after = CascadeLens::new(&html, &written.css, 1440.0);
        assert_eq!(opacity_binding.read(&after, btn), Some(0.5));
        assert_eq!(after.get(btn, CascadeState::Hover, "opacity").map(|d|d.resolved_value), Some("1".into()));
        assert_eq!(
            after
                .get(btn, CascadeState::Hover, "text-decoration")
                .map(|d| d.raw_value),
            Some("underline".into())
        );
    }

    #[test]
    fn cascade_lens_and_writer_handle_codex_edge_cases() {
        let id = Uuid::new_v4();
        let html = format!(r#"<main><button id="logo" class="cta" data-d="{id}" style="opacity: 1 !important">Go</button></main>"#);
        let css = r#"
            :root { --hover: #0000ff; }
            .cta:hover { color: var(--hover); opacity: 0.4; }
            .cta { opacity: 0.9 !important; }
        "#;
        let lens = CascadeLens::new(&html, css, 1440.0);
        let hover_color = lens.get(id, CascadeState::Hover, "color").expect("hover color");
        assert_eq!(hover_color.raw_value, "var(--hover)");
        assert_eq!(hover_color.resolved_value, "#0000ff");
        let base_op = lens.get(id, CascadeState::Default, "opacity").expect("base opacity");
        assert_eq!(base_op.origin, RuleOrigin::InlineStyle { important: true });
        assert_eq!(lens.get(id, CascadeState::Hover, "opacity"), None);

        let hover_css = r#"
            .cta:hover { color: #ff0000 !important; }
        "#;
        let hover_res = CascadeWriter::write_scoped_property(
            &html,
            hover_css,
            id,
            1440.0,
            CascadeState::Hover,
            "color",
            "#00ff00",
        );
        assert!(
            !hover_res.css.contains(&format!(r#"[data-d="{id}:not(#_)"#)),
            "high-specificity suffix must stay outside [data-d=\"...\"], got:\n{}",
            hover_res.css
        );
        assert!(hover_res.verified, "hover override must verify: {}", hover_res.css);

        let layer_html = format!(r#"<main><div id="logo" data-d="{id}"></div></main>"#);
        let layer_css = r#"@layer components { main > #logo { opacity: 1 !important; } }"#;
        let layer_res = CascadeWriter::write_scoped_property(
            &layer_html,
            layer_css,
            id,
            1440.0,
            CascadeState::Default,
            "opacity",
            "0.25",
        );
        assert!(layer_res.verified, "layered !important override must verify: {}", layer_res.css);
        assert_eq!(
            CascadeLens::new(&layer_html, &layer_res.css, 1440.0)
                .get(id, CascadeState::Default, "opacity")
                .map(|d| d.resolved_value),
            Some("0.25".into())
        );
    }

    #[test]
    fn cascade_lens_resolves_state_vars_shorthands_and_numeric_equivalence() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let html = format!(
            r#"<div><button class="cta" data-d="{id}">A</button><button class="cta" data-d="{sibling}">B</button></div>"#
        );
        let css = r#"
            :root { --brand: red; }
            .cta { background: red; color: var(--brand); }
            .cta:hover { --brand: blue; color: var(--brand); text-decoration: underline; }
            .cta:focus { --ring: #00ff00; outline-color: var(--ring); }
        "#;
        let lens = CascadeLens::new(&html, css, 1440.0);
        let hover_color = lens.get(id, CascadeState::Hover, "color").expect("hover color");
        assert_eq!(hover_color.raw_value, "var(--brand)");
        assert_eq!(hover_color.resolved_value, "blue");

        let focus_outline = lens
            .get(id, CascadeState::Focus, "outline-color")
            .expect("focus outline-color");
        assert_eq!(focus_outline.raw_value, "var(--ring)");
        assert_eq!(focus_outline.resolved_value, "#00ff00");

        let bg = lens
            .get(id, CascadeState::Default, "background-color")
            .expect("background-color from background shorthand");
        assert_eq!(bg.resolved_value, "red");
        let td = lens
            .get(id, CascadeState::Hover, "text-decoration-line")
            .expect("text-decoration-line from hover text-decoration");
        assert_eq!(td.resolved_value, "underline");

        let op = CascadeWriter::write_scoped_property(
            &html,
            css,
            id,
            1440.0,
            CascadeState::Default,
            "opacity",
            ".25",
        );
        assert!(op.verified, ".25 must verify as semantically equivalent to 0.25");

        let inline_html = format!(r#"<div data-d="{id}" style="opacity: 1 !important"></div>"#);
        let blocked = CascadeWriter::write_scoped_property(
            &inline_html,
            css,
            id,
            1440.0,
            CascadeState::Default,
            "opacity",
            "0.25",
        );
        assert!(!blocked.verified, "inline !important must refuse override");
        assert_eq!(blocked.css, css, "refused write must leave CSS unchanged");

        let added = CascadeWriter::write_scoped_property(
            &html,
            css,
            id,
            1440.0,
            CascadeState::Default,
            "max-width",
            "380px",
        );
        assert!(added.verified);
        let removed = CascadeWriter::remove_or_suppress_property(
            &html,
            &added.css,
            id,
            1440.0,
            CascadeState::Default,
            "max-width",
            "none",
        );
        assert!(removed.verified);
        assert!(
            !removed.css.contains("max-width"),
            "removing newly added max-width must delete it cleanly, got:\n{}",
            removed.css
        );
    }

    #[test]
    fn removing_native_stroke_reveals_the_zero_width_border() {
        let id = Uuid::new_v4();
        let html = format!(r#"<div data-d="{id}" class="native"></div>"#);
        let css = ".native { border: 0 solid transparent; }";
        let applied = CascadeWriter::write_scoped_property(
            &html, css, id, 1440.0, CascadeState::Default, "border", "1px solid #111",
        );
        assert!(applied.verified);
        let removed = CascadeWriter::remove_or_suppress_property(
            &html, &applied.css, id, 1440.0, CascadeState::Default, "border", "none",
        );
        assert!(removed.verified);
        assert_eq!(removed.css.trim(), css);
    }

    #[test]
    fn measured_container_width_overrides_static_estimates_without_losing_state_sources() {
        let id = Uuid::new_v4();
        let code = SharedPageCode::new(crate::PageCode {
            html: format!(r#"<main><section><p data-d="{id}">Text</p></section></main>"#),
            css: r#"main { display: grid; grid-template-columns: 550px 300px; }
                     section { container: card / inline-size; }
                     @container card (min-width: 500px) { p { opacity: .6; } p:hover { opacity: .4; } }"#.into(),
            js: String::new(),
        });
        let geometry = crate::BrowserLayerContainers {
            outer: vec![crate::BrowserContainer { names: vec!["card".into()], width: 550.0 }],
            child: None,
        };
        let lens = CascadeLens::from_shared(&code, 1440.0).with_container_geometry(&geometry);
        assert_eq!(lens.get(id, CascadeState::Default, "opacity").unwrap().raw_value, "0.6");
        assert_eq!(lens.get(id, CascadeState::Hover, "opacity").unwrap().raw_value, "0.4");
        let binding = StyleBinding::raw("opacity", CascadeState::Hover);
        assert_eq!(binding.read(&lens, id).as_deref(), Some("0.4"));
        let result = binding.write_with_geometry(
            &code.html, &code.css, id, 1440., &"0.25".into(), Some(&geometry),
        );
        assert!(result.verified);
        let updated = SharedPageCode::new(crate::PageCode {
            html:code.html.to_string(), css:result.css, js:String::new(),
        });
        assert_eq!(binding.read(&CascadeLens::from_shared(&updated,1440.).with_container_geometry(&geometry),id).as_deref(),Some("0.25"));
        let narrow = crate::BrowserLayerContainers {
            outer: vec![crate::BrowserContainer { names: vec!["card".into()], width: 300.0 }],
            child: None,
        };
        assert!(CascadeLens::from_shared(&code, 1440.0).with_container_geometry(&narrow)
            .get(id, CascadeState::Default, "opacity").is_none());
    }

    #[test]
    fn resolved_corner_radius_binding_retains_units_axes_and_other_corners() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let html = format!(r#"<section><div class="probe" data-d="{id}"></div><div class="probe" data-d="{sibling}"></div></section>"#);
        let css = ":root{--r:10% 20% 30% 40% / 5% 6% 7% 8%}.probe{border-radius:var(--r)!important}";
        let targets = ["border-top-left-radius","border-top-right-radius","border-bottom-right-radius","border-bottom-left-radius"];
        let lens = CascadeLens::new(&html,css,1440.);
        let values = targets.map(|p| StyleBinding::resolved(p,CascadeState::Default).read(&lens,id).unwrap());
        assert_eq!(values, ["10% 5%","20% 6%","30% 7%","40% 8%"]);
        let binding=StyleBinding::resolved(targets[1],CascadeState::Default);
        let changed=binding.write(&html,css,id,1440.,&"12% 6%".into());
        assert!(changed.verified);
        let after=CascadeLens::new(&html,&changed.css,1440.);
        assert_eq!(targets.map(|p| StyleBinding::resolved(p,CascadeState::Default).read(&after,id).unwrap()),
            ["10% 5%","12% 6%","30% 7%","40% 8%"]);
        assert_eq!(targets.map(|p| StyleBinding::resolved(p,CascadeState::Default).read(&after,sibling).unwrap()),values);
        assert!(changed.css.contains(css), "Authored token and shared selector stay intact");
    }

    #[test]
    fn measured_conditional_state_writes_win_without_touching_rest_or_siblings() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let html = format!(r#"<main><section><p data-d="{id}"></p><p data-d="{sibling}"></p></section></main>"#);
        let css = "main { display:flex; width:900px; } section { flex:0 0 600px; container-type:inline-size; }
                   p { opacity:1; } @container (min-width:500px) {
                       p { opacity:.6!important; } p:hover { opacity:.3!important; }
                       p:focus { background:#ff0000!important; }
                   }";
        let wide = crate::BrowserLayerContainers {
            outer: vec![crate::BrowserContainer { names: vec![], width: 600.0 }], child: None,
        };
        let narrow = crate::BrowserLayerContainers {
            outer: vec![crate::BrowserContainer { names: vec![], width: 300.0 }], child: None,
        };
        let read = |candidate: &str, geometry: &crate::BrowserLayerContainers, target, state, prop: &str| {
            let code = SharedPageCode::new(crate::PageCode { html: html.clone(), css: candidate.into(), js: String::new() });
            CascadeLens::from_shared(&code, 1440.0).with_container_geometry(geometry)
                .get(target, state, prop).map(|decl| decl.raw_value)
        };
        let write = |candidate: &str, geometry, state, prop: &str, value: &str| {
            CascadeWriter::write_scoped_property_with_geometry(
                &html, candidate, id, 1440.0, state, prop, value, Some(geometry),
            )
        };
        let hover = CascadeState::Hover;
        let added = write(css, &wide, hover, "opacity", "0.2");
        assert!(added.verified && added.css.contains("0.2!important"));
        assert_eq!(read(&added.css, &wide, id, hover, "opacity").as_deref(), Some("0.2"));
        assert_eq!(read(&added.css, &wide, sibling, hover, "opacity").as_deref(), Some("0.3"));
        assert_eq!(read(&added.css, &wide, id, CascadeState::Default, "opacity").as_deref(), Some("0.6"));
        let edited = write(&added.css, &narrow, hover, "opacity", "0.4");
        assert!(edited.verified);
        assert_eq!(read(&edited.css, &wide, id, hover, "opacity").as_deref(), Some("0.4"));
        assert!(!edited.css.contains("0.2!important"));
        assert!(CascadeWriter::scoped_state_properties(&edited.css, id, hover).contains("opacity"));
        let individual = CascadeWriter::remove_or_suppress_property_with_geometry(
            &html, &edited.css, id, 1440.0, hover, "opacity", "1", Some(&wide), true,
        );
        assert!(individual.verified);
        assert_eq!(read(&individual.css, &wide, id, hover, "opacity").as_deref(), Some("0.3"));
        assert_eq!(read(&individual.css, &narrow, id, hover, "opacity"), None);
        let whole = CascadeWriter::remove_or_suppress_property_with_geometry(
            &html, &edited.css, id, 1440.0, hover, "opacity", "1", Some(&wide), true,
        );
        assert!(whole.verified);
        assert_eq!(read(&whole.css, &wide, id, hover, "opacity").as_deref(), Some("0.3"));
        assert_eq!(read(&whole.css, &narrow, id, hover, "opacity"), None);
        assert!(!whole.css.contains("0.4!important"));
        let refused_remove = CascadeWriter::remove_or_suppress_property_with_geometry(
            &html, &whole.css, id, 1440.0, hover, "opacity", "1", Some(&wide), true,
        );
        assert!(!refused_remove.verified && refused_remove.css == whole.css);
        let ordinary = "p {opacity:.6;} p:hover {opacity:.3!important;} @container(min-width:500px){aside:hover {opacity:.4!important;}}";
        let with_transition = format!("{ordinary}\n[data-d=\"{id}\"] {{ transition: color .4s ease; }}");
        let suppressed = CascadeWriter::remove_or_suppress_property_with_geometry(
            &html, &with_transition, id, 1440.0, hover, "opacity", "1", Some(&wide), true,
        );
        assert!(suppressed.verified);
        assert_eq!(read(&suppressed.css, &wide, id, hover, "opacity").as_deref(), Some("0.6"));
        assert_eq!(read(&suppressed.css, &wide, sibling, hover, "opacity").as_deref(), Some("0.3"));
        assert!(suppressed.css.contains("transition: color .4s ease"));
        let style = crate::element_edit::empty_element(crate::ElementKind::Box, crate::Rect { x:0., y:0., width:10., height:10. }).style;
        let code = SharedPageCode::new(crate::PageCode { html:html.clone(), css:suppressed.css.clone(), js:String::new() });
        assert!(!CascadeLens::from_shared(&code, 1440.0).with_container_geometry(&wide)
            .state_effect_declarations(id, hover, &style).contains_key("opacity"));
        let explicit = write("p {opacity:1;}", &wide, hover, "opacity", "1");
        assert!(explicit.verified);
        let code = SharedPageCode::new(crate::PageCode { html:html.clone(), css:explicit.css.clone(), js:String::new() });
        assert!(CascadeLens::from_shared(&code, 1440.0).with_container_geometry(&wide)
            .state_effect_declarations(id, hover, &style).contains_key("opacity"));
        let focus = write(&edited.css, &wide, CascadeState::Focus, "background-color", "#0000ff");
        assert!(focus.verified);
        assert_eq!(read(&focus.css, &wide, id, hover, "opacity").as_deref(), Some("0.4"));
        let refused_html = html.replace(&format!(r#"data-d="{id}""#), &format!(r#"data-d="{id}" style="opacity:1!important""#));
        let refused = CascadeWriter::write_scoped_property_with_geometry(
            &refused_html, css, id, 1440.0, hover, "opacity", "0.2", Some(&wide),
        );
        assert!(!refused.verified && refused.css == css);
    }

    #[test]
    fn wrapped_state_preview_targets_actual_winning_subject_and_state_edit() {
        let id=Uuid::new_v4();let sibling=Uuid::new_v4();
        let html=format!(r#"<div data-d="{id}" class="cta"><button>A</button></div><div data-d="{sibling}" class="cta"><button>B</button></div>"#);
        let mut code=crate::PageCode{html,css:"@layer ui{.cta{opacity:1!important}.cta:hover{opacity:.7!important}.cta>button{background:red!important}.cta>button:hover{background:blue!important;transform:scale(1.1)!important}}".into(),js:String::new()};
        let state=CascadeState::Hover;
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        let (outer,inner)=lens.state_preview_declarations(id,state);
        assert_eq!(outer.get("opacity").map(String::as_str),Some("0.7"));
        assert!(!outer.contains_key("background")&&!outer.contains_key("transform"));
        assert_eq!(inner.get("transform").map(String::as_str),Some("scale(1.1)"));
        assert!(inner.contains_key("background"));
        let change=CascadeWriter::write_scoped_property(&code.html,&code.css,id,1440.,state,"transform","scale(1.2)");
        assert!(change.verified);
        assert!(change.selector.contains(crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX));
        code.css=change.css;
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.state_preview_declarations(id,state).1.get("transform").map(String::as_str),Some("scale(1.2)"));
        assert_eq!(lens.state_preview_declarations(sibling,state).1.get("transform").map(String::as_str),Some("scale(1.1)"));
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,state,"transform",None).unwrap();
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,state,"transform",None).unwrap();
        assert!(!CascadeLens::new(&code.html,&code.css,1440.).state_preview_declarations(id,state).1.contains_key("transform"));
        println!("PREVIEW_STATE_FIXTURE {}",serde_json::to_string(&code).unwrap());
    }

    #[test]
    fn rest_edit_preserves_state_priority_in_authored_contexts() {
        let id=Uuid::new_v4();let sibling=Uuid::new_v4();
        let html=format!(r#"<main class="shell"><header class="card"><button data-d="{id}" class="cta">A</button><button data-d="{sibling}" class="cta">B</button></header></main>"#);
        let cases=[
            ("important","@layer component{header>.cta{opacity:1!important}header>.cta:hover{opacity:.8!important}header>.cta:focus{opacity:.7!important}header>.cta:active{opacity:.6!important}}"),
            ("normal-layer","@layer component{.cta{opacity:1}.cta:hover{opacity:.8}.cta:focus{opacity:.7}.cta:active{opacity:.6}}"),
            ("normal-high-specificity","header.card>.cta{opacity:1}header.card>.cta:hover{opacity:.8}header.card>.cta:focus{opacity:.7}header.card>.cta:active{opacity:.6}"),
            ("same-order",".cta{opacity:1}.cta:where(:hover){opacity:.8}.cta:where(:focus){opacity:.7}.cta:where(:active){opacity:.6}"),
            ("media",".cta{opacity:1}@media(min-width:700px){.cta{opacity:.9!important}.cta:hover{opacity:.8!important}.cta:focus{opacity:.7!important}.cta:active{opacity:.6!important}}"),
            ("container",".card{container-type:inline-size;width:800px}.cta{opacity:1}@container(min-width:500px){.cta{opacity:.9!important}.cta:hover{opacity:.8!important}.cta:focus{opacity:.7!important}.cta:active{opacity:.6!important}}"),
            ("scope",".cta{opacity:1}@scope(.card){.cta{opacity:.9!important}.cta:hover{opacity:.8!important}.cta:focus{opacity:.7!important}.cta:active{opacity:.6!important}}"),
            ("nested","@layer component{.card{.cta{opacity:1!important;&:hover{opacity:.8!important}&:focus{opacity:.7!important}&:active{opacity:.6!important}}}}"),
            ("state-only","@layer component{.cta:hover{opacity:.8}.cta:focus{opacity:.7}.cta:active{opacity:.6}}"),
            ("variables",".cta{opacity:1;--hover:.8;--focus:.7;--active:.6}.cta:hover{opacity:var(--hover)}.cta:focus{opacity:var(--focus)}.cta:active{opacity:var(--active)}"),
        ];
        for (name,css) in cases {
            let mut code=crate::PageCode{html:html.clone(),css:css.into(),js:String::new()};
            let expect=|source:&str,target,state,width|CascadeLens::new(&html,source,width).get(target,state,"opacity").map(|d|d.resolved_value);
            let before=code.css.clone();
            CascadeWriter::apply_inspector_declarations(&mut code,id,1440.,BTreeMap::from([("opacity".into(),Some("0.25".into()))])).unwrap_or_else(|e|panic!("{name}: {e:?}"));
            for width in [1440.,390.] {
                assert_eq!(expect(&code.css,id,CascadeState::Default,width).as_deref(),Some("0.25"),"{name}");
                for state in [CascadeState::Hover,CascadeState::Focus,CascadeState::Active] {
                    assert_eq!(expect(&code.css,id,state,width),expect(&before,id,state,width),"{name} {state:?}");
                    assert_eq!(expect(&code.css,sibling,state,width),expect(&before,sibling,state,width),"{name} sibling {state:?}");
                }
            }
            let first=code.css.clone();
            CascadeWriter::apply_inspector_declarations(&mut code,id,1440.,BTreeMap::from([("opacity".into(),Some("0.45".into()))])).unwrap_or_else(|e|panic!("{name} repeat: {e:?}"));
            assert_eq!(expect(&code.css,id,CascadeState::Default,1440.).as_deref(),Some("0.45"),"{name}");
            assert_eq!(code.css.matches(":where(*)").count(),first.matches(":where(*)").count(),"{name} no stale duplicates");
            let removed=CascadeWriter::remove_scoped_property(&code.css,id,CascadeState::Default,"opacity");
            assert_eq!(expect(&removed,id,CascadeState::Default,1440.),expect(&before,id,CascadeState::Default,1440.),"{name} remove");
            println!("REST_STATE_FIXTURE {} {}",name,serde_json::to_string(&crate::PageCode{html:html.clone(),css:first,js:String::new()}).unwrap());
        }
        let wrapped_html=format!(r#"<header class="card"><div data-d="{id}" class="cta"><button>A</button></div><div data-d="{sibling}" class="cta"><button>B</button></div></header>"#);
        let mut code=crate::PageCode{html:wrapped_html,css:"@layer ui{.cta>button{opacity:1!important;background:red!important}.cta>button:hover{opacity:.8!important;background:blue!important}}".into(),js:String::new()};
        CascadeWriter::apply_inspector_declarations(&mut code,id,1440.,BTreeMap::from([("opacity".into(),Some("0.25".into())),("background-color".into(),Some("green".into()))])).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,CascadeState::Default,"opacity").unwrap().resolved_value,"0.25");
        assert_eq!(lens.get(id,CascadeState::Hover,"opacity").unwrap().resolved_value,"0.8");
        assert_eq!(lens.get(id,CascadeState::Hover,"background-color").unwrap().resolved_value,"#0000ff");
        println!("REST_STATE_FIXTURE wrapped {}",serde_json::to_string(&code).unwrap());
    }

    #[test]
    fn scoped_selector_arms_match_chromium_root_and_nesting_semantics() {
        let wide=Uuid::new_v4(); let a=Uuid::new_v4(); let b=Uuid::new_v4(); let c=Uuid::new_v4();
        let html=format!(r#"<main id="flex"><div id="before"></div><section data-d="{wide}" class="wide"><div data-d="{a}" class="probe a"></div><div class="sibling"></div></section><section class="narrow"><div data-d="{b}" class="probe b"></div></section><div data-d="{c}" class="probe c"></div></main>"#);
        let read = |css: &str, id| CascadeLens::new(&html,css,1440.).get(id,CascadeState::Default,"opacity").map(|d|d.resolved_value);
        let expected=|css:&str,id,yes|assert_eq!(read(css,id).as_deref(),if yes {Some("0.25")} else {None}, "{css}");
        for (selector,target,yes) in [
            (".probe",a,true),("body .probe",a,false),(":root .probe",a,false),("#flex .probe",a,false),
            (".wide .probe",a,false),(":scope .probe",a,true),(":scope > .probe",a,true),("& > .probe",a,true),
            ("body :scope .probe",a,true),(".probe:is(body .probe)",a,true),(".probe:not(body .probe)",a,false),
            (".probe:has(+ .sibling)",a,true),(".probe:nth-child(1)",a,true),(":scope:nth-child(2)",wide,true),
            ("#before + :scope",wide,true),("#before + .wide",wide,false),
            (":scope:is(body :scope)",wide,true),(":scope:not(body :scope)",wide,false),(":scope:has(.probe)",wide,true),
            (".wide:nth-child(2)",wide,false),(":is(.wide,:scope)",wide,true),(":is(.wide,.probe)",wide,false),
            (":not(:scope)",wide,false),(":not(:scope) .probe",a,true),(":is(:scope,body) .probe",a,true),
            ("body .probe,:scope > .probe",a,true),("body .probe,:scope .missing",a,false),
        ] { expected(&format!("@scope (.wide){{{selector}{{opacity:.25}}}}"),target,yes); }
        for (root,yes) in [(".probe",true),(".wide .probe",false),("#flex .probe",false),(":scope .probe",true),("body :scope .probe",true)] {
            expected(&format!("@scope(.wide){{@scope({root}){{:scope{{opacity:.25}}}}}}"),a,yes);
        }
        expected("@scope(.wide){@scope(:scope){:scope{opacity:.25}}}",wide,true);
        expected("@scope(.wide) to (:scope){:scope,.probe{opacity:.25}}",wide,false);
        expected("@scope(.wide) to (:scope){:scope,.probe{opacity:.25}}",a,false);
        expected("@scope(.wide) to (.wide){:scope,.probe{opacity:.25}}",wide,true);
        expected("@scope(.wide){@scope(:scope) to (:scope){:scope,.probe{opacity:.25}}}",a,false);
        expected("@scope(.wide){body .probe,:scope{&{opacity:.25}}}",a,false);
        expected("@scope(.wide){body .probe,:scope{&{opacity:.25}}}",wide,true);
        for (limit,yes) in [(".wide .probe",true),("body .probe",true),(":scope .probe",false),(".probe",false)] {
            expected(&format!("@scope(.wide) to ({limit}){{.probe{{opacity:.25}}}}"),a,yes);
        }
        for (css,targets) in [
            (".wide{@scope(& > .probe){:scope{opacity:.25}}}",[true,false,false]),
            (".wide{@scope(.probe){&{opacity:.25}}}",[true,false,false]),
            ("@scope(#flex){.wide{@scope(& > .probe){:scope{opacity:.25}}}}",[false,false,true]),
            ("@scope(#flex){.wide{@scope(.probe){:scope{opacity:.25}}}}",[true,true,true]),
            ("@scope(#flex){.wide{@scope(& .probe){:scope{opacity:.25}}}}",[true,true,true]),
            ("@scope(#flex){.wide{@scope(:scope .probe){:scope{opacity:.25}}}}",[false,false,false]),
            ("@scope(#flex){.wide{& .probe{opacity:.25}}}",[true,false,false]),
            ("@scope(#flex){.wide{.probe{opacity:.25}}}",[true,false,false]),
            ("@scope(#flex){.wide{& > .probe{opacity:.25}}}",[true,false,false]),
            ("@scope(#flex){@scope(& > .wide){.probe{opacity:.25}}}",[true,false,false]),
        ] { for (id,yes) in [a,b,c].into_iter().zip(targets) {expected(css,id,yes);} }
        let css=".probe{opacity:.6}@scope(.wide){body :scope .probe:hover{opacity:.25}}";
        let mut code=crate::PageCode{html:html.clone(),css:css.into(),js:String::new()};
        CascadeWriter::remove_document_state_property(&mut code,a,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert!(CascadeLens::new(&code.html,&code.css,1440.).get(a,CascadeState::Hover,"opacity").is_none());
        println!("SCOPED_REMOVAL {}",serde_json::to_string(&code).unwrap());
    }

    #[test]
    fn round5_nested_scope_stack_uses_actual_relative_roots_limits_and_innermost_proximity() {
        let a = Uuid::new_v4(); let b=Uuid::new_v4(); let c=Uuid::new_v4(); let d=Uuid::new_v4(); let root=Uuid::new_v4();
        let html = format!(r#"<main class="outer" id="flex"><section data-d="{root}" class="inner wide"><div class="deep"><p data-d="{a}" class="probe"></p></div><div class="cut"><div class="deep"><p data-d="{b}" class="probe"></p></div></div></section><div class="stop"><div class="outer"><section class="inner"><div class="deep"><p data-d="{c}" class="probe"></p></div></section></div></div></main><section class="inner wide"><div class="deep"><p data-d="{d}" class="probe"></p></div></section>"#);
        let css = ".probe{opacity:.6} @scope (#flex) { @scope (.wide) { .probe{opacity:.25} } }";
        let read = |css: &str, id, state, prop| CascadeLens::new(&html, css,1440.).get(id,state,prop).map(|d| d.resolved_value);
        assert_eq!(read(css,a,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(css,d,CascadeState::Default,"opacity").as_deref(),Some("0.6"));
        let scoped = ".probe{opacity:.6} @scope (.outer) to (.stop) { @scope (:scope > .inner) to (:scope > .cut) { @scope (.deep) { .probe{opacity:.25}.probe:hover{opacity:.3} } :scope{color:red} :scope:hover{opacity:.4} } .probe{opacity:.8} } .probe{opacity:.9}";
        assert_eq!(read(scoped,a,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(scoped,a,CascadeState::Hover,"opacity").as_deref(),Some("0.3"));
        assert_eq!(read(scoped,b,CascadeState::Default,"opacity").as_deref(),Some("0.8"));
        assert_eq!(read(scoped,c,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(scoped,d,CascadeState::Default,"opacity").as_deref(),Some("0.9"));
        assert_eq!(read(scoped,root,CascadeState::Hover,"opacity").as_deref(),Some("0.4"));
        assert!(read(scoped,root,CascadeState::Default,"color").is_some());
        let same=".probe{opacity:.6}@scope(#flex){@scope(#flex){.probe{opacity:.25}}}";
        assert_eq!(read(same,a,CascadeState::Default,"opacity").as_deref(),Some("0.6"));
        let layered="@layer first, second;@layer first{@scope(#flex){@scope(.wide){.probe{opacity:.25!important}}}}@layer second{.probe{opacity:.8!important}}";
        assert_eq!(read(layered,a,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(layered,d,CascadeState::Default,"opacity").as_deref(),Some("0.8"));
        let nested_style=".probe{opacity:.6} .outer{ @media(min-width:800px){ @scope(& > .inner){ .probe{opacity:.25} :scope{color:red} } } }";
        assert_eq!(read(nested_style,a,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(nested_style,d,CascadeState::Default,"opacity").as_deref(),Some("0.6"));
        assert!(read(nested_style,root,CascadeState::Default,"color").is_some());
        let document_scope="@scope(:root){@scope(.wide){.probe{opacity:.25}}}";
        assert_eq!(read(document_scope,a,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        let mut root_state=crate::PageCode{html:html.clone(),css:scoped.into(),js:String::new()};
        CascadeWriter::remove_document_state_property(&mut root_state,root,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert!(CascadeLens::new(&root_state.html,&root_state.css,1440.).get(root,CascadeState::Hover,"opacity").is_none());
        let mut code=crate::PageCode{html:html.clone(),css:scoped.into(),js:String::new()};
        CascadeWriter::apply_inspector_declarations(&mut code,a,1440.,BTreeMap::from([("opacity".into(),Some("0.6".into()))])).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(a,CascadeState::Default,"opacity").unwrap().resolved_value,"0.6");
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(c,CascadeState::Default,"opacity").unwrap().resolved_value,"0.25");
        println!("ROUND5_SOURCE {}",serde_json::to_string(&crate::PageCode{html,css:scoped.into(),js:String::new()}).unwrap());
    }

    #[test]
    fn round5_nested_scope_media_container_and_embedded_implicit_scope() {
        let a=Uuid::new_v4(); let b=Uuid::new_v4();
        let html=format!(r#"<div class="outer"><style>@scope {{ @scope(.inner) {{ .probe{{color:red}} }} }}</style><section class="inner" style="container-type:inline-size;width:600px"><p data-d="{a}" class="probe"></p></section></div><section class="inner" style="container-type:inline-size;width:600px"><p data-d="{b}" class="probe"></p></section>"#);
        let css=".probe{opacity:.6;color:blue}@scope(.outer){@media(min-width:800px){@scope(.inner){@container(min-width:500px){.probe{opacity:.25}.probe:hover{opacity:.3}}}}}";
        let code=SharedPageCode::new(crate::PageCode{html,css:css.into(),js:String::new()});
        let geometry=crate::BrowserLayerContainers{outer:vec![crate::BrowserContainer{names:vec![],width:600.}],child:None};
        let lens=CascadeLens::from_shared(&code,1440.).with_container_geometry(&geometry);
        assert_eq!(lens.get(a,CascadeState::Default,"opacity").unwrap().resolved_value,"0.25");
        assert_eq!(lens.get(a,CascadeState::Hover,"opacity").unwrap().resolved_value,"0.3");
        assert_eq!(lens.get(b,CascadeState::Default,"opacity").unwrap().resolved_value,"0.6");
        assert_eq!(lens.get(a,CascadeState::Default,"color").unwrap().resolved_value,"#ff0000");
        assert_eq!(lens.get(b,CascadeState::Default,"color").unwrap().resolved_value,"#0000ff");
        let mut code=crate::PageCode{html:code.html.clone(),css:code.css.clone(),js:String::new()};
        CascadeWriter::remove_document_state_property(&mut code,a,1440.,CascadeState::Hover,"opacity",Some(&geometry)).unwrap();
        let code=SharedPageCode::new(code); assert!(CascadeLens::from_shared(&code,1440.).with_container_geometry(&geometry).get(a,CascadeState::Hover,"opacity").is_none());
    }

    #[test]
    fn round4_scope_priority_nested_selector_lists_and_measured_writer() {
        let id = Uuid::new_v4(); let scope = Uuid::new_v4(); let limited = Uuid::new_v4();
        let html = format!(r#"<main id="flex"><section data-d="{scope}" class="card wide"><p data-d="{id}" id="target" class="probe"></p><aside class="stop"><p data-d="{limited}" class="probe"></p></aside></section></main>"#);
        let css = ".probe{opacity:.6} @scope (.card) to (.stop) { .probe{opacity:.25} .probe:hover{opacity:.3} .card{opacity:.5} :scope{color:red} } @scope (#flex){.probe{opacity:.8}.probe:hover{opacity:.9}} .probe{opacity:.7}";
        let lens = CascadeLens::new(&html, css, 1440.);
        let read = |lens: &CascadeLens<'_>, target, state, prop: &str| lens.get(target,state,prop).map(|d| d.resolved_value);
        assert_eq!(read(&lens,id,CascadeState::Default,"opacity").as_deref(),Some("0.25"));
        assert_eq!(read(&lens,id,CascadeState::Hover,"opacity").as_deref(),Some("0.3"));
        assert_eq!(read(&lens,limited,CascadeState::Default,"opacity").as_deref(),Some("0.8"));
        assert_eq!(read(&lens,scope,CascadeState::Default,"opacity"),None);
        assert!(read(&lens,scope,CascadeState::Default,"color").is_some());
        let specific = format!("{css} #target{{opacity:.4}}");
        assert_eq!(read(&CascadeLens::new(&html,&specific,1440.),id,CascadeState::Default,"opacity").as_deref(),Some("0.4"));
        let nested = ".probe{opacity:.6} .wide,#unused{& > .probe:hover{opacity:.3}} .wide > .probe:hover{opacity:.8}";
        assert_eq!(read(&CascadeLens::new(&html,nested,1440.),id,CascadeState::Hover,"opacity").as_deref(),Some("0.3"));
        let mut code = crate::PageCode { html:html.clone(),css:nested.into(),js:String::new() };
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert_eq!(read(&CascadeLens::new(&code.html,&code.css,1440.),id,CascadeState::Hover,"opacity"),None);
        let mut scoped = crate::PageCode {html,css:css.into(),js:String::new()};
        CascadeWriter::apply_inspector_declarations_with_geometry(&mut scoped,id,1440.,BTreeMap::from([("opacity".into(),Some("0.8".into()))]),None).unwrap();
        assert_eq!(read(&CascadeLens::new(&scoped.html,&scoped.css,1440.),id,CascadeState::Default,"opacity").as_deref(),Some("0.8"));
    }

    #[test]
    fn round4_negated_rest_property_survives_hover_removal_without_changing_other_states() {
        let id = Uuid::new_v4(); let sibling = Uuid::new_v4();
        let html = format!(r#"<p data-d="{id}" class="probe"></p><p data-d="{sibling}" class="probe"></p>"#);
        let css = ".probe{opacity:.6;color:blue}.probe:not(:hover){opacity:.4;color:red}.probe:hover{opacity:.8}.probe:focus{outline:2px solid black}";
        let mut code = crate::PageCode {html,css:css.into(),js:String::new()};
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert!(code.css.contains("opacity:.4;color:red"));
        assert!(code.css.contains(".probe:not(:hover:where(:not([data-desegnos-state-off"));
        assert!(code.css.contains(".probe:focus{outline:2px solid black}"));
        let lens = CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,CascadeState::Default,"opacity").unwrap().resolved_value,"0.4");
        assert!(lens.get(id,CascadeState::Hover,"opacity").is_none());
        assert_eq!(lens.get(sibling,CascadeState::Hover,"opacity").unwrap().resolved_value,"0.8");
        let once = code.clone();
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert_eq!(code,once);
        println!("ROUND4_NEGATED {}", serde_json::to_string(&code).unwrap());
    }

    #[test]
    fn authored_state_removal_excludes_only_the_selected_property_and_follows_responsive_layout() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let cloned = Uuid::new_v4();
        let original_html = format!(r#"<main><section><p data-d="{id}" class="probe"></p><p data-d="{sibling}" class="probe"></p></section></main>"#);
        let original_css = "/* untouched */ main { display:flex; } section { container-type:inline-size; } .probe {opacity:1;} @container (min-width:500px) { .probe { opacity:.6!important; } .probe:hover, .probe:focus { opacity:.3!important; color: red; } } /* tail */";
        let mut code = crate::PageCode { html:original_html.clone(), css:original_css.into(), js:"/* user */".into() };
        let wide = crate::BrowserLayerContainers { outer: vec![crate::BrowserContainer { names: vec![], width:600. }], child: None };
        let narrow = crate::BrowserLayerContainers { outer: vec![crate::BrowserContainer { names: vec![], width:300. }], child: None };
        let read = |candidate: &crate::PageCode, geometry, target, state, prop: &str| {
            let shared = SharedPageCode::new(candidate.clone());
            CascadeLens::from_shared(&shared, 1440.).with_container_geometry(geometry).get(target, state, prop).map(|v| v.resolved_value)
        };
        CascadeWriter::remove_document_state_property(&mut code, id, 1440., CascadeState::Hover, "opacity", Some(&wide)).unwrap();
        assert_eq!(code.html, original_html.replace(&format!(r#"data-d="{id}" class="probe""#), &format!(r#"data-d="{id}" class="probe" data-desegnos-state-off="hover:opacity""#)));
        assert!(code.css.starts_with("/* untouched */ main { display:flex; }"));
        assert!(code.css.ends_with("/* tail */"));
        assert!(!code.css.contains(&id.to_string()), "negative scopes must not capture copy UUIDs");
        assert_eq!(read(&code, &wide, id, CascadeState::Default, "opacity").as_deref(), Some("0.6"));
        assert_eq!(read(&code, &narrow, id, CascadeState::Default, "opacity").as_deref(), Some("1"));
        assert_eq!(read(&code, &wide, id, CascadeState::Hover, "opacity"), None);
        assert_eq!(read(&code, &narrow, id, CascadeState::Hover, "opacity"), None);
        assert_eq!(read(&code, &wide, sibling, CascadeState::Hover, "opacity").as_deref(), Some("0.3"));
        assert_eq!(read(&code, &wide, id, CascadeState::Focus, "opacity").as_deref(), Some("0.3"));
        assert!(read(&code, &wide, id, CascadeState::Hover, "color").is_some());
        let before_copy = code.clone();
        code.html = code.html.replace("</section>", &format!(r#"<p data-d="{cloned}" class="probe" data-desegnos-state-off="hover:opacity"></p></section>"#));
        assert_eq!(read(&code, &wide, cloned, CascadeState::Hover, "opacity"), None);
        assert_eq!(read(&code, &wide, id, CascadeState::Hover, "opacity"), None);
        let mut second = before_copy.clone();
        CascadeWriter::remove_document_state_property(&mut second, sibling, 1440., CascadeState::Hover, "opacity", Some(&wide)).unwrap();
        assert_eq!(second.css, before_copy.css, "shared marker exclusion can be reused without duplicating rules");
        assert_eq!(read(&second, &wide, sibling, CascadeState::Hover, "opacity"), None);
        let added = CascadeWriter::write_scoped_property_with_geometry(&code.html,&code.css,id,1440.,CascadeState::Hover,"opacity","0.4",Some(&wide));
        assert!(added.verified); code.css=added.css;
        assert_eq!(read(&code, &wide, id, CascadeState::Hover, "opacity").as_deref(), Some("0.4"));
        CascadeWriter::remove_document_state_property(&mut code,id,1440.,CascadeState::Hover,"opacity",Some(&wide)).unwrap();
        assert_eq!(read(&code, &wide, id, CascadeState::Hover, "opacity"), None);
    }

    #[test]
    fn authored_state_removal_respects_wrapped_controls_aria_and_nested_rules() {
        let id = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let html = format!(r#"<div data-d="{id}" class="cta"><button>One</button></div><div data-d="{sibling}" class="cta"><button>Two</button></div>"#);
        let mut c = crate::PageCode { html, css:"@layer buttons { .cta { & > button:hover { opacity:.3!important; background:red; } } }".into(), js:String::new() };
        CascadeWriter::remove_document_state_property(&mut c,id,1440.,CascadeState::Hover,"opacity",None).unwrap();
        let get = |c:&crate::PageCode, target,state,prop:&str| CascadeLens::new(&c.html,&c.css,1440.).get(target,state,prop).map(|d| d.resolved_value);
        assert_eq!(get(&c,id,CascadeState::Hover,"opacity"), None);
        assert_eq!(get(&c,sibling,CascadeState::Hover,"opacity").as_deref(), Some("0.3"));
        assert!(get(&c,id,CascadeState::Hover,"background-color").is_some());
        let mut aria = crate::PageCode { html:format!(r#"<div data-d="{id}" role="switch" aria-checked="true" class="switch"></div><div data-d="{sibling}" role="switch" aria-checked="true" class="switch"></div>"#), css:".switch[aria-checked=\"true\"] { opacity:.5; }".into(), js:String::new() };
        CascadeWriter::remove_document_state_property(&mut aria,id,1440.,CascadeState::Checked,"opacity",None).unwrap();
        assert_eq!(get(&aria,id,CascadeState::Checked,"opacity"),None);
        assert_eq!(get(&aria,sibling,CascadeState::Checked,"opacity").as_deref(),Some("0.5"));
        let mut combined = crate::PageCode { html:format!(r#"<div data-d="{id}" class="a"></div>"#), css:".a:is(:hover,:focus) { opacity:.5; }".into(), js:String::new() };
        CascadeWriter::remove_document_state_property(&mut combined,id,1440.,CascadeState::Hover,"opacity",None).unwrap();
        assert_eq!(get(&combined,id,CascadeState::Hover,"opacity"),None);
        assert_eq!(get(&combined,id,CascadeState::Focus,"opacity").as_deref(),Some("0.5"));
    }

    #[test]
    fn percentage_queries_follow_the_containing_block_and_content_box() {
        let id = Uuid::new_v4();
        let html = format!(r#"<main><section><p data-d="{id}">Text</p></section></main>"#);
        let source = "main { position: relative; width: 1000px; }
                      section { position: absolute; width: 50%; box-sizing: border-box;
                                padding: 0 30px; border: 10px solid black; container-type: inline-size; }
                      @container (min-width: 450px) { p { opacity: .6; } }";
        let read = |css: &str, viewport| CascadeLens::new(&html, css, viewport)
            .get(id, CascadeState::Default, "opacity").map(|decl| decl.resolved_value);
        assert_eq!(read(source, 1440.0), None);
        assert_eq!(read(&source.replace("50%", "60%"), 700.0).as_deref(), Some("0.6"));
        let viewport_sized = source.replace("position: relative; width: 1000px", "");
        assert_eq!(read(&viewport_sized, 1000.0), None);
        assert_eq!(read(&viewport_sized, 1440.0).as_deref(), Some("0.6"));
    }

    #[test]
    fn container_query_uses_nearest_eligible_named_ancestor() {
        let id = Uuid::new_v4();
        let html = format!(r#"<main><section><p data-d="{id}">Text</p></section></main>"#);
        let css = "main { container: shell / inline-size; width: 800px; }
                   section { container: card / inline-size; width: 200px; }
                   @container shell (min-width: 500px) { p { opacity: 0.6; } }
                   @container (min-width: 500px) { p { opacity: 0.2; } }
                   @container card (min-width: 500px) { p { opacity: 0.1; } }";
        let lens = CascadeLens::new(&html, css, 1440.0);
        assert_eq!(lens.get(id, CascadeState::Default, "opacity").unwrap().resolved_value, "0.6");
    }

    #[test]
    fn inherited_font_size_and_colour_use_the_declaring_nodes_context() {
        let id = Uuid::new_v4();
        let html = format!(r#"<section><p data-d="{id}">Text</p></section>"#);
        let css = "section { font: italic 700 30px/1.6 Georgia; --brand: #f0c; color: var(--brand); }
                   p { font-size: 150%; --brand: #0de; }";
        let lens = CascadeLens::new(&html, css, 1440.0);
        let style = lens.element_style(id, &crate::empty_element(crate::ElementKind::Box, crate::Rect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 }).style);
        assert_eq!(style.text_style.size, 45.0);
        assert_eq!(style.text_style.color.to_ascii_lowercase(), "#ff00cc");
        assert_eq!(style.text_style.line_height, 1.6);
    }

    #[test]
    fn wrapped_hover_edit_and_removal_reach_the_inner_control() {
        let id = Uuid::new_v4();
        let html = format!(r#"<header><div id="logo" data-d="{id}"><button>OK</button></div></header>"#);
        let css = "@layer high { header > #logo > button:hover { opacity: .6 !important; } }";
        let read = |css: &str| CascadeLens::new(&html, css, 1440.0)
            .get(id, CascadeState::Hover, "opacity").map(|decl| decl.resolved_value);
        assert_eq!(read(css).as_deref(), Some("0.6"));
        let written = CascadeWriter::write_scoped_property(
            &html, css, id, 1440.0, CascadeState::Hover, "opacity", ".85",
        );
        assert!(written.verified);
        assert!(written.css.contains(":only-child:hover"));
        assert_eq!(read(&written.css).as_deref(), Some("0.85"));
        let removed = CascadeWriter::remove_scoped_property(&written.css, id, CascadeState::Hover, "opacity");
        assert_eq!(read(&removed).as_deref(), Some("0.6"));
    }

    #[test]
    fn round3_aria_states_wrapped_controls_conditional_css_and_font_shorthand() {
        let sw = Uuid::new_v4();
        let sw_html = format!(r#"<div role="switch" aria-checked="false" data-d="{sw}">Toggle</div>"#);
        let sw_res = CascadeWriter::write_scoped_property(
            &sw_html,
            "",
            sw,
            1440.0,
            CascadeState::Checked,
            "background-color",
            "#2563eb",
        );
        assert!(sw_res.verified, "ARIA checked write must verify: {}", sw_res.css);
        assert!(
            sw_res.css.contains(r#"[aria-checked="true"]"#),
            "ARIA switch must write [aria-checked=\"true\"], got:\n{}",
            sw_res.css
        );
        let sw_removed = CascadeWriter::remove_scoped_property(
            &sw_res.css,
            sw,
            CascadeState::Checked,
            "background-color",
        );
        assert!(
            !sw_removed.contains("background-color"),
            "ARIA checked remove must clean rule, got:\n{sw_removed}"
        );

        let btn = Uuid::new_v4();
        let wrapped_html = format!(
            r#"<header><div id="logo" data-d="{btn}"><button>Click</button></div></header>"#
        );
        let wrapped_css = r#"
            @layer components {
                header > #logo > button { opacity: 1 !important; background-color: #e42c40 !important; }
            }
        "#;
        let mut code = crate::PageCode {
            html: wrapped_html.clone(),
            css: wrapped_css.to_owned(),
            js: String::new(),
        };
        let mut changes = BTreeMap::new();
        changes.insert("opacity".into(), Some("0.5".into()));
        changes.insert("background-color".into(), Some("#10b981".into()));
        CascadeWriter::apply_inspector_declarations(&mut code, btn, 1440.0, changes)
            .expect("wrapped control override must escalate to @layer desegnos-override");
        let lens = CascadeLens::new(&code.html, &code.css, 1440.0);
        assert_eq!(
            lens.get(btn, CascadeState::Default, "opacity").map(|d| d.resolved_value),
            Some("0.5".into())
        );
        assert_eq!(
            lens.get(btn, CascadeState::Default, "background-color").map(|d| d.resolved_value),
            Some("#10b981".into())
        );

        let inline_font_html = format!(
            r#"<div data-d="{btn}"><button style="font: bold 30px Arial !important">Click</button></div>"#
        );
        let mut inline_code = crate::PageCode {
            html: inline_font_html,
            css: String::new(),
            js: String::new(),
        };
        let mut font_change = BTreeMap::new();
        font_change.insert("font-size".into(), Some("18px".into()));
        assert!(
            CascadeWriter::apply_inspector_declarations(&mut inline_code, btn, 1440.0, font_change)
                .is_err(),
            "inline font shorthand !important on inner wrapped button must refuse font-size edit"
        );

        let c_id = Uuid::new_v4();
        let s_id = Uuid::new_v4();
        let a_id = Uuid::new_v4();
        let r_id = Uuid::new_v4();
        let cond_html = format!(
            r#"<div class="box"><div class="c" data-d="{c_id}">C</div></div>
               <section class="card"><div class="t" data-d="{s_id}">S</div></section>
               <div class="a" data-d="{a_id}">A</div>
               <div class="r" data-d="{r_id}">R</div>"#
        );
        let cond_css = r#"
            .box { container-type: inline-size; width: 800px; }
            @container (min-width: 300px) { .c { opacity: 0.6; } }
            .t { opacity: 0.7; }
            @scope (.card) { .t { opacity: 0.5; } }
            .a { opacity: 0.6; all: unset !important; }
            @layer base, theme;
            @layer base { .r { opacity: 0.65; } }
            @layer theme { .r { opacity: revert-layer; } }
        "#;
        let cond_lens = CascadeLens::new(&cond_html, cond_css, 1440.0);
        assert_eq!(
            cond_lens.get(c_id, CascadeState::Default, "opacity").map(|d| d.resolved_value),
            Some("0.6".into())
        );
        let narrow_css = cond_css.replace("800px", "200px");
        assert!(CascadeLens::new(&cond_html, &narrow_css, 1440.0)
            .get(c_id, CascadeState::Default, "opacity").is_none());
        assert_eq!(
            cond_lens.get(s_id, CascadeState::Default, "opacity").map(|d| d.resolved_value),
            Some("0.5".into())
        );
        assert_eq!(
            cond_lens.get(a_id, CascadeState::Default, "opacity"),
            None,
            "all: unset !important must clear earlier opacity so default 1.0 applies"
        );
        assert_eq!(
            cond_lens.get(r_id, CascadeState::Default, "opacity").map(|d| d.resolved_value),
            Some("0.65".into()),
            "revert-layer in @layer theme must preserve @layer base opacity 0.65"
        );

        let parent_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let brand_id = Uuid::new_v4();
        let font_html = format!(
            r#"<div data-d="{parent_id}"><p data-d="{child_id}">Hello</p></div>"#
        );
        let font_css = format!(
            r#":root {{ --colour-{brand_id}: #e42c40; }}
               [data-d="{parent_id}"] {{ font: italic 700 40px/1.6 Georgia, serif; color: var(--colour-{brand_id}); }}"#
        );
        let base_style = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect {
                x: 0.0,
                y: 0.0,
                width: 200.0,
                height: 40.0,
            },
        )
        .style;
        let resolved = CascadeLens::new(&font_html, &font_css, 1440.0)
            .element_style(child_id, &base_style);
        assert_eq!(resolved.text_style.font_family, "Georgia");
        assert!((resolved.text_style.size - 40.0).abs() < 1e-6);
        assert!((resolved.text_style.line_height - 1.6).abs() < 1e-6);
        assert!(resolved.text_style.italic);
        assert_eq!(resolved.text_style.weight, 700);
        assert_eq!(resolved.text_style.color, "#e42c40");
        assert_eq!(resolved.references.text_colour, None);
        let generated_fallback = font_css.replace(&format!(":root {{ --colour-{brand_id}: #e42c40; }}"), "");
        let fallback = CascadeLens::new(&font_html, &generated_fallback, 1440.0)
            .element_style(child_id, &base_style);
        assert_eq!(fallback.references.text_colour, Some(brand_id));
    }
}
