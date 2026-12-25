//! Preconditioned, ordered `DocOp` recording and all-or-nothing dry-run replay
//! for AI inline edits over canonical `PageCode` layouts.
//!
//! Replaces 3-way snapshot tree diffing: each validated AI tool call records one
//! typed `DocOp` with explicit target/source preconditions and relative sibling
//! anchors. At commit time, the entire batch is dry-run against the owning
//! project's live revision first and either committed atomically as one durable
//! Undo checkpoint or rejected cleanly leaving both document and history untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use desegnos_core::{
    Command, DocumentSiblingOrder, Element, ElementPatch, Error, OutputType, PageCode, PictureData,
    Project, Rect, Session,
};
use uuid::Uuid;

/// Human-readable conflict reported when a `DocOpBatch` precondition fails.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub target: String,
    pub summary: String,
}

/// Commit outcome returned by `Workspace::commit_inline_edit_batch`.
pub(crate) struct Outcome {
    pub(crate) revision: Option<u64>,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) changes: Option<crate::request_log::RequestChanges>,
}

/// Explicit preconditions pinned on every AI `DocOpBatch` before replay.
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

/// Which code file in a layout's `PageCode` a `CodeSubOp` targets.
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

/// A single structured code mutation recorded from `patch_code` / `patch_css` / `patch_html` / `patch_js`.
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
}

/// A discrete, preconditioned document mutation recorded during an AI run.
#[derive(Debug, Clone)]
pub enum DocOp {
    /// Replace a layout's `PageCode` (used when exact-revision or direct code replacement is intended).
    SetLayoutCode {
        page_id: Uuid,
        size_id: Uuid,
        code: PageCode,
    },
    /// Reorder siblings under `parent` (`None` = root) using relative anchor composition
    /// so contiguous intervening user insertions stay attached to their preceding anchor.
    ReorderSiblings {
        page_id: Uuid,
        size_id: Uuid,
        parent: Option<Uuid>,
        base_order: Vec<Uuid>,
        desired_order: Vec<Uuid>,
        moving: Vec<Uuid>,
    },
    /// Apply one or more structured code sub-operations to `(page_id, size_id)`.
    PatchCode {
        page_id: Uuid,
        size_id: Uuid,
        ops: Vec<CodeSubOp>,
        allowed_elements: Option<BTreeSet<Uuid>>,
    },
    /// Update an existing layer via validated core commands with field-level preconditions.
    UpdateLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        convert: Option<Command>,
        patch: ElementPatch,
        expected: Box<Element>,
        expected_image_source: Option<String>,
        expected_source: Option<PageCode>,
        /// Explicitly requested X/Y/width/height, including same-as-before
        /// values. None preserves the historical delta-only caller contract.
        geometry_axes: Option<[bool; 4]>,
        requested_style_after: Option<BTreeMap<String, Option<String>>>,
        pictures: Vec<(Uuid, PictureData)>,
        extra_code: Option<PageCode>,
    },
    /// Insert a new layer relative to a stable preceding sibling anchor.
    AddLayer {
        page_id: Uuid,
        size_id: Uuid,
        parent_id: Option<Uuid>,
        anchor_before: Option<Uuid>,
        fallback_index: usize,
        element: Element,
        pictures: Vec<(Uuid, PictureData)>,
    },
    /// Remove an existing layer by stable ID, rejecting if modified concurrently.
    RemoveLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        expected_fingerprint: Option<String>,
    },
    /// Apply a validated core `Command` (e.g. `adapt_layout` seed, page/layout add/remove).
    ApplyCommand {
        command: Command,
    },
}

/// Reason a `DocOpBatch` dry-run was rejected atomically.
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

/// An ordered, preconditioned batch of `DocOp`s applied atomically as one Undo checkpoint.
#[derive(Debug, Clone)]
pub struct DocOpBatch {
    pub precondition: DocOpPrecondition,
    pub ops: Vec<DocOp>,
}

/// Composes a sibling reorder (`base_order` -> `desired_order`) onto `live_order`
/// while preserving contiguous user-inserted runs at the front and after their
/// preceding anchor.
///
/// Example:
/// - `base_order`: `[A, B, C]`
/// - `live_order`: `[A, U, V, B, C]` (user inserted `[U, V]` after `A`)
/// - `desired_order`: `[B, A, C]` (AI moved `B` before `A`)
/// - Result: `[B, A, U, V, C]`.
pub fn compose_sibling_reorder(
    base_order: &[Uuid],
    live_order: &[Uuid],
    desired_order: &[Uuid],
) -> Vec<Uuid> {
    compose_sibling_reorder_moving(base_order, live_order, desired_order, &[])
}

/// Composes a sibling reorder (`base_order` -> `desired_order`, explicitly moving `moving` IDs)
/// onto `live_order` while preserving:
/// 1. Contiguous user-inserted runs at the front and after their preceding anchor, AND
/// 2. The live relative order of all non-moving base siblings (e.g. concurrent manual `D` before `C`
///    composes with AI moving `B` first: `[A, B, D, C]` -> `[B, A, D, C]`).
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

// Confirm the observed order changes were explained by explicit editor moves.
// Insertion and deletion can occur between moves, so compare common siblings.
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
    /// Dry-runs the entire `DocOpBatch` against a cloned copy of `live` with zero
    /// externally visible writes. Returns the validated next `Project` on success or
    /// a `DocOpConflict` on any failed precondition or conflict.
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
                    // If raw source changes also reordered siblings, the explicit
                    // commands cannot explain the whole change. Check conservatively.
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
                        }
                    }
                    if code != before_code {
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
                    // Read the same resting, measured cascade that staged the intent.
                    // The measurement belongs to this operation's prefix; a prior AI
                    // resize can change its container even before any user edit.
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
                    // CSS writes below own the style intent. Do not pass stale
                    // measurement metadata through the remaining non-style patch.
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
                    // Concurrent edits that already reached the requested value are
                    // satisfied, not another edit. Avoid issuing revision-producing
                    // commands for those fields. A real conversion can initialize
                    // fields, so retain the requested values across that conversion.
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
                        // Apply only the requested CSS properties onto the live layout so disjoint
                        // user edits (e.g. opacity) are never overwritten by a stale full style struct.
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
            }
        }
        Ok(staged)
    }

    /// Dry-runs the batch and commits atomically as one durable `"AI inline edit"`
    /// Undo checkpoint (never coalesced with preceding/following manual history bursts).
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
}
