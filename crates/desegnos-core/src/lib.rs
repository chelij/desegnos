mod ai_css_normalize;
pub use ai_css_normalize::{
    AiCssNormalizeReport, EnsureDataDHooksReport, SidebarEditabilityIssue,
    audit_sidebar_editability, deterministic_code_draft_hook_seed, ensure_generated_data_d_hooks,
    ensure_project_document_data_d_hooks, normalize_ai_code_for_sidebar,
    normalize_ai_code_for_sidebar_with_verifier, resolve_hooked_id_at_body_path,
    stamp_code_draft_data_d_hooks, touched_element_ids_between,
};
mod authored_geometry;
pub mod cascade;
pub use cascade::{
    CascadeDeclaration, CascadeLens, CascadeState, CascadeWriteResult, CascadeWriter, RuleOrigin,
    StyleBinding,
};
mod css_ast;
mod code_diagnostics;
pub use code_diagnostics::{DraftDiagnostic,CssDraftAnalysis,VarCompletion,draft_html_diagnostics,draft_css_analysis,css_var_completion};
mod attachments;
mod code_index;
mod commands;
mod dossier;
mod doc_transaction;
mod document_effects;
mod document_mask;
pub use document_mask::{ClipMaskPreset,has_text_clip,set_text_clip,mask_source,is_mask_group,mask_rectangle,document_mask_rectangle,document_mask_rectangle_for_project,release_shape_mask};
mod document_motion;
pub use document_motion::{AppearOnScroll,EntrancePreset,EntranceEasing,read_appear_on_scroll};
mod document_fills;
pub use document_fills::{FillOverlay, read_fill_overlays, read_fill_overlays_for_project, patch_fill_overlay, patch_fill_overlay_for_project, reorder_fill_overlay, read_overlay_base_gradient};
mod document_layers;
mod document_stack;
mod document_ratio;
mod document_typography;
pub use document_typography::{TypographyModifier,document_has_typography_modifier,typography_tabular_active};
mod document_pivot;
pub use document_pivot::{DocumentPivot, PivotCoordinate, pivot_compensation};
pub use document_ratio::{DocumentRatio,RatioDriver,document_ratio_driver,document_ratio_alignment};
pub use document_stack::{StackPin, StackFlow, StackFlowChild, negative_stack_gap, negative_stack_gap_padding_sides, stack_modifier_parent};
mod document_drag_copy;
mod document_component;
pub use document_component::{
    DOCUMENT_COMPONENT_ATTR, DOCUMENT_COMPONENT_OVERRIDE_ATTR, DOCUMENT_COMPONENT_SLOT_ATTR,
    DocumentComponentBinding, DocumentComponentIndex, DocumentComponentInstance,
    attach_document_component_root, DocumentComponentSourceChange, draft_document_component_change,
};
pub use doc_transaction::{DocTransaction, DocumentPlacement};
pub use document_drag_copy::DocumentDragCopyPlan;
pub use document_layers::{document_layer_projection, editor_layout_elements, with_editor_layout_elements};
pub use document_effects::{DocumentFilterPreview, document_filter_preview, document_filter_preview_with_geometry, read_element_document_filter, PhotoFilterKind, PhotoFilterChain, read_photo_filter_chain, patch_photo_filter};
mod document_vector;
mod lucide_icons;
pub use lucide_icons::{LucideIcon,LUCIDE_VERSION,LUCIDE_LICENSE,lucide_icon,lucide_icons,search_lucide_icons};
pub use document_vector::{
    BooleanCombine,BooleanOperand,BooleanPaint,combine_document_vectors,document_compound_paths,update_document_compound,normalize_compound_paths,
    VectorHandleMode,VectorHandleModes,document_vector_handle_modes,set_document_vector_handle_modes,
    DocumentVector, document_vector_path, document_mask_vector, document_vector_line, insert_document_pen, insert_document_pen_with_fill,
    set_document_clip, update_document_pen, DocumentPenPaint, DocumentPenPaintEdit,
    ParametricKind,ParametricShape,insert_document_parametric_shape,document_parametric_shape,update_document_parametric_shape,convert_document_parametric_shape,
    DocumentIconOwnership, document_icon_ownership, insert_document_icon, update_document_icon_paint,
    document_pen_paint, update_document_pen_paint, document_vector_command, DocumentStrokeGeometry,DocumentStrokeEdit,document_stroke_geometry,document_stroke_geometry_for_width,set_document_stroke,document_box_stroke_base,
};
mod element_edit;
mod element_style;
mod elements;
pub use elements::{
    extract_css_dot_pattern_color, extract_css_dot_pattern_color_for_background,
    extract_css_dot_pattern_color_indexed, is_css_dot_pattern, plan_css_dot_pattern_edit,
    plan_css_dot_pattern_edit_for_element, replace_css_pattern_color,
};
mod export;
mod canvas_document;
pub use canvas_document::{
    CanvasDocument, EditorCanvasCompiler, LegacyLayoutProjection, device_fold_height,
};
pub use canvas_document::{prepare_document_layouts, prepare_document_projects};
pub use layout_migration::prepare_document_open;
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
mod layer_index;
pub use layer_index::{PrivateLayerMetadata, PrivateLayerProperties, LayerIndex, LayerIndexEntry, LogicalGroups};
pub mod limits;
mod model;
mod page_code;
mod picture_scaling;
mod pointer_edit;
mod pointers;
mod project_assets;
pub use project_assets::{PictureData, collect_document_picture_ids};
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
    BrowserContainer, BrowserLayerContainers,
    ResolvedBorderSide, classify_border_line_style, classify_border_line_style_from_decls,
    classify_border_sides_from_decls, resolve_border_sides_from_cascade,
    resolve_border_sides_from_decls,
    AuthoredButtonCopy, apply_computed_css_layout, apply_computed_css_style,
    authored_element_has_text, read_hover_effect_for_element, read_hover_effect_from_shared_code,
    read_pseudo_decorations,
    ControlStateCapabilities, element_html_control_capabilities, read_state_declarations,
    PseudoDecoration, read_state_declarations_for_width,
    read_state_declarations_from_shared_code, resolve_element_css_property_for_width,
    document_hook_declares_no_box, resolve_element_css_property_from_shared_code_for_width,
    resolve_element_layout_from_code_for_width, resolve_element_layout_from_shared_code_for_width,
    resolve_element_style_from_code, resolve_element_style_from_code_for_width,
    resolve_element_style_from_shared_code_for_width, strip_css_blur_function,
    supports_css_clip_path,
};
pub use code_index::{
    AuthoredTextStatus, authored_editable_text, clean_document_code, clean_document_code_report,
    clean_orphaned_code, document_cleanup_can_rewrite_hooks, document_group_play_visibility,
    find_named_document_layers, patch_rich_inline_html, rich_inline_source,
};
pub use attachments::{AttachmentKind, RequestAttachment};
pub use code_index::{
    CodeLayoutMode, FocusedHtml, IndexedCodeElement, PageCodeIndex, code_button_replacement,
    default_element_css, default_layout_mode, focused_page_html, index_page_code,
    infer_layout_mode, insert_code_element, layout_mode_switch_patch,
};
pub use commands::{
    CanvasInsertion, CodeDraft, Command, DocumentSiblingOrder, DocumentStructure, LayoutCodeDraft, ProjectFindMatch, project_find_matches,
};
pub use layout_migration::{
    LEGACY_LAYOUT_FIXTURES, LEGACY_LAYOUT_SCHEMA_VERSION, copy_into_layout, detached_native_play_swap, duplicate_layout, legacy_layout_element_id,
    migrate_v14_json, normalize_v15_boundary, normalize_v15_header, boundary_needs_reserved_field_scan,
};
pub use page_code::{
    DormantLayerSource, DormantLayers,
    changed_layer_css,
    PageCode, SharedPageCode, animation_declaration, animation_declaration_full, animation_preview_css,
    ensure_animation_keyframes, generate_layout_code, generate_page_code,
    patch_hover_effect, patch_image_framing_css, patch_inspector_code, patch_managed_css,
    patch_position_css, patch_pseudo_decoration_enabled,
    patch_state_css, patch_text_format_css, read_animation_preset, read_animation_spec,
    read_hover_effect, read_image_framing_css, read_managed_css, read_position_css,
    read_state_css, read_text_format_css, replace_state_css_declarations, state_preview_css, toggle_html_list,
    visit_focused_css_rules,
};
pub use css_ast::{
    CssDeclaration, CssDocument, HIGH_SPECIFICITY_SELECTOR_SUFFIX, InteractionState,
    apply_base_css_override, css_inline_style_uses_var, css_media_conditions_cover,
    css_media_conditions_overlap, filter_css_for_media_env,
    css_properties_overlap, css_selectors_overlap, css_selectors_overlap_for_props,
    css_subtree_uses_any_var, css_value_references_any_var, css_var_rule_reaches_selector,
    css_var_source_reaches_consumer_unshadowed,
    ensure_important, format_animation_declaration, layered_print_paint,
    format_state_transform, format_transition_declaration, is_neutralized_css_value,
    neutral_value_for_state_prop, parse_animation_fields, parse_outline_colour,
    parse_state_transform, parse_transition_custom_easing, parse_transition_fields,
    remove_base_css_override, remove_state_override_css, remove_state_override_css_with_suffix,
    replace_transition_duration_in_raw, replace_transition_easing_in_raw, split_top_level_commas,
    state_override_summary, strip_css_important, valid_css_property_value,
};
pub use dossier::{
    DossierTarget, GenerationApplicationStatus, GenerationDossier, GenerationDossierContext,
};
pub use elements::{
    PathNode, VectorPath,
    BlendMode, BoxBorderLineStyle, ColorFilter, ColorFilterKind, ComponentOverrides, CornerRadii, CssGradient, Element,
    ElementKind, ElementLayout, ElementMeta, ElementPadding, ElementShadow, ElementSizing,
    ElementStroke, ElementStyle, ElementTextStyle, GradientKind, GradientStop, InputType,
    LinkedDefinition, LinkedPasteInstance, Overflow, RequestRecord, SEMANTIC_HTML_TAGS, SizingMode,
    SlotOverride, StackAlign, StackDirection, StackJustify, StrokeSides, StrokeStyle,
    StyleReferences, TextAlign,
    TextDecoration, VerticalAlign, default_element_size, default_element_text,
    default_layer_name_base, is_default_layer_name, link_location, link_location_in_layout, nested_element_id,
    resolve_element, resolve_layout_elements, valid_semantic_html_tag,
};
pub use export::{
    EXPORT_MANIFEST_FILE, ExportBehaviour, ExportBundle, ExportPlan, ExportPlanKind, ExportReply,
    ExportReplyPage, ExportReplyPointer, ExportReplyShared, WebsiteExport, ai_export_bundle, ai_export_bundle_with_rendered,
    behaviour_fingerprint, canvas_link_target, direct_export_bundle, direct_export_bundle_from_plan, direct_export_bundle_with_rendered, export_manifest,
    export_schema, file_stem, marked_pointer_code, page_file, parse_comment_reply,
    parse_export_reply, plan_comment, plan_export, plan_snapshot, pointer_fingerprints,
    preview_page_ids, reused_export_behaviour_count, slide_order, validate_export_reply,
    webpage_stylesheet_file,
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
    DesignException, DesignTokens, DocumentReferenceArtwork, ExportRecord, ExportedPage, ExportedPointer, GenerationMode,
    validate_design_token_value,
    GridKind, GridSettings, GridUnit, LayoutArtwork, LayoutFileMetadata, NamedView, OutputType, Page, PageSeo, PageSize, StoredPageSize,
    PendingRequest, PlayAction, OverlaySettings, OverlayPlacement, ScrollToSectionSettings, GoToPageSettings, Pointer, PointerKind, PointerSource, PointerTarget, PointerWiring,
    Project, ProjectStyles, Rect, ReferenceItem, ReferenceKind, ReferencePlacement, RequestArea,
    RequestPoint, RequestShape, RequestTarget, RootElements, RulerGuide, SCHEMA_VERSION,
    SIZE_LABELS, Scope, SharedPages, SharedSizes, SiteSeo, SizePreset, SlideDeckSettings,
    SlideTransition, SlideTransitionKind,
    TEMPLATE_GAP, TextStyle, TokenEntry, Viewport, size_label, suggested_page_path,
};

pub use pointers::{
    PointerState, PointerStateView, pointer_needs_classifying, pointer_target_description,
    source_description, editor_layer_description,
};

pub use geometry::Rgba;
pub use geometry_delta::GeometryDelta;
pub use render::{
    DomPaintNode, boundary_png, boundary_svg, render_dom_paint_nodes_to_svg,
    render_dom_paint_nodes_to_svg_with_fonts,
};
pub use request_history::{
    EarlierRequest, FrozenLayerRequest, RejectionKind, RequestHistoryOutcome,
    compact_request_history, earlier_requests, record_validation_rejection,
};
pub use requirements::{
    CLARIFICATION_HISTORY_HEADING, CURRENT_REQUIREMENTS_FORMAT, GenerationCapabilities,
    ImageGenerationCapability,
    LICENSED_IMAGE_LICENSE, LicensedImageCandidate, MAX_GENERATION_SEARCH_QUERIES,
    MAX_GENERATION_SEARCH_SOURCES, MAX_LICENSED_IMAGE_CANDIDATES, RequestImage,
    RequirementsSnapshot, WebSearchSource, current_requirements_heading, fenced_json,
    format_design_tokens_for_prompt,
};
pub use session::{ExecutionWork, HistoryEntry, PreparedEditorEdit, PreparedGeneration, Session};
pub use request_lock::{RequestLayerLock, RequestLayerTarget};
pub use text_layout::{ResolvedFont, font_families, resolve_font, standalone_face};
pub use website::{css_urls, website_assets, website_links};
pub use website_import::{
    ImportedWebsite, WebCapture, WebNode, WebScript, WebStyles, import_website_document,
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

pub use model::{DocumentLayerNotes, is_portable_absolute_path, is_safe_host_absolute_dir};

#[cfg(feature = "legacy-layout-fixtures")]
pub use website_import::import_website;

pub use pointer_edit::{overlay_eligible_targets, overlay_close_targets, scroll_eligible_targets};
