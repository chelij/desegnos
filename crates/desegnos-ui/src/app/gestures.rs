use super::*;
use desegnos_core::{
    BoundaryKind, OutputType, PageSize, ReferenceItem, ReferenceKind, RequestShape, RequestTarget,
};

const SHAPE_FILL: &str = "#d9d9d9";
const BORDER_COLOUR: &str = "#d2d2d2";
const SURFACE_COLOUR: &str = "#ffffff";
const TEXT_COLOUR: &str = "#1a1a1a";
pub(super) const DARK_TEXT_COLOUR: &str = "#f2f2f2";

impl AppView {
    pub(super) fn shape_fill(&self, background: &str) -> Option<String> {
        let Some(picked) = self.picked("fill") else {
            return Some(SHAPE_FILL.to_owned());
        };
        match picked {
            Some(fill) if fill.trim().eq_ignore_ascii_case(background.trim()) => {
                Some(SHAPE_FILL.to_owned())
            }
            picked => picked,
        }
    }
    pub(super) fn with_picked_colours(
        &self,
        mut element: Element,
        surface: Option<&str>,
    ) -> Element {
        let shape = matches!(element.kind, ElementKind::Box | ElementKind::Ellipse);
        if shape {
            element.style.fill = self.shape_fill(surface.unwrap_or_default());
        }
        if (shape || element.kind == ElementKind::Line)
            && let Some(stroke) = self.picked("stroke")
        {
            element.style.stroke.color = stroke;
        }
        if element.kind == ElementKind::Text
            && let Some(colour) = self.picked("text").flatten()
        {
            element.style.text_style.color = colour;
        }
        element
    }
    pub(super) fn for_background(
        mut element: Element,
        page: Option<&desegnos_core::Page>,
    ) -> Element {
        if !page.is_some_and(|page| page.color_scheme() == "dark") {
            return element;
        }
        if element.kind == ElementKind::Button && element.style.fill.as_deref() == Some(TEXT_COLOUR)
        {
            element.style.fill = Some(SURFACE_COLOUR.into());
            element.style.text_style.color = TEXT_COLOUR.into();
            return element;
        }
        if element.style.stroke.color.as_deref() == Some(TEXT_COLOUR) {
            element.style.stroke.color = Some(DARK_TEXT_COLOUR.into());
        }
        if element.style.text_style.color == TEXT_COLOUR {
            element.style.text_style.color = DARK_TEXT_COLOUR.into();
        }
        element
    }
    pub(super) fn set_tool(&mut self, tool: &'static str) {
        self.tool = tool;
        self.drag = None;
        self.artwork_drag = None;
        self.artwork_mode = Default::default();
        self.artwork_hover = None;
        clear_transient_tool_state(
            tool,
            &mut self.polygon_points,
            &mut self.request_cursor,
            &mut self.pointer_start,
            &mut self.cache,
        );
        if self.context_menu.is_some_and(|menu| menu.artwork) {
            self.context_menu = None;
        }
        if tool != "transform" {
            self.transform_bar_hidden_for = None;
        }
        if tool != "request" && self.request_draft.take().is_some() {
            self.fields.reset("request-draft");
        }
        if !matches!(tool, "pen" | "clip-shape")
            && matches!(
                self.vector_edit,
                Some(
                    super::vector_draw::VectorEditMode::DrawPen { .. }
                        | super::vector_draw::VectorEditMode::DrawClip { .. }
                )
            )
        {
            self.vector_edit = None;
        }
    }
    pub(super) fn begin_item_drag(&mut self, e: &MouseDownEvent, item: DragItem) {
        let origins = if matches!(item, DragItem::Reference(_)) {
            self.selection()
        } else {
            vec![]
        };
        let mut drag = Drag {
            modifiers: e.modifiers,
            item: Some(item.clone()),
            points: vec![transform::request_point(self.camera, e.position)],
            start: e.position,
            camera: self.camera,
            origins,
            copies: vec![],
            references: if matches!(item, DragItem::Reference(_)) {
                self.selected_references()
            } else {
                vec![]
            },
            toggle: None,
            toggle_item: None,
            click_select: None,
            resize: None,
            marquee: false,
            pan: false,
            zoom: false,
            dx: 0.,
            dy: 0.,
        };
        sync_drag_copies(&mut drag);
        self.drag = Some(drag);
    }
    pub(super) fn resolve_canvas_cursor(&self) -> CursorStyle {
        if let Some(pointer) = self.artwork_drag_pointer() {
            return pointer.native();
        }
        if self.cache.contains_key("select-rotate-drag") {
            return CursorStyle::None;
        }
        if self.cache.contains_key("corner-radius-drag") {
            return CursorStyle::Crosshair;
        }
        if self
            .cache
            .get("image-crop")
            .is_some_and(|crop| crop["dragging"].as_bool().unwrap_or(false))
        {
            return CursorStyle::ClosedHand;
        }
        if self.guide_drag[1].is_some() {
            return CursorStyle::ResizeUpDown;
        }
        if self.guide_drag[0].is_some() {
            return CursorStyle::ResizeLeftRight;
        }
        if let Some(cursor) = drag_cursor_style(self.drag.as_ref(), self.hold_pan, self.hold_zoom) {
            return cursor;
        }
        if self.custom_tool_cursor_active() {
            return CursorStyle::None;
        }
        if self.paint_format {
            return CursorStyle::DragCopy;
        }
        match self.tool {
            "pan" => CursorStyle::OpenHand,
            "text" => CursorStyle::IBeam,
            "select"
                if self.context_menu.is_none()
                    && matches!(self.artwork_hover, Some(artwork_transform::Pointer::Rotate(_))) =>
            {
                CursorStyle::None
            }
            "select" if self.context_menu.is_none() && self.guide_hover.is_some() => {
                if self.guide_hover == Some(true) {
                    CursorStyle::ResizeUpDown
                } else {
                    CursorStyle::ResizeLeftRight
                }
            }
            "transform" if self.context_menu.is_none() => self
                .artwork_hover
                .map_or(CursorStyle::Arrow, artwork_transform::Pointer::native),
            "image" | "insert" | "pen" | "clip-shape" => CursorStyle::Crosshair,
            _ => CursorStyle::Arrow,
        }
    }
    pub(super) fn item_gesture(&self, item: &DragItem, drag: &Drag) -> Vec<Command> {
        let dx = drag.dx / drag.camera[2];
        let dy = drag.dy / drag.camera[2];
        match item {
            DragItem::Boundary(page, size) => {
                let mut size = size.clone();
                let boundaries = if drag.modifiers.control || drag.modifiers.platform {
                    vec![]
                } else {
                    super::boundary_layout::boundary_rects(self.session.project())
                };
                let threshold = 6. / drag.camera[2];
                let rect = Rect {
                    x: size.x + dx,
                    y: size.y + dy,
                    width: size.width as f64,
                    height: size.height as f64,
                };
                let (x_guides, y_guides) = if drag.modifiers.control
                    || drag.modifiers.platform
                    || !self.session.project().grid_settings.snap
                {
                    (vec![], vec![])
                } else {
                    self.ruler_guide_targets()
                };
                let (x, y) = self.snap_point((rect.x, rect.y), Some(size.id));
                let snapped = super::boundary_layout::snap_boundary_rect(
                    rect,
                    &boundaries,
                    threshold,
                    super::boundary_layout::BoundarySnap {
                        exclude: Some(size.id),
                        fallback: Rect { x, y, ..rect },
                        corner: None,
                        from_centre: false,
                        x_guides: &x_guides,
                        y_guides: &y_guides,
                    },
                );
                size.x = snapped.x;
                size.y = snapped.y;
                let (placements, reference) =
                    super::boundary_layout::place(self.session.project(), *page, &size);
                vec![Command::SetCanvasLayout {
                    placements,
                    reference,
                }]
            }
            DragItem::Reference(item) => vec![Command::UpdateReferenceItem {
                item_id: item.id,
                rect: Some(Rect {
                    x: item.rect.x + dx,
                    y: item.rect.y + dy,
                    ..item.rect
                }),
                text: None,
                url: None,
                title: None,
                color: None,
            }],
            DragItem::Draw(_) => vec![],
        }
    }
    pub(super) fn finish_draw(
        &mut self,
        tool: &str,
        drag: &Drag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let click = drag.dx.abs() + drag.dy.abs() < 4.;
        let mut rect = if tool == "boundary" && !click {
            self.boundary_draw_rect(drag)
        } else {
            self.drawn(drag)
        };
        let (x, y) = (rect.x, rect.y);
        if tool == "boundary" {
            let (prefix, output, kind, default_width, default_height) = match self.boundary_kind {
                "slide" => ("Slide", OutputType::Slide, BoundaryKind::Screen, 1920., 1080.),
                "image" => ("Image", OutputType::Image, BoundaryKind::Screen, 1080., 1080.),
                _ => ("Page", OutputType::Webpage, BoundaryKind::Page, 1440., 900.),
            };
            if click {
                rect.width = default_width;
                rect.height = default_height;
            }
            let page_id = Uuid::new_v4();
            let size_id = Uuid::new_v4();
            let size = PageSize {
                id: size_id,
                label: desegnos_core::size_label(rect.width as u32).into(),
                width: rect.width.round().clamp(1., 40000.) as u32,
                height: rect.height.round().clamp(1., 40000.) as u32,
                kind,
                x: rect.x,
                y: rect.y,
                elements: Default::default(),
                code: None,
            };
            let command = super::layers::boundary_command(
                self.session.project(),
                prefix,
                output,
                page_id,
                size,
            );
            self.execute(command, cx);
            self.select_boundary_size(page_id, size_id, cx);
        } else if tool == "note" {
            if click {
                rect.width = 260.;
                rect.height = 160.;
            }
            let id = Uuid::new_v4();
            self.execute(
                Command::AddReferenceItem {
                    item: ReferenceItem {
                        id,
                        rect,
                        kind: ReferenceKind::Note {
                            text: String::new(),
                        },
                    },
                    picture_data_uri: None,
                },
                cx,
            );
            self.reference = Some(id);
            self.clear_elements();
        } else if tool == "request" {
            let boundary = self.boundary_at(x, y);
            let picked = self.painted_hit_at(x, y);
            if click {
                if drag.modifiers.shift {
                    let target = picked
                        .map(|(page, id, size)| RequestTarget::Element {
                            page,
                            size: Some(size),
                            id,
                        })
                        .or_else(|| {
                            boundary.map(|(page, size)| RequestTarget::Boundary {
                                page,
                                size: Some(size.id),
                            })
                        });
                    if let Some(target) = target {
                        self.toggle_request_draft_target(target, window, cx);
                    }
                    return;
                }
                self.selected = picked;
                self.additional.clear();
                self.boundary = boundary.map(|(p, s)| (p, s.id));
                self.cache.remove("request-area");
                self.cache.remove("request-targets");
                self.cache.remove("editing-request");
                if let Some((page, element, size)) = picked {
                    self.open_element_request(page, element, size, window, cx);
                    return;
                }
            } else {
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                let size = boundary.as_ref().map(|(_, size)| size.id);
                let (start_x, start_y) = self.snap_point((rect.x, rect.y), size);
                let (end_x, end_y) =
                    self.snap_point((rect.x + rect.width, rect.y + rect.height), size);
                let rect = Rect {
                    x: start_x,
                    y: start_y,
                    width: (end_x - start_x).max(1.),
                    height: (end_y - start_y).max(1.),
                };
                let points = drag
                    .points
                    .iter()
                    .map(|point| {
                        let (x, y) = self.snap_point((point.x, point.y), size);
                        desegnos_core::RequestPoint { x, y }
                    })
                    .collect::<Vec<_>>();
                let shape = match self.request_shape {
                    "ellipse" => RequestShape::Ellipse { rect },
                    "freehand" if points.len() >= 3 => RequestShape::Freehand { points },
                    _ => RequestShape::Rect { rect },
                };
                self.begin_request_area(shape, cx);
            }
            if click {
                self.begin_request_on_selection(cx);
            }
            if self.request_draft.is_some() {
                return;
            }
        } else if tool == "insert" {
            self.place_armed_element(rect, click, cx);
            return;
        } else if tool == "text"
            && let Some((page, size)) = self.boundary_at(x, y)
        {
            self.begin_text_draft(page, size, rect, click, cx);
        } else {
            let kind = match tool {
                "text" => ElementKind::Text,
                "ellipse" => ElementKind::Ellipse,
                "line" => ElementKind::Line,
                _ => ElementKind::Box,
            };
            if click {
                let (w, h) = desegnos_core::default_element_size(&kind);
                rect.width = w as f64;
                rect.height = (h as f64).max(1.);
            }
            let rotation = if tool == "line" && !click {
                let (line, rotation) = self.drawn_line(drag);
                rect = line;
                rotation
            } else {
                0.
            };
            if tool == "line" && click {
                rect.height = 0.;
            }
            let target = self.boundary_at(x, y);
            let page = target
                .as_ref()
                .and_then(|(page, _)| self.session.project().page(*page).ok());
            let mut element = empty_element(kind.clone(), rect);
            element.rotation = rotation;
            if kind == ElementKind::Text {
                let output = page.map(|p| p.output).unwrap_or_default();
                element.style.text_style.size = new_text_size(output);
                if let Some(colour) = self.picked("text").flatten() {
                    element.style.text_style.color = colour;
                }
            } else if matches!(kind, ElementKind::Box | ElementKind::Ellipse) {
                let background = page
                    .map(|page| page.background.clone())
                    .unwrap_or_else(|| "#ffffff".into());
                element.style.fill = self.shape_fill(&background);
                element.style.stroke.color = self
                    .picked("stroke")
                    .unwrap_or_else(|| Some(BORDER_COLOUR.into()));
                element.style.stroke.width = if kind == ElementKind::Box { 1. } else { 0. };
            } else if kind == ElementKind::Line {
                element.style.stroke.color = self
                    .picked("stroke")
                    .unwrap_or_else(|| Some(TEXT_COLOUR.into()));
                element.style.stroke.width = 2.;
            }
            if page.is_some_and(|page| page.color_scheme() == "dark") {
                element.style.text_style.color = DARK_TEXT_COLOUR.into();
                if element.style.stroke.color.as_deref() == Some(TEXT_COLOUR) {
                    element.style.stroke.color = Some(DARK_TEXT_COLOUR.into());
                }
            }
            let id = element.id;
            if let Some((page, size)) = target {
                element.rect.x -= size.x;
                element.rect.y -= size.y;
                let index = self.insertion_index(page, size.id);
                self.execute(
                    Command::InsertElements {
                        page_id: page,
                        parent_id: None,
                        index,
                        elements: vec![element],
                        picture_data_uri: None,
                        size_id: Some(size.id),
                    },
                    cx,
                );
                self.set_selected_element((page, id, size.id));
                self.reference = None;
                self.boundary = Some((page, size.id));
                self.focus_text = kind == ElementKind::Text;
            } else {
                let reference_rect = if kind == ElementKind::Line && click {
                    Rect { height: 1., ..rect }
                } else if kind == ElementKind::Line {
                    self.drawn(drag)
                } else {
                    rect
                };
                if kind == ElementKind::Line {
                    let mut group = empty_element(
                        ElementKind::Group,
                        Rect {
                            x: 0.,
                            y: 0.,
                            width: reference_rect.width,
                            height: reference_rect.height,
                        },
                    );
                    group.name = Some("Line".into());
                    element.rect.x = (reference_rect.width - element.rect.width) / 2.;
                    element.rect.y = reference_rect.height / 2. - 0.5;
                    group.children.push(element);
                    element = group;
                }
                let item = ReferenceItem {
                    id: Uuid::new_v4(),
                    rect: reference_rect,
                    kind: ReferenceKind::Element {
                        element: Box::new(element),
                    },
                };
                self.reference = Some(item.id);
                self.execute(
                    Command::AddReferenceItem {
                        item,
                        picture_data_uri: None,
                    },
                    cx,
                );
                self.clear_elements();
            }
        }
        self.tool = "select";
    }
}

fn clear_transient_tool_state(
    tool: &'static str,
    polygon_points: &mut Vec<desegnos_core::RequestPoint>,
    request_cursor: &mut Option<desegnos_core::RequestPoint>,
    pointer_start: &mut Option<desegnos_core::PointerSource>,
    cache: &mut BTreeMap<String, Value>,
) {
    polygon_points.clear();
    *request_cursor = None;
    *pointer_start = None;
    if tool != "insert" {
        cache.remove("insert-kind");
    }
    cache.remove("select-rotate-drag");
    cache.remove("corner-radius-drag");
    cache.remove("image-crop");
    cache.remove("file-drop-target");
}

pub(super) fn sync_drag_copies(drag: &mut Drag) {
    if drag.modifiers.alt
        && drag.resize.is_none()
        && !drag.pan
        && !drag.zoom
        && !drag.origins.is_empty()
    {
        if drag.copies.is_empty() {
            drag.copies = transform::copied_hits(&drag.origins);
        }
    } else if !drag.copies.is_empty() {
        drag.copies.clear();
    }
}

pub(super) fn drag_cursor_style(
    drag: Option<&Drag>,
    hold_pan: bool,
    hold_zoom: bool,
) -> Option<CursorStyle> {
    if drag.is_some_and(|d| d.pan) {
        return Some(CursorStyle::ClosedHand);
    }
    if hold_pan {
        return Some(CursorStyle::OpenHand);
    }
    if hold_zoom || drag.is_some_and(|d| d.zoom) {
        return Some(CursorStyle::ResizeLeftRight);
    }
    if let Some(dir) = drag.and_then(|d| d.resize) {
        return Some(AppView::resize_cursor(dir));
    }
    if drag.is_some_and(|d| d.modifiers.alt && !d.copies.is_empty()) {
        return Some(CursorStyle::DragCopy);
    }
    if drag.is_some_and(|d| {
        !d.origins.is_empty()
            || d.item
                .as_ref()
                .is_some_and(|item| !matches!(item, DragItem::Draw(_)))
    }) {
        return Some(CursorStyle::ClosedHand);
    }
    if drag.is_some() {
        return Some(CursorStyle::Crosshair);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{clear_transient_tool_state, drag_cursor_style, sync_drag_copies};
    use crate::app::{Drag, DragItem, ElementHandle, Hit};
    use desegnos_core::{ElementKind, PointerSource, Rect, RequestPoint, empty_element};
    use gpui::{CursorStyle, Modifiers, Point, px};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn sample_hit() -> Hit {
        let rect = Rect {
            x: 10.,
            y: 20.,
            width: 80.,
            height: 40.,
        };
        let element = empty_element(ElementKind::Box, rect);
        Hit {
            page: Uuid::nil(),
            size: Uuid::nil(),
            element: ElementHandle::owned(element),
            rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        }
    }

    fn base_drag() -> Drag {
        Drag {
            modifiers: Modifiers::default(),
            item: None,
            points: vec![],
            start: Point::new(px(0.), px(0.)),
            camera: [0., 0., 1.],
            origins: vec![],
            copies: vec![],
            references: vec![],
            toggle: None,
            toggle_item: None,
            click_select: None,
            resize: None,
            marquee: false,
            pan: false,
            zoom: false,
            dx: 0.,
            dy: 0.,
        }
    }

    #[test]
    fn normal_move_shows_closed_hand_and_alt_shows_drag_copy() {
        let mut drag = base_drag();
        drag.origins = vec![sample_hit()];
        sync_drag_copies(&mut drag);
        assert!(drag.copies.is_empty());
        assert_eq!(
            drag_cursor_style(Some(&drag), false, false),
            Some(CursorStyle::ClosedHand)
        );

        drag.modifiers.alt = true;
        sync_drag_copies(&mut drag);
        assert_eq!(drag.copies.len(), 1);
        assert_eq!(
            drag_cursor_style(Some(&drag), false, false),
            Some(CursorStyle::DragCopy)
        );

        drag.modifiers.alt = false;
        sync_drag_copies(&mut drag);
        assert!(drag.copies.is_empty());
        assert_eq!(
            drag_cursor_style(Some(&drag), false, false),
            Some(CursorStyle::ClosedHand)
        );
    }

    #[test]
    fn drawing_tools_show_crosshair_and_space_pan_distinguishes_hover_from_drag() {
        for tool in [
            "rectangle",
            "text",
            "ellipse",
            "line",
            "boundary",
            "request",
            "note",
            "insert",
        ] {
            let mut drag = base_drag();
            drag.item = Some(DragItem::Draw(tool));
            assert_eq!(
                drag_cursor_style(Some(&drag), false, false),
                Some(CursorStyle::Crosshair),
                "{tool}"
            );
        }

        assert_eq!(drag_cursor_style(None, true, false), Some(CursorStyle::OpenHand));
        let mut pan_drag = base_drag();
        pan_drag.pan = true;
        assert_eq!(
            drag_cursor_style(Some(&pan_drag), true, false),
            Some(CursorStyle::ClosedHand)
        );
    }

    #[test]
    fn switching_tools_clears_polygon_pointer_and_armed_insert_state() {
        let mut polygon_points = vec![RequestPoint { x: 1., y: 2. }];
        let mut request_cursor = Some(RequestPoint { x: 3., y: 4. });
        let mut pointer_start = Some(PointerSource::Boundary {
            page_id: Uuid::nil(),
            size_id: None,
        });
        let mut cache: BTreeMap<String, Value> = BTreeMap::from([
            ("insert-kind".into(), json!("button")),
            ("corner-radius-drag".into(), json!({"corner": "tl"})),
            ("image-crop".into(), json!({"dragging": false})),
        ]);

        clear_transient_tool_state(
            "select",
            &mut polygon_points,
            &mut request_cursor,
            &mut pointer_start,
            &mut cache,
        );
        assert!(polygon_points.is_empty());
        assert!(request_cursor.is_none());
        assert!(pointer_start.is_none());
        assert!(!cache.contains_key("insert-kind"));
        assert!(!cache.contains_key("corner-radius-drag"));
        assert!(!cache.contains_key("image-crop"));
    }
}
