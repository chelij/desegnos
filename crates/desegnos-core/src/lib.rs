mod authored_geometry;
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
pub use generation_scope::validate_element_scope_code_patch;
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
pub use project_assets::PictureData;
mod project_new;
mod project_styles;
pub use project_styles::{ExtractedStyles, extract_project_tokens};
mod reference_edit;
mod render;
mod request_edit;
mod request_history;
mod requirements;
mod responsive_export;
mod schema_conformance;
mod session;
mod request_lock;
mod svg_validation;
pub use svg_validation::svg_for_scheme;
mod text_layout;
mod validation;
mod web_codegen;
mod website;
mod website_import;

pub use web_codegen::{humanize_class_names, materialize_model_slots, sidebar_style, token_slug};
pub use authored_geometry::{
    AuthoredButtonCopy, apply_computed_css_layout, apply_computed_css_style,
    authored_element_has_text, read_hover_effect_for_element, read_pseudo_decorations,
    ControlStateCapabilities, element_html_control_capabilities, read_state_declarations,
    PseudoDecoration,
    resolve_element_css_property_for_width, resolve_element_layout_from_code_for_width,
    resolve_element_style_from_code, resolve_element_style_from_code_for_width,
    strip_css_blur_function,
};
pub use code_index::{AuthoredTextStatus, authored_editable_text, clean_orphaned_code};
pub use attachments::{AttachmentKind, RequestAttachment};
pub use code_index::{
    CodeLayoutMode, FocusedHtml, IndexedCodeElement, PageCodeIndex, code_button_replacement,
    default_element_css, default_layout_mode, focused_page_html, index_page_code,
    infer_layout_mode, insert_code_element, layout_mode_switch_patch,
};
pub use commands::{
    CanvasInsertion, CodeDraft, Command, LayoutCodeDraft, ProjectFindMatch, project_find_matches,
};
pub use layout_migration::{
    LEGACY_LAYOUT_SCHEMA_VERSION, copy_into_layout, duplicate_layout, legacy_layout_element_id,
    migrate_v14_json, normalize_v15_boundary, normalize_v15_header, boundary_needs_reserved_field_scan,
};
pub use page_code::{
    changed_layer_css,
    PageCode, SharedPageCode, animation_declaration, animation_declaration_full, animation_preview_css,
    ensure_animation_keyframes, generate_layout_code, generate_page_code,
    migrate_project_to_code,
    patch_hover_effect, patch_image_framing_css, patch_inspector_code, patch_managed_css,
    patch_position_css, patch_pseudo_decoration_enabled,
    patch_state_css, patch_text_format_css, read_animation_preset, read_animation_spec,
    read_hover_effect, read_image_framing_css, read_managed_css, read_position_css,
    read_state_css, read_text_format_css, replace_state_css_declarations, state_preview_css, toggle_html_list,
    visit_focused_css_rules,
};
pub use dossier::{
    DossierTarget, GenerationApplicationStatus, GenerationDossier, GenerationDossierContext,
};
pub use elements::{
    PathNode, VectorPath,
    BlendMode, ColorFilter, ColorFilterKind, ComponentOverrides, CornerRadii, CssGradient, Element,
    ElementKind, ElementLayout, ElementMeta, ElementPadding, ElementShadow, ElementSizing,
    ElementStroke, ElementStyle, ElementTextStyle, GradientKind, GradientStop, InputType,
    LinkedDefinition, LinkedPasteInstance, Overflow, RequestRecord, SEMANTIC_HTML_TAGS, SizingMode,
    SlotOverride, StackAlign, StackDirection, StackJustify, StrokeSides, StrokeStyle,
    StyleReferences, TextAlign,
    TextDecoration, VerticalAlign, default_element_size, default_element_text,
    default_layer_name_base, is_default_layer_name, link_location, nested_element_id,
    resolve_element, resolve_layout_elements, valid_semantic_html_tag,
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
    PageImageIndex, identity_source_page, page_references_image, source_page_at_route,
    source_page_kind, source_page_path, validate_source_page_ref,
};
pub use json_parse::{complete_truncated_operations, parse_provider_json, parse_structured_reply};
pub use model::{
    Appearance, BoundaryKind, Brief, CanvasPlacement, CanvasTemplate, ColourStyle, Decision,
    DesignException, DesignTokens, ExportRecord, ExportedPage, ExportedPointer, GenerationMode,
    GridKind, GridSettings, GridUnit, NamedView, OutputType, Page, PageSeo, PageSize,
    PendingRequest, PlayAction, Pointer, PointerKind, PointerSource, PointerTarget, PointerWiring,
    Project, ProjectStyles, Rect, ReferenceItem, ReferenceKind, ReferencePlacement, RequestArea,
    RequestPoint, RequestShape, RequestTarget, RootElements, RulerGuide, SCHEMA_VERSION,
    SIZE_LABELS, Scope, SharedPages, SharedSizes, SiteSeo, SizePreset, SlideDeckSettings,
    TEMPLATE_GAP, TextStyle, TokenEntry, Viewport, size_label,
};

pub use pointers::{
    PointerState, PointerStateView, pointer_needs_classifying, pointer_target_description,
    source_description,
};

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
    explicit_online_search_query, fenced_json, format_design_tokens_for_prompt,
};
pub use session::{ExecutionWork, HistoryEntry, Session};
pub use request_lock::RequestLayerLock;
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
pub use validation::{digest, stable_uuid, valid_link_url};

pub use render::{
    CanvasSnapshot, canvas_layout_bounds, canvas_snapshot, canvas_snapshot_for_elements,
    canvas_snapshot_for_elements_borrowed, element_css_snippet, element_png, element_svg,
    element_svg_scaled, reference_canvas_snapshot,
};

mod layer_affine;
pub use layer_affine::LayerAffine;
mod artwork_transform;
pub use artwork_transform::ArtworkTransform;
