
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use desegnos_core::{
    Command, DocumentSiblingOrder, Element, ElementPatch, Error, OutputType, PageCode, PictureData,
    Project, Rect, Session,
};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub target: String,
    pub summary: String,
}

pub(crate) struct Outcome {
    pub(crate) revision: Option<u64>,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) changes: Option<crate::request_log::RequestChanges>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocOpPrecondition {
    pub project_id: Uuid,
    pub alternative_id: Option<Uuid>,
    pub page_id: Uuid,
    pub layout_id: Uuid,
    pub base_revision: u64,
    pub run_id: Uuid,
    pub required_targets: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePart {
    Html,
    Css,
    Js,
}

impl CodePart {
    fn label(self) -> &'static str {
        match self {
            Self::Html => "index.html",
            Self::Css => "styles.css",
            Self::Js => "script.js",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CodeSubOp {
    ReplaceText {
        part: CodePart,
        find: String,
        replace: String,
    },
    AppendText {
        part: CodePart,
        text: String,
    },
    PatchManagedCss {
        selector_id: String,
        breakpoint_max_width: Option<u32>,
        declarations: BTreeMap<String, Option<String>>,
        expected_before: BTreeMap<String, Option<String>>,
    },
    InsertHtmlElement {
        output: OutputType,
        parent_id: Option<String>,
        element_id: String,
        tag: String,
        text: String,
        rect: Rect,
        freeform: bool,
    },
    ReplaceFullPart {
        part: CodePart,
        expected_base: String,
        replacement: String,
    },
    NormalizeSidebarCode {
        touched_ids: BTreeSet<Uuid>,
        allowed_steps: Option<BTreeSet<String>>,
    },
    EnsureDataDHooks {
        seed: Uuid,
        allowed_elements: Option<BTreeSet<Uuid>>,
    },
}

#[derive(Debug, Clone)]
pub enum DocOp {
    SetLayoutCode {
        page_id: Uuid,
        size_id: Uuid,
        code: PageCode,
    },
    ReorderSiblings {
        page_id: Uuid,
        size_id: Uuid,
        parent: Option<Uuid>,
        base_order: Vec<Uuid>,
        desired_order: Vec<Uuid>,
        moving: Vec<Uuid>,
    },
    PatchCode {
        page_id: Uuid,
        size_id: Uuid,
        ops: Vec<CodeSubOp>,
        allowed_elements: Option<BTreeSet<Uuid>>,
    },
    UpdateLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        convert: Option<Command>,
        patch: ElementPatch,
        expected: Box<Element>,
        expected_image_source: Option<String>,
        expected_source: Option<PageCode>,
        geometry_axes: Option<[bool; 4]>,
        requested_style_after: Option<BTreeMap<String, Option<String>>>,
        pictures: Vec<(Uuid, PictureData)>,
        extra_code: Option<PageCode>,
    },
    AddLayer {
        page_id: Uuid,
        size_id: Uuid,
        parent_id: Option<Uuid>,
        anchor_before: Option<Uuid>,
        fallback_index: usize,
        element: Element,
        pictures: Vec<(Uuid, PictureData)>,
    },
    RemoveLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        expected_fingerprint: Option<String>,
    },
    ApplyCommand {
        command: Command,
    },
    ImportPicture {
        id: Uuid,
        picture: PictureData,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocOpConflict {
    WrongProject { expected: Uuid, actual: Uuid },
    WrongAlternative { expected: Option<Uuid>, actual: Option<Uuid> },
    WrongRun { expected: Uuid, actual: Uuid },
    StaleRevision { expected: u64, actual: u64 },
    MissingLayout { page_id: Uuid, layout_id: Uuid },
    MissingTarget(Uuid),
    MeasureGeometry { operation: usize, page: Uuid, size: Uuid, id: Uuid },
    MeasureContainers { operation: usize, page: Uuid, size: Uuid, id: Uuid },
    Conflict { target: String, summary: String },
    CoreError(String),
}

impl DocOpConflict {
    pub fn into_conflict(self) -> Conflict {
        match self {
            Self::Conflict { target, summary } => Conflict { target, summary },
            other => Conflict {
                target: "Document".into(),
                summary: other.to_string(),
            },
        }
    }
}

impl fmt::Display for DocOpConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongProject { expected, actual } => {
                write!(f, "project mismatch (expected {expected}, got {actual})")
            }
            Self::WrongAlternative { expected, actual } => {
                write!(f, "alternative mismatch (expected {expected:?}, got {actual:?})")
            }
            Self::WrongRun { expected, actual } => {
                write!(f, "run mismatch (expected {expected}, got {actual})")
            }
            Self::StaleRevision { expected, actual } => {
                write!(f, "revision mismatch (expected {expected}, got {actual})")
            }
            Self::MissingLayout { page_id, layout_id } => {
                write!(f, "target layout ({page_id}, {layout_id}) no longer exists")
            }
            Self::MissingTarget(id) => write!(f, "target layer {id} no longer exists"),
            Self::MeasureGeometry { id, .. } => write!(f, "The current geometry of layer {id} must be measured before replay."),
            Self::MeasureContainers { id, .. } => write!(f, "The current CSS query containers of layer {id} must be measured before replay."),
            Self::Conflict { target, summary } => write!(f, "{target}: {summary}"),
            Self::CoreError(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for DocOpConflict {}

#[derive(Debug, Clone)]
pub struct DocOpBatch {
    pub precondition: DocOpPrecondition,
    pub ops: Vec<DocOp>,
}

pub fn compose_sibling_reorder(
    base_order: &[Uuid],
    live_order: &[Uuid],
    desired_order: &[Uuid],
) -> Vec<Uuid> {
    compose_sibling_reorder_moving(base_order, live_order, desired_order, &[])
}

pub fn compose_sibling_reorder_moving(
    base_order: &[Uuid],
    live_order: &[Uuid],
    desired_order: &[Uuid],
    moving: &[Uuid],
) -> Vec<Uuid> {
    let base_set: BTreeSet<Uuid> = base_order.iter().copied().collect();
    let live_set: BTreeSet<Uuid> = live_order.iter().copied().collect();
    let moving_set: BTreeSet<Uuid> = moving.iter().copied().collect();

    let mut attached: BTreeMap<Option<Uuid>, Vec<Uuid>> = BTreeMap::new();
    let mut current_anchor: Option<Uuid> = None;
    for &id in live_order {
        if base_set.contains(&id) {
            current_anchor = Some(id);
        } else {
            attached.entry(current_anchor).or_default().push(id);
        }
    }

    let ordered_base: Vec<Uuid> = if !moving_set.is_empty() && moving_set.len() < base_set.len() {
        let mut remaining: Vec<Uuid> = live_order
            .iter()
            .copied()
            .filter(|id| base_set.contains(id) && !moving_set.contains(id))
            .collect();
        for (pos, &m) in desired_order.iter().enumerate() {
            if !moving_set.contains(&m) || !live_set.contains(&m) {
                continue;
            }
            let pred = desired_order[..pos]
                .iter()
                .rev()
                .find(|id| remaining.contains(id))
                .copied();
            match pred {
                None => remaining.insert(0, m),
                Some(p) => {
                    let idx = remaining
                        .iter()
                        .position(|id| *id == p)
                        .map_or(remaining.len(), |i| i + 1);
                    remaining.insert(idx, m);
                }
            }
        }
        remaining
    } else {
        desired_order
            .iter()
            .copied()
            .filter(|id| live_set.contains(id))
            .collect()
    };

    let mut result = Vec::with_capacity(live_order.len());
    let mut emitted = BTreeSet::new();
    if let Some(leading) = attached.remove(&None) {
        for id in leading {
            if emitted.insert(id) {
                result.push(id);
            }
        }
    }
    for id in ordered_base {
        if live_set.contains(&id) && emitted.insert(id) {
            result.push(id);
            if let Some(run) = attached.remove(&Some(id)) {
                for user_id in run {
                    if emitted.insert(user_id) {
                        result.push(user_id);
                    }
                }
            }
        }
    }
    for &id in live_order {
        if emitted.insert(id) {
            result.push(id);
            if let Some(run) = attached.remove(&Some(id)) {
                for user_id in run {
                    if emitted.insert(user_id) {
                        result.push(user_id);
                    }
                }
            }
        }
    }
    for (_, run) in attached {
        for user_id in run {
            if emitted.insert(user_id) {
                result.push(user_id);
            }
        }
    }
    result
}

fn css_decl_matches(
    a: Option<&desegnos_core::CascadeDeclaration>,
    b: Option<&desegnos_core::CascadeDeclaration>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.raw_value.trim() == y.raw_value.trim()
                && x.resolved_value.trim() == y.resolved_value.trim()
        }
        _ => false,
    }
}

fn selector_cascade_state(selector_id: &str) -> desegnos_core::CascadeState {
    let lower = selector_id.to_ascii_lowercase();
    if lower.contains(":hover") {
        desegnos_core::CascadeState::Hover
    } else if lower.contains(":focus-visible") {
        desegnos_core::CascadeState::FocusVisible
    } else if lower.contains(":focus") {
        desegnos_core::CascadeState::Focus
    } else if lower.contains(":active") {
        desegnos_core::CascadeState::Active
    } else if lower.contains(":disabled") || lower.contains("aria-disabled") {
        desegnos_core::CascadeState::Disabled
    } else if lower.contains(":checked") || lower.contains("aria-checked") {
        desegnos_core::CascadeState::Checked
    } else {
        desegnos_core::CascadeState::Default
    }
}

type CssRulePropKey = (Vec<String>, String, String);

fn collect_css_rule_prop_map(css: &str) -> BTreeMap<CssRulePropKey, Vec<(String, bool)>> {
    let doc = desegnos_core::CssDocument::parse(css);
    let mut map: BTreeMap<CssRulePropKey, Vec<(String, bool)>> = BTreeMap::new();
    for rule in &doc.rules {
        let media = rule.media_conditions().to_vec();
        for arm in &rule.selectors {
            let sel = arm.full_selector.trim().to_owned();
            for decl in &rule.declarations {
                let prop_key = if decl.property.starts_with("--") {
                    decl.property.clone()
                } else {
                    decl.property.to_ascii_lowercase()
                };
                map.entry((media.clone(), sel.clone(), prop_key))
                    .or_default()
                    .push((decl.value.trim().to_owned(), decl.important));
            }
        }
    }
    map
}

#[allow(clippy::too_many_arguments)]
fn verify_patch_code_disjoint_from_concurrent_edits(
    orig: &Project,
    live: &Project,
    page_id: Uuid,
    size_id: Uuid,
    orig_code: &PageCode,
    live_code: &PageCode,
    after_code: &PageCode,
    ops: &[CodeSubOp],
    width: f64,
) -> Result<(), DocOpConflict> {
    let styles_changed = orig.styles != live.styles;
    if orig_code == live_code && !styles_changed {
        return Ok(());
    }
    if orig_code.js != live_code.js
        && ops.iter().any(|op| {
            matches!(
                op,
                CodeSubOp::ReplaceText {
                    part: CodePart::Js,
                    ..
                }
            )
        })
    {
        return Err(DocOpConflict::Conflict {
            target: "script.js".into(),
            summary: "Your edits changed script.js while the AI was working.".into(),
        });
    }
    if orig_code.css != live_code.css || orig_code.html != live_code.html || styles_changed {
        let orig_shared = desegnos_core::SharedPageCode::new(orig_code.clone());
        let live_shared = desegnos_core::SharedPageCode::new(live_code.clone());
        let after_shared = desegnos_core::SharedPageCode::new(after_code.clone());
        let mut probe_widths: Vec<f64> = vec![width];
        for css in [&orig_code.css, &live_code.css, &after_code.css] {
            for tok in css.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
                if let Some(num) = tok.strip_suffix("px")
                    && let Ok(px) = num.parse::<f64>()
                    && (100.0..=3000.0).contains(&px)
                {
                    for p in [(px - 1.0).max(1.0), px, px + 1.0] {
                        if !probe_widths.iter().any(|w| (*w - p).abs() < 0.5)
                            && probe_widths.len() < 12
                        {
                            probe_widths.push(p);
                        }
                    }
                }
            }
        }

        let mut tagged_ids = BTreeSet::new();
        if let Ok(idx) = orig_shared.layer_index() {
            tagged_ids.extend(idx.document_order().iter().copied());
        }
        if let Ok(idx) = live_shared.layer_index() {
            tagged_ids.extend(idx.document_order().iter().copied());
        }
        const STATES: [desegnos_core::CascadeState; 7] = [
            desegnos_core::CascadeState::Default,
            desegnos_core::CascadeState::Hover,
            desegnos_core::CascadeState::Focus,
            desegnos_core::CascadeState::FocusVisible,
            desegnos_core::CascadeState::Active,
            desegnos_core::CascadeState::Disabled,
            desegnos_core::CascadeState::Checked,
        ];
        const CANONICAL_PROPS: [&str; 14] = [
            "background-color",
            "background-image",
            "color",
            "border-color",
            "border-width",
            "border-radius",
            "font-size",
            "font-weight",
            "opacity",
            "display",
            "width",
            "height",
            "left",
            "top",
        ];
        let mut media_envs: Vec<Vec<(&'static str, &'static str)>> = vec![Vec::new()];
        let all_css_lower = format!(
            "{}\n{}\n{}",
            orig_code.css.to_ascii_lowercase(),
            live_code.css.to_ascii_lowercase(),
            after_code.css.to_ascii_lowercase(),
        );
        let discrete_axes: [(&str, &str, &[&str]); 5] = [
            ("prefers-color-scheme", "prefers-color-scheme", &["light", "dark"]),
            ("orientation", "orientation", &["landscape", "portrait"]),
            ("prefers-reduced-motion", "prefers-reduced-motion", &["no-preference", "reduce"]),
            ("prefers-contrast", "prefers-contrast", &["no-preference", "more", "less"]),
            ("media-type", "print", &["screen", "print"]),
        ];
        for (axis_key, needle, vals) in discrete_axes {
            if all_css_lower.contains(needle) && media_envs.len() * vals.len() <= 16 {
                let mut next_envs = Vec::new();
                for env in &media_envs {
                    for &v in vals {
                        let mut extended = env.clone();
                        extended.push((axis_key, v));
                        next_envs.push(extended);
                    }
                }
                media_envs = next_envs;
            }
        }
        let has_media = all_css_lower.contains("@media");
        for env in &media_envs {
            for &w in &probe_widths {
                let (orig_env_shared, live_env_shared, after_env_shared) = if !has_media {
                    (orig_shared.clone(), live_shared.clone(), after_shared.clone())
                } else {
                    (
                        desegnos_core::SharedPageCode::new(PageCode {
                            css: desegnos_core::filter_css_for_media_env(&orig_code.css, env, Some(w)),
                            ..orig_code.clone()
                        }),
                        desegnos_core::SharedPageCode::new(PageCode {
                            css: desegnos_core::filter_css_for_media_env(&live_code.css, env, Some(w)),
                            ..live_code.clone()
                        }),
                        desegnos_core::SharedPageCode::new(PageCode {
                            css: desegnos_core::filter_css_for_media_env(&after_code.css, env, Some(w)),
                            ..after_code.clone()
                        }),
                    )
                };
                let orig_lens = desegnos_core::CascadeLens::for_project(orig, &orig_env_shared, w);
                let live_lens = desegnos_core::CascadeLens::for_project(live, &live_env_shared, w);
                let after_lens =
                    desegnos_core::CascadeLens::for_project(live, &after_env_shared, w);
                for id in &tagged_ids {
                    for state in STATES {
                        let mut props: BTreeSet<String> = CANONICAL_PROPS
                            .iter()
                            .map(|p| (*p).to_owned())
                            .collect();
                        for map in [
                            orig_lens.declarations(*id, state),
                            live_lens.declarations(*id, state),
                            after_lens.declarations(*id, state),
                        ] {
                            props.extend(map.into_keys());
                        }
                        for prop in props {
                            let o = orig_lens.get(*id, state, &prop);
                            let l = live_lens.get(*id, state, &prop);
                            let a = after_lens.get(*id, state, &prop);
                            let user_changed = !css_decl_matches(o.as_ref(), l.as_ref());
                            let ai_changed = !css_decl_matches(l.as_ref(), a.as_ref());
                            if user_changed && ai_changed {
                                return Err(DocOpConflict::Conflict {
                                    target: "styles.css".into(),
                                    summary: format!(
                                        "Your edits changed {prop} while the AI was working."
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }

        let orig_lens = desegnos_core::CascadeLens::for_project(orig, &orig_shared, width);
        let live_lens = desegnos_core::CascadeLens::for_project(live, &live_shared, width);
        for sub in ops {
            if let CodeSubOp::PatchManagedCss {
                selector_id,
                declarations,
                ..
            } = sub
            {
                let base_id_str = selector_id
                    .strip_prefix("desegnos:")
                    .unwrap_or(selector_id)
                    .split([':', '[', ' '])
                    .next()
                    .unwrap_or_default();
                if let Ok(target_uuid) = Uuid::parse_str(base_id_str) {
                    let state = selector_cascade_state(selector_id);
                    for (prop, desired) in declarations {
                        let o = orig_lens.get(target_uuid, state, prop);
                        let l = live_lens.get(target_uuid, state, prop);
                        if !css_decl_matches(o.as_ref(), l.as_ref()) {
                            let converged = match (l.as_ref(), desired.as_deref()) {
                                (None, None) => true,
                                (Some(ld), Some(want)) => {
                                    ld.raw_value.trim().eq_ignore_ascii_case(want.trim())
                                        || ld.resolved_value.trim().eq_ignore_ascii_case(want.trim())
                                }
                                _ => false,
                            };
                            if !converged {
                                return Err(DocOpConflict::Conflict {
                                    target: "styles.css".into(),
                                    summary: format!(
                                        "Your edits changed {prop} on {selector_id} while the AI was working."
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }

        if orig_code.css != live_code.css
            && ops.iter().any(|op| {
                matches!(
                    op,
                    CodeSubOp::ReplaceText {
                        part: CodePart::Css,
                        ..
                    } | CodeSubOp::AppendText {
                        part: CodePart::Css,
                        ..
                    }
                )
            })
        {
            let orig_rules = collect_css_rule_prop_map(&orig_code.css);
            let live_rules = collect_css_rule_prop_map(&live_code.css);
            let after_rules = collect_css_rule_prop_map(&after_code.css);
            let prop_selectors_overlap = |sel_a: &str, sel_b: &str| -> bool {
                desegnos_core::css_selectors_overlap_for_props(&live_code.html, sel_a, sel_b)
                    || desegnos_core::css_selectors_overlap_for_props(&after_code.html, sel_a, sel_b)
            };
            let dom_selectors_overlap = |sel_a: &str, sel_b: &str| -> bool {
                desegnos_core::css_selectors_overlap(&live_code.html, sel_a, sel_b)
                    || desegnos_core::css_selectors_overlap(&after_code.html, sel_a, sel_b)
            };
            let var_reaches = |var_sel: &str, target_sel: &str| -> bool {
                desegnos_core::css_var_rule_reaches_selector(&live_code.html, var_sel, target_sel)
                    || desegnos_core::css_var_rule_reaches_selector(
                        &after_code.html,
                        var_sel,
                        target_sel,
                    )
            };
            let all_rule_maps = [&orig_rules, &live_rules, &after_rules];
            let var_closure = |seed: &str| -> BTreeSet<String> {
                let mut closure = BTreeSet::from([seed.to_owned()]);
                loop {
                    let prev_len = closure.len();
                    for rules in &all_rule_maps {
                        for ((_, _, prop), vals) in *rules {
                            if prop.starts_with("--")
                                && !closure.contains(prop)
                                && vals.iter().any(|(v, _)| {
                                    desegnos_core::css_value_references_any_var(v, &closure)
                                })
                            {
                                closure.insert(prop.clone());
                            }
                        }
                    }
                    if closure.len() == prev_len {
                        break;
                    }
                }
                closure
            };
            let is_non_inherited_var_def = |vals: Option<&Vec<(String, bool)>>| -> bool {
                vals.is_some_and(|list| {
                    !list.is_empty()
                        && list.iter().all(|(v, _)| {
                            let l = v.trim().to_ascii_lowercase();
                            !matches!(l.as_str(), "inherit" | "unset" | "revert" | "revert-layer")
                        })
                })
            };
            let prop_depends_on_var_source = |var_sel: &str,
                                              var_name: &str,
                                              prop_media: &[String],
                                              prop_sel: &str,
                                              prop_name: &str|
             -> bool {
                let closure = var_closure(var_name);
                let snapshots = [
                    (&orig_code.html, &orig_code.css, &orig_rules),
                    (&live_code.html, &live_code.css, &live_rules),
                    (&after_code.html, &after_code.css, &after_rules),
                ];
                for (html, css, rules) in snapshots {
                    let mut consumed = false;
                    for ((r_media, r_sel, r_prop), vals) in rules {
                        if !r_prop.starts_with("--")
                            && desegnos_core::css_media_conditions_overlap(r_media, prop_media)
                            && desegnos_core::css_properties_overlap(r_prop, prop_name)
                            && prop_selectors_overlap(r_sel, prop_sel)
                            && vals.iter().any(|(v, _)| {
                                desegnos_core::css_value_references_any_var(v, &closure)
                            })
                        {
                            consumed = true;
                            break;
                        }
                    }
                    if !consumed
                        && desegnos_core::css_inline_style_uses_var(
                            html,
                            prop_sel,
                            prop_name,
                            &closure,
                        )
                    {
                        consumed = true;
                    }
                    if consumed
                        && desegnos_core::css_var_source_reaches_consumer_unshadowed(
                            html,
                            css,
                            var_sel,
                            prop_sel,
                            var_name,
                            prop_media,
                        )
                    {
                        return true;
                    }
                }
                false
            };
            let mut user_changed_props: BTreeSet<CssRulePropKey> = BTreeSet::new();
            for key in orig_rules.keys().chain(live_rules.keys()) {
                if orig_rules.get(key) != live_rules.get(key) {
                    user_changed_props.insert(key.clone());
                }
            }
            for key in live_rules.keys().chain(after_rules.keys()) {
                if live_rules.get(key) != after_rules.get(key) {
                    let (a_media, a_sel, a_prop) = key;
                    let overlaps = user_changed_props.contains(key)
                        || user_changed_props.iter().any(|(u_media, u_sel, u_prop)| {
                            if !desegnos_core::css_media_conditions_overlap(u_media, a_media) {
                                return false;
                            }
                            let u_is_var = u_prop.starts_with("--");
                            let a_is_var = a_prop.starts_with("--");
                            match (u_is_var, a_is_var) {
                                (true, true) => {
                                    if u_prop == a_prop {
                                        if dom_selectors_overlap(u_sel, a_sel) {
                                            return true;
                                        }
                                        let u_key = (u_media.clone(), u_sel.clone(), u_prop.clone());
                                        let u_reaches_a = var_reaches(u_sel, a_sel);
                                        let a_reaches_u = var_reaches(a_sel, u_sel);
                                        if u_reaches_a && !a_reaches_u {
                                            let shadowed_before = is_non_inherited_var_def(orig_rules.get(key))
                                                && is_non_inherited_var_def(live_rules.get(key));
                                            let shadowed_after = is_non_inherited_var_def(after_rules.get(key));
                                            if shadowed_before && shadowed_after {
                                                return false;
                                            }
                                            if shadowed_before && after_rules.get(key).is_none() {
                                                let closure = var_closure(u_prop);
                                                return desegnos_core::css_subtree_uses_any_var(
                                                    &after_code.html,
                                                    &after_code.css,
                                                    a_sel,
                                                    &closure,
                                                    a_media,
                                                );
                                            }
                                            return true;
                                        }
                                        if a_reaches_u && !u_reaches_a {
                                            let shadowed_before = is_non_inherited_var_def(orig_rules.get(&u_key))
                                                && is_non_inherited_var_def(live_rules.get(&u_key));
                                            let shadowed_after = is_non_inherited_var_def(after_rules.get(&u_key));
                                            if shadowed_before && shadowed_after {
                                                return false;
                                            }
                                            if shadowed_before && live_rules.get(&u_key).is_none() {
                                                let closure = var_closure(a_prop);
                                                return desegnos_core::css_subtree_uses_any_var(
                                                    &live_code.html,
                                                    &live_code.css,
                                                    u_sel,
                                                    &closure,
                                                    u_media,
                                                );
                                            }
                                            return true;
                                        }
                                        u_reaches_a || a_reaches_u
                                    } else {
                                        let u_to_a = var_closure(u_prop).contains(a_prop);
                                        let a_to_u = var_closure(a_prop).contains(u_prop);
                                        (u_to_a
                                            && (desegnos_core::css_var_source_reaches_consumer_unshadowed(
                                                &live_code.html,
                                                &live_code.css,
                                                u_sel,
                                                a_sel,
                                                u_prop,
                                                a_media,
                                            ) || desegnos_core::css_var_source_reaches_consumer_unshadowed(
                                                &after_code.html,
                                                &after_code.css,
                                                u_sel,
                                                a_sel,
                                                u_prop,
                                                a_media,
                                            )))
                                            || (a_to_u
                                                && (desegnos_core::css_var_source_reaches_consumer_unshadowed(
                                                    &live_code.html,
                                                    &live_code.css,
                                                    a_sel,
                                                    u_sel,
                                                    a_prop,
                                                    u_media,
                                                ) || desegnos_core::css_var_source_reaches_consumer_unshadowed(
                                                    &after_code.html,
                                                    &after_code.css,
                                                    a_sel,
                                                    u_sel,
                                                    a_prop,
                                                    u_media,
                                                )))
                                    }
                                }
                                (true, false) => {
                                    var_reaches(u_sel, a_sel)
                                        && prop_depends_on_var_source(u_sel, u_prop, a_media, a_sel, a_prop)
                                }
                                (false, true) => {
                                    var_reaches(a_sel, u_sel)
                                        && prop_depends_on_var_source(a_sel, a_prop, u_media, u_sel, u_prop)
                                }
                                (false, false) => {
                                    desegnos_core::css_properties_overlap(u_prop, a_prop)
                                        && prop_selectors_overlap(u_sel, a_sel)
                                }
                            }
                        });
                    if overlaps {
                        return Err(DocOpConflict::Conflict {
                            target: "styles.css".into(),
                            summary: format!(
                                "Your edits changed {a_prop} while the AI was working."
                            ),
                        });
                    }
                }
            }
        }
    }
    let _ = (page_id, size_id);
    Ok(())
}

fn apply_code_text_replace(source: &mut String, find: &str, replace: &str, label: &str) -> Result<(), DocOpConflict> {
    if find.is_empty() {
        return Err(DocOpConflict::Conflict {
            target: label.into(),
            summary: "Find text cannot be empty.".into(),
        });
    }
    let matches: Vec<_> = source.match_indices(find).collect();
    match matches.len() {
        1 => {
            let (start, _) = matches[0];
            source.replace_range(start..start + find.len(), replace);
            Ok(())
        }
        0 => Err(DocOpConflict::Conflict {
            target: label.into(),
            summary: format!("Your edits changed {label} where the AI planned to apply a patch."),
        }),
        n => Err(DocOpConflict::Conflict {
            target: label.into(),
            summary: format!("Target snippet matched {n} times in {label}; skipped to avoid ambiguity."),
        }),
    }
}

fn css_append_is_structurally_disjoint_safe(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("@import")
        || lower.contains("@layer")
        || lower.contains("@keyframes")
        || lower.contains("@-webkit-keyframes")
        || lower.contains("@font-face")
    {
        return false;
    }
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escape = false;
    for ch in text.chars() {
        if escape {
            escape = false;
            continue;
        }
        if (in_single || in_double) && ch == '\\' {
            escape = true;
            continue;
        }
        if !in_double && ch == '\'' {
            in_single = !in_single;
            continue;
        }
        if !in_single && ch == '"' {
            in_double = !in_double;
            continue;
        }
        if in_single || in_double {
            continue;
        }
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    if depth != 0 || in_single || in_double {
        return false;
    }
    !collect_css_rule_prop_map(text).is_empty()
}

fn append_code_block(target: &mut String, snippet: &str) {
    if target.trim().is_empty() {
        *target = snippet.to_owned();
    } else if target.ends_with('\n') {
        target.push_str(snippet);
    } else {
        target.push('\n');
        target.push_str(snippet);
    }
}

fn ensure_pictures(project: &mut Project, pictures: &[(Uuid, PictureData)]) {
    for (id, pic) in pictures {
        project.pictures.entry(*id).or_insert_with(|| pic.clone());
    }
}

fn layout_siblings(project: &Project, page_id: Uuid, size_id: Uuid, parent: Option<Uuid>) -> Result<Vec<Uuid>, DocOpConflict> {
    let page = project
        .page(page_id)
        .map_err(|_| DocOpConflict::MissingLayout { page_id, layout_id: size_id })?;
    let size = page
        .size(size_id)
        .ok_or(DocOpConflict::MissingLayout { page_id, layout_id: size_id })?;
    if let Some(code) = size.code() {
        let index = code
            .layer_index()
            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
        return match parent {
            Some(pid) => index
                .get(pid)
                .map(|entry| entry.children.clone())
                .ok_or(DocOpConflict::MissingTarget(pid)),
            None => Ok(index.roots().to_vec()),
        };
    }
    let roots = size.elements();
    match parent {
        Some(pid) => {
            fn find_children(items: &[Element], target: Uuid) -> Option<Vec<Uuid>> {
                for el in items {
                    if el.id == target {
                        return Some(el.children.iter().map(|c| c.id).collect());
                    }
                    if let Some(found) = find_children(&el.children, target) {
                        return Some(found);
                    }
                }
                None
            }
            find_children(&roots, pid).ok_or(DocOpConflict::MissingTarget(pid))
        }
        None => Ok(roots.iter().map(|el| el.id).collect()),
    }
}

pub(crate) fn layer_fingerprint(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    id: Uuid,
) -> Option<String> {
    if let Ok(page) = project.page(page_id)
        && let Some(size) = page.size(size_id)
        && let Some(code) = size.code()
    {
        let mut parts: Vec<String> = Vec::new();
        let focused = desegnos_core::focused_page_html(&code.html, &[id]);
        for node in focused {
            parts.push(node.element.to_owned());
        }
        if let Ok(index) = code.layer_index() {
            let subtree = index.editor_subtree(&[id]).ok()?;
            for cur in subtree {
                if let Some(entry) = index.get(cur) {
                    let proj = desegnos_core::document_layer_projection(project, page_id, size_id, cur).ok();
                    let summary = serde_json::to_string(&(
                        cur,
                        &entry.name,
                        &entry.text,
                        &entry.children,
                        proj.as_ref().map(|e| (&e.name, &e.url, e.locked, e.visible, &e.text, &e.rect, &e.style)),
                    ))
                    .ok()?;
                    parts.push(summary);
                }
            }
        }
        if !parts.is_empty() {
            let removed_source = project.document_layer_removal_source(page_id, size_id, id).ok()?;
            return serde_json::to_string(&(parts, removed_source)).ok();
        }
    }
    let (_, _, el) = project.element_with_size(id).filter(|(page,size,_)| (page.id,size.id) == (page_id,size_id))?;
    serde_json::to_string(el).ok()
}

fn layer_exists_in_layout(project: &Project, page_id: Uuid, size_id: Uuid, id: Uuid) -> bool {
    let Ok(page) = project.page(page_id) else {
        return false;
    };
    let Some(size) = page.size(size_id) else {
        return false;
    };
    if let Some(code) = size.code() {
        return code
            .layer_index()
            .is_ok_and(|index| index.get(id).is_some());
    }
    fn has_id(items: &[Element], id: Uuid) -> bool {
        items.iter().any(|el| el.id == id || has_id(&el.children, id))
    }
    has_id(&size.elements(), id)
}

fn recorded_movers<'a>(
    edits: impl Iterator<Item = &'a DocumentSiblingOrder>,
    base: &[Uuid],
    live: &[Uuid],
) -> Option<BTreeSet<Uuid>> {
    fn same_common_order(left: &[Uuid], right: &[Uuid]) -> bool {
        let left_set: BTreeSet<_> = left.iter().collect();
        let right_set: BTreeSet<_> = right.iter().collect();
        left.iter().filter(|id| right_set.contains(id))
            .eq(right.iter().filter(|id| left_set.contains(id)))
    }

    let mut preceding = base;
    let mut moved = BTreeSet::new();
    for edit in edits {
        if !same_common_order(preceding, &edit.before)
            || (edit.before != edit.after && edit.moving.is_empty())
        {
            return None;
        }
        preceding = &edit.after;
        moved.extend(edit.moving.iter().copied());
    }
    same_common_order(preceding, live).then_some(moved)
}

#[derive(Default)]
pub(crate) struct ReplayInputs {
    pub reorders: Vec<DocumentSiblingOrder>,
    pub measured_revision: Option<u64>,
    pub geometry: BTreeMap<usize, Rect>,
    pub containers: BTreeMap<usize, desegnos_core::BrowserLayerContainers>,
}

fn validate_field<T: PartialEq>(
    id: Uuid, field: &str, before: &T, live: &T, after: &T,
) -> Result<(), DocOpConflict> {
    if live != before && live != after {
        return Err(changed_field(id, field));
    }
    Ok(())
}

fn changed_field(id: Uuid, field: &str) -> DocOpConflict {
    DocOpConflict::Conflict {
        target: format!("Layer {id}"),
        summary: format!("Your edits changed {field} on this layer while the AI was working."),
    }
}

fn replay_rect(id: Uuid, before: Rect, live: Rect, after: Rect, axes: Option<[bool;4]>) -> Result<Rect, DocOpConflict> {
    let mut merged = live;
    for (index, (field, previous, current, requested, output)) in [
        ("X", before.x, live.x, after.x, &mut merged.x),
        ("Y", before.y, live.y, after.y, &mut merged.y),
        ("width", before.width, live.width, after.width, &mut merged.width),
        ("height", before.height, live.height, after.height, &mut merged.height),
    ].into_iter().enumerate() {
        if !axes.map_or(requested != previous, |axes| axes[index]) {
            continue;
        }
        let already_applied = (current - requested).abs() <= 1.0 / 64.0;
        let matches_before = (current - previous).abs() <= 1.0 / 64.0;
        if !matches_before && !already_applied {
            return Err(changed_field(id, field));
        }
        if !already_applied {
            *output = requested;
        }
    }
    Ok(merged)
}

impl DocOpBatch {
    pub fn dry_run(
        &self,
        live: &Project,
        current_alternative: Option<Uuid>,
        active_run_id: Uuid,
        require_exact_revision: bool,
    ) -> Result<Project, DocOpConflict> {
        self.dry_run_with_inputs(live, current_alternative, active_run_id, require_exact_revision, None, &ReplayInputs::default())
    }

    pub(crate) fn dry_run_with_inputs(
        &self,
        live: &Project,
        current_alternative: Option<Uuid>,
        active_run_id: Uuid,
        require_exact_revision: bool,
        original: Option<&Project>,
        inputs: &ReplayInputs,
    ) -> Result<Project, DocOpConflict> {
        if let Some(expected) = inputs.measured_revision
            && expected != live.revision
        {
            return Err(DocOpConflict::StaleRevision { expected, actual: live.revision });
        }
        if live.id != self.precondition.project_id {
            return Err(DocOpConflict::WrongProject {
                expected: self.precondition.project_id,
                actual: live.id,
            });
        }
        if current_alternative != self.precondition.alternative_id {
            return Err(DocOpConflict::WrongAlternative {
                expected: self.precondition.alternative_id,
                actual: current_alternative,
            });
        }
        if active_run_id != self.precondition.run_id {
            return Err(DocOpConflict::WrongRun {
                expected: self.precondition.run_id,
                actual: active_run_id,
            });
        }
        if require_exact_revision && live.revision != self.precondition.base_revision {
            return Err(DocOpConflict::StaleRevision {
                expected: self.precondition.base_revision,
                actual: live.revision,
            });
        }
        if !self.precondition.required_targets.is_empty() {
            let page = live.page(self.precondition.page_id).map_err(|_| {
                DocOpConflict::MissingLayout {
                    page_id: self.precondition.page_id,
                    layout_id: self.precondition.layout_id,
                }
            })?;
            let size = page.size(self.precondition.layout_id).ok_or(
                DocOpConflict::MissingLayout {
                    page_id: self.precondition.page_id,
                    layout_id: self.precondition.layout_id,
                },
            )?;
            let code = size.code().ok_or(DocOpConflict::MissingLayout {
                page_id: self.precondition.page_id,
                layout_id: self.precondition.layout_id,
            })?;
            let index = code
                .layer_index()
                .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
            for &target in &self.precondition.required_targets {
                if index.get(target).is_none() {
                    return Err(DocOpConflict::MissingTarget(target));
                }
            }
        }

        if self.ops.is_empty() {
            return Ok(live.clone());
        }

        let mut staged = live.clone();
        let mut confirmed_movers = BTreeMap::new();
        for (operation, op) in self.ops.iter().enumerate() {
            match op {
                DocOp::SetLayoutCode { page_id, size_id, code } => {
                    if let Some(orig) = original {
                        let orig_code = orig
                            .page(*page_id)
                            .ok()
                            .and_then(|p| p.size(*size_id))
                            .and_then(|s| s.code());
                        let live_code = live
                            .page(*page_id)
                            .ok()
                            .and_then(|p| p.size(*size_id))
                            .and_then(|s| s.code());
                        if orig_code != live_code {
                            return Err(DocOpConflict::Conflict {
                                target: "Document".into(),
                                summary: "Your edits changed this layout's code while the AI was working.".into(),
                            });
                        }
                    }
                    let mut next_code = code.clone();
                    if !next_code.html.trim().is_empty() {
                        let seed = desegnos_core::deterministic_code_draft_hook_seed(
                            staged.id,
                            *page_id,
                            *size_id,
                            &next_code.html,
                        );
                        let stamped =
                            desegnos_core::ensure_generated_data_d_hooks(&next_code.html, None, seed);
                        if !stamped.assigned_ids.is_empty() {
                            next_code.html = stamped.html;
                        }
                    }
                    staged = staged
                        .apply(
                            staged.revision,
                            Command::SetLayoutCode {
                                page_id: *page_id,
                                size_id: *size_id,
                                code: next_code,
                            },
                        )
                        .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                }
                DocOp::ReorderSiblings {
                    page_id,
                    size_id,
                    parent,
                    base_order,
                    desired_order,
                    moving,
                } => {
                    let live_order = layout_siblings(&staged, *page_id, *size_id, *parent)?;
                    for &moved_id in moving {
                        if !live_order.contains(&moved_id) {
                            return Err(DocOpConflict::MissingTarget(moved_id));
                        }
                    }
                    let scope = (*page_id, *size_id, *parent);
                    let explicit = confirmed_movers.entry(scope).or_insert_with(|| {
                        let original = original?;
                        let initial = layout_siblings(original, *page_id, *size_id, *parent).ok()?;
                        let current = layout_siblings(live, *page_id, *size_id, *parent).ok()?;
                        recorded_movers(inputs.reorders.iter().filter(|edit| {
                            (edit.page_id, edit.size_id, edit.parent) == scope
                        }), &initial, &current)
                    });
                    let base_set: BTreeSet<Uuid> = base_order.iter().copied().collect();
                    let live_set: BTreeSet<Uuid> = live_order.iter().copied().collect();
                    for &m in moving {
                        let base_before: BTreeSet<Uuid> = base_order
                            .iter()
                            .copied()
                            .take_while(|id| *id != m)
                            .filter(|id| live_set.contains(id))
                            .collect();
                        let live_before: BTreeSet<Uuid> = live_order
                            .iter()
                            .copied()
                            .take_while(|id| *id != m)
                            .filter(|id| base_set.contains(id))
                            .collect();
                        if base_before != live_before
                            && explicit.as_ref().is_none_or(|moved| moved.contains(&m))
                        {
                            let desired_before: BTreeSet<Uuid> = desired_order
                                .iter()
                                .copied()
                                .take_while(|id| *id != m)
                                .filter(|id| live_set.contains(id))
                                .collect();
                            if live_before != desired_before {
                                return Err(DocOpConflict::Conflict {
                                    target: format!("Layer {m}"),
                                    summary: "Your edits already moved this layer while the AI was working.".into(),
                                });
                            }
                        }
                    }
                    let composed =
                        compose_sibling_reorder_moving(base_order, &live_order, desired_order, moving);
                    if composed != live_order {
                        let is_source = staged
                            .page(*page_id)
                            .ok()
                            .and_then(|p| p.size(*size_id))
                            .and_then(|s| s.code())
                            .is_some();
                        if is_source {
                            let cmd = Command::ReorderDocumentLayers {
                                orders: vec![DocumentSiblingOrder {
                                    page_id: *page_id,
                                    size_id: *size_id,
                                    parent: *parent,
                                    before: live_order,
                                    after: composed,
                                    moving: moving.clone(),
                                }],
                            };
                            staged = staged
                                .apply(staged.revision, cmd)
                                .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                        }
                    }
                }
                DocOp::PatchCode {
                    page_id,
                    size_id,
                    ops,
                    allowed_elements,
                } => {
                    let page = staged.page(*page_id).map_err(|_| {
                        DocOpConflict::MissingLayout {
                            page_id: *page_id,
                            layout_id: *size_id,
                        }
                    })?;
                    let size = page.size(*size_id).ok_or(DocOpConflict::MissingLayout {
                        page_id: *page_id,
                        layout_id: *size_id,
                    })?;
                    let before_code: PageCode = match size.code() {
                        Some(code) => code.as_ref().clone(),
                        None => desegnos_core::generate_layout_code(&staged, *page_id, *size_id)
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?,
                    };
                    let mut code = before_code.clone();
                    for sub in ops {
                        match sub {
                            CodeSubOp::ReplaceText { part, find, replace } => {
                                let target_str = match part {
                                    CodePart::Html => &mut code.html,
                                    CodePart::Css => &mut code.css,
                                    CodePart::Js => &mut code.js,
                                };
                                apply_code_text_replace(target_str, find, replace, part.label())?;
                            }
                            CodeSubOp::AppendText { part, text } => {
                                if let Some(orig) = original {
                                    fn part_of<'a>(
                                        proj: &'a Project,
                                        page_id: Uuid,
                                        size_id: Uuid,
                                        part: CodePart,
                                    ) -> Option<&'a str> {
                                        proj.page(page_id)
                                            .ok()
                                            .and_then(|p| p.size(size_id))
                                            .and_then(|s| s.code())
                                            .map(|c| match part {
                                                CodePart::Html => c.html.as_str(),
                                                CodePart::Css => c.css.as_str(),
                                                CodePart::Js => c.js.as_str(),
                                            })
                                    }
                                    if part_of(orig, *page_id, *size_id, *part)
                                        != part_of(live, *page_id, *size_id, *part)
                                    {
                                        let allow_css_ast_check = matches!(part, CodePart::Css)
                                            && css_append_is_structurally_disjoint_safe(text);
                                        if !allow_css_ast_check {
                                            return Err(DocOpConflict::Conflict {
                                                target: part.label().into(),
                                                summary: format!(
                                                    "Your edits changed {} while the AI was working.",
                                                    part.label()
                                                ),
                                            });
                                        }
                                    }
                                }
                                let target_str = match part {
                                    CodePart::Html => &mut code.html,
                                    CodePart::Css => &mut code.css,
                                    CodePart::Js => &mut code.js,
                                };
                                append_code_block(target_str, text);
                            }
                            CodeSubOp::PatchManagedCss {
                                selector_id,
                                breakpoint_max_width,
                                declarations,
                                expected_before,
                            } => {
                                let base_id_str = selector_id
                                    .strip_prefix("desegnos:")
                                    .unwrap_or(selector_id)
                                    .split([':', '[', ' '])
                                    .next()
                                    .unwrap_or_default();
                                if let Ok(target_uuid) = Uuid::parse_str(base_id_str)
                                    && !layer_exists_in_layout(&staged, *page_id, *size_id, target_uuid)
                                {
                                    return Err(DocOpConflict::MissingTarget(target_uuid));
                                }
                                let live_decls = desegnos_core::read_managed_css(
                                    &code.css,
                                    selector_id,
                                    *breakpoint_max_width,
                                );
                                for (prop, expected_val) in expected_before {
                                    let live_val = live_decls.get(prop);
                                    let converged = declarations.get(prop)
                                        .is_some_and(|value| live_val == value.as_ref());
                                    if live_val != expected_val.as_ref() && !converged {
                                        return Err(DocOpConflict::Conflict {
                                            target: "styles.css".into(),
                                            summary: format!(
                                                "Your edits changed {prop} on {selector_id} while the AI was working."
                                            ),
                                        });
                                    }
                                }
                                let mut changes = declarations.clone();
                                changes.retain(|prop, value| live_decls.get(prop) != value.as_ref());
                                if !changes.is_empty() {
                                    code.css = desegnos_core::patch_managed_css(
                                        &code.css,
                                        selector_id,
                                        *breakpoint_max_width,
                                        &changes,
                                    );
                                }
                            }
                            CodeSubOp::InsertHtmlElement {
                                output,
                                parent_id,
                                element_id,
                                tag,
                                text,
                                rect,
                                freeform,
                            } => {
                                if let Some(pid) = parent_id.as_deref()
                                    && let Ok(parent_uuid) = Uuid::parse_str(pid)
                                    && !layer_exists_in_layout(&staged, *page_id, *size_id, parent_uuid)
                                {
                                    return Err(DocOpConflict::MissingTarget(parent_uuid));
                                }
                                desegnos_core::insert_code_element(
                                    &mut code,
                                    *output,
                                    parent_id.as_deref(),
                                    element_id,
                                    tag,
                                    text,
                                    *rect,
                                )
                                .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                                if *freeform {
                                    let decls = desegnos_core::layout_mode_switch_patch(
                                        desegnos_core::CodeLayoutMode::Freeform,
                                        *rect,
                                    );
                                    code.css = desegnos_core::patch_managed_css(
                                        &code.css,
                                        element_id,
                                        None,
                                        &decls,
                                    );
                                }
                            }
                            CodeSubOp::ReplaceFullPart {
                                part,
                                expected_base,
                                replacement,
                            } => {
                                let target_str = match part {
                                    CodePart::Html => &mut code.html,
                                    CodePart::Css => &mut code.css,
                                    CodePart::Js => &mut code.js,
                                };
                                if target_str != expected_base {
                                    return Err(DocOpConflict::Conflict {
                                        target: part.label().into(),
                                        summary: format!(
                                            "Your edits changed {} while the AI was rewriting it.",
                                            part.label()
                                        ),
                                    });
                                }
                                *target_str = replacement.clone();
                            }
                            CodeSubOp::EnsureDataDHooks {
                                seed,
                                allowed_elements,
                            } => {
                                let stamped = desegnos_core::ensure_generated_data_d_hooks(
                                    &code.html,
                                    allowed_elements.as_ref(),
                                    *seed,
                                );
                                code.html = stamped.html;
                            }
                            CodeSubOp::NormalizeSidebarCode {
                                touched_ids,
                                allowed_steps,
                            } => {
                                let report = desegnos_core::normalize_ai_code_for_sidebar_with_verifier(
                                    &code,
                                    &staged.styles,
                                    f64::from(size.width),
                                    Some(touched_ids),
                                    allowed_steps.as_ref(),
                                    |_, _, _| true,
                                );
                                code = report.code;
                            }
                        }
                    }
                    if code != before_code {
                        if let Some(orig) = original {
                            let orig_code: PageCode = match orig
                                .page(*page_id)
                                .ok()
                                .and_then(|p| p.size(*size_id))
                                .and_then(|s| s.code())
                            {
                                Some(c) => c.as_ref().clone(),
                                None => desegnos_core::generate_layout_code(orig, *page_id, *size_id)
                                    .unwrap_or_else(|_| before_code.clone()),
                            };
                            let live_code: PageCode = match live
                                .page(*page_id)
                                .ok()
                                .and_then(|p| p.size(*size_id))
                                .and_then(|s| s.code())
                            {
                                Some(c) => c.as_ref().clone(),
                                None => desegnos_core::generate_layout_code(live, *page_id, *size_id)
                                    .unwrap_or_else(|_| before_code.clone()),
                            };
                            verify_patch_code_disjoint_from_concurrent_edits(
                                orig,
                                live,
                                *page_id,
                                *size_id,
                                &orig_code,
                                &live_code,
                                &code,
                                ops,
                                f64::from(size.width),
                            )?;
                        }
                        if let Some(allowed) = allowed_elements {
                            desegnos_core::validate_element_scope_code_patch(
                                &before_code,
                                &code,
                                allowed,
                            )
                            .map_err(DocOpConflict::CoreError)?;
                        }
                        staged = staged
                            .apply(
                                staged.revision,
                                Command::SetLayoutCode {
                                    page_id: *page_id,
                                    size_id: *size_id,
                                    code,
                                },
                            )
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                    }
                }
                DocOp::UpdateLayer {
                    page_id,
                    size_id,
                    id,
                    convert,
                    patch,
                    expected,
                    expected_image_source,
                    expected_source,
                    geometry_axes,
                    requested_style_after,
                    pictures,
                    extra_code,
                } => {
                    if !layer_exists_in_layout(&staged, *page_id, *size_id, *id) {
                        return Err(DocOpConflict::MissingTarget(*id));
                    }
                    let mut live_el = desegnos_core::document_layer_projection(&staged, *page_id, *size_id, *id)
                        .ok().or_else(|| staged.element_with_size(*id).filter(|(p,s,_)| (p.id,s.id)==(*page_id,*size_id)).map(|(_, _, layer)| layer.clone()))
                        .ok_or(DocOpConflict::MissingTarget(*id))?;
                    let containers = if requested_style_after.is_some()
                        && let Some(layout) = staged.page(*page_id).ok().and_then(|p| p.size(*size_id))
                        && let Some(code) = layout.code().filter(|code| code.has_container_queries())
                    {
                        let measured = if live.revision == self.precondition.base_revision {
                            patch.document_style_containers.as_ref()
                        } else {
                            inputs.containers.get(&operation)
                        }.ok_or(DocOpConflict::MeasureContainers {
                            operation, page: *page_id, size: *size_id, id: *id,
                        })?;
                        live_el.style = desegnos_core::CascadeLens::from_shared(code, f64::from(layout.width))
                            .with_container_geometry(measured).element_style(*id, &live_el.style);
                        Some(measured)
                    } else {
                        None
                    };
                    let mut effective_patch = patch.clone();
                    effective_patch.document_style_containers = None;
                    if let Some(after) = &patch.name {
                        validate_field(*id, "name", &expected.name, &live_el.name, after)?;
                    }
                    if let Some(after) = &patch.text {
                        validate_field(*id, "text", &expected.text, &live_el.text, after)?;
                    }
                    if let Some(after) = patch.visible {
                        validate_field(*id, "visibility", &expected.visible, &live_el.visible, &after)?;
                    }
                    if let Some(after) = patch.image {
                        validate_field(*id, "image", &expected.image, &live_el.image, &after)?;
                        if live_el.image != after {
                            let source = staged.page(*page_id).ok().and_then(|page| page.size(*size_id))
                                .and_then(|layout| layout.code()).and_then(|code| code.layer_index().ok())
                                .and_then(|index| index.get(*id).and_then(|layer| layer.image_source.clone()));
                            validate_field(*id, "image source", expected_image_source, &source, expected_image_source)?;
                        }
                    }
                    if let Some(after) = &patch.url {
                        validate_field(*id, "link", &expected.url, &live_el.url, after)?;
                    }
                    if let Some(Command::ConvertLayoutLayer { kind, .. }) = convert {
                        validate_field(*id, "layer type", &expected.kind, &live_el.kind, kind)?;
                        if live_el.kind != *kind {
                            validate_field(*id, "text", &expected.text, &live_el.text, patch.text.as_ref().unwrap_or(&expected.text))?;
                            validate_field(*id, "link", &expected.url, &live_el.url, &expected.url)?;
                            validate_field(*id, "image", &expected.image, &live_el.image, &patch.image.unwrap_or(expected.image))?;
                        }
                    }
                    if let Some(expected_source) = expected_source {
                        let source = staged.page(*page_id).ok().and_then(|page| page.size(*size_id))
                            .and_then(|layout| layout.code()).map(|code| code.as_ref());
                        validate_field(*id, "conversion source", &Some(expected_source), &source, &extra_code.as_ref())?;
                    }
                    if let Some(after) = patch.rect {
                        let current = if let Some(before) = patch.document_before {
                            if live.revision == self.precondition.base_revision {
                                before
                            } else {
                                inputs.geometry.get(&operation).copied().ok_or(
                                    DocOpConflict::MeasureGeometry { operation, page: *page_id, size: *size_id, id: *id },
                                )?
                            }
                        } else {
                            live_el.rect
                        };
                        let merged = replay_rect(*id, expected.rect, current, after, *geometry_axes)?;
                        effective_patch.rect = (merged != current).then_some(merged);
                        effective_patch.document_before = patch.document_before.map(|_| current);
                    }
                    if let (Some(after), None) = (&patch.style, requested_style_after) {
                        validate_field(*id, "style", &expected.style, &live_el.style, after)?;
                    }
                    let changes_kind = convert.as_ref().is_some_and(|cmd| {
                        !matches!(cmd, Command::ConvertLayoutLayer { kind, .. } if *kind == live_el.kind)
                    });
                    if !changes_kind {
                        if effective_patch.name.as_ref() == Some(&live_el.name) {
                            effective_patch.name = None;
                        }
                        if effective_patch.text.as_ref() == Some(&live_el.text) {
                            effective_patch.text = None;
                        }
                        if effective_patch.visible == Some(live_el.visible) {
                            effective_patch.visible = None;
                        }
                        if effective_patch.image == Some(live_el.image) {
                            effective_patch.image = None;
                        }
                        if effective_patch.url.as_ref() == Some(&live_el.url) {
                            effective_patch.url = None;
                        }
                        if effective_patch.style.as_ref() == Some(&live_el.style) {
                            effective_patch.style = None;
                        }
                    }
                    ensure_pictures(&mut staged, pictures);
                    if let Some(cmd) = convert && changes_kind {
                        staged = staged
                            .apply(staged.revision, cmd.clone())
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                    }
                    if let Some(requested_after) = requested_style_after {
                        let expected_css = desegnos_core::sidebar_style(expected);
                        let live_css_props = desegnos_core::sidebar_style(&live_el);
                        let mut changes = requested_after.clone();
                        for (prop, value) in requested_after {
                            validate_field(*id, prop, &expected_css.get(prop), &live_css_props.get(prop), &value.as_ref())?;
                            if live_css_props.get(prop) == value.as_ref() {
                                changes.remove(prop);
                            }
                        }
                        effective_patch.style = None;
                        if !changes.is_empty() {
                            let layout_width = staged
                                .page(*page_id)
                                .ok()
                                .and_then(|p| p.size(*size_id))
                                .map(|sz| f64::from(sz.width))
                                .unwrap_or(1440.0);
                            let mut code = staged
                                .page(*page_id)
                                .ok()
                                .and_then(|p| p.size(*size_id))
                                .and_then(|s| s.code())
                                .map(|c| c.as_ref().clone())
                                .ok_or(DocOpConflict::MissingLayout {
                                    page_id: *page_id,
                                    layout_id: *size_id,
                                })?;
                            desegnos_core::CascadeWriter::apply_inspector_declarations_with_geometry(
                                &mut code,
                                *id,
                                layout_width,
                                changes,
                                containers,
                            )
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                            staged = staged
                                .apply(
                                    staged.revision,
                                    Command::SetLayoutCode {
                                        page_id: *page_id,
                                        size_id: *size_id,
                                        code,
                                    },
                                )
                                .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                        }
                    }
                    let has_non_style = effective_patch.name.is_some()
                        || effective_patch.text.is_some()
                        || effective_patch.visible.is_some()
                        || effective_patch.image.is_some()
                        || effective_patch.rect.is_some()
                        || effective_patch.style.is_some()
                        || effective_patch.url.is_some();
                    if has_non_style {
                        staged = staged
                            .apply(
                                staged.revision,
                                Command::UpdateElements {
                                    page_id: *page_id,
                                    patches: vec![effective_patch],
                                },
                            )
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                    }
                    if let Some(code) = extra_code
                        && staged.page(*page_id).ok().and_then(|page| page.size(*size_id))
                            .and_then(|layout| layout.code()).map(|current| current.as_ref()) != Some(code)
                    {
                        staged = staged
                            .apply(
                                staged.revision,
                                Command::SetLayoutCode {
                                    page_id: *page_id,
                                    size_id: *size_id,
                                    code: code.clone(),
                                },
                            )
                            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                    }
                }
                DocOp::AddLayer {
                    page_id,
                    size_id,
                    parent_id,
                    anchor_before,
                    fallback_index,
                    element,
                    pictures,
                } => {
                    let live_siblings = layout_siblings(&staged, *page_id, *size_id, *parent_id)?;
                    let index = match anchor_before {
                        None => {
                            if *fallback_index == 0 {
                                0
                            } else {
                                (*fallback_index).min(live_siblings.len())
                            }
                        }
                        Some(anchor) => live_siblings
                            .iter()
                            .position(|id| id == anchor)
                            .map(|pos| pos + 1)
                            .unwrap_or_else(|| (*fallback_index).min(live_siblings.len())),
                    };
                    ensure_pictures(&mut staged, pictures);
                    staged = staged
                        .apply(
                            staged.revision,
                            Command::InsertElements {
                                page_id: *page_id,
                                parent_id: *parent_id,
                                size_id: Some(*size_id),
                                index,
                                elements: vec![element.clone()],
                                picture_data_uri: None,
                            },
                        )
                        .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                }
                DocOp::RemoveLayer {
                    page_id,
                    size_id,
                    id,
                    expected_fingerprint,
                } => {
                    if !layer_exists_in_layout(&staged, *page_id, *size_id, *id) {
                        return Err(DocOpConflict::MissingTarget(*id));
                    }
                    if let Some(expected) = expected_fingerprint
                        && layer_fingerprint(&staged, *page_id, *size_id, *id).as_ref() != Some(expected)
                    {
                        return Err(DocOpConflict::Conflict {
                            target: format!("Layer {id}"),
                            summary: "Your edits modified this layer while the AI planned to remove it.".into(),
                        });
                    }
                    let is_source = staged
                        .page(*page_id)
                        .ok()
                        .and_then(|p| p.size(*size_id))
                        .and_then(|s| s.code())
                        .is_some();
                    let cmd = if is_source {
                        Command::RemoveDocumentLayers {
                            page_id: *page_id,
                            size_id: *size_id,
                            ids: vec![*id],
                        }
                    } else {
                        Command::RemoveElements {
                            page_id: *page_id,
                            ids: vec![*id],
                        }
                    };
                    staged = staged
                        .apply(staged.revision, cmd)
                        .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                }
                DocOp::ApplyCommand { command } => {
                    staged = staged
                        .apply(staged.revision, command.clone())
                        .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
                }
                DocOp::ImportPicture { id, picture } => {
                    if !staged.pictures.contains_key(id) {
                        staged.pictures.insert(*id, picture.clone());
                        staged.staged_picture_ids.insert(*id);
                    }
                }
            }
        }
        Ok(staged)
    }

    pub fn dry_run_and_apply_with_checkpoint(
        &self,
        session: &mut Session,
        current_alternative: Option<Uuid>,
        active_run_id: Uuid,
        require_exact_revision: bool,
        checkpoint: &dyn Fn(&Project, &str) -> Result<(), Error>,
    ) -> Result<u64, DocOpConflict> {
        let before = session.project().revision;
        let next = self.dry_run(
            session.project(),
            current_alternative,
            active_run_id,
            require_exact_revision,
        )?;
        if &next == session.project() {
            return Ok(before);
        }
        session
            .commit_external_edit_with_checkpoint(before, next, "AI inline edit", checkpoint)
            .map_err(|e| DocOpConflict::CoreError(e.to_string()))?;
        Ok(session.project().revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, Viewport};

    fn test_project_with_code(html: &str, css: &str) -> (Session, Uuid, Uuid) {
        let mut project =
            Project::new("DocOps".into(), Viewport { width: 1280, height: 720 }, Appearance::Light)
                .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        project = project
            .apply(
                project.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: html.into(),
                        css: css.into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        (Session::new(project).unwrap(), page_id, size_id)
    }

    fn noop_checkpoint(_: &Project, _: &str) -> Result<(), Error> {
        Ok(())
    }

    #[test]
    fn compose_sibling_reorder_preserves_contiguous_user_insertions_front_and_middle() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let u = Uuid::new_v4();
        let v = Uuid::new_v4();
        let w = Uuid::new_v4();

        assert_eq!(
            compose_sibling_reorder(&[a, b, c], &[a, u, v, b, c], &[b, a, c]),
            vec![b, a, u, v, c]
        );
        assert_eq!(
            compose_sibling_reorder(&[a, b, c], &[w, a, b, c], &[b, a, c]),
            vec![w, b, a, c]
        );
        let d = Uuid::new_v4();
        assert_eq!(
            compose_sibling_reorder_moving(&[a, b, c, d], &[a, b, d, c], &[b, a, c, d], &[b]),
            vec![b, a, d, c]
        );
    }

    #[test]
    fn geometry_replay_rejects_an_overlapping_axis_and_keeps_disjoint_live_axes() {
        let id = Uuid::new_v4();
        let before = Rect { x: 40., y: 60., width: 120., height: 30. };
        let requested = Rect { x: 110., ..before };
        assert!(replay_rect(id, before, Rect { x: 70., ..before }, requested, None).is_err());
        let other_axis = Rect { y: 100., ..before };
        assert_eq!(replay_rect(id, before, other_axis, requested, None).unwrap(),
            Rect { x: 110., y: 100., ..before });
        assert_eq!(replay_rect(id, before, requested, requested, None).unwrap(), requested);
    }

    #[test]
    fn explicit_same_geometry_axis_is_an_intent_not_a_wildcard() {
        let id = Uuid::new_v4();
        let before = Rect { x:40., y:60., width:120., height:30. };
        let only_x = Some([true,false,false,false]);
        assert!(matches!(replay_rect(id, before, Rect { x:70., ..before }, before, only_x),
            Err(DocOpConflict::Conflict { .. })));
        let independent = Rect { y:100., width:160., ..before };
        assert_eq!(replay_rect(id,before,independent,before,only_x).unwrap(), independent);
        assert_eq!(replay_rect(id,before,before,before,only_x).unwrap(), before);
    }

    #[test]
    fn convergent_update_fields_do_not_create_a_checkpoint_and_disjoint_edits_still_apply() {
        let id = Uuid::new_v4();
        let html = format!(r#"<p data-d="{id}" data-d-kind="text" data-d-name="Before">Before</p>"#);
        let css = format!(r#"[data-d="{id}"] {{ background-color:#ff0000; opacity:1; }}"#);
        let (original_session, page_id, size_id) = test_project_with_code(&html, &css);
        let original = original_session.project();
        let expected = desegnos_core::document_layer_projection(original, page_id, size_id, id).unwrap();
        let run_id = Uuid::new_v4();
        let patch_batch = |patch: ElementPatch, requested_style_after| DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: original.id, alternative_id: None, page_id, layout_id: size_id,
                base_revision: original.revision, run_id, required_targets: vec![id],
            },
            ops: vec![DocOp::UpdateLayer {
                page_id, size_id, id, convert: None, patch,
                expected: Box::new(expected.clone()), expected_image_source: None,
                expected_source: None, geometry_axes: None, requested_style_after, pictures: vec![], extra_code: None,
            }],
        };
        let update = |project: &Project, patch| project.apply(project.revision,
            Command::UpdateElements { page_id, patches: vec![patch] }).unwrap();
        let fill_patch = |project: &Project, colour: &str| project.apply(
            project.revision,
            Command::PatchLayoutCss {
                page_id, size_id, selector_id: id.to_string(),
                breakpoint_max_width: None,
                declarations: BTreeMap::from([("background-color".into(), Some(colour.into()))]),
            },
        ).unwrap();
        let patches = [
            ElementPatch { id, size_id: Some(size_id), text: Some("Agreed".into()), ..Default::default() },
            ElementPatch { id, size_id: Some(size_id), name: Some(Some("Agreed".into())), ..Default::default() },
            ElementPatch { id, size_id: Some(size_id), visible: Some(false), ..Default::default() },
        ];
        let assert_no_edit = |batch: DocOpBatch, live: Project| {
            let mut session = Session::new(live.clone()).unwrap();
            let rev = batch.dry_run_and_apply_with_checkpoint(&mut session, None, run_id, false,
                &|_, _| panic!("Convergent replay must not create a checkpoint")).unwrap();
            assert_eq!(rev, live.revision);
            assert_eq!(session.project(), &live);
        };
        for patch in patches {
            assert_no_edit(patch_batch(patch.clone(), None), update(original, patch));
        }
        let mut after = expected.clone();
        after.style.fill = Some("#0000ff".into());
        let style_delta = BTreeMap::from([("background-color".to_owned(),
            desegnos_core::sidebar_style(&after).get("background-color").cloned())]);
        assert_no_edit(
            patch_batch(ElementPatch { id, size_id: Some(size_id), style: Some(after.style), ..Default::default() },
                Some(style_delta)),
            fill_patch(original, "#0000ff"),
        );

        let live = update(original, ElementPatch { id, size_id: Some(size_id),
            name: Some(Some("Agreed name".into())), ..Default::default() });
        let mut session = Session::new(live.clone()).unwrap();
        let batch = patch_batch(ElementPatch { id, size_id: Some(size_id),
            name: Some(Some("Agreed name".into())), text: Some("AI text".into()), ..Default::default() }, None);
        let checkpoint_count = std::sync::atomic::AtomicUsize::new(0);
        batch.dry_run_and_apply_with_checkpoint(&mut session, None, run_id, false, &|_, _| {
            checkpoint_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }).unwrap();
        assert_eq!(checkpoint_count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let layer = desegnos_core::document_layer_projection(session.project(), page_id, size_id, id).unwrap();
        assert_eq!(layer.name.as_deref(), Some("Agreed name"));
        assert_eq!(layer.text, "AI text");
        session.undo().unwrap();
        assert_eq!(session.project().pages, live.pages);

        let conflict = patch_batch(ElementPatch { id, size_id: Some(size_id),
            name: Some(Some("Different name".into())), ..Default::default() }, None);
        assert!(matches!(conflict.dry_run(&live, None, run_id, false), Err(DocOpConflict::Conflict { .. })));
    }

    #[test]
    fn managed_css_replay_accepts_converged_values_without_an_extra_write() {
        let id = Uuid::new_v4();
        let html = format!(r#"<div data-d="{id}">A</div>"#);
        let css = format!(r#"[data-d="{id}"] {{ color:red; opacity:1; }}"#);
        let (original_session, page_id, size_id) = test_project_with_code(&html, &css);
        let original = original_session.project();
        let run_id = Uuid::new_v4();
        let write = |project: &Project, declarations| project.apply(project.revision, Command::PatchLayoutCss {
            page_id, size_id, selector_id: id.to_string(), breakpoint_max_width: None,
            declarations,
        }).unwrap();
        let live = write(original, BTreeMap::from([
            ("color".into(), Some("blue".into())), ("opacity".into(), Some("0.5".into())),
        ]));
        let make_batch = |declarations, expected_before| DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: original.id, alternative_id: None, page_id, layout_id: size_id,
                base_revision: original.revision, run_id, required_targets: vec![id],
            },
            ops: vec![DocOp::PatchCode { page_id, size_id, allowed_elements: None,
                ops: vec![CodeSubOp::PatchManagedCss { selector_id: id.to_string(),
                    breakpoint_max_width: None, declarations, expected_before }] }],
        };
        let same = make_batch(BTreeMap::from([("color".into(), Some("blue".into()))]),
            BTreeMap::from([("color".into(), Some("red".into()))]));
        assert_eq!(same.dry_run(&live, None, run_id, false).unwrap(), live);
        let conflict = make_batch(BTreeMap::from([("color".into(), Some("orange".into()))]),
            BTreeMap::from([("color".into(), Some("red".into()))]));
        assert!(matches!(conflict.dry_run(&live, None, run_id, false), Err(DocOpConflict::Conflict { .. })));
        let mixed = make_batch(BTreeMap::from([
            ("color".into(), Some("blue".into())), ("border-radius".into(), Some("10px".into())),
        ]), BTreeMap::from([("color".into(), Some("red".into())), ("border-radius".into(), None)]));
        let next = mixed.dry_run(&live, None, run_id, false).unwrap();
        let code = next.page(page_id).unwrap().size(size_id).unwrap().code().unwrap();
        let values = desegnos_core::read_managed_css(&code.css, &id.to_string(), None);
        assert_eq!(values.get("color").map(String::as_str), Some("blue"));
        assert_eq!(values.get("opacity").map(String::as_str), Some("0.5"));
        assert_eq!(values.get("border-radius").map(String::as_str), Some("10px"));
    }

    #[test]
    fn later_ai_reorders_use_the_original_editor_move_ownership() {
        let [a, b, c, d, e] = std::array::from_fn(|_| Uuid::new_v4());
        let html = [a, b, c, d, e].iter().map(|id| format!(r#"<div data-d="{id}"></div>"#))
            .collect::<String>();
        let (session, page_id, size_id) = test_project_with_code(&html, "");
        let original = session.project();
        let order = DocumentSiblingOrder {
            page_id, size_id, parent: None, before: vec![a, b, c, d, e],
            after: vec![b, c, d, a, e], moving: vec![a],
        };
        let live = original.apply(original.revision, Command::ReorderDocumentLayers {
            orders: vec![order.clone()],
        }).unwrap();
        let run_id = Uuid::new_v4();
        let op = |base_order, desired_order, id| DocOp::ReorderSiblings {
            page_id, size_id, parent: None, base_order, desired_order, moving: vec![id],
        };
        let batch = DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: original.id, alternative_id: None, page_id, layout_id: size_id,
                base_revision: original.revision, run_id, required_targets: vec![],
            },
            ops: vec![
                op(vec![a, b, c, d, e], vec![b, a, c, d, e], b),
                op(vec![b, a, c, d, e], vec![b, a, c, e, d], d),
            ],
        };
        let result = batch.dry_run_with_inputs(&live, None, run_id, false, Some(original),
            &ReplayInputs { reorders: vec![order], ..Default::default() })
            .unwrap();
        assert_eq!(layout_siblings(&result, page_id, size_id, None).unwrap(), vec![b, c, a, e, d]);
    }

    #[test]
    fn reorder_composes_identically_on_multiline_minified_and_nested_groups_with_one_undo() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let u = Uuid::new_v4();
        let v = Uuid::new_v4();
        let group = Uuid::new_v4();

        for (name, live_html, parent, base_order, desired_order, expected_order) in [
            (
                "multiline root",
                format!(
                    "<div data-d=\"{a}\">A</div>\n<div data-d=\"{u}\">U</div>\n<div data-d=\"{v}\">V</div>\n<div data-d=\"{b}\">B</div>\n<div data-d=\"{c}\">C</div>"
                ),
                None,
                vec![a, b, c],
                vec![b, a, c],
                vec![b, a, u, v, c],
            ),
            (
                "minified root",
                format!(
                    "<div data-d=\"{a}\">A</div><div data-d=\"{u}\">U</div><div data-d=\"{v}\">V</div><div data-d=\"{b}\">B</div><div data-d=\"{c}\">C</div>"
                ),
                None,
                vec![a, b, c],
                vec![b, a, c],
                vec![b, a, u, v, c],
            ),
            (
                "nested group",
                format!(
                    "<section data-d=\"{group}\"><div data-d=\"{a}\">A</div><div data-d=\"{u}\">U</div><div data-d=\"{b}\">B</div><div data-d=\"{c}\">C</div></section>"
                ),
                Some(group),
                vec![a, b, c],
                vec![b, a, c],
                vec![b, a, u, c],
            ),
        ] {
            let (mut session, page_id, size_id) = test_project_with_code(&live_html, "");
            let before_rev = session.project().revision;
            let run_id = Uuid::new_v4();
            let batch = DocOpBatch {
                precondition: DocOpPrecondition {
                    project_id: session.project().id,
                    alternative_id: None,
                    page_id,
                    layout_id: size_id,
                    base_revision: before_rev,
                    run_id,
                    required_targets: vec![a, b, c],
                },
                ops: vec![DocOp::ReorderSiblings {
                    page_id,
                    size_id,
                    parent,
                    base_order,
                    desired_order,
                    moving: vec![b],
                }],
            };
            let checkpoints = std::sync::atomic::AtomicUsize::new(0);
            batch
                .dry_run_and_apply_with_checkpoint(&mut session, None, run_id, false, &|_, label| {
                    assert_eq!(label, "AI inline edit");
                    checkpoints.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .expect(name);
            assert_eq!(
                checkpoints.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "{name}: must write 1 durable checkpoint"
            );
            assert_eq!(
                layout_siblings(session.project(), page_id, size_id, parent).unwrap(),
                expected_order,
                "{name}: composed sibling order mismatch"
            );
            session.undo().unwrap();
            assert_eq!(
                session.project().page(page_id).unwrap().size(size_id).unwrap().code().unwrap().html,
                live_html,
                "{name}: one Undo must restore exact live HTML"
            );
        }
    }

    #[test]
    fn patch_code_conflicts_reject_atomically_with_zero_writes_and_unchanged_history() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let html = format!(r#"<div data-d="{a}">A</div><div data-d="{b}">B</div>"#);
        let live_css = format!(r#"[data-d="{a}"] {{ color: orange; }} [data-d="{b}"] {{ color: green; }}"#);
        let (mut session, page_id, size_id) = test_project_with_code(&html, &live_css);
        let before_rev = session.project().revision;
        let run_id = Uuid::new_v4();

        let batch = DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: session.project().id,
                alternative_id: None,
                page_id,
                layout_id: size_id,
                base_revision: before_rev,
                run_id,
                required_targets: vec![a, b],
            },
            ops: vec![DocOp::PatchCode {
                page_id,
                size_id,
                ops: vec![
                    CodeSubOp::ReplaceText {
                        part: CodePart::Css,
                        find: "color: green;".into(),
                        replace: "color: purple;".into(),
                    },
                    CodeSubOp::ReplaceText {
                        part: CodePart::Css,
                        find: "color: red;".into(),
                        replace: "color: blue;".into(),
                    },
                ],
                allowed_elements: None,
            }],
        };

        let err = batch
            .dry_run_and_apply_with_checkpoint(&mut session, None, run_id, false, &noop_checkpoint)
            .unwrap_err();
        assert!(matches!(err, DocOpConflict::Conflict { .. }));
        assert_eq!(session.project().revision, before_rev, "history must not advance");
        assert_eq!(
            session.project().page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css,
            live_css,
            "B must remain green when A conflicts"
        );
    }

    #[test]
    fn preconditions_enforce_project_alternative_run_revision_and_targets() {
        let a = Uuid::new_v4();
        let (mut session, page_id, size_id) =
            test_project_with_code(&format!(r#"<div data-d="{a}">A</div>"#), "");
        let run_id = Uuid::new_v4();
        let base_rev = session.project().revision;
        let batch = DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: session.project().id,
                alternative_id: Some(Uuid::new_v4()),
                page_id,
                layout_id: size_id,
                base_revision: base_rev,
                run_id,
                required_targets: vec![a],
            },
            ops: vec![],
        };
        assert!(matches!(
            batch.dry_run_and_apply_with_checkpoint(
                &mut session,
                batch.precondition.alternative_id,
                Uuid::new_v4(),
                true,
                &noop_checkpoint,
            ),
            Err(DocOpConflict::WrongRun { .. })
        ));
        assert!(matches!(
            batch.dry_run_and_apply_with_checkpoint(
                &mut session,
                None,
                run_id,
                true,
                &noop_checkpoint,
            ),
            Err(DocOpConflict::WrongAlternative { .. })
        ));
        let mut stale = batch.clone();
        stale.precondition.base_revision = base_rev + 1;
        assert!(matches!(
            stale.dry_run_and_apply_with_checkpoint(
                &mut session,
                stale.precondition.alternative_id,
                run_id,
                true,
                &noop_checkpoint,
            ),
            Err(DocOpConflict::StaleRevision { .. })
        ));
        let mut missing = batch;
        missing.precondition.required_targets = vec![Uuid::new_v4()];
        assert!(matches!(
            missing.dry_run_and_apply_with_checkpoint(
                &mut session,
                missing.precondition.alternative_id,
                run_id,
                true,
                &noop_checkpoint,
            ),
            Err(DocOpConflict::MissingTarget(_))
        ));
    }

    #[test]
    fn des363_multi_step_patch_code_does_not_self_conflict_and_still_catches_real_user_conflict() {
        let box_id = Uuid::new_v4();
        let mut proj = Project::new(
            "DES-363".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Dark,
        )
        .unwrap();
        let page_id = proj.pages[0].id;
        let size_id = proj.pages[0].sizes[0].id;
        let old_css = ".desegnos-page { height: 900px; }\n.hero { height: 100px; }\n";
        let new_css = ".desegnos-page { height: 5400px; }\n.hero { height: 200px; }\n";
        let html = format!(
            r#"<div class="desegnos-viewport"><main class="desegnos-page" data-desegnos-id="{box_id}"><div class="hero" data-d="{box_id}" data-desegnos-id="{box_id}">Hi</div></main></div>"#
        );
        proj = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: html.clone(),
                        css: old_css.to_owned(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let original = proj.clone();
        let run_id = Uuid::new_v4();
        let batch = DocOpBatch {
            precondition: DocOpPrecondition {
                project_id: proj.id,
                alternative_id: None,
                page_id,
                layout_id: size_id,
                base_revision: original.revision,
                run_id,
                required_targets: vec![],
            },
            ops: vec![
                DocOp::PatchCode {
                    page_id,
                    size_id,
                    ops: vec![CodeSubOp::AppendText {
                        part: CodePart::Css,
                        text: new_css.to_owned(),
                    }],
                    allowed_elements: None,
                },
                DocOp::PatchCode {
                    page_id,
                    size_id,
                    ops: vec![CodeSubOp::ReplaceText {
                        part: CodePart::Css,
                        find: old_css.to_owned(),
                        replace: String::new(),
                    }],
                    allowed_elements: None,
                },
            ],
        };
        let merged = batch
            .dry_run_with_inputs(&proj, None, run_id, false, Some(&original), &ReplayInputs::default())
            .expect("multi-step AI PatchCode must not self-conflict when user made no edits");
        let merged_css = &merged.page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css;
        assert!(merged_css.contains("height: 5400px;"));
        assert!(!merged_css.contains("height: 900px;"));

        let user_edited = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html,
                        css: ".desegnos-page { height: 900px; }\n.hero { height: 350px; }\n".into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let conflict = batch.dry_run_with_inputs(
            &user_edited,
            None,
            run_id,
            false,
            Some(&original),
            &ReplayInputs::default(),
        );
        assert!(
            matches!(conflict, Err(DocOpConflict::Conflict { .. })),
            "genuine concurrent user edit must still conflict: {conflict:?}"
        );
    }

    #[test]
    fn des363_disjoint_css_append_merges_and_overlapping_or_token_or_opaque_append_conflicts() {
        let alpha_id = Uuid::new_v4();
        let beta_id = Uuid::new_v4();
        let mut proj = Project::new(
            "DES-363 Append".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Dark,
        )
        .unwrap();
        let page_id = proj.pages[0].id;
        let size_id = proj.pages[0].sizes[0].id;
        let html = format!(
            r#"<main><div class="alpha" data-d="{alpha_id}">A</div><div class="beta" data-d="{beta_id}">B</div></main>"#
        );
        let init_css = ":root { --tone: #111111; }\n.alpha { height: 60px; color: #123456; }\n.beta { width: 40px; color: #223344; }\n";
        proj = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: html.clone(),
                        css: init_css.into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let original = proj.clone();
        let user_beta_live = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: html.clone(),
                        css: init_css.replace("width: 40px;", "width: 91px;"),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let run_id = Uuid::new_v4();
        let pre = DocOpPrecondition {
            project_id: proj.id,
            alternative_id: None,
            page_id,
            layout_id: size_id,
            base_revision: original.revision,
            run_id,
            required_targets: vec![],
        };

        let append_only = DocOpBatch {
            precondition: pre.clone(),
            ops: vec![DocOp::PatchCode {
                page_id,
                size_id,
                ops: vec![CodeSubOp::AppendText {
                    part: CodePart::Css,
                    text: ".alpha { background: #334455; }".into(),
                }],
                allowed_elements: None,
            }],
        };
        let merged_append = append_only
            .dry_run_with_inputs(&user_beta_live, None, run_id, false, Some(&original), &ReplayInputs::default())
            .expect("disjoint CSS append must merge cleanly");
        let css1 = &merged_append.page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css;
        assert!(css1.contains("width: 91px;"));
        assert!(css1.contains("background: #334455;"));

        let replace_then_append = DocOpBatch {
            precondition: pre.clone(),
            ops: vec![
                DocOp::PatchCode {
                    page_id,
                    size_id,
                    ops: vec![CodeSubOp::ReplaceText {
                        part: CodePart::Css,
                        find: ".alpha { height: 60px;".into(),
                        replace: ".alpha { height: 85px;".into(),
                    }],
                    allowed_elements: None,
                },
                DocOp::PatchCode {
                    page_id,
                    size_id,
                    ops: vec![CodeSubOp::AppendText {
                        part: CodePart::Css,
                        text: ".alpha { background: #334455; }".into(),
                    }],
                    allowed_elements: None,
                },
            ],
        };
        let merged_combo = replace_then_append
            .dry_run_with_inputs(&user_beta_live, None, run_id, false, Some(&original), &ReplayInputs::default())
            .expect("disjoint replace + append must merge cleanly");
        let css2 = &merged_combo.page(page_id).unwrap().size(size_id).unwrap().code().unwrap().css;
        assert!(css2.contains("width: 91px;"));
        assert!(css2.contains("height: 85px;"));
        assert!(css2.contains("background: #334455;"));

        let user_overlap = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: html.clone(),
                        css: init_css.replace(".alpha { height: 60px; color: #123456; }", ".alpha { height: 60px; color: #123456; background-color: #998877; }"),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        assert!(matches!(
            append_only.dry_run_with_inputs(&user_overlap, None, run_id, false, Some(&original), &ReplayInputs::default()),
            Err(DocOpConflict::Conflict { .. })
        ));

        let user_token = proj
            .apply(
                proj.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html,
                        css: init_css.replace("--tone: #111111;", "--tone: #aa0000;"),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let token_append = DocOpBatch {
            precondition: pre.clone(),
            ops: vec![DocOp::PatchCode {
                page_id,
                size_id,
                ops: vec![CodeSubOp::AppendText {
                    part: CodePart::Css,
                    text: ".alpha { background-color: var(--tone); }".into(),
                }],
                allowed_elements: None,
            }],
        };
        assert!(matches!(
            token_append.dry_run_with_inputs(&user_token, None, run_id, false, Some(&original), &ReplayInputs::default()),
            Err(DocOpConflict::Conflict { .. })
        ));

        let opaque_append = DocOpBatch {
            precondition: pre,
            ops: vec![DocOp::PatchCode {
                page_id,
                size_id,
                ops: vec![CodeSubOp::AppendText {
                    part: CodePart::Css,
                    text: "@layer base, overrides;".into(),
                }],
                allowed_elements: None,
            }],
        };
        assert!(matches!(
            opaque_append.dry_run_with_inputs(&user_beta_live, None, run_id, false, Some(&original), &ReplayInputs::default()),
            Err(DocOpConflict::Conflict { .. })
        ));
    }
}
