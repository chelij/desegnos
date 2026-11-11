use super::*;
use desegnos_core::{PendingRequest, ReferenceItem, ReferenceKind, RequestShape, RequestTarget};

impl AppView {
    pub(super) fn paste_canvas_data(
        &mut self,
        data: Value,
        duplicate: bool,
        cx: &mut Context<Self>,
    ) {
        let parsed = (|| -> Result<_, serde_json::Error> {
            Ok((
                serde_json::from_value::<Vec<Element>>(data["elements"].clone())?,
                serde_json::from_value::<Vec<ReferenceItem>>(
                    data.get("reference").cloned().unwrap_or(json!([])),
                )?,
                serde_json::from_value::<Vec<PendingRequest>>(
                    data.get("requests").cloned().unwrap_or(json!([])),
                )?,
                serde_json::from_value::<BTreeMap<Uuid, String>>(data["pictures"].clone())?,
            ))
        })();
        let (mut elements, mut reference, mut requests, pictures) = match parsed {
            Ok(value) => value,
            Err(_) => {
                self.error = Some("The copied canvas items could not be read.".into());
                cx.notify();
                return;
            }
        };
        let target = self
            .selected
            .map(|(p, _, s)| (p, s))
            .or(self.boundary)
            .or_else(|| {
                self.session
                    .project()
                    .pages
                    .first()
                    .and_then(|p| p.sizes.first().map(|s| (p.id, s.id)))
            });
        if !elements.is_empty() && target.is_none() {
            self.error = Some("Add a boundary before pasting layers.".into());
            cx.notify();
            return;
        }
        let boundary = target.and_then(|(p, s)| self.session.project().page(p).ok()?.size(s));
        let mut left = f64::INFINITY;
        let mut top = f64::INFINITY;
        for rect in elements
            .iter()
            .map(|e| e.rect)
            .chain(reference.iter().map(|r| r.rect))
            .chain(
                requests
                    .iter()
                    .filter_map(|r| r.area.as_ref().map(|a| a.shape.bounds())),
            )
        {
            left = left.min(rect.x);
            top = top.min(rect.y);
        }
        if !left.is_finite() {
            left = 0.;
            top = 0.;
        }
        let origin = if duplicate {
            (left + 16., top + 16.)
        } else if let Some(size) = boundary {
            (size.x + 40., size.y + 40.)
        } else {
            (
                (200. - self.camera[0]) / self.camera[2],
                (200. - self.camera[1]) / self.camera[2],
            )
        };
        let delta = (origin.0 - left, origin.1 - top);
        let cross_project = data["projectId"] != json!(self.session.project().id);
        let mut ids = BTreeMap::new();
        fn renew(element: &mut Element, ids: &mut BTreeMap<Uuid, Uuid>, cross_project: bool) {
            let source = element.id;
            element.id = Uuid::new_v4();
            ids.insert(source, element.id);
            if cross_project {
                element.style.references = Default::default();
            }
            for child in &mut element.children {
                renew(child, ids, cross_project);
            }
        }
        let mut selected = BTreeSet::new();
        for element in &mut elements {
            renew(element, &mut ids, cross_project);
            element.rect.x += delta.0 - boundary.map_or(0., |s| s.x);
            element.rect.y += delta.1 - boundary.map_or(0., |s| s.y);
            if let Some((page, size)) = target {
                selected.insert((page, element.id, size));
            }
        }
        let mut items = BTreeSet::new();
        for item in &mut reference {
            let source = item.id;
            item.id = Uuid::new_v4();
            ids.insert(source, item.id);
            item.rect.x += delta.0;
            item.rect.y += delta.1;
            if let ReferenceKind::Element { element, size } = &mut item.kind {
                renew(element, &mut ids, cross_project);
                if cross_project {
                    *size = None;
                }
            }
            items.insert(CanvasItem::Reference(item.id));
        }
        for request in &mut requests {
            request.id = Uuid::new_v4();
            request.boundary_retry_order.clear();
            request.targets = request
                .targets
                .iter()
                .filter_map(|source| match source {
                    RequestTarget::Element { id, .. } if ids.contains_key(id) => {
                        target.map(|(page, size)| RequestTarget::Element {
                            page,
                            size: Some(size),
                            id: ids[id],
                        })
                    }
                    RequestTarget::Reference { id } if ids.contains_key(id) => {
                        Some(RequestTarget::Reference { id: ids[id] })
                    }
                    RequestTarget::Boundary { .. } if cross_project => {
                        target.map(|(page, size)| RequestTarget::Boundary {
                            page,
                            size: Some(size),
                        })
                    }
                    _ if !cross_project => Some(source.clone()),
                    _ => None,
                })
                .collect();
            if let Some(area) = &mut request.area {
                // Areas are stored in canvas coordinates, including when associated with a size.
                match &mut area.shape {
                    RequestShape::Rect { rect } | RequestShape::Ellipse { rect } => {
                        rect.x += delta.0;
                        rect.y += delta.1;
                    }
                    RequestShape::Polygon { points } | RequestShape::Freehand { points } => {
                        for point in points {
                            point.x += delta.0;
                            point.y += delta.1;
                        }
                    }
                }
                if cross_project {
                    area.page = target.map(|t| t.0);
                    area.size = target.map(|t| t.1);
                }
            }
            items.insert(CanvasItem::Request(request.id));
        }
        self.execute(
            Command::PasteCanvas {
                insertions: if elements.is_empty() {
                    vec![]
                } else {
                    let (page_id, size_id) = target.unwrap();
                    vec![desegnos_core::CanvasInsertion {
                        page_id,
                        size_id: Some(size_id),
                        parent_id: None,
                        index: self
                            .session
                            .project()
                            .page(page_id)
                            .map(|p| p.elements.len())
                            .unwrap_or_default(),
                        elements,
                    }]
                },
                reference,
                requests,
                pictures,
            },
            cx,
        );
        self.selected = selected.pop_first();
        self.additional = selected;
        self.reference = items.iter().find_map(|item| {
            if let CanvasItem::Reference(id) = item {
                Some(*id)
            } else {
                None
            }
        });
        self.pointer = None;
        self.selected_items = items;
    }
}
