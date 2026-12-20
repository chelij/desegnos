use crate::model::normalized_swatch;
use crate::{
    Error, Result, attachments::RequestAttachment, element_edit::ElementMove,
    element_edit::ElementPatch, elements::Element, elements::LinkedPasteInstance,
    limits::MAX_NAMED_VIEWS, model::BoundaryKind, model::Brief,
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
    UpdateSlideDeck {
        settings: crate::model::SlideDeckSettings,
    },
    SetComponentOverrides {
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
        overrides: crate::elements::ComponentOverrides,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture_data_uri: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        slot_id: Option<Uuid>,
    },
    ResetComponentOverrides {
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
    },
    UpdateDesignTokens {
        tokens: crate::model::DesignTokens,
    },
    ApplyExtractedStyles {
        colours: Vec<crate::model::ColourStyle>,
        text: Vec<crate::model::TextStyle>,
        tokens: crate::model::DesignTokens,
    },
    UpdateSiteSeo {
        seo: crate::model::SiteSeo,
    },
    UpdatePageSeo {
        page_id: Uuid,
        seo: crate::model::PageSeo,
    },
    UpdateElementSemantics {
        page_id: Uuid,
        size_id: Uuid,
        element_id: Uuid,
        #[serde(default)]
        html_tag: Option<Option<String>>,
        #[serde(default)]
        alt_text: Option<Option<String>>,
        #[serde(default)]
        link_new_tab: Option<bool>,
    },
    ProjectFindReplace {
        query: String,
        replacement: String,
        scope: String,
        #[serde(default)]
        case_sensitive: bool,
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
    SetRulerGuides {
        guides: Vec<crate::RulerGuide>,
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
    SetPageBackground {
        page_id: Uuid,
        background: String,
        #[serde(default)]
        style_id: Option<Uuid>,
    },
    SetPageOutput {
        page_id: Uuid,
        output: OutputType,
    },
    SetPageAppearance {
        page_id: Uuid,
        appearance: Option<crate::Appearance>,
    },
    ConvertLayoutLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        kind: crate::ElementKind,
        image: Option<Uuid>,
    },
    ReplaceLayoutArtwork {
        page_id: Uuid,
        size_id: Uuid,
        elements: crate::RootElements,
        code: Option<crate::PageCode>,
    },
    SetLayoutCode {
        page_id: Uuid,
        size_id: Uuid,
        code: crate::PageCode,
    },
    ApplyCodeDrafts {
        layouts: Vec<LayoutCodeDraft>,
    },
    PatchLayoutCss {
        page_id: Uuid,
        size_id: Uuid,
        selector_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        breakpoint_max_width: Option<u32>,
        declarations: BTreeMap<String, Option<String>>,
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
    SetLayoutCodeMode {
        page_id: Uuid,
        size_id: Uuid,
        selector_id: String,
        mode: crate::CodeLayoutMode,
        rect: Rect,
    },
    AdaptLayout {
        page_id: Uuid,
        source_size_id: Uuid,
        size_id: Uuid,
    },
    AdaptBoundaryToOutput {
        source_page_id: Uuid,
        source_size_id: Uuid,
        page: Page,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        selected_element_ids: Vec<Uuid>,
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
    // Inline agents choose semantic HTML placement in a separate staged edit.
    StageModelElements {
        page_id: Uuid,
        parent_id: Option<Uuid>,
        index: usize,
        elements: Vec<Element>,
        size_id: Option<Uuid>,
    },
    PasteAuthoredButton {
        page_id: Uuid,
        size_id: Uuid,
        artwork: Box<crate::AuthoredButtonCopy>,
        copy_id: Uuid,
        offset: f64,
    },
    RestoreAuthoredCut {
        page_id: Uuid,
        size_id: Uuid,
        html: CodeDraft,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        css: Option<CodeDraft>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        js: Option<CodeDraft>,
        insertions: Vec<CanvasInsertion>,
        pictures: BTreeMap<Uuid, String>,
    },
    PasteElements {
        page_id: Uuid,
        parent_id: Option<Uuid>,
        index: usize,
        elements: Vec<Element>,
        pictures: BTreeMap<Uuid, String>,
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

fn property_burst_key(
    page_id: Uuid,
    patches: &[ElementPatch],
    project: &Project,
) -> Option<String> {
    if patches.is_empty() {
        return None;
    }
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
        let existing = project
            .element(patch.id)
            .filter(|(page, _)| page.id == page_id)
            .map(|(_, element)| element);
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
            "{}:{:?}:{}",
            patch.id,
            patch.size_id,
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

/// Editor source changes carry their original contents so editing a tab cannot
/// overwrite a newer canvas edit or a change applied by a Request.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct CodeDraft {
    pub expected: String,
    pub text: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct LayoutCodeDraft {
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub html: Option<CodeDraft>,
    pub css: Option<CodeDraft>,
    pub js: Option<CodeDraft>,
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
                    .map(|movement| format!("{}:{:?}", movement.id, movement.size_id))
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
            Command::SetPageBackground { page_id, .. } => {
                Some(HistoryBurst::Property(format!("page-background:{page_id}")))
            }
            Command::SetLayoutCode {
                page_id, size_id, ..
            } => Some(HistoryBurst::Edit(format!(
                "layout-code:{page_id}:{size_id}"
            ))),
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
            Self::UpdateSlideDeck { .. } => "Updated slide deck settings",
            Self::SetComponentOverrides { .. } => "Updated component overrides",
            Self::ResetComponentOverrides { .. } => "Reset component overrides",
            Self::UpdateDesignTokens { .. } => "Updated design tokens",
            Self::ApplyExtractedStyles { .. } => "Extracted design tokens",
            Self::UpdateSiteSeo { .. } => "Updated site SEO",
            Self::UpdatePageSeo { .. } => "Updated page SEO",
            Self::UpdateElementSemantics { .. } => "Updated element semantics",
            Self::ProjectFindReplace { .. } => "Replaced across project",
            Self::RenameProject { .. } => "Renamed the project",
            Self::SetGrid { .. } => "Changed the grid",
            Self::SetGridSettings { .. } => "Changed the grid",
            Self::SetRulerGuides { .. } => "Changed ruler guides",
            Self::SetGenerationMode { .. } => "Changed the request scope",
            Self::UpdatePage { .. } => "Changed a boundary",
            Self::SetPageBackground { .. } => "Changed the background",
            Self::ConvertLayoutLayer { .. } => "Converted layer",
            Self::ReplaceLayoutArtwork { .. } => "Edited layout artwork",
            Self::SetLayoutCode { .. } | Self::ApplyCodeDrafts { .. } => "Edited page code",
            Self::PatchLayoutCss { .. } => "Styled element",
            Self::InsertLayoutCodeElement { .. } => "Added element",
            Self::SetLayoutCodeMode { .. } => "Changed layout mode",
            Self::SetPageOutput { .. } => "Changed a boundary's output",
            Self::SetPageAppearance { .. } => "Changed a page's mode",
            Self::AdaptLayout { .. } => "Adapted layout",
            Self::AdaptBoundaryToOutput { .. } => "Adapted boundary to format",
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
            Self::InsertElements { .. } | Self::StageModelElements { .. } => "Added elements",
            Self::RestoreAuthoredCut { .. } => "Pasted cut artwork",
            Self::PasteAuthoredButton { .. } => "Pasted authored artwork",
            Self::PasteCanvas { .. } => "Pasted items",
            Self::TransformCanvas { .. } => "Transformed items",
            Self::PasteElements { .. } => "Pasted elements",
            Self::ImportWebsite { .. } => "Imported a website",
            Self::UpdateElements { .. } => "Changed elements",
            Self::LinkElements { .. } => "Linked elements",
            Self::UnlinkElements { .. } => "Unlinked elements",
            Self::RemoveLinkedDefinition { .. } => "Removed a linked element",
            Self::PasteLayoutLinkedInstances { .. } => "Pasted linked elements",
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

fn stamp_linked_slot_ids_in_project(project: &mut Project) {
    let pairs: Vec<(Uuid, Uuid)> = project
        .pages
        .iter()
        .flat_map(|page| {
            page.sizes
                .iter()
                .filter(|size| size.code.is_some())
                .map(move |size| (page.id, size.id))
        })
        .collect();
    for (page_id, size_id) in pairs {
        let current_html = match project
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .and_then(|s| s.code.as_ref())
        {
            Some(code) => code.html.clone(),
            None => continue,
        };
        let stamped = crate::web_codegen::attach_linked_slot_ids_for_layout(
            project,
            page_id,
            size_id,
            &current_html,
        );
        if stamped != current_html
            && let Ok(page) = project.page_mut(page_id)
            && let Some(size) = page.size_mut(size_id)
            && let Some(code) = size.code.as_mut()
        {
            code.html = stamped;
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
        let mut boundary_resize = None;
        let mut local_layout: Option<(Uuid, Uuid)> = None;
        if !next.linked.is_empty()
            && matches!(
                command,
                Command::MoveElements { .. }
                    | Command::UpdateElements { .. }
                    | Command::InsertElements { .. }
                    | Command::RemoveElements { .. }
                    | Command::DeleteItems { .. }
                    | Command::SetComponentOverrides { .. }
            )
        {
            stamp_linked_slot_ids_in_project(&mut next);
        }
        match command {
            Command::AddColourStyle { style } => {
                add_style(&mut next.styles.colours, style, |s| s.id)?
            }
            Command::UpdateColourStyle { style } => {
                let id = style.id;
                let next_value = style.value.clone();
                replace_style(&mut next.styles.colours, style, |s| s.id)?;
                sync_colour_style_dependents(&mut next, id, &next_value)?;
            }
            Command::RemoveColourStyle { id } => {
                if let Some(concrete) = next
                    .styles
                    .colours
                    .iter()
                    .find(|s| s.id == id)
                    .map(|s| s.value.clone())
                {
                    let needle = format!("var(--colour-{id})");
                    for page in &mut next.pages {
                        for size in &mut page.sizes {
                            if let Some(code) = size.code.as_mut()
                                && code.css.contains(&needle)
                            {
                                code.css = code.css.replace(&needle, &concrete);
                            }
                        }
                    }
                }
                next.detach_style(id, false)?;
                next.styles.colours.retain(|s| s.id != id);
            }
            Command::AddTextStyle { style } => add_style(&mut next.styles.text, style, |s| s.id)?,
            Command::UpdateTextStyle { style } => {
                replace_style(&mut next.styles.text, style, |s| s.id)?
            }
            Command::RemoveTextStyle { id } => {
                next.detach_style(id, true)?;
                next.styles.text.retain(|s| s.id != id);
            }
            Command::UpdateSlideDeck { settings } => {
                next.styles.slide_deck = settings;
            }
            Command::SetComponentOverrides {
                page_id,
                size_id,
                element_id,
                mut overrides,
                picture_data_uri,
                slot_id,
            } => {
                if let Some(uri) = picture_data_uri {
                    let (pic_id, data) = crate::project_assets::store_picture_data(&uri)?;
                    next.pictures.insert(pic_id, data);
                    if let Some(sid) = slot_id {
                        overrides.children.entry(sid).or_default().image = Some(pic_id);
                    } else {
                        overrides.image = Some(pic_id);
                    }
                }
                let layout = next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .ok_or_else(|| missing("size"))?;
                let element = crate::elements::find_element_mut(&mut layout.elements, element_id)
                    .ok_or_else(|| missing("layer"))?;
                ensure(
                    element.link.is_some(),
                    "Only a linked component instance can have overrides.",
                )?;
                element.meta.component_overrides = overrides;
            }
            Command::ResetComponentOverrides {
                page_id,
                size_id,
                element_id,
            } => {
                let layout = next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .ok_or_else(|| missing("size"))?;
                let element = crate::elements::find_element_mut(&mut layout.elements, element_id)
                    .ok_or_else(|| missing("layer"))?;
                ensure(
                    element.link.is_some(),
                    "Only a linked component instance can have overrides.",
                )?;
                element.meta.component_overrides = crate::elements::ComponentOverrides::default();
            }
            Command::UpdateDesignTokens { tokens } => {
                next.styles.tokens = tokens;
            }
            Command::ApplyExtractedStyles {
                colours,
                text,
                tokens,
            } => {
                let remaining_colours = crate::limits::MAX_PROJECT_STYLES
                    .saturating_sub(next.styles.colours.len());
                next.styles
                    .colours
                    .extend(colours.into_iter().take(remaining_colours));
                let remaining_text = crate::limits::MAX_PROJECT_STYLES
                    .saturating_sub(next.styles.text.len());
                next.styles.text.extend(text.into_iter().take(remaining_text));
                let used_tokens = next.styles.tokens.spacing.len()
                    + next.styles.tokens.radii.len()
                    + next.styles.tokens.shadows.len()
                    + next.styles.tokens.dark_colours.len();
                let mut budget = crate::limits::MAX_PROJECT_STYLES.saturating_sub(used_tokens);
                for entry in tokens.spacing {
                    if budget == 0 {
                        break;
                    }
                    next.styles.tokens.spacing.push(entry);
                    budget -= 1;
                }
                for entry in tokens.radii {
                    if budget == 0 {
                        break;
                    }
                    next.styles.tokens.radii.push(entry);
                    budget -= 1;
                }
                for entry in tokens.shadows {
                    if budget == 0 {
                        break;
                    }
                    next.styles.tokens.shadows.push(entry);
                    budget -= 1;
                }
            }
            Command::UpdateSiteSeo { seo } => {
                next.styles.site_seo = seo;
            }
            Command::UpdatePageSeo { page_id, seo } => {
                next.page(page_id)?;
                if seo.is_empty() {
                    next.styles.page_seo.remove(&page_id);
                } else {
                    next.styles.page_seo.insert(page_id, seo);
                }
            }
            Command::UpdateElementSemantics {
                page_id,
                size_id,
                element_id,
                html_tag,
                alt_text,
                link_new_tab,
            } => {
                let layout = next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .ok_or_else(|| missing("size"))?;
                let element = crate::elements::find_element_mut(&mut layout.elements, element_id)
                    .ok_or_else(|| missing("layer"))?;
                if let Some(tag) = html_tag {
                    element.meta.html_tag = tag
                        .map(|value| value.trim().to_ascii_lowercase())
                        .filter(|value| !value.is_empty());
                }
                if let Some(alt) = alt_text {
                    element.meta.alt_text = alt;
                }
                if let Some(new_tab) = link_new_tab {
                    element.meta.link_new_tab = new_tab;
                }
                local_layout = Some((page_id, size_id));
            }
            Command::ProjectFindReplace {
                query,
                replacement,
                scope,
                case_sensitive,
            } => {
                apply_project_find_replace(&mut next, &query, &replacement, &scope, case_sensitive);
            }
            Command::RenameProject { name } => next.name = name.trim().into(),
            Command::SetGrid { enabled } => next.show_grid = enabled,
            Command::SetGridSettings { settings } => next.grid_settings = settings,
            Command::SetRulerGuides { guides } => {
                // Guides change editor metadata, not artwork or its assets.
                next.ruler_guides = guides;
                next.validate()?;
                return Ok(next);
            }
            Command::SetGenerationMode { mode } => next.generation_mode = mode,
            Command::UpdatePage {
                page_id,
                name,
                path,
                background,
                included,
            } => {
                let mut bg_changed = false;
                let p = next.page_mut(page_id)?;
                p.name = name.trim().into();
                p.path = path;
                if p.background != background {
                    set_page_background(p, &background)?;
                    bg_changed = true;
                }
                p.included = included;
                if bg_changed {
                    next.styles.page_backgrounds.remove(&page_id);
                }
            }
            Command::SetPageBackground {
                page_id,
                background,
                style_id,
            } => {
                let effective = if let Some(id) = style_id {
                    let colour = next
                        .styles
                        .colours
                        .iter()
                        .find(|c| c.id == id)
                        .ok_or_else(|| Error("A colour style no longer exists.".into()))?;
                    colour.value.clone()
                } else {
                    background
                };
                set_page_background(next.page_mut(page_id)?, &effective)?;
                if let Some(id) = style_id {
                    next.styles.page_backgrounds.insert(page_id, id);
                } else {
                    next.styles.page_backgrounds.remove(&page_id);
                }
            }
            Command::ConvertLayoutLayer { page_id, size_id, id, kind, image } => {
                next.edit_layout_id(page_id, Some(size_id), [id])?;
                let layer = next.element_mut(id).ok_or_else(|| missing("layer"))?;
                ensure(
                    !layer.locked && layer.link.is_none() && layer.children.is_empty()
                        && layer.layout.is_free() && layer.url.is_none(),
                    "This layer cannot be converted directly.",
                )?;
                let allowed = match &kind {
                    crate::ElementKind::Button => image.is_none()
                        && matches!(layer.kind, crate::ElementKind::Box | crate::ElementKind::Text | crate::ElementKind::Button),
                    crate::ElementKind::Image => image.is_some()
                        && matches!(layer.kind, crate::ElementKind::Box | crate::ElementKind::Image),
                    _ => false,
                };
                ensure(allowed, "This layer cannot be converted to that kind.")?;
                layer.kind = kind;
                layer.image = image;
            }
            Command::ReplaceLayoutArtwork { page_id, size_id, elements, code } => {
                let target = next.page_mut(page_id)?.size_mut(size_id).ok_or_else(|| missing("size"))?;
                target.elements = elements;
                target.code = code.map(Into::into);
                next.prune_requests();
            }
            Command::SetLayoutCode {
                page_id,
                size_id,
                code,
            } => {
                next.set_layout_code(page_id, size_id, code)?;
                local_layout = Some((page_id, size_id));
            }
            Command::ApplyCodeDrafts { layouts } => {
                for draft in layouts {
                    let page = next.page(draft.page_id)?;
                    let layout = page.size(draft.size_id).ok_or_else(|| missing("layout"))?;
                    let name = format!("{} · {}", page.name, layout.label);
                    let mut code = crate::generate_layout_code(&next, draft.page_id, draft.size_id)?;
                    let before = code.clone();
                    for (tab, field, edit) in [
                        ("HTML", &mut code.html, draft.html),
                        ("CSS", &mut code.css, draft.css),
                        ("JS", &mut code.js, draft.js),
                    ] {
                        let Some(edit) = edit else { continue };
                        if *field != edit.expected && *field != edit.text {
                            return Err(Error(format!(
                                "{name} ({tab}) changed since you started editing. Your draft is still in Code. Copy it before reloading the current source."
                            )));
                        }
                        *field = edit.text;
                    }
                    if code != before {
                        next.set_layout_code(draft.page_id, draft.size_id, code)?;
                    }
                }
            }
            Command::PatchLayoutCss {
                page_id,
                size_id,
                selector_id,
                breakpoint_max_width,
                declarations,
            } => {
                next.patch_page_code_css(
                    page_id,
                    size_id,
                    &selector_id,
                    breakpoint_max_width,
                    &declarations,
                )?;
                local_layout = Some((page_id, size_id));
            }
            Command::InsertLayoutCodeElement {
                page_id,
                size_id,
                parent_id,
                element_id,
                tag,
                text,
                rect,
            } => {
                next.insert_page_code_element(
                    (page_id, size_id),
                    parent_id.as_deref(),
                    &element_id,
                    &tag,
                    &text,
                    rect,
                )?;
                local_layout = Some((page_id, size_id));
            }
            Command::SetLayoutCodeMode {
                page_id,
                size_id,
                selector_id,
                mode,
                rect,
            } => {
                let patch = crate::code_index::layout_mode_switch_patch(mode, rect);
                next.patch_page_code_css(page_id, size_id, &selector_id, None, &patch)?;
                local_layout = Some((page_id, size_id));
            }
            Command::SetPageOutput { page_id, output } => {
                next.page_mut(page_id)?.output = output;
            }
            Command::SetPageAppearance {
                page_id,
                appearance,
            } => {
                let page = next.page_mut(page_id)?;
                page.appearance = appearance;
                sync_generated_appearance(page);
            }
            Command::AdaptLayout {
                page_id,
                source_size_id,
                size_id,
            } => {
                let adapted = crate::copy_into_layout(&next, page_id, source_size_id, size_id)?;
                *next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .expect("validated layout") = adapted;
                next.prune_requests();
            }
            Command::AdaptBoundaryToOutput {
                source_page_id,
                source_size_id,
                mut page,
                selected_element_ids,
            } => {
                let dest = page
                    .sizes
                    .first()
                    .cloned()
                    .ok_or_else(|| Error("Destination boundary needs at least one size.".into()))?;
                let source_elements = next
                    .page(source_page_id)?
                    .size(source_size_id)
                    .ok_or_else(|| missing("size"))?
                    .elements
                    .clone();
                let mut adapted =
                    crate::duplicate_layout(&next, source_page_id, source_size_id, dest)?;
                if !selected_element_ids.is_empty() {
                    let selected_set: BTreeSet<Uuid> =
                        selected_element_ids.into_iter().collect();
                    let mut id_map = std::collections::BTreeMap::new();
                    fn map_ids(
                        src: &[Element],
                        dst: &[Element],
                        out: &mut std::collections::BTreeMap<Uuid, Uuid>,
                    ) {
                        for (s, d) in src.iter().zip(dst.iter()) {
                            out.insert(s.id, d.id);
                            map_ids(&s.children, &d.children, out);
                        }
                    }
                    map_ids(&source_elements, &adapted.elements, &mut id_map);
                    let remapped_selected: BTreeSet<Uuid> = selected_set
                        .iter()
                        .filter_map(|id| id_map.get(id).copied())
                        .collect();
                    if !remapped_selected.is_empty() {
                        fn collect_selected(
                            elements: &[Element],
                            selected: &BTreeSet<Uuid>,
                            out: &mut Vec<Element>,
                        ) {
                            for el in elements {
                                if selected.contains(&el.id) {
                                    out.push(el.clone());
                                } else {
                                    collect_selected(&el.children, selected, out);
                                }
                            }
                        }
                        let mut kept = Vec::new();
                        collect_selected(&adapted.elements, &remapped_selected, &mut kept);
                        if !kept.is_empty() {
                            fn collect_live_ids(elements: &[Element], out: &mut BTreeSet<Uuid>) {
                                for el in elements {
                                    out.insert(el.id);
                                    collect_live_ids(&el.children, out);
                                }
                            }
                            let mut live_ids = BTreeSet::new();
                            collect_live_ids(&kept, &mut live_ids);
                            adapted.elements = kept.into();
                            if let Some(code) = &adapted.code {
                                let mut next_code =
                                    if let Ok(Some((cleaned, _))) =
                                        crate::code_index::clean_orphaned_code(code, &live_ids)
                                    {
                                        cleaned
                                    } else {
                                        code.as_ref().clone()
                                    };
                                let doc = dom_query::Document::from(next_code.html.as_str());
                                let mut kept_nodes = std::collections::HashSet::new();
                                fn mark_descendants(
                                    node: dom_query::Node<'_>,
                                    kept: &mut std::collections::HashSet<dom_query::NodeId>,
                                ) {
                                    kept.insert(node.id);
                                    for child in node.children() {
                                        mark_descendants(child, kept);
                                    }
                                }
                                for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
                                    let matches_selected = ["data-d", "data-desegnos-id"]
                                        .into_iter()
                                        .filter_map(|attr| {
                                            node.attr(attr)
                                                .and_then(|v| Uuid::parse_str(&v).ok())
                                        })
                                        .any(|id| remapped_selected.contains(&id));
                                    if matches_selected {
                                        mark_descendants(*node, &mut kept_nodes);
                                        let mut anc = node.parent();
                                        while let Some(parent) = anc {
                                            kept_nodes.insert(parent.id);
                                            anc = parent.parent();
                                        }
                                    }
                                }
                                if !kept_nodes.is_empty() {
                                    fn prune_unkept(
                                        node: dom_query::Node<'_>,
                                        kept: &std::collections::HashSet<dom_query::NodeId>,
                                    ) {
                                        let children: Vec<_> = node.children();
                                        for child in children {
                                            if !child.is_element() {
                                                continue;
                                            }
                                            let is_resource = child.node_name().is_some_and(|n| {
                                                n.eq_ignore_ascii_case("script")
                                                    || n.eq_ignore_ascii_case("style")
                                            });
                                            if is_resource {
                                                continue;
                                            }
                                            if !kept.contains(&child.id) {
                                                child.remove_from_parent();
                                            } else {
                                                prune_unkept(child, kept);
                                            }
                                        }
                                    }
                                    if let Some(body) = doc.select("body").nodes().first() {
                                        prune_unkept(*body, &kept_nodes);
                                    }
                                    next_code.html = doc.html().to_string();
                                }
                                adapted.code = Some(next_code.into());
                            }
                        }
                    }
                }
                page.sizes[0] = adapted;
                next.pages.push(page);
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
                if size.code.is_some() && (width.is_some() || height.is_some() || kind.is_some()) {
                    boundary_resize = Some((page_id, size_id, width, height.is_some() || kind.is_some(), kind));
                }
                ensure(
                    p.viewport().validate().is_ok(),
                    "The base size must stay a valid viewport.",
                )?;
                next.place_canvas(moves, reference)?;
            }
            Command::CreateBoundary {
                page,
                after_page_id,
                moves,
                reference,
            } => {
                ensure(
                    !next.pages.iter().any(|existing| existing.id == page.id),
                    "This boundary already exists.",
                )?;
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
                let first_page = next.pages.is_empty();
                if first_page {
                    next.home_page_id = page_id;
                }
                next.pages.push(Page {
                    id: page_id,
                    name: name.trim().into(),
                    path: if first_page && path != "/" {
                        "/".into()
                    } else {
                        path
                    },
                    included: true,
                    output: OutputType::default(),
                    sizes: vec![size].into(),
                    background: crate::limits::DEFAULT_PAGE_BACKGROUND.into(),
                    appearance: None,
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
            Command::DuplicatePageSize {
                page_id,
                source_size_id,
                size,
                moves,
                reference,
            } => {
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
                    let (stored_id, data) = crate::project_assets::store_picture_data(&uri)?;
                    ensure(
                        stored_id == id,
                        "An imported picture failed its integrity check.",
                    )?;
                    next.pictures.insert(id, data);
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
                    let mut used = crate::element_edit::used_default_names(&next);
                    for size in &mut page.sizes {
                        crate::element_edit::assign_default_names(&mut size.elements, &mut used);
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
            } => next.insert_visible_elements(
                page_id,
                parent_id,
                index,
                elements,
                picture_data_uri,
                size_id,
            )?,
            Command::StageModelElements { page_id, parent_id, index, elements, size_id } => {
                next.insert_elements(page_id, parent_id, index, elements, None, size_id)?;
            }
            Command::PasteAuthoredButton { page_id, size_id, artwork, copy_id, offset } => {
                next.paste_authored_button(page_id, size_id, *artwork, copy_id, offset)?;
            }
            Command::RestoreAuthoredCut { page_id, size_id, html, css, js, insertions, pictures } => {
                ensure(!insertions.is_empty(), "There is no cut artwork to restore.")?;
                let current = next.edit_layout_code(page_id, size_id)?
                    .as_ref().ok_or_else(|| missing("authored layout"))?;
                ensure(current.html == html.expected,
                    "The layout’s HTML changed after cutting. Undo the cut to recover the original artwork.")?;
                let restored_source = |source: &str, cut: Option<CodeDraft>, tab: &str| -> Result<Option<String>> {
                    let Some(cut) = cut else { return Ok(None) };
                    let tail = source.strip_prefix(&cut.expected).ok_or_else(|| Error(format!(
                        "The layout’s {tab} changed after cutting. Undo the cut to recover the original artwork."
                    )))?;
                    // Restore the removed source without dropping text appended since the cut.
                    Ok(Some(format!("{}{tail}", cut.text)))
                };
                let css = restored_source(&current.css, css, "CSS")?;
                let js = restored_source(&current.js, js, "JS")?;
                next.store_pasted_pictures(pictures)?;
                for insertion in insertions {
                    ensure(insertion.page_id == page_id && insertion.size_id == Some(size_id),
                        "Paste this artwork into the layout it was cut from.")?;
                    next.insert_original_elements(page_id, insertion.parent_id, insertion.index,
                        insertion.elements, Some(size_id))?;
                }
                let code = next.edit_layout_code(page_id, size_id)?.as_mut().expect("checked above");
                code.html = html.text;
                if let Some(css) = css { code.css = css; }
                if let Some(js) = js { code.js = js; }
            }
            Command::PasteElements {
                page_id,
                parent_id,
                index,
                elements,
                pictures,
                size_id,
            } => {
                next.store_pasted_pictures(pictures)?;
                next.insert_visible_elements(page_id, parent_id, index, elements, None, size_id)?;
            }
            Command::PasteCanvas {
                insertions,
                reference,
                requests,
                pictures,
            } => {
                ensure(
                    !insertions.is_empty() || !reference.is_empty() || !requests.is_empty(),
                    "Choose canvas items to paste.",
                )?;
                next.store_pasted_pictures(pictures)?;
                for insertion in insertions {
                    next.insert_visible_elements(
                        insertion.page_id,
                        insertion.parent_id,
                        insertion.index,
                        insertion.elements,
                        None,
                        insertion.size_id,
                    )?;
                }
                for item in reference {
                    next.add_reference_item(item, None)?;
                }
                for request in requests {
                    next.add_request(request)?;
                }
            }
            Command::TransformCanvas {
                elements,
                reference,
            } => {
                ensure(
                    !elements.is_empty() || !reference.is_empty(),
                    "Select items to transform.",
                )?;
                let single_page = reference.is_empty() && elements.len() == 1;
                for (page, patches) in elements {
                    let size = next.update_elements_scoped(page, patches)?;
                    if single_page {
                        local_layout = size.map(|size_id| (page, size_id));
                    }
                }
                for (id, rect) in reference {
                    next.update_reference_item(id, Some(rect), None, None, None, None)?;
                }
            }
            Command::UpdateElements { page_id, patches } => {
                local_layout = next
                    .update_elements_scoped(page_id, patches)?
                    .map(|size_id| (page_id, size_id));
            }
            Command::LinkElements { ids, source_id } => next.link_elements(ids, source_id)?,
            Command::UnlinkElements { ids } => next.unlink_elements(ids)?,
            Command::RemoveLinkedDefinition { id } => next.remove_linked_definition(id)?,
            Command::PasteLayoutLinkedInstances {
                page_id,
                size_id,
                items,
            } => {
                next.paste_linked_instances(page_id, size_id, items)?;
            }
            Command::NudgeElements { moves, dx, dy } => {
                local_layout = next.nudge_elements(moves, dx, dy)?;
            }
            Command::StackElements { page_id, ids } => next.stack_elements(page_id, ids)?,
            Command::MoveElements { moves } => {
                local_layout = next.move_elements(moves)?;
            }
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
                let mut by_layout = BTreeMap::<(Uuid, Uuid), Vec<Uuid>>::new();
                for (page_id, element_id) in elements {
                    let size = next.edit_layout_id(page_id, None, [element_id])?;
                    by_layout
                        .entry((page_id, size))
                        .or_default()
                        .push(element_id);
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
        crate::text_layout::sync_layout_fit_rects(self, &mut next);
        if let Some((page_id, size_id)) = local_layout {
            next.validate_layout(page_id, size_id)?;
        } else {
            next.validate()?;
        }
        if let Some((page_id, size_id, width, resized_height, kind)) = boundary_resize {
            let page = next.page(page_id)?;
            let size = page.size(size_id).ok_or_else(|| missing("size"))?;
            let height = resized_height.then(|| {
                let elements = crate::elements::resolve_layout_elements(&next, page, size_id);
                crate::web_codegen::boundary_height(size, &elements)
            });
            if let Some(code) = next.edit_layout_code(page_id, size_id)? {
                crate::page_code::resize_generated_boundary(code, width, height, kind);
            }
        }
        Ok(next)
    }

    fn edit_layout_code(
        &mut self,
        page: Uuid,
        size: Uuid,
    ) -> Result<&mut Option<crate::SharedPageCode>> {
        self.page_mut(page)?
            .size_mut(size)
            .map(|size| &mut size.code)
            .ok_or_else(|| missing("layout"))
    }

    fn set_layout_code(&mut self, page: Uuid, size: Uuid, code: crate::PageCode) -> Result<()> {
        let generated_baseline = if self
            .page(page)?
            .size(size)
            .ok_or_else(|| missing("layout"))?
            .code
            .is_none()
        {
            crate::generate_layout_code(self, page, size).ok()
        } else {
            None
        };
        let layout = self
            .page_mut(page)?
            .size_mut(size)
            .ok_or_else(|| missing("layout"))?;
        let old = layout.code.as_deref().or(generated_baseline.as_ref());
        let old_html = old.map(|c| c.html.as_str()).unwrap_or("");
        let old_css = old.map(|c| c.css.as_str()).unwrap_or("");
        let layout_width = f64::from(layout.width);
        crate::authored_geometry::sync_from_code_for_width(
            old_html,
            old_css,
            &code.html,
            &code.css,
            layout_width,
            &mut layout.elements,
        );
        layout.code = Some(code.into());
        Ok(())
    }

    fn patch_page_code_css(
        &mut self,
        page: Uuid,
        size: Uuid,
        selector_id: &str,
        breakpoint: Option<u32>,
        declarations: &BTreeMap<String, Option<String>>,
    ) -> Result<()> {
        let code = self
            .edit_layout_code(page, size)?
            .get_or_insert_with(crate::SharedPageCode::default);
        code.css =
            crate::page_code::patch_managed_css(&code.css, selector_id, breakpoint, declarations);
        Ok(())
    }

    fn insert_page_code_element(
        &mut self,
        (page, size): (Uuid, Uuid),
        parent_id: Option<&str>,
        id: &str,
        tag: &str,
        text: &str,
        rect: Rect,
    ) -> Result<()> {
        let output = self.page(page)?.output;
        let code = self
            .edit_layout_code(page, size)?
            .get_or_insert_with(|| {
                crate::PageCode {
                    html: "<!doctype html><html><body><main></main></body></html>\n".into(),
                    css: String::new(),
                    js: String::new(),
                }
                .into()
            });
        crate::code_index::insert_code_element(code, output, parent_id, id, tag, text, rect)
    }
}

fn sync_colour_style_dependents(project: &mut Project, style_id: Uuid, value: &str) -> Result<()> {
    let linked_pages: Vec<Uuid> = project
        .styles
        .page_backgrounds
        .iter()
        .filter_map(|(&page_id, &sid)| (sid == style_id).then_some(page_id))
        .collect();
    for page_id in linked_pages {
        if let Ok(page) = project.page_mut(page_id) {
            set_page_background(page, value)?;
        }
    }
    fn collect_tinted(elements: &[crate::Element], style_id: Uuid, out: &mut Vec<crate::Element>) {
        for el in elements {
            if el.style.references.tint == Some(style_id)
                && el.style.color_filter.is_some_and(|f| {
                    matches!(f.kind, crate::elements::ColorFilterKind::Tint(_))
                })
            {
                out.push(el.clone());
            }
            collect_tinted(&el.children, style_id, out);
        }
    }
    let styles = project.styles.clone();
    for page in &mut project.pages {
        for size in &mut page.sizes {
            let Some(code) = size.code.as_mut().filter(|c| !c.html.trim().is_empty()) else {
                continue;
            };
            let mut tinted = Vec::new();
            collect_tinted(&size.elements, style_id, &mut tinted);
            if tinted.is_empty() {
                continue;
            }
            let hooks = crate::authored_geometry::HtmlHookIndex::parse(&code.html);
            for mut el in tinted {
                if hooks.hook(el.id).ok() != Some(crate::authored_geometry::Hook::Author) {
                    continue;
                }
                styles.resolve(&mut el.style);
                if let Some(filter) = el.style.color_filter.filter(|f| f.strength > 0.001)
                    && let Some(tint_id) = filter.tint_id()
                {
                    let mut changes = BTreeMap::new();
                    changes.insert("filter".into(), Some(format!("url(#{tint_id})")));
                    crate::page_code::patch_inspector_css(&mut code.css, el.id, changes);
                }
            }
        }
    }
    Ok(())
}

fn set_page_background(page: &mut Page, background: &str) -> Result<()> {
    ensure(
        crate::limits::is_page_background(background),
        "Boundary background must be a hex colour or transparent.",
    )?;
    let previous_scheme = page.color_scheme();
    page.background = if background == "transparent" {
        background.into()
    } else {
        normalized_swatch(background)
    };
    for code in page.sizes.iter_mut().filter_map(|size| size.code.as_mut()) {
        crate::page_code::set_generated_background(code, &page.background);
    }
    if previous_scheme != page.color_scheme() {
        sync_generated_appearance(page);
    }
    Ok(())
}

fn sync_generated_appearance(page: &mut Page) {
    let scheme = page.color_scheme();
    for code in page.sizes.iter_mut().filter_map(|size| size.code.as_mut()) {
        crate::page_code::set_generated_appearance(code, scheme);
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

fn replace_style<T>(styles: &mut [T], style: T, id: fn(&T) -> Uuid) -> Result<()> {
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
        let page = self.page_mut(page_id)?;
        ensure(page.sizes.len() > 1, "A boundary keeps at least one size.")?;
        exists(page.size(size_id).is_some(), "size")?;
        page.sizes.retain(|size| size.id != size_id);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFindMatch {
    pub page_id: Uuid,
    pub size_id: Option<Uuid>,
    pub element_id: Option<Uuid>,
    pub location: String,
    pub field: &'static str,
    pub preview: String,
}

fn contains_query(haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    if case_sensitive {
        haystack.contains(needle)
    } else {
        haystack.to_lowercase().contains(&needle.to_lowercase())
    }
}

fn replace_query(haystack: &str, needle: &str, replacement: &str, case_sensitive: bool) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }
    if case_sensitive {
        return haystack.replace(needle, replacement);
    }
    let lower_hay = haystack.to_lowercase();
    let lower_needle = needle.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut start = 0;
    while let Some(pos) = lower_hay[start..].find(&lower_needle) {
        let abs = start + pos;
        let end = abs + lower_needle.len();
        if haystack.is_char_boundary(abs) && haystack.is_char_boundary(end) {
            out.push_str(&haystack[start..abs]);
            out.push_str(replacement);
            start = end;
        } else {
            break;
        }
    }
    out.push_str(&haystack[start..]);
    out
}

fn html_starts_with_ascii_ci(bytes: &[u8], pos: usize, needle: &[u8]) -> bool {
    bytes
        .get(pos..pos + needle.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
}

fn html_find_ascii_ci(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(bytes.len()));
    }
    let end = bytes.len().checked_sub(needle.len())?;
    if from > end {
        return None;
    }
    (from..=end).find(|&pos| bytes[pos..pos + needle.len()].eq_ignore_ascii_case(needle))
}

fn html_skip_tag(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start;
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
            return Some(j);
        }
        j += 1;
    }
    None
}

fn html_matches_open_tag(bytes: &[u8], pos: usize, tag_name: &[u8]) -> bool {
    bytes.get(pos) == Some(&b'<')
        && html_starts_with_ascii_ci(bytes, pos + 1, tag_name)
        && bytes
            .get(pos + 1 + tag_name.len())
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
}

fn html_raw_element_bounds(
    bytes: &[u8],
    tag_start: usize,
    tag_name: &[u8],
) -> Option<(usize, usize, usize)> {
    let open_gt = html_skip_tag(bytes, tag_start + 1 + tag_name.len())?;
    let body_start = open_gt + 1;
    let mut close_needle = Vec::with_capacity(2 + tag_name.len());
    close_needle.extend_from_slice(b"</");
    close_needle.extend_from_slice(tag_name);
    let mut search = body_start;
    while let Some(close_pos) = html_find_ascii_ci(bytes, search, &close_needle) {
        let after = close_pos + close_needle.len();
        if bytes
            .get(after)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
        {
            let element_end = bytes[after..]
                .iter()
                .position(|&b| b == b'>')
                .map_or(bytes.len(), |off| after + off + 1);
            return Some((body_start, close_pos, element_end));
        }
        search = after;
    }
    Some((body_start, bytes.len(), bytes.len()))
}

fn html_skip_raw_element(bytes: &[u8], tag_start: usize, tag_name: &[u8]) -> usize {
    html_raw_element_bounds(bytes, tag_start, tag_name).map_or(bytes.len(), |(_, _, end)| end)
}

fn html_text_node_ranges(html: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = html.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    let mut text_start = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html_starts_with_ascii_ci(bytes, i, b"<!--") {
            if i > text_start {
                ranges.push(text_start..i);
            }
            i = html_find_ascii_ci(bytes, i + 4, b"-->")
                .map_or(bytes.len(), |pos| pos + 3);
            text_start = i;
            continue;
        }
        if let Some(&raw_tag) = [b"script".as_slice(), b"style".as_slice()]
            .iter()
            .find(|&&tag| html_matches_open_tag(bytes, i, tag))
        {
            if i > text_start {
                ranges.push(text_start..i);
            }
            i = html_skip_raw_element(bytes, i, raw_tag);
            text_start = i;
            continue;
        }
        if let Some(&rcdata_tag) = [b"textarea".as_slice(), b"title".as_slice()]
            .iter()
            .find(|&&tag| html_matches_open_tag(bytes, i, tag))
        {
            if i > text_start {
                ranges.push(text_start..i);
            }
            if let Some((body_start, body_end, element_end)) =
                html_raw_element_bounds(bytes, i, rcdata_tag)
            {
                if body_end > body_start {
                    ranges.push(body_start..body_end);
                }
                i = element_end;
            } else {
                i = bytes.len();
            }
            text_start = i;
            continue;
        }
        if bytes
            .get(i + 1)
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'))
            && let Some(gt) = html_skip_tag(bytes, i + 1)
        {
            if i > text_start {
                ranges.push(text_start..i);
            }
            i = gt + 1;
            text_start = i;
            continue;
        }
        i += 1;
    }
    if text_start < bytes.len() {
        ranges.push(text_start..bytes.len());
    }
    ranges
}

fn html_url_attr_value_ranges(html: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = html.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html_starts_with_ascii_ci(bytes, i, b"<!--") {
            i = html_find_ascii_ci(bytes, i + 4, b"-->")
                .map_or(bytes.len(), |pos| pos + 3);
            continue;
        }
        if let Some(&skip_tag) = [
            b"script".as_slice(),
            b"style".as_slice(),
            b"textarea".as_slice(),
            b"title".as_slice(),
        ]
        .iter()
        .find(|&&tag| html_matches_open_tag(bytes, i, tag))
        {
            i = html_skip_raw_element(bytes, i, skip_tag);
            continue;
        }
        if !bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic) {
            if bytes
                .get(i + 1)
                .is_some_and(|b| matches!(b, b'/' | b'!' | b'?'))
                && let Some(gt) = html_skip_tag(bytes, i + 1)
            {
                i = gt + 1;
                continue;
            }
            i += 1;
            continue;
        }
        let Some(gt) = html_skip_tag(bytes, i + 1) else {
            break;
        };
        let mut j = i + 1;
        while j < gt && !bytes[j].is_ascii_whitespace() && bytes[j] != b'/' {
            j += 1;
        }
        while j < gt {
            while j < gt && (bytes[j].is_ascii_whitespace() || bytes[j] == b'/') {
                j += 1;
            }
            if j >= gt {
                break;
            }
            let name_start = j;
            while j < gt && !bytes[j].is_ascii_whitespace() && bytes[j] != b'=' && bytes[j] != b'/'
            {
                j += 1;
            }
            let name = &bytes[name_start..j];
            let is_url_attr = name.eq_ignore_ascii_case(b"href")
                || name.eq_ignore_ascii_case(b"src")
                || name.eq_ignore_ascii_case(b"action");
            while j < gt && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < gt && bytes[j] == b'=' {
                j += 1;
                while j < gt && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < gt && (bytes[j] == b'"' || bytes[j] == b'\'') {
                    let quote = bytes[j];
                    j += 1;
                    let val_start = j;
                    while j < gt && bytes[j] != quote {
                        j += 1;
                    }
                    if is_url_attr && j > val_start {
                        ranges.push(val_start..j);
                    }
                    if j < gt {
                        j += 1;
                    }
                } else {
                    let val_start = j;
                    while j < gt && !bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if is_url_attr && j > val_start {
                        ranges.push(val_start..j);
                    }
                }
            }
        }
        i = gt + 1;
    }
    ranges
}

fn replace_in_ranges(
    source: &str,
    ranges: &[std::ops::Range<usize>],
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> String {
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;
    for range in ranges {
        out.push_str(&source[cursor..range.start]);
        let slice = &source[range.clone()];
        if contains_query(slice, query, case_sensitive) {
            out.push_str(&replace_query(slice, query, replacement, case_sensitive));
        } else {
            out.push_str(slice);
        }
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    out
}

fn html_contains_in_scope(html: &str, query: &str, scope: &str, case_sensitive: bool) -> bool {
    match scope {
        "text" => html_text_node_ranges(html)
            .into_iter()
            .any(|r| contains_query(&html[r], query, case_sensitive)),
        "url" => html_url_attr_value_ranges(html)
            .into_iter()
            .any(|r| contains_query(&html[r], query, case_sensitive)),
        "all" => contains_query(html, query, case_sensitive),
        _ => false,
    }
}

fn html_replace_in_scope(
    html: &str,
    query: &str,
    replacement: &str,
    scope: &str,
    case_sensitive: bool,
) -> String {
    match scope {
        "text" => {
            let ranges = html_text_node_ranges(html);
            replace_in_ranges(html, &ranges, query, replacement, case_sensitive)
        }
        "url" => {
            let ranges = html_url_attr_value_ranges(html);
            replace_in_ranges(html, &ranges, query, replacement, case_sensitive)
        }
        "all" => replace_query(html, query, replacement, case_sensitive),
        _ => html.to_string(),
    }
}

fn collect_element_matches(
    page_id: Uuid,
    size_id: Uuid,
    loc_prefix: &str,
    elements: &[crate::elements::Element],
    query: &str,
    scope: &str,
    case_sensitive: bool,
    out: &mut Vec<ProjectFindMatch>,
) {
    let want_text = matches!(scope, "all" | "text");
    let want_url = matches!(scope, "all" | "url");
    let want_colour = matches!(scope, "all" | "colour");
    for el in elements {
        let location = format!(
            "{loc_prefix} / {}",
            el.name.as_deref().unwrap_or("Layer")
        );
        if want_text && contains_query(&el.text, query, case_sensitive) {
            out.push(ProjectFindMatch {
                page_id,
                size_id: Some(size_id),
                element_id: Some(el.id),
                location: location.clone(),
                field: "text",
                preview: el.text.clone(),
            });
        }
        if want_url {
            if let Some(link) = el.url.as_deref()
                && contains_query(link, query, case_sensitive)
            {
                out.push(ProjectFindMatch {
                    page_id,
                    size_id: Some(size_id),
                    element_id: Some(el.id),
                    location: location.clone(),
                    field: "url",
                    preview: link.to_string(),
                });
            }
        }
        if want_colour {
            let colour_fields: [(&'static str, Option<&str>); 4] = [
                ("fill", el.style.fill.as_deref()),
                ("stroke", el.style.stroke.color.as_deref()),
                ("text colour", Some(el.style.text_style.color.as_str())),
                ("shadow", el.style.shadow.color.as_deref()),
            ];
            for (field, val) in colour_fields {
                if let Some(v) = val
                    && contains_query(v, query, false)
                {
                    out.push(ProjectFindMatch {
                        page_id,
                        size_id: Some(size_id),
                        element_id: Some(el.id),
                        location: location.clone(),
                        field,
                        preview: v.to_string(),
                    });
                }
            }
            for shadow in &el.style.shadows {
                if let Some(v) = shadow.color.as_deref()
                    && contains_query(v, query, false)
                {
                    out.push(ProjectFindMatch {
                        page_id,
                        size_id: Some(size_id),
                        element_id: Some(el.id),
                        location: location.clone(),
                        field: "shadow",
                        preview: v.to_string(),
                    });
                }
            }
        }
        collect_element_matches(
            page_id,
            size_id,
            &location,
            &el.children,
            query,
            scope,
            case_sensitive,
            out,
        );
    }
}

pub fn project_find_matches(
    project: &Project,
    query: &str,
    scope: &str,
    case_sensitive: bool,
) -> Vec<ProjectFindMatch> {
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let want_colour = matches!(scope, "all" | "colour");
    for page in &project.pages {
        if want_colour && contains_query(&page.background, query, false) {
            out.push(ProjectFindMatch {
                page_id: page.id,
                size_id: None,
                element_id: None,
                location: page.name.clone(),
                field: "background",
                preview: page.background.clone(),
            });
        }
        for size in &page.sizes {
            let loc = format!("{} ({})", page.name, size.label);
            collect_element_matches(
                page.id,
                size.id,
                &loc,
                &size.elements,
                query,
                scope,
                case_sensitive,
                &mut out,
            );
            if let Some(code) = size.code.as_ref() {
                if matches!(scope, "all" | "text" | "url")
                    && html_contains_in_scope(&code.html, query, scope, case_sensitive)
                {
                    out.push(ProjectFindMatch {
                        page_id: page.id,
                        size_id: Some(size.id),
                        element_id: None,
                        location: loc.clone(),
                        field: "html",
                        preview: "Authored HTML".into(),
                    });
                }
                if matches!(scope, "all" | "colour" | "url")
                    && contains_query(&code.css, query, scope != "colour" && case_sensitive)
                {
                    out.push(ProjectFindMatch {
                        page_id: page.id,
                        size_id: Some(size.id),
                        element_id: None,
                        location: loc,
                        field: "css",
                        preview: "Authored CSS".into(),
                    });
                }
            }
        }
    }
    out
}

fn replace_in_elements(
    elements: &mut [crate::elements::Element],
    query: &str,
    replacement: &str,
    scope: &str,
    case_sensitive: bool,
) {
    let want_text = matches!(scope, "all" | "text");
    let want_url = matches!(scope, "all" | "url");
    let want_colour = matches!(scope, "all" | "colour");
    for el in elements {
        if want_text && contains_query(&el.text, query, case_sensitive) {
            el.text = replace_query(&el.text, query, replacement, case_sensitive);
        }
        if want_url {
            if let Some(link) = el.url.as_mut()
                && contains_query(link, query, case_sensitive)
            {
                *link = replace_query(link, query, replacement, case_sensitive);
            }
        }
        if want_colour {
            if let Some(fill) = el.style.fill.as_mut()
                && contains_query(fill, query, false)
            {
                *fill = replace_query(fill, query, replacement, false);
            }
            if let Some(stroke) = el.style.stroke.color.as_mut()
                && contains_query(stroke, query, false)
            {
                *stroke = replace_query(stroke, query, replacement, false);
            }
            if contains_query(&el.style.text_style.color, query, false) {
                el.style.text_style.color =
                    replace_query(&el.style.text_style.color, query, replacement, false);
            }
            if let Some(shadow) = el.style.shadow.color.as_mut()
                && contains_query(shadow, query, false)
            {
                *shadow = replace_query(shadow, query, replacement, false);
            }
            for shadow in &mut el.style.shadows {
                if let Some(c) = shadow.color.as_mut()
                    && contains_query(c, query, false)
                {
                    *c = replace_query(c, query, replacement, false);
                }
            }
        }
        replace_in_elements(&mut el.children, query, replacement, scope, case_sensitive);
    }
}

fn apply_project_find_replace(
    project: &mut Project,
    query: &str,
    replacement: &str,
    scope: &str,
    case_sensitive: bool,
) {
    if query.is_empty() {
        return;
    }
    let want_colour = matches!(scope, "all" | "colour");
    if want_colour {
        for style in &mut project.styles.colours {
            if contains_query(&style.value, query, false) {
                style.value = replace_query(&style.value, query, replacement, false);
            }
        }
    }
    for page in project.pages.as_mut() {
        if want_colour && contains_query(&page.background, query, false) {
            page.background = replace_query(&page.background, query, replacement, false);
        }
        for size in page.sizes.as_mut() {
            replace_in_elements(
                size.elements.as_mut(),
                query,
                replacement,
                scope,
                case_sensitive,
            );
            if let Some(code) = size.code.as_mut() {
                if matches!(scope, "all" | "text" | "url")
                    && html_contains_in_scope(&code.html, query, scope, case_sensitive)
                {
                    code.html = html_replace_in_scope(
                        &code.html,
                        query,
                        replacement,
                        scope,
                        case_sensitive,
                    );
                }
                if matches!(scope, "all" | "colour" | "url")
                    && contains_query(&code.css, query, scope != "colour" && case_sensitive)
                {
                    code.css = replace_query(
                        &code.css,
                        query,
                        replacement,
                        scope != "colour" && case_sensitive,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod code_drafts_tests {
    use super::*;

    #[test]
    fn saves_dirty_tabs_on_separate_layouts_without_overwriting_newer_source() {
        let site = Project::new(
            "Drafts".into(),
            crate::Viewport { width: 1440, height: 920 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let desktop = site.pages[0].base_size();
        let desktop_id = desktop.id;
        let phone_id = Uuid::new_v4();
        let code = crate::PageCode {
            html: "<button>New serve-side text</button>".into(),
            css: "button { color: red; }".into(),
            js: "const old = true;".into(),
        };
        let site = site.apply(site.revision, Command::AddPageSize {
            page_id,
            size: PageSize {
                id: phone_id,
                label: "Phone".into(),
                x: 1600.,
                width: 390,
                code: Some((code.clone()).into()),
                ..desktop.clone()
            },
            moves: vec![],
            reference: vec![],
        }).unwrap();
        let site = site.apply(site.revision, Command::SetLayoutCode {
            page_id,
            size_id: desktop_id,
            code: code.clone(),
        }).unwrap();
        let mut edits = vec![
            LayoutCodeDraft {
                page_id,
                size_id: desktop_id,
                html: None,
                css: Some(CodeDraft {
                    expected: code.css.clone(),
                    text: "button { color: blue; }".into(),
                }),
                js: None,
            },
            LayoutCodeDraft {
                page_id,
                size_id: phone_id,
                html: Some(CodeDraft {
                    expected: "<button>Previous text</button>".into(),
                    text: "<button>My draft text</button>".into(),
                }),
                css: None,
                js: Some(CodeDraft {
                    expected: code.js.clone(),
                    text: "const phone = true;".into(),
                }),
            },
        ];
        let error = site.apply(site.revision, Command::ApplyCodeDrafts {
            layouts: edits.clone(),
        }).unwrap_err();
        assert!(error.to_string().contains("Phone (HTML) changed"));
        assert_eq!(site.pages[0].base_size().code.as_ref().unwrap(), &code);
        edits[1].html.as_mut().unwrap().expected.clone_from(&code.html);
        let applied = site.apply(site.revision, Command::ApplyCodeDrafts { layouts: edits }).unwrap();
        let desktop_code = applied.pages[0].base_size().code.as_ref().unwrap();
        let phone_code = applied.pages[0].size(phone_id).unwrap().code.as_ref().unwrap();
        assert_eq!(desktop_code.css, "button { color: blue; }");
        assert_eq!(desktop_code.html, code.html);
        assert_eq!(desktop_code.js, code.js);
        assert_eq!(phone_code.html, "<button>My draft text</button>");
        assert_eq!(phone_code.css, code.css);
        assert_eq!(phone_code.js, "const phone = true;");
        assert_eq!(applied.revision, site.revision + 1);
    }

    #[test]
    fn find_replace_text_scope_only_replaces_html_text_nodes_not_ids_urls_css_or_js() {
        let site = Project::new(
            "FindReplace".into(),
            crate::Viewport { width: 1440, height: 920 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let size_id = site.pages[0].base_size_id();
        let site = site
            .apply(
                site.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: r#"<div id="ship"><a href="/ship">ship</a></div>"#.into(),
                        css: "#ship { color: #111; }".into(),
                        js: "document.querySelector('#ship')?.click();".into(),
                    },
                },
            )
            .unwrap();

        let matches = project_find_matches(&site, "ship", "text", true);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].field, "html");

        let replaced = site
            .apply(
                site.revision,
                Command::ProjectFindReplace {
                    query: "ship".into(),
                    replacement: "send".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let code = replaced.pages[0].base_size().code.as_ref().unwrap();
        assert_eq!(code.html, r#"<div id="ship"><a href="/ship">send</a></div>"#);
        assert_eq!(code.css, "#ship { color: #111; }");
        assert_eq!(code.js, "document.querySelector('#ship')?.click();");

        // After replacing the text node, text-scope search should no longer match id/href.
        assert!(project_find_matches(&replaced, "ship", "text", true).is_empty());

        // URL scope should replace href without touching id or text.
        let url_replaced = replaced
            .apply(
                replaced.revision,
                Command::ProjectFindReplace {
                    query: "/ship".into(),
                    replacement: "/send".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let url_code = url_replaced.pages[0].base_size().code.as_ref().unwrap();
        assert_eq!(
            url_code.html,
            r#"<div id="ship"><a href="/send">send</a></div>"#
        );
    }

    #[test]
    fn find_replace_url_scope_preserves_literal_textarea_markup() {
        let site = Project::new(
            "TextareaUrlScope".into(),
            crate::Viewport { width: 1440, height: 920 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let size_id = site.pages[0].base_size_id();
        let site = site
            .apply(
                site.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: r#"<textarea><a href="/ship">ship</a></textarea><a href="/ship">ship</a>"#
                            .into(),
                        css: String::new(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();

        let replaced = site
            .apply(
                site.revision,
                Command::ProjectFindReplace {
                    query: "/ship".into(),
                    replacement: "/send".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let code = replaced.pages[0].base_size().code.as_ref().unwrap();
        assert_eq!(
            code.html,
            r#"<textarea><a href="/ship">ship</a></textarea><a href="/send">ship</a>"#
        );

        // Text scope treats textarea contents as text (not nested markup).
        let text_matches = project_find_matches(&replaced, "/ship", "text", true);
        assert_eq!(text_matches.len(), 1);
    }

    #[test]
    fn layout_local_commands_validate_layout_and_reject_invalid_edits() {
        let mut site = Project::new(
            "LocalVal".into(),
            crate::Viewport {
                width: 1280,
                height: 720,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let size_id = site.pages[0].sizes[0].id;
        let el = crate::empty_element(
            crate::ElementKind::Text,
            crate::Rect {
                x: 20.0,
                y: 20.0,
                width: 120.0,
                height: 40.0,
            },
        );
        let el_id = el.id;
        site.pages[0].sizes[0].elements.push(el);

        // Layout-local UpdateElements succeeds and updates text.
        site = site
            .apply(
                site.revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: el_id,
                        size_id: Some(size_id),
                        text: Some("Updated heading".into()),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        assert_eq!(site.pages[0].sizes[0].elements[0].text, "Updated heading");

        // Layout-local TransformCanvas without reference succeeds.
        site = site
            .apply(
                site.revision,
                Command::TransformCanvas {
                    elements: vec![(
                        page_id,
                        vec![crate::ElementPatch {
                            id: el_id,
                            size_id: Some(size_id),
                            rect: Some(crate::Rect {
                                x: 50.0,
                                y: 30.0,
                                width: 120.0,
                                height: 40.0,
                            }),
                            ..Default::default()
                        }],
                    )],
                    reference: vec![],
                },
            )
            .unwrap();
        assert_eq!(site.pages[0].sizes[0].elements[0].rect.x, 50.0);

        // Layout-local SetLayoutCode succeeds.
        site = site
            .apply(
                site.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: format!(r#"<main><p data-d="{el_id}">Updated heading</p></main>"#),
                        css: String::new(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        assert!(site.pages[0].sizes[0].code.is_some());

        // Invalid rect in layout-local UpdateElements is still rejected.
        let err = site
            .apply(
                site.revision,
                Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: el_id,
                        size_id: Some(size_id),
                        rect: Some(crate::Rect {
                            x: f64::NAN,
                            y: 0.0,
                            width: 100.0,
                            height: 40.0,
                        }),
                        ..Default::default()
                    }],
                },
            )
            .unwrap_err();
        assert!(!err.to_string().is_empty());
    }
}
