use super::*;

/// Pre-gesture snapshot used to restore state cleanly when an active pointer
/// gesture is cancelled (`Escape`, window deactivation, or project tab switch).
#[derive(Clone, Copy, Debug)]
pub(super) struct GestureBaseline {
    pub(super) camera: [f64; 3],
}

/// Active image-crop modal session (non-drag mode state).
#[derive(Clone, Debug)]
pub(super) struct ImageCropSession {
    pub(super) page: Uuid,
    pub(super) size: Uuid,
    pub(super) element: Uuid,
    pub(super) orig_fx: f64,
    pub(super) orig_fy: f64,
    pub(super) fx: f64,
    pub(super) fy: f64,
    pub(super) history: super::undo_router::DraftHistory<(f64, f64)>,
    pub(super) rect: Rect,
}

#[derive(Clone, Debug)]
pub(super) struct SelectRotateOrigin {
    pub(super) page: Uuid,
    pub(super) size: Uuid,
    pub(super) id: Uuid,
    pub(super) rotation: f64,
    pub(super) next_rotation: f64,
    pub(super) flip_x: bool,
    pub(super) flip_y: bool,
    pub(super) document_quad: Option<super::scene_quad::SceneQuad>,
}

#[derive(Clone, Debug)]
pub(super) struct SelectRotateDrag {
    pub(super) source_revision: u64,
    pub(super) pivot: (f64, f64),
    pub(super) start_angle: f64,
    pub(super) angle: f64,
    pub(super) origins: Vec<SelectRotateOrigin>,
}

#[derive(Clone, Debug)]
pub(super) struct CornerRadiusDrag {
    pub(super) page: Uuid,
    pub(super) size: Uuid,
    pub(super) element: Uuid,
    pub(super) corner: super::transform::CornerRadiusHandle,
    pub(super) start: (f64, f64),
    pub(super) rect: Rect,
    pub(super) initial: desegnos_core::CornerRadii,
    pub(super) value: f64,
}

#[derive(Clone, Debug)]
pub(super) struct ImageCropDrag {
    pub(super) start: (f64, f64),
    pub(super) drag_orig_fx: f64,
    pub(super) drag_orig_fy: f64,
}

#[derive(Clone, Debug)]
pub(super) struct RequestCardDrag {
    pub(super) key: String,
    pub(super) request_element: Option<super::requests::ElementDraftKey>,
    pub(super) request_owner: Option<Uuid>,
    pub(super) anchor: Option<(f64, f64)>,
    pub(super) start: (f64, f64),
    pub(super) orig: (f64, f64),
    pub(super) bounds: (f64, f64, f64, f64),
    pub(super) prev_cached_pos: Option<Value>,
}

#[derive(Clone, Debug)]
pub(super) struct ReferenceResizeDrag {
    pub(super) item: desegnos_core::ReferenceItem,
    pub(super) hx: i8,
    pub(super) hy: i8,
}

#[derive(Clone)]
pub(super) struct DockResizeDrag {
    pub(super) axis: super::dock::Resize,
    pub(super) prev_layout: super::dock::Layout,
}

#[derive(Clone, Copy)]
pub(super) struct FloatingPanelDrag {
    pub(super) gesture: super::floating::Gesture,
    pub(super) prev_rect: Option<Rect>,
    pub(super) was_resized: bool,
}

#[derive(Clone, Debug)]
pub(super) struct VectorNodeDrag {
    pub(super) target: super::vector_draw::NodeDragTarget,
    pub(super) drag_origin: (f64, f64),
    pub(super) prev_nodes: Vec<desegnos_core::PathNode>,
    pub(super) prev_compound:Option<(usize,Vec<Vec<desegnos_core::PathNode>>)>,
    pub(super) prev_selection:super::vector_draw::PointSelection,
    pub(super) press_world:(f64,f64),
    pub(super) shift_press:bool,
    pub(super) moved:bool,
    pub(super) prev_dirty: bool,
}

#[derive(Clone, Debug)]
pub(super) struct VectorDrawHandleDrag {
    pub(super) prev_nodes: Vec<desegnos_core::PathNode>,
    pub(super) press_screen_pos: Point<Pixels>,
    pub(super) was_closing: bool,
}

/// Exclusive discriminated union of every pointer gesture in the editor.
pub(super) enum GestureKind {
    Canvas(Drag),
    Artwork(super::artwork_transform::ArtworkDrag),
    SelectRotate(SelectRotateDrag),
    CornerRadius(CornerRadiusDrag),
    ImageCrop(ImageCropDrag),
    RulerGuide([Option<desegnos_core::RulerGuide>; 2]),
    ReferenceResize(ReferenceResizeDrag),
    RequestCard(RequestCardDrag),
    DockResize(DockResizeDrag),
    MinimapPan,
    FloatingPanel(FloatingPanelDrag),
    PropertySlider(super::property_fields::SliderDrag),
    PropertyScrub(super::property_fields::Scrub),
    VectorNode(VectorNodeDrag),
    VectorDrawHandle(VectorDrawHandleDrag),
}

/// Single exclusive active pointer capture session owned by `InputRouter`.
pub(super) struct GestureSession {
    pub(super) button: MouseButton,
    pub(super) project_id: Option<Uuid>,
    pub(super) tab_epoch: u64,
    pub(super) baseline: GestureBaseline,
    pub(super) kind: GestureKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureMoveAction {
    Continue,
    Cancel,
    LostRelease,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureReleaseAction {
    Commit,
    Ignore,
    DiscardStale,
}

/// Pure button-matched and cross-tab decision for window-level `Capture` move events.
/// Never bails out via synchronous X11 pointer queries while `pressed_button == Some(session_button)`.
pub(super) fn capture_move_action(
    window_active: bool,
    pressed_button: Option<MouseButton>,
    session_button: MouseButton,
    is_current_tab: bool,
) -> CaptureMoveAction {
    if !is_current_tab || !window_active {
        return CaptureMoveAction::Cancel;
    }
    if pressed_button == Some(session_button) {
        CaptureMoveAction::Continue
    } else {
        CaptureMoveAction::LostRelease
    }
}

/// Pure button-matched and cross-tab decision for window-level `Capture` release events.
pub(super) fn capture_release_action(
    release_button: MouseButton,
    session_button: MouseButton,
    is_current_tab: bool,
) -> CaptureReleaseAction {
    if !is_current_tab {
        return CaptureReleaseAction::DiscardStale;
    }
    if release_button == session_button {
        CaptureReleaseAction::Commit
    } else {
        CaptureReleaseAction::Ignore
    }
}

/// Guard for async CEF `pickCanvas` and hover-pick replies across project tab switches.
pub(super) fn pick_reply_is_current(
    pick_project: Option<Uuid>,
    pick_epoch: u64,
    current_project: Option<Uuid>,
    current_epoch: u64,
) -> bool {
    pick_project == current_project && pick_epoch == current_epoch
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FocusScope {
    ActiveGesture,
    FormTextInput,
    EmbeddedCef,
    TopOverlay,
    ActiveTool,
    Canvas,
}

/// Ordered keyboard focus precedence chain:
/// 1. ActiveGesture rollback (Stage 1a)
/// 2. Focused FormFields TextInput (or Code editor / inline text)
/// 3. Focused EmbeddedCef (PreviewCef)
/// 4. Top OverlayStack surface (LIFO) or Modal
/// 5. Active Tool mode
/// 6. Canvas commands
pub(super) fn resolve_focus_scope(
    has_active_gesture: bool,
    has_focused_text_input: bool,
    preview_cef_focused: bool,
    has_overlay_or_modal: bool,
    has_active_tool_mode: bool,
) -> FocusScope {
    if has_active_gesture {
        FocusScope::ActiveGesture
    } else if has_focused_text_input {
        FocusScope::FormTextInput
    } else if preview_cef_focused {
        FocusScope::EmbeddedCef
    } else if has_overlay_or_modal {
        FocusScope::TopOverlay
    } else if has_active_tool_mode {
        FocusScope::ActiveTool
    } else {
        FocusScope::Canvas
    }
}

#[derive(Clone, Debug)]
pub(super) enum OverlaySurface {
    FontPicker(String),
    LayerMenu { x: f32, y: f32, cursor: usize },
    LayersToolbar(&'static str),
    CanvasContextMenu(super::canvas_edit::CanvasMenu),
    ToolMenu { group: &'static str, top: f32 },
    PasteChoice(super::paste::PasteChoice),
    ElementRequest(super::requests::ElementDraftKey),
    Palette,
    ModifierMenu(String),
    CodeCleanupMenu,
}

impl OverlaySurface {
    fn same_slot(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::FontPicker(a), Self::FontPicker(b)) => a == b,
            (Self::LayerMenu { .. }, Self::LayerMenu { .. }) => true,
            (Self::LayersToolbar(_), Self::LayersToolbar(_)) => true,
            (Self::CanvasContextMenu(_), Self::CanvasContextMenu(_)) => true,
            (Self::ToolMenu { .. }, Self::ToolMenu { .. }) => true,
            (Self::PasteChoice(_), Self::PasteChoice(_)) => true,
            (Self::ElementRequest(_), Self::ElementRequest(_)) => true,
            (Self::Palette, Self::Palette) => true,
            (Self::ModifierMenu(a), Self::ModifierMenu(b)) => a == b,
            (Self::CodeCleanupMenu, Self::CodeCleanupMenu) => true,
            _ => false,
        }
    }
}

/// LIFO stack of transient popover/menu/picker surfaces owned by `InputRouter`.
#[derive(Default, Clone, Debug)]
pub(super) struct OverlayStack {
    surfaces: Vec<OverlaySurface>,
}

impl OverlayStack {
    pub(super) fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }

    pub(super) fn push(&mut self, surface: OverlaySurface) {
        self.surfaces.retain(|existing| !existing.same_slot(&surface));
        self.surfaces.push(surface);
    }

    pub(super) fn pop(&mut self) -> Option<OverlaySurface> {
        self.surfaces.pop()
    }

    pub(super) fn clear(&mut self) {
        self.surfaces.clear();
    }

    pub(super) fn remove_matching(&mut self, mut pred: impl FnMut(&OverlaySurface) -> bool) -> bool {
        let before = self.surfaces.len();
        self.surfaces.retain(|surface| !pred(surface));
        self.surfaces.len() != before
    }

    pub(super) fn has_font_picker(&self, key: &str) -> bool {
        self.surfaces
            .iter()
            .any(|s| matches!(s, OverlaySurface::FontPicker(k) if k == key))
    }

    pub(super) fn open_font_picker(&mut self, key: String) {
        self.push(OverlaySurface::FontPicker(key));
    }

    pub(super) fn close_font_picker(&mut self, key: &str) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::FontPicker(k) if k == key))
    }

    pub(super) fn dismiss_font_pickers(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::FontPicker(_)))
    }

    pub(super) fn layer_menu(&self) -> Option<(f32, f32, usize)> {
        self.surfaces.iter().rev().find_map(|s| match *s {
            OverlaySurface::LayerMenu { x, y, cursor } => Some((x, y, cursor)),
            _ => None,
        })
    }

    pub(super) fn set_layer_menu_cursor(&mut self, next_cursor: usize) {
        if let Some(OverlaySurface::LayerMenu { cursor, .. }) = self
            .surfaces
            .iter_mut()
            .rev()
            .find(|s| matches!(s, OverlaySurface::LayerMenu { .. }))
        {
            *cursor = next_cursor;
        }
    }

    pub(super) fn close_layer_menu(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::LayerMenu { .. }))
    }

    pub(super) fn layers_toolbar(&self) -> Option<&'static str> {
        self.surfaces.iter().rev().find_map(|s| match *s {
            OverlaySurface::LayersToolbar(panel) => Some(panel),
            _ => None,
        })
    }

    pub(super) fn take_layers_toolbar(&mut self) -> Option<&'static str> {
        let pos = self
            .surfaces
            .iter()
            .rposition(|s| matches!(s, OverlaySurface::LayersToolbar(_)))?;
        match self.surfaces.remove(pos) {
            OverlaySurface::LayersToolbar(panel) => Some(panel),
            _ => None,
        }
    }

    pub(super) fn canvas_context_menu(&self) -> Option<&super::canvas_edit::CanvasMenu> {
        self.surfaces.iter().rev().find_map(|s| match s {
            OverlaySurface::CanvasContextMenu(menu) => Some(menu),
            _ => None,
        })
    }

    pub(super) fn canvas_context_menu_mut(&mut self) -> Option<&mut super::canvas_edit::CanvasMenu> {
        self.surfaces.iter_mut().rev().find_map(|s| match s {
            OverlaySurface::CanvasContextMenu(menu) => Some(menu),
            _ => None,
        })
    }

    pub(super) fn close_canvas_context_menu(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::CanvasContextMenu(_)))
    }

    pub(super) fn tool_menu(&self) -> Option<(&'static str, f32)> {
        self.surfaces.iter().rev().find_map(|s| match *s {
            OverlaySurface::ToolMenu { group, top } => Some((group, top)),
            _ => None,
        })
    }

    pub(super) fn close_tool_menu(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::ToolMenu { .. }))
    }

    pub(super) fn has_code_cleanup_menu(&self) -> bool {
        self.surfaces
            .iter()
            .any(|s| matches!(s, OverlaySurface::CodeCleanupMenu))
    }

    pub(super) fn open_code_cleanup_menu(&mut self) {
        self.push(OverlaySurface::CodeCleanupMenu);
    }

    pub(super) fn close_code_cleanup_menu(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::CodeCleanupMenu))
    }

    pub(super) fn paste_choice(&self) -> Option<super::paste::PasteChoice> {
        self.surfaces.iter().rev().find_map(|s| match *s {
            OverlaySurface::PasteChoice(choice) => Some(choice),
            _ => None,
        })
    }

    pub(super) fn paste_choice_mut(&mut self) -> Option<&mut super::paste::PasteChoice> {
        self.surfaces.iter_mut().rev().find_map(|s| match s {
            OverlaySurface::PasteChoice(choice) => Some(choice),
            _ => None,
        })
    }

    pub(super) fn take_paste_choice(&mut self) -> Option<super::paste::PasteChoice> {
        let pos = self
            .surfaces
            .iter()
            .rposition(|s| matches!(s, OverlaySurface::PasteChoice(_)))?;
        match self.surfaces.remove(pos) {
            OverlaySurface::PasteChoice(choice) => Some(choice),
            _ => None,
        }
    }

    pub(super) fn open_element_request(&self) -> Option<super::requests::ElementDraftKey> {
        self.surfaces.iter().rev().find_map(|s| match *s {
            OverlaySurface::ElementRequest(id) => Some(id),
            _ => None,
        })
    }

    pub(super) fn close_element_request(&mut self) -> Option<super::requests::ElementDraftKey> {
        let pos = self
            .surfaces
            .iter()
            .rposition(|s| matches!(s, OverlaySurface::ElementRequest(_)))?;
        match self.surfaces.remove(pos) {
            OverlaySurface::ElementRequest(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn is_palette_open(&self) -> bool {
        self.surfaces
            .iter()
            .any(|s| matches!(s, OverlaySurface::Palette))
    }

    pub(super) fn close_palette(&mut self) -> bool {
        self.remove_matching(|s| matches!(s, OverlaySurface::Palette))
    }

    pub(super) fn dismiss_modifier_menus(&mut self) -> Vec<String> {
        let mut removed = Vec::new();
        self.surfaces.retain(|s| match s {
            OverlaySurface::ModifierMenu(key) => {
                removed.push(key.clone());
                false
            }
            _ => true,
        });
        removed
    }
}

#[derive(Default)]
pub(super) struct InputRouter {
    pub(super) active_gesture: Option<GestureSession>,
    pub(super) overlays: OverlayStack,
    pub(super) tab_epoch: u64,
}

impl InputRouter {
    pub(super) fn tab_epoch(&self) -> u64 {
        self.tab_epoch
    }

    pub(super) fn bump_tab_epoch(&mut self) -> u64 {
        self.tab_epoch = self.tab_epoch.wrapping_add(1);
        self.tab_epoch
    }

    pub(super) fn is_current_tab(
        &self,
        project_id: Option<Uuid>,
        tab_epoch: u64,
        current_project: Option<Uuid>,
    ) -> bool {
        pick_reply_is_current(project_id, tab_epoch, current_project, self.tab_epoch)
    }

    pub(super) fn has_active_gesture(&self) -> bool {
        self.active_gesture.is_some()
    }

    pub(super) fn active_gesture(&self) -> Option<&GestureSession> {
        self.active_gesture.as_ref()
    }

    pub(super) fn start_gesture(
        &mut self,
        button: MouseButton,
        project_id: Option<Uuid>,
        baseline: GestureBaseline,
        kind: GestureKind,
    ) {
        self.active_gesture = Some(GestureSession {
            button,
            project_id,
            tab_epoch: self.tab_epoch,
            baseline,
            kind,
        });
    }

    pub(super) fn take_gesture(&mut self) -> Option<GestureSession> {
        self.active_gesture.take()
    }

    pub(super) fn canvas_drag(&self) -> Option<&Drag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::Canvas(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn canvas_drag_mut(&mut self) -> Option<&mut Drag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::Canvas(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn artwork_drag(&self) -> Option<&super::artwork_transform::ArtworkDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::Artwork(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn artwork_drag_mut(&mut self) -> Option<&mut super::artwork_transform::ArtworkDrag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::Artwork(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn select_rotate_drag(&self) -> Option<&SelectRotateDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::SelectRotate(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn select_rotate_drag_mut(&mut self) -> Option<&mut SelectRotateDrag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::SelectRotate(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn corner_radius_drag(&self) -> Option<&CornerRadiusDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::CornerRadius(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn corner_radius_drag_mut(&mut self) -> Option<&mut CornerRadiusDrag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::CornerRadius(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn image_crop_drag(&self) -> Option<&ImageCropDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::ImageCrop(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn ruler_guide_drag(&self) -> Option<&[Option<desegnos_core::RulerGuide>; 2]> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::RulerGuide(guides) => Some(guides),
            _ => None,
        }
    }

    pub(super) fn ruler_guide_drag_mut(
        &mut self,
    ) -> Option<&mut [Option<desegnos_core::RulerGuide>; 2]> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::RulerGuide(guides) => Some(guides),
            _ => None,
        }
    }

    pub(super) fn reference_resize_drag(&self) -> Option<&ReferenceResizeDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::ReferenceResize(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn request_card_drag(&self) -> Option<&RequestCardDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::RequestCard(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn dock_resize_drag(&self) -> Option<&DockResizeDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::DockResize(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn is_minimap_pan(&self) -> bool {
        matches!(
            self.active_gesture.as_ref().map(|s| &s.kind),
            Some(GestureKind::MinimapPan)
        )
    }

    pub(super) fn floating_panel_drag(&self) -> Option<&FloatingPanelDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::FloatingPanel(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn property_slider_drag(&self) -> Option<&super::property_fields::SliderDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::PropertySlider(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn property_slider_drag_mut(
        &mut self,
    ) -> Option<&mut super::property_fields::SliderDrag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::PropertySlider(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn property_scrub_drag(&self) -> Option<&super::property_fields::Scrub> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::PropertyScrub(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn property_scrub_drag_mut(&mut self) -> Option<&mut super::property_fields::Scrub> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::PropertyScrub(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn vector_node_drag(&self) -> Option<&VectorNodeDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::VectorNode(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn vector_node_drag_mut(&mut self) -> Option<&mut VectorNodeDrag> {
        match &mut self.active_gesture.as_mut()?.kind {
            GestureKind::VectorNode(drag) => Some(drag),
            _ => None,
        }
    }

    pub(super) fn vector_draw_handle_drag(&self) -> Option<&VectorDrawHandleDrag> {
        match &self.active_gesture.as_ref()?.kind {
            GestureKind::VectorDrawHandle(drag) => Some(drag),
            _ => None,
        }
    }
}

impl AppView {
    pub(super) fn active_project_id(&self) -> Option<Uuid> {
        (!self.home).then(|| self.session.project().id)
    }

    pub(super) fn gesture_baseline(&self) -> GestureBaseline {
        GestureBaseline {
            camera: self.camera,
        }
    }

    pub(super) fn start_gesture(&mut self, button: MouseButton, kind: GestureKind) {
        let project_id = self.active_project_id();
        let baseline = self.gesture_baseline();
        self.input_router
            .start_gesture(button, project_id, baseline, kind);
    }

    /// LIFO Escape dismissal of the topmost transient overlay surface on `OverlayStack`.
    /// Closes only the top surface without closing surrounding panels or clearing selection.
    pub(super) fn pop_top_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(surface) = self.input_router.overlays.pop() else {
            return false;
        };
        match surface {
            OverlaySurface::FontPicker(_) => {
                if self.cache.remove("property-hover-preview").is_some() {
                    self.refresh();
                }
                window.focus(&self.focus);
            }
            OverlaySurface::LayerMenu { .. } => {
                if let Some(handle) = self.layer_menu_return.take() {
                    window.focus(&handle);
                }
            }
            OverlaySurface::LayersToolbar(panel) => {
                if panel == "search" {
                    self.fields.reset("layers-search");
                }
                window.focus(&self.focus);
            }
            OverlaySurface::CanvasContextMenu(_) => {
                self.cache.remove("ruler-menu");
                self.cache.remove("context-menu-cursor");
                window.focus(&self.focus);
            }
            OverlaySurface::ToolMenu { .. } => {
                window.focus(&self.focus);
            }
            OverlaySurface::PasteChoice(_) => {
                window.focus(&self.focus);
            }
            OverlaySurface::ElementRequest(_) => {
                window.focus(&self.focus);
            }
            OverlaySurface::Palette => {
                if self.history_trigger_focus.is_some() { self.restore_history_trigger_focus(window); }
                else { window.focus(&self.focus); }
            }
            OverlaySurface::ModifierMenu(key) => {
                self.cache.remove(&key);
                if key == "property:behaviour-add-open" {
                    self.cache.remove("property:behaviour-menu-path");
                    self.cache.remove("property:behaviour-menu-index");
                }
                self.cache.remove("property:modifier-menu-index");
                window.focus(&self.focus);
            }
            OverlaySurface::CodeCleanupMenu => {
                window.focus(&self.focus);
            }
        }
        cx.notify();
        true
    }

    /// Single window-level `DispatchPhase::Capture` hook for all pointer gestures.
    /// Matches releases strictly against `session.button`, guards cross-tab
    /// `(project_id, tab_epoch)`, and never bails out via synchronous X11 pointer
    /// queries while `e.pressed_button == Some(session.button)`.
    pub(super) fn input_router_capture(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let editor = cx.entity().downgrade();
        let floating_cursor = self
            .input_router
            .floating_panel_drag()
            .map(|drag| drag.gesture.active_cursor());
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                if let Some(cursor) = floating_cursor {
                    window.set_window_cursor_style(cursor);
                }
                let on_up = editor.clone();
                let on_move = editor.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let Some(editor) = on_up.upgrade() else {
                        return;
                    };
                    let handle = {
                        let view = editor.read(cx);
                        view.input_router.has_active_gesture()
                            || view.cef_canvas.has_pending_pick()
                    };
                    if handle {
                        editor.update(cx, |s, cx| s.handle_capture_mouse_up(e, window, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if cx.has_active_drag()
                        && !cx.has_active_drag_of::<ExternalPaths>()
                        && (!e.dragging()
                            || !window.is_window_active()
                            || super::property_fields::pointer_at_window_edge(
                                e.position,
                                window.viewport_size(),
                            ))
                    {
                        cx.stop_active_drag(window);
                    }
                    let Some(editor) = on_move.upgrade() else {
                        return;
                    };
                    if editor.read(cx).input_router.has_active_gesture() {
                        editor.update(cx, |s, cx| s.handle_capture_mouse_move(e, window, cx));
                    }
                });
                window.on_mouse_event(move |_e: &MouseExitEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    // Window exit is not evidence of mouse release: keep active
                    // GestureSession alive so held drags resume on re-entry and
                    // Escape/blur/tab switch can still roll back cleanly.
                    if cx.has_active_drag() && !cx.has_active_drag_of::<ExternalPaths>() {
                        cx.stop_active_drag(window);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn handle_capture_mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((session_button, is_current)) = self.input_router.active_gesture().map(|s| {
            (
                s.button,
                self.input_router
                    .is_current_tab(s.project_id, s.tab_epoch, self.active_project_id()),
            )
        }) else {
            return;
        };
        match capture_move_action(
            window.is_window_active(),
            e.pressed_button,
            session_button,
            is_current,
        ) {
            CaptureMoveAction::Cancel => {
                self.cancel_active_gesture(window, cx);
                cx.stop_propagation();
            }
            CaptureMoveAction::LostRelease => {
                // Button was released off-window without delivering MouseUp.
                // Settle/finish cleanly without using the stale hover coordinate
                // to corrupt slider/scrub values.
                match self.input_router.active_gesture().map(|s| &s.kind) {
                    Some(GestureKind::PropertySlider(_) | GestureKind::PropertyScrub(_)) => {
                        self.finish_property_pointer(false, window, cx);
                    }
                    Some(GestureKind::FloatingPanel(_)) => {
                        self.input_router.take_gesture();
                        cx.notify();
                    }
                    Some(GestureKind::DockResize(_)) => {
                        self.finish_dock_resize(cx);
                    }
                    Some(GestureKind::MinimapPan) => {
                        self.input_router.take_gesture();
                        cx.notify();
                    }
                    Some(GestureKind::VectorNode(_) | GestureKind::VectorDrawHandle(_)) => {
                        self.finish_vector_edit_gesture(None, cx);
                    }
                    Some(_) => {
                        let release = MouseUpEvent {
                            button: session_button,
                            position: e.position,
                            modifiers: e.modifiers,
                            click_count: 1,
                        };
                        self.finish_canvas_mouse_up(&release, window, cx);
                    }
                    None => {}
                }
                cx.stop_propagation();
            }
            CaptureMoveAction::Continue => {
                match self.input_router.active_gesture().map(|s| &s.kind) {
                    Some(GestureKind::FloatingPanel(drag)) => {
                        let gesture = drag.gesture;
                        self.floating.apply_pointer(gesture, e.position, window);
                        cx.stop_propagation();
                        cx.notify();
                    }
                    Some(GestureKind::PropertySlider(_)) => {
                        self.move_property_pointer(e, window, cx);
                    }
                    Some(GestureKind::PropertyScrub(_)) => {
                        self.scrub_move(e, window, cx);
                        cx.stop_propagation();
                    }
                    Some(GestureKind::DockResize(_)) => {
                        self.resize_dock(e, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_capture_mouse_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((session_button, is_current)) = self.input_router.active_gesture().map(|s| {
            (
                s.button,
                self.input_router
                    .is_current_tab(s.project_id, s.tab_epoch, self.active_project_id()),
            )
        }) else {
            // No active gesture yet; still forward to CEF if a DOM pick is pending.
            self.cef_mouse_up(e, window, cx);
            return;
        };
        match capture_release_action(e.button, session_button, is_current) {
            CaptureReleaseAction::DiscardStale => {
                self.cancel_active_gesture(window, cx);
                cx.stop_propagation();
            }
            CaptureReleaseAction::Ignore => {}
            CaptureReleaseAction::Commit => {
                match self.input_router.active_gesture().map(|s| &s.kind) {
                    Some(GestureKind::PropertySlider(_)) => {
                        self.release_property_pointer(e, window, cx);
                    }
                    Some(GestureKind::PropertyScrub(_)) => {
                        self.finish_property_pointer(true, window, cx);
                    }
                    Some(GestureKind::FloatingPanel(drag)) => {
                        let gesture = drag.gesture;
                        self.floating.apply_pointer(gesture, e.position, window);
                        self.input_router.take_gesture();
                        cx.notify();
                    }
                    Some(GestureKind::DockResize(_)) => {
                        self.finish_dock_resize(cx);
                    }
                    Some(GestureKind::MinimapPan) => {
                        self.input_router.take_gesture();
                        cx.notify();
                    }
                    Some(GestureKind::VectorNode(_) | GestureKind::VectorDrawHandle(_)) => {
                        self.vector_edit_mouse_up(e, cx);
                    }
                    Some(_) => {
                        if !self.cef_mouse_up(e, window, cx) {
                            self.finish_canvas_mouse_up(e, window, cx);
                        }
                    }
                    None => {}
                }
                cx.stop_propagation();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CaptureMoveAction, CaptureReleaseAction, FocusScope, GestureBaseline, GestureKind,
        InputRouter, OverlayStack, OverlaySurface, VectorNodeDrag, capture_move_action,
        capture_release_action, resolve_focus_scope,
    };
    use crate::app::vector_draw::NodeDragTarget;
    use desegnos_core::PathNode;
    use gpui::MouseButton;
    use uuid::Uuid;

    #[test]
    fn focus_scope_follows_strict_precedence_order() {
        assert_eq!(
            resolve_focus_scope(true, true, true, true, true),
            FocusScope::ActiveGesture
        );
        assert_eq!(
            resolve_focus_scope(false, true, true, true, true),
            FocusScope::FormTextInput
        );
        assert_eq!(
            resolve_focus_scope(false, false, true, true, true),
            FocusScope::EmbeddedCef
        );
        assert_eq!(
            resolve_focus_scope(false, false, false, true, true),
            FocusScope::TopOverlay
        );
        assert_eq!(
            resolve_focus_scope(false, false, false, false, true),
            FocusScope::ActiveTool
        );
        assert_eq!(
            resolve_focus_scope(false, false, false, false, false),
            FocusScope::Canvas
        );
    }

    #[test]
    fn overlay_stack_pops_lifo_and_clears_on_tab_switch() {
        let mut stack = OverlayStack::default();
        let req_id = super::super::requests::ElementDraftKey::new(Uuid::new_v4(), Uuid::new_v4());
        stack.push(OverlaySurface::ElementRequest(req_id));
        stack.push(OverlaySurface::LayersToolbar("search"));
        stack.open_font_picker("property:text-font:fonts".into());

        // Topmost surface is the nested font picker; popping closes ONLY the picker.
        assert!(stack.has_font_picker("property:text-font:fonts"));
        assert!(matches!(stack.pop(), Some(OverlaySurface::FontPicker(_))));
        assert!(!stack.has_font_picker("property:text-font:fonts"));
        assert_eq!(stack.layers_toolbar(), Some("search"));
        assert_eq!(stack.open_element_request(), Some(req_id));

        // Next LIFO pop closes LayersToolbar while keeping ElementRequest.
        assert!(matches!(stack.pop(), Some(OverlaySurface::LayersToolbar("search"))));
        assert_eq!(stack.layers_toolbar(), None);
        assert_eq!(stack.open_element_request(), Some(req_id));

        // Tab switch clears all remaining ephemeral overlays.
        stack.clear();
        assert!(stack.is_empty());
        assert_eq!(stack.open_element_request(), None);
    }

    #[test]
    fn exclusive_gesture_session_replaces_prior_gesture_and_tracks_tab_epoch() {
        let mut router = InputRouter::default();
        let proj_a = Some(Uuid::new_v4());
        let proj_b = Some(Uuid::new_v4());
        let baseline = GestureBaseline {
            camera: [10.0, 20.0, 1.5],
        };

        router.start_gesture(MouseButton::Left, proj_a, baseline, GestureKind::MinimapPan);
        assert!(router.is_minimap_pan());
        assert_eq!(router.active_gesture().unwrap().button, MouseButton::Left);

        // Starting a Pen node drag replaces the prior gesture exclusively.
        let prev_nodes = vec![PathNode::corner(0.0, 0.0), PathNode::corner(100.0, 0.0)];
        router.start_gesture(
            MouseButton::Left,
            proj_a,
            baseline,
            GestureKind::VectorNode(VectorNodeDrag {
                target: NodeDragTarget::Anchor(1),
                drag_origin: (100.0, 0.0),
                prev_nodes: prev_nodes.clone(),
                prev_compound:None,
                prev_selection:super::super::vector_draw::PointSelection::single(0),
                press_world:(100.,0.),
                shift_press:false,
                moved:false,
                prev_dirty: false,
            }),
        );
        assert!(!router.is_minimap_pan());
        assert!(router.vector_node_drag().is_some());

        // Switching to Tab B bumps tab_epoch so a late release from Tab A is DiscardStale.
        router.bump_tab_epoch();
        let session = router.active_gesture().unwrap();
        let is_current = router.is_current_tab(session.project_id, session.tab_epoch, proj_b);
        assert_eq!(
            capture_release_action(MouseButton::Left, session.button, is_current),
            CaptureReleaseAction::DiscardStale
        );

        // Taking the session exposes the exact pre-drag baseline for zero-Undo rollback.
        let taken = router.take_gesture().unwrap();
        assert!(!router.has_active_gesture());
        match taken.kind {
            GestureKind::VectorNode(drag) => {
                assert_eq!(drag.prev_nodes, prev_nodes);
                assert_eq!(drag.prev_selection,super::super::vector_draw::PointSelection::single(0));
                assert!(!drag.prev_dirty);
            }
            _ => panic!("expected VectorNode gesture"),
        }
    }

    #[test]
    fn capture_move_matches_initiating_button_for_left_and_middle() {
        assert_eq!(
            capture_move_action(true, Some(MouseButton::Left), MouseButton::Left, true),
            CaptureMoveAction::Continue
        );
        assert_eq!(
            capture_move_action(true, Some(MouseButton::Middle), MouseButton::Middle, true),
            CaptureMoveAction::Continue
        );
        // Releasing off-window reports None on re-entry -> LostRelease uniformly.
        assert_eq!(
            capture_move_action(true, None, MouseButton::Left, true),
            CaptureMoveAction::LostRelease
        );
        assert_eq!(
            capture_move_action(true, None, MouseButton::Middle, true),
            CaptureMoveAction::LostRelease
        );
        // Mismatched button pressed -> LostRelease for the initiating button.
        assert_eq!(
            capture_move_action(true, Some(MouseButton::Right), MouseButton::Left, true),
            CaptureMoveAction::LostRelease
        );
        // Window deactivation or tab switch always cancels (rolls back).
        assert_eq!(
            capture_move_action(false, Some(MouseButton::Left), MouseButton::Left, true),
            CaptureMoveAction::Cancel
        );
        assert_eq!(
            capture_move_action(true, Some(MouseButton::Left), MouseButton::Left, false),
            CaptureMoveAction::Cancel
        );
    }

    #[test]
    fn capture_release_matches_button_and_discards_cross_tab() {
        assert_eq!(
            capture_release_action(MouseButton::Left, MouseButton::Left, true),
            CaptureReleaseAction::Commit
        );
        assert_eq!(
            capture_release_action(MouseButton::Middle, MouseButton::Middle, true),
            CaptureReleaseAction::Commit
        );
        assert_eq!(
            capture_release_action(MouseButton::Left, MouseButton::Middle, true),
            CaptureReleaseAction::Ignore
        );
        assert_eq!(
            capture_release_action(MouseButton::Middle, MouseButton::Left, true),
            CaptureReleaseAction::Ignore
        );
        assert_eq!(
            capture_release_action(MouseButton::Left, MouseButton::Left, false),
            CaptureReleaseAction::DiscardStale
        );
    }

    #[test]
    fn tab_epoch_and_project_id_guard_async_picks() {
        let mut router = InputRouter::default();
        let proj_a = Some(Uuid::new_v4());
        let proj_b = Some(Uuid::new_v4());
        let epoch_0 = router.tab_epoch();

        assert!(router.is_current_tab(proj_a, epoch_0, proj_a));
        assert!(!router.is_current_tab(proj_a, epoch_0, proj_b));

        // Switching to Tab B and back to Tab A bumps tab_epoch so stale replies for A are still rejected.
        let epoch_1 = router.bump_tab_epoch();
        assert_ne!(epoch_0, epoch_1);
        assert!(!router.is_current_tab(proj_a, epoch_0, proj_a));
        assert!(router.is_current_tab(proj_a, epoch_1, proj_a));
    }

    #[test]
    fn window_edge_held_drag_stays_active_for_escape_or_reentry_and_lost_release_settles_once() {
        let mut router = InputRouter::default();
        let proj = Some(Uuid::new_v4());
        let baseline = GestureBaseline {
            camera: [0.0, 0.0, 1.0],
        };
        router.start_gesture(MouseButton::Left, proj, baseline, GestureKind::MinimapPan);

        // Held motion at the window edge or after re-entering still held continues.
        let session = router.active_gesture().unwrap();
        let current = router.is_current_tab(session.project_id, session.tab_epoch, proj);
        assert_eq!(
            capture_move_action(true, Some(MouseButton::Left), session.button, current),
            CaptureMoveAction::Continue
        );

        // Window deactivation (blur) cancels/rolls back.
        assert_eq!(
            capture_move_action(false, Some(MouseButton::Left), session.button, current),
            CaptureMoveAction::Cancel
        );

        // Real off-window release followed by hover re-entry reports LostRelease once,
        // and taking the gesture prevents late motion/release from restarting it.
        assert_eq!(
            capture_move_action(true, None, session.button, current),
            CaptureMoveAction::LostRelease
        );
        assert!(router.take_gesture().is_some());
        assert!(!router.has_active_gesture());
    }
}
