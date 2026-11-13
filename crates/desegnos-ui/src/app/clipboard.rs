use super::paste::PasteTarget;
use super::*;
const PREFIX: &str = "desegnos-layers:";

/// The HTML-capable system clipboard. It lives as long as the app: on X11 a copy is served
/// by its owner, so dropping the handle right after writing would lose what was copied.
fn with_system_clipboard<R>(use_it: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R> {
    static CLIPBOARD: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);
    let mut slot = CLIPBOARD.lock().ok()?;
    if slot.is_none() {
        *slot = arboard::Clipboard::new().ok();
    }
    slot.as_mut().map(use_it)
}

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
    pub(super) fn paste_linked(
        &mut self,
        data: Value,
        target: Option<PasteTarget>,
        cx: &mut Context<Self>,
    ) {
        if data["projectId"] != json!(self.session.project().id) {
            self.error =
                Some("Linked copies belong to one project. Paste an independent copy here.".into());
            cx.notify();
            return;
        }
        let Some(target) = target else {
            return;
        };
        let (page, size_id) = (target.page, target.size);
        let Some(size) = self
            .session
            .project()
            .page(page)
            .ok()
            .and_then(|page| page.size(size_id))
        else {
            return;
        };
        let (size_x, size_y) = (size.x, size.y);
        // A copy lands in the selected box, as React's `pasteTarget` decides, after the
        // layers already in it. Its rect is local to that box, measured inside the boundary.
        let parent = target.parent;
        let (parent_x, parent_y) = if parent.is_some() {
            target.origin
        } else {
            (0., 0.)
        };
        let index = match parent {
            Some(id) => self
                .session
                .project()
                .page(page)
                .ok()
                .and_then(|page| super::project_panels::find_element(&page.elements, id))
                .map(|element| element.children.len())
                .unwrap_or_default(),
            None => self
                .session
                .project()
                .page(page)
                .map(|p| p.elements.len())
                .unwrap_or_default(),
        };
        let step = self.paste_offset();
        let origins = super::paste::clipboard_origins(&data);
        let mut items = vec![];
        for (position, (id, element)) in data["sources"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .zip(data["elements"].as_array().cloned().unwrap_or_default())
            .enumerate()
        {
            let (Ok(source_id), Ok(element)) = (
                serde_json::from_value::<Uuid>(id.clone()),
                serde_json::from_value::<Element>(element),
            ) else {
                continue;
            };
            // The copy keeps its place beside the layer it came from, as React does.
            let origin = origins
                .get(position)
                .copied()
                .flatten()
                .unwrap_or((size_x, size_y));
            items.push(desegnos_core::LinkedPasteInstance {
                id: Uuid::new_v4(),
                source_id,
                page_id: page,
                parent_id: parent,
                index: index + items.len(),
                rect: Rect {
                    x: element.rect.x - origin.0 + step - parent_x,
                    y: element.rect.y - origin.1 + step - parent_y,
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
        let roots = hits
            .iter()
            .filter(|h| {
                !hits.iter().any(|other| {
                    other.page == h.page
                        && other.size == h.size
                        && descendant(&other.element, h.element.id)
                })
            })
            .map(|h| {
                let mut element = h.element.clone();
                let local = element.rect;
                element.rect.x = h.rect.x;
                element.rect.y = h.rect.y;
                let origin = self
                    .session
                    .project()
                    .page(h.page)
                    .ok()
                    .and_then(|page| page.size(h.size))
                    .map_or((0., 0.), |size| (size.x, size.y));
                (element, (h.page, h.parent, h.index, local), origin)
            })
            .collect::<Vec<_>>();
        // Each layer keeps the origin of the boundary it was copied from, and a new copy
        // starts the 16px paste run over.
        let origins = roots
            .iter()
            .map(|(_, _, origin)| json!([origin.0, origin.1]))
            .collect::<Vec<_>>();
        let mut elements = Vec::with_capacity(roots.len());
        let mut places = Vec::with_capacity(roots.len());
        for (element, (page, parent, index, local), origin) in roots {
            elements.push(element);
            places.push((page, parent, index, local, origin));
        }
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
        // React's portable payload: each copy's canvas place as `world`, inside the boundary
        // it was taken from as `boundaryOrigin`, so another window can localise it again.
        let layers = elements
            .iter()
            .zip(&places)
            .map(|(element, (page, parent, index, local, origin))| {
                json!({
                    "id": element.id,
                    "pageId": page,
                    "parentId": parent,
                    "index": index,
                    "element": element,
                    "boundaryOrigin": {"x": origin.0, "y": origin.1},
                    "world": {"x": element.rect.x, "y": element.rect.y, "width": element.rect.width, "height": element.rect.height},
                    "rect": {"x": local.x, "y": local.y, "width": local.width, "height": local.height},
                })
            })
            .collect::<Vec<_>>();
        let data = json!({"format":"desegnos-native-canvas","version":1,"marker":marker,"elements":elements,"origins":origins,"reference":reference,"requests":requests,"pictures":pictures,"projectId":self.session.project().id,"sources":elements.iter().map(|h|h.id).collect::<Vec<_>>()});
        self.cache.insert("clipboard".into(), data.clone());
        let value = json!({"format":"desegnos-canvas","version":1,"projectId":self.session.project().id,"layers":layers,"reference":reference,"requests":requests,"pictures":pictures});
        let written = with_system_clipboard(|clipboard| {
            clipboard
                .set_html(
                    super::paste::clipboard_html(&value, &text),
                    Some(text.clone()),
                )
                .is_ok()
        }) == Some(true);
        // Without an HTML-capable clipboard, the native metadata entry keeps in-window copies
        // working as before.
        if !written {
            cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, data));
        }
        if cut {
            self.delete_selection(cx);
        }
    }
    pub(super) fn paste(&mut self, duplicate: bool, window: &Window, cx: &mut Context<Self>) {
        if duplicate {
            self.copy_selection(false, cx);
        }
        let clipboard = cx.read_from_clipboard();
        let text = clipboard.as_ref().and_then(|clipboard| clipboard.text());
        // React reads `text/html` first, so a copy from another window wins over images and
        // plain text; the native metadata entry stays as the fallback.
        let html = with_system_clipboard(|clipboard| clipboard.get().html().ok()).flatten();
        let portable = html
            .as_deref()
            .and_then(super::paste::read_canvas_clipboard);
        // A duplicate pastes exactly what it just copied, whatever the system clipboard says.
        let copied = duplicate
            .then(|| self.cache.get("clipboard").cloned())
            .flatten();
        let portable = portable.filter(|_| copied.is_none());
        let data = copied
            .or_else(|| portable.as_ref().and_then(super::paste::canvas_data))
            .or_else(|| {
                let metadata = clipboard
                    .as_ref()?
                    .metadata()
                    .filter(|m| m.len() <= 64 * 1024 * 1024)?;
                serde_json::from_str::<Value>(metadata)
                    .ok()
                    .filter(|v| v["format"] == "desegnos-native-canvas" && v["version"] == 1)
                    .or_else(|| {
                        let text = text.as_deref().filter(|text| text.starts_with(PREFIX))?;
                        self.cache
                            .get("clipboard")
                            .filter(|v| v["marker"] == text)
                            .cloned()
                    })
            });
        if portable.is_some() && data.is_none() {
            self.error = Some("The copied canvas items could not be read.".into());
            cx.notify();
            return;
        }
        if let Some(data) = data {
            let target = self.paste_target(window);
            // A plain paste follows the saved choice only while the copied layers are still
            // this project's; anything else pastes independent copies.
            if !duplicate && self.pastes_linked_by_default() && self.clipboard_is_live(&data) {
                self.paste_linked(data, target, cx);
            } else {
                self.paste_canvas_data(data, duplicate, target, cx);
            }
            return;
        }
        let Some(clipboard) = clipboard else {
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
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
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
