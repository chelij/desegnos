use super::paste::PasteTarget;
use super::*;
const PREFIX: &str = "desegnos-layers:";

fn with_system_clipboard<R>(use_it: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R> {
    static CLIPBOARD: std::sync::Mutex<Option<arboard::Clipboard>> = std::sync::Mutex::new(None);
    let mut slot = CLIPBOARD.lock().ok()?;
    if slot.is_none() {
        *slot = arboard::Clipboard::new().ok();
    }
    slot.as_mut().map(use_it)
}

#[derive(Default)]
struct ClipboardPictures {
    ids: BTreeMap<(Uuid, u32), Uuid>,
    files: BTreeMap<Uuid, String>,
}

impl ClipboardPictures {
    fn prepare(
        &mut self,
        project: &Project,
        source: Uuid,
        width: f64,
    ) -> desegnos_core::Result<Option<Uuid>> {
        let key = (source, width.ceil().max(1.) as u32);
        if let Some(&id) = self.ids.get(&key) {
            return Ok(Some(id));
        }
        let Some((mime, bytes)) = project.picture_bytes(source) else {
            return Ok(None);
        };
        let uri = desegnos_core::limits::image_data_uri(&mime, &bytes);
        let (id, uri) = Project::prepare_picture(&uri, key.1)?;
        self.ids.insert(key, id);
        self.files.entry(id).or_insert(uri);
        Ok(Some(id))
    }

    fn collect(&mut self, element: &mut Element, project: &Project) -> desegnos_core::Result<()> {
        element.overrides.clear();
        element.link = None;
        if let Some(source) = element.image
            && let Some(id) = self.prepare(project, source, element.rect.width)?
        {
            element.image = Some(id);
        }
        for child in &mut element.children {
            self.collect(child, project)?;
        }
        Ok(())
    }
}

fn clipboard_roots(hits: &[Hit]) -> impl Iterator<Item = &Hit> {
    fn descendant(element: &Element, id: Uuid) -> bool {
        element.children.iter().any(|child| child.id == id || descendant(child, id))
    }
    fn collect(element: &Element, page: Uuid, size: Uuid, nested: &mut std::collections::HashSet<(Uuid, Uuid, Uuid)>) {
        for child in &element.children {
            nested.insert((page, size, child.id));
            collect(child, page, size, nested);
        }
    }
    let nested = (hits.len() > 64).then(|| {
        let mut nested = std::collections::HashSet::new();
        for hit in hits {
            collect(&hit.element, hit.page, hit.size, &mut nested);
        }
        nested
    });
    hits.iter().filter(move |hit| {
        if let Some(nested) = &nested {
            !nested.contains(&(hit.page, hit.size, hit.element.id))
        } else {
            !hits.iter().any(|other| {
                other.page == hit.page && other.size == hit.size
                    && descendant(&other.element, hit.element.id)
            })
        }
    })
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
            style.artwork_transform = hit.element.style.artwork_transform;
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
        if !self.clipboard_can_link(&data, target) {
            self.error = Some("Linked copies must stay in the same layout. Choose Unlinked to paste here.".into());
            cx.notify();
            return;
        }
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
        let parent = target.parent;
        let (parent_x, parent_y) = if parent.is_some() {
            target.origin
        } else {
            (0., 0.)
        };
        let index = match parent {
            Some(id) => super::project_panels::find_element(&size.elements, id)
                .map(|element| element.children.len())
                .unwrap_or_default(),
            None => size.elements.len(),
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
            self.execute(
                Command::PasteLayoutLinkedInstances { page_id: page, size_id, items },
                cx,
            );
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
        let roots = clipboard_roots(&hits)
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
        let mut prepared = ClipboardPictures::default();
        let project = self.session.project();
        for e in &mut elements {
            if let Err(error) = prepared.collect(e, project) {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        for item in &mut reference {
            let result = match &mut item.kind {
                desegnos_core::ReferenceKind::Element { element, .. } => {
                    prepared.collect(element, project)
                }
                desegnos_core::ReferenceKind::Image { picture, .. } => prepared
                    .prepare(project, *picture, item.rect.width)
                    .and_then(|prepared| {
                        *picture = prepared.ok_or_else(|| {
                            desegnos_core::Error("That picture is no longer available.".into())
                        })?;
                        Ok(())
                    }),
                _ => Ok(()),
            };
            if let Err(error) = result {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        let pictures = prepared.files;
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
        if !written {
            cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, data));
        }
        if cut {
            self.delete_selection(cx);
        }
    }
    pub(super) fn paste(&mut self, duplicate: bool, window: &Window, cx: &mut Context<Self>) {
        self.paste_with_link_preference(duplicate, self.pastes_linked_by_default(), window, cx);
    }

    pub(super) fn paste_with_link_preference(
        &mut self,
        duplicate: bool,
        prefer_linked: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if duplicate {
            self.copy_selection(false, cx);
        }
        let clipboard = cx.read_from_clipboard();
        let text = clipboard.as_ref().and_then(|clipboard| clipboard.text());
        let html = with_system_clipboard(|clipboard| clipboard.get().html().ok()).flatten();
        let portable = html
            .as_deref()
            .and_then(super::paste::read_canvas_clipboard);
        let copied = duplicate
            .then(|| self.cache.get("clipboard").cloned())
            .flatten();
        let portable = portable.filter(|_| copied.is_none());
        let had_portable = portable.is_some();
        let data = copied
            .or_else(|| portable.and_then(super::paste::canvas_data))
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
        if had_portable && data.is_none() {
            self.error = Some("The copied canvas items could not be read.".into());
            cx.notify();
            return;
        }
        if let Some(data) = data {
            let target = self.paste_target(window);
            if !duplicate
                && prefer_linked
                && target.is_some_and(|target| self.clipboard_can_link(&data, target))
            {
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
            self.clear_elements();
            self.reference = Some(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ClipboardPictures;
    use desegnos_core::Project;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[test]
    fn selected_clipboard_roots_keep_preorder_and_scoped_resolved_children() {
        use super::{Hit, ElementHandle, clipboard_roots};
        use desegnos_core::{Element, ElementKind, LinkedDefinition, Rect, empty_element};
        use std::sync::Arc;

        fn element(kind: ElementKind, x: f64) -> Element {
            empty_element(kind, Rect { x, y: 7., width: 52., height: 38. })
        }

        fn hits(
            page: Uuid, size: Uuid, forest: Vec<Element>, offset: f64,
        ) -> Vec<Hit> {
            fn walk(
                page: Uuid, size: Uuid, forest: &Arc<Vec<Element>>, nodes: &[Element],
                path: &mut Vec<usize>, origin: f64, parent: Option<Uuid>, out: &mut Vec<Hit>,
            ) {
                for (index, node) in nodes.iter().enumerate() {
                    path.push(index);
                    let rect = Rect { x: origin + node.rect.x, ..node.rect };
                    out.push(Hit {
                        page, size, element: ElementHandle::shared(forest.clone(), path, node.id),
                        rect, parent, index, painted: node.visible, editable: !node.locked, visual: None,
                    });
                    walk(page, size, forest, &node.children, path, rect.x, Some(node.id), out);
                    path.pop();
                }
            }
            let forest = Arc::new(forest);
            let mut out = Vec::new();
            walk(page, size, &forest, &forest, &mut Vec::new(), offset, None, &mut out);
            out
        }

        fn descendant(node: &Element, id: Uuid) -> bool {
            node.children.iter().any(|child| child.id == id || descendant(child, id))
        }

        let mut project = Project::untitled(
            "Clipboard roots".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SocialImage,
        ).unwrap();
        let definition = Uuid::new_v4();
        let mut master = element(ElementKind::Group, 0.);
        master.rect.y = 0.;
        let mut group = element(ElementKind::Group, 5.);
        let mut hidden = element(ElementKind::Box, 3.);
        hidden.visible = false;
        group.children = vec![hidden];
        master.children = vec![group];
        project.linked.insert(definition, LinkedDefinition {
            id: definition, name: "Master".into(), master,
        });
        let mut instance = element(ElementKind::Group, 15.);
        instance.link = Some(definition);
        let root_id = instance.id;
        let nodes = std::iter::once(instance)
            .chain((0..70).map(|i| element(ElementKind::Box, f64::from(i))))
            .collect::<Vec<_>>();
        project.pages[0].sizes[0].elements = nodes.into();
        let page = &project.pages[0];
        let size = page.base_size_id();
        let mut resolved = desegnos_core::resolve_for_size(&project, page, size);
        let child = resolved[0].children[0].children[0].clone();
        let mirror = child.clone();
        let displaced = child.clone();
        let mut collision = element(ElementKind::Group, 71.);
        collision.id = resolved[0].children[0].id;
        collision.children = vec![element(ElementKind::Box, 1.)];
        let collision_child = collision.children[0].clone();
        resolved.append(&mut vec![collision, collision_child]);
        let mut all = hits(page.id, size, resolved, 100.);
        let hidden_id = child.id;
        all.extend(hits(page.id, Uuid::new_v4(), vec![mirror], 200.));
        all.extend(hits(Uuid::new_v4(), size, vec![displaced], 300.));

        let chosen = clipboard_roots(&all).collect::<Vec<_>>();
        assert_eq!(chosen[0].element.id, root_id);
        assert_eq!(chosen.iter().filter(|h| h.element.id == hidden_id).count(), 2);
        for divisor in 1..=5 {
            let mut mixed = all.iter().enumerate()
                .filter(|(i, _)| i % divisor == 0).map(|(_, h)| h.clone()).collect::<Vec<_>>();
            for _ in 0..2 {
                let expected = mixed.iter().filter(|h| !mixed.iter().any(|other| {
                    other.page == h.page && other.size == h.size && descendant(&other.element, h.element.id)
                })).map(std::ptr::from_ref).collect::<Vec<_>>();
                let actual = clipboard_roots(&mixed).map(std::ptr::from_ref).collect::<Vec<_>>();
                assert_eq!(actual, expected);
                mixed.reverse();
            }
        }
    }

    #[test]
    fn repeated_clipboard_images_keep_exact_width_and_content_identity() {
        let mut project = Project::untitled(
            "Clipboard".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SocialImage,
        )
        .unwrap();
        let mut prepared = ClipboardPictures::default();
        let mut expected = BTreeMap::new();
        for seed in [17_u8, 53] {
            let pixels = image::RgbaImage::from_fn(192, 97, |x, y| {
                image::Rgba([x as u8, y as u8, seed, ((x + y) % 220) as u8])
            });
            let mut bytes = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(pixels)
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            let uri = desegnos_core::limits::image_data_uri("image/png", &bytes.into_inner());
            let (source, original) = Project::prepare_picture(&uri, 192).unwrap();
            project.pictures.insert(source, original.into());
            let mut ids = Vec::new();
            for width in [40.2_f64, 41., 41.2, 200., 201.] {
                let (id, uri) = Project::prepare_picture(&uri, width.ceil() as u32).unwrap();
                assert_eq!(prepared.prepare(&project, source, width).unwrap(), Some(id));
                assert_eq!(prepared.prepare(&project, source, width).unwrap(), Some(id));
                expected.insert(id, uri);
                ids.push(id);
            }
            assert_eq!(ids[0], ids[1]);
            assert_ne!(ids[1], ids[2]);
            assert_eq!(ids[3], ids[4]);
        }
        assert_eq!(prepared.ids.len(), 8);
        assert_eq!(prepared.files, expected);
        assert_eq!(prepared.prepare(&project, Uuid::nil(), 30.).unwrap(), None);
    }
}
