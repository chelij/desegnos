use crate::model::normalized_swatch;
use crate::{
    Error, Result, attachments::RequestAttachment, element_edit::ElementMove,
    element_edit::ElementPatch, elements::Element, elements::LinkedPasteInstance,
    limits::MAX_NAMED_VIEWS, limits::is_hex_colour, model::BoundaryKind, model::Brief,
    model::CanvasPlacement, model::ColourStyle, model::Decision, model::DesignException,
    model::ExportRecord, model::ExportedPointer, model::GenerationMode, model::GridSettings,
    model::NamedView, model::OutputType, model::Page, model::PageSize, model::PendingRequest,
    model::Pointer, model::PointerKind, model::PointerSource, model::PointerTarget,
    model::PointerWiring, model::Project, model::Rect, model::ReferenceItem, model::ReferenceKind,
    model::ReferencePlacement, model::Scope, model::TextStyle, validation::ensure,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CanvasInsertion {
    pub page_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub index: usize,
    pub elements: Vec<Element>,
    pub size_id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    AddColourStyle {
        style: ColourStyle,
    },
    UpdateColourStyle {
        style: ColourStyle,
    },
    RemoveColourStyle {
        id: Uuid,
    },
    AddTextStyle {
        style: TextStyle,
    },
    UpdateTextStyle {
        style: TextStyle,
    },
    RemoveTextStyle {
        id: Uuid,
    },
    RenameProject {
        name: String,
    },
    SetGrid {
        enabled: bool,
    },
    SetGridSettings {
        settings: GridSettings,
    },
    SetGenerationMode {
        mode: GenerationMode,
    },
    UpdatePage {
        page_id: Uuid,
        name: String,
        path: String,
        background: String,
        included: bool,
    },
    SetPageOutput {
        page_id: Uuid,
        output: OutputType,
    },
    SetPageAppearance {
        page_id: Uuid,
        appearance: Option<crate::Appearance>,
    },
    SetPageCode {
        page_id: Uuid,
        code: crate::PageCode,
    },
    SetLayoutCode {
        page_id: Uuid,
        size_id: Uuid,
        code: crate::PageCode,
    },
    PatchPageCss {
        page_id: Uuid,
        selector_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        breakpoint_max_width: Option<u32>,
        declarations: BTreeMap<String, Option<String>>,
    },
    PatchLayoutCss {
        page_id: Uuid,
        size_id: Uuid,
        selector_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        breakpoint_max_width: Option<u32>,
        declarations: BTreeMap<String, Option<String>>,
    },
    InsertCodeElement {
        page_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        element_id: String,
        tag: String,
        #[serde(default)]
        text: String,
        rect: Rect,
    },
    InsertLayoutCodeElement {
        page_id: Uuid,
        size_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<String>,
        element_id: String,
        tag: String,
        #[serde(default)]
        text: String,
        rect: Rect,
    },
    SetCodeLayoutMode {
        page_id: Uuid,
        selector_id: String,
        mode: crate::CodeLayoutMode,
        rect: Rect,
    },
    SetLayoutCodeMode {
        page_id: Uuid,
        size_id: Uuid,
        selector_id: String,
        mode: crate::CodeLayoutMode,
        rect: Rect,
    },
    AdaptSize {
        page_id: Uuid,
        size_id: Uuid,
    },
    AdaptLayout {
        page_id: Uuid,
        source_size_id: Uuid,
        size_id: Uuid,
    },
    UpdatePageSize {
        page_id: Uuid,
        size_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<BoundaryKind>,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    CreateBoundary {
        page: Page,
        #[serde(default)]
        after_page_id: Option<Uuid>,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    AddCanvasPage {
        name: String,
        path: String,
        size: PageSize,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    AddPageSize {
        page_id: Uuid,
        size: PageSize,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    DuplicatePageSize {
        page_id: Uuid,
        source_size_id: Uuid,
        size: PageSize,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    RemovePageSize {
        page_id: Uuid,
        size_id: Uuid,
    },
    SetCanvasLayout {
        placements: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
    },
    AddNamedView {
        name: String,
        x: f64,
        y: f64,
        zoom: f64,
    },
    UpdateNamedView {
        view_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zoom: Option<f64>,
    },
    RemoveNamedView {
        view_id: Uuid,
    },
    AddReferenceItem {
        item: ReferenceItem,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture_data_uri: Option<String>,
    },
    UpdateReferenceItem {
        item_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rect: Option<Rect>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    RemoveReferenceItems {
        ids: Vec<Uuid>,
    },
    AddPointer {
        pointer: Pointer,
    },
    UpdatePointer {
        pointer_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<PointerSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<PointerTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<PointerKind>,
    },
    RemovePointers {
        ids: Vec<Uuid>,
    },
    SetPointerWiring {
        pointer_id: Uuid,
        wiring: Option<PointerWiring>,
        comment: Option<String>,
    },
    ResolvePointerClash {
        keep: Uuid,
        drop: Vec<Uuid>,
        merged_comment: Option<String>,
    },
    RecordExport {
        record: ExportRecord,
    },
    ForgetExportPointer {
        pointer_id: Uuid,
    },
    ElementToReference {
        page_id: Uuid,
        element_id: Uuid,
        rect: Rect,
        #[serde(default)]
        size_id: Option<Uuid>,
    },
    ReferenceToElement {
        item_id: Uuid,
        page_id: Uuid,
        rect: Rect,
        #[serde(default)]
        size_id: Option<Uuid>,
    },
    AttachReferenceContext {
        request_ids: Vec<Uuid>,
        item_ids: Vec<Uuid>,
    },
    DeletePage {
        page_id: Uuid,
    },
    InsertElements {
        page_id: Uuid,
        parent_id: Option<Uuid>,
        index: usize,
        elements: Vec<Element>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture_data_uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_id: Option<Uuid>,
    },
    PasteElements {
        page_id: Uuid,
        parent_id: Option<Uuid>,
        index: usize,
        elements: Vec<Element>,
        pictures: BTreeMap<Uuid,String>,
        size_id: Option<Uuid>,
    },
    PasteCanvas {
        insertions: Vec<CanvasInsertion>,
        reference: Vec<crate::ReferenceItem>,
        requests: Vec<crate::PendingRequest>,
        pictures: BTreeMap<Uuid, String>,
    },
    TransformCanvas {
        elements: Vec<(Uuid, Vec<ElementPatch>)>,
        reference: Vec<(Uuid, Rect)>,
    },
    ImportWebsite {
        pages: Vec<Page>,
        reference: Vec<ReferenceItem>,
        pointers: Vec<Pointer>,
        pictures: BTreeMap<Uuid, String>,
    },
    UpdateElements {
        page_id: Uuid,
        patches: Vec<ElementPatch>,
    },
    LinkElements {
        ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_id: Option<Uuid>,
    },
    UnlinkElements {
        ids: Vec<Uuid>,
    },
    RemoveLinkedDefinition {
        id: Uuid,
    },
    PasteLinkedInstances {
        items: Vec<LinkedPasteInstance>,
    },
    PasteLayoutLinkedInstances {
        page_id: Uuid,
        size_id: Uuid,
        items: Vec<LinkedPasteInstance>,
    },
    NudgeElements {
        moves: Vec<ElementMove>,
        dx: f64,
        dy: f64,
    },
    StackElements {
        page_id: Uuid,
        ids: Vec<Uuid>,
    },
    MoveElements {
        moves: Vec<ElementMove>,
    },
    RemoveElements {
        page_id: Uuid,
        ids: Vec<Uuid>,
    },
    DeleteItems {
        #[serde(default)]
        elements: Vec<(Uuid, Uuid)>,
        #[serde(default)]
        reference_ids: Vec<Uuid>,
        #[serde(default)]
        pointer_ids: Vec<Uuid>,
        #[serde(default)]
        request_ids: Vec<Uuid>,
        #[serde(default)]
        page_ids: Vec<Uuid>,
        #[serde(default)]
        size_ids: Vec<(Uuid, Uuid)>,
        #[serde(default)]
        linked_ids: Vec<Uuid>,
    },
    GroupElements {
        page_id: Uuid,
        ids: Vec<Uuid>,
    },
    UngroupElements {
        page_id: Uuid,
        id: Uuid,
    },
    AddRequest {
        request: PendingRequest,
    },
    UpdateRequest {
        request: PendingRequest,
    },
    RemoveRequests {
        ids: Vec<Uuid>,
    },
    UpdateElementContext {
        element_id: Uuid,
        context: Vec<RequestAttachment>,
    },
    SetBrief {
        brief: Brief,
    },
    SetDecision {
        topic: String,
        value: String,
        scope: Scope,
        protected: bool,
    },
    RemoveDecision {
        decision_id: Uuid,
    },
    AddException {
        rule: String,
        reason: String,
        scope: Scope,
    },
    RemoveException {
        exception_id: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HistoryBurst {
    Edit(String),
    Nudge(String),
    Property(String),
    FirstText(Uuid),
}

impl HistoryBurst {
    pub(crate) fn pause(&self) -> Option<std::time::Duration> {
        match self {
            Self::Nudge(_) => Some(std::time::Duration::from_millis(500)),
            Self::Property(_) => Some(std::time::Duration::from_millis(1500)),
            Self::Edit(_) => Some(std::time::Duration::from_secs(5)),
            Self::FirstText(_) => None,
        }
    }
    pub(crate) fn survives_focus_change(&self) -> bool {
        matches!(self, Self::FirstText(_))
    }
}

fn find_element<'a>(elements: &'a [Element], id: Uuid) -> Option<&'a Element> {
    for element in elements {
        if element.id == id {
            return Some(element);
        }
        if let Some(found) = find_element(&element.children, id) {
            return Some(found);
        }
    }
    None
}

fn diff_json_keys(
    prefix: &str,
    before: &serde_json::Value,
    after: &serde_json::Value,
    out: &mut Vec<String>,
) {
    match (before, after) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let next_prefix = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                match (a.get(key), b.get(key)) {
                    (Some(av), Some(bv)) if av != bv => {
                        diff_json_keys(&next_prefix, av, bv, out);
                    }
                    (None, Some(_)) | (Some(_), None) => out.push(next_prefix),
                    _ => {}
                }
            }
        }
        _ if before != after => out.push(prefix.to_owned()),
        _ => {}
    }
}

fn property_burst_key(page_id: Uuid, patches: &[ElementPatch], project: &Project) -> Option<String> {
    if patches.is_empty() {
        return None;
    }
    let page = project.page(page_id).ok();
    let mut parts = Vec::with_capacity(patches.len());
    for patch in patches {
        if patch.rect.is_some()
            || patch.text.is_some()
            || patch.image.is_some()
            || patch.url.is_some()
            || patch.visible.is_some()
            || patch.locked.is_some()
            || patch.name.is_some()
        {
            return None;
        }
        let existing = if project.independent_layouts() {
            project.element(patch.id).filter(|(page, _)| page.id == page_id).map(|(_, element)| element)
        } else {
            page.and_then(|p| find_element(&p.elements, patch.id))
        };
        let mut fields = Vec::new();
        if patch.rotation.is_some() {
            fields.push("rot".to_owned());
        }
        if let Some(style) = &patch.style
            && let Ok(after_val) = serde_json::to_value(style)
        {
            let before_val = existing
                .and_then(|e| serde_json::to_value(&e.style).ok())
                .unwrap_or(serde_json::Value::Object(Default::default()));
            let mut changed = Vec::new();
            diff_json_keys("s", &before_val, &after_val, &mut changed);
            if changed.is_empty() {
                fields.push("s".to_owned());
            } else {
                fields.extend(changed);
            }
        }
        if patch.layout.is_some() {
            fields.push("layout".to_owned());
        }
        if fields.is_empty() {
            return None;
        }
        parts.push(format!(
            "{}:{:?}:{}:{}",
            patch.id,
            patch.size_id,
            patch.all_sizes,
            fields.join("+")
        ));
    }
    parts.sort();
    Some(format!("prop:{page_id}:{}", parts.join(",")))
}

pub(crate) struct CommandHistory {
    pub label: &'static str,
    pub burst: Option<HistoryBurst>,
}

impl Command {
    pub(crate) fn history(&self, project: &Project) -> CommandHistory {
        CommandHistory {
            label: self.version_label(),
            burst: self.history_burst(project),
        }
    }

    fn history_burst(&self, project: &Project) -> Option<HistoryBurst> {
        match self {
            Command::NudgeElements { moves, .. } => {
                let mut targets: Vec<_> = moves
                    .iter()
                    .map(|movement| {
                        format!(
                            "{}:{:?}:{}",
                            movement.id, movement.size_id, movement.all_sizes
                        )
                    })
                    .collect();
                targets.sort();
                Some(HistoryBurst::Nudge(targets.join(",")))
            }
            Command::UpdateRequest { request } => project
                .requests
                .iter()
                .find(|existing| existing.id == request.id)
                .filter(|existing| {
                    existing.attachments == request.attachments
                        && existing.targets == request.targets
                })
                .map(|existing| HistoryBurst::Edit(format!("request:{}", existing.id))),
            Command::UpdatePage { page_id, .. } => {
                Some(HistoryBurst::Edit(format!("page:{page_id}")))
            }
            Command::SetPageCode { page_id, .. } => {
                Some(HistoryBurst::Edit(format!("page-code:{page_id}")))
            }
            Command::SetLayoutCode { page_id, size_id, .. } => {
                Some(HistoryBurst::Edit(format!("layout-code:{page_id}:{size_id}")))
            }
            Command::PatchPageCss {
                page_id,
                selector_id,
                breakpoint_max_width,
                declarations,
            } => {
                let mut keys: Vec<_> = declarations.keys().cloned().collect();
                keys.sort();
                Some(HistoryBurst::Property(format!(
                    "css:{page_id}:{selector_id}:{breakpoint_max_width:?}:{}",
                    keys.join("+")
                )))
            }
            Command::PatchLayoutCss {
                page_id,
                size_id,
                selector_id,
                breakpoint_max_width,
                declarations,
            } => Some(HistoryBurst::Property(format!(
                "layout-css:{page_id}:{size_id}:{selector_id}:{breakpoint_max_width:?}:{}",
                declarations.keys().cloned().collect::<Vec<_>>().join("+")
            ))),
            Command::UpdatePageSize {
                page_id, size_id, ..
            } => Some(HistoryBurst::Edit(format!("size:{page_id}:{size_id}"))),
            Command::UpdatePointer {
                pointer_id,
                from: None,
                to: None,
                ..
            } => Some(HistoryBurst::Edit(format!("pointer-comment:{pointer_id}"))),
            Command::RenameProject { .. } => Some(HistoryBurst::Edit("project-name".into())),
            Command::SetGridSettings { .. } => Some(HistoryBurst::Edit("grid".into())),
            Command::InsertElements { elements, .. } if elements.len() == 1 => {
                Some(HistoryBurst::FirstText(elements[0].id))
            }
            Command::UpdateElements { patches, .. }
                if patches.len() == 1 && patches[0].text.is_some() =>
            {
                Some(HistoryBurst::FirstText(patches[0].id))
            }
            Command::UpdateElements { page_id, patches } => {
                property_burst_key(*page_id, patches, project).map(HistoryBurst::Property)
            }
            _ => None,
        }
    }

    fn version_label(&self) -> &'static str {
        match self {
            Self::AddColourStyle { .. } | Self::AddTextStyle { .. } => "Added a style",
            Self::UpdateColourStyle { .. } | Self::UpdateTextStyle { .. } => "Changed a style",
            Self::RemoveColourStyle { .. } | Self::RemoveTextStyle { .. } => "Removed a style",
            Self::RenameProject { .. } => "Renamed the project",
            Self::SetGrid { .. } => "Changed the grid",
            Self::SetGridSettings { .. } => "Changed the grid",
            Self::SetGenerationMode { .. } => "Changed the AI style",
            Self::UpdatePage { .. } => "Changed a boundary",
            Self::SetPageCode { .. } | Self::SetLayoutCode { .. } => "Edited page code",
            Self::PatchPageCss { .. } | Self::PatchLayoutCss { .. } => "Styled element",
            Self::InsertCodeElement { .. } | Self::InsertLayoutCodeElement { .. } => "Added element",
            Self::SetCodeLayoutMode { .. } | Self::SetLayoutCodeMode { .. } => "Changed layout mode",
            Self::SetPageOutput { .. } => "Changed a boundary's output",
            Self::SetPageAppearance { .. } => "Changed a page's mode",
            Self::AdaptSize { .. } | Self::AdaptLayout { .. } => "Adapted layout",
            Self::UpdatePageSize { .. } => "Changed a size",
            Self::CreateBoundary { .. } | Self::AddCanvasPage { .. } => "Added a boundary",
            Self::AddPageSize { .. } => "Added a size",
            Self::DuplicatePageSize { .. } => "Duplicated a layout",
            Self::RemovePageSize { .. } => "Removed a size",
            Self::SetCanvasLayout { .. } => "Moved boundaries",
            Self::AddNamedView { .. } => "Saved a view",
            Self::UpdateNamedView { .. } => "Changed a view",
            Self::RemoveNamedView { .. } => "Removed a view",
            Self::AddReferenceItem { item, .. } => match item.kind {
                ReferenceKind::Element { .. } => "Added a reference layer",
                ReferenceKind::Note { .. } => "Added a note",
                ReferenceKind::Link { .. } => "Added a link",
                ReferenceKind::Image { .. } => "Added a picture",
                ReferenceKind::Swatch { .. } => "Added a colour",
            },
            Self::UpdateReferenceItem { .. } => "Changed reference",
            Self::RemoveReferenceItems { .. } => "Removed reference",
            Self::AddPointer { .. } => "Added a pointer",
            Self::UpdatePointer { .. } => "Changed a pointer",
            Self::RemovePointers { .. } => "Removed pointers",
            Self::SetPointerWiring { .. } => "Wired a pointer",
            Self::ResolvePointerClash { .. } => "Resolved a pointer clash",
            Self::RecordExport { .. } => "Exported the project",
            Self::ForgetExportPointer { .. } => "Rebuilt a pointer at the next export",
            Self::ElementToReference { .. } => "Moved a layer to reference",
            Self::ReferenceToElement { .. } => "Moved reference into a boundary",
            Self::AttachReferenceContext { .. } => "Attached reference",
            Self::DeletePage { .. } => "Removed a boundary",
            Self::InsertElements { .. } => "Added elements",
            Self::PasteCanvas { .. } => "Pasted items",
            Self::TransformCanvas { .. } => "Transformed items",
            Self::PasteElements { .. } => "Pasted elements",
            Self::ImportWebsite { .. } => "Imported a website",
            Self::UpdateElements { .. } => "Changed elements",
            Self::LinkElements { .. } => "Linked elements",
            Self::UnlinkElements { .. } => "Unlinked elements",
            Self::RemoveLinkedDefinition { .. } => "Removed a linked element",
            Self::PasteLinkedInstances { .. } | Self::PasteLayoutLinkedInstances { .. } => {
                "Pasted linked elements"
            }
            Self::NudgeElements { .. } => "Nudged elements",
            Self::StackElements { .. } => "Added Stack",
            Self::MoveElements { .. } => "Moved elements",
            Self::RemoveElements { .. } => "Removed elements",
            Self::DeleteItems { .. } => "Removed items",
            Self::GroupElements { .. } => "Grouped elements",
            Self::UngroupElements { .. } => "Ungrouped elements",
            Self::AddRequest { .. } => "Asked AI",
            Self::UpdateRequest { .. } => "Changed a request",
            Self::RemoveRequests { .. } => "Removed a request",
            Self::UpdateElementContext { .. } => "Changed layer context",
            Self::SetBrief { .. } => "Changed the project brief",
            Self::SetDecision { .. } => "Kept a decision",
            Self::RemoveDecision { .. } => "Removed a decision",
            Self::AddException { .. } => "Added an exception",
            Self::RemoveException { .. } => "Removed an exception",
        }
    }
}

impl Project {
    pub fn apply(&self, expected_revision: u64, command: Command) -> Result<Self> {
        ensure(
            expected_revision == self.revision,
            "The project changed. Refresh the document before applying this edit.",
        )?;
        let mut next = self.clone();
        next.revision = crate::session::next_revision(next.revision)?;
        match command {
            Command::AddColourStyle { style } => {
                add_style(&mut next.styles.colours, style, |s| s.id)?
            }
            Command::UpdateColourStyle { style } => {
                replace_style(&mut next.styles.colours, style, |s| s.id)?
            }
            Command::RemoveColourStyle { id } => {
                next.detach_style(id, false)?;
                next.styles.colours.retain(|s| s.id != id);
            }
            Command::AddTextStyle { style } => {
                add_style(&mut next.styles.text, style, |s| s.id)?
            }
            Command::UpdateTextStyle { style } => {
                replace_style(&mut next.styles.text, style, |s| s.id)?
            }
            Command::RemoveTextStyle { id } => {
                next.detach_style(id, true)?;
                next.styles.text.retain(|s| s.id != id);
            }
            Command::RenameProject { name } => next.name = name.trim().into(),
            Command::SetGrid { enabled } => next.show_grid = enabled,
            Command::SetGridSettings { settings } => next.grid_settings = settings,
            Command::SetGenerationMode { mode } => next.generation_mode = mode,
            Command::UpdatePage {
                page_id,
                name,
                path,
                background,
                included,
            } => {
                let p = next.page_mut(page_id)?;
                p.name = name.trim().into();
                p.path = path;
                ensure(
                    is_hex_colour(&background),
                    "Boundary background must be a hex colour.",
                )?;
                p.background = normalized_swatch(&background);
                p.included = included;
            }
            Command::SetPageCode { page_id, code } => {
                *next.edit_page_code(page_id, None)? = Some(code);
            }
            Command::SetLayoutCode { page_id, size_id, code } => {
                *next.edit_page_code(page_id, Some(size_id))? = Some(code);
            }
            Command::PatchPageCss {
                page_id,
                selector_id,
                breakpoint_max_width,
                declarations,
            } => {
                next.patch_page_code_css(page_id, None, &selector_id, breakpoint_max_width, &declarations)?;
            }
            Command::PatchLayoutCss { page_id, size_id, selector_id, breakpoint_max_width, declarations } => {
                next.patch_page_code_css(page_id, Some(size_id), &selector_id, breakpoint_max_width, &declarations)?;
            }
            Command::InsertCodeElement {
                page_id,
                parent_id,
                element_id,
                tag,
                text,
                rect,
            } => {
                next.insert_page_code_element(page_id, None, parent_id.as_deref(), &element_id, &tag, &text, rect)?;
            }
            Command::InsertLayoutCodeElement { page_id, size_id, parent_id, element_id, tag, text, rect } => {
                next.insert_page_code_element(page_id, Some(size_id), parent_id.as_deref(), &element_id, &tag, &text, rect)?;
            }
            Command::SetCodeLayoutMode {
                page_id,
                selector_id,
                mode,
                rect,
            } => {
                let patch = crate::code_index::layout_mode_switch_patch(mode, rect);
                next.patch_page_code_css(page_id, None, &selector_id, None, &patch)?;
            }
            Command::SetLayoutCodeMode { page_id, size_id, selector_id, mode, rect } => {
                let patch = crate::code_index::layout_mode_switch_patch(mode, rect);
                next.patch_page_code_css(page_id, Some(size_id), &selector_id, None, &patch)?;
            }
            Command::SetPageOutput { page_id, output } => {
                next.page_mut(page_id)?.output = output;
            }
            Command::SetPageAppearance {
                page_id,
                appearance,
            } => {
                next.page_mut(page_id)?.appearance = appearance;
            }
            Command::AdaptSize { page_id, size_id } => {
                ensure(!next.independent_layouts(), "Choose a source layout to adapt.")?;
                let styles = next.styles.clone();
                crate::adapt::adapt_with_styles(next.page_mut(page_id)?, size_id, &styles)?;
            }
            Command::AdaptLayout { page_id, source_size_id, size_id } => {
                ensure(next.independent_layouts(), "Upgrade this project before adapting layouts.")?;
                let adapted = crate::copy_into_layout(&next, page_id, source_size_id, size_id)?;
                *next.page_mut(page_id)?.size_mut(size_id).expect("validated layout") = adapted;
                next.prune_requests();
            }
            Command::UpdatePageSize {
                page_id,
                size_id,
                label,
                width,
                height,
                kind,
                moves,
                reference,
            } => {
                let p = next.page_mut(page_id)?;
                let size = p.size_mut(size_id).ok_or_else(|| missing("size"))?;
                if let Some(label) = label {
                    size.label = label.trim().into();
                }
                if let Some(width) = width {
                    size.width = width;
                }
                if let Some(height) = height {
                    size.height = height;
                }
                if let Some(kind) = kind {
                    size.kind = kind;
                }
                size.validate()?;
                ensure(
                    p.viewport().validate().is_ok(),
                    "The base size must stay a valid viewport.",
                )?;
                next.place_canvas(moves, reference)?;
            }
            Command::CreateBoundary {
                mut page,
                after_page_id,
                moves,
                reference,
            } => {
                ensure(
                    !next.pages.iter().any(|existing| existing.id == page.id),
                    "This boundary already exists.",
                )?;
                next.normalize_incoming_layouts(&mut page)?;
                let index = if let Some(id) = after_page_id {
                    next.pages
                        .iter()
                        .position(|existing| existing.id == id)
                        .ok_or_else(|| missing("boundary"))?
                        + 1
                } else {
                    next.pages.len()
                };
                if next.pages.is_empty() {
                    next.home_page_id = page.id;
                }
                next.pages.insert(index, page);
                next.place_canvas(moves, reference)?;
            }
            Command::AddCanvasPage {
                name,
                path,
                size,
                moves,
                reference,
            } => {
                next.ensure_new_size(size.id)?;
                let page_id = Uuid::new_v4();
                if next.pages.is_empty() {
                    next.home_page_id = page_id;
                }
                next.pages.push(Page {
                    id: page_id,
                    name: name.trim().into(),
                    path: if next.pages.is_empty() && path != "/" {
                        "/".into()
                    } else {
                        path
                    },
                    included: true,
                    output: OutputType::default(),
                    sizes: vec![size],
                    background: crate::limits::DEFAULT_PAGE_BACKGROUND.into(),
                    appearance: None,
                    elements: vec![].into(),
                    code: None,
                });
                next.place_canvas(moves, reference)?;
            }
            Command::AddPageSize {
                page_id,
                size,
                moves,
                reference,
            } => {
                next.ensure_new_size(size.id)?;
                let page = next.page_mut(page_id)?;
                size.validate()?;
                page.sizes.push(size);
                next.place_canvas(moves, reference)?;
            }
            Command::DuplicatePageSize { page_id, source_size_id, size, moves, reference } => {
                ensure(next.independent_layouts(), "Upgrade this project before duplicating layouts.")?;
                let size = crate::duplicate_layout(&next, page_id, source_size_id, size)?;
                next.page_mut(page_id)?.sizes.push(size);
                next.place_canvas(moves, reference)?;
            }
            Command::RemovePageSize { page_id, size_id } => {
                next.remove_page_size(page_id, size_id)?;
                next.prune_requests();
            }
            Command::SetCanvasLayout {
                placements,
                reference,
            } => next.place_canvas(placements, reference)?,
            Command::AddNamedView { name, x, y, zoom } => {
                ensure(
                    next.views.len() < MAX_NAMED_VIEWS,
                    format!(
                        "A project holds at most {} named views.",
                        crate::limits::MAX_NAMED_VIEWS
                    ),
                )?;
                let view = NamedView {
                    id: Uuid::new_v4(),
                    name: name.trim().into(),
                    x,
                    y,
                    zoom,
                };
                view.validate()?;
                next.views.push(view);
            }
            Command::UpdateNamedView {
                view_id,
                name,
                x,
                y,
                zoom,
            } => {
                let view = next
                    .views
                    .iter_mut()
                    .find(|view| view.id == view_id)
                    .ok_or_else(|| missing("view"))?;
                if let Some(name) = name {
                    view.name = name.trim().into();
                }
                if let Some(x) = x {
                    view.x = x;
                }
                if let Some(y) = y {
                    view.y = y;
                }
                if let Some(zoom) = zoom {
                    view.zoom = zoom;
                }
                view.validate()?;
            }
            Command::RemoveNamedView { view_id } => {
                exists(next.views.iter().any(|view| view.id == view_id), "view")?;
                next.views.retain(|view| view.id != view_id);
            }
            Command::AddReferenceItem {
                item,
                picture_data_uri,
            } => next.add_reference_item(item, picture_data_uri)?,
            Command::UpdateReferenceItem {
                item_id,
                rect,
                text,
                url,
                title,
                color,
            } => next.update_reference_item(item_id, rect, text, url, title, color)?,
            Command::RemoveReferenceItems { ids } => {
                ensure(!ids.is_empty(), "Choose a reference item to remove.")?;
                for id in &ids {
                    exists(
                        next.reference.iter().any(|item| item.id == *id),
                        "reference item",
                    )?;
                }
                next.reference.retain(|item| !ids.contains(&item.id));
                next.prune_requests();
            }
            Command::AddPointer { pointer } => next.add_pointer(pointer)?,
            Command::UpdatePointer {
                pointer_id,
                from,
                to,
                comment,
                kind,
            } => next.update_pointer(pointer_id, from, to, comment, kind)?,
            Command::RemovePointers { ids } => {
                ensure(!ids.is_empty(), "Choose a pointer to remove.")?;
                for id in &ids {
                    exists(
                        next.pointers.iter().any(|pointer| pointer.id == *id),
                        "pointer",
                    )?;
                }
                next.pointers.retain(|pointer| !ids.contains(&pointer.id));
                next.prune_requests();
            }
            Command::SetPointerWiring {
                pointer_id,
                wiring,
                comment,
            } => {
                if let Some(wiring) = &wiring
                    && let Some(record) = &mut next.last_export
                {
                    record.pointers.insert(
                        pointer_id,
                        ExportedPointer {
                            fingerprint: wiring.fingerprint.clone(),
                            comment: wiring.generated_comment.clone(),
                        },
                    );
                }
                let pointer = next.pointer_mut(pointer_id)?;
                if let Some(comment) = comment {
                    pointer.comment = comment;
                }
                pointer.wiring = wiring;
            }
            Command::ResolvePointerClash {
                keep,
                drop,
                merged_comment,
            } => {
                ensure(!drop.is_empty(), "Choose the other pointer to resolve.")?;
                ensure(!drop.contains(&keep), "Keep one of the two pointers.")?;
                next.pointer_mut(keep)?;
                for id in &drop {
                    exists(
                        next.pointers.iter().any(|pointer| pointer.id == *id),
                        "pointer",
                    )?;
                }
                let pointer = next.pointer_mut(keep)?;
                if let Some(comment) = merged_comment {
                    pointer.comment = comment;
                    pointer.wiring = None;
                }
                next.pointers.retain(|pointer| !drop.contains(&pointer.id));
            }
            Command::RecordExport { record } => {
                record.validate()?;
                for pointer in &mut next.pointers {
                    if let Some(exported) = record.pointers.get(&pointer.id) {
                        pointer.wiring = Some(PointerWiring {
                            fingerprint: exported.fingerprint.clone(),
                            generated_comment: exported.comment.clone(),
                        });
                    }
                }
                next.last_export = Some(record);
            }
            Command::ForgetExportPointer { pointer_id } => {
                next.pointer_mut(pointer_id)?;
                if let Some(record) = &mut next.last_export {
                    record.pointers.remove(&pointer_id);
                }
                next.pointer_mut(pointer_id)?.wiring = None;
            }
            Command::ElementToReference {
                page_id,
                element_id,
                rect,
                size_id,
            } => next.element_to_reference(page_id, element_id, rect, size_id)?,
            Command::ReferenceToElement {
                item_id,
                page_id,
                rect,
                size_id,
            } => next.reference_to_element(item_id, page_id, rect, size_id)?,
            Command::AttachReferenceContext {
                request_ids,
                item_ids,
            } => next.attach_reference_context(&request_ids, &item_ids)?,
            Command::DeletePage { page_id } => {
                next.page(page_id)?;
                next.pages.retain(|p| p.id != page_id);
                next.rehome();
                next.prune_requests();
            }
            Command::AddRequest { request } => next.add_request(request)?,
            Command::UpdateRequest { request } => next.update_request(request)?,
            Command::RemoveRequests { ids } => next.remove_requests(&ids)?,
            Command::ImportWebsite {
                pages,
                reference,
                pointers,
                pictures,
            } => {
                for (id, uri) in pictures {
                    ensure(
                        crate::project_assets::store_picture_uri(&uri)? == id,
                        "An imported picture failed its integrity check.",
                    )?;
                    next.pictures.insert(id, std::sync::Arc::from(uri.as_str()));
                }
                let mut paths: BTreeSet<String> = next
                    .pages
                    .iter()
                    .map(|page| page.path.to_ascii_lowercase())
                    .collect();
                let first = next.pages.is_empty();
                for (index, mut page) in pages.into_iter().enumerate() {
                    ensure(
                        !next.pages.iter().any(|existing| existing.id == page.id),
                        "This imported boundary already exists.",
                    )?;
                    ensure(
                        paths.insert(page.path.to_ascii_lowercase()),
                        "Two imported pages cannot use the same public path.",
                    )?;
                    if first && index == 0 {
                        next.home_page_id = page.id;
                    }
                    next.normalize_incoming_layouts(&mut page)?;
                    let mut used = crate::element_edit::used_default_names(&next);
                    if next.independent_layouts() {
                        for size in &mut page.sizes {
                            crate::element_edit::assign_default_names(&mut size.elements, &mut used);
                        }
                    } else {
                        crate::element_edit::assign_default_names(&mut page.elements, &mut used);
                    }
                    next.pages.push(page);
                }
                next.reference.extend(reference);
                next.pointers.extend(pointers);
            }
            Command::InsertElements {
                page_id,
                parent_id,
                index,
                elements,
                picture_data_uri,
                size_id,
            } => next.insert_elements(
                page_id,
                parent_id,
                index,
                elements,
                picture_data_uri,
                size_id,
            )?,
            Command::PasteElements { page_id, parent_id, index, elements, pictures, size_id } => {
                next.store_pasted_pictures(pictures)?;
                next.insert_elements(page_id, parent_id, index, elements, None, size_id)?;
            }
            Command::PasteCanvas { insertions, reference, requests, pictures } => {
                ensure(
                    !insertions.is_empty() || !reference.is_empty() || !requests.is_empty(),
                    "Choose canvas items to paste.",
                )?;
                next.store_pasted_pictures(pictures)?;
                for insertion in insertions {
                    next.insert_elements(
                        insertion.page_id, insertion.parent_id, insertion.index,
                        insertion.elements, None, insertion.size_id,
                    )?;
                }
                for item in reference {
                    next.add_reference_item(item, None)?;
                }
                for request in requests {
                    next.add_request(request)?;
                }
            }
            Command::TransformCanvas { elements, reference } => {
                ensure(
                    !elements.is_empty() || !reference.is_empty(),
                    "Select items to transform.",
                )?;
                for (page, patches) in elements {
                    next.update_elements(page, patches)?;
                }
                for (id, rect) in reference {
                    next.update_reference_item(id, Some(rect), None, None, None, None)?;
                }
            }
            Command::UpdateElements { page_id, patches } => {
                next.update_elements(page_id, patches)?
            }
            Command::LinkElements { ids, source_id } => next.link_elements(ids, source_id)?,
            Command::UnlinkElements { ids } => next.unlink_elements(ids)?,
            Command::RemoveLinkedDefinition { id } => next.remove_linked_definition(id)?,
            Command::PasteLinkedInstances { items } => next.paste_linked_instances(items)?,
            Command::PasteLayoutLinkedInstances { page_id, size_id, items } => {
                ensure(next.independent_layouts(), "Upgrade this project before pasting into a layout.")?;
                next.paste_linked_instances_in(items, Some((page_id, size_id)))?;
            }
            Command::NudgeElements { moves, dx, dy } => next.nudge_elements(moves, dx, dy)?,
            Command::StackElements { page_id, ids } => next.stack_elements(page_id, ids)?,
            Command::MoveElements { moves } => next.move_elements(moves)?,
            Command::RemoveElements { page_id, ids } => next.remove_elements(page_id, ids)?,
            Command::DeleteItems {
                elements,
                reference_ids,
                pointer_ids,
                request_ids,
                page_ids,
                size_ids,
                linked_ids,
            } => {
                for id in request_ids {
                    exists(
                        next.requests.iter().any(|request| request.id == id),
                        "request",
                    )?;
                    next.requests.retain(|request| request.id != id);
                }
                let mut by_layout = BTreeMap::<(Uuid, Option<Uuid>), Vec<Uuid>>::new();
                for (page_id, element_id) in elements {
                    next.page(page_id)?;
                    let size = if next.independent_layouts() {
                        Some(next.edit_layout_id(page_id, None, [element_id])?)
                    } else {
                        None
                    };
                    by_layout.entry((page_id, size)).or_default().push(element_id);
                }
                for ((page_id, _), ids) in by_layout {
                    next.remove_elements(page_id, ids)?;
                }
                for id in reference_ids {
                    exists(
                        next.reference.iter().any(|item| item.id == id),
                        "reference item",
                    )?;
                    next.reference.retain(|item| item.id != id);
                }
                for id in pointer_ids {
                    exists(
                        next.pointers.iter().any(|pointer| pointer.id == id),
                        "pointer",
                    )?;
                    next.pointers.retain(|pointer| pointer.id != id);
                }
                for id in linked_ids {
                    next.delete_linked_definition(id)?;
                }
                for (page_id, size_id) in size_ids {
                    next.remove_page_size(page_id, size_id)?;
                }
                for page_id in page_ids {
                    exists(next.pages.iter().any(|page| page.id == page_id), "boundary")?;
                    next.pages.retain(|page| page.id != page_id);
                }
                next.rehome();
                next.prune_requests();
            }
            Command::GroupElements { page_id, ids } => next.group_elements(page_id, ids)?,
            Command::UngroupElements { page_id, id } => next.ungroup_elements(page_id, id)?,
            Command::UpdateElementContext {
                element_id,
                context,
            } => next.update_element_context(element_id, context)?,
            Command::SetBrief { brief } => next.brief = brief,
            Command::SetDecision {
                topic,
                value,
                scope,
                protected,
            } => {
                if let Some(existing) = next
                    .decisions
                    .iter_mut()
                    .find(|d| d.scope == scope && d.topic.eq_ignore_ascii_case(topic.trim()))
                {
                    existing.value = value.trim().into();
                    existing.protected = protected;
                    existing.accepted_at_revision = next.revision;
                } else {
                    next.decisions.push(Decision {
                        id: Uuid::new_v4(),
                        topic: topic.trim().into(),
                        value: value.trim().into(),
                        scope,
                        protected,
                        accepted_at_revision: next.revision,
                    });
                }
            }
            Command::RemoveDecision { decision_id } => {
                remove_record(&mut next.decisions, decision_id, |d| d.id, "decision")?
            }
            Command::AddException {
                rule,
                reason,
                scope,
            } => next.exceptions.push(DesignException {
                id: Uuid::new_v4(),
                rule: rule.trim().into(),
                reason: reason.trim().into(),
                scope,
                accepted_at_revision: next.revision,
            }),
            Command::RemoveException { exception_id } => {
                remove_record(&mut next.exceptions, exception_id, |e| e.id, "exception")?
            }
        }
        next.prune_unreferenced_pictures();
        next.validate()?;
        if next.independent_layouts() {
            if crate::text_layout::sync_layout_fit_rects(self, &mut next) {
                next.validate()?;
            }
        } else {
            if crate::text_layout::sync_fit_rects(&mut next) {
                next.validate()?;
            }
            crate::adapt::adapt_changed_pages(self, &mut next)?;
            next.validate()?;
        }
        Ok(next)
    }

    fn edit_page_code(&mut self, page: Uuid, size: Option<Uuid>) -> Result<&mut Option<crate::PageCode>> {
        if self.independent_layouts() {
            let size = self.edit_layout_id(page, size, [])?;
            Ok(&mut self.page_mut(page)?.size_mut(size).expect("validated layout").code)
        } else {
            ensure(size.is_none(), "Upgrade this project before editing layout code.")?;
            Ok(&mut self.page_mut(page)?.code)
        }
    }

    fn normalize_incoming_layouts(&self, page: &mut Page) -> Result<()> {
        if self.independent_layouts() && (!page.elements.is_empty() || page.code.is_some()) {
            // An old singleton command has an unambiguous owner. Multi-size
            // legacy projects must use the v14 migration, not silently drop
            // their old responsive art when a command inserts a boundary.
            let [size] = page.sizes.as_mut_slice() else {
                return Err(Error("Art for a multi-layout boundary must name its layout.".into()));
            };
            ensure(
                size.elements.is_empty() && size.code.is_none(),
                "An incoming boundary mixes shared and layout-owned artwork.",
            )?;
            size.elements = std::mem::take(&mut page.elements);
            size.code = page.code.take();
        }
        Ok(())
    }

    fn patch_page_code_css(
        &mut self,
        page: Uuid,
        size: Option<Uuid>,
        selector_id: &str,
        breakpoint: Option<u32>,
        declarations: &BTreeMap<String, Option<String>>,
    ) -> Result<()> {
        let code = self.edit_page_code(page, size)?.get_or_insert_with(crate::PageCode::default);
        code.css = crate::page_code::patch_managed_css(&code.css, selector_id, breakpoint, declarations);
        Ok(())
    }

    fn insert_page_code_element(
        &mut self,
        page: Uuid,
        size: Option<Uuid>,
        parent_id: Option<&str>,
        id: &str,
        tag: &str,
        text: &str,
        rect: Rect,
    ) -> Result<()> {
        let output = self.page(page)?.output;
        let code = self.edit_page_code(page, size)?.get_or_insert_with(|| crate::PageCode {
            html: "<!doctype html><html><body><main></main></body></html>\n".into(),
            css: String::new(),
            js: String::new(),
        });
        crate::code_index::insert_code_element(code, output, parent_id, id, tag, text, rect)
    }
}

fn missing(what: &str) -> Error {
    Error(format!("This {what} no longer exists."))
}

fn exists(found: bool, what: &str) -> Result<()> {
    if found { Ok(()) } else { Err(missing(what)) }
}

fn remove_record<T>(items: &mut Vec<T>, id: Uuid, key: fn(&T) -> Uuid, what: &str) -> Result<()> {
    exists(items.iter().any(|item| key(item) == id), what)?;
    items.retain(|item| key(item) != id);
    Ok(())
}

fn add_style<T>(styles: &mut Vec<T>, style: T, id: fn(&T) -> Uuid) -> Result<()> {
    let style_id = id(&style);
    ensure(
        !styles.iter().any(|existing| id(existing) == style_id),
        "This style already exists.",
    )?;
    styles.push(style);
    Ok(())
}

fn replace_style<T>(styles: &mut Vec<T>, style: T, id: fn(&T) -> Uuid) -> Result<()> {
    let style_id = id(&style);
    *styles
        .iter_mut()
        .find(|existing| id(existing) == style_id)
        .ok_or_else(|| missing("style"))? = style;
    Ok(())
}

impl Project {
    fn place_canvas(
        &mut self,
        placements: Vec<CanvasPlacement>,
        reference: Vec<ReferencePlacement>,
    ) -> Result<()> {
        for placement in placements {
            placement.place(&mut self.pages)?;
        }
        self.place_reference(reference)
    }
}

impl Project {
    fn ensure_new_size(&self, size_id: Uuid) -> Result<()> {
        ensure(
            self.pages.iter().all(|page| page.size(size_id).is_none()),
            "This size already exists.",
        )
    }

    fn remove_page_size(&mut self, page_id: Uuid, size_id: Uuid) -> Result<()> {
        let independent = self.independent_layouts();
        let page = self.page_mut(page_id)?;
        ensure(page.sizes.len() > 1, "A boundary keeps at least one size.")?;
        ensure(
            independent || page.base_size_id() != size_id,
            "The base size cannot be removed.",
        )?;
        exists(page.size(size_id).is_some(), "size")?;
        page.sizes.retain(|size| size.id != size_id);
        if independent {
            return Ok(());
        }
        for element in page.elements.iter_mut() {
            clear_size_overrides(element, size_id);
        }
        for definition in self.linked.values_mut() {
            clear_size_overrides(&mut definition.master, size_id);
        }
        Ok(())
    }
}

fn clear_size_overrides(element: &mut Element, size_id: Uuid) {
    element.overrides.remove(&size_id);
    for child in &mut element.children {
        clear_size_overrides(child, size_id);
    }
}
