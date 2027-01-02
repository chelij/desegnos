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
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DocumentStructure {
    Group { group_id: Uuid, rects: BTreeMap<Uuid, Rect>, stack: bool },
    Mask { group_id: Uuid, mask_id: Uuid, bounds: Rect, rects: BTreeMap<Uuid, Rect>, path: crate::VectorPath },
    Ungroup { group_id: Uuid, rects: BTreeMap<Uuid, Rect> },
    Reparent {
        parent: Option<Uuid>,
        before: Vec<Uuid>,
        next: Option<Uuid>,
        rects: BTreeMap<Uuid, Rect>,
    },
    DetachLogicalMembers { members: Vec<Uuid> },
    AttachLogicalMembers {
        group_id: Uuid,
        members: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentSiblingOrder {
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub parent: Option<Uuid>,
    pub before: Vec<Uuid>,
    pub after: Vec<Uuid>,
    pub moving: Vec<Uuid>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    EditBatch {
        commands: Vec<Command>,
        #[serde(default)]
        nudge: bool,
    },
    AddColourStyle {
        style: ColourStyle,
    },
    UpdateColourStyle {
        style: ColourStyle,
    },
    RemoveColourStyle {
        id: Uuid,
    },
    SetColourStyleDark {
        id: Uuid,
        value: Option<String>,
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
    SetSlideTransitions {
        page_ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<crate::model::SlideTransition>,
    },
    DuplicateSlide {
        source_page_id: Uuid,
        source_size_id: Uuid,
        page: Page,
        #[serde(default)]
        moves: Vec<CanvasPlacement>,
        #[serde(default)]
        reference: Vec<ReferencePlacement>,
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
        code: Option<crate::SharedPageCode>,
    },
    SetLayoutCode {
        page_id: Uuid,
        size_id: Uuid,
        code: crate::PageCode,
    },
    ApplyCodeDrafts {
        layouts: Vec<LayoutCodeDraft>,
    },
    PublishCodeDrafts {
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
    PlaceDocumentLayers {
        page_id: Uuid,
        size_id: Uuid,
        placements: Vec<crate::DocumentPlacement>,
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
    SetAppearOnScroll {
        page_id: Uuid,
        size_id: Uuid,
        ids: Vec<Uuid>,
        #[serde(default)] settings: Option<crate::AppearOnScroll>,
    },
    SetPointerOverlay {
        pointer_id: Uuid,
        #[serde(default)] to: Option<PointerTarget>,
        #[serde(default)] settings: Option<crate::OverlaySettings>,
    },
    SetPointerScrollToSection {
        pointer_id: Uuid,
        #[serde(default)] to: Option<PointerTarget>,
        #[serde(default)] settings: Option<crate::ScrollToSectionSettings>,
    },
    SetPointerGoToPage {
        pointer_id: Uuid,
        #[serde(default)] to: Option<PointerTarget>,
        #[serde(default)] settings: Option<crate::GoToPageSettings>,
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
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        initialize_empty_layout: bool,
        html: CodeDraft,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        css: Option<CodeDraft>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        js: Option<CodeDraft>,
        insertions: Vec<CanvasInsertion>,
        pictures: BTreeMap<Uuid, String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        logical_groups: crate::LogicalGroups,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        dormant_layers: crate::DormantLayers,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        private_layer_metadata: crate::PrivateLayerMetadata,
    },
    DuplicateDocumentLayers {
        page_id: Uuid,
        size_id: Uuid,
        measured_revision: u64,
        expected: crate::SharedPageCode,
        code: crate::SharedPageCode,
    },
    MoveDocumentToReference {
        page_id:Uuid,
        size_id:Uuid,
        layer:Uuid,
        reference_id:Uuid,
        origin:Rect,
        rect:Rect,
        preview_data_uri:String,
    },
    MoveDocumentClipboard {
        bundle: serde_json::Value,
        page_id: Uuid,
        size_id: Uuid,
        parent_id: Option<Uuid>,
        offset: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset_xy: Option<[f64; 2]>,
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
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        native_artwork: BTreeMap<Uuid, Vec<crate::Element>>,
        reference: Vec<ReferenceItem>,
        pointers: Vec<Pointer>,
        pictures: BTreeMap<Uuid, String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        document_source: bool,
    },
    UpdateElements {
        page_id: Uuid,
        patches: Vec<ElementPatch>,
    },
    LinkDocumentLayer {
        page_id: Uuid,
        size_id: Uuid,
        id: Uuid,
        rects: BTreeMap<Uuid, Rect>,
    },
    LinkDocumentLayers {
        page_id: Uuid,
        size_id: Uuid,
        source_id: Uuid,
        ids: Vec<Uuid>,
        rects: BTreeMap<Uuid, Rect>,
    },
    RenameLinkedDefinition {
        id: Uuid,
        name: String,
    },
    PasteDocumentLinked {
        page_id: Uuid,
        size_id: Uuid,
        source_ids: Vec<Uuid>,
        offset: [f64; 2],
        rects: BTreeMap<Uuid, Rect>,
    },
    InsertLinkedDocumentInstance {
        page_id: Uuid,
        size_id: Uuid,
        definition: Uuid,
        x: f64,
        y: f64,
    },
    LinkElements {
        ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_id: Option<Uuid>,
    },
    UnlinkElements {
        ids: Vec<Uuid>,
    },
    UnlinkLayoutLayers {
        page_id: Uuid,
        size_id: Uuid,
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
    RemoveDocumentLayers {
        page_id: Uuid,
        size_id: Uuid,
        ids: Vec<Uuid>,
    },
    StructureDocumentLayers {
        page_id: Uuid,
        size_id: Uuid,
        edit: DocumentStructure,
    },
    ReorderDocumentLayers { orders: Vec<DocumentSiblingOrder> },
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
            Self::Nudge(_) => Some(std::time::Duration::from_millis(400)),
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

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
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
            Command::EditBatch { commands, nudge: true } => {
                let mut targets = Vec::new();
                for command in commands {
                    let Command::PlaceDocumentLayers { page_id, size_id, placements } = command else { return None };
                    targets.extend(placements.iter().map(|place| format!("{page_id}:{size_id}:{}", place.id)));
                }
                targets.sort();
                (!targets.is_empty()).then(|| HistoryBurst::Nudge(targets.join(",")))
            }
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
            Command::InsertElements { page_id, size_id, .. }
                if project.page(*page_id).ok().and_then(|page|
                    size_id.and_then(|id| page.size(id)).or_else(|| {
                        (page.sizes.len() == 1).then(|| page.base_size())
                    })
                ).is_some_and(|layout| layout.elements().is_empty() && layout.code()
                    .is_some_and(|code| !code.html.trim().is_empty())) => None,
            Command::UpdateElements { page_id, patches }
                if project.page(*page_id).ok().is_some_and(|page| patches.iter().any(|patch|
                    page.sizes.iter().any(|size|
                        patch.size_id.is_none_or(|id| id == size.id)
                            && Project::document_layout_has_layer(size, patch.id)
                    )
                )) => None,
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
            Self::EditBatch { nudge: true, .. } => "Nudged layers",
            Self::EditBatch { commands, .. } if commands.len()==1 => commands[0].version_label(),
            Self::EditBatch { .. } => "Edited multiple items",
            Self::AddColourStyle { .. } | Self::AddTextStyle { .. } => "Added a style",
            Self::UpdateColourStyle { .. } | Self::SetColourStyleDark { .. } | Self::UpdateTextStyle { .. } => "Changed a style",
            Self::RemoveColourStyle { .. } | Self::RemoveTextStyle { .. } => "Removed a style",
            Self::UpdateSlideDeck { .. } => "Updated slide deck settings",
            Self::SetSlideTransitions { .. } => "Changed slide transition",
            Self::DuplicateSlide { .. } => "Duplicated a slide",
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
            Self::SetLayoutCode { .. } | Self::ApplyCodeDrafts { .. }
            | Self::PublishCodeDrafts { .. } => "Edited page code",
            Self::PatchLayoutCss { .. } => "Styled element",
            Self::PlaceDocumentLayers { .. } => "Placed layers",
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
            Self::SetPointerOverlay { .. } => "Changed overlay action",
            Self::SetPointerScrollToSection { .. } => "Changed scroll action",
            Self::SetPointerGoToPage { .. } => "Changed page link action",
            Self::SetAppearOnScroll {..} => "Changed scroll entrance",
            Self::SetPointerWiring { .. } => "Wired a pointer",
            Self::ResolvePointerClash { .. } => "Resolved a pointer clash",
            Self::RecordExport { .. } => "Exported the project",
            Self::ForgetExportPointer { .. } => "Rebuilt a pointer at the next export",
            Self::ElementToReference { .. } => "Moved a layer to reference",
            Self::ReferenceToElement { .. } => "Moved reference into a boundary",
            Self::AttachReferenceContext { .. } => "Attached reference",
            Self::DeletePage { .. } => "Removed a boundary",
            Self::InsertElements { .. } => "Added elements",
            Self::RestoreAuthoredCut { .. } => "Pasted cut artwork",
            Self::DuplicateDocumentLayers { .. } => "Duplicated layers",
            Self::PasteAuthoredButton { .. } => "Pasted authored artwork",
            Self::PasteCanvas { .. } => "Pasted items",
            Self::TransformCanvas { .. } => "Transformed items",
            Self::MoveDocumentToReference { .. } => "Moved artwork to References",
            Self::MoveDocumentClipboard { .. } => "Moved cut artwork",
            Self::PasteElements { .. } => "Pasted elements",
            Self::ImportWebsite { .. } => "Imported a website",
            Self::UpdateElements { .. } => "Changed elements",
            Self::LinkElements { .. }
            | Self::LinkDocumentLayer { .. }
            | Self::LinkDocumentLayers { .. } => "Linked elements",
            Self::RenameLinkedDefinition { .. } => "Renamed linked element",
            Self::PasteDocumentLinked { .. } | Self::InsertLinkedDocumentInstance { .. } => {
                "Pasted linked elements"
            }
            Self::UnlinkElements { .. } | Self::UnlinkLayoutLayers { .. } => "Unlinked elements",
            Self::RemoveLinkedDefinition { .. } => "Removed a linked element",
            Self::PasteLayoutLinkedInstances { .. } => "Pasted linked elements",
            Self::NudgeElements { .. } => "Nudged elements",
            Self::StackElements { .. } => "Added Stack",
            Self::MoveElements { .. } => "Moved elements",
            Self::RemoveElements { .. } => "Removed elements",
            Self::DeleteItems { .. } => "Removed items",
            Self::RemoveDocumentLayers { .. } => "Removed layers",
            Self::StructureDocumentLayers { edit, .. } => match edit {
                DocumentStructure::Group { stack: true, .. } => "Stacked layers",
                DocumentStructure::Group { .. } => "Grouped layers",
                DocumentStructure::Ungroup { .. } => "Ungrouped layers",
                DocumentStructure::Mask { .. } => "Masked layers",
                DocumentStructure::Reparent { .. } => "Moved layers between groups",
                DocumentStructure::DetachLogicalMembers { .. } => "Moved layers out of group",
                DocumentStructure::AttachLogicalMembers { .. } => "Added layers to group",
            },
            Self::ReorderDocumentLayers { .. } => "Reordered layers",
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
                .filter(|size| size.code().is_some() && size.document_source().is_none())
                .map(move |size| (page.id, size.id))
        })
        .collect();
    for (page_id, size_id) in pairs {
        let current_html = match project
            .page(page_id)
            .ok()
            .and_then(|p| p.size(size_id))
            .and_then(|s| s.code())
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
            && let Some(code) = size.legacy_code_mut()
        {
            code.html = stamped;
        }
    }
}

fn preserves_document_hooks(code: &crate::SharedPageCode, html: &str) -> bool {
    if code.has_model_slots() { return false; }
    let (Ok(before), Ok(after)) = (code.layer_index(), crate::LayerIndex::parse(html)) else {
        return false;
    };
    before.document_order() == after.document_order()
        && before.document_order().iter().all(|&id| before.get(id).zip(after.get(id))
            .is_some_and(|(old,new)| old.parent == new.parent && old.tag == new.tag))
}

fn starts_as_document(layout: &crate::PageSize) -> bool {
    layout.document_source().is_some() || (layout.code().is_none() && layout.elements().is_empty())
}

pub(crate) fn initialize_new_document_layout(project: &mut Project, page_id: Uuid, size_id: Uuid) -> Result<()> {
    let layout = project.page(page_id)?.size(size_id).ok_or_else(|| missing("size"))?;
    if layout.document_source().is_none() && (!layout.elements().is_empty() || layout.code().is_some()) {
        *project = crate::canvas_document::prepare_document_layout(project,page_id,size_id)?;
        return Ok(());
    }
    let code = match layout.code() {
        Some(code) if !code.html.trim().is_empty() => {
            code.layer_index()?;
            return Ok(());
        }
        _ => crate::canvas_document::new_document_source(project, page_id, size_id)?,
    };
    project.page_mut(page_id)?.size_mut(size_id).ok_or_else(|| missing("size"))?.install_document_source(code)
}

impl Project {
    pub fn apply(&self, expected_revision: u64, command: Command) -> Result<Self> {
        self.apply_in_scope(expected_revision, command, false, None)
    }

    pub(crate) fn apply_in_scope(
        &self, expected_revision: u64, command: Command, allow_runtime_upgrade: bool,
        preserve_legacy_scope: Option<(Uuid, Uuid)>,
    ) -> Result<Self> {
        ensure(
            expected_revision == self.revision,
            "The project changed. Refresh the document before applying this edit.",
        )?;
        let command = match command {
            Command::EditBatch { commands, nudge } => {
                ensure(!commands.is_empty() && commands.iter().all(|command| {
                    !matches!(command, Command::EditBatch { .. })
                }), "An edit batch must contain non-batch commands.")?;
                ensure(!nudge || commands.iter().all(|command| {
                    matches!(command, Command::PlaceDocumentLayers { placements, .. } if placements.iter().all(|placement|
                        placement.before.width == placement.after.width && placement.before.height == placement.after.height))
                }), "A nudge cannot resize layers or change other properties.")?;
                let mut commands = commands.into_iter();
                let first = commands.next().expect("nonempty edit batch");
                let candidate = self.apply_in_scope(expected_revision, first, allow_runtime_upgrade, preserve_legacy_scope)?;
                return commands.try_fold(candidate, |candidate, command| {
                    candidate.apply_in_scope(candidate.revision, command, allow_runtime_upgrade, preserve_legacy_scope)
                });
            }
            command => command,
        };
        let document_only = self.has_only_document_layouts();
        let may_remove_compatibility_dependency = matches!(&command,
            Command::RemoveElements { .. } | Command::DeleteItems { .. }
            | Command::RemoveLinkedDefinition { .. } | Command::RemovePageSize { .. }
            | Command::RemovePointers { .. });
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
            Command::EditBatch { .. } => unreachable!("edit batches were handled before cloning"),
            Command::AddColourStyle { style } => {
                add_style(&mut next.styles.colours, style, |s| s.id)?
            }
            Command::UpdateColourStyle { style } => {
                let id = style.id;
                let next_value = style.value.clone();
                let dark=next.styles.dark_colour_style(id).cloned();
                let old_name=next.styles.colours.iter().find(|c|c.id==id).map(|c|c.name.clone());
                if let Some(old)=old_name.as_ref(){
                    let old_slug=crate::web_codegen::token_slug(old);
                    let new_slug=crate::web_codegen::token_slug(&style.name);
                    if old_slug!=new_slug {
                        let alias=format!("--token-{old_slug}");
                        let new_alias=format!("--token-{new_slug}");
                        ensure(!next.styles.colours.iter().any(|c|c.id!=id&&crate::web_codegen::token_slug(&c.name)==new_slug),
                            "Another colour already uses that token name.")?;
                        for page in &mut next.pages{
                            for layout in &mut page.sizes{
                                let Some(code)=layout.code()else{continue};
                                if !code.css.contains(&alias)&&!code.html.contains(&alias)&&!code.js.contains(&alias){continue}
                                ensure(!code.js.contains(&alias)&&!dom_query::Document::from(code.html.as_str()).select("script").nodes().iter().any(|n|n.text().contains(&alias)),
                                    "A script references this token name. Update the script before renaming the colour.")?;
                                ensure(!code.css.contains(&new_alias)&&!code.html.contains(&new_alias)&&!code.js.contains(&new_alias),
                                    "The new token name is already used in Code.")?;
                                edit_layout_source(layout,|code|crate::layout_migration::rename_document_colour_alias(code,&alias,&new_alias))?;
                            }
                        }
                    }
                }
                if let Some(mut dark)=dark {
                    next.styles.tokens.dark_colours.retain(|c|c.id!=dark.id&&c.id!=id);
                    dark.id=id;dark.name=style.name.clone();next.styles.tokens.dark_colours.push(dark);
                }
                replace_style(&mut next.styles.colours, style, |s| s.id)?;
                sync_colour_style_dependents(&mut next, id, &next_value)?;
            }
            Command::SetColourStyleDark { id, value } => {
                let name=next.styles.colours.iter().find(|c|c.id==id)
                    .ok_or_else(||Error("A colour style no longer exists.".into()))?.name.clone();
                let previous=next.styles.dark_colour_style(id).map(|c|c.id);
                next.styles.tokens.dark_colours.retain(|c|c.id!=id&&Some(c.id)!=previous);
                if let Some(value)=value {
                    crate::elements::validate_colour(&value,"Dark colour")?;
                    next.styles.tokens.dark_colours.push(ColourStyle{id,name,value});
                }
            }
            Command::RemoveColourStyle { id } => {
                let mut sources=BTreeMap::new();
                let dark=next.styles.dark_colour_style(id).cloned();
                if let Some(light)=next.styles.colours.iter().find(|c|c.id==id) {
                    let alias=format!("--token-{}",crate::web_codegen::token_slug(&light.name));
                    for page in &next.pages{
                        let boundary=next.styles.page_backgrounds.get(&page.id)==Some(&id);
                        let themed_website=dark.is_some()&&page.output==crate::OutputType::Webpage;
                        ensure(!(themed_website&&boundary),
                            "This colour has Light and Dark values used on a website. Remove its Dark value or detach its uses before deleting it.")?;
                        for layout in &page.sizes{
                            let Some(code)=layout.code()else{continue};
                            let usage=crate::page_code::document_colour_delete_usage(code,id,&alias,dark.is_some());
                            ensure(!usage.script,"This colour is used in authored scripts. Detach those script uses before deleting it.")?;
                            ensure(!usage.unverified_script,"Cannot verify this colour is unused by authored scripts. Remove or make the script local and explicit in Code before deleting it.")?;
                            ensure(!usage.alias,"Detach the authored token aliases in Code before deleting this colour.")?;
                            ensure(!((boundary||usage.used())&&usage.contextual),
                                "This colour has scoped theme or CSS overrides. Detach those uses in Code before deleting it.")?;
                            ensure(!(themed_website&&usage.used()),
                                "This colour has Light and Dark values used on a website. Remove its Dark value or detach its uses before deleting it.")?;
                            if usage.paint||usage.pinned_tint{sources.insert((page.id,layout.id),usage);}
                        }
                    }
                }
                if let Some(concrete)=next.styles.colours.iter().find(|s|s.id==id).map(|s|s.value.clone()){
                    for page in &mut next.pages{
                        let concrete=if page.color_scheme()=="dark"{dark.as_ref().map_or(concrete.as_str(),|c|c.value.as_str())}else{&concrete};
                        if next.styles.page_backgrounds.get(&page.id)==Some(&id){
                            set_page_background(page,concrete)?;
                        }
                        for size in &mut page.sizes{
                            let Some(usage)=sources.get(&(page.id,size.id))else{continue};
                            edit_layout_source(size,|code|{
                                if usage.pinned_tint&&let Some(html)=crate::web_codegen::freeze_document_pinned_tints(&code.html,id,concrete){
                                    code.html=html;
                                }
                                if usage.paint{crate::layout_migration::detach_document_colour(code,id,concrete);}
                            })?;
                        }
                    }
                }
                next.detach_style(id, false)?;
                next.styles.tokens.dark_colours.retain(|c| c.id!=id&&dark.as_ref().is_none_or(|d|d.id!=c.id));
                next.styles.colours.retain(|s| s.id != id);
            }
            Command::AddTextStyle { style } => add_style(&mut next.styles.text, style, |s| s.id)?,
            Command::UpdateTextStyle { style } => {
                replace_style(&mut next.styles.text, style, |s| s.id)?
            }
            Command::RemoveTextStyle { id } => {
                if let Some(style) = next.styles.text.iter().find(|s| s.id == id).cloned() {
                    for page in &mut next.pages {
                        for size in &mut page.sizes {
                            if size.document_source().is_some() {
                                edit_layout_source(size, |code| {
                                    crate::layout_migration::detach_document_text_style(
                                        code, &style,
                                    );
                                })?;
                            }
                        }
                    }
                }
                next.detach_style(id, true)?;
                next.styles.text.retain(|s| s.id != id);
            }
            Command::UpdateSlideDeck { settings } => {
                next.styles.slide_deck = settings;
                next.prune_slide_deck();
            }
            Command::SetSlideTransitions {
                page_ids,
                transition,
            } => {
                ensure(!page_ids.is_empty(), "Choose at least one slide.")?;
                if let Some(t) = &transition {
                    t.validate()?;
                }
                let mut unique = Vec::with_capacity(page_ids.len());
                let mut seen = BTreeSet::new();
                for page_id in page_ids {
                    let page = next.page(page_id)?;
                    ensure(
                        page.output == OutputType::Slide,
                        "Slide transitions are only available on slides.",
                    )?;
                    if seen.insert(page_id) {
                        unique.push(page_id);
                    }
                }
                for page_id in unique {
                    match transition {
                        Some(t) => {
                            next.styles.slide_deck.transitions.insert(page_id, t);
                        }
                        None => {
                            next.styles.slide_deck.transitions.remove(&page_id);
                        }
                    }
                }
            }
            Command::DuplicateSlide {
                source_page_id,
                source_size_id,
                mut page,
                moves,
                reference,
            } => {
                let source_idx = next
                    .pages
                    .iter()
                    .position(|p| p.id == source_page_id)
                    .ok_or_else(|| missing("boundary"))?;
                ensure(
                    next.pages[source_idx].output == OutputType::Slide
                        && page.output == OutputType::Slide,
                    "Duplicate slide requires a slide boundary.",
                )?;
                ensure(
                    !next.pages.iter().any(|existing| existing.id == page.id),
                    "This boundary already exists.",
                )?;
                ensure(
                    page.sizes.len() == 1,
                    "A duplicated slide requires exactly one layout size.",
                )?;
                let dest_size = page.sizes[0].clone();
                next.ensure_new_size(dest_size.id)?;
                let destination_is_document = dest_size.document_source().is_some();
                let duplicated =
                    crate::duplicate_layout(&next, source_page_id, source_size_id, dest_size)?;
                let (new_page_id, new_size_id) = (page.id, duplicated.id);
                page.sizes = vec![duplicated].into();
                next.pages.insert(source_idx + 1, page);
                if destination_is_document && next.page(new_page_id)?.size(new_size_id).is_some_and(|s| s.document_source().is_none()) {
                    initialize_new_document_layout(&mut next, new_page_id, new_size_id)?;
                }
                if let Some(&bg_style) = next.styles.page_backgrounds.get(&source_page_id) {
                    next.styles.page_backgrounds.insert(new_page_id, bg_style);
                }
                if let Some(&transition) = next.styles.slide_deck.transitions.get(&source_page_id) {
                    next.styles
                        .slide_deck
                        .transitions
                        .insert(new_page_id, transition);
                }
                if let Some(note) = next.styles.slide_deck.presenter_notes.get(&source_page_id).cloned() {
                    next.styles.slide_deck.presenter_notes.insert(new_page_id, note);
                }
                next.place_canvas(moves, reference)?;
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
                if next.page(page_id)?.size(size_id).is_some_and(|layout|
                    Project::document_layout_has_layer(layout, element_id)
                ) {
                    next.set_document_component_overrides(page_id, size_id, element_id, overrides)?;
                } else {
                let layout = next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .ok_or_else(|| missing("size"))?;
                let element = crate::elements::find_element_mut(layout.legacy_model_mut().ok_or_else(|| missing("legacy layer"))?, element_id)
                    .ok_or_else(|| missing("layer"))?;
                ensure(
                    element.link.is_some(),
                    "Only a linked component instance can have overrides.",
                )?;
                element.meta.component_overrides = overrides;
                }
            }
            Command::ResetComponentOverrides {
                page_id,
                size_id,
                element_id,
            } => {
                if next.page(page_id)?.size(size_id).is_some_and(|layout|
                    Project::document_layout_has_layer(layout, element_id)
                ) {
                    next.set_document_component_overrides(page_id, size_id, element_id, Default::default())?;
                } else {
                let layout = next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .ok_or_else(|| missing("size"))?;
                let element = crate::elements::find_element_mut(layout.legacy_model_mut().ok_or_else(|| missing("legacy layer"))?, element_id)
                    .ok_or_else(|| missing("layer"))?;
                ensure(
                    element.link.is_some(),
                    "Only a linked component instance can have overrides.",
                )?;
                element.meta.component_overrides = crate::elements::ComponentOverrides::default();
                }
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
                let doc = next.page(page_id)?.size(size_id).is_some_and(|layout|
                    Self::document_layout_has_layer(layout, element_id));
                if doc {
                    next.update_document_semantics(page_id, size_id, element_id, html_tag, alt_text, link_new_tab)?;
                } else {
                    let layout = next
                        .page_mut(page_id)?
                        .size_mut(size_id)
                        .ok_or_else(|| missing("size"))?;
                    let element = crate::elements::find_element_mut(layout.legacy_model_mut().ok_or_else(|| missing("legacy layer"))?, element_id)
                        .ok_or_else(|| missing("layer"))?;
                    if let Some(tag) = html_tag.as_ref() {
                        element.meta.html_tag = tag
                            .as_ref()
                            .map(|value| value.trim().to_ascii_lowercase())
                            .filter(|value| !value.is_empty());
                    }
                    if let Some(alt) = alt_text.as_ref() {
                        element.meta.alt_text = alt.clone();
                    }
                    if let Some(new_tab) = link_new_tab {
                        element.meta.link_new_tab = new_tab;
                    }
                    let updated_snapshot = element.clone();
                    let updated_html_tag = html_tag.map(|_| updated_snapshot.meta.html_tag.clone());
                    let updated_alt = alt_text.map(|_| updated_snapshot.meta.alt_text.clone());
                    if let Some(code) = layout.legacy_code_mut().filter(|c| !c.html.trim().is_empty()) {
                        crate::code_index::sync_element_semantics_in_code(
                            code,
                            &updated_snapshot,
                            updated_html_tag.as_ref(),
                            updated_alt.as_ref(),
                            link_new_tab,
                        )?;
                    }
                }
                local_layout = Some((page_id, size_id));
            }
            Command::ProjectFindReplace {
                query,
                replacement,
                scope,
                case_sensitive,
            } => {
                let changed = apply_project_find_replace(
                    &mut next,
                    &query,
                    &replacement,
                    &scope,
                    case_sensitive,
                )?;
                ensure(changed, "No matching content could be replaced.")?;
            }
            Command::RenameProject { name } => next.name = name.trim().into(),
            Command::SetGrid { enabled } => next.show_grid = enabled,
            Command::SetGridSettings { settings } => next.grid_settings = settings,
            Command::SetRulerGuides { guides } => {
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
                let trimmed_name = name.trim().to_owned();
                let other_paths: Vec<String> = next
                    .pages
                    .iter()
                    .filter(|other| other.id != page_id)
                    .map(|other| other.path.clone())
                    .collect();
                let is_home = page_id == next.home_page_id;
                let p = next.page_mut(page_id)?;
                let resolved_path = if !is_home
                    && p.path != "/"
                    && trimmed_name != p.name
                    && !trimmed_name.is_empty()
                    && path == p.path
                    && p.path.eq_ignore_ascii_case(&crate::model::suggested_page_path(
                        &p.name,
                        &other_paths,
                    ))
                {
                    crate::model::suggested_page_path(&trimmed_name, &other_paths)
                } else {
                    path
                };
                let old_path = p.path.clone();
                let is_webpage = p.output == OutputType::Webpage;
                p.name = trimmed_name;
                p.path = resolved_path;
                if is_webpage && old_path != p.path {
                    let old_css = crate::export::webpage_stylesheet_file(&old_path);
                    let new_css = crate::export::webpage_stylesheet_file(&p.path);
                    if old_css != new_css {
                        for layout in &mut p.sizes {
                            let needs_relink = layout
                                .code()
                                .is_some_and(|code| code.html.contains(&old_css));
                            if needs_relink {
                                edit_layout_source(layout, |code| {
                                    for quote in ['"', '\''] {
                                        for prefix in ["", "./"] {
                                            let from = format!("href={quote}{prefix}{old_css}{quote}");
                                            let to = format!("href={quote}{new_css}{quote}");
                                            if code.html.contains(&from) {
                                                code.html = code.html.replace(&from, &to);
                                            }
                                        }
                                    }
                                })?;
                            }
                        }
                    }
                }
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
                if next.page(page_id)?.size(size_id).is_some_and(|layout| Self::document_layout_has_layer(layout, id)) {
                    next.convert_document_layer(page_id, size_id, id, kind, image)?;
                } else {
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
                    layer.kind = kind.clone();
                    layer.image = image;
                    let alt_label = layer.label();
                    let image_path = image.map(|pic_id| {
                        crate::export::picture_export_path_for_mime(
                            pic_id,
                            next.picture_mime(pic_id).as_deref(),
                        )
                    });
                    if let Some(layout) = next.page_mut(page_id)?.size_mut(size_id)
                        && let Some(code) = layout.legacy_code_mut().filter(|c| !c.html.trim().is_empty())
                    {
                        crate::code_index::convert_layout_layer_in_code(
                            code,
                            id,
                            &kind,
                            image_path.as_deref(),
                            &alt_label,
                        )?;
                    }
                }
                local_layout = Some((page_id, size_id));
            }
            Command::ReplaceLayoutArtwork { page_id, size_id, elements, code } => {
                let target = next.page(page_id)?.size(size_id).ok_or_else(|| missing("size"))?;
                if let Some(before) = target.document_source().cloned() {
                    ensure(elements.is_empty(),
                        "This layout takes document edits only. The replacement cannot use legacy artwork.")?;
                    let code = code.ok_or_else(|| Error(
                        "This layout takes document edits only. The replacement cannot use legacy artwork.".into()))?;
                    let mut transaction = crate::DocTransaction::begin(&before);
                    transaction.replace_snapshot(code)?;
                    next.commit_layout_document(page_id, size_id, &before, transaction)?;
                } else {
                    let target = next.page_mut(page_id)?.size_mut(size_id).expect("validated layout");
                    match code {
                        Some(source) if elements.is_empty() => target.install_document_source(source)?,
                        legacy => {
                            target.stage_legacy_elements(elements)?;
                            target.try_replace_file_code(legacy)?;
                        }
                    }
                }
                next.prune_requests();
            }
            Command::SetLayoutCode {
                page_id,
                size_id,
                code,
            } => {
                next.set_layout_code(page_id, size_id, code,
                    allow_runtime_upgrade && preserve_legacy_scope != Some((page_id, size_id)))?;
                local_layout = Some((page_id, size_id));
            }
            Command::ApplyCodeDrafts { layouts } => {
                for draft in layouts {
                    next.apply_document_draft(draft)?;
                }
            }
            Command::PublishCodeDrafts { layouts } => {
                for mut draft in layouts {
                    let is_document_layout = next
                        .page(draft.page_id)
                        .ok()
                        .and_then(|page| page.size(draft.size_id))
                        .is_some_and(|layout| layout.document_source().is_some());
                    if is_document_layout
                        && let Some(html_edit) = draft.html.as_mut()
                        && !crate::code_index::contains_model_slot_marker(&html_edit.text)
                    {
                        let seed = crate::deterministic_code_draft_hook_seed(
                            next.id,
                            draft.page_id,
                            draft.size_id,
                            &html_edit.text,
                        );
                        html_edit.text = crate::stamp_code_draft_data_d_hooks(
                            &html_edit.expected,
                            &html_edit.text,
                            seed,
                        )
                        .html;
                    }
                    let prefer_source = preserve_legacy_scope != Some((draft.page_id, draft.size_id));
                    next.apply_code_draft(draft, prefer_source)?;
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
                    allow_runtime_upgrade && preserve_legacy_scope != Some((page_id, size_id)),
                )?;
                local_layout = Some((page_id, size_id));
            }
            Command::PlaceDocumentLayers { page_id, size_id, placements } => {
                ensure(!placements.is_empty(), "Choose a layer to move.")?;
                let layout = next.page(page_id)?.size(size_id).ok_or_else(|| missing("size"))?;
                let before = layout.document_source().cloned().ok_or_else(|| {
                    Error("This layout does not yet have a standalone document.".into())
                })?;
                let mut document = crate::DocTransaction::begin(&before);
                document.place_document_layers(placements, f64::from(layout.width))?;
                if document.changed() {
                    next.commit_layout_document(page_id, size_id, &before, document)?;
                }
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
                if allow_runtime_upgrade && preserve_legacy_scope != Some((page_id, size_id))
                    && next.page(page_id)?.size(size_id)
                        .is_some_and(|layout| layout.code().is_none() && !layout.elements().is_empty())
                    && let Ok(source) = crate::canvas_document::prepare_document_layout(&next, page_id, size_id)
                {
                    next = source;
                }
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
                next.patch_page_code_css(page_id, size_id, &selector_id, None, &patch, false)?;
                local_layout = Some((page_id, size_id));
            }
            Command::SetPageOutput { page_id, output } => {
                next.page_mut(page_id)?.output = output;
                next.prune_slide_deck();
            }
            Command::SetPageAppearance {
                page_id,
                appearance,
            } => {
                let page = next.page_mut(page_id)?;
                page.appearance = appearance;
                sync_generated_appearance(page)?;
            }
            Command::AdaptLayout {
                page_id,
                source_size_id,
                size_id,
            } => {
                let was_document = next.page(page_id)?.size(size_id)
                    .is_some_and(|layout| layout.document_source().is_some());
                let adapted = crate::copy_into_layout(&next, page_id, source_size_id, size_id)?;
                *next
                    .page_mut(page_id)?
                    .size_mut(size_id)
                    .expect("validated layout") = adapted;
                next.prune_requests();
                if was_document {
                    initialize_new_document_layout(&mut next,page_id,size_id)?;
                }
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
                let copy_slide_transition =
                    selected_element_ids.is_empty() && page.output == OutputType::Slide;
                let destination_is_document = dest.document_source().is_some();
                let source = next.page(source_page_id)?.size(source_size_id)
                    .ok_or_else(|| missing("size"))?;
                let (mut adapted, mapped) = crate::layout_migration::duplicate_layout_with_ids(
                    &next, source_page_id, source_size_id, dest,
                )?;
                if source.document_source().is_some() {
                    if let Some(code) = adapted.document_source().cloned() {
                        let selected = selected_element_ids.iter().map(|id| mapped.get(id).copied()
                            .ok_or_else(|| Error("A selected layer is missing from its source document.".into())))
                            .collect::<Result<BTreeSet<_>>>()?;
                        ensure(!selected.iter().any(|id| code.has_dormant_hook(*id)),
                            "Show recovered layers before including them in a selection-based adaptation.")?;
                        let source_index = code.layer_index()?;
                        let real_roots = source_index.editor_subtree(
                            &selected.iter().copied().collect::<Vec<_>>(),
                        )?;
                        let physical_roots: BTreeSet<Uuid> = real_roots
                            .iter()
                            .copied()
                            .filter(|id| !source_index.get(*id).is_some_and(|e| e.virtual_group))
                            .collect();
                        let mut groups = code.logical_groups().clone();
                        let mut document = crate::DocTransaction::begin(&code);
                        if !selected.is_empty() && !code.dormant_layers().is_empty() {
                            document.replace_dormant_layers(crate::DormantLayers::new())?;
                        }
                        document.edit_code(|code| {
                            crate::document_layers::detach_boundary_artwork(code, &physical_roots)?;
                            if !groups.is_empty() {
                                let physical = crate::LayerIndex::parse(&code.html)?;
                                loop {
                                    let before_len = groups.len();
                                    let live_groups: BTreeSet<Uuid> = groups.keys().copied().collect();
                                    groups.retain(|group, members| {
                                        let is_virtual = source_index.get(*group).is_some_and(|e| e.virtual_group);
                                        members.retain(|id| physical.get(*id).is_some() || live_groups.contains(id));
                                        (is_virtual || physical.get(*group).is_some()) && !members.is_empty()
                                    });
                                    if groups.len() == before_len {
                                        break;
                                    }
                                }
                            }
                            Ok(())
                        })?;
                        let mut metadata = code.private_layer_metadata().clone();
                        if !metadata.is_empty() {
                            let valid_ids: BTreeSet<Uuid> = crate::LayerIndex::parse_with_editor(
                                &document.draft_html(), &groups, &Default::default(),
                            )?.document_order().iter().copied().collect();
                            metadata.retain(|id, _| valid_ids.contains(id));
                        }
                        document.replace_logical_groups_and_metadata(groups, metadata)?;
                        adapted.install_document_source(document.commit(&code)?)?;
                    }
                } else if !selected_element_ids.is_empty() {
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
                    map_ids(&source.elements(), &adapted.elements(), &mut id_map);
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
                        collect_selected(&adapted.elements(), &remapped_selected, &mut kept);
                        if !kept.is_empty() {
                            fn collect_live_ids(elements: &[Element], out: &mut BTreeSet<Uuid>) {
                                for el in elements {
                                    out.insert(el.id);
                                    collect_live_ids(&el.children, out);
                                }
                            }
                            let mut live_ids = BTreeSet::new();
                            collect_live_ids(&kept, &mut live_ids);
                            adapted.stage_legacy_elements(kept.into())?;
                            if let Some(code) = adapted.code() {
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
                                adapted.try_replace_file_code(Some(next_code.into()))?;
                            }
                        }
                    }
                }
                let (target_page,target_size)=(page.id,adapted.id);
                page.sizes[0] = adapted;
                next.pages.push(page);
                if destination_is_document {
                    initialize_new_document_layout(&mut next,target_page,target_size)?;
                }
                if copy_slide_transition
                    && let Some(&transition) = next.styles.slide_deck.transitions.get(&source_page_id)
                {
                    next.styles
                        .slide_deck
                        .transitions
                        .insert(target_page, transition);
                }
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
                if size.code().is_some() && (width.is_some() || height.is_some() || kind.is_some()) {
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
                let first = next.pages.is_empty();
                if first {
                    next.home_page_id = page.id;
                }
                let new_document = first && page.sizes.iter().all(starts_as_document);
                let page_id = page.id;
                let new_sizes: Vec<_> = page.sizes.iter().filter(|size|
                    document_only || new_document || size.document_source().is_some()
                        || allow_runtime_upgrade && starts_as_document(size))
                    .map(|size| size.id).collect();
                next.pages.insert(index, page);
                for size_id in new_sizes {
                    initialize_new_document_layout(&mut next, page_id, size_id)?;
                }
                next.place_canvas(moves, reference)?;
            }
            Command::AddCanvasPage {
                name,
                path,
                size,
                moves,
                reference,
            } => {
                let size_id = size.id;
                next.ensure_new_size(size_id)?;
                let page_id = Uuid::new_v4();
                let first_page = next.pages.is_empty();
                let initialize_document = document_only || size.document_source().is_some()
                    || (first_page || allow_runtime_upgrade) && starts_as_document(&size);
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
                if initialize_document {
                    initialize_new_document_layout(&mut next, page_id, size_id)?;
                }
                next.place_canvas(moves, reference)?;
            }
            Command::AddPageSize {
                page_id,
                size,
                moves,
                reference,
            } => {
                let size_id = size.id;
                next.ensure_new_size(size_id)?;
                let initialize_document = document_only || size.document_source().is_some()
                    || allow_runtime_upgrade && starts_as_document(&size);
                let page = next.page_mut(page_id)?;
                size.validate()?;
                page.sizes.push(size);
                if initialize_document {
                    initialize_new_document_layout(&mut next, page_id, size_id)?;
                }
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
                next.prune_slide_deck();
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
            Command::SetPointerOverlay {pointer_id,to,settings}=>next.set_pointer_overlay(pointer_id,to,settings)?,
            Command::SetPointerScrollToSection {pointer_id,to,settings}=>next.set_pointer_scroll_to_section(pointer_id,to,settings)?,
            Command::SetPointerGoToPage {pointer_id,to,settings}=>next.set_pointer_go_to_page(pointer_id,to,settings)?,
            Command::SetAppearOnScroll{page_id,size_id,ids,settings}=>next.set_appear_on_scroll(page_id,size_id,ids,settings)?,
            Command::RemovePointers { ids } => {
                ensure(!ids.is_empty(), "Choose a pointer to remove.")?;
                for id in &ids {
                    let Some(ptr) = next.pointers.iter().find(|pointer| pointer.id == *id) else {
                        return Err(missing("pointer"));
                    };
                    if (ptr.scroll_to_section().is_some_and(|s| s.owned)
                        || ptr.go_to_page().is_some_and(|s| s.owned))
                        && let PointerSource::Element {
                            page_id,
                            element_id: trigger,
                            size_id: Some(size),
                        } = ptr.from
                        && let Ok(page) = next.page(page_id)
                        && let Some(code) = page.size(size).and_then(|l| l.document_source())
                    {
                        ensure(
                            !code.layer_index()?.locked_by_ancestry(trigger),
                            "Unlock the selected layer or its group to change this click action.",
                        )?;
                    }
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
                next.prune_slide_deck();
                next.prune_requests();
            }
            Command::AddRequest { request } => next.add_request(request)?,
            Command::UpdateRequest { request } => next.update_request(request)?,
            Command::RemoveRequests { ids } => next.remove_requests(&ids)?,
            Command::ImportWebsite {
                pages,
                mut native_artwork,
                reference,
                pointers,
                pictures,
                document_source,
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
                let mut imported_layouts = Vec::new();
                let mut captured_layouts = Vec::new();
                let mut captured_assets = BTreeMap::new();
                let mut used = crate::element_edit::used_default_names(&next);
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
                    for size in &mut page.sizes {
                        if let Some(mut elements) = native_artwork.remove(&size.id) {
                            ensure(page.output == OutputType::Webpage && size.document_source().is_some(),
                                "The captured artwork needs a new webpage layout.")?;
                            crate::element_edit::assign_default_names(&mut elements, &mut used);
                            crate::export::collect_pictures(&next, &elements, &mut captured_assets);
                            captured_layouts.push((page.id, size.id, elements));
                        } else if let Some(roots) = size.legacy_model_mut() {
                            crate::element_edit::assign_default_names(roots, &mut used);
                        }
                    }
                    if document_source || document_only {
                        imported_layouts.extend(page.sizes.iter().filter(|layout| layout.document_source().is_none())
                            .map(|layout| (page.id,layout.id)));
                    }
                    next.pages.push(page);
                }
                ensure(native_artwork.is_empty(), "Captured artwork has no destination layout.")?;
                for (page, size, elements) in captured_layouts {
                    let owner = next.page(page)?;
                    let layout = owner.size(size).ok_or_else(|| missing("layout"))?;
                    let source = crate::export::render_imported_layout(&next, owner, layout, &elements, &captured_assets)?;
                    next.page_mut(page)?.size_mut(size).expect("validated layout").install_document_source(source)?;
                    let mut notes = BTreeMap::new();
                    crate::DocumentLayerNotes::collect(&elements, &mut notes);
                    if !notes.is_empty() {
                        next.document_layer_notes.entry(size).or_default().extend(notes);
                    }
                }
                next.reference.extend(reference);
                next.pointers.extend(pointers);
                if !imported_layouts.is_empty() {
                    next = crate::canvas_document::prepare_document_layouts(&next,&imported_layouts)?;
                }
                if let Some(stamped) = crate::ensure_project_document_data_d_hooks(&next) {
                    next = stamped;
                }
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
            #[cfg(feature = "legacy-layout-fixtures")]
            Command::PasteAuthoredButton { page_id, size_id, artwork, copy_id, offset } => {
                next.paste_authored_button(page_id, size_id, *artwork, copy_id, offset)?;
            }
            #[cfg(not(feature = "legacy-layout-fixtures"))]
            Command::PasteAuthoredButton { .. } => {
                return Err(Error("This clipboard uses an older artwork format. Copy the artwork again from a current project.".into()));
            }
            Command::RestoreAuthoredCut { page_id, size_id, initialize_empty_layout, html, css, js, insertions, pictures, logical_groups, dormant_layers, private_layer_metadata } => {
                ensure(!insertions.is_empty() || html.expected != html.text || !dormant_layers.is_empty(),
                    "There is no cut artwork to restore.")?;
                if initialize_empty_layout {
                    let layout = next.page(page_id)?.size(size_id).ok_or_else(|| missing("layout"))?;
                    ensure(layout.code().is_none() && layout.elements().is_empty() && insertions.is_empty(),
                        "The paste destination is no longer blank. Paste again into the current layout.")?;
                    initialize_new_document_layout(&mut next, page_id, size_id)?;
                }
                let current = next.page(page_id)?.size(size_id)
                    .and_then(|layout| layout.code())
                    .ok_or_else(|| missing("authored layout"))?.clone();
                ensure(current.html == html.expected,
                    "The layout’s HTML changed after cutting. Undo the cut to recover the original artwork.")?;
                let restored_source = |source: &str, cut: Option<CodeDraft>, tab: &str| -> Result<String> {
                    let Some(cut) = cut else { return Ok(source.to_owned()) };
                    let tail = source.strip_prefix(&cut.expected).ok_or_else(|| Error(format!(
                        "The layout’s {tab} changed after cutting. Undo the cut to recover the original artwork."
                    )))?;
                    Ok(format!("{}{tail}", cut.text))
                };
                let draft = crate::PageCode {
                    html: html.text,
                    css: restored_source(&current.css, css, "CSS")?,
                    js: restored_source(&current.js, js, "JS")?,
                };
                next.store_pasted_pictures(pictures)?;
                if !logical_groups.is_empty() || !dormant_layers.is_empty() || !private_layer_metadata.is_empty() {
                    ensure(insertions.is_empty() && next.page(page_id)?.size(size_id)
                        .and_then(|layout| layout.document_source()).is_some(),
                        "Paste logical groups into standalone document artwork.")?;
                }
                if !insertions.is_empty() && next.page(page_id)?.size(size_id)
                    .is_some_and(|layout| layout.document_source().is_some())
                {
                    #[cfg(feature = "legacy-layout-fixtures")]
                    next.publish_legacy_clipboard_document(page_id, size_id, &current, draft, insertions)?;
                    #[cfg(not(feature = "legacy-layout-fixtures"))]
                    return Err(Error("This clipboard uses an older artwork format. Copy the artwork again from a current project.".into()));
                } else {
                    let mut transaction = crate::DocTransaction::begin(&current);
                    transaction.replace_document(draft);
                    if !logical_groups.is_empty() || !private_layer_metadata.is_empty() {
                        let before_idx = current.layer_index()?;
                        ensure(
                            private_layer_metadata.keys().all(|&id| before_idx.get(id).is_none()),
                            "Pasted metadata must belong to newly pasted artwork.",
                        )?;
                        let mut groups = current.logical_groups().clone();
                        for (id, members) in logical_groups {
                            ensure(!groups.contains_key(&id), "The pasted group already exists in this layout.")?;
                            groups.insert(id, members);
                        }
                        let mut metadata = current.private_layer_metadata().clone();
                        metadata.extend(private_layer_metadata);
                        transaction.replace_logical_groups_and_metadata(groups, metadata)?;
                    }
                    if !dormant_layers.is_empty() {
                        let mut dormant = current.dormant_layers().clone();
                        for (id, layer) in dormant_layers {
                            ensure(dormant.insert(id, layer).is_none(),
                                "This recovered layer already exists in the destination.")?;
                        }
                        transaction.replace_dormant_layers(dormant)?;
                    }
                    for insertion in insertions {
                        ensure(insertion.page_id == page_id && insertion.size_id == Some(size_id),
                            "Paste this artwork into the layout it was cut from.")?;
                        next.insert_original_elements(page_id, insertion.parent_id, insertion.index,
                            insertion.elements, Some(size_id))?;
                    }
                    next.commit_compatibility_source_edit(page_id, size_id, &current, transaction)?;
                }
            }
            Command::DuplicateDocumentLayers { page_id, size_id, measured_revision, expected, code } => {
                ensure(self.revision == measured_revision, "The project changed during the drag. Try again.")?;
                next.commit_document_duplicate(page_id, size_id, &expected, code)?;
                local_layout = Some((page_id, size_id));
            }
            Command::MoveDocumentToReference { page_id,size_id,layer,reference_id,origin,rect,preview_data_uri } => {
                next.move_document_to_reference(page_id,size_id,layer,reference_id,origin,rect,preview_data_uri)?;
            }
            Command::MoveDocumentClipboard { bundle, page_id, size_id, parent_id, offset, offset_xy } => {
                next.move_document_clipboard(&bundle, page_id, size_id, parent_id, offset_xy.unwrap_or([offset, offset]))?;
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
                if allow_runtime_upgrade
                    && let Some(size_id) = next.legacy_text_patch_layout(page_id, &patches)
                    && preserve_legacy_scope != Some((page_id, size_id))
                    && let Ok(mut document) = crate::canvas_document::prepare_document_layout(&next, page_id, size_id)
                    && document.page(page_id)?.size(size_id).and_then(|layout| layout.document_source())
                        .is_some_and(|code| code.dormant_layers().is_empty())
                    && document.update_elements_scoped(page_id, patches.clone()).is_ok()
                {
                    next = document;
                    local_layout = Some((page_id, size_id));
                } else {
                    local_layout = next.update_elements_scoped(page_id, patches)?
                        .map(|size_id| (page_id, size_id));
                }
            }
            Command::LinkDocumentLayer { page_id, size_id, id, rects } => {
                next.link_document_layer(page_id, size_id, id, &rects)?;
            }
            Command::LinkDocumentLayers { page_id, size_id, source_id, ids, rects } => {
                next.link_document_layers(page_id, size_id, source_id, &ids, &rects)?;
            }
            Command::RenameLinkedDefinition { id, name } => {
                next.rename_linked_definition(id, name)?;
            }
            Command::PasteDocumentLinked { page_id, size_id, source_ids, offset, rects } => {
                next.paste_document_linked(page_id, size_id, &source_ids, offset, &rects)?;
            }
            Command::InsertLinkedDocumentInstance { page_id, size_id, definition, x, y } => {
                next.insert_linked_document_instance(page_id, size_id, definition, x, y)?;
            }
            Command::LinkElements { ids, source_id } => next.link_elements(ids, source_id)?,
            Command::UnlinkElements { ids } => next.unlink_elements(ids)?,
            Command::UnlinkLayoutLayers { page_id,size_id,ids } => next.unlink_layout_layers(page_id,size_id,ids)?,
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
                    let size = next.removal_layout(page_id, &[element_id])?;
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
                next.prune_slide_deck();
                next.prune_requests();
            }
            Command::RemoveDocumentLayers { page_id, size_id, ids } => {
                next.remove_document_layers(page_id, size_id, &ids)?;
            }
            Command::StructureDocumentLayers { page_id, size_id, edit } => {
                next.structure_document_layers(page_id, size_id, edit)?;
                local_layout = Some((page_id, size_id));
            }
            Command::ReorderDocumentLayers { orders } => {
                ensure(!orders.is_empty(), "Choose layers to reorder.")?;
                for order in orders {
                    next.reorder_document_siblings(order)?;
                }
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
        next.normalize_document_layout_storage()?;
        if allow_runtime_upgrade && !document_only
            && (may_remove_compatibility_dependency || self.pointers != next.pointers)
            && let Some(converted) = crate::layout_migration::promote_unblocked_layouts(
                self, &next, preserve_legacy_scope, may_remove_compatibility_dependency,
            )
        {
            next = converted;
            local_layout = None;
        }
        self.validate_document_artwork_transition(&next, document_only)?;
        if !next.document_layer_notes.is_empty() { next.prune_document_layer_notes(); }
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
            let layout = next.page_mut(page_id)?.size_mut(size_id).ok_or_else(|| missing("layout"))?;
            edit_layout_source(layout, |code| {
                crate::page_code::resize_generated_boundary(code, width, height, kind);
            })?;
        }
        if self.styles != next.styles {
            verify_locked_layers_unaffected_by_style_change(self, &next)?;
        }
        Ok(next)
    }

    pub fn legacy_text_patch_layout(&self, page: Uuid, patches: &[crate::ElementPatch]) -> Option<Uuid> {
        let size = patches.first()?.size_id?;
        let layout = self.page(page).ok()?.size(size)?;
        let source = layout.code()?;
        if layout.document_source().is_some() || source.has_model_slots() { return None; }
        let index = source.layer_index().ok()?;
        fn linked(nodes: &[crate::Element]) -> bool {
            nodes.iter().any(|element| element.link.is_some() || linked(&element.children))
        }
        if linked(&layout.elements()) || !patches.iter().all(|patch| {
            patch.size_id == Some(size) && patch.text.is_some() && index.get(patch.id).is_some()
                && patch == &crate::ElementPatch {
                    id:patch.id, size_id:Some(size), text:patch.text.clone(), ..Default::default()
                }
        }) {
            return None;
        }
        Some(size)
    }

    fn set_layout_code(&mut self, page: Uuid, size: Uuid, code: crate::PageCode,
        prefer_source: bool) -> Result<()> {
        let layout = self.page(page)?.size(size).ok_or_else(|| missing("layout"))?;
        let try_upgrade = prefer_source && layout.document_source().is_none()
            && layout.code().is_some_and(|before| preserves_document_hooks(before,&code.html));
        let before = match layout.code() {
            Some(known) => known.clone(),
            None if layout.elements().is_empty() => crate::SharedPageCode::default(),
            None => crate::generate_layout_code(self, page, size)?.into(),
        };
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.replace_document(code);
        transaction.reconcile_logical_groups_for_code_edit()?;
        self.commit_document_or_upgrade(page, size, &before, transaction, try_upgrade)
    }

    fn layout_document_snapshot(&self, page: Uuid, size: Uuid) -> Result<crate::SharedPageCode> {
        match self.page(page)?.size(size).ok_or_else(|| missing("layout"))?.code() {
            Some(known) => Ok(known.clone()),
            None => crate::generate_layout_code(self, page, size).map(Into::into),
        }
    }

    pub(crate) fn apply_document_draft(&mut self, draft: LayoutCodeDraft) -> Result<()> {
        self.apply_code_draft(draft,false)
    }

    fn apply_code_draft(&mut self, draft: LayoutCodeDraft, prefer_source: bool) -> Result<()> {
        use crate::doc_transaction::SourceFile;
        let page = self.page(draft.page_id)?;
        let layout = page.size(draft.size_id).ok_or_else(|| missing("layout"))?;
        let name = format!("{} · {}", page.name, layout.label);
        let keeps_ownership = draft.html.as_ref().is_none_or(|edit|
            layout.code().is_some_and(|code| preserves_document_hooks(code,&edit.text)));
        let try_upgrade = prefer_source && keeps_ownership
            && layout.code().is_some() && layout.document_source().is_none();
        let before = self.layout_document_snapshot(draft.page_id, draft.size_id)?;
        let mut transaction = crate::DocTransaction::begin(&before);
        for (file, edit) in [
            (SourceFile::Html, draft.html),
            (SourceFile::Css, draft.css),
            (SourceFile::Js, draft.js),
        ] {
            if let Some(edit) = edit {
                transaction.apply_file_draft(&name, file, edit)?;
            }
        }
        if transaction.changed() {
            transaction.reconcile_logical_groups_for_code_edit()?;
            self.commit_document_or_upgrade(draft.page_id, draft.size_id, &before, transaction, try_upgrade)?;
        }
        Ok(())
    }

    fn commit_document_or_upgrade(
        &mut self, page: Uuid, size: Uuid, before: &crate::SharedPageCode,
        transaction: crate::DocTransaction, try_upgrade: bool,
    ) -> Result<()> {
        if try_upgrade {
            let mut pending = self.clone();
            pending.commit_compatibility_source_edit(page, size, before, transaction.clone())?;
            let source = pending.layout_document_snapshot(page, size)?;
            if let Ok(upgraded) = crate::canvas_document::prepare_document_layout(&pending, page, size)
                && upgraded.page(page)?.size(size).and_then(|layout| layout.document_source())
                    .is_some_and(|code| code.dormant_layers().is_empty() && code.css.starts_with(&source.css))
            {
                *self = upgraded;
                return Ok(());
            }
        }
        self.commit_compatibility_source_edit(page, size, before, transaction)
    }

    pub(crate) fn commit_layout_document(
        &mut self, page: Uuid, size: Uuid, before: &crate::SharedPageCode,
        transaction: crate::DocTransaction,
    ) -> Result<()> {
        let layout = self.page_mut(page)?.size_mut(size).ok_or_else(|| missing("layout"))?;
        let current = layout.document_source().ok_or_else(||
            Error("This layer edit needs a standalone document.".into()))?;
        ensure(current.same_snapshot(before), "This layout changed before its source edit could be applied.")?;
        transaction.verify_direct_locked_layers_unmodified()?;
        let draft = transaction.draft_snapshot();
        if draft.html.contains("data-d-stroke-box-align") || draft.html.contains("desegnos:stroke-align") {
            crate::document_vector::reconcile_box_stroke_alignments(draft, f64::from(layout.width))?;
        }
        let updated = transaction.commit(current)?;
        layout.install_document_source(updated)
    }

    #[cfg(feature = "legacy-layout-fixtures")]
    pub(crate) fn publish_legacy_clipboard_document(
        &mut self,
        page: Uuid,
        size: Uuid,
        current: &crate::SharedPageCode,
        mut draft: crate::PageCode,
        insertions: Vec<CanvasInsertion>,
    ) -> Result<()> {
        let unsafe_artwork = || Error(
            "The saved clipboard artwork depends on the old layer model. Copy it again from an editable document, or paste it into a legacy layout.".into(),
        );
        let old = current.layer_index()?;
        let snapshot = crate::SharedPageCode::new(draft.clone());
        ensure(!dom_query::Document::from(draft.html.as_str()).select("template[data-desegnos-model]").exists(),
            "The clipboard contains model slots, not self-contained document artwork.")?;
        let index = snapshot.layer_index()?;
        ensure(old.document_order().iter().all(|&id| index.get(id).is_some()),
            "The legacy clipboard would remove existing document layers.")?;
        let mut incoming = Vec::new();
        let mut ids = BTreeSet::new();
        let mut count = 0;
        for insertion in insertions {
            ensure(insertion.page_id == page && insertion.size_id == Some(size),
                "Paste this artwork into the layout it was cut from.")?;
            ensure(!insertion.elements.is_empty(), "There is no cut artwork to restore.")?;
            crate::elements::validate_elements(&insertion.elements, self, &mut ids, &mut count)?;
            for root in &insertion.elements {
                let actual_parent = index.get(root.id).and_then(|layer| layer.parent);
                if let Some(parent) = insertion.parent_id {
                    ensure(actual_parent == Some(parent),
                        "The authored clipboard no longer matches its original parent.")?;
                }
                if let Some(parent) = actual_parent {
                    ensure(!index.locked_by_ancestry(parent),
                        "Unlock the document parent before pasting this artwork.")?;
                }
            }
            incoming.extend(insertion.elements);
        }
        ensure(ids.iter().all(|&id| old.get(id).is_none() && index.get(id).is_some()),
            "The clipboard does not contain a unique authored hook for every restored layer.")?;
        let added: BTreeSet<_> = index.document_order().iter().copied()
            .filter(|&id| old.get(id).is_none()).collect();
        for &id in &added {
            let mut ancestor = Some(id);
            let mut within_snapshot = false;
            while let Some(current_id) = ancestor {
                if ids.contains(&current_id) {
                    within_snapshot = true;
                    break;
                }
                ancestor = index.get(current_id).and_then(|layer| layer.parent);
            }
            ensure(within_snapshot, "The clipboard contains an unrelated new document layer.")?;
        }
        let retained = old.document_order().iter().copied().collect();
        let removed = crate::code_index::remove_authored_elements(&draft.html, &added, &retained)?;
        let stripped = match crate::code_index::clean_removed_code(&draft, removed, &added) {
            Some(source) => source.html,
            None => draft.html.clone(),
        };
        ensure(
            dom_query::Document::from(stripped.as_str()).html()
                == dom_query::Document::from(current.html.as_str()).html(),
            "The clipboard would overwrite unrelated authored markup.",
        )?;
        let mut pictures = BTreeSet::new();
        crate::project_assets::collect_element_pictures(&incoming, &mut pictures);
        if !pictures.is_subset(snapshot.referenced_picture_ids()) {
            return Err(unsafe_artwork());
        }
        fn metadata(
            incoming: &[Element],
            html: &mut String,
            index: &crate::LayerIndex,
            notes: &mut BTreeMap<Uuid, crate::DocumentLayerNotes>,
        ) -> Result<()> {
            for element in incoming {
                let layer = index.get(element.id)
                    .ok_or_else(|| Error("An authored clipboard hook is missing.".into()))?;
                ensure(element.link.is_none() && element.meta.component_overrides.is_empty(),
                    "This old clipboard contains a linked instance. Copy the editable source again.")?;
                ensure(element.visible || layer.html_hidden,
                    "This old clipboard has model-only visibility. Copy the editable source again.")?;
                let mut attrs = Vec::new();
                if layer.name.is_none() && let Some(name) = element.name.as_deref() {
                    attrs.push(("data-d-name", Some(name)));
                }
                if layer.editor_locked.is_none() && element.locked {
                    attrs.push(("data-d-locked", Some("true")));
                }
                if !attrs.is_empty() {
                    *html = crate::code_index::patch_layer_attributes(html, element.id, &attrs)?;
                }
                let note = crate::DocumentLayerNotes {
                    requests: element.meta.requests.clone(),
                    context: element.meta.context.clone(),
                    image_source: element.meta.image_source.clone(),
                };
                if !note.is_empty() { notes.insert(element.id, note); }
                ensure(element.children.iter().all(|child|
                    index.get(child.id).is_some_and(|node| node.parent == Some(element.id))),
                    "The authored clipboard no longer matches its original subtree.")?;
                metadata(&element.children, html, index, notes)?;
            }
            Ok(())
        }
        let mut notes = BTreeMap::new();
        metadata(&incoming, &mut draft.html, &index, &mut notes)?;

        let mut source = self.clone();
        source.page_mut(page)?.size_mut(size).ok_or_else(|| missing("layout"))?.replace_file_code(Some(draft.clone().into()));
        let mut legacy = source.clone();
        legacy.page_mut(page)?.size_mut(size).ok_or_else(|| missing("layout"))?.replace_legacy_elements(incoming.into());
        let expected = crate::CanvasDocument::for_editor_layout(&legacy, page, size)?;
        let mut actual = crate::CanvasDocument::for_editor_layout(&source, page, size)?;
        if expected.css != actual.css && let Some(suffix) = expected.css.strip_prefix(&actual.css) {
            draft.css.push_str(suffix);
            source.page_mut(page)?.size_mut(size).ok_or_else(|| missing("layout"))?.replace_file_code(Some(draft.clone().into()));
            actual = crate::CanvasDocument::for_editor_layout(&source, page, size)?;
        }
        if actual.css != expected.css || actual.js != expected.js || actual.assets != expected.assets {
            return Err(unsafe_artwork());
        }
        if actual.html != expected.html {
            let actual_dom = dom_query::Document::from(actual.html.as_str());
            let expected_dom = dom_query::Document::from(expected.html.as_str());
            if actual_dom.quirks_mode.get() != expected_dom.quirks_mode.get()
                || actual_dom.html() != expected_dom.html()
            {
                return Err(unsafe_artwork());
            }
        }
        let mut transaction = crate::DocTransaction::begin(current);
        transaction.replace_document(draft);
        self.commit_layout_document(page, size, current, transaction)?;
        if !notes.is_empty() {
            self.document_layer_notes.entry(size).or_default().extend(notes);
        }
        Ok(())
    }

    fn patch_page_code_css(
        &mut self,
        page: Uuid,
        size: Uuid,
        selector_id: &str,
        breakpoint: Option<u32>,
        declarations: &BTreeMap<String, Option<String>>,
        prefer_source: bool,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size).ok_or_else(|| missing("layout"))?;
        let try_upgrade = prefer_source && layout.document_source().is_none()
            && layout.code().map_or(!layout.elements().is_empty(), |code|
                !code.html.trim().is_empty() && !code.has_model_slots());
        let before = self.layout_document_snapshot(page, size)?;
        if let Some(target_id) = crate::page_code::selector_target_layer_id(selector_id) {
            if let Ok(index) = before.layer_index()
                && index.locked_by_ancestry(target_id)
            {
                return Err(Error("Unlock the layer before changing its style.".into()));
            }
            if !layout.elements().is_empty()
                && crate::elements::find_element(layout.elements(), target_id)
                    .is_some_and(|el| el.locked)
            {
                return Err(Error("Unlock the layer before changing its style.".into()));
            }
        }
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.patch_css(selector_id, breakpoint, declarations);
        let try_upgrade = try_upgrade && transaction.changed();
        self.commit_document_or_upgrade(page, size, &before, transaction, try_upgrade)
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
        let owner = self.page(page)?;
        let layout = owner.size(size).ok_or_else(|| missing("layout"))?;
        let before = match layout.code() {
            Some(source) => source.clone(),
            None => crate::generate_layout_code(self, page, size)?.into(),
        };
        let mut code = (*before).clone();
        crate::code_index::insert_code_element(&mut code, owner.output, parent_id, id, tag, text, rect)?;
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.replace_document(code);
        self.commit_compatibility_source_edit(page, size, &before, transaction)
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
    let mut refreshed_docs: Vec<(usize, usize, String)> = Vec::new();
    for (p_idx, page) in project.pages.iter().enumerate() {
        for (s_idx, size) in page.sizes.iter().enumerate() {
            if !size.elements().is_empty() {
                continue;
            }
            let Some(code) = size.document_source() else {
                continue;
            };
            if !code.html.contains("data-desegnos-pinned-tint") {
                continue;
            }
            if let Some(updated_html) =
                crate::web_codegen::refresh_document_pinned_tints(project, &code.html, false)
                && updated_html != code.html
            {
                refreshed_docs.push((p_idx, s_idx, updated_html));
            }
        }
    }
    for (p_idx, s_idx, updated_html) in refreshed_docs {
        edit_layout_source(&mut project.pages[p_idx].sizes[s_idx], |code| {
            code.html = updated_html;
        })?;
    }
    let styles = project.styles.clone();
    for page in &mut project.pages {
        for size in &mut page.sizes {
            if size.elements().is_empty() { continue; }
            let mut tinted = Vec::new();
            collect_tinted(size.elements(), style_id, &mut tinted);
            let Some(code) = size.legacy_code_mut().filter(|c| !c.html.trim().is_empty()) else {
                continue;
            };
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
    let scheme = page.color_scheme();
    let background = &page.background;
    for layout in &mut page.sizes {
        edit_layout_source(layout, |code| {
            crate::page_code::set_generated_background(code, background);
            if previous_scheme != scheme {
                crate::page_code::set_generated_appearance(code, scheme);
            }
        })?;
    }
    Ok(())
}

fn sync_generated_appearance(page: &mut Page) -> Result<()> {
    let scheme = page.color_scheme();
    for layout in &mut page.sizes {
        edit_layout_source(layout, |code| {
            crate::page_code::set_generated_appearance(code, scheme);
        })?;
    }
    Ok(())
}

fn edit_layout_source(
    layout: &mut crate::PageSize,
    edit: impl FnOnce(&mut crate::PageCode),
) -> Result<()> {
    if let Some(source) = layout.document_source() {
        let mut transaction = crate::DocTransaction::begin(source);
        transaction.edit_code(|draft| {
            edit(draft);
            Ok(())
        })?;
        let updated = transaction.commit(source)?;
        layout.install_document_source(updated)?;
    } else if let Some(legacy) = layout.legacy_code_mut() {
        edit(legacy);
    }
    Ok(())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindTargetKind {
    Text,
    UrlAttr,
    SvgColourAttr,
    InlineStyleUrl,
    InlineStyleColour,
    StyleTagUrl,
    StyleTagColour,
    CssUrl,
    CssColour,
}

impl FindTargetKind {
    fn matches_scope(self, scope: &str) -> bool {
        match scope {
            "text" => matches!(self, Self::Text),
            "url" => matches!(self, Self::UrlAttr | Self::InlineStyleUrl | Self::StyleTagUrl | Self::CssUrl),
            "colour" => matches!(
                self,
                Self::SvgColourAttr | Self::InlineStyleColour | Self::StyleTagColour | Self::CssColour
            ),
            "all" => true,
            _ => false,
        }
    }

    fn is_colour(self) -> bool {
        matches!(
            self,
            Self::SvgColourAttr | Self::InlineStyleColour | Self::StyleTagColour | Self::CssColour
        )
    }

    fn is_html_text(self) -> bool {
        matches!(self, Self::Text)
    }

    fn is_html_attr(self) -> bool {
        matches!(
            self,
            Self::UrlAttr | Self::SvgColourAttr | Self::InlineStyleUrl | Self::InlineStyleColour
        )
    }

    fn is_css_source(self) -> bool {
        matches!(self, Self::CssUrl | Self::CssColour)
    }

    fn is_css_url(self) -> bool {
        matches!(self, Self::InlineStyleUrl | Self::StyleTagUrl | Self::CssUrl)
    }

    fn field_label(self, has_element: bool) -> &'static str {
        match self {
            Self::Text => if has_element { "text" } else { "html" },
            Self::UrlAttr | Self::InlineStyleUrl | Self::StyleTagUrl | Self::CssUrl => "url",
            Self::SvgColourAttr | Self::InlineStyleColour | Self::StyleTagColour => "colour",
            Self::CssColour => if has_element { "colour" } else { "css" },
        }
    }
}

#[derive(Debug, Clone)]
struct FindTarget {
    range: std::ops::Range<usize>,
    kind: FindTargetKind,
    element_id: Option<Uuid>,
    selector: Option<String>,
    prop_name: Option<String>,
    unquoted_attr: bool,
    css_url_quoted: bool,
}

fn decode_html_entity(raw: &str) -> Option<(String, usize)> {
    if !raw.starts_with('&') {
        return None;
    }
    let semi = raw[1..].find(';')?;
    if semi == 0 || semi > 32 {
        return None;
    }
    let body = &raw[1..1 + semi];
    let consumed = semi + 2;
    if let Some(num) = body.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        let ch = char::from_u32(code)?;
        return Some((ch.to_string(), consumed));
    }
    if !body.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let fast = match body {
        "amp" | "AMP" => Some("&"),
        "lt" | "LT" => Some("<"),
        "gt" | "GT" => Some(">"),
        "quot" | "QUOT" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some("\u{00A0}"),
        _ => None,
    };
    if let Some(decoded) = fast {
        return Some((decoded.to_owned(), consumed));
    }
    let raw_entity = &raw[..consumed];
    let decoded = dom_query::Document::from(format!("<p>{raw_entity}</p>"))
        .select("p")
        .text()
        .to_string();
    if decoded != raw_entity && !decoded.is_empty() {
        Some((decoded, consumed))
    } else {
        None
    }
}

fn decode_html_entities_with_spans(raw: &str) -> (String, Vec<(usize, std::ops::Range<usize>)>) {
    let mut decoded = String::with_capacity(raw.len());
    let mut spans = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw.as_bytes()[i] == b'&'
            && let Some((rep, consumed)) = decode_html_entity(&raw[i..])
        {
            for ch in rep.chars() {
                let d_start = decoded.len();
                decoded.push(ch);
                spans.push((d_start, i..i + consumed));
            }
            i += consumed;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        let clen = ch.len_utf8();
        let d_start = decoded.len();
        decoded.push(ch);
        spans.push((d_start, i..i + clen));
        i += clen;
    }
    (decoded, spans)
}

fn decoded_range_to_raw(
    spans: &[(usize, std::ops::Range<usize>)],
    range: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    if range.is_empty() {
        return None;
    }
    let start_idx = spans.binary_search_by_key(&range.start, |(d, _)| *d).ok()?;
    let mut end_idx = start_idx;
    while end_idx + 1 < spans.len() && spans[end_idx + 1].0 < range.end {
        end_idx += 1;
    }
    Some(spans[start_idx].1.start..spans[end_idx].1.end)
}

fn is_valid_css_colour_value(candidate: &str, allow_svg_none: bool) -> bool {
    use lightningcss::traits::Parse;
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return false;
    }
    if allow_svg_none && trimmed.eq_ignore_ascii_case("none") {
        return true;
    }
    lightningcss::values::color::CssColor::parse_string(trimmed).is_ok()
}

fn is_safe_css_url_replacement(replacement: &str, quoted: bool) -> bool {
    if replacement.contains(['"', '\'', '(', ')', ';', '{', '}', '\\', '\n', '\r'])
        || replacement.contains("/*")
        || replacement.contains("*/")
        || replacement.to_ascii_lowercase().contains("</style")
    {
        return false;
    }
    if !quoted && replacement.chars().any(char::is_whitespace) {
        return false;
    }
    true
}

fn html_attr_value_needs_quoting(value: &str) -> bool {
    value.is_empty()
        || value
            .chars()
            .any(|c| c.is_ascii_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>' | '`'))
}

fn find_all_occurrences(
    haystack: &str,
    needle: &str,
    case_sensitive: bool,
) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    if needle.is_empty() {
        return ranges;
    }
    if case_sensitive {
        let mut start = 0;
        while let Some(pos) = haystack[start..].find(needle) {
            let abs = start + pos;
            let end = abs + needle.len();
            ranges.push(abs..end);
            start = end;
        }
        return ranges;
    }
    let lower_hay = haystack.to_lowercase();
    let lower_needle = needle.to_lowercase();
    let mut start = 0;
    while let Some(pos) = lower_hay[start..].find(&lower_needle) {
        let abs = start + pos;
        let end = abs + lower_needle.len();
        if haystack.is_char_boundary(abs) && haystack.is_char_boundary(end) {
            ranges.push(abs..end);
            start = end;
        } else {
            break;
        }
    }
    ranges
}

fn escape_html_text_replacement(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_html_attr_replacement(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_void_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input"
            | "link" | "meta" | "param" | "source" | "track" | "wbr"
    )
}

fn is_css_colour_property(prop: &str) -> bool {
    let p = prop.trim();
    p.starts_with("--")
        || matches!(
            p.to_ascii_lowercase().as_str(),
            "color"
                | "background"
                | "background-color"
                | "background-image"
                | "border"
                | "border-color"
                | "border-top"
                | "border-right"
                | "border-bottom"
                | "border-left"
                | "border-top-color"
                | "border-right-color"
                | "border-bottom-color"
                | "border-left-color"
                | "outline"
                | "outline-color"
                | "box-shadow"
                | "text-shadow"
                | "fill"
                | "stroke"
                | "stop-color"
                | "flood-color"
                | "lighting-color"
                | "caret-color"
                | "accent-color"
                | "text-decoration"
                | "text-decoration-color"
                | "column-rule"
                | "column-rule-color"
        )
}

fn is_css_named_colour(token: &str) -> bool {
    matches!(
        token.to_ascii_lowercase().as_str(),
        "transparent" | "currentcolor" | "black" | "white" | "red" | "green" | "blue"
            | "yellow" | "cyan" | "magenta" | "gray" | "grey" | "silver" | "maroon"
            | "olive" | "lime" | "aqua" | "teal" | "navy" | "fuchsia" | "purple"
            | "orange" | "pink" | "brown" | "gold" | "coral" | "crimson" | "indigo"
            | "ivory" | "khaki" | "lavender" | "linen" | "mintcream" | "navyblue"
            | "orchid" | "peru" | "plum" | "salmon" | "sienna" | "snow" | "tan"
            | "thistle" | "tomato" | "turquoise" | "violet" | "wheat" | "rebeccapurple"
            | "aliceblue" | "antiquewhite" | "aquamarine" | "azure" | "beige" | "bisque"
            | "blanchedalmond" | "blueviolet" | "burlywood" | "cadetblue" | "chartreuse"
            | "chocolate" | "cornflowerblue" | "cornsilk" | "darkblue" | "darkcyan"
            | "darkgoldenrod" | "darkgray" | "darkgreen" | "darkgrey" | "darkkhaki"
            | "darkmagenta" | "darkolivegreen" | "darkorange" | "darkorchid" | "darkred"
            | "darksalmon" | "darkseagreen" | "darkslateblue" | "darkslategray" | "darkslategrey"
            | "darkturquoise" | "darkviolet" | "deeppink" | "deepskyblue" | "dimgray"
            | "dimgrey" | "dodgerblue" | "firebrick" | "floralwhite" | "forestgreen"
            | "gainsboro" | "ghostwhite" | "goldenrod" | "greenyellow" | "honeydew"
            | "hotpink" | "indianred" | "lawngreen" | "lemonchiffon" | "lightblue"
            | "lightcoral" | "lightcyan" | "lightgoldenrodyellow" | "lightgray" | "lightgreen"
            | "lightgrey" | "lightpink" | "lightsalmon" | "lightseagreen" | "lightskyblue"
            | "lightslategray" | "lightslategrey" | "lightsteelblue" | "lightyellow"
            | "limegreen" | "mediumaquamarine" | "mediumblue" | "mediumorchid"
            | "mediumpurple" | "mediumseagreen" | "mediumslateblue" | "mediumspringgreen"
            | "mediumturquoise" | "mediumvioletred" | "midnightblue" | "mistyrose"
            | "moccasin" | "navajowhite" | "oldlace" | "olivedrab" | "orangered"
            | "palegoldenrod" | "palegreen" | "paleturquoise" | "palevioletred"
            | "papayawhip" | "peachpuff" | "powderblue" | "rosybrown" | "royalblue"
            | "saddlebrown" | "sandybrown" | "seagreen" | "seashell" | "skyblue"
            | "slateblue" | "slategray" | "slategrey" | "springgreen" | "steelblue"
            | "whitesmoke" | "yellowgreen"
    )
}

fn scan_css_value_tokens(
    value: &str,
    base_offset: usize,
    prop_name: &str,
    url_kind: FindTargetKind,
    colour_kind: FindTargetKind,
    element_id: Option<Uuid>,
    selector: Option<&str>,
    out: &mut Vec<FindTarget>,
) {
    let bytes = value.as_bytes();
    let prop_lower = prop_name.trim().to_ascii_lowercase();
    if prop_lower == "content" {
        return;
    }
    let allow_named_colours = is_css_colour_property(prop_name);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'#' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            let hex_len = i - start - 1;
            if matches!(hex_len, 3 | 4 | 6 | 8)
                && !bytes.get(i).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            {
                out.push(FindTarget {
                    range: (base_offset + start)..(base_offset + i),
                    kind: colour_kind,
                    element_id,
                    selector: selector.map(str::to_owned),
                    prop_name: Some(prop_name.trim().to_owned()),
                    unquoted_attr: false,
                    css_url_quoted: false,
                });
            }
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'-' || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
            {
                i += 1;
            }
            let ident = &value[start..i];
            if bytes.get(i) == Some(&b'(') {
                let lower = ident.to_ascii_lowercase();
                let args_start = i + 1;
                let mut depth = 1usize;
                let mut j = args_start;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'"' | b'\'' => {
                            let q = bytes[j];
                            j += 1;
                            while j < bytes.len() {
                                if bytes[j] == b'\\' {
                                    j = (j + 2).min(bytes.len());
                                    continue;
                                }
                                if bytes[j] == q {
                                    j += 1;
                                    break;
                                }
                                j += 1;
                            }
                        }
                        b'(' => {
                            depth += 1;
                            j += 1;
                        }
                        b')' => {
                            depth -= 1;
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
                let args_end = if depth == 0 { j - 1 } else { j };
                if lower == "url" {
                    let mut u_start = args_start;
                    let mut u_end = args_end;
                    while u_start < u_end && bytes[u_start].is_ascii_whitespace() {
                        u_start += 1;
                    }
                    while u_end > u_start && bytes[u_end - 1].is_ascii_whitespace() {
                        u_end -= 1;
                    }
                    let mut quoted = false;
                    if u_end >= u_start + 2
                        && ((bytes[u_start] == b'"' && bytes[u_end - 1] == b'"')
                            || (bytes[u_start] == b'\'' && bytes[u_end - 1] == b'\''))
                    {
                        u_start += 1;
                        u_end -= 1;
                        quoted = true;
                    }
                    if u_end > u_start {
                        out.push(FindTarget {
                            range: (base_offset + u_start)..(base_offset + u_end),
                            kind: url_kind,
                            element_id,
                            selector: selector.map(str::to_owned),
                            prop_name: Some(prop_name.trim().to_owned()),
                            unquoted_attr: false,
                            css_url_quoted: quoted,
                        });
                    }
                    i = j;
                    continue;
                }
                if matches!(
                    lower.as_str(),
                    "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch" | "color"
                ) {
                    out.push(FindTarget {
                        range: (base_offset + start)..(base_offset + j),
                        kind: colour_kind,
                        element_id,
                        selector: selector.map(str::to_owned),
                        prop_name: Some(prop_name.trim().to_owned()),
                        unquoted_attr: false,
                        css_url_quoted: false,
                    });
                    i = j;
                    continue;
                }
                i = args_start;
                continue;
            }
            if allow_named_colours && is_css_named_colour(ident) {
                out.push(FindTarget {
                    range: (base_offset + start)..(base_offset + i),
                    kind: colour_kind,
                    element_id,
                    selector: selector.map(str::to_owned),
                    prop_name: Some(prop_name.trim().to_owned()),
                    unquoted_attr: false,
                    css_url_quoted: false,
                });
            }
            continue;
        }
        i += 1;
    }
}

fn split_selector_arms(selector: &str) -> Vec<&str> {
    let mut arms = Vec::new();
    let bytes = selector.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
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
                continue;
            }
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 => {
                let arm = selector[start..i].trim();
                if !arm.is_empty() {
                    arms.push(arm);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = selector[start..].trim();
    if !tail.is_empty() {
        arms.push(tail);
    }
    arms
}

fn resolve_nested_selector(parent: Option<&str>, nested: &str) -> String {
    let nested = nested.trim();
    let Some(parent) = parent.map(str::trim).filter(|p| !p.is_empty()) else {
        return nested.to_owned();
    };
    let parent_arms = split_selector_arms(parent);
    let nested_arms = split_selector_arms(nested);
    if parent_arms.is_empty() || nested_arms.is_empty() {
        return nested.to_owned();
    }
    let mut combined = Vec::new();
    for p in &parent_arms {
        for n in &nested_arms {
            if n.contains('&') {
                combined.push(n.replace('&', p));
            } else {
                combined.push(format!("{p} {n}"));
            }
        }
    }
    combined.join(", ")
}

fn scan_css_declarations_with_offset(
    decls: &str,
    base_offset: usize,
    url_kind: FindTargetKind,
    colour_kind: FindTargetKind,
    element_id: Option<Uuid>,
    selector: Option<&str>,
    out: &mut Vec<FindTarget>,
) {
    let bytes = decls.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b';') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let stmt_start = i;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut first_colon: Option<usize> = None;
        while i < bytes.len() {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                b'(' => {
                    paren += 1;
                    i += 1;
                }
                b')' => {
                    paren = paren.saturating_sub(1);
                    i += 1;
                }
                b'[' => {
                    bracket += 1;
                    i += 1;
                }
                b']' => {
                    bracket = bracket.saturating_sub(1);
                    i += 1;
                }
                b':' if paren == 0 && bracket == 0 && first_colon.is_none() => {
                    first_colon = Some(i);
                    i += 1;
                }
                b';' | b'{' if paren == 0 && bracket == 0 => break,
                _ => i += 1,
            }
        }
        if i < bytes.len() && bytes[i] == b'{' {
            let nested_header = decls[stmt_start..i].trim();
            let body_start = i + 1;
            let mut depth = 1usize;
            i = body_start;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'/' if bytes.get(i + 1) == Some(&b'*') => {
                        i += 2;
                        while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                            i += 1;
                        }
                        i = (i + 2).min(bytes.len());
                    }
                    b'"' | b'\'' => {
                        let q = bytes[i];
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
                    }
                    b'{' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' => {
                        depth -= 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let body_end = if depth == 0 { i - 1 } else { i };
            let body = &decls[body_start..body_end];
            if nested_header.starts_with('@') {
                scan_css_declarations_with_offset(
                    body,
                    base_offset + body_start,
                    url_kind,
                    colour_kind,
                    element_id,
                    selector,
                    out,
                );
            } else {
                let combined = resolve_nested_selector(selector, nested_header);
                let nested_el_id = selector_single_layer_id(&combined);
                scan_css_declarations_with_offset(
                    body,
                    base_offset + body_start,
                    url_kind,
                    colour_kind,
                    nested_el_id,
                    Some(&combined),
                    out,
                );
            }
            continue;
        }
        let stmt_end = i;
        if let Some(colon) = first_colon {
            let prop_name = decls[stmt_start..colon].trim();
            let val_start = colon + 1;
            if stmt_end > val_start && !prop_name.is_empty() {
                scan_css_value_tokens(
                    &decls[val_start..stmt_end],
                    base_offset + val_start,
                    prop_name,
                    url_kind,
                    colour_kind,
                    element_id,
                    selector,
                    out,
                );
            }
        }
        if i < bytes.len() && bytes[i] == b';' {
            i += 1;
        }
    }
}

fn selector_single_layer_id(selector: &str) -> Option<Uuid> {
    if split_selector_arms(selector).len() != 1 {
        return None;
    }
    let mut found = BTreeSet::new();
    for attr in ["data-d=\"", "data-d='", "data-desegnos-id=\"", "data-desegnos-id='"] {
        let mut cursor = 0;
        while let Some(pos) = selector[cursor..].find(attr) {
            let start = cursor + pos + attr.len();
            let quote = attr.as_bytes()[attr.len() - 1] as char;
            if let Some(end_rel) = selector[start..].find(quote) {
                if let Ok(uuid) = Uuid::parse_str(&selector[start..start + end_rel]) {
                    found.insert(uuid);
                }
                cursor = start + end_rel + 1;
            } else {
                break;
            }
        }
    }
    if found.len() == 1 {
        found.into_iter().next()
    } else {
        None
    }
}

fn scan_css_block_with_offset(
    css: &str,
    base_offset: usize,
    url_kind: FindTargetKind,
    colour_kind: FindTargetKind,
    out: &mut Vec<FindTarget>,
) {
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let header_start = i;
        while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                _ => i += 1,
            }
        }
        let header = css[header_start..i].trim();
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b';' {
            if header.to_ascii_lowercase().starts_with("@import") {
                scan_css_value_tokens(
                    &css[header_start..i],
                    base_offset + header_start,
                    "@import",
                    url_kind,
                    colour_kind,
                    None,
                    None,
                    out,
                );
            }
            i += 1;
            continue;
        }
        let body_start = i + 1;
        let mut depth = 1usize;
        i = body_start;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    i += 1;
                }
                _ => i += 1,
            }
        }
        let body_end = if depth == 0 { i - 1 } else { i };
        let body = &css[body_start..body_end];
        let header_lower = header.to_ascii_lowercase();
        if header_lower.starts_with("@media")
            || header_lower.starts_with("@supports")
            || header_lower.starts_with("@layer")
            || header_lower.starts_with("@container")
            || header_lower.starts_with("@scope")
            || header_lower.starts_with("@keyframes")
            || header_lower.starts_with("@-webkit-keyframes")
        {
            scan_css_block_with_offset(body, base_offset + body_start, url_kind, colour_kind, out);
        } else {
            let el_id = selector_single_layer_id(header);
            scan_css_declarations_with_offset(
                body,
                base_offset + body_start,
                url_kind,
                colour_kind,
                el_id,
                Some(header),
                out,
            );
        }
    }
}

fn scan_html_find_targets(html: &str) -> Vec<FindTarget> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut stack: Vec<(String, Option<Uuid>)> = Vec::new();
    let mut i = 0;
    let mut text_start = 0;

    let current_layer = |stack: &[(String, Option<Uuid>)]| -> Option<Uuid> {
        stack.iter().rev().find_map(|(_, id)| *id)
    };

    let push_text = |out: &mut Vec<FindTarget>, range: std::ops::Range<usize>, element_id: Option<Uuid>| {
        out.push(FindTarget {
            range,
            kind: FindTargetKind::Text,
            element_id,
            selector: None,
            prop_name: None,
            unquoted_attr: false,
            css_url_quoted: false,
        });
    };

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html_starts_with_ascii_ci(bytes, i, b"<!--") {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            i = html_find_ascii_ci(bytes, i + 4, b"-->")
                .map_or(bytes.len(), |pos| pos + 3);
            text_start = i;
            continue;
        }
        if html_matches_open_tag(bytes, i, b"script") || html_matches_open_tag(bytes, i, b"template") {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            let tag = if html_matches_open_tag(bytes, i, b"script") {
                b"script".as_slice()
            } else {
                b"template".as_slice()
            };
            i = html_skip_raw_element(bytes, i, tag);
            text_start = i;
            continue;
        }
        if html_matches_open_tag(bytes, i, b"style") {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            if let Some((body_start, body_end, element_end)) =
                html_raw_element_bounds(bytes, i, b"style")
            {
                if body_end > body_start {
                    scan_css_block_with_offset(
                        &html[body_start..body_end],
                        body_start,
                        FindTargetKind::StyleTagUrl,
                        FindTargetKind::StyleTagColour,
                        &mut out,
                    );
                }
                i = element_end;
            } else {
                i = bytes.len();
            }
            text_start = i;
            continue;
        }
        if let Some(&rcdata_tag) = [b"textarea".as_slice(), b"title".as_slice()]
            .iter()
            .find(|&&tag| html_matches_open_tag(bytes, i, tag))
        {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            let own_id = html_skip_tag(bytes, i + 1)
                .and_then(|gt| parse_tag_data_d(&html[i..=gt]))
                .or_else(|| current_layer(&stack));
            if let Some((body_start, body_end, element_end)) =
                html_raw_element_bounds(bytes, i, rcdata_tag)
            {
                if body_end > body_start {
                    push_text(&mut out, body_start..body_end, own_id);
                }
                i = element_end;
            } else {
                i = bytes.len();
            }
            text_start = i;
            continue;
        }
        if bytes.get(i + 1) == Some(&b'/')
            && let Some(gt) = html_skip_tag(bytes, i + 2)
        {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            let close_name = html[i + 2..gt].trim().to_ascii_lowercase();
            if let Some(pos) = stack.iter().rposition(|(t, _)| *t == close_name) {
                stack.truncate(pos);
            }
            i = gt + 1;
            text_start = i;
            continue;
        }
        if bytes.get(i + 1).is_some_and(|b| matches!(b, b'!' | b'?'))
            && let Some(gt) = html_skip_tag(bytes, i + 1)
        {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            i = gt + 1;
            text_start = i;
            continue;
        }
        if bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic)
            && let Some(gt) = html_skip_tag(bytes, i + 1)
        {
            if i > text_start {
                push_text(&mut out, text_start..i, current_layer(&stack));
            }
            let mut j = i + 1;
            let tag_start = j;
            while j < gt && !bytes[j].is_ascii_whitespace() && bytes[j] != b'/' {
                j += 1;
            }
            let tag_name = html[tag_start..j].to_ascii_lowercase();
            let self_closing = gt > i + 1 && bytes[gt - 1] == b'/';
            let mut tag_id: Option<Uuid> = None;
            let mut attrs: Vec<(&str, std::ops::Range<usize>, bool)> = Vec::new();
            while j < gt {
                while j < gt && (bytes[j].is_ascii_whitespace() || bytes[j] == b'/') {
                    j += 1;
                }
                if j >= gt {
                    break;
                }
                let name_start = j;
                while j < gt && !bytes[j].is_ascii_whitespace() && bytes[j] != b'=' && bytes[j] != b'/' {
                    j += 1;
                }
                let name = &html[name_start..j];
                while j < gt && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < gt && bytes[j] == b'=' {
                    j += 1;
                    while j < gt && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let (val_range, unquoted) = if j < gt && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let quote = bytes[j];
                        j += 1;
                        let vs = j;
                        while j < gt && bytes[j] != quote {
                            j += 1;
                        }
                        let ve = j;
                        if j < gt {
                            j += 1;
                        }
                        (vs..ve, false)
                    } else {
                        let vs = j;
                        while j < gt && !bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        (vs..j, true)
                    };
                    if name.eq_ignore_ascii_case("data-d")
                        || name.eq_ignore_ascii_case("data-desegnos-id")
                    {
                        if let Ok(uuid) = Uuid::parse_str(html[val_range.clone()].trim()) {
                            tag_id = Some(uuid);
                        }
                    } else if !val_range.is_empty() {
                        attrs.push((name, val_range, unquoted));
                    }
                }
            }
            let owner_id = tag_id.or_else(|| current_layer(&stack));
            for (name, val_range, unquoted) in attrs {
                if name.eq_ignore_ascii_case("href")
                    || name.eq_ignore_ascii_case("src")
                    || name.eq_ignore_ascii_case("action")
                    || name.eq_ignore_ascii_case("poster")
                    || name.eq_ignore_ascii_case("xlink:href")
                {
                    out.push(FindTarget {
                        range: val_range,
                        kind: FindTargetKind::UrlAttr,
                        element_id: owner_id,
                        selector: None,
                        prop_name: None,
                        unquoted_attr: unquoted,
                        css_url_quoted: false,
                    });
                } else if name.eq_ignore_ascii_case("fill")
                    || name.eq_ignore_ascii_case("stroke")
                    || name.eq_ignore_ascii_case("stop-color")
                    || name.eq_ignore_ascii_case("flood-color")
                    || name.eq_ignore_ascii_case("lighting-color")
                {
                    out.push(FindTarget {
                        range: val_range,
                        kind: FindTargetKind::SvgColourAttr,
                        element_id: owner_id,
                        selector: None,
                        prop_name: None,
                        unquoted_attr: unquoted,
                        css_url_quoted: false,
                    });
                } else if name.eq_ignore_ascii_case("style") {
                    let raw_style = &html[val_range.clone()];
                    let (decoded_style, style_spans) = decode_html_entities_with_spans(raw_style);
                    let mut style_targets = Vec::new();
                    scan_css_declarations_with_offset(
                        &decoded_style,
                        0,
                        FindTargetKind::InlineStyleUrl,
                        FindTargetKind::InlineStyleColour,
                        owner_id,
                        None,
                        &mut style_targets,
                    );
                    for mut target in style_targets {
                        if let Some(raw_rel) = decoded_range_to_raw(&style_spans, target.range) {
                            target.range =
                                (val_range.start + raw_rel.start)..(val_range.start + raw_rel.end);
                            target.unquoted_attr = unquoted;
                            out.push(target);
                        }
                    }
                }
            }
            if !self_closing && !is_void_html_tag(&tag_name) {
                stack.push((tag_name, tag_id));
            }
            i = gt + 1;
            text_start = i;
            continue;
        }
        i += 1;
    }
    if text_start < bytes.len() {
        push_text(&mut out, text_start..bytes.len(), current_layer(&stack));
    }
    out
}

fn parse_tag_data_d(opening_tag: &str) -> Option<Uuid> {
    for attr in ["data-d=\"", "data-d='", "data-desegnos-id=\"", "data-desegnos-id='"] {
        if let Some(pos) = opening_tag.find(attr) {
            let start = pos + attr.len();
            let quote = attr.as_bytes()[attr.len() - 1] as char;
            if let Some(end) = opening_tag[start..].find(quote)
                && let Ok(uuid) = Uuid::parse_str(opening_tag[start..start + end].trim())
            {
                return Some(uuid);
            }
        }
    }
    None
}

fn html_has_layer_hook_match(html: &str, query: &str, case_sensitive: bool) -> bool {
    if query.is_empty() {
        return false;
    }
    let doc = dom_query::Document::from(html);
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        for attr in ["data-d", "data-desegnos-id"] {
            if let Some(val) = node.attr(attr)
                && contains_query(&val, query, case_sensitive)
            {
                return true;
            }
        }
    }
    false
}

fn is_css_inherited_property(prop: &str) -> bool {
    let lower = prop.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "color"
            | "caret-color"
            | "accent-color"
            | "fill"
            | "stroke"
            | "font"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-align"
            | "text-indent"
            | "text-transform"
            | "text-shadow"
            | "white-space"
            | "visibility"
            | "cursor"
            | "direction"
            | "quotes"
            | "tab-size"
            | "writing-mode"
            | "color-scheme"
            | "all"
    ) || lower.starts_with("font-")
        || lower.starts_with("list-style")
}

fn layer_has_locked_descendant(index: &crate::LayerIndex, root: Uuid) -> bool {
    let mut stack = vec![root];
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if id != root && index.locked_by_ancestry(id) {
            return true;
        }
        if let Some(members) = index.logical_members(id) {
            stack.extend_from_slice(members);
        }
        if let Some(entry) = index.get(id) {
            stack.extend_from_slice(&entry.children);
        }
    }
    false
}

fn css_selector_has_locked_descendant(
    selector: &str,
    html: &str,
    index: &crate::LayerIndex,
) -> bool {
    let dom = dom_query::Document::from(html);
    for part in split_selector_arms(selector) {
        let base = part
            .split("::")
            .next()
            .unwrap_or("")
            .replace(":hover", "")
            .replace(":focus-visible", "")
            .replace(":focus-within", "")
            .replace(":focus", "")
            .replace(":active", "")
            .replace(":visited", "");
        let trimmed = base.trim();
        if trimmed.is_empty() {
            continue;
        }
        let selected = dom.select(trimmed);
        for node in selected.nodes() {
            for desc in node.descendants_it() {
                if let Ok(Some(id)) = crate::layer_index::layer_hook(&desc)
                    && index.locked_by_ancestry(id)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn css_selector_touches_locked_layer(
    selector: &str,
    html: &str,
    index: &crate::LayerIndex,
) -> bool {
    let dom = dom_query::Document::from(html);
    for part in split_selector_arms(selector) {
        let base = part
            .split("::")
            .next()
            .unwrap_or("")
            .replace(":hover", "")
            .replace(":focus-visible", "")
            .replace(":focus-within", "")
            .replace(":focus", "")
            .replace(":active", "")
            .replace(":visited", "");
        let trimmed = base.trim();
        if trimmed.is_empty() {
            continue;
        }
        let selected = dom.select(trimmed);
        for node in selected.nodes() {
            if let Ok(Some(id)) = crate::layer_index::layer_hook(node)
                && index.locked_by_ancestry(id)
            {
                return true;
            }
            for ancestor in node.ancestors_it(None) {
                if let Ok(Some(id)) = crate::layer_index::layer_hook(&ancestor)
                    && index.locked_by_ancestry(id)
                {
                    return true;
                }
            }
        }
    }
    false
}

fn extract_css_var_names(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = value.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    let bytes = value.as_bytes();
    let mut i = 0;
    while i + 4 <= lbytes.len() {
        if &lbytes[i..i + 4] == b"var(" {
            let boundary = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'-'
                    || bytes[i - 1] == b'_');
            if boundary {
                let mut j = i + 4;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let start = j;
                while j < bytes.len()
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
                {
                    j += 1;
                }
                let name = &value[start..j];
                if name.starts_with("--") && name.len() > 2 {
                    out.push(name.to_owned());
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn collect_css_var_deps_in_decls(
    decls: &str,
    selector: Option<&str>,
    element_id: Option<Uuid>,
    inline_has_locked_descendant: bool,
    html: &str,
    index: &crate::LayerIndex,
    locked_vars: &mut BTreeSet<String>,
    deps: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let rule_locked = element_id.is_some_and(|id| index.locked_by_ancestry(id))
        || selector.is_some_and(|sel| css_selector_touches_locked_layer(sel, html, index));
    let rule_has_locked_descendant = inline_has_locked_descendant
        || element_id.is_some_and(|id| layer_has_locked_descendant(index, id))
        || selector.is_some_and(|sel| css_selector_has_locked_descendant(sel, html, index));
    let bytes = decls.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b';') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let stmt_start = i;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut first_colon = None;
        while i < bytes.len() {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                b'(' => {
                    paren += 1;
                    i += 1;
                }
                b')' => {
                    paren = paren.saturating_sub(1);
                    i += 1;
                }
                b'[' => {
                    bracket += 1;
                    i += 1;
                }
                b']' => {
                    bracket = bracket.saturating_sub(1);
                    i += 1;
                }
                b':' if paren == 0 && bracket == 0 && first_colon.is_none() => {
                    first_colon = Some(i);
                    i += 1;
                }
                b';' | b'{' if paren == 0 && bracket == 0 => break,
                _ => i += 1,
            }
        }
        if i < bytes.len() && bytes[i] == b'{' {
            let nested_header = decls[stmt_start..i].trim();
            let body_start = i + 1;
            let mut depth = 1usize;
            i = body_start;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'/' if bytes.get(i + 1) == Some(&b'*') => {
                        i += 2;
                        while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                            i += 1;
                        }
                        i = (i + 2).min(bytes.len());
                    }
                    b'"' | b'\'' => {
                        let q = bytes[i];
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
                    }
                    b'{' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' => {
                        depth -= 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            let body_end = if depth == 0 { i - 1 } else { i };
            let body = &decls[body_start..body_end];
            if nested_header.starts_with('@') {
                collect_css_var_deps_in_decls(
                    body,
                    selector,
                    element_id,
                    inline_has_locked_descendant,
                    html,
                    index,
                    locked_vars,
                    deps,
                );
            } else {
                let combined = resolve_nested_selector(selector, nested_header);
                let nested_el_id = selector_single_layer_id(&combined);
                collect_css_var_deps_in_decls(
                    body,
                    Some(&combined),
                    nested_el_id,
                    false,
                    html,
                    index,
                    locked_vars,
                    deps,
                );
            }
            continue;
        }
        let stmt_end = i;
        if let Some(colon) = first_colon {
            let prop = decls[stmt_start..colon].trim();
            let val = &decls[colon + 1..stmt_end];
            let vars = extract_css_var_names(val);
            if prop.starts_with("--") {
                if !vars.is_empty() {
                    deps.entry(prop.to_owned()).or_default().extend(vars.iter().cloned());
                }
                if rule_locked {
                    locked_vars.insert(prop.to_owned());
                }
            }
            if rule_locked || (rule_has_locked_descendant && is_css_inherited_property(prop)) {
                locked_vars.extend(vars);
            }
        }
        if i < bytes.len() && bytes[i] == b';' {
            i += 1;
        }
    }
}

fn collect_css_var_deps_in_block(
    css: &str,
    html: &str,
    index: &crate::LayerIndex,
    locked_vars: &mut BTreeSet<String>,
    deps: &mut BTreeMap<String, BTreeSet<String>>,
) {
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        let header_start = i;
        while i < bytes.len() && bytes[i] != b'{' && bytes[i] != b';' {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                _ => i += 1,
            }
        }
        let header = css[header_start..i].trim();
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b';' {
            i += 1;
            continue;
        }
        let body_start = i + 1;
        let mut depth = 1usize;
        i = body_start;
        while i < bytes.len() && depth > 0 {
            match bytes[i] {
                b'/' if bytes.get(i + 1) == Some(&b'*') => {
                    i += 2;
                    while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(bytes.len());
                }
                b'"' | b'\'' => {
                    let q = bytes[i];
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
                }
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    i += 1;
                }
                _ => i += 1,
            }
        }
        let body_end = if depth == 0 { i - 1 } else { i };
        let body = &css[body_start..body_end];
        let header_lower = header.to_ascii_lowercase();
        if header_lower.starts_with("@media")
            || header_lower.starts_with("@supports")
            || header_lower.starts_with("@layer")
            || header_lower.starts_with("@container")
            || header_lower.starts_with("@scope")
            || header_lower.starts_with("@keyframes")
            || header_lower.starts_with("@-webkit-keyframes")
        {
            collect_css_var_deps_in_block(body, html, index, locked_vars, deps);
        } else {
            let el_id = selector_single_layer_id(header);
            collect_css_var_deps_in_decls(body, Some(header), el_id, false, html, index, locked_vars, deps);
        }
    }
}

fn verify_locked_layers_unaffected_by_style_change(before: &Project, after: &Project) -> Result<()> {
    let mut changed_vars = BTreeSet::<String>::new();
    let collect_style_vars = |styles: &crate::model::ProjectStyles| -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for c in &styles.colours {
            map.insert(format!("--colour-{}", c.id), c.value.clone());
            map.insert(format!("--token-{}", crate::web_codegen::token_slug(&c.name)), c.value.clone());
        }
        for c in &styles.tokens.dark_colours {
            map.insert(format!("--colour-{}#dark", c.id), c.value.clone());
            map.insert(format!("--token-{}#dark", crate::web_codegen::token_slug(&c.name)), c.value.clone());
        }
        for entry in styles
            .tokens
            .spacing
            .iter()
            .chain(styles.tokens.radii.iter())
            .chain(styles.tokens.shadows.iter())
        {
            map.insert(
                format!("--token-{}", crate::web_codegen::token_slug(&entry.name)),
                entry.value.trim().to_owned(),
            );
        }
        for t in &styles.text {
            map.insert(format!("--text-{}-font-family", t.id), t.font_family.clone());
            map.insert(format!("--text-{}-font-size", t.id), format!("{}px", t.size));
            map.insert(format!("--text-{}-font-weight", t.id), t.weight.to_string());
            map.insert(format!("--text-{}-line-height", t.id), t.line_height.to_string());
            map.insert(format!("--text-{}-letter-spacing", t.id), format!("{}px", t.letter_spacing));
            map.insert(
                format!("--text-{}-font-style", t.id),
                if t.italic { "italic" } else { "normal" }.into(),
            );
        }
        map
    };
    let b_vars = collect_style_vars(&before.styles);
    let a_vars = collect_style_vars(&after.styles);
    let mut dark_changed_vars = BTreeSet::<String>::new();
    for key in b_vars.keys().chain(a_vars.keys()) {
        if b_vars.get(key) != a_vars.get(key) {
            let base = key.split('#').next().unwrap_or(key).to_owned();
            if key.ends_with("#dark") {
                dark_changed_vars.insert(base.clone());
            }
            changed_vars.insert(base);
        }
    }
    if changed_vars.is_empty() {
        return Ok(());
    }
    const ALL_STATES: [crate::CascadeState; 7] = [
        crate::CascadeState::Default,
        crate::CascadeState::Hover,
        crate::CascadeState::Focus,
        crate::CascadeState::FocusVisible,
        crate::CascadeState::Active,
        crate::CascadeState::Disabled,
        crate::CascadeState::Checked,
    ];
    for page in &before.pages {
        for size in &page.sizes {
            let Some(code) = size.code() else { continue; };
            let has_lock = code.html.contains("data-d-locked")
                || code.html.contains(crate::layer_index::ISOLATED_EDITOR_LOCK)
                || code.private_layer_metadata().values().any(|m| m.locked == Some(true));
            if !has_lock {
                continue;
            }
            let Ok(index) = code.layer_index() else { continue; };
            let locked_ids: Vec<Uuid> = index
                .document_order()
                .iter()
                .copied()
                .filter(|&id| index.locked_by_ancestry(id))
                .collect();
            if locked_ids.is_empty() {
                continue;
            }
            let width = f64::from(size.width);
            let b_lens = crate::CascadeLens::for_project(before, code, width);
            let a_lens = crate::CascadeLens::for_project(after, code, width);
            for &id in &locked_ids {
                for state in ALL_STATES {
                    let b_decls = b_lens.declarations(id, state);
                    let a_decls = a_lens.declarations(id, state);
                    for (prop, b_val) in &b_decls {
                        if prop.starts_with("--") {
                            continue;
                        }
                        if a_decls.get(prop).is_none_or(|a_val| {
                            !crate::css_ast::css_values_equivalent(
                                prop,
                                &b_val.resolved_value,
                                &a_val.resolved_value,
                            )
                        }) {
                            return Err(Error(
                                "Unlock the artwork using this style or token before editing it."
                                    .into(),
                            ));
                        }
                    }
                }
            }
            let flow_siblings =
                crate::doc_transaction::collect_flow_coupled_sibling_ids(code, &locked_ids);
            for sib_id in flow_siblings {
                let b_decls = b_lens.declarations(sib_id, crate::CascadeState::Default);
                let a_decls = a_lens.declarations(sib_id, crate::CascadeState::Default);
                for (prop, b_val) in &b_decls {
                    if prop.starts_with("--") || !crate::doc_transaction::is_flow_layout_property(prop) {
                        continue;
                    }
                    if a_decls.get(prop).is_none_or(|a_val| {
                        !crate::css_ast::css_values_equivalent(
                            prop,
                            &b_val.resolved_value,
                            &a_val.resolved_value,
                        )
                    }) {
                        return Err(Error(
                            "Unlock the nearby locked layer before editing a token that resizes or moves a sibling next to it."
                                .into(),
                        ));
                    }
                }
            }
            let locked_vars = locked_css_custom_properties(code, &index);
            let ast = code.combined_css_ast();
            let doc = dom_query::Document::from(code.html.as_str());
            let mut locked_dom_nodes = std::collections::HashSet::new();
            let mut locked_ancestors = std::collections::HashSet::new();
            for &id in &locked_ids {
                let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
                for node in doc.select(&sel).nodes() {
                    locked_dom_nodes.insert(node.id);
                    for desc in node.descendants_it() {
                        if desc.is_element() {
                            locked_dom_nodes.insert(desc.id);
                        }
                    }
                    let mut cur = node.parent();
                    while let Some(p) = cur {
                        if p.is_element() {
                            locked_ancestors.insert(p.id);
                        }
                        cur = p.parent();
                    }
                }
            }
            let mut extra_locked_vars = BTreeSet::<String>::new();
            let mut var_deps = BTreeMap::<String, BTreeSet<String>>::new();
            let mut locked_anim_names = BTreeSet::<String>::new();
            let extract_vars = |value: &str, dest: &mut BTreeSet<String>| {
                let bytes = value.as_bytes();
                let mut i = 0;
                while i + 2 < bytes.len() {
                    if &bytes[i..i + 2] == b"--" {
                        let start = i;
                        i += 2;
                        while i < bytes.len()
                            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_'))
                        {
                            i += 1;
                        }
                        if i > start + 2 {
                            dest.insert(value[start..i].to_owned());
                        }
                    } else {
                        i += 1;
                    }
                }
            };
            let record_anim = |prop: &str, value: &str, dest: &mut BTreeSet<String>| {
                let lower = prop.to_ascii_lowercase();
                if lower != "animation" && lower != "animation-name" {
                    return;
                }
                let clean = crate::css_ast::strip_css_important(value);
                for part in clean.split(',') {
                    for tok in part.split_whitespace() {
                        let t = tok.trim();
                        if t.is_empty()
                            || t.contains('(')
                            || t.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == '-')
                        {
                            continue;
                        }
                        if !matches!(
                            t.to_ascii_lowercase().as_str(),
                            "none"
                                | "infinite"
                                | "normal"
                                | "reverse"
                                | "alternate"
                                | "alternate-reverse"
                                | "forwards"
                                | "backwards"
                                | "both"
                                | "running"
                                | "paused"
                                | "linear"
                                | "ease"
                                | "ease-in"
                                | "ease-out"
                                | "ease-in-out"
                                | "step-start"
                                | "step-end"
                                | "initial"
                                | "inherit"
                                | "unset"
                        ) {
                            dest.insert(t.trim_matches(['"', '\'']).to_owned());
                        }
                    }
                }
            };
            for rule in &ast.rules {
                let mut hits_locked = false;
                let mut hits_ancestor = false;
                for arm in &rule.selectors {
                    let match_sel =
                        crate::css_ast::strip_pseudo_element_for_dom_match(arm.base_selector.trim());
                    if match_sel.is_empty() {
                        continue;
                    }
                    if matches!(match_sel.trim(), ":root" | "html" | "body" | "*") {
                        hits_ancestor = true;
                    }
                    if let Ok(matcher) = dom_query::Matcher::new(&match_sel) {
                        for n in doc.select_matcher(&matcher).nodes() {
                            if locked_dom_nodes.contains(&n.id) {
                                hits_locked = true;
                            }
                            if locked_ancestors.contains(&n.id) {
                                hits_ancestor = true;
                            }
                        }
                    }
                }
                for d in &rule.declarations {
                    if d.property.starts_with("--") {
                        extract_vars(&d.value, var_deps.entry(d.property.clone()).or_default());
                    }
                    if hits_locked {
                        record_anim(&d.property, &d.value, &mut locked_anim_names);
                    }
                    if hits_ancestor && crate::doc_transaction::is_ancestor_affecting_property(&d.property) {
                        extract_vars(&d.value, &mut extra_locked_vars);
                        record_anim(&d.property, &d.value, &mut locked_anim_names);
                    }
                }
            }
            for nid in locked_dom_nodes.iter().chain(locked_ancestors.iter()) {
                if let Some(st) = doc.tree.get(nid).and_then(|n| n.attr("style")) {
                    let is_anc = locked_ancestors.contains(nid);
                    for d in crate::css_ast::parse_inline_style_declarations(&st) {
                        if d.property.starts_with("--") {
                            extract_vars(&d.value, var_deps.entry(d.property.clone()).or_default());
                        }
                        if locked_dom_nodes.contains(nid) {
                            record_anim(&d.property, &d.value, &mut locked_anim_names);
                        }
                        if is_anc && crate::doc_transaction::is_ancestor_affecting_property(&d.property) {
                            extract_vars(&d.value, &mut extra_locked_vars);
                            record_anim(&d.property, &d.value, &mut locked_anim_names);
                        }
                    }
                }
            }
            for anim in &locked_anim_names {
                if let Some(kf_decls) = ast.keyframes.get(anim) {
                    for d in kf_decls {
                        extract_vars(&d.value, &mut extra_locked_vars);
                    }
                }
            }
            let mut q: Vec<String> = extra_locked_vars.iter().cloned().collect();
            while let Some(var) = q.pop() {
                if let Some(children) = var_deps.get(&var) {
                    for child in children {
                        if extra_locked_vars.insert(child.clone()) {
                            q.push(child.clone());
                        }
                    }
                }
            }
            for v in &changed_vars {
                if extra_locked_vars.contains(v) {
                    return Err(Error(
                        "Unlock the artwork using this style or token before editing it.".into(),
                    ));
                }
                if !locked_vars.contains(v) {
                    continue;
                }
                let unshadowed_on_any_locked = locked_ids.iter().any(|&id| {
                    let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
                    crate::css_ast::css_var_source_reaches_consumer_unshadowed(
                        &code.html,
                        &code.css,
                        ":root",
                        &sel,
                        v,
                        &[],
                    )
                });
                if unshadowed_on_any_locked
                    && (dark_changed_vars.contains(v)
                        || code.css.contains("@keyframes")
                        || code.css.contains("::"))
                {
                    return Err(Error(
                        "Unlock the artwork using this style or token before editing it.".into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn locked_css_custom_properties(
    source: &crate::SharedPageCode,
    index: &crate::LayerIndex,
) -> BTreeSet<String> {
    let mut locked_vars = BTreeSet::new();
    let mut deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if !source.css.is_empty() {
        collect_css_var_deps_in_block(&source.css, &source.html, index, &mut locked_vars, &mut deps);
    }
    let doc = dom_query::Document::from(source.html.as_str());
    for style_node in doc.select("style").nodes() {
        let text = style_node.text();
        if !text.is_empty() {
            collect_css_var_deps_in_block(&text, &source.html, index, &mut locked_vars, &mut deps);
        }
    }
    for styled in doc.select("[style]").nodes() {
        let Some(style_attr) = styled.attr("style") else {
            continue;
        };
        let mut owner_id = crate::layer_index::layer_hook(styled).ok().flatten();
        if owner_id.is_none() {
            for ancestor in styled.ancestors_it(None) {
                if let Ok(Some(id)) = crate::layer_index::layer_hook(&ancestor) {
                    owner_id = Some(id);
                    break;
                }
            }
        }
        let inline_has_locked_desc = styled.descendants_it().any(|desc| {
            crate::layer_index::layer_hook(&desc)
                .ok()
                .flatten()
                .is_some_and(|id| index.locked_by_ancestry(id))
        });
        collect_css_var_deps_in_decls(
            &style_attr,
            None,
            owner_id,
            inline_has_locked_desc,
            &source.html,
            index,
            &mut locked_vars,
            &mut deps,
        );
    }
    let mut queue: Vec<String> = locked_vars.iter().cloned().collect();
    while let Some(var) = queue.pop() {
        if let Some(children) = deps.get(&var) {
            for child in children {
                if locked_vars.insert(child.clone()) {
                    queue.push(child.clone());
                }
            }
        }
    }
    locked_vars
}

fn preview_for_slice(source: &str, range: &std::ops::Range<usize>) -> String {
    let snippet = source[range.clone()].trim();
    if !snippet.is_empty() {
        snippet.chars().take(120).collect()
    } else {
        source[range.clone()].chars().take(120).collect()
    }
}

fn collect_document_find_targets(
    source: &crate::SharedPageCode,
    scope: &str,
) -> Vec<FindTarget> {
    let mut targets = Vec::new();
    for target in scan_html_find_targets(&source.html) {
        if target.kind.matches_scope(scope) {
            targets.push(target);
        }
    }
    if matches!(scope, "all" | "colour" | "url") && !source.css.is_empty() {
        let mut css_targets = Vec::new();
        scan_css_block_with_offset(
            &source.css,
            0,
            FindTargetKind::CssUrl,
            FindTargetKind::CssColour,
            &mut css_targets,
        );
        for target in css_targets {
            if target.kind.matches_scope(scope) {
                targets.push(target);
            }
        }
    }
    targets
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
        if want_text {
            for _ in find_all_occurrences(&el.text, query, case_sensitive) {
                out.push(ProjectFindMatch {
                    page_id,
                    size_id: Some(size_id),
                    element_id: Some(el.id),
                    location: location.clone(),
                    field: "text",
                    preview: el.text.clone(),
                });
            }
        }
        if want_url {
            if let Some(link) = el.url.as_deref() {
                for _ in find_all_occurrences(link, query, case_sensitive) {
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
        }
        if want_colour {
            let colour_fields: [(&'static str, Option<&str>); 4] = [
                ("fill", el.style.fill.as_deref()),
                ("stroke", el.style.stroke.color.as_deref()),
                ("text colour", Some(el.style.text_style.color.as_str())),
                ("shadow", el.style.shadow.color.as_deref()),
            ];
            for (field, val) in colour_fields {
                if let Some(v) = val {
                    for _ in find_all_occurrences(v, query, false) {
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
            }
            for shadow in &el.style.shadows {
                if let Some(v) = shadow.color.as_deref() {
                    for _ in find_all_occurrences(v, query, false) {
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
    if query.trim().is_empty() {
        return out;
    }
    let want_colour = matches!(scope, "all" | "colour");
    if want_colour {
        for style in &project.styles.colours {
            for _ in find_all_occurrences(&style.value, query, false) {
                out.push(ProjectFindMatch {
                    page_id: project.home_page_id,
                    size_id: None,
                    element_id: None,
                    location: format!("Colour style ({})", style.name),
                    field: "colour",
                    preview: style.value.clone(),
                });
            }
        }
    }
    for page in &project.pages {
        if want_colour {
            for _ in find_all_occurrences(&page.background, query, false) {
                out.push(ProjectFindMatch {
                    page_id: page.id,
                    size_id: None,
                    element_id: None,
                    location: page.name.clone(),
                    field: "background",
                    preview: page.background.clone(),
                });
            }
        }
        for size in &page.sizes {
            let loc = format!("{} ({})", page.name, size.label);
            if let Some(source) = size.document_source() {
                let index = source.layer_index().ok();
                let targets = collect_document_find_targets(source, scope);
                for target in targets {
                    let haystack_raw = if target.kind.is_css_source() {
                        &source.css[target.range.clone()]
                    } else {
                        &source.html[target.range.clone()]
                    };
                    let cs = !target.kind.is_colour() && case_sensitive;
                    let (decoded_opt, hits) = if target.kind.is_html_text()
                        || target.kind.is_html_attr()
                    {
                        let (decoded, _spans) = decode_html_entities_with_spans(haystack_raw);
                        let hits = find_all_occurrences(&decoded, query, cs);
                        (Some(decoded), hits)
                    } else {
                        (None, find_all_occurrences(haystack_raw, query, cs))
                    };
                    if hits.is_empty() {
                        continue;
                    }
                    let location = if let Some(id) = target.element_id {
                        let name = index
                            .as_ref()
                            .and_then(|idx| idx.get(id))
                            .and_then(|e| e.name.as_deref())
                            .unwrap_or("Layer");
                        format!("{loc} / {name}")
                    } else {
                        loc.clone()
                    };
                    let field = target.kind.field_label(target.element_id.is_some());
                    let preview = if let Some(decoded) = decoded_opt.as_deref() {
                        let trimmed = decoded.trim();
                        if !trimmed.is_empty() {
                            trimmed.chars().take(120).collect()
                        } else {
                            decoded.chars().take(120).collect()
                        }
                    } else if target.kind.is_css_source() {
                        preview_for_slice(&source.css, &target.range)
                    } else {
                        preview_for_slice(&source.html, &target.range)
                    };
                    for _ in hits {
                        out.push(ProjectFindMatch {
                            page_id: page.id,
                            size_id: Some(size.id),
                            element_id: target.element_id,
                            location: location.clone(),
                            field,
                            preview: preview.clone(),
                        });
                    }
                }
                continue;
            }
            collect_element_matches(
                page.id,
                size.id,
                &loc,
                size.elements(),
                query,
                scope,
                case_sensitive,
                &mut out,
            );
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
) -> bool {
    let want_text = matches!(scope, "all" | "text");
    let want_url = matches!(scope, "all" | "url");
    let want_colour = matches!(scope, "all" | "colour");
    let mut changed = false;
    for el in elements {
        if want_text && contains_query(&el.text, query, case_sensitive) {
            let next = replace_query(&el.text, query, replacement, case_sensitive);
            if next != el.text {
                el.text = next;
                changed = true;
            }
        }
        if want_url {
            if let Some(link) = el.url.as_mut()
                && contains_query(link, query, case_sensitive)
            {
                let next = replace_query(link, query, replacement, case_sensitive);
                if next != *link {
                    *link = next;
                    changed = true;
                }
            }
        }
        if want_colour {
            if let Some(fill) = el.style.fill.as_mut()
                && contains_query(fill, query, false)
            {
                let next = replace_query(fill, query, replacement, false);
                if next != *fill {
                    *fill = next;
                    changed = true;
                }
            }
            if let Some(stroke) = el.style.stroke.color.as_mut()
                && contains_query(stroke, query, false)
            {
                let next = replace_query(stroke, query, replacement, false);
                if next != *stroke {
                    *stroke = next;
                    changed = true;
                }
            }
            if contains_query(&el.style.text_style.color, query, false) {
                let next = replace_query(&el.style.text_style.color, query, replacement, false);
                if next != el.style.text_style.color {
                    el.style.text_style.color = next;
                    changed = true;
                }
            }
            if let Some(shadow) = el.style.shadow.color.as_mut()
                && contains_query(shadow, query, false)
            {
                let next = replace_query(shadow, query, replacement, false);
                if next != *shadow {
                    *shadow = next;
                    changed = true;
                }
            }
            for shadow in &mut el.style.shadows {
                if let Some(c) = shadow.color.as_mut()
                    && contains_query(c, query, false)
                {
                    let next = replace_query(c, query, replacement, false);
                    if next != *c {
                        *c = next;
                        changed = true;
                    }
                }
            }
        }
        changed |= replace_in_elements(&mut el.children, query, replacement, scope, case_sensitive);
    }
    changed
}

fn apply_byte_edits(source: &str, mut edits: Vec<(std::ops::Range<usize>, String)>) -> String {
    edits.sort_by(|a, b| b.0.start.cmp(&a.0.start));
    let mut out = source.to_owned();
    for (range, rep) in edits {
        out.replace_range(range, &rep);
    }
    out
}

fn apply_project_find_replace(
    project: &mut Project,
    query: &str,
    replacement: &str,
    scope: &str,
    case_sensitive: bool,
) -> Result<bool> {
    if query.trim().is_empty() {
        return Ok(false);
    }
    let mut any_changed = false;
    let want_colour = matches!(scope, "all" | "colour");
    let mut all_locked_vars = BTreeSet::new();
    for page in &project.pages {
        for size in &page.sizes {
            if let Some(source) = size.document_source() {
                let index = source.layer_index()?;
                all_locked_vars.extend(locked_css_custom_properties(source, &index));
            }
        }
    }
    if want_colour {
        for style in &mut project.styles.colours {
            if contains_query(&style.value, query, false) {
                let var_name = format!("--colour-{}", style.id);
                ensure(
                    !all_locked_vars.contains(&var_name),
                    "Unlock the matching layer before replacing it across the project.",
                )?;
                let next = replace_query(&style.value, query, replacement, false);
                ensure(
                    is_valid_css_colour_value(&next, false),
                    "Replacement produces an invalid CSS colour value.",
                )?;
                if next != style.value {
                    style.value = next;
                    any_changed = true;
                }
            }
        }
    }
    let mut document_edits = Vec::new();
    for page in project.pages.as_mut() {
        if want_colour && contains_query(&page.background, query, false) {
            let next = replace_query(&page.background, query, replacement, false);
            ensure(
                is_valid_css_colour_value(&next, false),
                "Replacement produces an invalid CSS colour value.",
            )?;
            if next != page.background {
                page.background = next;
                any_changed = true;
            }
        }
        for size in page.sizes.as_mut() {
            if let Some(source) = size.document_source() {
                if scope == "all" && html_has_layer_hook_match(&source.html, query, case_sensitive) {
                    return Err(Error(
                        "Find and Replace cannot change layer identities or hierarchy. Edit the HTML in Code instead.".into(),
                    ));
                }
                let index = source.layer_index()?;
                let locked_vars = locked_css_custom_properties(source, &index);
                let targets = collect_document_find_targets(source, scope);
                let mut html_edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
                let mut css_edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
                for target in targets {
                    let haystack_raw = if target.kind.is_css_source() {
                        &source.css[target.range.clone()]
                    } else {
                        &source.html[target.range.clone()]
                    };
                    let cs = !target.kind.is_colour() && case_sensitive;
                    let check_locks = || -> Result<()> {
                        if let Some(id) = target.element_id {
                            ensure(
                                !index.locked_by_ancestry(id),
                                "Unlock the matching layer before replacing it across the project.",
                            )?;
                        }
                        if let Some(sel) = target.selector.as_deref() {
                            ensure(
                                !css_selector_touches_locked_layer(sel, &source.html, &index),
                                "Unlock the matching layer before replacing it across the project.",
                            )?;
                        }
                        if let Some(prop) = target.prop_name.as_deref() {
                            if prop.starts_with("--") {
                                ensure(
                                    !locked_vars.contains(prop),
                                    "Unlock the matching layer before replacing it across the project.",
                                )?;
                            } else if is_css_inherited_property(prop) {
                                if let Some(sel) = target.selector.as_deref() {
                                    ensure(
                                        !css_selector_has_locked_descendant(sel, &source.html, &index),
                                        "Unlock the matching layer before replacing it across the project.",
                                    )?;
                                }
                                if let Some(id) = target.element_id {
                                    ensure(
                                        !layer_has_locked_descendant(&index, id),
                                        "Unlock the matching layer before replacing it across the project.",
                                    )?;
                                }
                            }
                        }
                        Ok(())
                    };

                    if target.kind.is_html_text() {
                        let (decoded, spans) = decode_html_entities_with_spans(haystack_raw);
                        let hits = find_all_occurrences(&decoded, query, cs);
                        if hits.is_empty() {
                            continue;
                        }
                        check_locks()?;
                        let encoded = escape_html_text_replacement(replacement);
                        for hit in hits {
                            if let Some(raw_rel) = decoded_range_to_raw(&spans, hit) {
                                let abs = (target.range.start + raw_rel.start)
                                    ..(target.range.start + raw_rel.end);
                                if &source.html[abs.clone()] != encoded {
                                    html_edits.push((abs, encoded.clone()));
                                }
                            }
                        }
                        continue;
                    }

                    if matches!(target.kind, FindTargetKind::UrlAttr) {
                        let (decoded, spans) = decode_html_entities_with_spans(haystack_raw);
                        let hits = find_all_occurrences(&decoded, query, cs);
                        if hits.is_empty() {
                            continue;
                        }
                        check_locks()?;
                        let encoded_rep = escape_html_attr_replacement(replacement);
                        let next_decoded = replace_query(&decoded, query, replacement, cs);
                        if target.unquoted_attr && html_attr_value_needs_quoting(&next_decoded) {
                            let mut rel_edits = Vec::new();
                            for hit in hits {
                                if let Some(raw_rel) = decoded_range_to_raw(&spans, hit) {
                                    rel_edits.push((raw_rel, encoded_rep.clone()));
                                }
                            }
                            let updated_raw = apply_byte_edits(haystack_raw, rel_edits).replace('"', "&quot;");
                            let rendered = format!("\"{updated_raw}\"");
                            if rendered != haystack_raw {
                                html_edits.push((target.range.clone(), rendered));
                            }
                        } else {
                            for hit in hits {
                                if let Some(raw_rel) = decoded_range_to_raw(&spans, hit) {
                                    let abs = (target.range.start + raw_rel.start)
                                        ..(target.range.start + raw_rel.end);
                                    if &source.html[abs.clone()] != encoded_rep {
                                        html_edits.push((abs, encoded_rep.clone()));
                                    }
                                }
                            }
                        }
                        continue;
                    }

                    if target.kind.is_css_url() {
                        if target.kind.is_html_attr() {
                            let (decoded, spans) = decode_html_entities_with_spans(haystack_raw);
                            let hits = find_all_occurrences(&decoded, query, cs);
                            if hits.is_empty() {
                                continue;
                            }
                            check_locks()?;
                            ensure(
                                is_safe_css_url_replacement(
                                    replacement,
                                    target.css_url_quoted && !target.unquoted_attr,
                                ),
                                "Replacement cannot contain quotes, parentheses, whitespace, or CSS delimiters inside url(...). Edit the stylesheet in Code instead.",
                            )?;
                            let encoded = escape_html_attr_replacement(replacement);
                            for hit in hits {
                                if let Some(raw_rel) = decoded_range_to_raw(&spans, hit) {
                                    let abs = (target.range.start + raw_rel.start)
                                        ..(target.range.start + raw_rel.end);
                                    if &source.html[abs.clone()] != encoded {
                                        html_edits.push((abs, encoded.clone()));
                                    }
                                }
                            }
                        } else {
                            let hits = find_all_occurrences(haystack_raw, query, cs);
                            if hits.is_empty() {
                                continue;
                            }
                            check_locks()?;
                            ensure(
                                is_safe_css_url_replacement(replacement, target.css_url_quoted),
                                "Replacement cannot contain quotes, parentheses, whitespace, or CSS delimiters inside url(...). Edit the stylesheet in Code instead.",
                            )?;
                            for hit in hits {
                                let abs =
                                    (target.range.start + hit.start)..(target.range.start + hit.end);
                                let current = if target.kind.is_css_source() {
                                    &source.css[abs.clone()]
                                } else {
                                    &source.html[abs.clone()]
                                };
                                if current != replacement {
                                    if target.kind.is_css_source() {
                                        css_edits.push((abs, replacement.to_owned()));
                                    } else {
                                        html_edits.push((abs, replacement.to_owned()));
                                    }
                                }
                            }
                        }
                        continue;
                    }

                    if target.kind.is_colour() {
                        let decoded_opt = target
                            .kind
                            .is_html_attr()
                            .then(|| decode_html_entities_with_spans(haystack_raw).0);
                        let haystack = decoded_opt.as_deref().unwrap_or(haystack_raw);
                        let hits = find_all_occurrences(haystack, query, false);
                        if hits.is_empty() {
                            continue;
                        }
                        check_locks()?;
                        ensure(
                            !replacement.contains(['{', '}', ';'])
                                && !replacement.to_ascii_lowercase().contains("</style"),
                            "Replacement cannot inject CSS block delimiters. Edit the stylesheet in Code instead.",
                        )?;
                        let next_colour = replace_query(haystack, query, replacement, false);
                        let allow_svg_none = matches!(target.kind, FindTargetKind::SvgColourAttr);
                        ensure(
                            is_valid_css_colour_value(&next_colour, allow_svg_none),
                            "Replacement produces an invalid CSS colour value. Edit the stylesheet in Code instead.",
                        )?;
                        let rendered = if target.kind.is_html_attr() {
                            if target.unquoted_attr && html_attr_value_needs_quoting(&next_colour) {
                                ensure(
                                    matches!(target.kind, FindTargetKind::SvgColourAttr),
                                    "Replacement requires quoting an unquoted style attribute. Edit the HTML in Code instead.",
                                )?;
                                format!("\"{}\"", escape_html_attr_replacement(&next_colour))
                            } else {
                                escape_html_attr_replacement(&next_colour)
                            }
                        } else {
                            next_colour
                        };
                        if rendered != haystack_raw {
                            if target.kind.is_css_source() {
                                css_edits.push((target.range.clone(), rendered));
                            } else {
                                html_edits.push((target.range.clone(), rendered));
                            }
                        }
                        continue;
                    }
                }
                if !html_edits.is_empty() || !css_edits.is_empty() {
                    let mut transaction = crate::DocTransaction::begin(source);
                    transaction.edit_code(|draft| {
                        if !html_edits.is_empty() {
                            draft.html = apply_byte_edits(&draft.html, html_edits);
                            let next_index = crate::LayerIndex::parse_with_editor(
                                &draft.html,
                                source.logical_groups(),
                                source.private_layer_metadata(),
                            )?;
                            ensure(
                                next_index.document_order() == index.document_order()
                                    && index.document_order().iter().all(|&id| {
                                        index.get(id).zip(next_index.get(id)).is_some_and(
                                            |(before, after)| before.parent == after.parent,
                                        )
                                    }),
                                "Find and Replace cannot change layer identities or hierarchy. Edit the HTML in Code instead.",
                            )?;
                        }
                        if !css_edits.is_empty() {
                            draft.css = apply_byte_edits(&draft.css, css_edits);
                        }
                        Ok(())
                    })?;
                    if transaction.changed() {
                        document_edits.push((page.id, size.id, source.clone(), transaction));
                        any_changed = true;
                    }
                }
                continue;
            }
            any_changed |= replace_in_elements(
                size.legacy_model_mut().ok_or_else(|| missing("legacy layout"))?,
                query,
                replacement,
                scope,
                case_sensitive,
            );
        }
    }
    for (page, size, source, transaction) in document_edits {
        project.commit_layout_document(page, size, &source, transaction)?;
    }
    Ok(any_changed)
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
            size: crate::StoredPageSize {
                id: phone_id,
                label: "Phone".into(),
                x: 1600.,
                width: 390,
                code: Some((code.clone()).into()),
                ..(desktop.clone()).into()
            }.into(),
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
        assert_eq!(site.pages[0].base_size().code().unwrap(), &code);
        edits[1].html.as_mut().unwrap().expected.clone_from(&code.html);
        let applied = site.apply(site.revision, Command::ApplyCodeDrafts { layouts: edits }).unwrap();
        let desktop_code = applied.pages[0].base_size().code().unwrap();
        let phone_code = applied.pages[0].size(phone_id).unwrap().code().unwrap();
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
        let code = replaced.pages[0].base_size().code().unwrap();
        assert_eq!(code.html, r#"<div id="ship"><a href="/ship">send</a></div>"#);
        assert_eq!(code.css, "#ship { color: #111; }");
        assert_eq!(code.js, "document.querySelector('#ship')?.click();");

        assert!(project_find_matches(&replaced, "ship", "text", true).is_empty());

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
        let url_code = url_replaced.pages[0].base_size().code().unwrap();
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
        let code = replaced.pages[0].base_size().code().unwrap();
        assert_eq!(
            code.html,
            r#"<textarea><a href="/ship">ship</a></textarea><a href="/send">ship</a>"#
        );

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
        site.pages[0].sizes[0].legacy_elements_mut().push(el);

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
        assert_eq!(site.pages[0].sizes[0].elements()[0].text, "Updated heading");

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
        assert_eq!(site.pages[0].sizes[0].elements()[0].rect.x, 50.0);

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
        assert!(site.pages[0].sizes[0].code().is_some());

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

    #[test]
    fn des332_canonical_find_replace_isolates_css_url_colour_escapes_text_honors_locks_and_rejects_noops() {
        let mut site = Project::new(
            "FindContract".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = site.pages[0].id;
        let size_id = site.pages[0].base_size_id();
        let link_id = Uuid::new_v4();
        let locked_parent = Uuid::new_v4();
        let locked_child = Uuid::new_v4();
        let inline_id = Uuid::new_v4();
        site = site
            .apply(
                site.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: format!(
                            r#"<main><a data-d="{link_id}" href="/ship">ship ship</a><div data-d="{locked_parent}" data-d-locked="true"><span data-d="{locked_child}">needle</span></div><p data-d="{inline_id}" style="color:#aa1122">Inline</p></main>"#
                        ),
                        css: r#".ship { background-image: url('/ship.png'); } .ship::before { content: "ship"; }"#.into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();

        let text_matches = project_find_matches(&site, "ship", "text", true);
        assert_eq!(text_matches.len(), 2, "expected 2 occurrences in text node: {text_matches:?}");
        assert!(text_matches.iter().all(|m| m.element_id == Some(link_id)));

        let url_matches = project_find_matches(&site, "ship", "url", true);
        assert_eq!(url_matches.len(), 2, "expected href + css url(): {url_matches:?}");
        let url_site = site
            .apply(
                site.revision,
                Command::ProjectFindReplace {
                    query: "ship".into(),
                    replacement: "send".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let url_code = url_site.pages[0].base_size().code().unwrap();
        assert!(url_code.html.contains(r#"href="/send">ship ship</a>"#), "{}", url_code.html);
        assert!(url_code.css.contains(".ship { background-image: url('/send.png'); }"), "{}", url_code.css);
        assert!(url_code.css.contains(r#".ship::before { content: "ship"; }"#), "{}", url_code.css);

        let mut session = crate::Session::new(url_site).unwrap();
        let rev_locked = session.project().revision;
        assert!(
            session
                .execute(
                    rev_locked,
                    Command::ProjectFindReplace {
                        query: "needle".into(),
                        replacement: "thread".into(),
                        scope: "text".into(),
                        case_sensitive: true,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, rev_locked);
        assert!(session.project().pages[0].base_size().code().unwrap().html.contains(">needle<"));

        let req_lock = std::sync::Arc::new(crate::RequestLayerLock::new(page_id, size_id));
        req_lock.add(session.project(), &[link_id]);
        session.protect_request_layers(&req_lock);
        assert!(
            session
                .execute(
                    rev_locked,
                    Command::ProjectFindReplace {
                        query: "ship".into(),
                        replacement: "boat".into(),
                        scope: "text".into(),
                        case_sensitive: true,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, rev_locked);
        drop(req_lock);

        let colour_matches = project_find_matches(session.project(), "#aa1122", "colour", false);
        assert_eq!(colour_matches.len(), 1);
        assert_eq!(colour_matches[0].element_id, Some(inline_id));
        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "#aa1122".into(),
                    replacement: "#bb3344".into(),
                    scope: "colour".into(),
                    case_sensitive: false,
                },
            )
            .unwrap();
        assert!(
            session.project().pages[0]
                .base_size()
                .code()
                .unwrap()
                .html
                .contains("style=\"color:#bb3344\"")
        );

        let rev_noop = session.project().revision;
        assert!(
            session
                .execute(
                    rev_noop,
                    Command::ProjectFindReplace {
                        query: "#deadbe".into(),
                        replacement: "#112233".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, rev_noop);

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "ship".into(),
                    replacement: "<em>X</em>".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let escaped_html = &session.project().pages[0].base_size().code().unwrap().html;
        assert!(
            escaped_html.contains(">&lt;em&gt;X&lt;/em&gt; &lt;em&gt;X&lt;/em&gt;<"),
            "{escaped_html}"
        );
        assert!(!escaped_html.contains("<em>X</em>"), "{escaped_html}");
    }

    #[test]
    fn des332_find_replace_closes_transitive_locks_injection_entities_colours_and_nesting() {
        let mut project = Project::new(
            "DES-332 V2 Hardening".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let [locked_parent, unlocked_id, entity_id, unquoted_id, nested_id] = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        project = project
            .apply(
                project.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: crate::PageCode {
                        html: format!(
                            "<main>\
                             <section data-d='{locked_parent}' data-d-locked='true'><div class='locked'>Protected</div></section>\
                             <div data-d='{unlocked_id}'>Open</div>\
                             <p data-d='{entity_id}'>Fish &amp; Chips</p>\
                             <a data-d='{unquoted_id}' href=/ship>Go</a>\
                             <div data-d='{nested_id}' class='card'><span>Nested</span></div>\
                             </main>"
                        ),
                        css: format!(
                            ":root {{ --tone: #2468ac; --alias: var(--tone); }}\n\
                             @media (min-width: 500px) {{ .locked {{ color: var(--alias); }} }}\n\
                             [data-d='{unlocked_id}'], .locked {{ background: #123456; }}\n\
                             .hero {{ background-image: url(\"/img/ship.png\"); color: #aabbcc; border-color: rgb(10, 20, 30); }}\n\
                             .card {{ & span {{ color: #334455; }} }}\n"
                        ),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let mut session = crate::Session::new(project).unwrap();
        let base_rev = session.project().revision;

        assert!(
            session
                .execute(
                    base_rev,
                    Command::ProjectFindReplace {
                        query: "#2468ac".into(),
                        replacement: "#aaaaaa".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, base_rev);

        assert!(
            session
                .execute(
                    base_rev,
                    Command::ProjectFindReplace {
                        query: "#123456".into(),
                        replacement: "#abcdef".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, base_rev);

        assert!(
            session
                .execute(
                    base_rev,
                    Command::ProjectFindReplace {
                        query: "ship".into(),
                        replacement: "x\" ); color:red; /*".into(),
                        scope: "url".into(),
                        case_sensitive: true,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, base_rev);

        assert!(
            session
                .execute(
                    base_rev,
                    Command::ProjectFindReplace {
                        query: "#aabbcc".into(),
                        replacement: "banana".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert!(
            session
                .execute(
                    base_rev,
                    Command::ProjectFindReplace {
                        query: "10".into(),
                        replacement: "red".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, base_rev);

        assert_eq!(
            project_find_matches(session.project(), "Fish & Chips", "text", true).len(),
            1
        );
        assert!(project_find_matches(session.project(), "amp", "text", false).is_empty());
        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "Fish & Chips".into(),
                    replacement: "Salt & Vinegar".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        assert!(
            session.project().pages[0]
                .base_size()
                .code()
                .unwrap()
                .html
                .contains(">Salt &amp; Vinegar<")
        );

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "ship".into(),
                    replacement: "x target=_blank".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let after_url = &session.project().pages[0].base_size().code().unwrap().html;
        let dom = dom_query::Document::from(after_url.as_str());
        let link = dom.select(&format!("a[data-d='{unquoted_id}']"));
        assert_eq!(link.attr("target"), None, "injected target attr in {after_url}");
        assert_eq!(link.attr("href").as_deref(), Some("/x target=_blank"));

        assert_eq!(
            project_find_matches(session.project(), "#334455", "colour", false).len(),
            1
        );
        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "#334455".into(),
                    replacement: "#667788".into(),
                    scope: "colour".into(),
                    case_sensitive: false,
                },
            )
            .unwrap();
        assert!(
            session.project().pages[0]
                .base_size()
                .code()
                .unwrap()
                .css
                .contains("& span { color: #667788; }")
        );

        let mut p2 = Project::new(
            "DES-332 V3".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page2 = p2.pages[0].id;
        let size2 = p2.pages[0].base_size_id();
        let [raw_url_id, enc_url_id, cafe_id, inherited_locked_id, open_id] = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        p2 = p2
            .apply(
                p2.revision,
                Command::SetLayoutCode {
                    page_id: page2,
                    size_id: size2,
                    code: crate::PageCode {
                        html: format!(
                            "<main>\
                             <a data-d='{raw_url_id}' href=\"/shop?sku=1&currency=IDR\">Raw</a>\
                             <a data-d='{enc_url_id}' href=\"/shop?sku=1&amp;currency=IDR\">Enc</a>\
                             <p data-d='{cafe_id}'>Caf&eacute; Mocha</p>\
                             <div class=\"theme\"><span data-d='{inherited_locked_id}' data-d-locked='true'>Inherited Locked</span></div>\
                             <div data-d='{open_id}' class=\"open\">Unlocked</div>\
                             </main>"
                        ),
                        css: ":root { --theme: #224466; --open-tone: #445566; }\n\
                              .theme { color: var(--theme); }\n\
                              .open { color: var(--open-tone); }\n"
                            .into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let mut session = crate::Session::new(p2).unwrap();

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "shop".into(),
                    replacement: "store".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let after_partial_url = &session.project().pages[0].base_size().code().unwrap().html;
        assert!(
            after_partial_url.contains("href=\"/store?sku=1&currency=IDR\""),
            "raw & damaged: {after_partial_url}"
        );
        assert!(
            after_partial_url.contains("href=\"/store?sku=1&amp;currency=IDR\""),
            "encoded &amp; double-escaped: {after_partial_url}"
        );

        assert_eq!(
            project_find_matches(session.project(), "/store?sku=1&currency=IDR", "url", true).len(),
            2
        );

        assert_eq!(
            project_find_matches(session.project(), "Café", "text", true).len(),
            1
        );
        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "Café".into(),
                    replacement: "Bistro".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        assert!(
            session.project().pages[0]
                .base_size()
                .code()
                .unwrap()
                .html
                .contains(">Bistro Mocha<")
        );

        let rev_inherited = session.project().revision;
        assert!(
            session
                .execute(
                    rev_inherited,
                    Command::ProjectFindReplace {
                        query: "#224466".into(),
                        replacement: "#993311".into(),
                        scope: "colour".into(),
                        case_sensitive: false,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, rev_inherited);

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "#445566".into(),
                    replacement: "#117733".into(),
                    scope: "colour".into(),
                    case_sensitive: false,
                },
            )
            .unwrap();
        assert!(
            session.project().pages[0]
                .base_size()
                .code()
                .unwrap()
                .css
                .contains("--open-tone: #117733")
        );
    }

    #[test]
    fn des332_find_replace_decodes_inline_style_urls_across_href_inline_and_css() {
        let mut project = Project::new(
            "DES-332 V5".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let desktop_id = project.pages[0].base_size_id();
        let [link_id, bg_single_id, bg_quot_id, bg_sattr_id, bg_raw_id, css_box_id] = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let desktop_html = format!(
            "<main>\
             <a data-d='{link_id}' href=\"/photo?width=100&amp;height=200\">Photo</a>\
             <div data-d='{bg_single_id}' style=\"background-image: url('/photo?width=100&amp;height=200')\">A</div>\
             <div data-d='{bg_quot_id}' style=\"background-image: url(&quot;/photo?width=100&amp;height=200&quot;)\">B</div>\
             <div data-d='{bg_sattr_id}' style='background-image: url(\"/photo?width=100&amp;height=200\")'>C</div>\
             <div data-d='{bg_raw_id}' style=\"background-image: url('/photo?width=100&height=200')\">D</div>\
             <div data-d='{css_box_id}' class=\"hero\">E</div>\
             </main>"
        );
        let desktop_css =
            ".hero { background-image: url('/photo?width=100&height=200'); }\n".to_owned();
        project = project
            .apply(
                project.revision,
                Command::SetLayoutCode {
                    page_id,
                    size_id: desktop_id,
                    code: crate::PageCode {
                        html: desktop_html,
                        css: desktop_css,
                        js: String::new(),
                    },
                },
            )
            .unwrap();
        let desktop_snapshot = project.pages[0].base_size().clone();
        let phone_id = Uuid::new_v4();
        let phone_bg_id = Uuid::new_v4();
        let phone_code = crate::PageCode {
            html: format!(
                "<main><div data-d='{phone_bg_id}' style=\"background-image: url('/photo?width=100&amp;height=200')\">Mobile</div></main>"
            ),
            css: String::new(),
            js: String::new(),
        };
        project = project
            .apply(
                project.revision,
                Command::AddPageSize {
                    page_id,
                    size: crate::StoredPageSize {
                        id: phone_id,
                        label: "Phone".into(),
                        x: 1600.,
                        width: 390,
                        code: Some(phone_code.into()),
                        ..desktop_snapshot.into()
                    }
                    .into(),
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();

        let matches =
            project_find_matches(&project, "/photo?width=100&height=200", "url", true);
        assert_eq!(matches.len(), 7, "expected 7 matches across href/inline/css/phone, got {matches:?}");

        let mut session = crate::Session::new(project).unwrap();
        let before_desktop_html = session.project().pages[0].sizes[0].code().unwrap().html.clone();
        let before_desktop_css = session.project().pages[0].sizes[0].code().unwrap().css.clone();
        let before_phone_html = session.project().pages[0].sizes[1].code().unwrap().html.clone();

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "/photo?width=100&height=200".into(),
                    replacement: "/replacement?width=200&height=300".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();

        let after_desktop = session.project().pages[0].sizes[0].code().unwrap();
        let after_phone = session.project().pages[0].sizes[1].code().unwrap();
        assert!(!after_desktop.html.contains("/photo?width=100"), "stale URL in desktop html: {}", after_desktop.html);
        assert!(!after_desktop.css.contains("/photo?width=100"), "stale URL in desktop css: {}", after_desktop.css);
        assert!(!after_phone.html.contains("/photo?width=100"), "stale URL in phone html: {}", after_phone.html);
        assert!(!after_desktop.html.contains("&amp;amp;"), "double-escaped entity in desktop html: {}", after_desktop.html);
        assert!(after_desktop.html.contains("href=\"/replacement?width=200&amp;height=300\""));
        assert!(after_desktop.html.contains("style=\"background-image: url('/replacement?width=200&amp;height=300')\""));
        assert!(after_desktop.html.contains("style=\"background-image: url(&quot;/replacement?width=200&amp;height=300&quot;)\""));
        assert!(after_desktop.html.contains("style='background-image: url(\"/replacement?width=200&amp;height=300\")'"));
        assert!(after_desktop.css.contains("url('/replacement?width=200&height=300')"));
        assert!(after_phone.html.contains("style=\"background-image: url('/replacement?width=200&amp;height=300')\""));

        let dom = dom_query::Document::from(after_desktop.html.as_str());
        assert_eq!(
            dom.select(&format!("[data-d='{link_id}']")).attr("href").as_deref(),
            Some("/replacement?width=200&height=300")
        );
        for (id, expected_quote) in [
            (bg_single_id, "'"),
            (bg_quot_id, "\""),
            (bg_sattr_id, "\""),
            (bg_raw_id, "'"),
        ] {
            let style = dom.select(&format!("[data-d='{id}']")).attr("style").unwrap();
            assert_eq!(
                style.as_ref(),
                format!("background-image: url({expected_quote}/replacement?width=200&height=300{expected_quote})")
            );
        }

        let bundle = crate::export::direct_export_bundle(session.project(), &[page_id]).unwrap();
        let exported_html: String = bundle
            .files
            .iter()
            .filter(|(k, _)| k.ends_with(".html"))
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        let exported_css: String = bundle
            .files
            .iter()
            .filter(|(k, _)| k.ends_with(".css"))
            .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !exported_html.contains("/photo?width=100"),
            "stale URL leaked into exported HTML: {exported_html}"
        );
        assert!(
            !exported_css.contains("/photo?width=100"),
            "stale URL leaked into exported CSS: {exported_css}"
        );
        assert!(
            !exported_html.contains("&amp;amp;"),
            "double-escaped entity in exported HTML: {exported_html}"
        );
        assert!(
            exported_html.contains("href=\"/replacement?width=200&amp;height=300\""),
            "href replacement missing from exported HTML: {exported_html}"
        );
        assert!(
            exported_html.contains("style=\"background-image: url('/replacement?width=200&amp;height=300')\""),
            "inline style replacement missing from exported HTML: {exported_html}"
        );
        assert!(
            exported_html.contains("style=\"background-image: url(&quot;/replacement?width=200&amp;height=300&quot;)\""),
            "entity-quoted inline style replacement missing from exported HTML: {exported_html}"
        );
        assert!(
            exported_css.contains("/replacement?width=200&height=300")
                || exported_html.contains("url('/replacement?width=200&height=300')"),
            "CSS replacement missing from exported bundle: html={exported_html} css={exported_css}"
        );

        session
            .execute(
                session.project().revision,
                Command::ProjectFindReplace {
                    query: "replacement".into(),
                    replacement: "banner".into(),
                    scope: "url".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        let after_partial = &session.project().pages[0].sizes[0].code().unwrap().html;
        assert!(!after_partial.contains("&amp;amp;"), "partial replace double-escaped: {after_partial}");
        assert!(after_partial.contains("style=\"background-image: url(&quot;/banner?width=200&amp;height=300&quot;)\""));

        let rev_before_inj = session.project().revision;
        for bad in [
            "evil');background:red",
            "evil\");background:red",
            "evil\\27",
        ] {
            assert!(
                session
                    .execute(
                        rev_before_inj,
                        Command::ProjectFindReplace {
                            query: "banner".into(),
                            replacement: bad.into(),
                            scope: "url".into(),
                            case_sensitive: true,
                        },
                    )
                    .is_err(),
                "expected refusal for CSS quote injection {bad}"
            );
            assert_eq!(session.project().revision, rev_before_inj);
        }

        session.undo().unwrap();
        session.undo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0].code().unwrap().html, before_desktop_html);
        assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, before_desktop_css);
        assert_eq!(session.project().pages[0].sizes[1].code().unwrap().html, before_phone_html);
        session.redo().unwrap();
        assert!(
            session.project().pages[0].sizes[0]
                .code()
                .unwrap()
                .html
                .contains("style=\"background-image: url(&quot;/replacement?width=200&amp;height=300&quot;)\"")
        );

        let lock_rev = session.project().revision;
        session
            .execute(
                lock_rev,
                Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: bg_single_id,
                        size_id: Some(desktop_id),
                        locked: Some(true),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let locked_rev = session.project().revision;
        assert!(
            session
                .execute(
                    locked_rev,
                    Command::ProjectFindReplace {
                        query: "/replacement?width=200&height=300".into(),
                        replacement: "/blocked?x=1&y=2".into(),
                        scope: "url".into(),
                        case_sensitive: true,
                    },
                )
                .is_err()
        );
        assert_eq!(session.project().revision, locked_rev);
    }

    #[test]
    fn des334_update_design_tokens_rejects_invalid_css_syntax_and_accepts_valid_values() {
        let project = Project::new(
            "Tokens".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let mut session = crate::Session::new(project).unwrap();
        let base_rev = session.project().revision;

        for bad in [
            crate::DesignTokens {
                spacing: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Bad".into(),
                    value: "banana".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                radii: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Bad".into(),
                    value: "red".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                radii: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Neg".into(),
                    value: "-4px".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                shadows: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Bad".into(),
                    value: "banana".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                spacing: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadCalcIdent".into(),
                    value: "calc(banana)".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                spacing: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadCalcOp".into(),
                    value: "calc(1px + )".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                spacing: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadVarFallback".into(),
                    value: "var(--missing, banana)".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                radii: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadRadiusVarFallback".into(),
                    value: "var(--missing, banana)".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                shadows: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadShadowRgb".into(),
                    value: "0 4px rgb(banana)".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                shadows: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "BadShadowVarFallback".into(),
                    value: "0 4px 12px var(--missing, banana)".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                spacing: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "UnitlessSpacing".into(),
                    value: "12".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                radii: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "UnitlessRadius".into(),
                    value: "12".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                shadows: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "NegativeBlur".into(),
                    value: "0 2px -4px #000".into(),
                }],
                ..Default::default()
            },
            crate::DesignTokens {
                shadows: vec![crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "UnitlessShadowOffset".into(),
                    value: "0 2 4px #000".into(),
                }],
                ..Default::default()
            },
        ] {
            assert!(
                session
                    .execute(base_rev, Command::UpdateDesignTokens { tokens: bad })
                    .is_err()
            );
            assert_eq!(session.project().revision, base_rev);
            assert!(!session.can_undo());
        }

        let valid = crate::DesignTokens {
            spacing: vec![
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Zero".into(),
                    value: "0".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Base".into(),
                    value: "16px".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Fluid".into(),
                    value: "calc(1rem + 4px)".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Fallback".into(),
                    value: "var(--missing, 12px)".into(),
                },
            ],
            radii: vec![
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Pill".into(),
                    value: "9999px".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Alias".into(),
                    value: "var(--radius-sm)".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Half".into(),
                    value: "calc(12px / 2)".into(),
                },
            ],
            shadows: vec![
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Card".into(),
                    value: "0 4px 12px rgba(0, 0, 0, 0.12)".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "NegSpread".into(),
                    value: "0 2px 4px -2px #000".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "Flat".into(),
                    value: "none".into(),
                },
                crate::model::TokenEntry {
                    id: Uuid::new_v4(),
                    name: "TokenShadow".into(),
                    value: "0 4px 12px var(--shadow-color, rgba(0, 0, 0, 0.2))".into(),
                },
            ],
            ..Default::default()
        };
        session
            .execute(base_rev, Command::UpdateDesignTokens { tokens: valid.clone() })
            .unwrap();
        assert_eq!(session.project().revision, base_rev + 1);
        assert_eq!(session.project().styles.tokens.spacing.len(), 4);
        assert_eq!(session.project().styles.tokens.radii.len(), 3);
        assert_eq!(session.project().styles.tokens.shadows.len(), 4);
        let serialized = serde_json::to_string(session.project()).unwrap();
        let reopened: Project = serde_json::from_str(&serialized).unwrap();
        reopened.validate().unwrap();
        let tampered_json = serialized.replace("calc(12px / 2)", "calc(banana)");
        let tampered: Project = serde_json::from_str(&tampered_json).unwrap();
        assert!(tampered.validate().is_err());
    }

    #[test]
    fn des398_update_colour_style_syncs_document_pinned_svg_tints() {
        let mut project = Project::new(
            "PinnedDocumentTint".into(),
            crate::Viewport { width: 1440, height: 900 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let style_id = Uuid::from_u128(0x3980_0001);
        let img_id = Uuid::from_u128(0x3980_0002);
        project.styles.colours.push(ColourStyle {
            id: style_id,
            name: "Brand".into(),
            value: "#ff0000".into(),
        });
        let strength_bits = format!("{:016x}", 1.0_f64.to_bits());
        let filter_id = format!("desegnos-tint-pin-{}-{strength_bits}", style_id.simple());
        project.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: format!(
                    r#"<!doctype html><html><body><main class="desegnos-page"><img data-d="{img_id}" src="data:image/gif;base64,R0lGODlhAQABAAAAACw="></main><svg data-desegnos-tint-defs="" aria-hidden="true" width="0" height="0"><defs><filter id="{filter_id}" data-desegnos-pinned-tint="" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0"></feColorMatrix></filter></defs></svg></body></html>"#
                ),
                css: format!(r#"[data-d="{img_id}"] {{ filter: url(#{filter_id}); }}"#),
                js: String::new(),
            }
            .into(),
        ));

        let updated = project
            .apply(
                project.revision,
                Command::UpdateColourStyle {
                    style: ColourStyle {
                        id: style_id,
                        name: "Brand".into(),
                        value: "#00ff00".into(),
                    },
                },
            )
            .unwrap();
        let after_html = &updated.page(page_id).unwrap().size(size_id).unwrap().document_source().unwrap().html;
        let expected_matrix = crate::ColorFilter {
            kind: crate::ColorFilterKind::tint_from_hex("#00ff00").unwrap(),
            strength: 1.0,
        }
        .matrix()
        .iter()
        .map(|v| format!("{v:.4}"))
        .collect::<Vec<_>>()
        .join(" ");
        assert!(
            after_html.contains(&expected_matrix),
            "UpdateColourStyle must refresh PageCode <svg data-desegnos-tint-defs> matrix: {after_html}"
        );
    }
}
