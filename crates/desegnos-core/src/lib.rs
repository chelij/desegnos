mod attachments;
mod code_index;
mod commands;
mod dossier;
mod element_edit;
mod element_style;
mod elements;
mod export;
mod canvas_document;
pub use canvas_document::{CanvasDocument, EditorCanvasCompiler};
mod generation;
mod generation_apply;
mod generation_schema;
mod generation_scope;
mod geometry;
mod geometry_delta;
mod identity;
mod identity_pages;
mod json_parse;
mod layout_migration;
pub mod limits;
mod model;
mod page_code;
mod picture_scaling;
mod pointer_edit;
mod pointers;
mod project_assets;
mod project_new;
mod project_styles;
mod reference_edit;
mod render;
mod request_edit;
mod request_history;
mod requirements;
mod responsive_export;
mod schema_conformance;
mod session;
mod svg_validation;
pub use svg_validation::svg_for_scheme;
mod text_layout;
mod validation;
mod web_codegen;
mod website;
mod website_import;

pub use attachments::{AttachmentKind, RequestAttachment};
pub use code_index::{
    CodeLayoutMode, FocusedHtml, IndexedCodeElement, PageCodeIndex, code_button_replacement,
    default_element_css, default_layout_mode, focused_page_html, index_page_code,
    infer_layout_mode, insert_code_element, layout_mode_switch_patch,
};
pub use commands::{CanvasInsertion, Command};
pub use layout_migration::{
    LEGACY_LAYOUT_SCHEMA_VERSION, copy_into_layout, duplicate_layout, legacy_layout_element_id,
    migrate_v14_json, normalize_v15_boundary, normalize_v15_header, boundary_needs_reserved_field_scan,
};
pub use page_code::{
    PageCode, animation_declaration, animation_declaration_full, animation_preview_css,
    check_layer_css, ensure_animation_keyframes, generate_layout_code, generate_page_code,
    migrate_project_to_code,
    patch_hover_effect, patch_managed_css, read_animation_preset, read_animation_spec,
    read_hover_effect, read_managed_css, visit_focused_css_rules,
};
pub use dossier::{
    DossierTarget, GenerationApplicationStatus, GenerationDossier, GenerationDossierContext,
};
pub use elements::{
    ColorFilter, ColorFilterKind, Element, ElementKind, ElementLayout, ElementMeta,
    ElementPadding,
    ElementShadow, ElementSizing, ElementStroke, ElementStyle, ElementTextStyle, InputType,
    LinkedDefinition, LinkedPasteInstance, RequestRecord, SizingMode, StackAlign, StackDirection,
    StackJustify, StyleReferences, TextAlign, TextDecoration, VerticalAlign, default_element_size,
    default_element_text, default_layer_name_base, is_default_layer_name, link_location,
    nested_element_id, resolve_element, resolve_layout_elements,
};
pub use export::{
    EXPORT_MANIFEST_FILE, ExportBehaviour, ExportBundle, ExportPlan, ExportPlanKind, ExportReply,
    ExportReplyPage, ExportReplyPointer, ExportReplyShared, WebsiteExport, ai_export_bundle, ai_export_bundle_with_rendered,
    behaviour_fingerprint, direct_export_bundle, direct_export_bundle_from_plan, direct_export_bundle_with_rendered, export_manifest,
    export_schema, file_stem, marked_pointer_code, page_file, parse_comment_reply,
    parse_export_reply, plan_comment, plan_export, plan_snapshot, pointer_fingerprints,
    preview_page_ids, reused_export_behaviour_count, slide_order, validate_export_reply,
};
pub use generation::{
    ClassifiedAction, DecisionProposal, DesignCriticism, ElementDraft, ElementOperation,
    ElementUpdate, GeneratedImage, GenerationCandidate, GenerationExpectations,
    GenerationValidationError, PointerClassification, ReferenceDraft, RequestOutcome,
    RequestStatus, ValidationEvent, ValidationEventKind,
};
pub use identity::{
    IdentityAsset, ImportedContext, ImportedIdentity, ImportedItem, ImportedPageContext,
    ProjectPhoto, SourcePage, SourcePageRef, raster_dimensions,
};
pub use identity_pages::{
    identity_source_page, page_references_image, source_page_at_route, source_page_kind,
    source_page_path, validate_source_page_ref,
};
pub use json_parse::{complete_truncated_operations, parse_provider_json, parse_structured_reply};
pub use model::{
    Appearance, BoundaryKind, Brief, CanvasPlacement, CanvasTemplate, ColourStyle, Decision,
    DesignException, ExportRecord, ExportedPage, ExportedPointer, GenerationMode, GridKind,
    GridSettings,
    GridUnit, NamedView, OutputType, Page, PageSize, PendingRequest, PlayAction, Pointer,
    PointerKind, PointerSource, PointerTarget, PointerWiring, Project, ProjectStyles, Rect,
    ReferenceItem, ReferenceKind, ReferencePlacement, RequestArea, RequestPoint, RequestShape,
    RequestTarget, RootElements, SCHEMA_VERSION, SIZE_LABELS, Scope, SizePreset, TEMPLATE_GAP, TextStyle,
    Viewport, size_label,
};

pub use pointers::{PointerState, PointerStateView, pointer_needs_classifying};

pub use geometry::Rgba;
pub use geometry_delta::GeometryDelta;
pub use render::boundary_png;
pub use request_history::{
    EarlierRequest, FrozenLayerRequest, RejectionKind, RequestHistoryOutcome,
    compact_request_history, earlier_requests, record_validation_rejection,
};
pub use requirements::{
    CLARIFICATION_HISTORY_HEADING, CURRENT_REQUIREMENTS_FORMAT, GenerationCapabilities,
    ImageGenerationCapability,
    LICENSED_IMAGE_LICENSE, LicensedImageCandidate, MAX_GENERATION_SEARCH_QUERIES,
    MAX_GENERATION_SEARCH_SOURCES, MAX_LICENSED_IMAGE_CANDIDATES, RequestImage,
    RequirementsSnapshot, WebSearchSource, current_requirements_heading,
    explicit_online_search_query, fenced_json,
};
pub use session::{ExecutionWork, HistoryEntry, Session};
pub use text_layout::{ResolvedFont, font_families, resolve_font, standalone_face};
pub use website::{css_urls, website_assets, website_links};
pub use website_import::{
    ImportedWebsite, WebCapture, WebNode, WebScript, WebStyles, import_website,
    web_capture_image_sources,
};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Error {}

pub use generation_apply::apply_generation_output;
pub use generation_schema::{candidate_schema, result_schema};

pub use element_edit::{ElementMove, ElementPatch, empty_element};

pub use picture_scaling::{scaled_to_width, thumbnail_bytes, thumbnail_data_uri};
pub use validation::{digest, stable_uuid};

pub use render::{canvas_layout_bounds, canvas_snapshot, canvas_snapshot_for_elements, canvas_snapshot_for_elements_borrowed, reference_canvas_snapshot, CanvasSnapshot};

mod layer_affine;
pub use layer_affine::LayerAffine;
