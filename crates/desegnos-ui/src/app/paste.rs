use super::*;
use desegnos_core::{PendingRequest, ReferenceItem, ReferenceKind, RequestShape, RequestTarget};

/// How plain Ctrl/Cmd+V pastes. Unset means Unlinked; the explicit choice shortcut
/// (Ctrl/Cmd+Shift+V) always asks, as the React app's `desegnos.paste-mode` does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PasteMode {
    Linked,
    Unlinked,
}

impl PasteMode {
    fn as_str(self) -> &'static str {
        match self {
            PasteMode::Linked => "linked",
            PasteMode::Unlinked => "unlinked",
        }
    }
}

fn parse_paste_mode(value: &Value) -> Option<PasteMode> {
    match value.as_str()? {
        "linked" => Some(PasteMode::Linked),
        "unlinked" => Some(PasteMode::Unlinked),
        _ => None,
    }
}

/// Each copied layer's boundary origin, as React's `boundaryOrigin` records it, so a paste
/// can localise the copy against the boundary it came from.
pub(super) fn clipboard_origins(data: &Value) -> Vec<Option<(f64, f64)>> {
    data.get("origins")
        .and_then(Value::as_array)
        .map(|origins| {
            origins
                .iter()
                .map(|origin| -> Option<(f64, f64)> {
                    let pair = origin.as_array()?;
                    Some((pair.first()?.as_f64()?, pair.get(1)?.as_f64()?))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `encodeURIComponent`, which React uses to write the payload into the HTML attribute.
fn encode_uri_component(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// React's `clipboardHtml`: the canvas payload rides in `data-desegnos-clipboard`, URI
/// encoded, beside the escaped plain text.
pub(super) fn clipboard_html(value: &Value, text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<div data-desegnos-clipboard=\"{}\">{escaped}</div>",
        encode_uri_component(&value.to_string())
    )
}

/// React's `readCanvasClipboard`: the payload in a copied window's HTML, under the same size,
/// shape and rectangle checks.
pub(super) fn read_canvas_clipboard(html: &str) -> Option<Value> {
    const ATTRIBUTE: &str = "data-desegnos-clipboard=\"";
    fn rect(item: &Value) -> bool {
        ["x", "y", "width", "height"].iter().all(|key| {
            item.get(*key)
                .and_then(Value::as_f64)
                .is_some_and(f64::is_finite)
        })
    }
    if html.len() > 64 * 1024 * 1024 {
        return None;
    }
    let start = html.find(ATTRIBUTE)? + ATTRIBUTE.len();
    let end = start + html[start..].find('"')?;
    let encoded = decode_uri_component(html.get(start..end)?)?;
    let value = serde_json::from_str::<Value>(&encoded).ok()?;
    if value["format"] != "desegnos-canvas"
        || value["version"] != 1
        || !value["projectId"].is_string()
        || !value["layers"].is_array()
        || !value["reference"].is_array()
        || !value["requests"].is_array()
        || !value["pictures"].is_object()
    {
        return None;
    }
    if value["layers"].as_array()?.iter().any(|layer| {
        !layer["element"].is_object()
            || !layer["element"]["children"].is_array()
            || !rect(&layer["rect"])
            || !rect(&layer["world"])
    }) {
        return None;
    }
    if value["reference"]
        .as_array()?
        .iter()
        .any(|item| item["kind"].is_null() || !rect(&item["rect"]))
    {
        return None;
    }
    if value["requests"]
        .as_array()?
        .iter()
        .any(|request| !request["text"].is_string() || !request["targets"].is_array())
    {
        return None;
    }
    Some(value)
}

/// The native canvas fields the rest of the app pastes from, rebuilt from React's portable
/// layers: each copy's `world` rectangle is its canvas place, as the native copy records it.
pub(super) fn canvas_data(value: &Value) -> Option<Value> {
    let layers = value["layers"].as_array()?;
    let mut elements = Vec::with_capacity(layers.len());
    let mut origins = Vec::with_capacity(layers.len());
    for layer in layers {
        let mut element = serde_json::from_value::<Element>(layer["element"].clone()).ok()?;
        element.overrides.clear();
        element.link = None;
        element.rect.x = layer["world"]["x"].as_f64()?;
        element.rect.y = layer["world"]["y"].as_f64()?;
        origins.push(
            match (
                layer["boundaryOrigin"]["x"].as_f64(),
                layer["boundaryOrigin"]["y"].as_f64(),
            ) {
                (Some(x), Some(y)) => json!([x, y]),
                _ => Value::Null,
            },
        );
        elements.push(element);
    }
    let sources = elements
        .iter()
        .map(|element| json!(element.id))
        .collect::<Vec<_>>();
    Some(json!({
        "format": "desegnos-native-canvas",
        "version": 1,
        "elements": elements,
        "origins": origins,
        "sources": sources,
        "reference": value["reference"],
        "requests": value["requests"],
        "pictures": value["pictures"],
        "projectId": value["projectId"],
    }))
}

/// The inline paste choice Ctrl+Shift+V opens at the pointer.
pub(super) struct PasteChoice {
    /// Where the row sits, in window pixels.
    pub(super) at: Point<Pixels>,
    pub(super) linked: bool,
    /// Whether confirming also makes this mode the plain-paste default.
    pub(super) use_default: bool,
}

/// Where a paste lands, as React's `PasteTarget` records it: the boundary, plus the box
/// inside it that holds the copies.
#[derive(Clone, Copy)]
pub(super) struct PasteTarget {
    pub(super) page: Uuid,
    pub(super) size: Uuid,
    /// The selected box the copies go into; `None` puts them straight on the boundary.
    pub(super) parent: Option<Uuid>,
    /// Top-left of that box inside its boundary, which its children's rects are relative
    /// to; React's `parentOrigin`, so the boundary's own offset never counts twice.
    pub(super) origin: (f64, f64),
}

impl AppView {
    /// The host settings keep the plain-paste choice, as the React app keeps it in its
    /// `desegnos.paste-mode` preference; no saved value means Unlinked.
    pub(super) fn load_paste_default(&mut self, value: &Value) {
        self.paste_default = value.get("pasteMode").and_then(parse_paste_mode);
    }

    fn save_paste_default(&mut self, cx: &mut Context<Self>) {
        let value = self
            .paste_default
            .map_or(Value::Null, |mode| json!(mode.as_str()));
        self.invoke("set_paste_mode", json!({"value":value}), cx);
    }

    /// Plain Ctrl/Cmd+V only links while the saved choice says so.
    pub(super) fn pastes_linked_by_default(&self) -> bool {
        self.paste_default == Some(PasteMode::Linked)
    }

    /// The copied layers still exist in this project, as React's `live` check decides
    /// whether a plain paste links.
    pub(super) fn clipboard_is_live(&self, data: &Value) -> bool {
        data["projectId"] == json!(self.session.project().id)
            && data["sources"].as_array().is_some_and(|sources| {
                sources.iter().all(|id| {
                    serde_json::from_value::<Uuid>(id.clone())
                        .is_ok_and(|id| self.session.project().element(id).is_some())
                })
            })
    }

    pub(super) fn open_paste_choice(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.paste_choice = Some(PasteChoice {
            at: window.mouse_position(),
            linked: self.pastes_linked_by_default(),
            use_default: false,
        });
        cx.notify();
    }

    /// Enter and the primary button paste with the chosen mode, and keep that mode as the
    /// plain-paste default when the checkbox asked for it.
    pub(super) fn confirm_paste_choice(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(choice) = self.paste_choice.take() else {
            return;
        };
        if choice.use_default {
            self.paste_default = Some(if choice.linked {
                PasteMode::Linked
            } else {
                PasteMode::Unlinked
            });
            self.save_paste_default(cx);
        }
        if choice.linked {
            let Some(data) = self.cache.get("clipboard").cloned() else {
                return;
            };
            let target = self.paste_target(window);
            self.paste_linked(data, target, cx);
        } else {
            self.paste(false, window, cx);
        }
        cx.notify();
    }

    /// `.canvas-choice.paste-choice`: the small row at the paste point.
    pub(super) fn render_paste_choice(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let Some(choice) = self.paste_choice.as_ref() else {
            return div().into_any_element();
        };
        let t = crate::theme::tokens(cx);
        let left = f32::from(choice.at.x)
            .clamp(8., (f32::from(window.viewport_size().width) - 300.).max(8.));
        let top = f32::from(choice.at.y).max(8.);
        let mut row = div()
            .id("paste-choice")
            .absolute()
            .left(px(left))
            .top(px(top))
            .max_w(px(288.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(crate::theme::SPACE_1))
            .p(px(4.))
            .rounded(px(crate::theme::RADIUS_LG))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_size(px(crate::theme::TEXT_SM))
            .text_color(t.text)
            .shadow(t.shadow_2())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(crate::theme::SPACE_2))
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .text_color(t.muted)
                    .child("Paste"),
            );
        for (linked, label) in [(true, "Linked"), (false, "Unlinked")] {
            let active = choice.linked == linked;
            row = row.child(
                div()
                    .id(if linked {
                        "paste-choice-linked"
                    } else {
                        "paste-choice-unlinked"
                    })
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .min_h(px(26.))
                    .py(px(3.))
                    .px(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border(px(if active { 2. } else { 1. }))
                    .border_color(if active { t.accent } else { t.border_soft })
                    .bg(t.surface)
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(choice) = &mut s.paste_choice {
                            choice.linked = linked;
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        row.child(
            div()
                .id("paste-choice-default")
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_1))
                .px(px(crate::theme::SPACE_1))
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .cursor_pointer()
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Some(choice) = &mut s.paste_choice {
                        choice.use_default = !choice.use_default;
                    }
                    cx.notify();
                }))
                .child(crate::ui::checkbox(choice.use_default, cx))
                .child("Use as default"),
        )
        .child(
            div()
                .id("paste-choice-confirm")
                .flex()
                .flex_col()
                .gap(px(1.))
                .min_h(px(26.))
                .py(px(3.))
                .px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.accent_strong)
                .bg(t.accent_strong)
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(t.accent_on)
                .cursor_pointer()
                .on_click(cx.listener(|s, _, w, cx| s.confirm_paste_choice(w, cx)))
                .child("Paste"),
        )
        .into_any_element()
    }
}

impl AppView {
    /// Each paste after a copy steps the copies another 16 canvas pixels, as React's
    /// `pasteCount` does; copying starts the run again.
    pub(super) fn paste_offset(&mut self) -> f64 {
        self.paste_count += 1;
        16. * self.paste_count as f64
    }

    /// React's `pasteTarget`: a selected box holds the copies, else the selected layer's
    /// boundary, else the boundary in focus, else the boundary under the pointer, else the
    /// project's first boundary.
    pub(super) fn paste_target(&self, window: &Window) -> Option<PasteTarget> {
        let project = self.session.project();
        let has = |page: Uuid, size: Uuid| {
            project
                .page(page)
                .ok()
                .is_some_and(|page| page.size(size).is_some())
        };
        // React takes the first selected layer, which select-all lists in model order.
        let selected = self.hits.iter().find(|hit| {
            self.selected == Some((hit.page, hit.element.id, hit.size))
                || self
                    .additional
                    .contains(&(hit.page, hit.element.id, hit.size))
        });
        // A selected box takes the copies. A layer resolved from a linked definition keeps
        // the definition's parent and order, so it pastes beside it instead.
        if let Some(hit) = selected
            && hit.element.kind == ElementKind::Box
            && desegnos_core::link_location(project, hit.element.id)
                .is_none_or(|location| location.path.is_empty())
        {
            // The copy's rect is local to the box, so the box's place inside the boundary is
            // what it is measured against, as React's `parentOrigin` is.
            let (x, y) = project
                .page(hit.page)
                .ok()
                .and_then(|page| page.size(hit.size))
                .map_or((0., 0.), |size| (size.x, size.y));
            return Some(PasteTarget {
                page: hit.page,
                size: hit.size,
                parent: Some(hit.element.id),
                origin: (hit.rect.x - x, hit.rect.y - y),
            });
        }
        let boundary = selected
            .map(|hit| (hit.page, hit.size))
            .filter(|&(page, size)| has(page, size))
            .or_else(|| self.boundary.filter(|&(page, size)| has(page, size)));
        if let Some((page, size)) = boundary {
            return Some(PasteTarget {
                page,
                size,
                parent: None,
                origin: (0., 0.),
            });
        }
        let [x, y, zoom] = self.camera;
        let mouse = window.mouse_position();
        let point = (
            (f64::from(mouse.x) - x) / zoom,
            (f64::from(mouse.y) - y) / zoom,
        );
        self.boundary_at(point.0, point.1)
            .map(|(page, size)| PasteTarget {
                page,
                size: size.id,
                parent: None,
                origin: (0., 0.),
            })
            .or_else(|| {
                project.pages.first().and_then(|page| {
                    page.sizes.first().map(|size| PasteTarget {
                        page: page.id,
                        size: size.id,
                        parent: None,
                        origin: (0., 0.),
                    })
                })
            })
    }

    /// Where a duplicate lands: the boundary and the parent its original sits in, as
    /// React's `duplicateElements` groups its copies, so the copy steps beside its source
    /// instead of falling to the top of the page. The recorded boundary origin picks the
    /// size the copy was taken from when a layer sits in several.
    fn duplicate_target(&self, source: Uuid, origin: Option<(f64, f64)>) -> Option<PasteTarget> {
        let project = self.session.project();
        let matches = self.hits.iter().filter(|hit| hit.element.id == source);
        let hit = matches
            .clone()
            .find(|hit| {
                origin.is_some_and(|origin| {
                    project
                        .page(hit.page)
                        .ok()
                        .and_then(|page| page.size(hit.size))
                        .is_some_and(|size| (size.x, size.y) == origin)
                })
            })
            .or_else(|| matches.into_iter().next())?;
        let size = project.page(hit.page).ok()?.size(hit.size)?;
        // A layer inside a linked element is copied beside its copy, not into the shared box.
        let parent = hit.parent.filter(|parent| {
            desegnos_core::link_location(project, *parent)
                .is_none_or(|location| location.path.is_empty())
        });
        // The copy's rect is local to its parent, so the parent's place inside the boundary
        // is what it is measured against, as React's `parentOrigin` is.
        let origin = parent
            .and_then(|parent| {
                self.hits.iter().find(|parent_hit| {
                    parent_hit.page == hit.page
                        && parent_hit.size == hit.size
                        && parent_hit.element.id == parent
                })
            })
            .map_or((0., 0.), |parent| {
                (parent.rect.x - size.x, parent.rect.y - size.y)
            });
        Some(PasteTarget {
            page: hit.page,
            size: hit.size,
            parent,
            origin,
        })
    }

    pub(super) fn paste_canvas_data(
        &mut self,
        data: Value,
        duplicate: bool,
        target: Option<PasteTarget>,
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
        if !elements.is_empty() && target.is_none() {
            self.error = Some("Add a boundary before pasting layers.".into());
            cx.notify();
            return;
        }
        let boundary = target
            .and_then(|t| self.session.project().page(t.page).ok()?.size(t.size))
            .cloned();
        // A paste lands in the selected box, as React's `pasteTarget` decides. A duplicate
        // instead keeps each copy in the parent and boundary its original sits in.
        let fallback = target.map(|t| {
            let parent = if duplicate { None } else { t.parent };
            PasteTarget {
                page: t.page,
                size: t.size,
                parent,
                origin: if parent.is_some() { t.origin } else { (0., 0.) },
            }
        });
        // Copies land 16px right and down from their originals, another 16px per paste;
        // a duplicate is one step. References and requests always take one step.
        let step = if duplicate || elements.is_empty() {
            16.
        } else {
            self.paste_offset()
        };
        let extras = 16.;
        let cross_project = data["projectId"] != json!(self.session.project().id);
        let origins = clipboard_origins(&data);
        let sources = data["sources"].as_array().cloned().unwrap_or_default();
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
        for element in &mut elements {
            renew(element, &mut ids, cross_project);
        }
        let mut selected = BTreeSet::new();
        // Copies can land in different boxes and boundaries, so each keeps its own
        // destination and they all go in as one command, one undo step.
        let mut groups: BTreeMap<(Uuid, Uuid, Option<Uuid>), Vec<Element>> = BTreeMap::new();
        for (index, mut element) in elements.into_iter().enumerate() {
            let origin = origins.get(index).copied().flatten();
            let destination = if duplicate {
                sources
                    .get(index)
                    .and_then(|source| serde_json::from_value::<Uuid>(source.clone()).ok())
                    .and_then(|source| self.duplicate_target(source, origin))
                    .or(fallback)
            } else {
                fallback
            };
            // The copy is localised against the boundary it came from, as React's
            // `boundaryOrigin` does, so it keeps its place when the target differs, then
            // stepped 16px past its original and moved into its parent's coordinates.
            let source = origin
                .or_else(|| boundary.as_ref().map(|size| (size.x, size.y)))
                .unwrap_or((0., 0.));
            let parent_origin = destination.map_or((0., 0.), |destination| destination.origin);
            element.rect.x += step - source.0 - parent_origin.0;
            element.rect.y += step - source.1 - parent_origin.1;
            let Some(destination) = destination else {
                continue;
            };
            selected.insert((destination.page, element.id, destination.size));
            groups
                .entry((destination.page, destination.size, destination.parent))
                .or_default()
                .push(element);
        }
        let mut items = BTreeSet::new();
        for item in &mut reference {
            let source = item.id;
            item.id = Uuid::new_v4();
            ids.insert(source, item.id);
            item.rect.x += extras;
            item.rect.y += extras;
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
                        target.map(|t| RequestTarget::Element {
                            page: t.page,
                            size: Some(t.size),
                            id: ids[id],
                        })
                    }
                    RequestTarget::Reference { id } if ids.contains_key(id) => {
                        Some(RequestTarget::Reference { id: ids[id] })
                    }
                    RequestTarget::Boundary { .. } if cross_project => {
                        target.map(|t| RequestTarget::Boundary {
                            page: t.page,
                            size: Some(t.size),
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
                        rect.x += extras;
                        rect.y += extras;
                    }
                    RequestShape::Polygon { points } | RequestShape::Freehand { points } => {
                        for point in points {
                            point.x += extras;
                            point.y += extras;
                        }
                    }
                }
                if cross_project {
                    area.page = target.map(|t| t.page);
                    area.size = target.map(|t| t.size);
                }
            }
            items.insert(CanvasItem::Request(request.id));
        }
        let insertions = {
            let project = self.session.project();
            groups
                .into_iter()
                .filter_map(|((page_id, size_id, parent), elements)| {
                    let page = project.page(page_id).ok()?;
                    // The copies follow the layers already in their parent, as React's
                    // `elementChildrenOf` places a paste.
                    let index = match parent {
                        Some(id) => super::project_panels::find_element(&page.elements, id)
                            .map(|element| element.children.len())
                            .unwrap_or_default(),
                        None => page.elements.len(),
                    };
                    Some(desegnos_core::CanvasInsertion {
                        page_id,
                        size_id: Some(size_id),
                        parent_id: parent,
                        index,
                        elements,
                    })
                })
                .collect::<Vec<_>>()
        };
        self.execute(
            Command::PasteCanvas {
                insertions,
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
