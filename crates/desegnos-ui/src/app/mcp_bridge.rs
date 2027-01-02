use super::*;

impl AppView {
    pub(super) fn handle_mcp_ui_request(
        &mut self,
        action: &str,
        args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        match action {
            "observe_editor" => Ok(self.mcp_observe_editor(&args, window)),
            "navigate_and_select" => self.mcp_navigate_and_select(&args, window, cx),
            "sync_workspace" => {
                let enter_canvas = args["enterCanvas"] == true;
                let mut view = args["workspace"].clone();
                if view.is_object() {
                    let source_name = if enter_canvas {
                        "open_project"
                    } else {
                        "get_workspace"
                    };
                    self.accept_workspace(source_name, &mut view, cx);
                    cx.notify();
                } else if enter_canvas && self.workspace["project"].is_object() {
                    self.home = false;
                    cx.notify();
                }
                Ok(json!({ "ok": true, "home": self.home }))
            }
            other => Err(format!("Unsupported UI bridge action '{other}'.")),
        }
    }

    pub(super) fn mcp_observe_editor(&self, args: &Value, window: &Window) -> Value {
        let project = self.session.project();
        let (view_width, view_height) = self.canvas_view(window);
        let selected_hits = self.selection();
        let element_ids: Vec<String> = selected_hits
            .iter()
            .map(|h| h.element.id.to_string())
            .collect();
        let target_layout = self
            .selected
            .map(|(p, _, s)| (p, s))
            .or(self.selected_boundary)
            .or(self.boundary)
            .or_else(|| {
                project
                    .pages
                    .first()
                    .and_then(|p| p.sizes.first().map(|s| (p.id, s.id)))
            });
        let selection_bounds = self.selection_bounds().map(|r| {
            json!({
                "x": r.x,
                "y": r.y,
                "width": r.width,
                "height": r.height,
            })
        });
        let any_locked = self.selection_has_locked();
        let any_locked_by_ancestry = selected_hits
            .iter()
            .any(|h| !h.editable && !h.element.locked);
        let reference_ids: Vec<String> = self
            .selected_items
            .iter()
            .filter_map(|item| match item {
                CanvasItem::Reference(id) => Some(id.to_string()),
                _ => None,
            })
            .chain(self.reference.filter(|_| self.selected_items.is_empty()).map(|id| id.to_string()))
            .collect();
        let pointer_ids: Vec<String> = self
            .selected_items
            .iter()
            .filter_map(|item| match item {
                CanvasItem::Pointer(id) => Some(id.to_string()),
                _ => None,
            })
            .chain(self.pointer.filter(|_| self.selected_items.is_empty()).map(|id| id.to_string()))
            .collect();
        let request_ids: Vec<String> = self
            .selected_items
            .iter()
            .filter_map(|item| match item {
                CanvasItem::Request(id) => Some(id.to_string()),
                _ => None,
            })
            .collect();

        let can_undo = self.workspace["canUndo"] == true && !self.native_busy;
        let can_redo = self.workspace["canRedo"] == true && !self.native_busy;
        let has_sel = !selected_hits.is_empty();
        let has_unlocked_sel = has_sel && !any_locked;
        let available_actions = json!({
            "undo": { "enabled": can_undo, "reason": if can_undo { Value::Null } else { json!("Nothing to undo or busy.") } },
            "redo": { "enabled": can_redo, "reason": if can_redo { Value::Null } else { json!("Nothing to redo or busy.") } },
            "delete": { "enabled": has_unlocked_sel || !reference_ids.is_empty() || !pointer_ids.is_empty(), "reason": if has_sel && any_locked { json!("Selection contains locked layers.") } else if !has_sel && reference_ids.is_empty() && pointer_ids.is_empty() { json!("Nothing selected.") } else { Value::Null } },
            "group": { "enabled": has_unlocked_sel, "reason": if !has_sel { json!("Select at least one layer.") } else if any_locked { json!("Selection contains locked layers.") } else { Value::Null } },
            "ungroup": { "enabled": has_unlocked_sel, "reason": if !has_sel { json!("Select a group layer.") } else if any_locked { json!("Selection contains locked layers.") } else { Value::Null } },
            "wrapInStack": { "enabled": has_unlocked_sel, "reason": if !has_sel { json!("Select at least one layer.") } else if any_locked { json!("Selection contains locked layers.") } else { Value::Null } },
            "copy": { "enabled": has_sel || self.has_copyable_items(), "reason": if has_sel || self.has_copyable_items() { Value::Null } else { json!("Nothing selected to copy.") } },
            "cut": { "enabled": has_unlocked_sel, "reason": if !has_sel { json!("Nothing selected to cut.") } else if any_locked { json!("Selection contains locked layers.") } else { Value::Null } },
            "paste": { "enabled": true, "reason": Value::Null },
            "play": { "enabled": target_layout.is_some(), "reason": if target_layout.is_some() { Value::Null } else { json!("No boundary available.") } },
            "preview": { "enabled": target_layout.is_some(), "reason": if target_layout.is_some() { Value::Null } else { json!("No boundary available.") } },
        });

        let computed_properties = if args["includeComputedProperties"] == true {
            let items: Vec<Value> = selected_hits
                .iter()
                .map(|hit| {
                    let managed = self.read_hit_managed_css(hit);
                    json!({
                        "elementId": hit.element.id,
                        "pageId": hit.page,
                        "sizeId": hit.size,
                        "name": hit.element.name,
                        "kind": super::properties::kind_label(&hit.element),
                        "locked": hit.element.locked,
                        "lockedByAncestry": !hit.editable && !hit.element.locked,
                        "hidden": !hit.element.visible,
                        "rect": {
                            "x": hit.rect.x,
                            "y": hit.rect.y,
                            "width": hit.rect.width,
                            "height": hit.rect.height,
                        },
                        "managedCss": managed,
                    })
                })
                .collect();
            json!(items)
        } else {
            Value::Null
        };

        json!({
            "home": self.home,
            "projectId": project.id,
            "projectName": project.name,
            "revision": project.revision,
            "activePageId": target_layout.map(|(p, _)| p),
            "activeSizeId": target_layout.map(|(_, s)| s),
            "tool": self.tool,
            "requestShape": self.request_shape,
            "selection": {
                "elementIds": element_ids,
                "count": self.selection_count(),
                "bounds": selection_bounds,
                "pageId": self.selected.map(|(p, _, _)| p),
                "sizeId": self.selected.map(|(_, _, s)| s),
                "referenceIds": reference_ids,
                "pointerIds": pointer_ids,
                "requestIds": request_ids,
                "locked": any_locked,
                "lockedByAncestry": any_locked_by_ancestry,
            },
            "viewport": {
                "cameraX": self.camera[0],
                "cameraY": self.camera[1],
                "zoom": self.camera[2],
                "viewWidth": view_width,
                "viewHeight": view_height,
                "minimapVisible": self.minimap_visible(window),
                "minimapPreference": self.minimap_preference,
                "showRulers": self.show_rulers,
                "showGuides": self.show_guides,
                "guidesLocked": self.guides_locked(),
                "showGrid": project.show_grid,
                "snapToGrid": project.grid_settings.snap,
                "panelsHidden": self.panels_hidden,
                "activePanel": self.panel,
                "codeOpen": self.code.open,
                "playing": self.play.is_some(),
                "presenting": self.presenting(),
                "previewOpen": self.preview_cef.is_some() || self.preview_url.is_some(),
            },
            "namedViews": project.views,
            "availableActions": available_actions,
            "computedProperties": computed_properties,
        })
    }

    fn mcp_navigate_and_select(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let action = args["action"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("'action' is required.")?;

        if self.home && !matches!(action, "open_panel" | "close_panel" | "toggle_panel") {
            return Err("Editor is currently on the Home screen with no active canvas.".into());
        }

        match action {
            "select_ids" => {
                let ids = args["elementIds"]
                    .as_array()
                    .ok_or("'elementIds' array is required for select_ids.")?;
                let filter_page = args["pageId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok());
                let filter_size = args["sizeId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok());
                let mut resolved = Vec::new();
                for raw in ids {
                    let id_str = raw
                        .as_str()
                        .ok_or("Each elementId must be a UUID string.")?;
                    let target_id = Uuid::parse_str(id_str.trim())
                        .map_err(|_| format!("Invalid elementId UUID '{id_str}'."))?;
                    let found = self
                        .hits
                        .iter()
                        .find(|h| {
                            h.element.id == target_id
                                && filter_page.is_none_or(|p| h.page == p)
                                && filter_size.is_none_or(|s| h.size == s)
                        })
                        .ok_or_else(|| format!("Layer '{target_id}' was not found in the active project."))?;
                    resolved.push((found.page, found.element.id, found.size));
                }
                self.selected_items.clear();
                self.reference = None;
                self.pointer = None;
                self.selected_boundary = None;
                self.additional_boundaries.clear();
                if let Some((first, rest)) = resolved.split_first() {
                    self.selected = Some(*first);
                    self.additional = rest.iter().copied().collect();
                    self.boundary = Some((first.0, first.2));
                } else {
                    self.selected = None;
                    self.additional.clear();
                }
                cx.notify();
            }
            "select_all" => {
                self.perform("selectAll", "", window, cx);
                cx.notify();
            }
            "select_child" => {
                let hit = self
                    .hit()
                    .ok_or("Select a layer before calling select_child.")?;
                let child = hit
                    .element
                    .children
                    .first()
                    .ok_or("Selected layer has no child layers.")?;
                self.selected = Some((hit.page, child.id, hit.size));
                self.additional.clear();
                self.selected_items.clear();
                cx.notify();
            }
            "select_parent" => {
                let hit = self
                    .hit()
                    .ok_or("Select a layer before calling select_parent.")?;
                let Some((Some(parent), _)) = self.location(hit) else {
                    return Err("Selected layer is already a top-level layer.".into());
                };
                self.selected = Some((hit.page, parent, hit.size));
                self.additional.clear();
                self.selected_items.clear();
                cx.notify();
            }
            "clear_selection" => {
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                self.reference = None;
                self.pointer = None;
                self.selected_boundary = None;
                self.additional_boundaries.clear();
                cx.notify();
            }
            "focus_layout" => {
                let project = self.session.project();
                let page_id = args["pageId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok())
                    .or_else(|| self.boundary.map(|(p, _)| p))
                    .or_else(|| project.pages.first().map(|p| p.id))
                    .ok_or("Project has no pages.")?;
                let page = project
                    .page(page_id)
                    .map_err(|_| format!("Page '{page_id}' does not exist."))?;
                let size_id = args["sizeId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s.trim()).ok())
                    .unwrap_or_else(|| page.base_size_id());
                let size = page
                    .size(size_id)
                    .ok_or_else(|| format!("Layout '{size_id}' does not exist on page '{page_id}'."))?;
                let rect = Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                };
                self.boundary = Some((page_id, size_id));
                self.selected_boundary = Some((page_id, size_id));
                self.selected = None;
                self.additional.clear();
                self.fit_rect(rect, window);
                cx.notify();
            }
            "zoom_in" => {
                self.zoom_step("zoomIn", window);
                cx.notify();
            }
            "zoom_out" => {
                self.zoom_step("zoomOut", window);
                cx.notify();
            }
            "zoom_reset" => {
                self.zoom_step("zoomReset", window);
                cx.notify();
            }
            "zoom_to" => {
                let zoom = args["zoom"]
                    .as_f64()
                    .filter(|z| z.is_finite() && *z > 0.)
                    .ok_or("'zoom' must be a positive finite number.")?;
                self.zoom_to(zoom, window);
                cx.notify();
            }
            "pan_to" => {
                let x = args["x"]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or("'x' must be a finite number.")?;
                let y = args["y"]
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or("'y' must be a finite number.")?;
                self.camera[0] = x;
                self.camera[1] = y;
                if let Some(zoom) = args["zoom"].as_f64().filter(|z| z.is_finite() && *z > 0.) {
                    self.camera[2] = zoom.clamp(0.1, 8.);
                }
                cx.notify();
            }
            "fit_all" => {
                self.fit(window);
                cx.notify();
            }
            "fit_selection" => {
                let Some(rect) = self.selection_bounds() else {
                    return Err("Nothing selected to fit.".into());
                };
                self.fit_rect(rect, window);
                cx.notify();
            }
            "go_to_view" => {
                let project = self.session.project();
                let view = if let Some(id_str) = args["viewId"].as_str() {
                    let vid = Uuid::parse_str(id_str.trim())
                        .map_err(|_| format!("Invalid viewId '{id_str}'."))?;
                    project
                        .views
                        .iter()
                        .find(|v| v.id == vid)
                        .cloned()
                        .ok_or_else(|| format!("Named view '{vid}' does not exist."))?
                } else if let Some(name) = args["name"].as_str() {
                    project
                        .views
                        .iter()
                        .find(|v| v.name.eq_ignore_ascii_case(name.trim()))
                        .cloned()
                        .ok_or_else(|| format!("Named view '{name}' does not exist."))?
                } else if let Some(idx) = args["index"].as_u64() {
                    project
                        .views
                        .get(idx as usize)
                        .cloned()
                        .ok_or_else(|| format!("Named view index {idx} out of range."))?
                } else {
                    return Err("Provide 'viewId', 'name', or 'index' for go_to_view.".into());
                };
                self.camera = [view.x, view.y, view.zoom.clamp(0.1, 8.)];
                cx.notify();
            }
            "toggle_panel" | "open_panel" | "close_panel" => {
                if action == "close_panel" {
                    if self.panel == Some("generation") {
                        self.on_close_request_history_panel();
                    }
                    self.panel = None;
                    cx.notify();
                } else {
                    let panel_name = args["panel"]
                        .as_str()
                        .map(str::trim)
                        .ok_or("'panel' name is required.")?;
                    let canonical = match panel_name {
                        "export" => "export",
                        "history" => "history",
                        "generation" | "requests" => "generation",
                        "assets" => "assets",
                        "grid" => "grid",
                        "style" | "styles" => "style",
                        "import" => "import",
                        "project" | "brief" => "project",
                        "insert" => "insert",
                        "help" => "help",
                        "find" => "find",
                        other => return Err(format!("Unsupported panel '{other}'.")),
                    };
                    if action == "toggle_panel" && self.panel == Some(canonical) {
                        if canonical == "generation" {
                            self.on_close_request_history_panel();
                        }
                        self.panel = None;
                        cx.notify();
                    } else {
                        self.show_panel(canonical, cx);
                    }
                }
            }
            "hide_panels" => {
                self.panels_hidden = args["hidden"].as_bool().unwrap_or(!self.panels_hidden);
                cx.notify();
            }
            "toggle_code" => {
                let want = args["open"].as_bool().unwrap_or(!self.code.open);
                if want != self.code.open {
                    self.toggle_code_pane(window, cx);
                }
            }
            "toggle_rulers" => {
                self.show_rulers = args["visible"].as_bool().unwrap_or(!self.show_rulers);
                cx.notify();
            }
            "toggle_guides" => {
                self.show_guides = args["visible"].as_bool().unwrap_or(!self.show_guides);
                cx.notify();
            }
            "toggle_lock_guides" => {
                let want = args["locked"].as_bool().unwrap_or(!self.guides_locked());
                if want != self.guides_locked() {
                    self.toggle_guides_locked(cx);
                }
            }
            "toggle_minimap" => {
                self.minimap_preference = match args["mode"].as_str() {
                    Some("on") => "on",
                    Some("off") => "off",
                    Some("auto") => "auto",
                    Some(other) => return Err(format!("Invalid minimap mode '{other}'.")),
                    None => {
                        if self.minimap_visible(window) {
                            "off"
                        } else {
                            "on"
                        }
                    }
                };
                cx.notify();
            }
            "set_tool" => {
                let raw = args["tool"]
                    .as_str()
                    .map(str::trim)
                    .ok_or("'tool' is required for set_tool.")?;
                match raw {
                    "select" | "selectTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("select");
                    }
                    "transform" | "transformTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.activate_artwork_tool();
                    }
                    "boundary" | "boundaryTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("boundary");
                    }
                    "request" | "requestTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("request");
                    }
                    "text" | "textTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("text");
                    }
                    "rectangle" | "rect" | "rectTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("rectangle");
                    }
                    "ellipse" | "ellipseTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("ellipse");
                    }
                    "line" | "lineTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("line");
                    }
                    "pen" | "penTool" => self.begin_pen_tool(cx),
                    "point" | "pointEditor" | "pointEditorTool" => self.begin_point_editor_tool(cx),
                    "pointer" | "pointerTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("pointer");
                    }
                    "note" | "noteTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("note");
                    }
                    "pan" | "panTool" => {
                        self.prepare_mode_or_tool_transition(cx);
                        self.set_tool("pan");
                    }
                    "eyedropper" => self.begin_shortcut_eyedropper(cx),
                    "insert" => self.show_panel("insert", cx),
                    other => return Err(format!("Unsupported tool '{other}'.")),
                }
                cx.notify();
            }
            "play" => {
                self.toggle_play(window, cx);
                cx.notify();
            }
            "preview" => {
                self.preview(window, cx);
                cx.notify();
            }
            "next_slide" => {
                self.slide(1, window, cx);
                cx.notify();
            }
            "previous_slide" => {
                self.slide(-1, window, cx);
                cx.notify();
            }
            "toggle_presenter_notes" => {
                self.toggle_presenter_notes();
                cx.notify();
            }
            "exit_presentation" => {
                if self.play.is_some() {
                    self.toggle_play(window, cx);
                }
                if self.preview_cef.is_some() || self.preview_url.is_some() {
                    self.close_preview_cef();
                    self.preview_url = None;
                }
                cx.notify();
            }
            other => return Err(format!("Unsupported navigate_and_select action '{other}'.")),
        }

        let mut out = self.mcp_observe_editor(&json!({}), window);
        out["ok"] = json!(true);
        out["action"] = json!(action);
        Ok(out)
    }
}
