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

    pub(super) fn copy_selection_as_css(&mut self, cx: &mut Context<Self>) {
        self.cache.remove("document-copy-capture");
        let Some(hit) = self.hit() else {
            return;
        };
        match desegnos_core::element_css_snippet(
            self.session.project(),
            hit.page,
            hit.size,
            hit.element.id,
        ) {
            Ok(css) => {
                cx.write_to_clipboard(ClipboardItem::new_string(css));
                self.set_notice("CSS copied.", false, cx);
            }
            Err(err) => self.set_notice(&err.to_string(), true, cx),
        }
    }

    pub(super) fn copy_selection_as_svg(&mut self, cx: &mut Context<Self>) {
        self.cache.remove("document-copy-capture");
        let Some(hit) = self.hit() else {
            return;
        };
        if self.is_document_hit(&hit) {
            self.copy_document_capture((hit.page,hit.size,hit.element.id),true,cx);
            return;
        }
        match desegnos_core::element_svg(
            self.session.project(),
            hit.page,
            hit.size,
            hit.element.id,
        ) {
            Ok(svg) => {
                cx.write_to_clipboard(ClipboardItem::new_string(svg));
                self.set_notice("SVG copied.", false, cx);
            }
            Err(err) => self.set_notice(&err.to_string(), true, cx),
        }
    }

    pub(super) fn copy_selection_as_png(&mut self, cx: &mut Context<Self>) {
        self.cache.remove("document-copy-capture");
        let Some(hit) = self.hit() else {
            return;
        };
        if self.is_document_hit(&hit) {
            self.copy_document_capture((hit.page,hit.size,hit.element.id),false,cx);
            return;
        }
        match desegnos_core::element_png(
            self.session.project(),
            hit.page,
            hit.size,
            hit.element.id,
            2,
        ) {
            Ok(bytes) => self.write_png_clipboard(bytes,cx),
            Err(err) => self.set_notice(&err.to_string(), true, cx),
        }
    }
    fn copy_document_capture(&mut self,(page,size,id):(Uuid,Uuid,Uuid),svg:bool,cx:&mut Context<Self>) {
        let project=self.session.project().clone();
        let owner=(project.id,project.revision);
        let token=Uuid::new_v4();
        self.cache.insert("document-copy-capture".into(),json!(token));
        cx.spawn(async move |app,cx| {
            let output=cx.background_executor().spawn(async move {
                if svg { desegnos_desktop::document_selection_svg(&project,page,size,id,1) }
                else { desegnos_desktop::document_selection_png(&project,page,size,id,2).map(|b|(b,false)) }
            }).await;
            let _=app.update(cx, |s,cx| {
                if (s.session.project().id,s.session.project().revision)!=owner
                    || s.hit().is_none_or(|hit| (hit.page,hit.size,hit.element.id)!=(page,size,id))
                    || s.cache.get("document-copy-capture")!=Some(&json!(token)) {
                    return;
                }
                s.cache.remove("document-copy-capture");
                match output {
                    Ok((bytes,raster)) if svg => match String::from_utf8(bytes) {
                        Ok(text) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            s.set_notice(if raster {"SVG with embedded PNG copied."}else{"SVG copied."},false,cx);
                        }
                        Err(error) => s.set_notice(&error.to_string(),false,cx),
                    },
                    Ok((bytes,_)) => s.write_png_clipboard(bytes,cx),
                    Err(error) => s.set_notice(&error,false,cx),
                }
            });
        }).detach();
    }

    fn write_png_clipboard(&mut self,bytes:Vec<u8>,cx:&mut Context<Self>) {
        let image = Image::from_bytes(ImageFormat::Png, bytes.clone());
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
        let sys_ok = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .ok()
            .and_then(|decoded| {
                let rgba = decoded.to_rgba8();
                let (width, height) = (rgba.width() as usize, rgba.height() as usize);
                let data = arboard::ImageData {
                    width,
                    height,
                    bytes: std::borrow::Cow::Owned(rgba.into_raw()),
                };
                with_system_clipboard(|cb| cb.set_image(data).is_ok())
            })
            .unwrap_or(false);
        if sys_ok || !cfg!(target_os = "linux") {
            self.set_notice("PNG copied.", false, cx);
        } else {
            self.set_notice("Could not write PNG to clipboard.", true, cx);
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
        let index = super::canvas_items::canvas_insertion_index(size, parent);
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
        self.cache.remove("document-copy-capture");
        if cut && reference.iter().any(|item| matches!(item.kind,
            desegnos_core::ReferenceKind::Image { artwork:Some(_),.. }))
        {
            self.set_notice("Drag this artwork back onto its artboard before cutting. Nothing was removed.",false,cx);
            return;
        }
        for item in &mut reference {
            if let desegnos_core::ReferenceKind::Image { artwork,.. }=&mut item.kind { *artwork=None; }
        }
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
        if hits.iter().any(|hit| self.is_document_hit(hit))
            || roots.iter().any(|(element, _, _)| self.session.project().copy_has_authored_markup(element.id))
        {
            if !reference.is_empty() || !requests.is_empty() || self.pointer.is_some()
                || self.selected_items.iter().any(|item| matches!(item, CanvasItem::Pointer(_)))
            {
                self.error = Some(if cut {
                    "Cut authored layers without other canvas items.".into()
                } else {
                    "Copy authored layers without other canvas items.".into()
                });
                cx.notify();
                return;
            }
            if self.request_draft_scope_changing() {
                self.error = Some(if cut {
                    "Wait for the project to finish switching before cutting artwork.".into()
                } else {
                    "Wait for the project to finish switching before copying artwork.".into()
                });
                cx.notify();
                return;
            }
            if cut && hits.iter().any(|hit| self.is_document_hit(hit))
                && hits.iter().any(|hit| !self.is_document_hit(hit))
            {
                self.error = Some("Cut document and legacy layers separately.".into());
                cx.notify();
                return;
            }
            let targets: Vec<(Uuid, Uuid, Uuid)> = clipboard_roots(&hits)
                .map(|hit| (hit.page, hit.size, hit.element.id))
                .collect();
            match self.session.project().capture_authored_copy(&targets) {
                Ok(Some(bundle)) => {
                    let cut_elements = cut.then(|| {
                        hits.iter()
                            .map(|h| (h.page, h.element.id))
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect::<Vec<_>>()
                    });
                    let measure = || -> Option<[f64; 2]> {
                        // The insertion plan uses clipboard roots; do not
                        // discard their measured center because the raw
                        // selection also contains a descendant of a root.
                        let roots = clipboard_roots(&hits).collect::<Vec<_>>();
                        let first = roots.first()?;
                        // Use the same browser geometry for a real authored
                        // hook even while its project still owns a legacy
                        // mirror. Cutting the final model layer can leave
                        // a source-only destination, so there may be no
                        // stored rectangle to correct after paste.
                        if !roots.iter().all(|hit| (self.is_document_hit(hit)
                            || self.session.project().copy_has_authored_markup(hit.element.id))
                            && hit.parent.is_none() && (hit.page, hit.size) == (first.page, first.size))
                        {
                            return None;
                        }
                        let size = self.session.project().page(first.page).ok()?.size(first.size)?;
                        let rects = roots.into_iter().map(|hit| self.auto_fit_group_quad(hit)
                            .or_else(|| self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id))
                            .map(|quad| quad.aabb())).collect::<Option<Vec<_>>>()?;
                        let bounds = transform::bounds_rects(rects)?;
                        Some([bounds.x + bounds.width / 2. - size.x, bounds.y + bounds.height / 2. - size.y])
                    };
                    let center = measure();
                    self.copy_authored_bundle(bundle, cut_elements, center, cx);
                    return;
                }
                Ok(None) => {}
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        }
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
        let plain_label = elements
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
        let text = if plain_label.trim().is_empty() {
            marker.clone()
        } else {
            plain_label
        };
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
        let data = json!({"format":"desegnos-native-canvas","version":1,"marker":marker,"plainText":text,"elements":elements,"origins":origins,"reference":reference,"requests":requests,"pictures":pictures,"projectId":self.session.project().id,"sources":elements.iter().map(|h|h.id).collect::<Vec<_>>()});
        self.cache.remove("authored-copy");
        self.cache.insert("clipboard".into(), data.clone());
        let value = json!({"format":"desegnos-canvas","version":1,"marker":marker,"projectId":self.session.project().id,"layers":layers,"reference":reference,"requests":requests,"pictures":pictures});
        let _ = with_system_clipboard(|clipboard| {
            clipboard
                .set_html(
                    super::paste::clipboard_html(&value, &text),
                    Some(text.clone()),
                )
                .is_ok()
        });
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, data));
        if cut {
            let cut_elements = hits
                .iter()
                .map(|h| (h.page, h.element.id))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            let cut_references = reference.iter().map(|r| r.id).collect::<Vec<_>>();
            let cut_pointers: Vec<Uuid> = self
                .pointer
                .into_iter()
                .chain(self.selected_items.iter().filter_map(|item| match item {
                    CanvasItem::Pointer(id) => Some(*id),
                    _ => None,
                }))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let cut_requests = requests.iter().map(|r| r.id).collect::<Vec<_>>();
            self.record_pending_cut(
                &marker,
                cut_elements,
                cut_references,
                cut_pointers,
                cut_requests,
            );
        } else {
            self.cache.remove("pending-cut");
        }
    }
    fn record_pending_cut(
        &mut self,
        marker: &str,
        elements: Vec<(Uuid, Uuid)>,
        reference_ids: Vec<Uuid>,
        pointer_ids: Vec<Uuid>,
        request_ids: Vec<Uuid>,
    ) {
        self.cache.insert(
            "pending-cut".into(),
            json!({
                "marker": marker,
                "projectId": self.session.project().id,
                "sessionId": self.workspace["history"]["sessionId"],
                "elements": elements,
                "referenceIds": reference_ids,
                "pointerIds": pointer_ids,
                "requestIds": request_ids,
            }),
        );
    }

    pub(super) fn pending_cut_matches(&self, data: &Value) -> bool {
        let Some(entry) = self.cache.get("pending-cut") else {
            return false;
        };
        pending_cut_entry_matches(
            entry,
            data,
            self.session.project().id,
            &self.workspace["history"]["sessionId"],
        )
    }

    pub(super) fn pending_cut_delete_command(&self, data: &Value) -> Option<Command> {
        let entry = self.cache.get("pending-cut")?;
        build_pending_cut_delete(
            entry,
            data,
            self.session.project(),
            &self.workspace["history"]["sessionId"],
        )
    }

    pub(super) fn clear_pending_cut(&mut self) {
        self.cache.remove("pending-cut");
    }

    fn copy_authored_bundle(
        &mut self,
        bundle: Value,
        cut_elements: Option<Vec<(Uuid, Uuid)>>,
        center: Option<[f64; 2]>,
        cx: &mut Context<Self>,
    ) {
        let marker = format!("{PREFIX}{}", Uuid::new_v4());
        let project = self.session.project().id;
        let portable = json!({
            "format":"desegnos-canvas","version":1,"projectId":project,
            "authoredCopy":marker,"layers":[],"reference":[],"requests":[],"pictures":{},
        });
        let mut native = super::paste::canvas_data(portable.clone()).expect("authored clipboard");
        let text = "Desegnos authored artwork";
        native["marker"] = json!(marker);
        native["plainText"] = json!(text);
        // Leave only an opaque token on the system clipboard. The source code
        // and model snapshot stay in this editor instance, not in another app.
        self.cache.insert("authored-copy".into(), json!({
            "marker":marker,"projectId":project,"bundle":bundle,"center":center,
            "sessionId":self.workspace["history"]["sessionId"],
            "alternative":self.workspace["activeAlternative"],"path":self.workspace["path"],
        }));
        self.cache.insert("clipboard".into(), native.clone());
        let _ = with_system_clipboard(|clipboard| {
            clipboard
                .set_html(
                    super::paste::clipboard_html(&portable, text),
                    Some(text.into()),
                )
                .is_ok()
        });
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
            text.into(),
            native,
        ));
        if let Some(elements) = cut_elements {
            self.record_pending_cut(&marker, elements, vec![], vec![], vec![]);
        } else {
            self.cache.remove("pending-cut");
        }
    }

    pub(super) fn paste_authored_copy(
        &mut self, data: &Value, duplicate: bool, target: Option<PasteTarget>,
        cx: &mut Context<Self>,
    ) {
        if self.request_draft_scope_changing() {
            self.error = Some("Wait for the project to finish switching before pasting artwork.".into());
            cx.notify();
            return;
        }
        let snapshot = self.cache.get("authored-copy").filter(|snapshot| {
            data["authoredCopy"].is_string()
                && snapshot["marker"] == data["authoredCopy"]
                && snapshot["projectId"] == json!(self.session.project().id)
                && snapshot["sessionId"].is_string()
                && snapshot["sessionId"] == self.workspace["history"]["sessionId"]
                && snapshot["alternative"] == self.workspace["activeAlternative"]
                && snapshot["path"] == self.workspace["path"]
        });
        let Some(mut snapshot) = snapshot.cloned() else {
            self.error = Some("Paste this artwork in the original project and alternative, or copy it again.".into());
            cx.notify();
            return;
        };
        let Some(target) = target else {
            self.error = Some("Add a boundary before pasting artwork.".into());
            cx.notify();
            return;
        };
        let offset = if duplicate {
            16.
        } else if target.cursor_world.is_some() {
            0.
        } else {
            self.paste_offset()
        };
        let offset_xy = if !duplicate && target.parent.is_none() {
            let center = serde_json::from_value::<[f64; 2]>(snapshot["center"].clone()).ok();
            let layout = self.session.project().page(target.page).ok().and_then(|page| page.size(target.size));
            center.zip(layout).zip(target.cursor_world).map(|(([x, y], size), (wx, wy))|
                [wx - size.x - x, wy - size.y - y]
            )
        } else { None };
        if target.parent.is_none() && offset_xy.unwrap_or([offset,offset])!=[0.,0.] {
            match self.session.project().authored_group_clipboard_motion_roots(
                &snapshot["bundle"],target.page,target.size)
            {
                Ok(Some(roots))=>{
                    let mut measured=BTreeMap::<Uuid,[f64;4]>::new();
                    let mut parent_bases=BTreeMap::<Uuid,[f64;4]>::new();
                    for (&id,&context) in &roots {
                        if let Some(quad)=self.cef_canvas.live_quad((target.page,target.size),id)
                            .filter(|quad|quad.basis_exact)
                            && let (Some((a,b)),Some((c,d)))=(
                                quad.parent_delta_for_world((1.,0.)),quad.parent_delta_for_world((0.,1.)))
                        {
                            measured.insert(id,[a,b,c,d]);
                            parent_bases.insert(context,[a,b,c,d]);
                        }
                    }
                    // Prefer the hidden hook's own measured containing-block
                    // basis. The old fallback is only safe for a sibling in
                    // the exact same physical parent.
                    for (&id,&context) in &roots {
                        if let Some(basis)=self.cef_canvas.hidden_parent_basis((target.page,target.size),id)
                            .or_else(||parent_bases.get(&context).copied()) {
                            measured.entry(id).or_insert(basis);
                        }
                    }
                    if measured.len()!=roots.len() {
                        self.error=Some("Wait for the canvas to measure the whole group before pasting.".into());
                        cx.notify();return;
                    }
                    snapshot["bundle"]["groupParentDeltas"]=json!(measured);
                }
                Ok(None)=>{}
                Err(error)=>{self.error=Some(error.to_string());cx.notify();return;}
            }
        }
        let pending_delete = (!duplicate)
            .then(|| self.pending_cut_delete_command(data))
            .flatten();
        // The legacy deletion plan only looks for stored Element records.
        // Source-only cuts are validated by the atomic document command.
        if !duplicate && self.pending_cut_matches(data)
            && self.session.project().authored_clipboard_is_document_only(&snapshot["bundle"])
        {
            if let Err(error) = self.session.project().validate_authored_cut_snapshot(&snapshot["bundle"]) {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
            let command = Command::MoveDocumentClipboard {
                bundle: snapshot["bundle"].clone(), page_id: target.page, size_id: target.size,
                parent_id: target.parent, offset, offset_xy,
            };
            if self.execute_edit_commands(vec![command], cx) {
                let mut selected = desegnos_core::Project::authored_clipboard_selection(&snapshot["bundle"])
                    .into_iter().map(|id| (target.page, id, target.size))
                    .collect::<BTreeSet<_>>();
                self.clear_pending_cut();
                self.replace_selected(selected.pop_first());
                self.additional = selected;
                self.boundary = Some((target.page, target.size));
            }
            return;
        }
        let mut base_project = self.session.project().clone();
        let mut commands = Vec::new();
        let mut consumed_cut = false;
        if let Some(delete) = pending_delete {
            match base_project.apply(base_project.revision, delete.clone()) {
                Ok(after_delete) => {
                    base_project = after_delete;
                    commands.push(delete);
                    consumed_cut = true;
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        }
        let plan = match (consumed_cut, offset_xy) {
            (true, Some(offset)) => base_project.plan_authored_cut_paste_at(
                &snapshot["bundle"], target.page, target.size, target.parent, offset,
            ),
            (true, None) => base_project.plan_authored_cut_paste(
                &snapshot["bundle"], target.page, target.size, target.parent, offset,
            ),
            (false, Some(offset)) => base_project.plan_authored_paste_at(
                &snapshot["bundle"], target.page, target.size, target.parent, offset,
            ),
            (false, None) => base_project.plan_authored_paste(
                &snapshot["bundle"], target.page, target.size, target.parent, offset,
            ),
        };
        let (paste_commands, pasted_ids) = match plan {
            Ok(planned) => planned,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        commands.extend(paste_commands);
        if !duplicate && offset_xy.is_none()
            && let Some((wx, wy)) = target.cursor_world
            && !pasted_ids.is_empty()
        {
            let mut preview = self.session.project().clone();
            let ok = commands.iter().all(|command| {
                match preview.apply(preview.revision, command.clone()) {
                    Ok(next) => {
                        preview = next;
                        true
                    }
                    Err(_) => false,
                }
            });
            if ok
                && let Some(size) = preview
                    .page(target.page)
                    .ok()
                    .and_then(|page| page.size(target.size))
            {
                let mut pasted_rects = Vec::new();
                for &id in &pasted_ids {
                    if let Some(el) = super::project_panels::find_element(&size.elements(), id) {
                        pasted_rects.push((id, el.rect));
                    }
                }
                if !pasted_rects.is_empty() {
                    let (min_x, min_y, max_x, max_y) = pasted_rects.iter().fold(
                        (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
                        |(min_x, min_y, max_x, max_y), (_, r)| {
                            (
                                min_x.min(r.x),
                                min_y.min(r.y),
                                max_x.max(r.x + r.width),
                                max_y.max(r.y + r.height),
                            )
                        },
                    );
                    let cx = (min_x + max_x) * 0.5;
                    let cy = (min_y + max_y) * 0.5;
                    let dx = (wx - size.x - cx).round();
                    let dy = (wy - size.y - cy).round();
                    if dx != 0. || dy != 0. {
                        let patches = pasted_rects
                            .into_iter()
                            .map(|(id, rect)| desegnos_core::ElementPatch {
                                id,
                                rect: Some(Rect {
                                    x: rect.x + dx,
                                    y: rect.y + dy,
                                    ..rect
                                }),
                                size_id: Some(target.size),
                                ..Default::default()
                            })
                            .collect();
                        commands.push(Command::UpdateElements {
                            page_id: target.page,
                            patches,
                        });
                    }
                }
            }
        }
        if !self.execute_edit_commands(commands, cx) {
            return;
        }
        if consumed_cut {
            self.clear_pending_cut();
        }
        let mut selected: BTreeSet<_> = pasted_ids
            .into_iter()
            .map(|id| (target.page, id, target.size))
            .collect();
        self.selected = selected.pop_first();
        self.additional = selected;
        self.reference = None;
        self.pointer = None;
        self.selected_items.clear();
        self.boundary = Some((target.page, target.size));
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
            let prior = self.cache.get("clipboard").map(|value| value["marker"].clone());
            self.copy_selection(false, cx);
            let updated = self.cache.get("clipboard").map(|value| value["marker"].clone());
            if updated.is_none() || updated == prior {
                return; // A refused copy cannot duplicate a previous clipboard entry.
            }
        }
        let clipboard = cx.read_from_clipboard();
        let sys_text = with_system_clipboard(|clipboard| clipboard.get_text().ok()).flatten();
        let text = sys_text.or_else(|| clipboard.as_ref().and_then(|clipboard| clipboard.text()));
        let html = with_system_clipboard(|clipboard| clipboard.get().html().ok()).flatten();
        let sys_has_image =
            with_system_clipboard(|clipboard| clipboard.get_image().is_ok()).unwrap_or(false);
        let clip_has_image = sys_has_image
            || clipboard.as_ref().is_some_and(|clip| {
                clip.entries()
                    .iter()
                    .any(|entry| matches!(entry, ClipboardEntry::Image(_)))
            });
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
                let parsed = serde_json::from_str::<Value>(metadata)
                    .ok()
                    .filter(|v| v["format"] == "desegnos-native-canvas" && v["version"] == 1)?;
                let expected_plain = parsed["plainText"].as_str();
                if !authored_clipboard_allows_metadata_fallback(
                    html.as_deref(),
                    text.as_deref(),
                    expected_plain,
                    clip_has_image,
                ) {
                    return None;
                }
                Some(parsed)
            })
            .or_else(|| {
                if clip_has_image {
                    return None;
                }
                let text = text.as_deref().filter(|text| text.starts_with(PREFIX))?;
                self.cache
                    .get("clipboard")
                    .filter(|v| v["marker"] == text)
                    .cloned()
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
                && !self.pending_cut_matches(&data)
                && target.is_some_and(|target| self.clipboard_can_link(&data, target))
            {
                self.paste_linked(data, target, cx);
            } else {
                self.paste_canvas_data(data, duplicate, target, cx);
            }
            return;
        }
        if let Some(sys_img) =
            with_system_clipboard(|clipboard| clipboard.get_image().ok()).flatten()
            && sys_img.width > 0
            && sys_img.height > 0
        {
            let mut png_bytes = Vec::new();
            use image::ImageEncoder as _;
            if image::codecs::png::PngEncoder::new(&mut png_bytes)
                .write_image(
                    &sys_img.bytes,
                    sys_img.width as u32,
                    sys_img.height as u32,
                    image::ExtendedColorType::Rgba8,
                )
                .is_ok()
            {
                self.place_image(
                    desegnos_core::limits::image_data_uri("image/png", &png_bytes),
                    sys_img.width as u32,
                    sys_img.height as u32,
                    None,
                    cx,
                );
                return;
            }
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
                    None,
                    cx,
                );
                return;
            }
        }
        if let Some((uri, width, height)) = text
            .as_deref()
            .and_then(parse_pasted_svg)
            .or_else(|| html.as_deref().and_then(parse_pasted_svg))
        {
            self.place_image(uri, width, height, None, cx);
            return;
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

fn parse_pasted_svg(raw: &str) -> Option<(String, u32, u32)> {
    let mut s = raw.trim().trim_start_matches('\u{feff}').trim();
    loop {
        if let Some(rest) = s.strip_prefix("<?xml") {
            let end = rest.find("?>")?;
            s = rest[end + 2..].trim_start();
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let end = rest.find("-->")?;
            s = rest[end + 3..].trim_start();
        } else if s.len() >= 9 && s[..9].eq_ignore_ascii_case("<!doctype") {
            let end = s.find('>')?;
            s = s[end + 1..].trim_start();
        } else {
            break;
        }
    }
    if s.len() < 5 || !s[..4].eq_ignore_ascii_case("<svg") {
        return None;
    }
    let after_tag = s.as_bytes().get(4).copied()?;
    if !after_tag.is_ascii_whitespace() && after_tag != b'>' && after_tag != b'/' {
        return None;
    }
    let s = s.trim_end();
    let ends_svg = (s.len() >= 6 && s[s.len() - 6..].eq_ignore_ascii_case("</svg>"))
        || s.ends_with("/>");
    if !ends_svg {
        return None;
    }
    let open_end = s.find('>')?;
    let open_tag = &s[..open_end];
    let normalized = if open_tag.to_ascii_lowercase().contains("xmlns=") {
        s.to_owned()
    } else {
        format!(
            "{} xmlns=\"http://www.w3.org/2000/svg\"{}",
            &s[..4],
            &s[4..]
        )
    };
    let uri = desegnos_core::limits::image_data_uri("image/svg+xml", normalized.as_bytes());
    let (width, height) = Project::picture_dimensions(&uri).ok()?;
    Some((uri, width, height))
}

fn pending_cut_entry_matches(
    entry: &Value,
    data: &Value,
    project_id: Uuid,
    session_id: &Value,
) -> bool {
    let Some(entry_marker) = entry["marker"].as_str() else {
        return false;
    };
    let data_marker = data["marker"]
        .as_str()
        .or_else(|| data["authoredCopy"].as_str());
    data_marker == Some(entry_marker)
        && entry["projectId"] == json!(project_id)
        && entry["sessionId"].is_string()
        && &entry["sessionId"] == session_id
}

fn build_pending_cut_delete(
    entry: &Value,
    data: &Value,
    project: &Project,
    session_id: &Value,
) -> Option<Command> {
    if !pending_cut_entry_matches(entry, data, project.id, session_id) {
        return None;
    }
    let elements: Vec<(Uuid, Uuid)> =
        serde_json::from_value::<Vec<(Uuid, Uuid)>>(entry["elements"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|(page_id, id)| {
                project
                    .element_with_size(*id)
                    .is_some_and(|(page, _, _)| page.id == *page_id)
            })
            .collect();
    let reference_ids: Vec<Uuid> =
        serde_json::from_value::<Vec<Uuid>>(entry["referenceIds"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| project.reference.iter().any(|r| r.id == *id))
            .collect();
    let pointer_ids: Vec<Uuid> =
        serde_json::from_value::<Vec<Uuid>>(entry["pointerIds"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| project.pointers.iter().any(|p| p.id == *id))
            .collect();
    let request_ids: Vec<Uuid> =
        serde_json::from_value::<Vec<Uuid>>(entry["requestIds"].clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| project.requests.iter().any(|r| r.id == *id))
            .collect();
    if elements.is_empty()
        && reference_ids.is_empty()
        && pointer_ids.is_empty()
        && request_ids.is_empty()
    {
        return None;
    }
    Some(Command::DeleteItems {
        elements,
        reference_ids,
        pointer_ids,
        request_ids,
        page_ids: vec![],
        size_ids: vec![],
        linked_ids: vec![],
    })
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
                artboard: (Uuid, Uuid), forest: &Arc<Vec<Element>>, nodes: &[Element],
                path: &mut Vec<usize>, origin: f64, parent: Option<Uuid>, out: &mut Vec<Hit>,
            ) {
                for (index, node) in nodes.iter().enumerate() {
                    path.push(index);
                    let rect = Rect { x: origin + node.rect.x, ..node.rect };
                    out.push(Hit {
                        page: artboard.0, size: artboard.1, element: ElementHandle::shared(forest.clone(), path, node.id),
                        rect, parent, index, painted: node.visible, editable: !node.locked, visual: None,
                    });
                    walk(artboard, forest, &node.children, path, rect.x, Some(node.id), out);
                    path.pop();
                }
            }
            let forest = Arc::new(forest);
            let mut out = Vec::new();
            walk((page, size), &forest, &forest, &mut Vec::new(), offset, None, &mut out);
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
        project.pages[0].sizes[0].replace_legacy_elements(nodes.into());
        let page = &project.pages[0];
        let size = page.base_size_id();
        let mut resolved = desegnos_core::resolve_layout_elements(&project, page, size);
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
            project.pictures.insert(
                source,
                desegnos_core::PictureData::from_data_uri(&original).unwrap(),
            );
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

    #[test]
    fn parse_pasted_svg_accepts_valid_svg_and_rejects_unsafe_or_plain_text() {
        use super::parse_pasted_svg;

        // Standard Lucide/Figma SVG without xmlns attribute.
        let icon = r#"<svg width="24" height="24" viewBox="0 0 24 24" fill="none"><path d="M5 12h14" stroke="currentColor"/></svg>"#;
        let (uri, w, h) = parse_pasted_svg(icon).expect("valid svg without xmlns");
        assert!(uri.starts_with("data:image/svg+xml;base64,"));
        assert_eq!((w, h), (24, 24));

        // SVG with XML declaration and viewBox-only sizing.
        let with_xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- icon -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 48 32\"><rect width=\"48\" height=\"32\" fill=\"#123\"/></svg>";
        let (_, w2, h2) = parse_pasted_svg(with_xml).expect("valid svg with xml preamble");
        assert_eq!((w2, h2), (48, 32));

        // Unsafe SVG with <script> is rejected by SVG validation.
        let unsafe_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><script>alert(1)</script></svg>"#;
        assert!(parse_pasted_svg(unsafe_svg).is_none());

        // Plain text and non-SVG HTML are rejected so they remain notes.
        assert!(parse_pasted_svg("Hello world").is_none());
        assert!(parse_pasted_svg("<div>not an svg</div>").is_none());
    }

    #[test]
    fn pending_cut_deletes_only_matching_existing_items_on_paste() {
        use super::{build_pending_cut_delete, pending_cut_entry_matches};
        use serde_json::json;

        let mut project = Project::new(
            "Deferred cut".into(),
            desegnos_core::Viewport { width: 1280, height: 800 },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let existing = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect { x: 10., y: 20., width: 100., height: 60. },
        );
        let existing_id = existing.id;
        let missing_id = Uuid::new_v4();
        project.pages[0].sizes[0].legacy_elements_mut().push(existing);

        let session_id = json!("session-1");
        let entry = json!({
            "marker": "desegnos:cut-1",
            "projectId": project.id,
            "sessionId": session_id,
            "elements": [[page_id, existing_id], [page_id, missing_id]],
            "referenceIds": [],
            "pointerIds": [],
            "requestIds": [],
        });

        let matching = json!({"marker": "desegnos:cut-1", "projectId": project.id});
        assert!(pending_cut_entry_matches(&entry, &matching, project.id, &session_id));
        let cmd = build_pending_cut_delete(&entry, &matching, &project, &session_id)
            .expect("matching paste should produce a deferred delete");
        match cmd {
            desegnos_core::Command::DeleteItems { elements, .. } => {
                assert_eq!(elements, vec![(page_id, existing_id)]);
            }
            other => panic!("expected DeleteItems, got {other:?}"),
        }

        // Authored-copy marker also matches.
        let authored_matching = json!({"authoredCopy": "desegnos:cut-1", "projectId": project.id});
        assert!(pending_cut_entry_matches(&entry, &authored_matching, project.id, &session_id));

        // Different marker, project, or session must not delete.
        let other_marker = json!({"marker": "desegnos:copy-2", "projectId": project.id});
        assert!(!pending_cut_entry_matches(&entry, &other_marker, project.id, &session_id));
        assert!(build_pending_cut_delete(&entry, &other_marker, &project, &session_id).is_none());
        assert!(!pending_cut_entry_matches(&entry, &matching, Uuid::new_v4(), &session_id));
        assert!(!pending_cut_entry_matches(&entry, &matching, project.id, &json!("session-2")));
    }

    #[test]
    fn authored_clipboard_metadata_fallback_rejects_external_text_html_and_image_overwrites() {
        use super::authored_clipboard_allows_metadata_fallback;

        // Same-app authored copy fallback (no external HTML/image, and text is empty or matches plainText).
        assert!(authored_clipboard_allows_metadata_fallback(
            None,
            Some("Desegnos authored artwork"),
            Some("Desegnos authored artwork"),
            false
        ));
        assert!(authored_clipboard_allows_metadata_fallback(
            None,
            Some("HeroBox"),
            Some("HeroBox"),
            false
        ));
        assert!(authored_clipboard_allows_metadata_fallback(
            None,
            Some("desegnos-layers:1234"),
            None,
            false
        ));
        assert!(authored_clipboard_allows_metadata_fallback(
            None,
            None,
            Some("Desegnos authored artwork"),
            false
        ));
        assert!(authored_clipboard_allows_metadata_fallback(
            None,
            Some(""),
            Some("Desegnos authored artwork"),
            false
        ));

        // External plain text overwrite (e.g. `External plain text QA 3821`) MUST NOT reuse stale metadata!
        assert!(!authored_clipboard_allows_metadata_fallback(
            None,
            Some("External plain text QA 3821"),
            Some("Desegnos authored artwork"),
            false
        ));
        assert!(!authored_clipboard_allows_metadata_fallback(
            None,
            Some("External plain text QA 3821"),
            Some("HeroBox"),
            false
        ));
        // External HTML overwrite without `data-desegnos-clipboard` MUST NOT reuse stale metadata!
        assert!(!authored_clipboard_allows_metadata_fallback(
            Some("<p>Copied from browser</p>"),
            Some("Desegnos authored artwork"),
            Some("Desegnos authored artwork"),
            false
        ));
        // External image overwrite MUST NOT reuse stale metadata!
        assert!(!authored_clipboard_allows_metadata_fallback(
            None,
            None,
            Some("Desegnos authored artwork"),
            true
        ));
    }
}

fn authored_clipboard_allows_metadata_fallback(
    system_html: Option<&str>,
    system_text: Option<&str>,
    expected_plain: Option<&str>,
    has_image: bool,
) -> bool {
    if has_image {
        return false;
    }
    if system_html
        .is_some_and(|h| !h.trim().is_empty() && super::paste::read_canvas_clipboard(h).is_none())
    {
        return false;
    }
    match system_text {
        None => true,
        Some(t) => {
            let trimmed = t.trim();
            trimmed.is_empty()
                || trimmed == "Desegnos authored artwork"
                || trimmed.starts_with(PREFIX)
                || expected_plain.is_some_and(|exp| exp.trim() == trimmed)
        }
    }
}
