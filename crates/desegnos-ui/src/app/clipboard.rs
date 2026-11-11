use super::*;
const PREFIX: &str = "desegnos-layers:";

impl AppView {
    pub(super) fn copy_style(&mut self, cx: &mut Context<Self>) {
        if let Some(hit) = self.hit() {
            self.cache.insert(
                "style-clipboard".into(),
                json!({"projectId":self.session.project().id,"style":hit.element.style}),
            );
            cx.notify();
        }
    }
    pub(super) fn paste_style(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.cache.get("style-clipboard").cloned() else {
            return;
        };
        let Ok(mut style) =
            serde_json::from_value::<desegnos_core::ElementStyle>(data["style"].clone())
        else {
            return;
        };
        if data["projectId"] != json!(self.session.project().id) {
            style.references = Default::default();
        }
        for hit in self.selection() {
            self.execute(
                Command::UpdateElements {
                    page_id: hit.page,
                    patches: vec![ElementPatch {
                        id: hit.element.id,
                        size_id: Some(hit.size),
                        all_sizes: self.edit_all_sizes,
                        style: Some(style.clone()),
                        ..Default::default()
                    }],
                },
                cx,
            );
        }
    }
    pub(super) fn paste_linked(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.cache.get("clipboard").cloned() else {
            return;
        };
        if data["projectId"] != json!(self.session.project().id) {
            self.error =
                Some("Linked copies belong to one project. Paste an independent copy here.".into());
            cx.notify();
            return;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        let metadata = clipboard
            .metadata()
            .and_then(|m| serde_json::from_str::<Value>(m).ok());
        if metadata
            .as_ref()
            .is_none_or(|m| m["marker"] != data["marker"])
        {
            return;
        }
        let target = self
            .selected
            .map(|(p, _, _)| p)
            .or_else(|| self.boundary.map(|(p, _)| p));
        let Some(page) = target else { return };
        let size = self
            .boundary
            .filter(|(p, _)| *p == page)
            .map(|(_, s)| s)
            .or_else(|| self.selected.map(|(_, _, s)| s));
        let Some(size) = self.session.project().page(page).ok().and_then(|p| {
            p.sizes
                .iter()
                .find(|s| Some(s.id) == size)
                .or_else(|| p.sizes.first())
        }) else {
            return;
        };
        let mut items = vec![];
        for (id, element) in data["sources"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .zip(data["elements"].as_array().cloned().unwrap_or_default())
        {
            let (Ok(source_id), Ok(element)) = (
                serde_json::from_value::<Uuid>(id.clone()),
                serde_json::from_value::<Element>(element),
            ) else {
                continue;
            };
            items.push(desegnos_core::LinkedPasteInstance {
                id: Uuid::new_v4(),
                source_id,
                page_id: page,
                parent_id: None,
                index: self
                    .session
                    .project()
                    .page(page)
                    .map(|p| p.elements.len())
                    .unwrap_or_default()
                    + items.len(),
                rect: Rect {
                    x: element.rect.x - size.x + 16.,
                    y: element.rect.y - size.y + 16.,
                    ..element.rect
                },
            });
        }
        if !items.is_empty() {
            self.execute(Command::PasteLinkedInstances { items }, cx);
        }
        self.panel = None;
    }
    pub(super) fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let hits = self.selection();
        let mut reference = self.selected_references();
        let mut requests = self
            .session
            .project()
            .requests
            .iter()
            .filter(|r| self.selected_items.contains(&CanvasItem::Request(r.id)))
            .cloned()
            .collect::<Vec<_>>();
        if hits.is_empty() && reference.is_empty() && requests.is_empty() {
            return;
        }
        fn descendant(e: &Element, id: Uuid) -> bool {
            e.children.iter().any(|c| c.id == id || descendant(c, id))
        }
        let mut elements = hits
            .iter()
            .filter(|h| {
                !hits.iter().any(|other| {
                    other.page == h.page
                        && other.size == h.size
                        && descendant(&other.element, h.element.id)
                })
            })
            .map(|h| {
                let mut e = h.element.clone();
                e.rect.x = h.rect.x;
                e.rect.y = h.rect.y;
                e
            })
            .collect::<Vec<_>>();
        let mut pictures = BTreeMap::new();
        fn collect(
            e: &mut Element,
            project: &Project,
            pictures: &mut BTreeMap<Uuid, String>,
        ) -> desegnos_core::Result<()> {
            e.overrides.clear();
            e.link = None;
            if let Some(id) = e.image
                && let Some((mime, bytes)) = project.picture_bytes(id)
            {
                let uri = desegnos_core::limits::image_data_uri(&mime, &bytes);
                let (id, uri) = Project::prepare_picture(&uri, e.rect.width.ceil().max(1.) as u32)?;
                e.image = Some(id);
                pictures.insert(id, uri);
            }
            for c in &mut e.children {
                collect(c, project, pictures)?;
            }
            Ok(())
        }
        for e in &mut elements {
            if let Err(error) = collect(e, self.session.project(), &mut pictures) {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        for item in &mut reference {
            let result = match &mut item.kind {
                desegnos_core::ReferenceKind::Element { element, .. } => {
                    collect(element, self.session.project(), &mut pictures)
                }
                desegnos_core::ReferenceKind::Image { picture, .. } => {
                    if let Some((mime, bytes)) = self.session.project().picture_bytes(*picture) {
                        let uri = desegnos_core::limits::image_data_uri(&mime, &bytes);
                        match Project::prepare_picture(&uri, item.rect.width.ceil().max(1.) as u32)
                        {
                            Ok((id, uri)) => {
                                *picture = id;
                                pictures.insert(id, uri);
                                Ok(())
                            }
                            Err(error) => Err(error),
                        }
                    } else {
                        Err(desegnos_core::Error(
                            "That picture is no longer available.".into(),
                        ))
                    }
                }
                _ => Ok(()),
            };
            if let Err(error) = result {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        for request in &mut requests {
            if request.area.is_none()
                && let [desegnos_core::RequestTarget::Element { page, size, id }] =
                    request.targets.as_slice()
                && let Some(hit) = self.hits.iter().find(|h| {
                    h.page == *page && h.element.id == *id && size.is_none_or(|s| s == h.size)
                })
            {
                request.area = Some(desegnos_core::RequestArea {
                    page: Some(*page),
                    size: *size,
                    shape: desegnos_core::RequestShape::Rect { rect: hit.rect },
                });
            }
        }
        let marker = format!("{PREFIX}{}", Uuid::new_v4());
        let text = elements
            .iter()
            .map(|e| e.name.clone().unwrap_or_else(|| e.text.clone()))
            .chain(reference.iter().map(|r| match &r.kind {
                desegnos_core::ReferenceKind::Note { text } => text.clone(),
                desegnos_core::ReferenceKind::Link { url, .. } => url.clone(),
                _ => "Reference".into(),
            }))
            .chain(requests.iter().map(|r| r.text.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        let data = json!({"format":"desegnos-native-canvas","version":1,"marker":marker,"elements":elements,"reference":reference,"requests":requests,"pictures":pictures,"projectId":self.session.project().id,"sources":elements.iter().map(|h|h.id).collect::<Vec<_>>()});
        self.cache.insert("clipboard".into(), data.clone());
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, data));
        if cut {
            self.delete_selection(cx);
        }
    }
    pub(super) fn paste(&mut self, duplicate: bool, cx: &mut Context<Self>) {
        if duplicate {
            self.copy_selection(false, cx);
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return;
        };
        for entry in clipboard.entries() {
            if let ClipboardEntry::Image(image) = entry
                && let Ok((width, height)) =
                    image::ImageReader::new(std::io::Cursor::new(&image.bytes))
                        .with_guessed_format()
                        .and_then(|r| r.into_dimensions().map_err(std::io::Error::other))
            {
                self.place_image(
                    desegnos_core::limits::image_data_uri(image.format.mime_type(), &image.bytes),
                    width,
                    height,
                    cx,
                );
                return;
            }
        }
        let Some(text) = clipboard.text() else { return };
        let data = clipboard
            .metadata()
            .filter(|m| m.len() <= 64 * 1024 * 1024)
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
            .filter(|v| v["format"] == "desegnos-native-canvas" && v["version"] == 1)
            .or_else(|| {
                text.starts_with(PREFIX)
                    .then(|| {
                        self.cache
                            .get("clipboard")
                            .filter(|v| v["marker"] == text)
                            .cloned()
                    })
                    .flatten()
            });
        if let Some(data) = data {
            // A plain paste follows the saved choice only while the copied layers are still
            // this project's; anything else pastes independent copies.
            if !duplicate && self.pastes_linked_by_default() && self.clipboard_is_live(&data) {
                self.paste_linked(cx);
            } else {
                self.paste_canvas_data(data, duplicate, cx);
            }
            return;
        }
        if !text.trim().is_empty() {
            let id = Uuid::new_v4();
            self.execute(
                Command::AddReferenceItem {
                    item: desegnos_core::ReferenceItem {
                        id,
                        rect: Rect {
                            x: (200. - self.camera[0]) / self.camera[2],
                            y: (200. - self.camera[1]) / self.camera[2],
                            width: 260.,
                            height: 160.,
                        },
                        kind: desegnos_core::ReferenceKind::Note { text },
                    },
                    picture_data_uri: None,
                },
                cx,
            );
            self.selected = None;
            self.additional.clear();
            self.selected_items.clear();
            self.reference = Some(id);
        }
    }
}
