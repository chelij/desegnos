use super::*;
use desegnos_core::{
    BoundaryKind, OutputType, PageSize, ReferenceItem, ReferenceKind, RequestShape, RequestTarget,
};

/// New-layer colours, named as the reference canvas names them.
const SHAPE_FILL: &str = "#d9d9d9";
const BORDER_COLOUR: &str = "#d2d2d2";
const SURFACE_COLOUR: &str = "#ffffff";
const TEXT_COLOUR: &str = "#1a1a1a";
/// New text and lines take this on a dark page so they stay readable, as in the reference.
pub(super) const DARK_TEXT_COLOUR: &str = "#f2f2f2";

impl AppView {
    /// The fill a new shape starts with: the last one picked in Properties, like a paint
    /// program, unless it matches the boundary it is drawn into and would hide the shape.
    fn shape_fill(&self, background: &str) -> Option<String> {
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
    /// The fill, stroke and text colour last picked in Properties, applied to a layer that
    /// was not drawn: shapes take the fill and stroke, lines the stroke, text the text
    /// colour. `surface` is the fill of the box, or the page background, a new shape is
    /// drawn into, whose fill it must not repeat, as React's `withPickedColours` has it.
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
    /// New layers on a dark page start with light text and lines so they stay readable, as
    /// React's `forBackground` does.
    pub(super) fn for_background(
        mut element: Element,
        page: Option<&desegnos_core::Page>,
    ) -> Element {
        if !page.is_some_and(|page| page.color_scheme() == "dark") {
            return element;
        }
        // On a dark page the default button turns light so it does not disappear.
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
    /// Switch tools, dropping the request draft when the request tool is left.
    pub(super) fn set_tool(&mut self, tool: &'static str) {
        self.tool = tool;
        if tool != "request" && self.request_draft.take().is_some() {
            self.fields.reset("request-draft");
        }
    }
    pub(super) fn begin_item_drag(&mut self, e: &MouseDownEvent, item: DragItem) {
        let origins = if matches!(item, DragItem::Reference(_)) {
            self.selection()
        } else {
            vec![]
        };
        let copies = transform::copied_hits(&origins);
        self.drag = Some(Drag {
            modifiers: e.modifiers,
            item: Some(item.clone()),
            points: vec![desegnos_core::RequestPoint {
                x: (f64::from(e.position.x) - self.camera[0]) / self.camera[2],
                y: (f64::from(e.position.y) - self.camera[1]) / self.camera[2],
            }],
            start: e.position,
            camera: self.camera,
            origins,
            copies,
            references: if matches!(item, DragItem::Reference(_)) {
                self.selected_references()
            } else {
                vec![]
            },
            reference_copies: if matches!(item, DragItem::Reference(_)) {
                self.reference_copies()
            } else {
                vec![]
            },
            toggle: None,
            toggle_item: None,
            resize: None,
            marquee: false,
            pan: false,
            zoom: false,
            dx: 0.,
            dy: 0.,
        });
    }
    pub(super) fn item_gesture(&self, item: &DragItem, drag: &Drag) -> Vec<Command> {
        let dx = drag.dx / drag.camera[2];
        let dy = drag.dy / drag.camera[2];
        match item {
            DragItem::Boundary(page, size) | DragItem::BoundaryResize(page, size) => {
                let mut size = size.clone();
                let boundaries = if drag.modifiers.control || drag.modifiers.platform {
                    vec![]
                } else {
                    super::boundary_layout::boundary_rects(self.session.project())
                };
                let threshold = 6. / drag.camera[2];
                if matches!(item, DragItem::BoundaryResize(..)) {
                    let rect = Rect {
                        x: size.x,
                        y: size.y,
                        width: (size.width as f64 + dx).max(1.),
                        height: (size.height as f64 + dy).max(1.),
                    };
                    let snapped = super::boundary_layout::snap_boundary_rect(
                        rect,
                        &boundaries,
                        threshold,
                        super::boundary_layout::BoundarySnap {
                            exclude: Some(size.id),
                            fallback: rect,
                            corner: Some((true, true)),
                            from_centre: false,
                        },
                    );
                    size.width = snapped.width.round().clamp(1., 40000.) as u32;
                    size.height = snapped.height.round().clamp(1., 40000.) as u32;
                } else {
                    let rect = Rect {
                        x: size.x + dx,
                        y: size.y + dy,
                        width: size.width as f64,
                        height: size.height as f64,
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
                        },
                    );
                    size.x = snapped.x;
                    size.y = snapped.y;
                }
                let (placements, reference) =
                    super::boundary_layout::place(self.session.project(), *page, &size);
                if matches!(item, DragItem::BoundaryResize(..)) {
                    vec![Command::UpdatePageSize {
                        page_id: *page,
                        size_id: size.id,
                        label: None,
                        width: Some(size.width),
                        height: Some(size.height),
                        kind: None,
                        moves: placements,
                        reference,
                    }]
                } else {
                    vec![Command::SetCanvasLayout {
                        placements,
                        reference,
                    }]
                }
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
            DragItem::RequestArea(id, area) | DragItem::RequestResize(id, area, _) => {
                let shape = match item {
                    DragItem::RequestResize(_, _, corner) => super::request_geometry::resized(
                        &area.shape,
                        *corner,
                        (dx, dy),
                        drag.modifiers.shift,
                        drag.modifiers.alt,
                    ),
                    _ => super::request_geometry::translated(&area.shape, dx, dy),
                };
                let Some(mut request) = self.request_with_area(*id) else {
                    return vec![];
                };
                request.area = Some(desegnos_core::RequestArea {
                    shape,
                    ..area.clone()
                });
                vec![Command::UpdateRequest { request }]
            }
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
            };
            let (moves, reference) =
                super::boundary_layout::place(self.session.project(), Uuid::nil(), &size);
            let name = super::layers::next_boundary_name(self.session.project(), prefix);
            let path = super::layers::new_page_path(self.session.project(), &name);
            self.execute(
                Command::CreateBoundary {
                    page: desegnos_core::Page {
                        id: page_id,
                        name,
                        path,
                        included: true,
                        output,
                        sizes: vec![size],
                        background: "#ffffff".into(),
                        elements: vec![],
                    },
                    after_page_id: None,
                    moves,
                    reference,
                },
                cx,
            );
            // The new boundary stays selected, so Properties shows its Page section.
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
            self.selected = None;
            self.additional.clear();
            self.selected_items.clear();
        } else if tool == "request" {
            let boundary = self.boundary_at(x, y);
            let picked = self
                .hits
                .iter()
                .rev()
                .find(|h| {
                    h.painted
                        && x >= h.rect.x
                        && y >= h.rect.y
                        && x <= h.rect.x + h.rect.width
                        && y <= h.rect.y + h.rect.height
                })
                .map(|h| (h.page, h.element.id, h.size));
            if click {
                // Shift-click picks the layer into the open draft instead of replacing its scope:
                // the draft keeps the text typed so far and the keyboard focus of its field.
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
                // The draft asks about exactly what this click picked, never about the layers an
                // earlier gesture left in the selection.
                self.selected = picked;
                self.additional.clear();
                self.boundary = boundary.map(|(p, s)| (p, s.id));
                self.cache.remove("request-area");
                self.cache.remove("request-targets");
                self.cache.remove("editing-request");
            } else {
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                // The grid frames the request area, as the reference request tool does.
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
            // The tool stays armed while its draft is open, so the next click can extend it.
            if self.request_draft.is_some() {
                return;
            }
        } else if tool == "text"
            && let Some((page, size)) = self.boundary_at(x, y)
        {
            // Text is typed where it is placed: the draft becomes a layer, sized to its text,
            // when the typing is committed.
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
                // A box is outlined; an ellipse starts with no border, as in the reference. A
                // stroke picked in Properties wins, as it does for a line.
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
            // On a dark page new layers start with light text and lines, as in the reference.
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
                let index = self
                    .session
                    .project()
                    .page(page)
                    .map(|p| p.elements.len())
                    .unwrap_or(0);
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
                self.selected = Some((page, id, size.id));
                self.additional.clear();
                self.selected_items.clear();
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
                        size: None,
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
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
            }
        }
        self.tool = "select";
    }
}
