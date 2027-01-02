use super::*;
use desegnos_core::{PendingRequest, ReferenceItem, ReferenceKind, RequestShape, RequestTarget};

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

pub(super) fn canvas_data(mut value: Value) -> Option<Value> {
    let layers = value.get_mut("layers")?.as_array_mut()?;
    let mut elements = Vec::with_capacity(layers.len());
    let mut origins = Vec::with_capacity(layers.len());
    for layer in layers {
        let mut element = serde_json::from_value::<Element>(layer.get_mut("element")?.take()).ok()?;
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
    let mut data = json!({
        "format": "desegnos-native-canvas",
        "version": 1,
        "elements": elements,
        "origins": origins,
        "sources": sources,
    });
    for key in ["marker", "reference", "requests", "pictures", "projectId", "authoredCopy"] {
        data[key] = value.get_mut(key).map(Value::take).unwrap_or_default();
    }
    Some(data)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PasteChoice {
    pub(super) at: Point<Pixels>,
    pub(super) linked: bool,
    pub(super) use_default: bool,
}

#[derive(Clone, Copy)]
pub(super) struct PasteTarget {
    pub(super) page: Uuid,
    pub(super) size: Uuid,
    pub(super) parent: Option<Uuid>,
    pub(super) origin: (f64, f64),
    pub(super) cursor_world: Option<(f64, f64)>,
}

impl AppView {
    pub(super) fn load_paste_default(&mut self, value: &Value) {
        self.paste_default = value.get("pasteMode").and_then(parse_paste_mode);
    }

    fn save_paste_default(&mut self, cx: &mut Context<Self>) {
        let value = self
            .paste_default
            .map_or(Value::Null, |mode| json!(mode.as_str()));
        self.invoke("set_paste_mode", json!({"value":value}), cx);
    }

    pub(super) fn pastes_linked_by_default(&self) -> bool {
        self.paste_default == Some(PasteMode::Linked)
    }

    pub(super) fn clipboard_can_link(&self, data: &Value, target: PasteTarget) -> bool {
        let project = self.session.project();
        if self.pending_cut_matches(data) || data["projectId"] != json!(project.id) {
            return false;
        }
        let Some(layout) = project.page(target.page).ok().and_then(|p| p.size(target.size)) else {
            return false;
        };
        if let Some(marker) = data["authoredCopy"].as_str() {
            let Some(snapshot) = self
                .cache
                .get("authored-copy")
                .filter(|s| s["marker"].as_str() == Some(marker))
            else {
                return false;
            };
            let source_ids = desegnos_core::Project::authored_clipboard_selection(&snapshot["bundle"]);
            let Some(index) = layout.document_source().and_then(|c| c.layer_index().ok()) else {
                return false;
            };
            return !source_ids.is_empty()
                && source_ids.iter().all(|id| index.get(*id).is_some());
        }
        data["sources"].as_array().is_some_and(|sources| {
            !sources.is_empty()
                && sources.iter().all(|value| {
                    let Ok(id) = serde_json::from_value::<Uuid>(value.clone()) else {
                        return false;
                    };
                    layout
                        .document_source()
                        .and_then(|c| c.layer_index().ok())
                        .is_some_and(|index| index.get(id).is_some())
                })
        })
    }

    pub(super) fn open_paste_choice(&mut self, window: &Window, cx: &mut Context<Self>) {
        let linked = self.pastes_linked_by_default()
            && self.paste_target(window).is_some_and(|target| {
                self.cache.get("clipboard")
                    .is_some_and(|data| self.clipboard_can_link(data, target))
            });
        self.input_router.overlays.push(
            super::input_router::OverlaySurface::PasteChoice(PasteChoice {
                at: window.mouse_position(),
                linked,
                use_default: false,
            }),
        );
        cx.notify();
    }

    pub(super) fn confirm_paste_choice(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(choice) = self.input_router.overlays.take_paste_choice() else {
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
            self.paste_with_link_preference(false, false, window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_paste_choice(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let Some(choice) = self.input_router.overlays.paste_choice() else {
            return div().into_any_element();
        };
        let t = crate::theme::tokens(cx);
        let left = f32::from(choice.at.x)
            .clamp(8., (f32::from(window.viewport_size().width) - 300.).max(8.));
        let vh = f32::from(window.viewport_size().height);
        let top = f32::from(choice.at.y).clamp(
            (TOP as f32) + 8.,
            (vh - crate::theme::STATUS_BAR_HEIGHT - 84.).max((TOP as f32) + 8.),
        );
        let focus_accent = t.accent;
        let button = move |id: &'static str| {
            div()
                .id(id)
                .flex()
                .flex_col()
                .gap(px(1.))
                .min_h(px(26.))
                .py(px(3.))
                .px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(focus_accent))
        };
        let mut row = crate::ui::isolate_floating(
            div()
                .id("paste-choice")
                .absolute()
                .left(px(left))
                .top(px(top))
                .max_w(px(288.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .p(px(crate::theme::POPUP_PADDING))
                .rounded(px(crate::theme::RADIUS_LG))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(t.text)
                .shadow(t.shadow_2()),
        )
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
                button(if linked {
                    "paste-choice-linked"
                } else {
                    "paste-choice-unlinked"
                })
                .border(px(if active { 2. } else { 1. }))
                .border_color(if active { t.accent } else { t.border_soft })
                .bg(t.surface)
                .text_color(t.text)
                .hover(move |d| d.bg(t.surface_muted))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(choice) = s.input_router.overlays.paste_choice_mut() {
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
                .rounded(px(crate::theme::RADIUS_XS))
                .border_1()
                .border_color(rgba(0x00000000))
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(t.accent))
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Some(choice) = s.input_router.overlays.paste_choice_mut() {
                        choice.use_default = !choice.use_default;
                    }
                    cx.notify();
                }))
                .child(crate::ui::checkbox(choice.use_default, cx))
                .child("Use as default"),
        )
        .child(
            button("paste-choice-confirm")
                .border_1()
                .border_color(t.accent_strong)
                .bg(t.accent_strong)
                .text_color(t.accent_on)
                .on_click(cx.listener(|s, _, w, cx| s.confirm_paste_choice(w, cx)))
                .child("Paste"),
        )
        .into_any_element()
    }
}

fn url_display_title(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw.trim().strip_prefix("http://"))
        .unwrap_or(raw.trim());
    let cleaned = trimmed.trim_end_matches('/');
    if cleaned.is_empty() {
        raw.trim().chars().take(120).collect()
    } else {
        cleaned.chars().take(120).collect()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SpatialInsertionTarget {
    AttachToPendingRequest { request_id: Uuid, reference_world: (f64, f64) },
    AttachToDraftRequest { reference_world: (f64, f64) },
    InsideBoundary { page: Uuid, size: Uuid, local: (f64, f64) },
    OutsideBoundaries { world: (f64, f64) },
}

impl AppView {
    pub(super) fn paste_offset(&mut self) -> f64 {
        self.paste_count += 1;
        16. * self.paste_count as f64
    }

    fn non_overlapping_reference_world(&self, desired: (f64, f64), item_size: (f64, f64)) -> (f64, f64) {
        let (mut wx, wy) = desired;
        for page in &self.session.project().pages {
            for size in &page.sizes {
                let bx0 = size.x;
                let by0 = size.y;
                let bx1 = size.x + f64::from(size.width);
                let by1 = size.y + f64::from(size.height);
                let overlaps = wx < bx1
                    && wx + item_size.0 > bx0
                    && wy < by1
                    && wy + item_size.1 > by0;
                if overlaps {
                    wx = bx1 + 32.0;
                }
            }
        }
        (wx, wy)
    }

    pub(super) fn resolve_spatial_insertion_target(
        &self,
        explicit_world: Option<(f64, f64)>,
        item_size: (f64, f64),
        window: Option<&Window>,
    ) -> SpatialInsertionTarget {
        let [cam_x, cam_y, zoom] = self.camera;
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let (wx, wy) = if let Some(world) = explicit_world {
            world
        } else if let Some(win) = window {
            let mouse = win.mouse_position();
            let (mx, my) = (f64::from(mouse.x), f64::from(mouse.y));
            if (left..right).contains(&mx) && (top..bottom).contains(&my) {
                ((mx - cam_x) / zoom, (my - cam_y) / zoom)
            } else {
                let cx_screen = if right > left { (left + right) * 0.5 } else { 400.0 };
                let cy_screen = if bottom > top { (top + bottom) * 0.5 } else { 300.0 };
                ((cx_screen - cam_x) / zoom, (cy_screen - cam_y) / zoom)
            }
        } else {
            let cx_screen = if right > left { (left + right) * 0.5 } else { 400.0 };
            let cy_screen = if bottom > top { (top + bottom) * 0.5 } else { 300.0 };
            ((cx_screen - cam_x) / zoom, (cy_screen - cam_y) / zoom)
        };

        if explicit_world.is_some() {
            if let Some(draft) = &self.request_draft
                && let Some(area) = &draft.area
            {
                let bounds = area.shape.bounds();
                let (ax, ay) = area
                    .page
                    .and_then(|p| self.session.project().page(p).ok())
                    .and_then(|p| area.size.and_then(|s| p.size(s)).or_else(|| p.sizes.first()))
                    .map_or((0.0, 0.0), |s| (s.x, s.y));
                if wx >= ax + bounds.x
                    && wx <= ax + bounds.x + bounds.width
                    && wy >= ay + bounds.y
                    && wy <= ay + bounds.y + bounds.height
                {
                    let ref_world = self.non_overlapping_reference_world((wx, wy), item_size);
                    return SpatialInsertionTarget::AttachToDraftRequest {
                        reference_world: ref_world,
                    };
                }
            }
            for req in &self.session.project().requests {
                if let Some(area) = &req.area {
                    let bounds = area.shape.bounds();
                    let (ax, ay) = area
                        .page
                        .and_then(|p| self.session.project().page(p).ok())
                        .and_then(|p| area.size.and_then(|s| p.size(s)).or_else(|| p.sizes.first()))
                        .map_or((0.0, 0.0), |s| (s.x, s.y));
                    if wx >= ax + bounds.x
                        && wx <= ax + bounds.x + bounds.width
                        && wy >= ay + bounds.y
                        && wy <= ay + bounds.y + bounds.height
                    {
                        let ref_world = self.non_overlapping_reference_world((wx, wy), item_size);
                        return SpatialInsertionTarget::AttachToPendingRequest {
                            request_id: req.id,
                            reference_world: ref_world,
                        };
                    }
                }
            }
        }

        if let Some((page, size)) = self.boundary_at(wx, wy) {
            let max_x = (f64::from(size.width) - item_size.0).max(0.0);
            let max_y = (f64::from(size.height) - item_size.1).max(0.0);
            let local_x = (wx - size.x).clamp(0.0, max_x);
            let local_y = (wy - size.y).clamp(0.0, max_y);
            return SpatialInsertionTarget::InsideBoundary {
                page,
                size: size.id,
                local: (local_x, local_y),
            };
        }

        let safe_world = self.non_overlapping_reference_world((wx, wy), item_size);
        SpatialInsertionTarget::OutsideBoundaries { world: safe_world }
    }

    pub(super) fn place_external_picture_spatial(
        &mut self,
        uri: String,
        width: u32,
        height: u32,
        name: &str,
        source_path: Option<String>,
        explicit_world: Option<(f64, f64)>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let scale = (480. / width.max(1) as f64).min(1.);
        let w = width.max(1) as f64 * scale;
        let h = height.max(1) as f64 * scale;
        match self.resolve_spatial_insertion_target(explicit_world, (w, h), window) {
            SpatialInsertionTarget::InsideBoundary { page, size, local } => {
                if self.request_locks_page(page) {
                    self.error = Some("Wait for the active AI request on this page to finish before adding layers.".into());
                    cx.notify();
                    return;
                }
                let rect = Rect {
                    x: local.0,
                    y: local.1,
                    width: w,
                    height: h,
                };
                let mut element = empty_element(ElementKind::Image, rect);
                if !name.trim().is_empty() {
                    element.name = Some(name.chars().take(120).collect());
                }
                element.meta.image_source = source_path;
                let page_ref = self.session.project().page(page).ok();
                let element = Self::for_background(element, page_ref);
                let element = self.with_picked_colours(
                    element,
                    page_ref.map(|p| p.background.as_str()),
                );
                let id = element.id;
                let index = self.insertion_index(page, size);
                self.execute(
                    Command::InsertElements {
                        page_id: page,
                        parent_id: None,
                        index,
                        elements: vec![element],
                        picture_data_uri: Some(uri),
                        size_id: Some(size),
                    },
                    cx,
                );
                self.set_selected_element((page, id, size));
            }
            SpatialInsertionTarget::OutsideBoundaries { world } => {
                let id = Uuid::new_v4();
                let label = source_path.unwrap_or_else(|| {
                    if name.trim().is_empty() {
                        "Pasted picture".to_owned()
                    } else {
                        name.to_owned()
                    }
                });
                self.execute(
                    Command::AddReferenceItem {
                        item: desegnos_core::ReferenceItem {
                            id,
                            rect: Rect {
                                x: world.0,
                                y: world.1,
                                width: w,
                                height: h,
                            },
                            kind: desegnos_core::ReferenceKind::Image {
                                artwork: None,
                                picture: Uuid::nil(),
                                name: label,
                            },
                        },
                        picture_data_uri: Some(uri),
                    },
                    cx,
                );
                self.clear_elements();
                self.reference = Some(id);
            }
            SpatialInsertionTarget::AttachToPendingRequest {
                request_id,
                reference_world,
            } => {
                let id = Uuid::new_v4();
                let label = source_path.unwrap_or_else(|| {
                    if name.trim().is_empty() {
                        "Attached picture".to_owned()
                    } else {
                        name.to_owned()
                    }
                });
                self.execute_edit_commands(
                    vec![
                        Command::AddReferenceItem {
                            item: desegnos_core::ReferenceItem {
                                id,
                                rect: Rect {
                                    x: reference_world.0,
                                    y: reference_world.1,
                                    width: w,
                                    height: h,
                                },
                                kind: desegnos_core::ReferenceKind::Image {
                                    artwork: None,
                                    picture: Uuid::nil(),
                                    name: label,
                                },
                            },
                            picture_data_uri: Some(uri),
                        },
                        Command::AttachReferenceContext {
                            request_ids: vec![request_id],
                            item_ids: vec![id],
                        },
                    ],
                    cx,
                );
                self.clear_elements();
                self.reference = Some(id);
            }
            SpatialInsertionTarget::AttachToDraftRequest { reference_world } => {
                let id = Uuid::new_v4();
                let label = source_path.unwrap_or_else(|| {
                    if name.trim().is_empty() {
                        "Attached picture".to_owned()
                    } else {
                        name.to_owned()
                    }
                });
                self.execute(
                    Command::AddReferenceItem {
                        item: desegnos_core::ReferenceItem {
                            id,
                            rect: Rect {
                                x: reference_world.0,
                                y: reference_world.1,
                                width: w,
                                height: h,
                            },
                            kind: desegnos_core::ReferenceKind::Image {
                                artwork: None,
                                picture: Uuid::nil(),
                                name: label,
                            },
                        },
                        picture_data_uri: Some(uri),
                    },
                    cx,
                );
                if let Some(draft) = &mut self.request_draft {
                    let target = desegnos_core::RequestTarget::Reference { id };
                    if !draft.targets.contains(&target) {
                        draft.targets.push(target);
                        self.cache
                            .insert("request-targets".into(), json!(draft.targets));
                    }
                }
            }
        }
    }

    pub(super) fn place_external_text_or_url_spatial(
        &mut self,
        raw_text: String,
        explicit_world: Option<(f64, f64)>,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let single_http_url = (!trimmed.contains(char::is_whitespace))
            .then(|| {
                desegnos_core::limits::validate_http_url(trimmed)
                    .ok()
                    .map(|_| trimmed.to_owned())
            })
            .flatten();

        let item_size = if single_http_url.is_some() {
            (280.0, 88.0)
        } else {
            (260.0, 160.0)
        };
        match self.resolve_spatial_insertion_target(explicit_world, item_size, window) {
            SpatialInsertionTarget::InsideBoundary { page, size, local } => {
                if self.request_locks_page(page) {
                    self.error = Some("Wait for the active AI request on this page to finish before adding layers.".into());
                    cx.notify();
                    return;
                }
                let layout_width = self
                    .session
                    .project()
                    .page(page)
                    .ok()
                    .and_then(|p| p.size(size))
                    .map_or(800.0, |s| f64::from(s.width));
                let box_width = (layout_width - local.0 - 24.0).clamp(140.0, 520.0);
                let mut element = if let Some(url) = single_http_url {
                    let mut el = empty_element(
                        ElementKind::Link,
                        Rect {
                            x: local.0,
                            y: local.1,
                            width: box_width.min(320.0),
                            height: 28.0,
                        },
                    );
                    el.text = url_display_title(&url);
                    el.url = Some(url);
                    el
                } else {
                    let line_count = raw_text.lines().count().max(1) as f64;
                    let mut el = empty_element(
                        ElementKind::Text,
                        Rect {
                            x: local.0,
                            y: local.1,
                            width: box_width,
                            height: (line_count * 24.0).clamp(28.0, 320.0),
                        },
                    );
                    el.text = raw_text;
                    el
                };
                let page_ref = self.session.project().page(page).ok();
                element = Self::for_background(element, page_ref);
                element = self.with_picked_colours(
                    element,
                    page_ref.map(|p| p.background.as_str()),
                );
                let id = element.id;
                let index = self.insertion_index(page, size);
                self.execute(
                    Command::InsertElements {
                        page_id: page,
                        parent_id: None,
                        index,
                        elements: vec![element],
                        picture_data_uri: None,
                        size_id: Some(size),
                    },
                    cx,
                );
                self.set_selected_element((page, id, size));
            }
            SpatialInsertionTarget::OutsideBoundaries { world } => {
                let id = Uuid::new_v4();
                let kind = if let Some(url) = single_http_url {
                    let title = url_display_title(&url);
                    desegnos_core::ReferenceKind::Link { url, title }
                } else {
                    desegnos_core::ReferenceKind::Note { text: raw_text }
                };
                self.execute(
                    Command::AddReferenceItem {
                        item: desegnos_core::ReferenceItem {
                            id,
                            rect: Rect {
                                x: world.0,
                                y: world.1,
                                width: item_size.0,
                                height: item_size.1,
                            },
                            kind,
                        },
                        picture_data_uri: None,
                    },
                    cx,
                );
                self.clear_elements();
                self.reference = Some(id);
            }
            SpatialInsertionTarget::AttachToPendingRequest {
                request_id,
                reference_world,
            } => {
                let id = Uuid::new_v4();
                let kind = if let Some(url) = single_http_url {
                    let title = url_display_title(&url);
                    desegnos_core::ReferenceKind::Link { url, title }
                } else {
                    desegnos_core::ReferenceKind::Note { text: raw_text }
                };
                self.execute_edit_commands(
                    vec![
                        Command::AddReferenceItem {
                            item: desegnos_core::ReferenceItem {
                                id,
                                rect: Rect {
                                    x: reference_world.0,
                                    y: reference_world.1,
                                    width: item_size.0,
                                    height: item_size.1,
                                },
                                kind,
                            },
                            picture_data_uri: None,
                        },
                        Command::AttachReferenceContext {
                            request_ids: vec![request_id],
                            item_ids: vec![id],
                        },
                    ],
                    cx,
                );
                self.clear_elements();
                self.reference = Some(id);
            }
            SpatialInsertionTarget::AttachToDraftRequest { reference_world } => {
                let id = Uuid::new_v4();
                let kind = if let Some(url) = single_http_url {
                    let title = url_display_title(&url);
                    desegnos_core::ReferenceKind::Link { url, title }
                } else {
                    desegnos_core::ReferenceKind::Note { text: raw_text }
                };
                self.execute(
                    Command::AddReferenceItem {
                        item: desegnos_core::ReferenceItem {
                            id,
                            rect: Rect {
                                x: reference_world.0,
                                y: reference_world.1,
                                width: item_size.0,
                                height: item_size.1,
                            },
                            kind,
                        },
                        picture_data_uri: None,
                    },
                    cx,
                );
                if let Some(draft) = &mut self.request_draft {
                    let target = desegnos_core::RequestTarget::Reference { id };
                    if !draft.targets.contains(&target) {
                        draft.targets.push(target);
                        self.cache
                            .insert("request-targets".into(), json!(draft.targets));
                    }
                }
            }
        }
    }

    pub(super) fn paste_target(&self, window: &Window) -> Option<PasteTarget> {
        let project = self.session.project();
        let has = |page: Uuid, size: Uuid| {
            project
                .page(page)
                .ok()
                .is_some_and(|page| page.size(size).is_some())
        };
        let [x, y, zoom] = self.camera;
        let mouse = window.mouse_position();
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let (mx, my) = (f64::from(mouse.x), f64::from(mouse.y));
        let cursor_world = ((left..right).contains(&mx) && (top..bottom).contains(&my))
            .then_some(((mx - x) / zoom, (my - y) / zoom));
        let cursor_boundary = cursor_world.and_then(|(wx, wy)| self.boundary_at(wx, wy).map(|(p, s)| (p, s.id)));
        let selected = self.hits.iter().filter(|hit| {
            let target = (hit.page, hit.element.id, hit.size);
            self.selected == Some(target) || self.additional.contains(&target)
        });
        if let Some(hit) = selected
            .clone()
            .find(|hit| self.selected == Some((hit.page, hit.element.id, hit.size)))
            .or_else(|| selected.clone().next())
            && cursor_boundary.is_none_or(|b| b == (hit.page, hit.size))
        {
            let parent = hit.parent.filter(|parent| {
                selected.clone().all(|other| {
                    other.page == hit.page && other.size == hit.size && other.parent == Some(*parent)
                })
            });
            if let Some(mut target) = self.paste_sibling_target(hit, parent) {
                target.cursor_world = cursor_world;
                return Some(target);
            }
        }
        if let Some((wx, wy)) = cursor_world
            && let Some((page, size)) = self.boundary_at(wx, wy)
        {
            return Some(PasteTarget {
                page,
                size: size.id,
                parent: None,
                origin: (0., 0.),
                cursor_world: Some((wx, wy)),
            });
        }
        if let Some((page, size)) = self.boundary.filter(|&(page, size)| has(page, size)) {
            return Some(PasteTarget {
                page,
                size,
                parent: None,
                origin: (0., 0.),
                cursor_world,
            });
        }
        project.pages.first().and_then(|page| {
            page.sizes.first().map(|size| PasteTarget {
                page: page.id,
                size: size.id,
                parent: None,
                origin: (0., 0.),
                cursor_world,
            })
        })
    }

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
        self.paste_sibling_target(hit, hit.parent)
    }

    fn paste_sibling_target(&self, hit: &Hit, parent: Option<Uuid>) -> Option<PasteTarget> {
        let project = self.session.project();
        let size = project.page(hit.page).ok()?.size(hit.size)?;
        let parent = parent.filter(|parent| {
            desegnos_core::link_location(project, *parent)
                .is_none_or(|location| location.path.is_empty())
        });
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
            cursor_world: None,
        })
    }

    pub(super) fn paste_canvas_data(
        &mut self,
        mut data: Value,
        duplicate: bool,
        target: Option<PasteTarget>,
        cx: &mut Context<Self>,
    ) {
        if !data["authoredCopy"].is_null() {
            self.paste_authored_copy(&data, duplicate, target, cx);
            return;
        }
        let parsed = (|| -> Result<_, serde_json::Error> {
            Ok((
                serde_json::from_value::<Vec<Element>>(
                    data.get_mut("elements").map(Value::take).unwrap_or_default(),
                )?,
                serde_json::from_value::<Vec<ReferenceItem>>(
                    data.get_mut("reference")
                        .map(Value::take)
                        .unwrap_or_else(|| json!([])),
                )?,
                serde_json::from_value::<Vec<PendingRequest>>(
                    data.get_mut("requests")
                        .map(Value::take)
                        .unwrap_or_else(|| json!([])),
                )?,
                serde_json::from_value::<BTreeMap<Uuid, String>>(
                    data.get_mut("pictures").map(Value::take).unwrap_or_default(),
                )?,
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
        let fallback = target.map(|t| {
            let parent = if duplicate { None } else { t.parent };
            PasteTarget {
                page: t.page,
                size: t.size,
                parent,
                origin: if parent.is_some() { t.origin } else { (0., 0.) },
                cursor_world: if duplicate { None } else { t.cursor_world },
            }
        });
        let cursor_world = (!duplicate)
            .then(|| target.and_then(|t| t.cursor_world))
            .flatten();
        let cursor_element_delta = cursor_world.and_then(|(wx, wy)| {
            let target_size = boundary.as_ref()?;
            let (min_x, min_y, max_x, max_y) = elements.iter().fold(
                (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
                |(min_x, min_y, max_x, max_y), el| {
                    (
                        min_x.min(el.rect.x),
                        min_y.min(el.rect.y),
                        max_x.max(el.rect.x + el.rect.width),
                        max_y.max(el.rect.y + el.rect.height),
                    )
                },
            );
            if !min_x.is_finite() {
                return None;
            }
            let cx = (min_x + max_x) * 0.5;
            let cy = (min_y + max_y) * 0.5;
            Some((wx - target_size.x - cx, wy - target_size.y - cy))
        });
        let step = if cursor_element_delta.is_some() {
            0.
        } else if duplicate || elements.is_empty() {
            16.
        } else {
            self.paste_offset()
        };
        let extras = 16.;
        let cross_project = data["projectId"] != json!(self.session.project().id);
        let origins = clipboard_origins(&data);
        let sources = data["sources"].as_array().map(Vec::as_slice).unwrap_or_default();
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
            let source = origin
                .or_else(|| boundary.as_ref().map(|size| (size.x, size.y)))
                .unwrap_or((0., 0.));
            let parent_origin = destination.map_or((0., 0.), |destination| destination.origin);
            if let Some((dx, dy)) = cursor_element_delta {
                element.rect.x += dx - parent_origin.0;
                element.rect.y += dy - parent_origin.1;
            } else {
                element.rect.x += step - source.0 - parent_origin.0;
                element.rect.y += step - source.1 - parent_origin.1;
            }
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
            match &mut item.kind {
                ReferenceKind::Element { element } => renew(element, &mut ids, cross_project),
                ReferenceKind::Image { artwork,.. } => *artwork=None,
                _ => {}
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
                    let layout = project.page(page_id).ok()?.size(size_id)?;
                    let index = super::canvas_items::canvas_insertion_index(layout, parent);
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
        let mut commands = vec![Command::PasteCanvas {
            insertions,
            reference,
            requests,
            pictures,
        }];
        let pending_delete = (!duplicate)
            .then(|| self.pending_cut_delete_command(&data))
            .flatten();
        let consumed_cut = pending_delete.is_some();
        if let Some(delete) = pending_delete {
            commands.push(delete);
        }
        if commands.len() > 1 {
            if !self.execute_edit_commands(commands, cx) {
                return;
            }
        } else {
            self.execute(commands.pop().unwrap(), cx);
        }
        if consumed_cut {
            self.clear_pending_cut();
        }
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
