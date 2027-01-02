use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;
use desegnos_core::{
    BoundaryKind, ColourStyle, Command, DesignTokens, DocumentSiblingOrder, GenerationMode,
    OutputType, Page, PageCode, PageSize, PictureData, Project, Rect, SharedPageCode, TextStyle,
    TokenEntry,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::doc_ops::DocOp;
use crate::host::{AppHandle, Manager};
use crate::mcp_server::McpAuthCheck;
use crate::native_files::LockExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolScope {
    Mcp,
    Inline(GenerationMode),
}

impl ToolScope {
    pub(crate) fn can_edit_global(self) -> bool {
        matches!(self, Self::Mcp | Self::Inline(GenerationMode::Global))
    }

    pub(crate) fn can_edit_page_layouts(self) -> bool {
        matches!(
            self,
            Self::Mcp | Self::Inline(GenerationMode::Global | GenerationMode::Page)
        )
    }

    pub(crate) fn can_use_mcp_only(self) -> bool {
        matches!(self, Self::Mcp)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct McpToolResult {
    pub text: String,
    pub image_png_base64: Option<String>,
    pub is_error: bool,
}

impl McpToolResult {
    pub fn ok_json(val: Value) -> Self {
        Self {
            text: serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string()),
            image_png_base64: None,
            is_error: false,
        }
    }

    pub fn ok_with_image(val: Value, png_bytes: &[u8]) -> Self {
        let encoded = base64::engine::general_purpose::STANDARD.encode(png_bytes);
        Self {
            text: serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string()),
            image_png_base64: Some(encoded),
            is_error: false,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            text: json!({ "error": msg.into() }).to_string(),
            image_png_base64: None,
            is_error: true,
        }
    }
}

struct ToolSpec {
    name: &'static str,
    description: &'static str,
    schema: Value,
    shared_with_inline: bool,
    min_scope: ToolMinScope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolMinScope {
    AnyRead,
    AnyWrite,
    PageOrGlobal,
    GlobalOnly,
    McpOnly,
}

impl ToolMinScope {
    fn allowed(self, scope: ToolScope) -> bool {
        match self {
            Self::AnyRead | Self::AnyWrite => true,
            Self::PageOrGlobal => scope.can_edit_page_layouts(),
            Self::GlobalOnly => scope.can_edit_global(),
            Self::McpOnly => scope.can_use_mcp_only(),
        }
    }
}

fn all_tool_specs() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "get_project_overview",
            description: "Inspect the open Desegnos project metadata, all pages/artboards, responsive layout sizes, styles/token counts, and asset count.",
            schema: json!({ "type": "object", "properties": {} }),
            shared_with_inline: true,
            min_scope: ToolMinScope::AnyRead,
        },
        ToolSpec {
            name: "get_styles_and_tokens",
            description: "Read all project colour styles, text styles, and light/dark design tokens.",
            schema: json!({ "type": "object", "properties": {} }),
            shared_with_inline: true,
            min_scope: ToolMinScope::AnyRead,
        },
        ToolSpec {
            name: "list_assets",
            description: "List all images/SVG assets stored in the open project with their content IDs and asset paths (assets/<id>.<ext>).",
            schema: json!({ "type": "object", "properties": {} }),
            shared_with_inline: true,
            min_scope: ToolMinScope::AnyRead,
        },
        ToolSpec {
            name: "capture_screenshot",
            description: "Render a layout in bundled Chromium (CEF) and return its PNG screenshot plus measured post-fonts.ready bounding boxes.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string", "description": "Optional page UUID; defaults to active/home page." },
                    "sizeId": { "type": "string", "description": "Optional layout size UUID; defaults to the page base size." },
                    "dark": { "type": "boolean", "description": "Optional dark mode override for prefers-color-scheme." }
                }
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::AnyRead,
        },
        ToolSpec {
            name: "create_page",
            description: "Create a new separate page/artboard in the project (automatically placed on the canvas without overlapping existing pages) with optional initial HTML, CSS, and JS.",
            schema: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Display name for the new page, e.g. 'Pricing' or 'Scene 2'." },
                    "path": { "type": "string", "description": "Optional URL route path such as '/pricing'; generated from name if omitted." },
                    "output": { "type": "string", "enum": ["webpage", "slide", "image"], "description": "Output type; defaults to the current home page's output type." },
                    "width": { "type": "integer", "description": "Layout width in px; defaults to the active layout's width or 1440." },
                    "height": { "type": "integer", "description": "Layout height in px; defaults to the active layout's height or 900." },
                    "label": { "type": "string", "description": "Layout label, e.g. 'Desktop' or 'Slide'." },
                    "background": { "type": "string", "description": "Optional CSS background colour hex, e.g. '#191919'." },
                    "html": { "type": "string", "description": "Optional initial HTML document or body markup." },
                    "css": { "type": "string", "description": "Optional initial CSS stylesheet." },
                    "js": { "type": "string", "description": "Optional initial JavaScript." }
                },
                "required": ["name"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "duplicate_page",
            description: "Duplicate an existing project page along with all of its layouts and code into a new page placed neatly on the canvas.",
            schema: json!({
                "type": "object",
                "properties": {
                    "sourcePageId": { "type": "string", "description": "Page UUID to duplicate." },
                    "name": { "type": "string", "description": "Optional name for the duplicated page." },
                    "path": { "type": "string", "description": "Optional URL route path for the duplicated page." }
                },
                "required": ["sourcePageId"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "update_page",
            description: "Update a page's name, route path, background colour, or export inclusion flag.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string", "description": "Page UUID to update." },
                    "name": { "type": "string" },
                    "path": { "type": "string" },
                    "background": { "type": "string" },
                    "included": { "type": "boolean" }
                },
                "required": ["pageId"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "delete_page",
            description: "Delete a page from the project (cannot delete the last remaining page).",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string", "description": "Page UUID to delete." }
                },
                "required": ["pageId"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "add_layout",
            description: "Add a responsive layout size (e.g. Phone 390x844 or Tablet 768x1024) to a page, optionally copying code from an existing layout.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string", "description": "Optional page UUID; defaults to active page." },
                    "label": { "type": "string", "description": "Layout label, e.g. 'Phone' or 'Tablet'." },
                    "width": { "type": "integer", "description": "Width in px." },
                    "height": { "type": "integer", "description": "Height in px." },
                    "sourceSizeId": { "type": "string", "description": "Optional existing layout UUID on the same page to duplicate code from." }
                },
                "required": ["label", "width", "height"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::PageOrGlobal,
        },
        ToolSpec {
            name: "update_layout",
            description: "Rename or resize a layout size on a page.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "label": { "type": "string" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" }
                },
                "required": ["sizeId"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::PageOrGlobal,
        },
        ToolSpec {
            name: "delete_layout",
            description: "Remove a responsive layout size from a page (cannot remove the last remaining layout).",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" }
                },
                "required": ["sizeId"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::PageOrGlobal,
        },
        ToolSpec {
            name: "reorder_layers",
            description: "Reorder sibling layers within a layout (or within a specific parent layer ID).",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "parentId": { "type": "string", "description": "Optional parent layer UUID; omit for top-level layers." },
                    "order": { "type": "array", "items": { "type": "string" }, "description": "Ordered list of sibling layer UUIDs." }
                },
                "required": ["order"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::PageOrGlobal,
        },
        ToolSpec {
            name: "upsert_colour_style",
            description: "Create or update a project colour style (and optional dark-mode override value).",
            schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Optional existing colour style UUID to update; omit to create." },
                    "name": { "type": "string" },
                    "value": { "type": "string", "description": "CSS colour value, e.g. '#3b82f6'." },
                    "darkValue": { "type": "string", "description": "Optional dark-mode colour override." }
                },
                "required": ["name", "value"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "remove_colour_style",
            description: "Remove a project colour style by UUID.",
            schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "upsert_text_style",
            description: "Create or update a project text style.",
            schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "fontFamily": { "type": "string" },
                    "size": { "type": "number" },
                    "weight": { "type": "integer" },
                    "lineHeight": { "type": "number" },
                    "letterSpacing": { "type": "number" },
                    "italic": { "type": "boolean" }
                },
                "required": ["name", "fontFamily", "size"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "remove_text_style",
            description: "Remove a project text style by UUID.",
            schema: json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "update_design_tokens",
            description: "Update project design tokens (spacing, radii, shadows, darkColours).",
            schema: json!({
                "type": "object",
                "properties": {
                    "spacing": { "type": "array", "items": { "type": "object", "properties": { "id": { "type": "string" }, "name": { "type": "string" }, "value": { "type": "string" } }, "required": ["name", "value"] } },
                    "radii": { "type": "array", "items": { "type": "object", "properties": { "id": { "type": "string" }, "name": { "type": "string" }, "value": { "type": "string" } }, "required": ["name", "value"] } },
                    "shadows": { "type": "array", "items": { "type": "object", "properties": { "id": { "type": "string" }, "name": { "type": "string" }, "value": { "type": "string" } }, "required": ["name", "value"] } },
                    "darkColours": { "type": "array", "items": { "type": "object", "properties": { "id": { "type": "string" }, "name": { "type": "string" }, "value": { "type": "string" } }, "required": ["name", "value"] } }
                }
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::GlobalOnly,
        },
        ToolSpec {
            name: "import_asset",
            description: "Import a validated image or SVG into the project's assets from a local file path or data: URI and return its assets/<id>.<ext> path.",
            schema: json!({
                "type": "object",
                "properties": {
                    "filePath": { "type": "string", "description": "Absolute local file path to a PNG, JPEG, WebP, GIF, or SVG image." },
                    "dataUri": { "type": "string", "description": "data:image/...;base64,... or percent-encoded data:image/svg+xml,... URI." }
                }
            }),
            shared_with_inline: true,
            min_scope: ToolMinScope::AnyWrite,
        },
        ToolSpec {
            name: "get_canvas",
            description: "Inspect layer IDs, hierarchy, tags, classes, and structure for a layout.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "read_code",
            description: "Read the canonical HTML, CSS, and/or JS source code for a layout.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "kind": { "type": "string", "enum": ["all", "html", "css", "js"] }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "patch_code",
            description: "Apply HTML, CSS, and/or JS updates to a layout atomically (full replacement strings or {replace:{find,replaceWith}} / {appendCss} / {appendJs}), with automatic sidebar CSS normalization and locked-layer checks.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "html": { "description": "Full HTML string or {replace:{find,replaceWith}}." },
                    "css": { "description": "Full CSS string or {appendCss} or {replace:{find,replaceWith}} or {selectorId,declarations}." },
                    "js": { "description": "Full JS string or {appendJs} or {replace:{find,replaceWith}}." }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "patch_html",
            description: "Update a layout's HTML source via full replacement ('html') or targeted '{replace:{find,replaceWith}}'.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "html": { "type": "string" },
                    "replace": { "type": "object", "properties": { "find": { "type": "string" }, "replaceWith": { "type": "string" } }, "required": ["find", "replaceWith"] }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "patch_css",
            description: "Update a layout's CSS source via full replacement ('css'), 'appendCss', '{replace:{find,replaceWith}}', or '{selectorId,declarations,breakpointMaxWidth}'.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "css": { "type": "string" },
                    "appendCss": { "type": "string" },
                    "replace": { "type": "object", "properties": { "find": { "type": "string" }, "replaceWith": { "type": "string" } }, "required": ["find", "replaceWith"] },
                    "selectorId": { "type": "string" },
                    "declarations": { "type": "object" },
                    "breakpointMaxWidth": { "type": "integer" }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "patch_js",
            description: "Update a layout's JavaScript source via full replacement ('js'), 'appendJs', or '{replace:{find,replaceWith}}'.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "js": { "type": "string" },
                    "appendJs": { "type": "string" },
                    "replace": { "type": "object", "properties": { "find": { "type": "string" }, "replaceWith": { "type": "string" } }, "required": ["find", "replaceWith"] }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "add_layer",
            description: "Insert a new layer (box, text, button, link, or image referencing an imported asset) into a layout and return its elementId.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "parentId": { "type": "string" },
                    "tag": { "type": "string", "description": "HTML tag such as div, p, h1, button, a, img." },
                    "name": { "type": "string" },
                    "text": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "width": { "type": "number" },
                    "height": { "type": "number" },
                    "freeform": { "type": "boolean" },
                    "fill": { "type": "string" },
                    "color": { "type": "string" },
                    "fontSize": { "type": "number" },
                    "borderRadius": { "type": "number" },
                    "src": { "type": "string" },
                    "pictureId": { "type": "string" },
                    "href": { "type": "string" },
                    "css": { "type": "object" }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "update_layer",
            description: "Update text, geometry, styles, visibility, name, link href, or image source on an existing unlocked layer.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "name": { "type": "string" },
                    "text": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "width": { "type": "number" },
                    "height": { "type": "number" },
                    "fill": { "type": "string" },
                    "backgroundColor": { "type": "string" },
                    "color": { "type": "string" },
                    "fontSize": { "type": "number" },
                    "fontWeight": { "type": "integer" },
                    "borderRadius": { "type": "number" },
                    "opacity": { "type": "number" },
                    "visible": { "type": "boolean" },
                    "src": { "type": "string" },
                    "pictureId": { "type": "string" },
                    "href": { "type": "string" },
                    "css": { "type": "object" }
                },
                "required": ["elementId"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "remove_layer",
            description: "Remove an unlocked layer from a layout.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "elementId": { "type": "string" }
                },
                "required": ["elementId"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "undo",
            description: "Undo the last edit step in the open Desegnos project.",
            schema: json!({ "type": "object", "properties": {} }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "redo",
            description: "Redo the last undone edit step in the open Desegnos project.",
            schema: json!({ "type": "object", "properties": {} }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "prepare_preview",
            description: "Build the live local Preview site for the open project and return its localhost preview URL and warnings.",
            schema: json!({
                "type": "object",
                "properties": {
                    "pageIds": { "type": "array", "items": { "type": "string" } }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "export_project",
            description: "Export every included page of the open project (Website, Slide PDF, or Social PNG/SVG) to a local destination folder. Use update_page(included) to exclude specific pages.",
            schema: json!({
                "type": "object",
                "properties": {
                    "destination": { "type": "string", "description": "Absolute destination folder path for exported files." },
                    "pdfMode": { "type": "string", "enum": ["raster", "vector"] },
                    "includePresenterNotes": { "type": "boolean" }
                },
                "required": ["destination"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "observe_editor",
            description: "Inspect the live Desegnos editor state: open project/alternative, pages/layouts, exact selection IDs and bounds, active tool, visible panels, rulers/grid/guides/minimap, zoom/pan camera, named views, available actions with disabled reasons, optional computed properties, and optional rendered screenshot.",
            schema: json!({
                "type": "object",
                "properties": {
                    "includeComputedProperties": { "type": "boolean", "description": "Include managed CSS and bounds for currently selected layer(s)." },
                    "includeScreenshot": { "type": "boolean", "description": "Also capture and attach a live CEF PNG screenshot of the active or specified layout." },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "dark": { "type": "boolean" }
                }
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "navigate_and_select",
            description: "Control live editor selection, viewport camera, named views, grid/guides/rulers/minimap/panels, active tool, Play mode, Preview, and slide presentation navigation without host mouse/keyboard automation.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "select_ids", "select_all", "select_child", "select_parent", "clear_selection",
                            "focus_layout", "zoom_in", "zoom_out", "zoom_reset", "zoom_to", "pan_to",
                            "fit_all", "fit_selection",
                            "save_view", "update_view", "remove_view", "go_to_view",
                            "toggle_panel", "open_panel", "close_panel", "hide_panels",
                            "toggle_code", "toggle_rulers", "toggle_guides", "toggle_lock_guides",
                            "set_ruler_guides", "clear_guides", "toggle_grid", "set_grid",
                            "toggle_snap", "set_grid_settings", "toggle_minimap",
                            "set_tool", "play", "preview", "next_slide", "previous_slide",
                            "toggle_presenter_notes", "exit_presentation"
                        ]
                    },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "viewId": { "type": "string" },
                    "name": { "type": "string" },
                    "index": { "type": "integer" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "zoom": { "type": "number" },
                    "panel": { "type": "string" },
                    "tool": { "type": "string" },
                    "mode": { "type": "string", "enum": ["auto", "on", "off"] },
                    "enabled": { "type": "boolean" },
                    "visible": { "type": "boolean" },
                    "hidden": { "type": "boolean" },
                    "open": { "type": "boolean" },
                    "snap": { "type": "boolean" },
                    "locked": { "type": "boolean" },
                    "settings": { "type": "object" },
                    "guides": { "type": "array", "items": { "type": "object" } }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "manage_structure",
            description: "Manage layer structure and components: metadata-only logical group/ungroup (0 DOM/CSS diff) vs physical Stack wrap/unwrap, duplicate, reparent, reorder, z-order, rename, lock/unlock, hide/show, delete, linked components/instances/overrides, and element<->reference conversion.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "group_logical", "ungroup_logical", "attach_logical_members", "detach_logical_members",
                            "wrap_in_stack", "ungroup_stack",
                            "duplicate", "reparent", "reorder", "z_order",
                            "rename", "set_locked", "set_visible", "delete",
                            "link_layers", "insert_linked_instance", "unlink_layers",
                            "rename_linked", "remove_linked",
                            "set_component_overrides", "reset_component_overrides",
                            "element_to_reference", "reference_to_element"
                        ]
                    },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "groupId": { "type": "string" },
                    "parentId": { "type": "string" },
                    "nextId": { "type": "string" },
                    "sourceId": { "type": "string" },
                    "definitionId": { "type": "string" },
                    "itemId": { "type": "string" },
                    "order": { "type": "array", "items": { "type": "string" } },
                    "direction": { "type": "string", "enum": ["forward", "backward", "front", "back"] },
                    "name": { "type": "string" },
                    "locked": { "type": "boolean" },
                    "visible": { "type": "boolean" },
                    "index": { "type": "integer" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "offsetX": { "type": "number" },
                    "offsetY": { "type": "number" },
                    "rect": { "type": "object" },
                    "rects": { "type": "object" },
                    "overrides": { "type": "object" },
                    "pictureDataUri": { "type": "string" },
                    "slotId": { "type": "string" },
                    "referenceIds": { "type": "array", "items": { "type": "string" } },
                    "pointerIds": { "type": "array", "items": { "type": "string" } },
                    "requestIds": { "type": "array", "items": { "type": "string" } },
                    "linkedIds": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "clipboard_action",
            description: "Perform scoped clipboard workflows reusing native Desegnos authored copy/cut/paste bundles: copy, cut, paste, paste_linked, paste_unlinked, paste_choice, set_paste_default, copy_style, paste_style, copy_as_css, copy_as_svg, copy_as_png, and explicit paste_content (text/image/SVG/bundle). Never reads unrelated OS clipboard passively.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "copy", "cut", "paste", "paste_linked", "paste_unlinked", "paste_choice",
                            "set_paste_default", "copy_style", "paste_style",
                            "copy_as_css", "copy_as_svg", "copy_as_png", "paste_content"
                        ]
                    },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "parentId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "offsetX": { "type": "number" },
                    "offsetY": { "type": "number" },
                    "mode": { "type": ["string", "null"], "enum": ["linked", "unlinked", "independent", null] },
                    "choice": { "type": "string", "enum": ["linked", "unlinked", "independent"] },
                    "remember": { "type": "boolean" },
                    "kind": { "type": "string", "enum": ["text", "image", "svg", "bundle"] },
                    "content": { "type": "string" },
                    "bundle": { "type": "object" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "width": { "type": "number" },
                    "height": { "type": "number" },
                    "asReference": { "type": "boolean" }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "create_and_transform",
            description: "Create any Insert element kind (box, text, heading, button, input, textarea, checkbox, radio, toggle, select, image, video, embed, code, ellipse, line, triangle, diamond, polygon, star), starter block, bundled Lucide icon, reference item, or boundary; adapt boundaries/slides and canvas placement; perform nudge, move, resize, rotate, skew/perspective, flip, crop, align, distribute, corner radius, mask/unmask, vector pen path creation/point editing, and vector boolean operations (union/subtract/intersect/exclude).",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "insert_element", "insert_starter_block", "insert_icon", "search_icons",
                            "insert_reference", "update_reference", "remove_reference",
                            "create_boundary", "adapt_layout", "adapt_boundary_output", "duplicate_slide", "set_canvas_layout",
                            "nudge", "move", "resize", "rotate", "skew_perspective", "reset_transform", "flip",
                            "set_crop", "reset_crop", "align", "distribute", "set_corner_radius",
                            "set_mask", "remove_mask",
                            "vector_create_path", "vector_edit_points", "vector_boolean"
                        ]
                    },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "sourceSizeId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "selectedElementIds": { "type": "array", "items": { "type": "string" } },
                    "groupId": { "type": "string" },
                    "maskId": { "type": "string" },
                    "itemId": { "type": "string" },
                    "referenceIds": { "type": "array", "items": { "type": "string" } },
                    "kind": { "type": "string" },
                    "block": { "type": "string" },
                    "slug": { "type": "string" },
                    "query": { "type": "string" },
                    "limit": { "type": "integer" },
                    "name": { "type": "string" },
                    "label": { "type": "string" },
                    "output": { "type": "string" },
                    "text": { "type": "string" },
                    "src": { "type": "string" },
                    "assetPath": { "type": "string" },
                    "filePath": { "type": "string" },
                    "dataUri": { "type": "string" },
                    "alt": { "type": "string" },
                    "group": { "type": "string" },
                    "title": { "type": "string" },
                    "url": { "type": "string" },
                    "fill": { "type": "string" },
                    "stroke": { "type": "string" },
                    "strokeWidth": { "type": "number" },
                    "color": { "type": "string" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "dx": { "type": "number" },
                    "dy": { "type": "number" },
                    "width": { "type": "number" },
                    "height": { "type": "number" },
                    "keepAspectRatio": { "type": "boolean" },
                    "degrees": { "type": "number" },
                    "axis": { "type": "string" },
                    "mode": { "type": "string" },
                    "operation": { "type": "string", "enum": ["union", "subtract", "intersect", "exclude"] },
                    "top": { "type": "number" },
                    "right": { "type": "number" },
                    "bottom": { "type": "number" },
                    "left": { "type": "number" },
                    "radius": { "type": "number" },
                    "path": { "type": "object" },
                    "rects": { "type": "object" },
                    "placements": { "type": "array" },
                    "reference": { "type": "array" },
                    "textClip": { "type": "boolean" }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "inspect_and_edit_properties",
            description: "Read effective CascadeLens + CEF properties, provenance, pattern colour, fill overlays, photo filters, image framing, pointers, and lock state for single or multiple targets; edit or reset CSS properties, pattern colour, typography, fill overlays, photo filters, layout mode, semantics, page/boundary background/output/appearance/SEO, slide transitions, appear-on-scroll, and pointers.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "inspect", "edit", "reset", "list_fonts", "resolve_font",
                            "patch_pattern_colour", "patch_typography",
                            "patch_fill_overlay", "patch_photo_filter", "set_layout_mode", "update_semantics",
                            "set_page_background", "set_page_output", "set_page_appearance",
                            "update_site_seo", "update_page_seo", "update_slide_deck", "set_slide_transitions",
                            "add_pointer", "update_pointer", "remove_pointers",
                            "set_appear_on_scroll", "set_pointer_wiring", "set_pointer_overlay",
                            "set_pointer_scroll_to_section", "set_pointer_go_to_page",
                            "keep_pointer_code", "resolve_pointer_clash"
                        ]
                    },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "state": { "type": "string", "enum": ["default", "hover", "focus", "active"] },
                    "includeMeasuredBounds": { "type": "boolean" },
                    "breakpointMaxWidth": { "type": "integer" },
                    "properties": {},
                    "family": { "type": "string" },
                    "weight": { "type": "integer" },
                    "italic": { "type": "boolean" },
                    "color": { "type": "string" },
                    "colour": { "type": "string" },
                    "fontFamily": { "type": "string" },
                    "fontSize": {},
                    "fontWeight": {},
                    "fontStyle": { "type": "string" },
                    "bold": { "type": "boolean" },
                    "underline": { "type": "boolean" },
                    "lineHeight": {},
                    "letterSpacing": { "type": "string" },
                    "textAlign": { "type": "string" },
                    "textDecoration": { "type": "string" },
                    "textTransform": { "type": "string" },
                    "wrap": { "type": "string" },
                    "maxLines": { "type": "integer" },
                    "paragraphSpacing": { "type": "number" },
                    "tabularNumbers": { "type": "boolean" },
                    "text": { "type": "string" },
                    "overlayId": { "type": "string" },
                    "overlay": {},
                    "filter": { "type": "string" },
                    "value": { "type": ["number", "null"] },
                    "mode": {},
                    "rect": { "type": "object" },
                    "htmlTag": { "type": ["string", "null"] },
                    "altText": { "type": ["string", "null"] },
                    "linkNewTab": { "type": "boolean" },
                    "background": { "type": "string" },
                    "styleId": { "type": "string" },
                    "output": { "type": "string" },
                    "appearance": { "type": ["string", "null"] },
                    "seo": { "type": "object" },
                    "settings": {},
                    "transition": {},
                    "pageIds": { "type": "array", "items": { "type": "string" } },
                    "pointerId": { "type": "string" },
                    "pointerIds": { "type": "array", "items": { "type": "string" } },
                    "from": { "type": "object" },
                    "to": { "type": "object" },
                    "comment": { "type": "string" },
                    "kind": { "type": "string" },
                    "wiring": {},
                    "keepPointerId": { "type": "string" },
                    "dropPointerIds": { "type": "array", "items": { "type": "string" } },
                    "mergedComment": { "type": "string" },
                    "confirmProviderCall": { "type": "boolean" }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "manage_requests_and_search",
            description: "Manage spatial AI requests, request history, retry, proposed code application, variations, brief/decisions/exceptions, project-wide code search & Find/Replace, code formatting/drafts, website/context import, and style extraction. External provider/network calls require explicit confirmProviderCall: true.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "create_request", "update_request", "remove_requests",
                            "set_generation_mode", "update_element_context", "attach_reference_context",
                            "set_brief", "set_decision", "remove_decision", "add_exception", "remove_exception",
                            "get_request_status", "cancel_request", "list_request_history", "get_request_history_entry",
                            "apply_proposed_code", "apply_variation", "pin_variation", "discard_variations",
                            "submit_request", "retry_request", "reply_request", "search_web_reference", "inspect_website_reference", "analyze_identity",
                            "import_website", "import_context",
                            "code_find", "project_find_replace", "clean_code", "code_format", "code_apply_drafts", "extract_styles"
                        ]
                    },
                    "pageId": { "type": "string" },
                    "sizeId": { "type": "string" },
                    "requestId": { "type": "string" },
                    "requestIds": { "type": "array", "items": { "type": "string" } },
                    "runId": { "type": "string" },
                    "threadId": { "type": "string" },
                    "elementId": { "type": "string" },
                    "elementIds": { "type": "array", "items": { "type": "string" } },
                    "referenceIds": { "type": "array", "items": { "type": "string" } },
                    "itemIds": { "type": "array", "items": { "type": "string" } },
                    "decisionId": { "type": "string" },
                    "exceptionId": { "type": "string" },
                    "text": { "type": "string" },
                    "prompt": { "type": "string" },
                    "mode": { "type": "string" },
                    "targets": { "type": "array" },
                    "area": { "type": "object" },
                    "context": { "type": "array" },
                    "brief": { "type": "object" },
                    "topic": { "type": "string" },
                    "value": { "type": "string" },
                    "scope": {},
                    "protected": { "type": "boolean" },
                    "rule": { "type": "string" },
                    "reason": { "type": "string" },
                    "query": { "type": "string" },
                    "replacement": { "type": "string" },
                    "caseSensitive": { "type": "boolean" },
                    "variationIndex": { "type": "integer" },
                    "variations": { "type": "integer" },
                    "areaRect": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number" },
                            "y": { "type": "number" },
                            "width": { "type": "number" },
                            "height": { "type": "number" }
                        }
                    },
                    "pointerIds": { "type": "array", "items": { "type": "string" } },
                    "expectedOwner": { "type": "string" },
                    "layouts": { "type": "array" },
                    "publish": { "type": "boolean" },
                    "captures": { "type": "array" },
                    "url": { "type": "string" },
                    "path": { "type": "string" },
                    "filePath": { "type": "string" },
                    "folderPath": { "type": "string" },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "routes": { "type": "array", "items": { "type": "string" } },
                    "prepareOnly": { "type": "boolean" },
                    "capture": { "type": "boolean" },
                    "extractor": { "type": "string" },
                    "analysisId": { "type": "string" },
                    "findingIndices": { "type": "array", "items": { "type": "integer" } },
                    "assetIds": { "type": "array", "items": { "type": "string" } },
                    "photoIds": { "type": "array", "items": { "type": "string" } },
                    "itemIndices": { "type": "array", "items": { "type": "integer" } },
                    "pagePaths": { "type": "array", "items": { "type": "string" } },
                    "attachMatchingPages": { "type": "boolean" },
                    "sourceId": { "type": "string" },
                    "fileIds": { "type": "array", "items": { "type": "string" } },
                    "contextId": { "type": "string" },
                    "allowImageDownload": { "type": "boolean" },
                    "apply": { "type": "boolean" },
                    "confirmProviderCall": { "type": "boolean" }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
        ToolSpec {
            name: "manage_project_lifecycle",
            description: "Manage project files, multi-tab workspace switching, saving/copying, save-conflict resolution, version history, alternatives (branches), recovery decisions, recent projects, export jobs/recheck/preview lifecycle, and safe human-visible editor preferences. Never exposes raw secrets or owner-only security/OS controls.",
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "new_project", "open_project", "open_recent", "list_recent", "forget_recent", "pin_recent",
                            "switch_project", "rename_project", "save", "save_as", "save_copy", "resolve_save_conflict", "close_project",
                            "list_versions", "restore_version", "compact_history",
                            "create_alternative", "switch_alternative", "rename_alternative", "delete_alternative",
                            "recover_project", "dismiss_recovery",
                            "get_export_job", "cancel_export", "recheck_export", "close_preview",
                            "get_preferences", "set_preferences"
                        ]
                    },
                    "projectId": { "type": "string" },
                    "jobId": { "type": "string" },
                    "token": { "type": "string" },
                    "choice": { "type": "string", "enum": ["replace", "copy", "cancel"] },
                    "name": { "type": "string" },
                    "path": { "type": "string" },
                    "label": { "type": "string" },
                    "appearance": { "type": "string" },
                    "template": { "type": "string" },
                    "discard": { "type": "boolean" },
                    "discardRecovery": { "type": "boolean" },
                    "pinned": { "type": "boolean" },
                    "version": { "type": "integer" },
                    "branch": { "type": "string" },
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "showStartPage": { "type": "boolean" },
                    "requestEnterSends": { "type": "boolean" },
                    "editorTheme": { "type": "string" },
                    "editorUiScale": { "type": ["integer", "null"] },
                    "pasteMode": { "type": "string" }
                },
                "required": ["action"]
            }),
            shared_with_inline: false,
            min_scope: ToolMinScope::McpOnly,
        },
    ]
}

pub(crate) fn mcp_tool_definitions() -> Vec<Value> {
    all_tool_specs()
        .into_iter()
        .filter(|spec| spec.min_scope.allowed(ToolScope::Mcp))
        .map(|spec| {
            json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": spec.schema,
            })
        })
        .collect()
}

pub(crate) fn inline_extra_tool_definitions(mode: GenerationMode) -> Vec<Value> {
    let scope = ToolScope::Inline(mode);
    all_tool_specs()
        .into_iter()
        .filter(|spec| spec.shared_with_inline && spec.min_scope.allowed(scope))
        .map(|spec| {
            json!({
                "type": "function",
                "function": {
                    "name": spec.name,
                    "description": spec.description,
                    "parameters": spec.schema,
                }
            })
        })
        .collect()
}

pub(crate) fn is_shared_inline_tool(name: &str) -> bool {
    all_tool_specs()
        .iter()
        .any(|spec| spec.shared_with_inline && spec.name == name)
}

fn check_scope(name: &str, scope: ToolScope) -> Result<(), String> {
    let spec = all_tool_specs()
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("Unknown tool '{name}'."))?;
    if !spec.min_scope.allowed(scope) {
        return Err(format!(
            "Tool '{name}' is not allowed in the current request scope ({scope:?}). Switch to Global or Page mode as needed."
        ));
    }
    Ok(())
}

fn parse_uuid_arg(args: &Value, key: &str) -> Result<Option<Uuid>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Uuid::parse_str(s.trim())
            .map(Some)
            .map_err(|_| format!("'{key}' must be a valid UUID.")),
        Some(_) => Err(format!("'{key}' must be a UUID string.")),
    }
}

pub(crate) fn resolve_layout_ids(
    project: &Project,
    args: &Value,
    default_layout: Option<(Uuid, Uuid)>,
) -> Result<(Uuid, Uuid), String> {
    let page_id = parse_uuid_arg(args, "pageId")?
        .or_else(|| default_layout.map(|(p, _)| p))
        .or_else(|| Some(project.home_page_id))
        .filter(|id| project.page(*id).is_ok())
        .or_else(|| project.pages.first().map(|p| p.id))
        .ok_or("The project has no pages.")?;
    let page = project
        .page(page_id)
        .map_err(|_| format!("Page {page_id} does not exist."))?;
    let size_id = parse_uuid_arg(args, "sizeId")?
        .or_else(|| {
            default_layout
                .filter(|(p, _)| *p == page_id)
                .map(|(_, s)| s)
        })
        .unwrap_or_else(|| page.base_size_id());
    if page.size(size_id).is_none() {
        return Err(format!("Layout size {size_id} does not exist on page {page_id}."));
    }
    Ok((page_id, size_id))
}

fn suggested_page_path(name: &str, existing: &[String]) -> String {
    const RESERVED: [&str; 20] = [
        "assets", "src", "node_modules", "con", "prn", "aux", "nul", "com1", "com2", "com3",
        "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4",
    ];
    let mut slug = String::new();
    let mut dash = false;
    for ch in name.trim().to_lowercase().chars() {
        if ch.is_alphanumeric() {
            slug.push(ch);
            dash = false;
        } else if !slug.is_empty() && !dash {
            slug.push('-');
            dash = true;
        }
    }
    let mut slug = slug.trim_end_matches('-').to_owned();
    if slug.is_empty() {
        slug = "page".into();
    }
    if RESERVED.contains(&slug.as_str()) {
        slug.push_str("-page");
    }
    let base = format!("/{slug}");
    let mut path = base.clone();
    let mut suffix = 2usize;
    while existing
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&path))
    {
        path = format!("{base}-{suffix}");
        suffix += 1;
    }
    path
}

fn next_canvas_x(project: &Project) -> f64 {
    let mut max_right = 0.0_f64;
    let mut has_any = false;
    for page in &project.pages {
        for size in &page.sizes {
            has_any = true;
            max_right = max_right.max(size.x + f64::from(size.width));
        }
    }
    if has_any { max_right + 120.0 } else { 0.0 }
}

fn next_size_position_on_page(project: &Project, page_id: Uuid, width: u32) -> (f64, f64) {
    if let Ok(page) = project.page(page_id)
        && let Some(last) = page.sizes.last()
    {
        let mut x = last.x + f64::from(last.width) + 64.0;
        let y = last.y;
        let mut overlaps = true;
        while overlaps {
            overlaps = project.pages.iter().flat_map(|p| &p.sizes).any(|s| {
                let s_right = s.x + f64::from(s.width);
                let n_right = x + f64::from(width);
                x < s_right + 24.0 && n_right + 24.0 > s.x && (s.y - y).abs() < f64::from(s.height)
            });
            if overlaps {
                x += f64::from(width) + 64.0;
            }
        }
        return (x, y);
    }
    (next_canvas_x(project), 0.0)
}

fn wrap_initial_page_code(
    page_id: Uuid,
    size_id: Uuid,
    name: &str,
    path: &str,
    width: u32,
    height: u32,
    background: &str,
    html: Option<&str>,
    css: Option<&str>,
    js: Option<&str>,
) -> PageCode {
    let css_href = desegnos_core::webpage_stylesheet_file(path);
    let full_html = match html.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw.to_ascii_lowercase().contains("<html") => raw.to_owned(),
        Some(raw) if raw.contains("desegnos-viewport") => format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{name}</title><link rel=\"stylesheet\" href=\"{css_href}\"></head><body>{raw}</body></html>"
        ),
        Some(raw) if raw.contains("desegnos-page") => format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{name}</title><link rel=\"stylesheet\" href=\"{css_href}\"></head><body><div class=\"desegnos-viewport\">{raw}</div></body></html>"
        ),
        Some(inner) => format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{name}</title><link rel=\"stylesheet\" href=\"{css_href}\"></head><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\">{inner}</main></div></body></html>"
        ),
        None => format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{name}</title><link rel=\"stylesheet\" href=\"{css_href}\"></head><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\"></main></div></body></html>"
        ),
    };
    let base_css = format!(
        "html, body {{\n  margin: 0;\n  padding: 0;\n  overflow-x: clip;\n}}\n.desegnos-viewport {{\n  container-type: inline-size;\n  width: 100%;\n  max-width: {width}px;\n  margin: 0 auto;\n  overflow-x: clip;\n}}\n/* size:{size_id} */\n.desegnos-page {{\n  position: relative;\n  width: 100%;\n  --desegnos-unit: calc(100cqw / {width});\n  height: calc({height} * var(--desegnos-unit));\n  background-color: {background};\n  isolation: isolate;\n}}\n"
    );
    let full_css = match css.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if raw.contains(".desegnos-page") => raw.to_owned(),
        Some(raw) => format!("{base_css}\n{raw}\n"),
        None => base_css,
    };
    let stamped_html = desegnos_core::ensure_generated_data_d_hooks(&full_html, None, size_id).html;
    PageCode {
        html: stamped_html,
        css: full_css,
        js: js.unwrap_or_default().to_owned(),
    }
}

pub(crate) fn asset_extension(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => "bin",
    }
}

fn mime_from_path(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        Some("svg") => Some("image/svg+xml"),
        _ => None,
    }
}

pub(crate) fn decode_asset_input(args: &Value) -> Result<PictureData, String> {
    if let Some(uri) = args["dataUri"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        let (mime, bytes) = desegnos_core::limits::decode_imported_image_data_uri(uri)
            .map_err(|e| format!("Invalid dataUri: {e}"))?;
        return PictureData::from_bytes(mime, bytes).map_err(|e| e.to_string());
    }
    if let Some(raw_path) = args["filePath"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        let path = Path::new(raw_path);
        let mime = mime_from_path(path)
            .ok_or("Unsupported image extension. Supported: png, jpg, jpeg, webp, gif, svg.")?;
        let meta = std::fs::metadata(path).map_err(|_| "Could not read the specified file.")?;
        if meta.len() > desegnos_core::limits::MAX_WEBSITE_FILE_BYTES as u64 {
            return Err("Asset file exceeds the maximum allowed image size.".into());
        }
        let bytes = std::fs::read(path).map_err(|_| "Could not read the specified file.")?;
        return PictureData::from_bytes(mime, bytes).map_err(|e| e.to_string());
    }
    Err("Provide either 'filePath' or 'dataUri'.".into())
}

pub(crate) fn project_overview_json(project: &Project) -> Value {
    let pages: Vec<Value> = project
        .pages
        .iter()
        .map(|page| {
            let sizes: Vec<Value> = page
                .sizes
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "label": s.label,
                        "width": s.width,
                        "height": s.height,
                        "x": s.x,
                        "y": s.y,
                        "kind": s.kind,
                    })
                })
                .collect();
            json!({
                "id": page.id,
                "name": page.name,
                "path": page.path,
                "output": page.output,
                "included": page.included,
                "background": page.background,
                "sizes": sizes,
            })
        })
        .collect();
    json!({
        "projectId": project.id,
        "name": project.name,
        "revision": project.revision,
        "homePageId": project.home_page_id,
        "generationMode": project.generation_mode,
        "appearance": project.appearance,
        "pages": pages,
        "colourStyleCount": project.styles.colours.len(),
        "textStyleCount": project.styles.text.len(),
        "assetCount": project.pictures.len(),
    })
}

fn list_assets_json(project: &Project) -> Value {
    let assets: Vec<Value> = project
        .pictures
        .iter()
        .map(|(id, pic)| {
            let ext = asset_extension(pic.mime());
            json!({
                "id": id,
                "path": format!("assets/{}.{ext}", id.simple()),
                "mime": pic.mime(),
                "bytes": pic.bytes().len(),
                "referenced": !project.staged_picture_ids.contains(id),
            })
        })
        .collect();
    json!({ "assets": assets })
}

pub(crate) fn canvas_layers_json(project: &Project, page_id: Uuid, size_id: Uuid) -> Result<Value, String> {
    let page = project
        .page(page_id)
        .map_err(|_| format!("Page {page_id} does not exist."))?;
    let size = page
        .size(size_id)
        .ok_or_else(|| format!("Layout size {size_id} does not exist."))?;
    let Some(code) = size.code() else {
        return Err("Layout has no page code.".into());
    };
    let index = code.layer_index().map_err(|e| e.to_string())?;
    let layers: Vec<Value> = index
        .document_order()
        .iter()
        .filter_map(|id| {
            let entry = index.get(*id)?;
            Some(json!({
                "id": id,
                "name": entry.name,
                "tag": entry.tag,
                "parentId": entry.parent,
                "locked": index.locked_by_ancestry(*id),
            }))
        })
        .collect();
    Ok(json!({
        "pageId": page_id,
        "pageName": page.name,
        "sizeId": size_id,
        "sizeLabel": size.label,
        "width": size.width,
        "height": size.height,
        "layers": layers,
    }))
}

fn read_code_json(project: &Project, page_id: Uuid, size_id: Uuid, args: &Value) -> Result<Value, String> {
    let page = project
        .page(page_id)
        .map_err(|_| format!("Page {page_id} does not exist."))?;
    let size = page
        .size(size_id)
        .ok_or_else(|| format!("Layout size {size_id} does not exist."))?;
    let code = size.code().ok_or("Layout has no page code.")?;
    let kind = args["kind"].as_str().unwrap_or("all");
    let mut out = json!({
        "pageId": page_id,
        "sizeId": size_id,
    });
    match kind {
        "html" => out["html"] = json!(code.html),
        "css" => out["css"] = json!(code.css),
        "js" => out["js"] = json!(code.js),
        _ => {
            out["html"] = json!(code.html);
            out["css"] = json!(code.css);
            out["js"] = json!(code.js);
        }
    }
    Ok(out)
}

fn apply_text_patch_part(current: &str, patch_val: &Value, append_key: &str) -> Result<String, String> {
    if let Some(full) = patch_val.as_str() {
        return Ok(full.to_owned());
    }
    let Some(obj) = patch_val.as_object() else {
        return Err("Patch part must be a string or an object.".into());
    };
    let mut next = current.to_owned();
    if let Some(replace) = obj.get("replace").and_then(Value::as_object) {
        let find = replace
            .get("find")
            .and_then(Value::as_str)
            .ok_or("replace.find must be a string.")?;
        let replace_with = replace
            .get("replaceWith")
            .and_then(Value::as_str)
            .ok_or("replace.replaceWith must be a string.")?;
        if find.is_empty() {
            return Err("replace.find cannot be empty.".into());
        }
        let matches: Vec<_> = next.match_indices(find).collect();
        match matches.len() {
            0 => return Err("replace.find text was not found in the layout code.".into()),
            1 => next = next.replacen(find, replace_with, 1),
            n => return Err(format!("replace.find matched {n} places; provide more surrounding context.")),
        }
    }
    if let Some(extra) = obj.get(append_key).and_then(Value::as_str) {
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(extra);
    }
    Ok(next)
}

fn build_shared_mutation(
    project: &Project,
    scope: ToolScope,
    active_layout: Option<(Uuid, Uuid)>,
    name: &str,
    args: &Value,
) -> Result<(Vec<DocOp>, Value), String> {
    check_scope(name, scope)?;
    match name {
        "create_page" => {
            let page_name = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'name' is required and cannot be empty.")?
                .to_owned();
            let existing_paths: Vec<String> = project.pages.iter().map(|p| p.path.clone()).collect();
            let path = args["path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|p| {
                    if p.starts_with('/') {
                        p.to_owned()
                    } else {
                        format!("/{p}")
                    }
                })
                .unwrap_or_else(|| suggested_page_path(&page_name, &existing_paths));
            let default_output = project
                .page(project.home_page_id)
                .map(|p| p.output)
                .unwrap_or(OutputType::Webpage);
            let output = match args["output"].as_str().map(str::to_ascii_lowercase).as_deref() {
                Some("webpage" | "website") => OutputType::Webpage,
                Some("slide") => OutputType::Slide,
                Some("image" | "social") => OutputType::Image,
                None => default_output,
                Some(other) => return Err(format!("Unsupported output type '{other}'.")),
            };
            let ref_size = active_layout
                .and_then(|(p, s)| project.page(p).ok().and_then(|pg| pg.size(s)))
                .or_else(|| project.pages.first().and_then(|p| p.sizes.first()));
            let width = args["width"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or_else(|| ref_size.map_or(1440, |s| s.width));
            let height = args["height"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or_else(|| ref_size.map_or(900, |s| s.height));
            let label = args["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| match output {
                    OutputType::Slide => "Slide".into(),
                    OutputType::Image => "Post".into(),
                    OutputType::Webpage => "Desktop".into(),
                });
            let background = args["background"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    project
                        .page(project.home_page_id)
                        .map(|p| p.background.as_str())
                        .unwrap_or("#ffffff")
                })
                .to_owned();
            let page_id = Uuid::new_v4();
            let size_id = Uuid::new_v4();
            let x = next_canvas_x(project);
            let mut size = PageSize::new_document(
                size_id,
                label.clone(),
                width,
                height,
                BoundaryKind::Page,
                x,
                0.0,
            );
            let has_custom_code = ["html", "css", "js"]
                .iter()
                .any(|k| args[k].as_str().is_some_and(|s| !s.trim().is_empty()));
            if has_custom_code {
                let initial_code = wrap_initial_page_code(
                    page_id,
                    size_id,
                    &page_name,
                    &path,
                    width,
                    height,
                    &background,
                    args["html"].as_str(),
                    args["css"].as_str(),
                    args["js"].as_str(),
                );
                size.try_replace_file_code(Some(SharedPageCode::new(initial_code)))
                    .map_err(|e| e.to_string())?;
            }
            let cmd = Command::CreateBoundary {
                page: Page {
                    id: page_id,
                    name: page_name.clone(),
                    path: path.clone(),
                    included: true,
                    output,
                    sizes: vec![size].into(),
                    background,
                    appearance: None,
                },
                after_page_id: active_layout.map(|(p, _)| p),
                moves: Vec::new(),
                reference: Vec::new(),
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({
                    "ok": true,
                    "changed": true,
                    "pageId": page_id,
                    "sizeId": size_id,
                    "name": page_name,
                    "path": path,
                    "width": width,
                    "height": height,
                }),
            ))
        }
        "duplicate_page" => {
            let source_page_id = parse_uuid_arg(args, "sourcePageId")?
                .ok_or("'sourcePageId' is required.")?;
            let source = project
                .page(source_page_id)
                .map_err(|_| format!("Page {source_page_id} does not exist."))?;
            let name = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{} Copy", source.name));
            let existing_paths: Vec<String> = project.pages.iter().map(|p| p.path.clone()).collect();
            let path = args["path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|p| if p.starts_with('/') { p.to_owned() } else { format!("/{p}") })
                .unwrap_or_else(|| suggested_page_path(&name, &existing_paths));
            let page_id = Uuid::new_v4();
            let mut cursor_x = next_canvas_x(project);
            let mut new_sizes = Vec::new();
            let mut size_summaries = Vec::new();
            for s in &source.sizes {
                let new_size_id = Uuid::new_v4();
                let mut cloned = PageSize::new_document(
                    new_size_id,
                    s.label.clone(),
                    s.width,
                    s.height,
                    s.kind,
                    cursor_x,
                    0.0,
                );
                if let Some(code) = s.code() {
                    let mut next_code = code.as_ref().clone();
                    let old_css = desegnos_core::webpage_stylesheet_file(&source.path);
                    let new_css = desegnos_core::webpage_stylesheet_file(&path);
                    next_code.html = next_code
                        .html
                        .replace(&source_page_id.to_string(), &page_id.to_string())
                        .replace(
                            &format!("href=\"{old_css}\""),
                            &format!("href=\"{new_css}\""),
                        )
                        .replace(
                            &format!("href='{old_css}'"),
                            &format!("href='{new_css}'"),
                        );
                    next_code.css = next_code
                        .css
                        .replace(&s.id.to_string(), &new_size_id.to_string());
                    cloned
                        .try_replace_file_code(Some(SharedPageCode::new(next_code)))
                        .map_err(|e| e.to_string())?;
                }
                cursor_x += f64::from(s.width) + 64.0;
                size_summaries.push(json!({
                    "id": new_size_id,
                    "label": s.label,
                    "width": s.width,
                    "height": s.height,
                }));
                new_sizes.push(cloned);
            }
            let cmd = Command::CreateBoundary {
                page: Page {
                    id: page_id,
                    name: name.clone(),
                    path: path.clone(),
                    included: source.included,
                    output: source.output,
                    sizes: new_sizes.into(),
                    background: source.background.clone(),
                    appearance: source.appearance,
                },
                after_page_id: Some(source_page_id),
                moves: Vec::new(),
                reference: Vec::new(),
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({
                    "ok": true,
                    "changed": true,
                    "pageId": page_id,
                    "name": name,
                    "path": path,
                    "sizes": size_summaries,
                }),
            ))
        }
        "update_page" => {
            let page_id = parse_uuid_arg(args, "pageId")?.ok_or("'pageId' is required.")?;
            let page = project
                .page(page_id)
                .map_err(|_| format!("Page {page_id} does not exist."))?;
            let name = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| page.name.clone());
            let path = args["path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| page.path.clone());
            let background = args["background"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| page.background.clone());
            let included = args["included"].as_bool().unwrap_or(page.included);
            let cmd = Command::UpdatePage {
                page_id,
                name: name.clone(),
                path: path.clone(),
                background: background.clone(),
                included,
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({
                    "ok": true,
                    "changed": true,
                    "pageId": page_id,
                    "name": name,
                    "path": path,
                    "background": background,
                    "included": included,
                }),
            ))
        }
        "delete_page" => {
            let page_id = parse_uuid_arg(args, "pageId")?.ok_or("'pageId' is required.")?;
            if project.pages.len() <= 1 {
                return Err("Cannot delete the only remaining page in the project.".into());
            }
            if project.page(page_id).is_err() {
                return Err(format!("Page {page_id} does not exist."));
            }
            Ok((
                vec![DocOp::ApplyCommand {
                    command: Command::DeletePage { page_id },
                }],
                json!({ "ok": true, "changed": true, "deletedPageId": page_id }),
            ))
        }
        "add_layout" => {
            let (page_id, _) = resolve_layout_ids(project, args, active_layout)?;
            if let ToolScope::Inline(GenerationMode::Page) = scope
                && active_layout.is_some_and(|(active_p, _)| active_p != page_id)
            {
                return Err("Page mode can only add layouts to the active page.".into());
            }
            let label = args["label"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'label' is required.")?
                .to_owned();
            let width = args["width"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v >= 100)
                .ok_or("'width' must be an integer >= 100.")?;
            let height = args["height"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .filter(|v| *v >= 100)
                .ok_or("'height' must be an integer >= 100.")?;
            let page = project.page(page_id).map_err(|e| e.to_string())?;
            let size_id = Uuid::new_v4();
            let (x, y) = next_size_position_on_page(project, page_id, width);
            let size = PageSize::new_document(
                size_id,
                label.clone(),
                width,
                height,
                BoundaryKind::Page,
                x,
                y,
            );
            let cmd = if let Some(source_size_id) = parse_uuid_arg(args, "sourceSizeId")? {
                if page.size(source_size_id).is_none() {
                    return Err(format!("sourceSizeId {source_size_id} does not exist on page {page_id}."));
                }
                Command::DuplicatePageSize {
                    page_id,
                    source_size_id,
                    size,
                    moves: Vec::new(),
                    reference: Vec::new(),
                }
            } else {
                Command::AddPageSize {
                    page_id,
                    size,
                    moves: Vec::new(),
                    reference: Vec::new(),
                }
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({
                    "ok": true,
                    "changed": true,
                    "pageId": page_id,
                    "sizeId": size_id,
                    "label": label,
                    "width": width,
                    "height": height,
                }),
            ))
        }
        "update_layout" => {
            let (page_id, size_id) = resolve_layout_ids(project, args, active_layout)?;
            if let ToolScope::Inline(GenerationMode::Page) = scope
                && active_layout.is_some_and(|(active_p, _)| active_p != page_id)
            {
                return Err("Page mode can only update layouts on the active page.".into());
            }
            let cmd = Command::UpdatePageSize {
                page_id,
                size_id,
                label: args["label"].as_str().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()),
                width: args["width"].as_u64().and_then(|v| u32::try_from(v).ok()),
                height: args["height"].as_u64().and_then(|v| u32::try_from(v).ok()),
                kind: None,
                moves: Vec::new(),
                reference: Vec::new(),
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({ "ok": true, "changed": true, "pageId": page_id, "sizeId": size_id }),
            ))
        }
        "delete_layout" => {
            let (page_id, size_id) = resolve_layout_ids(project, args, active_layout)?;
            if let ToolScope::Inline(GenerationMode::Page) = scope
                && active_layout.is_some_and(|(active_p, _)| active_p != page_id)
            {
                return Err("Page mode can only remove layouts on the active page.".into());
            }
            let page = project.page(page_id).map_err(|e| e.to_string())?;
            if page.sizes.len() <= 1 {
                return Err("Cannot delete the only remaining layout on a page.".into());
            }
            Ok((
                vec![DocOp::ApplyCommand {
                    command: Command::RemovePageSize { page_id, size_id },
                }],
                json!({ "ok": true, "changed": true, "pageId": page_id, "deletedSizeId": size_id }),
            ))
        }
        "reorder_layers" => {
            let (page_id, size_id) = resolve_layout_ids(project, args, active_layout)?;
            if let ToolScope::Inline(GenerationMode::Page) = scope
                && active_layout.is_some_and(|(active_p, _)| active_p != page_id)
            {
                return Err("Page mode can only reorder layers on the active page.".into());
            }
            let parent = parse_uuid_arg(args, "parentId")?;
            let order_raw = args["order"]
                .as_array()
                .ok_or("'order' must be an array of layer UUIDs.")?;
            let mut desired = Vec::with_capacity(order_raw.len());
            for item in order_raw {
                let s = item.as_str().ok_or("Each entry in 'order' must be a UUID string.")?;
                desired.push(Uuid::parse_str(s.trim()).map_err(|_| format!("Invalid layer UUID '{s}'."))?);
            }
            let size = project
                .page(page_id)
                .map_err(|e| e.to_string())?
                .size(size_id)
                .ok_or("Layout size not found.")?;
            let code = size.code().ok_or("Layout has no page code.")?;
            let index = code.layer_index().map_err(|e| e.to_string())?;
            let before: Vec<Uuid> = index
                .document_order()
                .iter()
                .copied()
                .filter(|id| index.get(*id).is_some_and(|entry| entry.parent == parent))
                .collect();
            let before_set: BTreeSet<Uuid> = before.iter().copied().collect();
            let desired_set: BTreeSet<Uuid> = desired.iter().copied().collect();
            if before_set != desired_set || before.len() != desired.len() {
                return Err("'order' must contain the exact set of sibling layer UUIDs.".into());
            }
            let cmd = Command::ReorderDocumentLayers {
                orders: vec![DocumentSiblingOrder {
                    page_id,
                    size_id,
                    parent,
                    before,
                    after: desired.clone(),
                    moving: desired.clone(),
                }],
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({ "ok": true, "changed": true, "pageId": page_id, "sizeId": size_id, "order": desired }),
            ))
        }
        "upsert_colour_style" => {
            let name_str = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'name' is required.")?
                .to_owned();
            let value_str = args["value"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'value' is required.")?
                .to_owned();
            let requested_id = parse_uuid_arg(args, "id")?;
            let existing = requested_id
                .and_then(|id| project.styles.colours.iter().find(|c| c.id == id))
                .or_else(|| {
                    project
                        .styles
                        .colours
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(&name_str))
                });
            let id = existing.map(|c| c.id).unwrap_or_else(Uuid::new_v4);
            let style = ColourStyle {
                id,
                name: name_str.clone(),
                value: value_str.clone(),
            };
            let mut ops = vec![DocOp::ApplyCommand {
                command: if existing.is_some() {
                    Command::UpdateColourStyle { style }
                } else {
                    Command::AddColourStyle { style }
                },
            }];
            if let Some(dark) = args.get("darkValue") {
                let dark_val = dark.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
                ops.push(DocOp::ApplyCommand {
                    command: Command::SetColourStyleDark {
                        id,
                        value: dark_val,
                    },
                });
            }
            Ok((
                ops,
                json!({ "ok": true, "changed": true, "id": id, "name": name_str, "value": value_str }),
            ))
        }
        "remove_colour_style" => {
            let id = parse_uuid_arg(args, "id")?.ok_or("'id' is required.")?;
            Ok((
                vec![DocOp::ApplyCommand {
                    command: Command::RemoveColourStyle { id },
                }],
                json!({ "ok": true, "changed": true, "removedId": id }),
            ))
        }
        "upsert_text_style" => {
            let name_str = args["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'name' is required.")?
                .to_owned();
            let font_family = args["fontFamily"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("'fontFamily' is required.")?
                .to_owned();
            let size = args["size"].as_f64().filter(|v| *v > 0.0).ok_or("'size' must be > 0.")?;
            let weight = args["weight"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(400);
            let line_height = args["lineHeight"].as_f64().unwrap_or(1.4);
            let letter_spacing = args["letterSpacing"].as_f64().unwrap_or(0.0);
            let italic = args["italic"].as_bool().unwrap_or(false);
            let requested_id = parse_uuid_arg(args, "id")?;
            let existing = requested_id
                .and_then(|id| project.styles.text.iter().find(|t| t.id == id))
                .or_else(|| {
                    project
                        .styles
                        .text
                        .iter()
                        .find(|t| t.name.eq_ignore_ascii_case(&name_str))
                });
            let id = existing.map(|t| t.id).unwrap_or_else(Uuid::new_v4);
            let style = TextStyle {
                id,
                name: name_str.clone(),
                font_family,
                size,
                weight,
                line_height,
                letter_spacing,
                italic,
            };
            let cmd = if existing.is_some() {
                Command::UpdateTextStyle { style }
            } else {
                Command::AddTextStyle { style }
            };
            Ok((
                vec![DocOp::ApplyCommand { command: cmd }],
                json!({ "ok": true, "changed": true, "id": id, "name": name_str }),
            ))
        }
        "remove_text_style" => {
            let id = parse_uuid_arg(args, "id")?.ok_or("'id' is required.")?;
            Ok((
                vec![DocOp::ApplyCommand {
                    command: Command::RemoveTextStyle { id },
                }],
                json!({ "ok": true, "changed": true, "removedId": id }),
            ))
        }
        "update_design_tokens" => {
            let mut tokens: DesignTokens = project.styles.tokens.clone();
            let parse_entries = |arr: &Value| -> Result<Vec<TokenEntry>, String> {
                let items = arr.as_array().ok_or("Token list must be an array.")?;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let id = parse_uuid_arg(item, "id")?.unwrap_or_else(Uuid::new_v4);
                    let n = item["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("Token entry requires 'name'.")?.to_owned();
                    let v = item["value"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("Token entry requires 'value'.")?.to_owned();
                    out.push(TokenEntry { id, name: n, value: v });
                }
                Ok(out)
            };
            if let Some(spacing) = args.get("spacing") {
                tokens.spacing = parse_entries(spacing)?;
            }
            if let Some(radii) = args.get("radii") {
                tokens.radii = parse_entries(radii)?;
            }
            if let Some(shadows) = args.get("shadows") {
                tokens.shadows = parse_entries(shadows)?;
            }
            if let Some(dark_val) = args.get("darkColours") {
                let items = dark_val.as_array().ok_or("darkColours must be an array.")?;
                let mut dark = Vec::with_capacity(items.len());
                for item in items {
                    let id = parse_uuid_arg(item, "id")?.unwrap_or_else(Uuid::new_v4);
                    let n = item["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("darkColour requires 'name'.")?.to_owned();
                    let v = item["value"].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("darkColour requires 'value'.")?.to_owned();
                    dark.push(ColourStyle { id, name: n, value: v });
                }
                tokens.dark_colours = dark;
            }
            Ok((
                vec![DocOp::ApplyCommand {
                    command: Command::UpdateDesignTokens { tokens },
                }],
                json!({ "ok": true, "changed": true }),
            ))
        }
        "import_asset" => {
            let pic = decode_asset_input(args)?;
            let id = pic.content_id();
            let ext = asset_extension(pic.mime());
            let mime = pic.mime().to_owned();
            let bytes_len = pic.bytes().len();
            Ok((
                vec![DocOp::ImportPicture { id, picture: pic }],
                json!({
                    "ok": true,
                    "changed": true,
                    "id": id,
                    "path": format!("assets/{}.{ext}", id.simple()),
                    "mime": mime,
                    "bytes": bytes_len,
                }),
            ))
        }
        _ => Err(format!("Unsupported shared mutation tool '{name}'.")),
    }
}

pub(crate) fn execute_shared_inline_tool(
    staged: &mut Project,
    recorded_ops: &mut Vec<DocOp>,
    mode: GenerationMode,
    active_layout: (Uuid, Uuid),
    name: &str,
    args: &Value,
) -> (String, bool) {
    let scope = ToolScope::Inline(mode);
    if let Err(err) = check_scope(name, scope) {
        return (json!({ "error": err }).to_string(), false);
    }
    match name {
        "get_project_overview" => (project_overview_json(staged).to_string(), false),
        "get_styles_and_tokens" => (
            serde_json::to_string(&staged.styles).unwrap_or_else(|_| "{}".into()),
            false,
        ),
        "list_assets" => (list_assets_json(staged).to_string(), false),
        "capture_screenshot" => match resolve_layout_ids(staged, args, Some(active_layout)) {
            Ok((page_id, size_id)) => {
                match crate::canvas_capture::capture_layout_screenshot_and_geometry(
                    staged,
                    page_id,
                    size_id,
                    args["dark"].as_bool(),
                ) {
                    Ok((_, geom)) => (geom.to_string(), false),
                    Err(err) => (json!({ "error": err }).to_string(), false),
                }
            }
            Err(err) => (json!({ "error": err }).to_string(), false),
        },
        _ => match build_shared_mutation(staged, scope, Some(active_layout), name, args) {
            Ok((ops, reply)) => {
                let mut next = staged.clone();
                for op in &ops {
                    match op {
                        DocOp::ApplyCommand { command } => {
                            match next.apply(next.revision, command.clone()) {
                                Ok(updated) => next = updated,
                                Err(err) => {
                                    return (json!({ "error": err.to_string() }).to_string(), false);
                                }
                            }
                        }
                        DocOp::ImportPicture { id, picture } => {
                            if !next.pictures.contains_key(id) {
                                next.pictures.insert(*id, picture.clone());
                                next.staged_picture_ids.insert(*id);
                            }
                        }
                        _ => {}
                    }
                }
                *staged = next;
                recorded_ops.extend(ops);
                (reply.to_string(), true)
            }
            Err(err) => (json!({ "error": err }).to_string(), false),
        },
    }
}

pub(crate) fn ensure_no_active_inline_run(app: &AppHandle, project_id: Uuid) -> Result<(), String> {
    if let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>()
        && inline_state.locked().has_working_in_project(project_id)
    {
        return Err(
            "An in-app AI request is currently running on this project. Wait for it to finish or cancel it before mutating via MCP."
                .into(),
        );
    }
    Ok(())
}

fn check_mcp_auth(auth_check: Option<&McpAuthCheck>) -> Result<(), String> {
    if let Some(check) = auth_check {
        check()?;
    }
    Ok(())
}

fn resolve_picture_asset_path(project: &Project, picture_id: Uuid) -> Result<String, String> {
    if let Some(pic) = project.pictures.get(&picture_id) {
        let ext = asset_extension(pic.mime());
        return Ok(format!("assets/{}.{ext}", picture_id.simple()));
    }
    Err(format!(
        "Asset '{picture_id}' does not exist in the project. Import it with import_asset first."
    ))
}

fn collect_layer_css_declarations(args: &Value) -> BTreeMap<String, Option<String>> {
    let mut decls = BTreeMap::new();
    if let Some(fill) = args["fill"]
        .as_str()
        .or_else(|| args["backgroundColor"].as_str())
    {
        decls.insert("background-color".into(), Some(fill.trim().to_owned()));
    }
    if let Some(color) = args["color"].as_str() {
        decls.insert("color".into(), Some(color.trim().to_owned()));
    }
    if let Some(fs) = args["fontSize"].as_f64() {
        decls.insert("font-size".into(), Some(format!("{fs}px")));
    } else if let Some(fs) = args["fontSize"].as_str() {
        decls.insert("font-size".into(), Some(fs.trim().to_owned()));
    }
    if let Some(fw) = args["fontWeight"].as_i64() {
        decls.insert("font-weight".into(), Some(fw.to_string()));
    } else if let Some(fw) = args["fontWeight"].as_str() {
        decls.insert("font-weight".into(), Some(fw.trim().to_owned()));
    }
    if let Some(r) = args["borderRadius"].as_f64() {
        decls.insert("border-radius".into(), Some(format!("{r}px")));
    } else if let Some(r) = args["borderRadius"].as_str() {
        decls.insert("border-radius".into(), Some(r.trim().to_owned()));
    }
    if let Some(op) = args["opacity"].as_f64() {
        decls.insert("opacity".into(), Some(op.to_string()));
    }
    if let Some(vis) = args["visible"].as_bool() {
        if vis {
            decls.insert("display".into(), None);
        } else {
            decls.insert("display".into(), Some("none".into()));
        }
    }
    if let Some(css_map) = args["css"].as_object() {
        for (prop, val) in css_map {
            let v = (!val.is_null())
                .then(|| val.as_str().map_or_else(|| val.to_string(), str::to_owned));
            decls.insert(prop.clone(), v);
        }
    }
    decls
}

fn escape_html_attr(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_html_text(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn set_element_attr_in_html(html: &str, element_id: Uuid, attr: &str, value: &str) -> Result<String, String> {
    let needle_d = format!("data-d=\"{element_id}\"");
    let needle_des = format!("data-desegnos-id=\"{element_id}\"");
    let pos = html
        .find(&needle_d)
        .or_else(|| html.find(&needle_des))
        .ok_or_else(|| format!("Layer {element_id} was not found in HTML."))?;
    let tag_start = html[..pos]
        .rfind('<')
        .ok_or_else(|| format!("Layer {element_id} open tag could not be located."))?;
    let rel_end = html[tag_start..]
        .find('>')
        .ok_or_else(|| format!("Layer {element_id} open tag is malformed."))?;
    let tag_end = tag_start + rel_end;
    let open_tag = &html[tag_start..tag_end];
    let escaped = escape_html_attr(value);
    let attr_prefix = format!("{attr}=\"");
    let new_open_tag = if let Some(a_start) = open_tag.find(&attr_prefix) {
        let val_start = a_start + attr_prefix.len();
        let val_rel_end = open_tag[val_start..]
            .find('"')
            .ok_or_else(|| format!("Attribute '{attr}' is malformed on layer {element_id}."))?;
        let mut s = String::with_capacity(open_tag.len() + escaped.len());
        s.push_str(&open_tag[..val_start]);
        s.push_str(&escaped);
        s.push_str(&open_tag[val_start + val_rel_end..]);
        s
    } else if let Some(trimmed) = open_tag.strip_suffix('/') {
        format!("{trimmed} {attr}=\"{escaped}\" /")
    } else {
        format!("{open_tag} {attr}=\"{escaped}\"")
    };
    let mut out = String::with_capacity(html.len() + new_open_tag.len());
    out.push_str(&html[..tag_start]);
    out.push_str(&new_open_tag);
    out.push_str(&html[tag_end..]);
    Ok(out)
}

struct CancelCodeEditOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelCodeEditOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

const MCP_CODE_EDIT_COMMIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);
const MCP_CODE_EDIT_VERIFY_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

async fn commit_mcp_code_change(
    app: &AppHandle,
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    current_code: &PageCode,
    mut next_code: PageCode,
    label: &str,
    auth_check: Option<&McpAuthCheck>,
    mut extra_payload: Value,
) -> McpToolResult {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    let expected_project_id = project.id;
    let expected_revision = project.revision;
    let size_width = project
        .page(page_id)
        .ok()
        .and_then(|p| p.size(size_id))
        .map_or(1440.0, |s| f64::from(s.width));

    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel_guard = CancelCodeEditOnDrop(Arc::clone(&cancelled));
    let cancelled_worker = Arc::clone(&cancelled);
    let app_worker = app.clone();
    let project_snap = project.clone();
    let current_code_snap = current_code.clone();
    let label_owned = label.to_owned();
    let auth_owned = auth_check.cloned();
    let started_at = Instant::now();
    let verify_deadline = started_at + MCP_CODE_EDIT_VERIFY_BUDGET;
    let commit_deadline = started_at + MCP_CODE_EDIT_COMMIT_DEADLINE;

    let worker = tokio::task::spawn_blocking(move || -> McpToolResult {
        if cancelled_worker.load(Ordering::SeqCst) {
            return McpToolResult::err(
                "The code edit was cancelled before committing; no changes were written.",
            );
        }
        if !next_code.html.trim().is_empty() {
            let seed = desegnos_core::deterministic_code_draft_hook_seed(
                expected_project_id,
                page_id,
                size_id,
                &next_code.html,
            );
            let stamped = desegnos_core::ensure_generated_data_d_hooks(&next_code.html, None, seed);
            if !stamped.assigned_ids.is_empty() {
                next_code.html = stamped.html;
            }
        }
        if let Err(err) = SharedPageCode::new(next_code.clone()).layer_index() {
            return McpToolResult::err(err.to_string());
        }
        let touched =
            desegnos_core::touched_element_ids_between(&current_code_snap, &next_code, None);
        let mut auto_fixes = Vec::new();
        if !touched.is_empty() && next_code != current_code_snap {
            let normalized = desegnos_core::normalize_ai_code_for_sidebar_with_verifier(
                &next_code,
                &project_snap.styles,
                size_width,
                Some(&touched),
                None,
                |before_step, after_step, affected| {
                    if cancelled_worker.load(Ordering::Relaxed) || Instant::now() >= verify_deadline
                    {
                        return false;
                    }
                    if let Some(check) = auth_owned.as_ref()
                        && check().is_err()
                    {
                        return false;
                    }
                    crate::canvas_capture::verify_normalization_parity_in_browser(
                        &project_snap,
                        page_id,
                        size_id,
                        before_step,
                        after_step,
                        affected,
                    )
                    .unwrap_or(false)
                },
            );
            if !normalized.fixes.is_empty() && normalized.code != next_code {
                next_code = normalized.code;
                auto_fixes = normalized.fixes;
            }
        }
        if cancelled_worker.load(Ordering::SeqCst) || Instant::now() >= commit_deadline {
            return McpToolResult::err(
                "The code edit timed out or was cancelled before committing; no changes were written.",
            );
        }
        let changed = next_code != current_code_snap;
        let commit_gate: McpAuthCheck = {
            let cancelled_gate = Arc::clone(&cancelled_worker);
            let base_auth = auth_owned.clone();
            Arc::new(move || {
                if cancelled_gate.load(Ordering::SeqCst) || Instant::now() >= commit_deadline {
                    return Err(
                        "The code edit timed out or was cancelled before committing; no changes were written."
                            .into(),
                    );
                }
                if let Some(check) = base_auth.as_ref() {
                    check()?;
                }
                Ok(())
            })
        };
        let ws_state = app_worker.state::<Mutex<crate::workspace::Workspace>>();
        let commit_res =
            ws_state
                .locked()
                .commit_mcp_mutation(&label_owned, Some(&commit_gate), |curr| {
                    commit_gate()?;
                    if curr.id != expected_project_id {
                        return Err(
                            "The active project changed while the code edit was running. Refresh the project and retry."
                                .into(),
                        );
                    }
                    let updated = curr
                        .apply(
                            expected_revision,
                            Command::SetLayoutCode {
                                page_id,
                                size_id,
                                code: next_code.clone(),
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    Ok((
                        updated,
                        json!({
                            "ok": true,
                            "changed": changed,
                            "pageId": page_id,
                            "sizeId": size_id,
                            "autoFormatted": auto_fixes,
                        }),
                    ))
                });
        match commit_res {
            Ok((rev, pid, mut payload)) => {
                if let (Some(dst), Some(src)) =
                    (payload.as_object_mut(), extra_payload.as_object_mut())
                {
                    for (k, v) in src.iter() {
                        dst.insert(k.clone(), v.clone());
                    }
                }
                payload["revision"] = json!(rev);
                app_worker.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                McpToolResult::ok_json(payload)
            }
            Err(err) => McpToolResult::err(err.to_string()),
        }
    });

    match tokio::time::timeout(MCP_CODE_EDIT_COMMIT_DEADLINE + Duration::from_secs(5), worker).await
    {
        Ok(Ok(res)) => res,
        Ok(Err(join_err)) => McpToolResult::err(format!("Code edit worker failed: {join_err}")),
        Err(_) => {
            cancelled.store(true, Ordering::SeqCst);
            McpToolResult::err(
                "The code edit timed out before committing; no changes were written.",
            )
        }
    }
}

pub(crate) async fn capture_layout_screenshot_for_mcp(
    app: &AppHandle,
    auth_check: Option<&McpAuthCheck>,
    args: &Value,
) -> Result<(Value, Vec<u8>), String> {
    check_mcp_auth(auth_check)?;
    let project = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        ws.project().cloned().map_err(|e| e.to_string())?
    };
    let (page_id, size_id) = resolve_layout_ids(&project, args, None)?;
    let dark = args["dark"].as_bool();
    let (png, geom) = tokio::task::spawn_blocking(move || {
        crate::canvas_capture::capture_layout_screenshot_and_geometry(
            &project, page_id, size_id, dark,
        )
    })
    .await
    .map_err(|e| format!("Screenshot worker failed: {e}"))??;
    Ok((geom, png))
}

pub(crate) async fn execute_mcp_tool(
    app: &AppHandle,
    name: &str,
    args: &Value,
    auth_check: Option<McpAuthCheck>,
) -> McpToolResult {
    if let Err(err) = check_mcp_auth(auth_check.as_ref()) {
        return McpToolResult::err(err);
    }
    if let Err(err) = check_scope(name, ToolScope::Mcp) {
        return McpToolResult::err(err);
    }
    if let Some(res) =
        crate::mcp_parity::execute_parity_tool(app, auth_check.as_ref(), name, args).await
    {
        return res;
    }
    let snapshot_project = || -> Result<Project, String> {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        ws.project().cloned().map_err(|e| e.to_string())
    };
    match name {
        "get_project_overview" => match snapshot_project() {
            Ok(project) => McpToolResult::ok_json(project_overview_json(&project)),
            Err(err) => McpToolResult::err(err),
        },
        "get_styles_and_tokens" => match snapshot_project() {
            Ok(project) => McpToolResult::ok_json(
                serde_json::to_value(&project.styles).unwrap_or_else(|_| json!({})),
            ),
            Err(err) => McpToolResult::err(err),
        },
        "list_assets" => match snapshot_project() {
            Ok(project) => McpToolResult::ok_json(list_assets_json(&project)),
            Err(err) => McpToolResult::err(err),
        },
        "import_asset" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let pic = match decode_asset_input(args) {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let id = pic.content_id();
            let ext = asset_extension(pic.mime());
            let mime = pic.mime().to_owned();
            let bytes_len = pic.bytes().len();
            let path = format!("assets/{}.{ext}", id.simple());
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit_res = ws_state.locked().commit_mcp_mutation(
                "MCP import asset",
                auth_check.as_ref(),
                |curr| {
                    let already_present = curr.pictures.contains_key(&id);
                    let mut next = curr.clone();
                    if !already_present {
                        next.pictures.insert(id, pic.clone());
                        next.staged_picture_ids.insert(id);
                    }
                    let staged = next.staged_picture_ids.contains(&id);
                    Ok((
                        next,
                        json!({
                            "ok": true,
                            "changed": !already_present,
                            "staged": staged,
                            "id": id,
                            "path": path,
                            "mime": mime,
                            "bytes": bytes_len,
                        }),
                    ))
                },
            );
            match commit_res {
                Ok((rev, pid, mut payload)) => {
                    payload["revision"] = json!(rev);
                    if payload["changed"] == true {
                        app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    }
                    McpToolResult::ok_json(payload)
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "get_canvas" => match snapshot_project() {
            Ok(project) => match resolve_layout_ids(&project, args, None)
                .and_then(|(p, s)| canvas_layers_json(&project, p, s))
            {
                Ok(val) => McpToolResult::ok_json(val),
                Err(err) => McpToolResult::err(err),
            },
            Err(err) => McpToolResult::err(err),
        },
        "read_code" => match snapshot_project() {
            Ok(project) => match resolve_layout_ids(&project, args, None)
                .and_then(|(p, s)| read_code_json(&project, p, s, args))
            {
                Ok(val) => McpToolResult::ok_json(val),
                Err(err) => McpToolResult::err(err),
            },
            Err(err) => McpToolResult::err(err),
        },
        "capture_screenshot" => match snapshot_project() {
            Ok(project) => match resolve_layout_ids(&project, args, None) {
                Ok((page_id, size_id)) => {
                    let dark = args["dark"].as_bool();
                    let res = tokio::task::spawn_blocking(move || {
                        crate::canvas_capture::capture_layout_screenshot_and_geometry(
                            &project, page_id, size_id, dark,
                        )
                    })
                    .await
                    .map_err(|e| format!("Screenshot worker failed: {e}"))
                    .and_then(|inner| inner);
                    match res {
                        Ok((png, geom)) => McpToolResult::ok_with_image(geom, &png),
                        Err(err) => McpToolResult::err(err),
                    }
                }
                Err(err) => McpToolResult::err(err),
            },
            Err(err) => McpToolResult::err(err),
        },
        "patch_code" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let current_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c.as_ref().clone(),
                None => return McpToolResult::err("Layout has no page code."),
            };
            let mut next_code = current_code.clone();
            if let Some(html_patch) = args.get("html") {
                match apply_text_patch_part(&next_code.html, html_patch, "html") {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(css_patch) = args.get("css") {
                if let Some(obj) = css_patch.as_object()
                    && let Some(sel_id) = obj.get("selectorId").and_then(Value::as_str).filter(|s| !s.is_empty())
                    && let Some(map) = obj.get("declarations").and_then(Value::as_object)
                {
                    let decls: BTreeMap<String, Option<String>> = map
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                (!v.is_null()).then(|| v.as_str().map_or_else(|| v.to_string(), str::to_owned)),
                            )
                        })
                        .collect();
                    let bp = obj.get("breakpointMaxWidth").and_then(Value::as_u64).map(|v| v as u32);
                    next_code.css = desegnos_core::patch_managed_css(&next_code.css, sel_id, bp, &decls);
                } else {
                    match apply_text_patch_part(&next_code.css, css_patch, "appendCss") {
                        Ok(c) => next_code.css = c,
                        Err(err) => return McpToolResult::err(err),
                    }
                }
            }
            if let Some(js_patch) = args.get("js") {
                match apply_text_patch_part(&next_code.js, js_patch, "appendJs") {
                    Ok(j) => next_code.js = j,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP code edit",
                auth_check.as_ref(),
                json!({}),
            )
            .await
        }
        "patch_html" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let current_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c.as_ref().clone(),
                None => return McpToolResult::err("Layout has no page code."),
            };
            let mut next_code = current_code.clone();
            if let Some(full) = args["html"].as_str() {
                next_code.html = full.to_owned();
            } else if args.get("replace").is_some() {
                match apply_text_patch_part(&next_code.html, args, "html") {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            } else {
                return McpToolResult::err("Provide 'html' or 'replace' for patch_html.");
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP HTML edit",
                auth_check.as_ref(),
                json!({}),
            )
            .await
        }
        "patch_css" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let current_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c.as_ref().clone(),
                None => return McpToolResult::err("Layout has no page code."),
            };
            let mut next_code = current_code.clone();
            let mut applied = false;
            if let Some(full) = args["css"].as_str() {
                next_code.css = full.to_owned();
                applied = true;
            }
            if args.get("replace").is_some() || args.get("appendCss").is_some() {
                match apply_text_patch_part(&next_code.css, args, "appendCss") {
                    Ok(c) => {
                        next_code.css = c;
                        applied = true;
                    }
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(sel_id) = args["selectorId"].as_str().filter(|s| !s.is_empty())
                && let Some(map) = args["declarations"].as_object()
            {
                let decls: BTreeMap<String, Option<String>> = map
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            (!v.is_null()).then(|| v.as_str().map_or_else(|| v.to_string(), str::to_owned)),
                        )
                    })
                    .collect();
                let bp = args["breakpointMaxWidth"].as_u64().map(|v| v as u32);
                next_code.css = desegnos_core::patch_managed_css(&next_code.css, sel_id, bp, &decls);
                applied = true;
            }
            if !applied {
                return McpToolResult::err(
                    "Provide 'css', 'appendCss', 'replace', or 'selectorId' + 'declarations' for patch_css.",
                );
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP CSS edit",
                auth_check.as_ref(),
                json!({}),
            )
            .await
        }
        "patch_js" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let current_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c.as_ref().clone(),
                None => return McpToolResult::err("Layout has no page code."),
            };
            let mut next_code = current_code.clone();
            if let Some(full) = args["js"].as_str() {
                next_code.js = full.to_owned();
            } else if args.get("replace").is_some() || args.get("appendJs").is_some() {
                match apply_text_patch_part(&next_code.js, args, "appendJs") {
                    Ok(j) => next_code.js = j,
                    Err(err) => return McpToolResult::err(err),
                }
            } else {
                return McpToolResult::err("Provide 'js', 'appendJs', or 'replace' for patch_js.");
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP JS edit",
                auth_check.as_ref(),
                json!({}),
            )
            .await
        }
        "add_layer" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let page = match project.page(page_id) {
                Ok(p) => p,
                Err(_) => return McpToolResult::err("Page does not exist."),
            };
            let shared_code = match page.size(size_id).and_then(|s| s.code()) {
                Some(c) => c,
                None => return McpToolResult::err("Layout has no page code."),
            };
            let current_code = shared_code.as_ref().clone();
            let parent_id = match parse_uuid_arg(args, "parentId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Some(pid) = parent_id {
                let index = match shared_code.layer_index() {
                    Ok(i) => i,
                    Err(err) => return McpToolResult::err(err.to_string()),
                };
                if index.get(pid).is_none() {
                    return McpToolResult::err(format!("Parent layer {pid} does not exist."));
                }
                if index.locked_by_ancestry(pid) {
                    return McpToolResult::err("Cannot add a child inside a locked layer.");
                }
            }
            let src_value = if let Ok(Some(pic_id)) = parse_uuid_arg(args, "pictureId") {
                match resolve_picture_asset_path(&project, pic_id) {
                    Ok(p) => Some(p),
                    Err(err) => return McpToolResult::err(err),
                }
            } else {
                args["src"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
            };
            let tag = args["tag"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if src_value.is_some() {
                        "img"
                    } else if args["href"].is_string() {
                        "a"
                    } else if args["text"].is_string() {
                        "p"
                    } else {
                        "div"
                    }
                });
            let text = args["text"].as_str().unwrap_or_default();
            let rect = Rect {
                x: args["x"].as_f64().unwrap_or(40.0),
                y: args["y"].as_f64().unwrap_or(40.0),
                width: args["width"].as_f64().unwrap_or(200.0).max(1.0),
                height: args["height"].as_f64().unwrap_or(80.0).max(1.0),
            };
            let element_id = Uuid::new_v4();
            let element_id_str = element_id.to_string();
            let parent_str = parent_id.map(|id| id.to_string());
            let mut next_code = current_code.clone();
            if let Err(err) = desegnos_core::insert_code_element(
                &mut next_code,
                page.output,
                parent_str.as_deref(),
                &element_id_str,
                tag,
                text,
                rect,
            ) {
                return McpToolResult::err(err.to_string());
            }
            if let Some(name) = args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                match set_element_attr_in_html(&next_code.html, element_id, "data-d-name", name) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(src) = src_value {
                match set_element_attr_in_html(&next_code.html, element_id, "src", &src) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(href) = args["href"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                match set_element_attr_in_html(&next_code.html, element_id, "href", href) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            let freeform = args["freeform"]
                .as_bool()
                .unwrap_or_else(|| args["x"].is_number() || args["y"].is_number());
            let mut decls = if freeform {
                desegnos_core::layout_mode_switch_patch(desegnos_core::CodeLayoutMode::Freeform, rect)
            } else {
                let mut d = BTreeMap::new();
                if args["width"].is_number() {
                    d.insert("width".into(), Some(format!("{}px", rect.width)));
                }
                if args["height"].is_number() {
                    d.insert("height".into(), Some(format!("{}px", rect.height)));
                }
                d
            };
            decls.extend(collect_layer_css_declarations(args));
            if !decls.is_empty() {
                next_code.css =
                    desegnos_core::patch_managed_css(&next_code.css, &element_id_str, None, &decls);
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP add layer",
                auth_check.as_ref(),
                json!({ "elementId": element_id }),
            )
            .await
        }
        "update_layer" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let element_id = match parse_uuid_arg(args, "elementId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'elementId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let shared_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c,
                None => return McpToolResult::err("Layout has no page code."),
            };
            let current_code = shared_code.as_ref().clone();
            let index = match shared_code.layer_index() {
                Ok(i) => i,
                Err(err) => return McpToolResult::err(err.to_string()),
            };
            if index.get(element_id).is_none() {
                return McpToolResult::err(format!("Layer {element_id} does not exist in this layout."));
            }
            if index.locked_by_ancestry(element_id) {
                return McpToolResult::err("Layer is locked and cannot be modified.");
            }
            let mut next_code = current_code.clone();
            if let Some(new_text) = args["text"].as_str() {
                let expected = desegnos_core::rich_inline_source(&next_code.html, element_id)
                    .ok_or_else(|| "This layer's text cannot be updated directly; use patch_html.".to_owned());
                match expected.and_then(|cur| {
                    desegnos_core::patch_rich_inline_html(
                        &next_code,
                        element_id,
                        &cur,
                        &escape_html_text(new_text),
                    )
                    .map_err(|e| e.to_string())
                }) {
                    Ok(updated) => next_code = updated,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(name) = args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                match set_element_attr_in_html(&next_code.html, element_id, "data-d-name", name) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            let src_value = if let Ok(Some(pic_id)) = parse_uuid_arg(args, "pictureId") {
                match resolve_picture_asset_path(&project, pic_id) {
                    Ok(p) => Some(p),
                    Err(err) => return McpToolResult::err(err),
                }
            } else {
                args["src"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
            };
            if let Some(src) = src_value {
                match set_element_attr_in_html(&next_code.html, element_id, "src", &src) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            if let Some(href) = args["href"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                match set_element_attr_in_html(&next_code.html, element_id, "href", href) {
                    Ok(h) => next_code.html = h,
                    Err(err) => return McpToolResult::err(err),
                }
            }
            let mut decls = collect_layer_css_declarations(args);
            if let Some(x) = args["x"].as_f64() {
                decls.insert("left".into(), Some(format!("{x}px")));
            }
            if let Some(y) = args["y"].as_f64() {
                decls.insert("top".into(), Some(format!("{y}px")));
            }
            if let Some(w) = args["width"].as_f64() {
                decls.insert("width".into(), Some(format!("{w}px")));
            }
            if let Some(h) = args["height"].as_f64() {
                decls.insert("height".into(), Some(format!("{h}px")));
            }
            if !decls.is_empty() {
                next_code.css = desegnos_core::patch_managed_css(
                    &next_code.css,
                    &element_id.to_string(),
                    None,
                    &decls,
                );
            }
            commit_mcp_code_change(
                app,
                &project,
                page_id,
                size_id,
                &current_code,
                next_code,
                "MCP update layer",
                auth_check.as_ref(),
                json!({ "elementId": element_id }),
            )
            .await
        }
        "remove_layer" => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let element_id = match parse_uuid_arg(args, "elementId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'elementId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            let (page_id, size_id) = match resolve_layout_ids(&project, args, None) {
                Ok(ids) => ids,
                Err(err) => return McpToolResult::err(err),
            };
            let current_code = match project
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.code())
            {
                Some(c) => c,
                None => return McpToolResult::err("Layout has no page code."),
            };
            let index = match current_code.layer_index() {
                Ok(i) => i,
                Err(err) => return McpToolResult::err(err.to_string()),
            };
            if index.get(element_id).is_none() {
                return McpToolResult::err(format!("Layer {element_id} does not exist in this layout."));
            }
            if index.locked_by_ancestry(element_id) {
                return McpToolResult::err("Layer is locked and cannot be removed.");
            }
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit_res = ws_state.locked().commit_mcp_mutation(
                "MCP remove layer",
                auth_check.as_ref(),
                |curr| {
                    let updated = curr
                        .apply(
                            curr.revision,
                            Command::RemoveDocumentLayers {
                                page_id,
                                size_id,
                                ids: vec![element_id],
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    Ok((
                        updated,
                        json!({
                            "ok": true,
                            "changed": true,
                            "pageId": page_id,
                            "sizeId": size_id,
                            "removedElementId": element_id,
                        }),
                    ))
                },
            );
            match commit_res {
                Ok((rev, pid, mut payload)) => {
                    payload["revision"] = json!(rev);
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(payload)
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "undo" => {
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match ws_state.locked().undo_mcp(auth_check.as_ref()) {
                Ok((rev, pid)) => {
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(json!({ "ok": true, "revision": rev }))
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "redo" => {
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match ws_state.locked().redo_mcp(auth_check.as_ref()) {
                Ok((rev, pid)) => {
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(json!({ "ok": true, "revision": rev }))
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "prepare_preview" => {
            if let Err(err) = check_mcp_auth(auth_check.as_ref()) {
                return McpToolResult::err(err);
            }
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let supplied_ids = args["pageIds"].as_array().map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s.trim()).ok()))
                    .collect::<Vec<_>>()
            });
            let page_ids = match supplied_ids {
                Some(ids) if ids.len() == 1 => Some(ids),
                Some(ids)
                    if ids.len() > 1
                        && ids
                            .iter()
                            .all(|id| project.page(*id).is_ok_and(|p| p.output.needs_ai())) =>
                {
                    // Multi-page Website preview automatically includes all linked website pages
                    // from a single starting boundary via `desegnos_core::preview_page_ids`.
                    Some(vec![ids[0]])
                }
                Some(ids) if !ids.is_empty() => Some(ids),
                _ => project
                    .page(project.home_page_id)
                    .ok()
                    .filter(|p| p.output.needs_ai() && p.included)
                    .or_else(|| project.pages.iter().find(|p| p.output.needs_ai() && p.included))
                    .or_else(|| project.page(project.home_page_id).ok())
                    .or_else(|| project.pages.first())
                    .map(|p| vec![p.id]),
            };
            let res = crate::export::prepare_export(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                app.state::<Mutex<crate::ai_settings::AiSettingsStore>>(),
                app.state::<crate::chatgpt::ChatgptState>(),
                app.state::<Mutex<crate::export::ExportService>>(),
                app.state::<Mutex<crate::local_site::LocalSite>>(),
                project.id,
                project.revision,
                None,
                page_ids,
                true,
                Some(false),
                Some(false),
                None,
                Some(true),
            )
            .await;
            match res {
                Ok(view) => {
                    let rev_after = snapshot_project().ok().map(|p| p.revision);
                    if rev_after.is_some_and(|r| r != project.revision) {
                        crate::mcp_parity_workflow::sync_workspace_ui(
                            app,
                            auth_check.as_ref(),
                            false,
                        )
                        .await;
                    }
                    McpToolResult::ok_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({ "ok": true })),
                    )
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "export_project" => {
            if let Err(err) = check_mcp_auth(auth_check.as_ref()) {
                return McpToolResult::err(err);
            }
            if args["pageIds"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty())
            {
                return McpToolResult::err(
                    "export_project exports every included page. Use update_page(pageId, included: false) to exclude pages.",
                );
            }
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let destination = match args["destination"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(d) => d.to_owned(),
                None => return McpToolResult::err("'destination' folder path is required."),
            };
            let res = crate::export::prepare_export(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                app.state::<Mutex<crate::ai_settings::AiSettingsStore>>(),
                app.state::<crate::chatgpt::ChatgptState>(),
                app.state::<Mutex<crate::export::ExportService>>(),
                app.state::<Mutex<crate::local_site::LocalSite>>(),
                project.id,
                project.revision,
                Some(destination),
                None,
                false,
                Some(false),
                Some(false),
                args["pdfMode"].as_str().map(str::to_owned),
                args["includePresenterNotes"].as_bool(),
            )
            .await;
            match res {
                Ok(view) => {
                    crate::mcp_parity_workflow::sync_workspace_ui(
                        app,
                        auth_check.as_ref(),
                        false,
                    )
                    .await;
                    McpToolResult::ok_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({ "ok": true })),
                    )
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        _ => {
            let project = match snapshot_project() {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            if let Err(err) = ensure_no_active_inline_run(app, project.id) {
                return McpToolResult::err(err);
            }
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let label = format!("MCP {name}");
            let commit_res = ws_state.locked().commit_mcp_mutation(
                &label,
                auth_check.as_ref(),
                |curr| {
                    let (ops, payload) =
                        build_shared_mutation(curr, ToolScope::Mcp, None, name, args)?;
                    let mut next = curr.clone();
                    for op in ops {
                        match op {
                            DocOp::ApplyCommand { command } => {
                                next = next
                                    .apply(next.revision, command)
                                    .map_err(|e| e.to_string())?;
                            }
                            DocOp::ImportPicture { id, picture } => {
                                if !next.pictures.contains_key(&id) {
                                    next.pictures.insert(id, picture);
                                    next.staged_picture_ids.insert(id);
                                }
                            }
                            _ => {}
                        }
                    }
                    Ok((next, payload))
                },
            );
            match commit_res {
                Ok((rev, pid, mut payload)) => {
                    payload["revision"] = json!(rev);
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(payload)
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
    }
}

pub(crate) fn list_mcp_resources(app: &AppHandle) -> Vec<Value> {
    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
    let ws = ws_state.locked();
    let Ok(project) = ws.project() else {
        return Vec::new();
    };
    let mut resources = vec![
        json!({
            "uri": "desegnos://project/overview",
            "name": "Project Overview",
            "description": "Pages, responsive layouts, styles, and asset counts for the open project.",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "desegnos://project/styles",
            "name": "Project Styles & Tokens",
            "description": "Colour styles, text styles, and light/dark design tokens.",
            "mimeType": "application/json",
        }),
    ];
    for page in &project.pages {
        for size in &page.sizes {
            for (part, mime) in [
                ("html", "text/html"),
                ("css", "text/css"),
                ("js", "text/javascript"),
            ] {
                resources.push(json!({
                    "uri": format!("desegnos://page/{}/layout/{}/{part}", page.id, size.id),
                    "name": format!("{} ({}) {}", page.name, size.label, part.to_ascii_uppercase()),
                    "mimeType": mime,
                }));
            }
        }
    }
    resources
}

pub(crate) fn read_mcp_resource(app: &AppHandle, uri: &str) -> Result<(String, String), String> {
    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
    let ws = ws_state.locked();
    let project = ws.project().map_err(|e| e.to_string())?;
    if uri == "desegnos://project/overview" {
        let txt = serde_json::to_string_pretty(&project_overview_json(project))
            .map_err(|e| e.to_string())?;
        return Ok(("application/json".into(), txt));
    }
    if uri == "desegnos://project/styles" {
        let txt = serde_json::to_string_pretty(&project.styles).map_err(|e| e.to_string())?;
        return Ok(("application/json".into(), txt));
    }
    if let Some(rest) = uri.strip_prefix("desegnos://page/") {
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() == 4 && parts[1] == "layout" {
            let page_id = Uuid::parse_str(parts[0]).map_err(|_| "Invalid page UUID in URI.")?;
            let size_id = Uuid::parse_str(parts[2]).map_err(|_| "Invalid layout UUID in URI.")?;
            let code = project
                .page(page_id)
                .map_err(|_| "Page not found.")?
                .size(size_id)
                .ok_or("Layout not found.")?
                .code()
                .ok_or("Layout has no page code.")?;
            return match parts[3] {
                "html" => Ok(("text/html".into(), code.html.clone())),
                "css" => Ok(("text/css".into(), code.css.clone())),
                "js" => Ok(("text/javascript".into(), code.js.clone())),
                _ => Err("Unknown code part in resource URI.".into()),
            };
        }
    }
    Err(format!("Unknown MCP resource URI: {uri}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des364_permission_scopes_gate_pages_layouts_and_tokens() {
        let el_tools: Vec<String> = inline_extra_tool_definitions(GenerationMode::Element)
            .into_iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let page_tools: Vec<String> = inline_extra_tool_definitions(GenerationMode::Page)
            .into_iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        let global_tools: Vec<String> = inline_extra_tool_definitions(GenerationMode::Global)
            .into_iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        assert!(el_tools.contains(&"get_project_overview".into()));
        assert!(el_tools.contains(&"import_asset".into()));
        assert!(!el_tools.contains(&"create_page".into()));
        assert!(!el_tools.contains(&"add_layout".into()));

        assert!(page_tools.contains(&"add_layout".into()));
        assert!(page_tools.contains(&"reorder_layers".into()));
        assert!(!page_tools.contains(&"create_page".into()));
        assert!(!page_tools.contains(&"upsert_colour_style".into()));

        assert!(global_tools.contains(&"create_page".into()));
        assert!(global_tools.contains(&"duplicate_page".into()));
        assert!(global_tools.contains(&"delete_page".into()));
        assert!(global_tools.contains(&"upsert_colour_style".into()));
        assert!(global_tools.contains(&"update_design_tokens".into()));
        assert!(!global_tools.contains(&"export_project".into()));

        let mut project = Project::new(
            "DES-364 Scope".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Dark,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let mut ops = Vec::new();
        let (err_str, changed) = execute_shared_inline_tool(
            &mut project,
            &mut ops,
            GenerationMode::Element,
            (page_id, size_id),
            "create_page",
            &json!({ "name": "Pricing" }),
        );
        assert!(!changed);
        assert!(err_str.contains("not allowed"));
        assert_eq!(project.pages.len(), 1);

        let (ok_str, changed) = execute_shared_inline_tool(
            &mut project,
            &mut ops,
            GenerationMode::Global,
            (page_id, size_id),
            "create_page",
            &json!({
                "name": "Pricing",
                "html": "<div class=\"pricing-card\" data-d=\"11111111-1111-4111-8111-111111111111\">Pro</div>",
                "css": ".pricing-card { color: #ffffff; }"
            }),
        );
        assert!(changed, "create_page in Global mode must succeed: {ok_str}");
        assert_eq!(project.pages.len(), 2);
        assert_eq!(project.pages[1].name, "Pricing");
        assert_eq!(project.pages[1].path, "/pricing");
        assert!(project.pages[1].sizes[0].x >= 1560.0);

        let pricing_id = project.pages[1].id;
        let (dup_str, dup_changed) = execute_shared_inline_tool(
            &mut project,
            &mut ops,
            GenerationMode::Global,
            (page_id, size_id),
            "duplicate_page",
            &json!({ "sourcePageId": pricing_id, "name": "Pricing Copy" }),
        );
        assert!(dup_changed, "duplicate_page must succeed: {dup_str}");
        assert_eq!(project.pages.len(), 3);

        let (layout_str, layout_changed) = execute_shared_inline_tool(
            &mut project,
            &mut ops,
            GenerationMode::Page,
            (page_id, size_id),
            "add_layout",
            &json!({ "label": "Phone", "width": 390, "height": 844 }),
        );
        assert!(layout_changed, "add_layout on active page must succeed: {layout_str}");
        assert_eq!(project.pages[0].sizes.len(), 2);

        let (style_str, style_changed) = execute_shared_inline_tool(
            &mut project,
            &mut ops,
            GenerationMode::Global,
            (page_id, size_id),
            "upsert_colour_style",
            &json!({ "name": "Brand", "value": "#3b82f6", "darkValue": "#60a5fa" }),
        );
        assert!(style_changed, "upsert_colour_style must succeed: {style_str}");
        assert_eq!(project.styles.colours.len(), 1);
    }

    #[test]
    fn des364_mcp_asset_import_export_and_first_class_layer_tools() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("desegnos-des364-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let app = AppHandle::new();
            let (tx, _rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));
            app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
            let project = Project::new(
                "DES-364 Assets".into(),
                desegnos_core::Viewport { width: 1440, height: 900 },
                desegnos_core::Appearance::Dark,
            )
            .unwrap();
            let project_path = dir.join("des364-assets.desegnos");
            let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
            drop(db);
            let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
            app.manage(Mutex::new(ws));
            app.manage(Mutex::new(crate::inline_edit::InlineEditState::default()));
            let switch_guard = crate::ai_job::SwitchGuard::default();
            app.manage(Mutex::new(
                crate::ai_settings::AiSettingsStore::initialize(&dir, switch_guard.clone()).unwrap(),
            ));
            app.manage(crate::chatgpt::ChatgptState::initialize(dir.clone()));
            app.manage(Mutex::new(crate::export::ExportService::initialize(
                &dir,
                switch_guard,
            )));
            app.manage(Mutex::new(crate::local_site::LocalSite::default()));
            crate::workspace::open_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                Some(project_path.clone()),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("open_project failed: {}", e.message));

            let tool_names: Vec<String> = mcp_tool_definitions()
                .into_iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect();
            for required in [
                "patch_html",
                "patch_css",
                "patch_js",
                "add_layer",
                "update_layer",
                "remove_layer",
            ] {
                assert!(
                    tool_names.iter().any(|n| n == required),
                    "missing required MCP tool {required}"
                );
            }

            let mut png_bytes = Vec::new();
            image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 220, 255]))
                .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
                .unwrap();
            let data_uri = format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png_bytes)
            );
            let png_file = dir.join("input-logo.png");
            std::fs::write(&png_file, &png_bytes).unwrap();

            let bad_import = execute_mcp_tool(
                &app,
                "import_asset",
                &json!({ "dataUri": "data:image/png;base64,bm90LWEtcG5n" }),
                None,
            )
            .await;
            assert!(bad_import.is_error);

            let rev_before_import = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            let imported = execute_mcp_tool(
                &app,
                "import_asset",
                &json!({ "dataUri": data_uri }),
                None,
            )
            .await;
            assert!(!imported.is_error, "import_asset failed: {}", imported.text);
            let imp_json: Value = serde_json::from_str(&imported.text).unwrap();
            assert_eq!(imp_json["changed"], json!(true));
            assert_eq!(imp_json["staged"], json!(true));
            let rev_after_import = imp_json["revision"].as_u64().unwrap();
            assert!(rev_after_import > rev_before_import);
            let asset_path = imp_json["path"].as_str().unwrap().to_owned();
            let asset_id = imp_json["id"].as_str().unwrap().to_owned();
            assert!(asset_path.starts_with("assets/"));
            assert!(asset_path.ends_with(".png"));
            assert_eq!(asset_path.len(), "assets/".len() + 32 + ".png".len());

            let dup_import = execute_mcp_tool(
                &app,
                "import_asset",
                &json!({ "filePath": png_file.display().to_string() }),
                None,
            )
            .await;
            assert!(!dup_import.is_error);
            let dup_json: Value = serde_json::from_str(&dup_import.text).unwrap();
            assert_eq!(dup_json["changed"], json!(false));
            assert_eq!(dup_json["id"], json!(asset_id));
            assert_eq!(dup_json["revision"], json!(rev_after_import));

            let undo_import = execute_mcp_tool(&app, "undo", &json!({}), None).await;
            assert!(!undo_import.is_error);
            let after_undo_import: Value =
                serde_json::from_str(&execute_mcp_tool(&app, "list_assets", &json!({}), None).await.text)
                    .unwrap();
            assert!(after_undo_import["assets"].as_array().unwrap().is_empty());

            let redo_import = execute_mcp_tool(&app, "redo", &json!({}), None).await;
            assert!(!redo_import.is_error);

            crate::workspace::save_project_checked(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                false,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("save_project_checked failed: {}", e.message));
            crate::workspace::close_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                false,
            )
            .unwrap_or_else(|e| panic!("close_project failed: {}", e.message));
            crate::workspace::open_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                Some(project_path),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("reopen project failed: {}", e.message));

            let listed_before = execute_mcp_tool(&app, "list_assets", &json!({}), None).await;
            assert!(!listed_before.is_error);
            let listed_before_json: Value = serde_json::from_str(&listed_before.text).unwrap();
            assert_eq!(listed_before_json["assets"].as_array().unwrap().len(), 1);
            assert_eq!(listed_before_json["assets"][0]["path"], json!(asset_path));
            assert_eq!(listed_before_json["assets"][0]["referenced"], json!(false));

            let absent = execute_mcp_tool(
                &app,
                "patch_html",
                &json!({
                    "html": "<!doctype html><html><body><main><img data-d=\"11111111-1111-4111-8111-111111111111\" src=\"assets/00000000000040008000000000000001.png\"></main></body></html>"
                }),
                None,
            )
            .await;
            assert!(absent.is_error, "absent image reference must refuse atomically");

            let added = execute_mcp_tool(
                &app,
                "add_layer",
                &json!({
                    "tag": "img",
                    "name": "Hero Logo",
                    "pictureId": asset_id,
                    "x": 20,
                    "y": 30,
                    "width": 64,
                    "height": 64
                }),
                None,
            )
            .await;
            assert!(!added.is_error, "add_layer failed: {}", added.text);
            let added_json: Value = serde_json::from_str(&added.text).unwrap();
            let layer_id = added_json["elementId"].as_str().unwrap().to_owned();

            let listed_after = execute_mcp_tool(&app, "list_assets", &json!({}), None).await;
            let listed_after_json: Value = serde_json::from_str(&listed_after.text).unwrap();
            assert_eq!(listed_after_json["assets"].as_array().unwrap().len(), 1);
            assert_eq!(listed_after_json["assets"][0]["referenced"], json!(true));

            let updated = execute_mcp_tool(
                &app,
                "update_layer",
                &json!({ "elementId": layer_id, "name": "Hero Brand", "opacity": 0.85 }),
                None,
            )
            .await;
            assert!(!updated.is_error, "update_layer failed: {}", updated.text);

            let css_patched = execute_mcp_tool(
                &app,
                "patch_css",
                &json!({ "appendCss": ".hero-note { color: #e2e8f0; }" }),
                None,
            )
            .await;
            assert!(!css_patched.is_error, "patch_css failed: {}", css_patched.text);

            let js_patched = execute_mcp_tool(
                &app,
                "patch_js",
                &json!({ "appendJs": "console.log('ready');" }),
                None,
            )
            .await;
            assert!(!js_patched.is_error, "patch_js failed: {}", js_patched.text);

            let export_dir = dir.join("exported");
            std::fs::create_dir_all(&export_dir).unwrap();
            let exported = execute_mcp_tool(
                &app,
                "export_project",
                &json!({ "destination": export_dir.display().to_string() }),
                None,
            )
            .await;
            assert!(!exported.is_error, "export_project failed: {}", exported.text);
            let exported_json: Value = serde_json::from_str(&exported.text).unwrap();
            let output_root = std::path::PathBuf::from(
                exported_json["result"]["path"]
                    .as_str()
                    .expect("export result.path"),
            );
            let exported_asset = output_root.join(&asset_path);
            assert!(
                exported_asset.exists(),
                "exported site must include {} (export reply: {})",
                exported_asset.display(),
                exported.text
            );
            assert_eq!(std::fs::read(&exported_asset).unwrap(), png_bytes);

            let removed = execute_mcp_tool(
                &app,
                "remove_layer",
                &json!({ "elementId": layer_id }),
                None,
            )
            .await;
            assert!(!removed.is_error, "remove_layer failed: {}", removed.text);
            let listed_pruned = execute_mcp_tool(&app, "list_assets", &json!({}), None).await;
            let listed_pruned_json: Value = serde_json::from_str(&listed_pruned.text).unwrap();
            assert!(
                listed_pruned_json["assets"].as_array().unwrap().is_empty(),
                "removing last referencing layer must prune unreferenced picture"
            );

            let undo_res = execute_mcp_tool(&app, "undo", &json!({}), None).await;
            assert!(!undo_res.is_error);
            let listed_restored = execute_mcp_tool(&app, "list_assets", &json!({}), None).await;
            let listed_restored_json: Value = serde_json::from_str(&listed_restored.text).unwrap();
            assert_eq!(listed_restored_json["assets"].as_array().unwrap().len(), 1);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des400_authenticated_http_patch_code_landing_page_repro_wall_time_locks_concurrent_edit_and_two_page_export() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("desegnos-des400-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let app = AppHandle::new();
            let (tx, _rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));
            app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));

            // 1. Exact DES-400 Repro Setup: New Website, Desktop 1440x2600 (Dark appearance to verify actual appearance parity!).
            let project = Project::new(
                "DES-400 Multi-Section Site".into(),
                desegnos_core::Viewport { width: 1440, height: 2600 },
                desegnos_core::Appearance::Dark,
            )
            .unwrap();
            let home_id = project.home_page_id;
            let desktop_id = project.pages[0].base_size_id();
            let project_path = dir.join("des400-site.desegnos");
            let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
            drop(db);

            let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
            let switch_guard = ws.switch_guard.clone();
            let settings =
                crate::ai_settings::AiSettingsStore::initialize(&dir, switch_guard.clone()).unwrap();
            app.manage(Mutex::new(ws));
            app.manage(Mutex::new(crate::identity::IdentityService::initialize(
                &dir,
                switch_guard.clone(),
            )));
            app.manage(Mutex::new(crate::website_import::WebsiteImportState::default()));
            app.manage(Mutex::new(crate::export::ExportService::initialize(
                &dir,
                switch_guard,
            )));
            app.manage(Mutex::new(crate::local_site::LocalSite::default()));
            app.manage(crate::chatgpt::ChatgptState::initialize(
                settings.chatgpt_directory(),
            ));
            app.manage(Mutex::new(settings));
            app.manage(Mutex::new(crate::inline_edit::InlineEditState::default()));
            app.manage(crate::mcp_ui_bridge::McpUiBridge::default());
            app.manage(Mutex::new(
                crate::mcp_parity_structure::McpClipboardState::default(),
            ));
            app.manage(Mutex::new(
                crate::mcp_server::McpServerState::initialize(&app, dir.clone()),
            ));

            crate::workspace::open_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                Some(project_path.clone()),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("open_project failed: {}", e.message));

            let (mcp_url, mcp_token) = {
                let st = app.state::<Mutex<crate::mcp_server::McpServerState>>();
                let view = st.locked().view();
                (view.url.unwrap(), view.token.unwrap())
            };
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap();

            let init_resp: Value = client
                .post(&mcp_url)
                .header("Authorization", format!("Bearer {mcp_token}"))
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "des400-test", "version": "1.0" } }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert!(init_resp["result"].is_object(), "MCP initialize failed: {init_resp}");

            let call_http_tool = |id: u64, name: &'static str, arguments: Value| {
                let client = client.clone();
                let url = mcp_url.clone();
                let tok = mcp_token.clone();
                async move {
                    let body: Value = client
                        .post(&url)
                        .header("Authorization", format!("Bearer {tok}"))
                        .json(&json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "method": "tools/call",
                            "params": { "name": name, "arguments": arguments }
                        }))
                        .send()
                        .await
                        .expect("HTTP MCP request must complete within bounded timeout")
                        .json()
                        .await
                        .expect("valid JSON-RPC response");
                    let is_err = body["result"]["isError"].as_bool().unwrap_or(false)
                        || body.get("error").is_some();
                    let text = body["result"]["content"][0]["text"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    (is_err, text, body)
                }
            };

            // Insert native text + native Select, import local PNG, and add second page + Phone layout.
            let (err_txt, txt_out, _) = call_http_tool(
                2,
                "create_and_transform",
                json!({
                    "action": "insert_element",
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "kind": "text",
                    "text": "Native eyebrow note",
                    "x": 48.0,
                    "y": 24.0,
                    "width": 220.0,
                    "height": 32.0
                }),
            )
            .await;
            assert!(!err_txt, "{txt_out}");

            let (err_sel, sel_out, _) = call_http_tool(
                3,
                "create_and_transform",
                json!({
                    "action": "insert_element",
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "kind": "select",
                    "options": ["Starter Tier", "Studio Tier", "Enterprise Tier"],
                    "x": 1160.0,
                    "y": 24.0,
                    "width": 220.0,
                    "height": 40.0
                }),
            )
            .await;
            assert!(!err_sel, "{sel_out}");

            let mut png_bytes = Vec::new();
            image::RgbaImage::from_pixel(32, 24, image::Rgba([56, 189, 248, 255]))
                .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
                .unwrap();
            let png_uri = format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png_bytes)
            );
            let (err_imp, imp_out, _) =
                call_http_tool(4, "import_asset", json!({ "dataUri": png_uri })).await;
            assert!(!err_imp, "{imp_out}");
            let asset_path = serde_json::from_str::<Value>(&imp_out).unwrap()["path"]
                .as_str()
                .unwrap()
                .to_owned();

            let (err_about, about_out, _) = call_http_tool(
                5,
                "create_page",
                json!({ "name": "About", "path": "/about", "width": 1440, "height": 1200 }),
            )
            .await;
            assert!(!err_about, "{about_out}");
            let (err_phone, phone_out, _) = call_http_tool(
                6,
                "add_layout",
                json!({ "pageId": home_id, "label": "Phone", "width": 390, "height": 844 }),
            )
            .await;
            assert!(!err_phone, "{phone_out}");

            // 2. Exact DES-400 Multi-Section Landing Page patch_code (~42 selectable hooks including native controls,
            //    hash & cross-page nav links, 100vh hero + decorative span + local PNG + CTA button, 3-column card grid
            //    with shared classes, inline styles, gradient backgrounds, :hover/:focus-visible/:active, @media, visit section & footer).
            let landing_markup = format!(
                r##"<header class="site-header">
  <div class="brand-lockup"><span class="brand-dot"></span><span class="brand-title">Atelier North</span></div>
  <nav class="site-nav">
    <a class="nav-link" href="#features">Features</a>
    <a class="nav-link" href="#visit">Visit</a>
    <a class="nav-link" href="/about">About</a>
    <a class="nav-link" href="#footer">Contact</a>
  </nav>
</header>
<section class="hero-section">
  <div class="hero-badge-row"><span class="hero-line" style="opacity: 0.85"></span><span class="hero-kicker">2027 COLLECTION</span></div>
  <h1 class="hero-heading">Precision tools for tactile web composition</h1>
  <p class="hero-lead">Design visually on canvas and ship clean semantic HTML and CSS without friction.</p>
  <div class="hero-actions">
    <button type="button" class="hero-cta">Explore Studio</button>
    <a class="hero-secondary" href="#visit">Book a walkthrough</a>
  </div>
  <div class="hero-visual"><img class="hero-image" src="{asset_path}" alt="Studio preview"></div>
</section>
<section id="features" class="cards-section">
  <h2 class="section-heading">Built for real creative workflows</h2>
  <div class="cards-grid">
    <article class="feature-card" style="opacity: 0.96">
      <span class="card-pill">01</span>
      <h3 class="card-title">Live Chromium Truth</h3>
      <p class="card-copy">Every box, grid track, and font metric comes straight from the browser engine.</p>
      <a class="card-link" href="#visit">Learn more</a>
    </article>
    <article class="feature-card" style="border-radius: 20px">
      <span class="card-pill">02</span>
      <h3 class="card-title">Clean Authored CSS</h3>
      <p class="card-copy">Shared tokens and readable classes stay human-editable in the Code drawer.</p>
      <a class="card-link" href="/about">Read architecture</a>
    </article>
    <article class="feature-card">
      <span class="card-pill">03</span>
      <h3 class="card-title">Instant Static Export</h3>
      <p class="card-copy">Publish zero-runtime HTML, CSS, and optimized assets anywhere in one click.</p>
      <a class="card-link" href="#footer">See export</a>
    </article>
  </div>
</section>
<section id="visit" class="visit-section">
  <div class="visit-card">
    <h2 class="visit-title">Visit the studio</h2>
    <p class="visit-address">420 Harbor Way, Suite 300 — Open Tuesday through Saturday</p>
  </div>
</section>
<footer id="footer" class="site-footer">
  <span class="footer-copy">© 2027 Atelier North</span>
  <div class="footer-links">
    <a class="footer-link" href="#features">Features</a>
    <a class="footer-link" href="/about">About</a>
    <a class="footer-link" href="#visit">Visit</a>
  </div>
</footer>
</main>"##
            );
            let landing_css = r##"
.site-header { display: flex; align-items: center; justify-content: space-between; padding: 24px 64px; background-color: #0b1120; }
.brand-lockup { display: flex; align-items: center; gap: 12px; color: #f8fafc; font-weight: 700; }
.brand-dot { display: inline-block; width: 10px; height: 10px; border-radius: 999px; background-color: #38bdf8; }
.site-nav { display: flex; gap: 28px; }
.nav-link { color: #cbd5e1; text-decoration: none; font-size: 15px; }
.nav-link:hover { color: #38bdf8; }
.nav-link:focus-visible { outline: 2px solid #38bdf8; outline-offset: 3px; }
.hero-section { min-height: 100vh; display: flex; flex-direction: column; justify-content: center; gap: 24px; padding: 80px 64px; background: #090d16 linear-gradient(160deg, #0f172a, #090d16); color: #f8fafc; }
.hero-badge-row { display: flex; align-items: center; gap: 12px; }
.hero-line { display: inline-block; width: 36px; height: 2px; background-color: #38bdf8; }
.hero-kicker { font-size: 12px; letter-spacing: 0.14em; color: #38bdf8; }
.hero-heading { margin: 0; font-size: 56px; line-height: 1.08; max-width: 780px; }
.hero-lead { margin: 0; font-size: 20px; line-height: 1.5; color: #94a3b8; max-width: 620px; }
.hero-actions { display: flex; align-items: center; gap: 16px; }
.hero-cta { padding: 14px 28px; border-radius: 10px; border: none; background-color: #38bdf8; color: #082f49; font-weight: 700; }
.hero-cta:active { transform: scale(0.98); }
.hero-secondary { color: #e2e8f0; text-decoration: underline; }
.hero-image { width: 320px; height: 200px; border-radius: 16px; object-fit: cover; }
.cards-section { padding: 80px 64px; background-color: #0b1120; color: #f8fafc; }
.section-heading { margin: 0 0 36px 0; font-size: 36px; }
.cards-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 24px; }
.feature-card { display: flex; flex-direction: column; gap: 14px; padding: 28px; border-radius: 16px; border: 1px solid #1e293b; background: #111827 linear-gradient(180deg, #1e293b, #0f172a); }
.feature-card:hover { border-color: #38bdf8; }
.card-pill { display: inline-block; width: 32px; padding: 4px 8px; border-radius: 999px; background-color: #1e293b; color: #38bdf8; font-size: 12px; }
.card-title { margin: 0; font-size: 22px; color: #f8fafc; }
.card-copy { margin: 0; font-size: 15px; line-height: 1.55; color: #94a3b8; }
.card-link { color: #38bdf8; text-decoration: none; font-weight: 600; }
.visit-section { padding: 72px 64px; background-color: #090d16; color: #f8fafc; }
.visit-card { padding: 40px; border-radius: 20px; background-color: #111827; border: 1px solid #1e293b; }
.visit-title { margin: 0 0 12px 0; font-size: 30px; }
.visit-address { margin: 0; color: #94a3b8; }
.site-footer { display: flex; align-items: center; justify-content: space-between; padding: 36px 64px; background-color: #050811; color: #94a3b8; }
.footer-links { display: flex; gap: 20px; }
.footer-link { color: #94a3b8; text-decoration: none; }
.footer-link:hover { color: #f8fafc; }
@media (max-width: 768px) {
  .cards-grid { grid-template-columns: 1fr; }
  .site-header, .hero-section, .cards-section, .visit-section, .site-footer { padding-left: 24px; padding-right: 24px; }
}
"##;

            let rev_before_patch = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            let t0 = std::time::Instant::now();
            let (err_patch, patch_out, _) = call_http_tool(
                7,
                "patch_code",
                json!({
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "html": {
                        "replace": {
                            "find": "</main>",
                            "replaceWith": landing_markup
                        }
                    },
                    "css": {
                        "appendCss": landing_css
                    }
                }),
            )
            .await;
            let elapsed = t0.elapsed();
            eprintln!("DES-400 landing-page patch_code wall time: {elapsed:?}");
            assert!(!err_patch, "DES-400 landing-page patch_code failed: {patch_out}");
            assert!(
                elapsed < std::time::Duration::from_secs(15),
                "DES-400 landing-page patch_code must complete promptly (< 15s), took {elapsed:?}"
            );
            let patch_json: Value = serde_json::from_str(&patch_out).unwrap();
            assert_eq!(patch_json["revision"].as_u64(), Some(rev_before_patch + 1));

            let (err_canvas, canvas_out, _) = call_http_tool(
                8,
                "get_canvas",
                json!({ "pageId": home_id, "sizeId": desktop_id }),
            )
            .await;
            assert!(!err_canvas, "{canvas_out}");
            let canvas_layers = serde_json::from_str::<Value>(&canvas_out).unwrap()["layers"]
                .as_array()
                .unwrap()
                .clone();
            assert!(
                canvas_layers.len() >= 38,
                "expected ~39+ stamped selectable layers including native controls, got {}",
                canvas_layers.len()
            );

            // 3. Large HTML/CSS patch (~24 KB, 60+ cards) also completes promptly in 1 revision step.
            let mut bulk_cards = String::from("<section class=\"archive-grid\">");
            for idx in 0..20 {
                bulk_cards.push_str(&format!(
                    "<article class=\"archive-item\"><h4 class=\"archive-title\">Release {idx}</h4><p class=\"archive-note\">Shipped responsive tokens and browser geometry.</p></article>"
                ));
            }
            bulk_cards.push_str("</section></main>");
            let bulk_css = ".archive-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 16px; padding: 48px 64px; }\n.archive-item { padding: 16px; background-color: #0f172a; border-radius: 12px; }\n.archive-title { margin: 0 0 8px 0; color: #f8fafc; }\n.archive-note { margin: 0; color: #94a3b8; font-size: 13px; }\n".repeat(12);
            let t_bulk = std::time::Instant::now();
            let (err_bulk, bulk_out, _) = call_http_tool(
                9,
                "patch_code",
                json!({
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "html": { "replace": { "find": "</main>", "replaceWith": bulk_cards } },
                    "css": { "appendCss": bulk_css }
                }),
            )
            .await;
            assert!(!err_bulk, "large patch_code failed: {bulk_out}");
            assert!(
                t_bulk.elapsed() < std::time::Duration::from_secs(15),
                "large patch_code took {:?}",
                t_bulk.elapsed()
            );

            // 4. Lock refusal: locking the hero heading refuses any patch_code that alters its visual appearance with 0 writes.
            let hero_id = canvas_layers
                .iter()
                .find(|l| l["tag"].as_str() == Some("h1"))
                .and_then(|l| l["id"].as_str())
                .expect("hero h1 layer")
                .to_owned();
            let (err_lock, lock_out, _) = call_http_tool(
                10,
                "manage_structure",
                json!({
                    "action": "set_locked",
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "elementIds": [hero_id],
                    "locked": true
                }),
            )
            .await;
            assert!(!err_lock, "{lock_out}");
            let rev_locked = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            let (err_violate, violate_out, _) = call_http_tool(
                11,
                "patch_css",
                json!({
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "appendCss": ".hero-heading { color: #ef4444 !important; font-size: 12px !important; }"
                }),
            )
            .await;
            if crate::canvas_capture::cef_worker_executable().is_some() {
                assert!(
                    err_violate,
                    "mutating a locked layer's rendered appearance via patch_css must fail closed, got: {violate_out}"
                );
                assert_eq!(
                    app.state::<Mutex<crate::workspace::Workspace>>()
                        .locked()
                        .project()
                        .unwrap()
                        .revision,
                    rev_locked,
                    "locked-layer refusal must perform 0 revision mutations"
                );
            }
            // Unlock hero_id so Undo/Redo and concurrent-edit tests proceed cleanly.
            let (err_unlock, unlock_out, _) = call_http_tool(
                12,
                "manage_structure",
                json!({
                    "action": "set_locked",
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "elementIds": [hero_id],
                    "locked": false
                }),
            )
            .await;
            assert!(!err_unlock, "{unlock_out}");

            // 5. Concurrent user edit protection: if the project revision advances after patch_code snapshots `project`
            //    and before `commit_mcp_code_change` commits, `commit_mcp_code_change` MUST refuse atomically with 0 stale overwrite!
            {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let stale_snapshot = ws_state.locked().project().unwrap().clone();
                let stale_code = stale_snapshot
                    .page(home_id)
                    .unwrap()
                    .size(desktop_id)
                    .unwrap()
                    .code()
                    .unwrap()
                    .as_ref()
                    .clone();
                // User performs a visual/code edit advancing live revision!
                let (err_user, user_out, _) = call_http_tool(
                    13,
                    "patch_css",
                    json!({
                        "pageId": home_id,
                        "sizeId": desktop_id,
                        "appendCss": "/* concurrent-user-edit-marker */\n.visit-title { letter-spacing: -0.02em; }\n"
                    }),
                )
                .await;
                assert!(!err_user, "{user_out}");
                let rev_after_user = ws_state.locked().project().unwrap().revision;

                // Late commit attempt built from `stale_snapshot` must fail closed without overwriting `concurrent-user-edit-marker`!
                let mut late_code = stale_code.clone();
                late_code.css.push_str("\n/* stale-late-agent-write */\n");
                let stale_res = commit_mcp_code_change(
                    &app,
                    &stale_snapshot,
                    home_id,
                    desktop_id,
                    &stale_code,
                    late_code,
                    "Stale MCP code edit",
                    None,
                    json!({}),
                )
                .await;
                assert!(
                    stale_res.is_error,
                    "stale commit_mcp_code_change must refuse when live project revision advanced: {}",
                    stale_res.text
                );
                let live_after = ws_state.locked().project().unwrap().clone();
                assert_eq!(live_after.revision, rev_after_user);
                let live_css = &live_after
                    .page(home_id)
                    .unwrap()
                    .size(desktop_id)
                    .unwrap()
                    .code()
                    .unwrap()
                    .css;
                assert!(live_css.contains("concurrent-user-edit-marker"));
                assert!(!live_css.contains("stale-late-agent-write"));
            }

            // 6. Undo/Redo, Save/Close/Reopen, and two-page Website Export with local PNG asset.
            let (err_undo, undo_out, _) = call_http_tool(14, "undo", json!({})).await;
            assert!(!err_undo, "{undo_out}");
            let (err_redo, redo_out, _) = call_http_tool(15, "redo", json!({})).await;
            assert!(!err_redo, "{redo_out}");

            crate::workspace::save_project_checked(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                false,
                None,
            )
            .await
            .unwrap_or_else(|e| panic!("save failed: {}", e.message));
            crate::workspace::close_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                false,
            )
            .unwrap_or_else(|e| panic!("close failed: {}", e.message));
            crate::workspace::open_project(
                app.clone(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                None,
                Some(project_path),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("reopen failed: {}", e.message));

            let export_dir = dir.join("exported-two-page");
            std::fs::create_dir_all(&export_dir).unwrap();
            let (err_exp, exp_out, _) = call_http_tool(
                16,
                "export_project",
                json!({ "destination": export_dir.to_string_lossy() }),
            )
            .await;
            assert!(!err_exp, "two-page export failed: {exp_out}");
            let exp_json: Value = serde_json::from_str(&exp_out).unwrap();
            let out_root = std::path::PathBuf::from(
                exp_json["result"]["path"]
                    .as_str()
                    .or_else(|| exp_json["outputFolder"].as_str())
                    .expect("export output root"),
            );
            assert!(out_root.join("index.html").exists());
            assert!(out_root.join("about.html").exists());
            assert!(out_root.join(&asset_path).exists());

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
