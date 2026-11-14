//! Properties dock: layer fields that read "Mixed" across a selection and edit every selected
//! layer, grouped into the same sections as the web editor.
use super::*;
use super::property_fields::FieldRule;
use desegnos_core::{
    ElementLayout, ElementPadding, ElementPatch, ElementStyle, ElementTextStyle, InputType,
    PendingRequest, ReferenceKind, RequestShape, RequestTarget, SizingMode, StackAlign,
    StackDirection, StackJustify, TextAlign, limits,
};
use gpui_component::{input::Input, slider::Slider};

pub(super) fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix("px").unwrap_or(text).trim();
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn bounded(text: &str, min: f64, max: f64) -> Option<f64> {
    number(text).filter(|value| (min..=max).contains(value))
}

/// A hyperlink is a web address or a path to one of this project's boundaries.
fn valid_link(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || (value.starts_with('/') && !value.starts_with("//"))
        || limits::valid_http_url(value)
}

/// An Embed needs a target: a web address or one of this project's page paths.
fn valid_embed_address(value: &str) -> bool {
    !value.trim().is_empty() && valid_link(value)
}

fn normalize_angle(value: f64) -> f64 {
    let wrapped = ((value % 360.) + 360.) % 360.;
    let wrapped = if wrapped > 180. {
        wrapped - 360.
    } else {
        wrapped
    };
    (wrapped * 100.).round() / 100.
}

fn input_type_label(input_type: &InputType) -> &'static str {
    match input_type {
        InputType::Text => "text",
        InputType::Email => "email",
        InputType::Password => "password",
        InputType::Number => "number",
        InputType::Search => "search",
        InputType::Tel => "tel",
        InputType::Url => "url",
        InputType::Date => "date",
        InputType::Time => "time",
        InputType::Color => "color",
        InputType::Range => "range",
        InputType::File => "file",
    }
}

fn parse_input_type(value: &str) -> InputType {
    match value {
        "email" => InputType::Email,
        "password" => InputType::Password,
        "number" => InputType::Number,
        "search" => InputType::Search,
        "tel" => InputType::Tel,
        "url" => InputType::Url,
        "date" => InputType::Date,
        "time" => InputType::Time,
        "color" => InputType::Color,
        "range" => InputType::Range,
        "file" => InputType::File,
        _ => InputType::Text,
    }
}

fn align_value(align: TextAlign) -> &'static str {
    match align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
    }
}

fn parse_align(value: &str) -> TextAlign {
    match value {
        "center" => TextAlign::Center,
        "right" => TextAlign::Right,
        _ => TextAlign::Left,
    }
}

/// A request target as "Layer · Rectangle 1", matching the web editor.
fn request_target_label(project: &Project, target: &RequestTarget) -> String {
    match target {
        RequestTarget::Element { id, .. } => project
            .element(*id)
            .map(|(_, element)| element.label())
            .unwrap_or_else(|| "Layer".into()),
        RequestTarget::Boundary { page, .. } => project
            .page(*page)
            .map(|page| page.name.clone())
            .unwrap_or_else(|_| "Boundary".into()),
        RequestTarget::Reference { id } => project
            .reference
            .iter()
            .find(|item| item.id == *id)
            .map(|item| match &item.kind {
                ReferenceKind::Element { element, .. } => element.label(),
                ReferenceKind::Note { text } => text
                    .trim()
                    .split('\n')
                    .next()
                    .filter(|line| !line.is_empty())
                    .unwrap_or("Note")
                    .to_owned(),
                ReferenceKind::Link { title, url } => {
                    let title = title.trim();
                    if title.is_empty() {
                        url.trim().to_owned()
                    } else {
                        title.to_owned()
                    }
                }
                ReferenceKind::Image { name, .. } => {
                    let name = name.trim();
                    if name.is_empty() {
                        "Picture".into()
                    } else {
                        name.to_owned()
                    }
                }
                ReferenceKind::Swatch { color } => color.clone(),
            })
            .unwrap_or_else(|| "Reference".into()),
        RequestTarget::Pointer { .. } => "Pointer".into(),
    }
}

fn request_target_kind(target: &RequestTarget) -> &'static str {
    match target {
        RequestTarget::Element { .. } => "Layer",
        RequestTarget::Boundary { .. } => "Boundary",
        RequestTarget::Reference { .. } => "Reference",
        RequestTarget::Pointer { .. } => "Pointer",
    }
}

/// The request's drawn area, or "No area" when it names none.
fn request_area_label(area: Option<&desegnos_core::RequestArea>) -> &'static str {
    match area.map(|area| &area.shape) {
        None => "No area",
        Some(RequestShape::Rect { .. }) => "Rectangle area",
        Some(RequestShape::Ellipse { .. }) => "Ellipse area",
        Some(RequestShape::Polygon { .. }) => "Polygon area",
        Some(RequestShape::Freehand { .. }) => "Freehand area",
    }
}

/// The element's own label, with a box reading as a rectangle.
pub(super) fn kind_label(element: &Element) -> String {
    match &element.kind {
        ElementKind::Box => "Rectangle".into(),
        ElementKind::Input { input_type } => format!("{} input", input_type_label(input_type)),
        kind => kind.label().to_owned(),
    }
}

fn is_text_kind(kind: &ElementKind) -> bool {
    matches!(
        kind,
        ElementKind::Text
            | ElementKind::Button
            | ElementKind::Link
            | ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio
    )
}

fn layout_padding(layout: &ElementLayout) -> f64 {
    match layout {
        ElementLayout::Free => 0.,
        ElementLayout::Stack { padding, .. } | ElementLayout::Grid { padding, .. } => *padding,
    }
}

fn element_padding(element: &Element) -> ElementPadding {
    let fallback = layout_padding(&element.layout);
    element.style.padding.unwrap_or(ElementPadding {
        top: fallback,
        right: fallback,
        bottom: fallback,
        left: fallback,
    })
}

fn uniform_padding(padding: &ElementPadding) -> Option<f64> {
    (padding.top == padding.right
        && padding.right == padding.bottom
        && padding.bottom == padding.left)
        .then_some(padding.top)
}

fn with_padding_side(padding: ElementPadding, side: usize, value: f64) -> ElementPadding {
    let mut next = padding;
    match side {
        0 => next.top = value,
        1 => next.right = value,
        2 => next.bottom = value,
        _ => next.left = value,
    }
    next
}

fn with_layout_padding(layout: &ElementLayout, value: f64) -> ElementLayout {
    match layout {
        ElementLayout::Free => ElementLayout::Free,
        ElementLayout::Stack {
            direction,
            gap,
            align,
            justify,
            wrap,
            ..
        } => ElementLayout::Stack {
            direction: *direction,
            gap: *gap,
            padding: value,
            align: *align,
            justify: *justify,
            wrap: *wrap,
        },
        ElementLayout::Grid { columns, gap, .. } => ElementLayout::Grid {
            columns: *columns,
            gap: *gap,
            padding: value,
        },
    }
}

fn flow_value(layout: &ElementLayout) -> &'static str {
    match layout {
        ElementLayout::Free => "free",
        ElementLayout::Stack { .. } => "stack",
        ElementLayout::Grid { .. } => "grid",
    }
}

fn sizing_value(hit: &Hit, width: bool) -> &'static str {
    let sizing = &hit.element.style.sizing;
    let mode = if width { sizing.width } else { sizing.height };
    match mode {
        SizingMode::Fixed => "fixed",
        SizingMode::Fit => "fit",
        SizingMode::Fill => "fill",
    }
}

fn parse_sizing(value: &str) -> SizingMode {
    match value {
        "fit" => SizingMode::Fit,
        "fill" => SizingMode::Fill,
        _ => SizingMode::Fixed,
    }
}

/// The value every selected layer shares, or `None` when they differ.
fn shared<T: PartialEq + Clone>(hits: &[Hit], value: impl Fn(&Element) -> T) -> Option<T> {
    let first = value(&hits.first()?.element);
    hits.iter()
        .all(|hit| value(&hit.element) == first)
        .then_some(first)
}

impl AppView {
    fn execute_patches(
        &mut self,
        patches: BTreeMap<Uuid, Vec<ElementPatch>>,
        cx: &mut Context<Self>,
    ) {
        for (page_id, patches) in patches {
            if patches.is_empty() {
                continue;
            }
            self.execute(Command::UpdateElements { page_id, patches }, cx);
        }
    }

    /// One patch per selected layer. `sized` edits the layer's current size (or every size when
    /// All sizes is on); unsized content edits change the shared base value.
    fn patch_targets(
        &mut self,
        targets: &[Hit],
        sized: bool,
        cx: &mut Context<Self>,
        patch: impl Fn(&Hit) -> ElementPatch,
    ) {
        let all_sizes = self.edit_all_sizes;
        let mut groups: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in targets {
            let mut patch = patch(hit);
            if sized {
                if all_sizes {
                    patch.size_id = None;
                    patch.all_sizes = true;
                } else {
                    patch.size_id = Some(hit.size);
                }
            }
            groups.entry(hit.page).or_default().push(patch);
        }
        self.execute_patches(groups, cx);
    }

    fn patch_style(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementStyle),
    ) {
        self.patch_targets(targets, true, cx, move |hit| {
            let mut style = hit.element.style.clone();
            change(&mut style);
            ElementPatch {
                id: hit.element.id,
                style: Some(style),
                ..Default::default()
            }
        });
    }

    fn patch_text_style(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(&mut ElementTextStyle),
    ) {
        self.patch_style(targets, cx, move |style| change(&mut style.text_style));
    }

    pub(super) fn set_style_reference(
        &mut self,
        targets: &[Hit],
        reference: &'static str,
        id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        self.patch_style(targets, cx, move |style| match reference {
            "fill" => style.references.fill = id,
            "stroke" => style.references.stroke = id,
            "textColour" => style.references.text_colour = id,
            _ => style.references.text = id,
        });
    }

    /// Commits a page of property drafts, kept for the canvas's inline text editor.
    pub(super) fn commit_property(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        path: &str,
        _original: &Value,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if path != "/text" {
            return;
        }
        let Some(hit) = self
            .hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)
            .cloned()
        else {
            return;
        };
        if hit.element.text == text {
            return;
        }
        self.patch_targets(std::slice::from_ref(&hit), false, cx, |hit| ElementPatch {
            id: hit.element.id,
            text: Some(text.to_owned()),
            ..Default::default()
        });
    }

    pub(super) fn flush_properties(&mut self, cx: &mut Context<Self>) {
        self.commit_text_draft(cx);
        self.commit_inline_text(cx);
        let pending = self
            .property_fields
            .inputs
            .values()
            .filter_map(|field| {
                let text = field.state.read(cx).value().to_string();
                (text != field.initial).then(|| (text, field.commit.clone()))
            })
            .collect::<Vec<_>>();
        for (text, commit) in pending {
            commit(self, &text, cx);
        }
    }

    pub(super) fn render_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut signature = self
            .selection()
            .iter()
            .map(|hit| format!("{}{}", hit.element.id, hit.size))
            .collect::<String>();
        if let Some(request) = self.selected_request() {
            signature.push_str(&request.id.to_string());
        }
        if self.cache.get("property-signature") != Some(&json!(signature)) {
            self.cache.retain(|key, _| !key.starts_with("property:"));
            self.cache
                .insert("property-signature".into(), json!(signature));
            self.fields.reset_prefix("property");
            self.property_fields.clear();
        }
        let mut body = div()
            .id("properties-scroll")
            .h(px(self.dock_layout.properties_height as f32))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p(px(crate::theme::SPACE_5))
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        if self.reference.is_some() {
            return self.reference_properties(body, window, cx);
        }
        if self.pointer.is_some() {
            return self.pointer_properties(body, window, cx);
        }
        if let Some(request) = self.selected_request() {
            return self.request_properties(body, &request, window, cx);
        }
        if self.boundary.is_some() && self.selection().is_empty() {
            return self.boundary_properties(body, window, cx);
        }
        let hits = self.selection();
        if hits.is_empty() {
            let project = self.session.project();
            let name = project.name.clone();
            let untitled = self.workspace["untitled"] == true;
            let show_grid = project.show_grid;
            let snap = project.grid_settings.snap;
            body = body.child(self.field_labeled_text(
                property_fields::LabeledText {
                    key: "property-project-name",
                    label: "Project",
                    value: Some(&name),
                    placeholder: "Project",
                },
                move |s, text, cx| {
                    let name = text.trim().to_owned();
                    if name.is_empty() || name == s.session.project().name {
                        return;
                    }
                    s.execute(Command::RenameProject { name }, cx);
                },
                window,
                cx,
            ));
            if untitled {
                body = body.child(
                    div().w_full().flex().child(
                        crate::ui::dock_action("property-save-project", "Save project…", cx)
                            .on_click(cx.listener(|s, _, _, cx| s.save(cx))),
                    ),
                );
            }
            let mut checks = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_3))
                .child(self.field_check(
                    "property-dot-grid",
                    "Dot grid",
                    show_grid,
                    move |s, cx| s.execute(Command::SetGrid { enabled: !show_grid }, cx),
                    cx,
                ));
            checks = checks.child(self.field_check(
                "property-snap",
                "Snap",
                snap,
                move |s, cx| {
                    let mut settings = s.session.project().grid_settings;
                    settings.snap = !snap;
                    s.execute(Command::SetGridSettings { settings }, cx);
                },
                cx,
            ));
            return body.child(checks);
        }
        self.element_properties(body, hits, window, cx)
    }

    /// The selected request's own view: its words, what it targets, and its area.
    fn request_properties(
        &mut self,
        mut body: Stateful<Div>,
        request: &PendingRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let id = request.id;
        let labels = {
            let project = self.session.project();
            request
                .targets
                .iter()
                .map(|target| {
                    format!(
                        "{} · {}",
                        request_target_kind(target),
                        request_target_label(project, target)
                    )
                })
                .collect::<Vec<_>>()
        };
        let area = request_area_label(request.area.as_ref()).to_owned();
        let state = self.property_state(
            "property-request-text",
            &request.text,
            "Describe what should happen here",
            FieldMode::Multiline,
            false,
            Rc::new(move |s, text, cx| {
                let Some(mut request) = s
                    .session
                    .project()
                    .requests
                    .iter()
                    .find(|request| request.id == id)
                    .cloned()
                else {
                    return;
                };
                if request.text == text {
                    return;
                }
                request.text = text.to_owned();
                s.execute(Command::UpdateRequest { request }, cx);
            }),
            None,
            window,
            cx,
        );
        body = body.child(
            div()
                .w_full()
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_BOLD)
                .child("Request"),
        );
        body = body.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_3))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_REGULAR)
                        .text_color(t.muted)
                        .child("What to make or change"),
                )
                .child(
                    Input::new(&state)
                        .small()
                        .h(px(84.))
                        .w_full()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_size(px(crate::theme::TEXT_SM)),
                ),
        );
        let mut targets = div().w_full().flex().flex_col().gap(px(1.));
        if labels.is_empty() {
            targets = targets.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("No targets: this request makes new reference outside every boundary."),
            );
        }
        for label in labels {
            targets = targets.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .gap(px(crate::theme::SPACE_3))
                    .text_size(px(crate::theme::TEXT_SM))
                    .child("•")
                    .child(div().min_w(px(0.)).child(label)),
            );
        }
        body = body.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_3))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_REGULAR)
                        .text_color(t.muted)
                        .child("Targets"),
                )
                .child(targets),
        );
        body = body.child(
            div()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .child(area),
        );
        let attachable = {
            let project = self.session.project();
            project
                .reference
                .iter()
                .filter(|item| {
                    let ReferenceKind::Note { text } = &item.kind else {
                        return true;
                    };
                    !request.attachments.iter().any(|attachment| {
                        attachment
                            .text
                            .as_deref()
                            .is_some_and(|attached| !attached.is_empty() && attached == text)
                    })
                })
                .map(|item| {
                    let target = RequestTarget::Reference { id: item.id };
                    (item.id, request_target_label(project, &target))
                })
                .collect::<Vec<_>>()
        };
        if !attachable.is_empty() {
            let mut list = div().w_full().flex().flex_col().gap(px(1.));
            for (item_id, label) in attachable {
                list = list.child(
                    div().w_full().flex().child(
                        crate::ui::dock_action(
                            format!("property-attach-reference-{item_id}"),
                            format!("Attach {label}"),
                            cx,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.execute(
                                Command::AttachReferenceContext {
                                    request_ids: vec![id],
                                    item_ids: vec![item_id],
                                },
                                cx,
                            );
                        })),
                    ),
                );
            }
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .font_weight(crate::theme::WEIGHT_REGULAR)
                            .text_color(t.muted)
                            .child("Attach reference"),
                    )
                    .child(list),
            );
        }
        if !request.attachments.is_empty() {
            let mut list = div().w_full().flex().flex_col().gap(px(1.));
            for attachment in &request.attachments {
                list = list.child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child(attachment.name.clone()),
                );
            }
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .font_weight(crate::theme::WEIGHT_REGULAR)
                            .text_color(t.muted)
                            .child("Attachments"),
                    )
                    .child(list),
            );
        }
        body = body.child(
            div().w_full().flex().child(
                crate::ui::dock_action("property-delete-request", "Delete request", cx)
                    .text_color(t.danger)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.selected_items.remove(&CanvasItem::Request(id));
                        s.execute(
                            Command::DeleteItems {
                                elements: vec![],
                                reference_ids: vec![],
                                pointer_ids: vec![],
                                request_ids: vec![id],
                                page_ids: vec![],
                                size_ids: vec![],
                                linked_ids: vec![],
                            },
                            cx,
                        );
                        cx.notify();
                    })),
            ),
        );
        body
    }

    fn element_properties(
        &mut self,
        mut body: Stateful<Div>,
        hits: Vec<Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut seen = BTreeSet::new();
        let hits: Vec<Hit> = hits
            .into_iter()
            .filter(|hit| seen.insert((hit.page, hit.element.id)))
            .collect();
        let single = (hits.len() == 1).then(|| hits[0].clone());
        let multi = hits.len() > 1;
        let same_kind = shared(&hits, |e| e.kind.clone());
        let kind = same_kind
            .clone()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let text_kind = same_kind.is_some() && is_text_kind(&kind);
        let visual = hits
            .iter()
            .all(|hit| hit.element.kind != ElementKind::Group);
        let page_sizes = self
            .session
            .project()
            .page(hits[0].page)
            .map(|page| page.sizes.len())
            .unwrap_or(1);

        let mut title = div()
            .w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_3));
        title = title.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_BOLD)
                .child(match &single {
                    Some(hit) => hit.element.label(),
                    None => format!("{} layers", hits.len()),
                }),
        );
        if let Some(hit) = &single {
            title = title.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(kind_label(&hit.element)),
            );
        }
        if page_sizes > 1 {
            title = title.child(self.field_segmented(
                "property-scope",
                Some(if self.edit_all_sizes { "all" } else { "this" }),
                &[("this", "This size"), ("all", "All sizes")],
                |s, value, cx| {
                    s.flush_properties(cx);
                    s.edit_all_sizes = value == "all";
                    cx.notify();
                },
                cx,
            ));
        }
        body = body.child(title);

        if let Some(hit) = &single {
            let target = hit.clone();
            let label = hit.element.label();
            let name = self.field_text(
                "property-name",
                Some(&label),
                "Name",
                move |s, text, cx| {
                    let name = text.trim();
                    if name == target.element.label() {
                        return;
                    }
                    let value = (!name.is_empty()).then(|| name.to_owned());
                    s.patch_targets(std::slice::from_ref(&target), false, cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            name: Some(value.clone()),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            );
            if self.focus_name
                && let Some(field) = self.property_fields.inputs.get("property-name")
            {
                window.focus(&field.state.read(cx).focus_handle(cx));
                self.focus_name = false;
            }
            body = body.child(name);
        }

        if text_kind {
            let section = self.text_section(&hits, &kind, window, cx);
            body = body.child(self.property_section("props-text", "Text", section, cx));
        }

        let layout = self.layout_section(&hits, single.as_ref(), window, cx);
        body = body.child(self.property_section("props-layout", "Layout", layout, cx));

        if visual {
            let section = self.appearance_section(&hits, multi, same_kind.as_ref(), window, cx);
            body = body.child(self.property_section("props-appearance", "Appearance", section, cx));
        }

        let media_kind = matches!(
            kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        );
        let image_kind = kind == ElementKind::Image;
        if (image_kind && single.is_some()) || media_kind {
            let section = self.content_section(&hits, single.as_ref(), &kind, window, cx);
            body = body.child(self.property_section("props-content", "Content", section, cx));
        }

        if matches!(kind, ElementKind::Code { .. })
            && let Some(hit) = &single
        {
            let section = self.code_section(hit, window, cx);
            body = body.child(self.property_section("props-code", "Code", section, cx));
        }

        if visual {
            let section = self.shadow_section(&hits, window, cx);
            body = body.child(self.property_section("props-shadow", "Shadow", section, cx));
        }

        if let (Some(hit), Some(linked)) = (&single, self.linked_definition(&hits[0])) {
            let target = hit.clone();
            body = body.child(self.field_text(
                "property-linked-name",
                Some(&linked.name),
                "Linked element name",
                move |s, text, cx| {
                    let name = text.trim();
                    if name.is_empty() {
                        return;
                    }
                    s.patch_targets(std::slice::from_ref(&target), false, cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            linked_name: Some(Some(name.to_owned())),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            ));
        }

        if let Some(actions) = self.link_actions(&hits, single.as_ref(), cx) {
            body = body.child(actions);
        }

        let hyperlink = single.as_ref().is_some_and(|hit| {
            matches!(
                hit.element.kind,
                ElementKind::Text | ElementKind::Box | ElementKind::Button
            )
        });
        if hyperlink && let Some(hit) = &single {
            let section = self.link_section(hit, window, cx);
            body = body.child(self.property_section("props-link", "Link", section, cx));
        }

        if let Some(hit) = &single {
            let source = desegnos_core::PointerSource::Element {
                page_id: hit.page,
                element_id: hit.element.id,
                size_id: None,
            };
            if let Some(note) = self.behaviour_note(&source, cx) {
                body = body.child(self.property_section("props-behaviour", "Behaviour", note, cx));
            }
            body = body.child(self.element_request_area(hit, window, cx));
        }

        if multi {
            let mut labels: Vec<String> = vec![];
            for label in hits.iter().map(|hit| kind_label(&hit.element)) {
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
            body = body.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(labels.join(", ")),
            );
        }
        body
    }

    fn text_section(
        &mut self,
        hits: &[Hit],
        kind: &ElementKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let text_style = shared(hits, |e| e.style.text_style.clone());
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        body = body.child(self.style_picker(
            "property-text-style",
            "Text style",
            true,
            "text",
            shared(hits, |e| e.style.references.text).flatten(),
            &targets,
            window,
            cx,
        ));
        let family = text_style.as_ref().map(|style| style.font_family.clone());
        body = body.child(self.font_field(
            "property-font",
            family.as_deref(),
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, cx| {
                    let Some(family) = value else { return };
                    s.patch_text_style(&targets, cx, move |style| {
                        style.font_family = family.clone();
                    });
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            window,
            cx,
        ));
        if let Some(family) = &family
            && let Some(notice) = self.font_notice(family, cx)
        {
            body = body.child(notice);
        }
        let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
        grid = grid.child(self.field_number(
            "property-text-size",
            "S",
            Some("px"),
            text_style.as_ref().map(|style| style.size),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(size) =
                        bounded(text, limits::TEXT_SIZE_RANGE.0, limits::TEXT_SIZE_RANGE.1)
                    else {
                        return;
                    };
                    s.patch_text_style(&targets, cx, move |style| style.size = size);
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            FieldRule::number(Some(limits::TEXT_SIZE_RANGE.0), Some(limits::TEXT_SIZE_RANGE.1)),
            window,
            cx,
        ));
        grid = grid.child(self.field_number(
            "property-text-weight",
            "W",
            None,
            text_style.as_ref().map(|style| f64::from(style.weight)),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(weight) = bounded(text, 1., f64::from(limits::MAX_FONT_WEIGHT)) else {
                        return;
                    };
                    let weight = weight.round() as u16;
                    s.patch_text_style(&targets, cx, move |style| style.weight = weight);
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            FieldRule::number(Some(1.), Some(f64::from(limits::MAX_FONT_WEIGHT))),
            window,
            cx,
        ));
        grid = grid.child(self.field_number(
            "property-text-line-height",
            "LH",
            None,
            text_style.as_ref().map(|style| style.line_height),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(height) = bounded(text, 0., f64::MAX) else {
                        return;
                    };
                    s.patch_text_style(&targets, cx, move |style| style.line_height = height);
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            FieldRule::number(Some(0.), None),
            window,
            cx,
        ));
        grid = grid.child(self.field_number(
            "property-text-letter-spacing",
            "LS",
            Some("px"),
            text_style.as_ref().map(|style| style.letter_spacing),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(spacing) = number(text) else { return };
                    s.patch_text_style(&targets, cx, move |style| style.letter_spacing = spacing);
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            FieldRule::number(None, None),
            window,
            cx,
        ));
        body = body.child(grid);
        let text_colour = shared(hits, |e| e.style.text_style.color.clone());
        let colour = self.colour_field(
            "property-text-colour",
            "Text colour",
            text_colour.as_deref(),
            text_colour.is_none(),
            "#1a1a1a",
            true,
            "text",
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, cx| {
                    let colour = value.unwrap_or_else(|| "#1a1a1a".into());
                    s.remember_picked("text", Some(&colour));
                    s.patch_text_style(&targets, cx, move |style| {
                        style.color = colour.clone();
                    });
                    s.patch_style(&targets, cx, |style| style.references.text_colour = None);
                }
            },
            window,
            cx,
        );
        body = body.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(div().flex_1().min_w(px(0.)).child(colour))
                .child(self.style_picker(
                    "property-text-colour-style",
                    "Text colour style",
                    false,
                    "textColour",
                    shared(hits, |e| e.style.references.text_colour).flatten(),
                    &targets,
                    window,
                    cx,
                )),
        );
        body = body.child(self.field_check(
            "property-italic",
            "Italic",
            text_style.as_ref().is_some_and(|style| style.italic),
            {
                let targets = targets.clone();
                let italic = text_style.as_ref().is_some_and(|style| style.italic);
                move |s, cx| {
                    s.patch_text_style(&targets, cx, move |style| style.italic = !italic);
                    s.patch_style(&targets, cx, |style| style.references.text = None);
                }
            },
            cx,
        ));
        body = body.child(self.field_choice(
            "property-text-align",
            "Align",
            text_style.as_ref().map(|style| align_value(style.align)),
            &[("left", "Left"), ("center", "Center"), ("right", "Right")],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let align = parse_align(value);
                    s.patch_text_style(&targets, cx, move |style| style.align = align);
                }
            },
            cx,
        ));
        if let ElementKind::Input { input_type } = kind {
            body = body.child(self.field_choice(
                "property-input-type",
                "Input type",
                Some(input_type_label(input_type)),
                &[
                    ("text", "Text"),
                    ("email", "Email"),
                    ("password", "Password"),
                    ("number", "Number"),
                    ("search", "Search"),
                    ("tel", "Tel"),
                    ("url", "Url"),
                    ("date", "Date"),
                    ("time", "Time"),
                    ("color", "Color"),
                    ("range", "Range"),
                    ("file", "File"),
                ],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        let input_type = parse_input_type(value);
                        s.patch_targets(&targets, false, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            input_type: Some(input_type),
                            ..Default::default()
                        });
                    }
                },
                cx,
            ));
        }
        if let ElementKind::Select { options } = kind {
            let options = options.join("\n");
            body = body.child(self.field_long_text(
                "property-options",
                Some(&options),
                "One option per line",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let options = text
                            .split('\n')
                            .map(str::trim)
                            .filter(|option| !option.is_empty())
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        if options.is_empty() {
                            return;
                        }
                        s.patch_targets(&targets, false, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            options: Some(options.clone()),
                            ..Default::default()
                        });
                    }
                },
                window,
                cx,
            ));
        }
        let text = shared(hits, |e| e.text.clone());
        body = body.child(self.field_long_text(
            "property-text",
            text.as_deref(),
            "Text",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let value = text.to_owned();
                    s.patch_targets(&targets, false, cx, move |hit| ElementPatch {
                        id: hit.element.id,
                        text: Some(value.clone()),
                        ..Default::default()
                    });
                }
            },
            window,
            cx,
        ));
        body
    }

    fn layout_section(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
        grid = grid.child(self.field_number(
            "property-x",
            "X",
            None,
            shared(hits, |e| e.rect.x),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(value) = number(text) else { return };
                    s.patch_targets(&targets, true, cx, move |hit| ElementPatch {
                        id: hit.element.id,
                        rect: Some(desegnos_core::Rect {
                            x: value,
                            ..hit.element.rect
                        }),
                        ..Default::default()
                    });
                }
            },
            FieldRule::number(None, None),
            window,
            cx,
        ));
        grid = grid.child(self.field_number(
            "property-y",
            "Y",
            None,
            shared(hits, |e| e.rect.y),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(value) = number(text) else { return };
                    s.patch_targets(&targets, true, cx, move |hit| ElementPatch {
                        id: hit.element.id,
                        rect: Some(desegnos_core::Rect {
                            y: value,
                            ..hit.element.rect
                        }),
                        ..Default::default()
                    });
                }
            },
            FieldRule::number(None, None),
            window,
            cx,
        ));
        for (width, prefix) in [(true, "W"), (false, "H")] {
            let value = shared(hits, |element| {
                if width {
                    element.rect.width
                } else {
                    element.rect.height
                }
            });
            let mut cell = div().flex().items_center().gap(px(crate::theme::SPACE_1)).min_w(px(0.));
            let minimum = if !width
                && targets
                    .first()
                    .is_some_and(|hit| hit.element.kind == ElementKind::Line)
            {
                0.
            } else {
                1.
            };
            cell = cell.child(div().flex_1().min_w(px(0.)).child(self.field_number(
                if width {
                    "property-width"
                } else {
                    "property-height"
                },
                prefix,
                None,
                value,
                "Mixed",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let Some(value) =
                            bounded(text, minimum, f64::from(limits::MAX_VIEWPORT_SIDE))
                        else {
                            return;
                        };
                        s.patch_targets(&targets, true, cx, move |hit| {
                            let mut rect = hit.element.rect;
                            if width {
                                rect.width = value;
                            } else {
                                rect.height = value;
                            }
                            ElementPatch {
                                id: hit.element.id,
                                rect: Some(rect),
                                ..Default::default()
                            }
                        });
                    }
                },
                FieldRule::number(Some(minimum), Some(f64::from(limits::MAX_VIEWPORT_SIDE))),
                window,
                cx,
            )));
            if let Some(hit) = single {
                let sizing = value.map(|_| sizing_value(hit, width)).unwrap_or("fixed");
                cell = cell.child(self.field_select(
                    if width {
                        "property-sizing-width"
                    } else {
                        "property-sizing-height"
                    },
                    Some(px(32.)),
                    sizing,
                    &[("fixed", "Fixed"), ("fit", "Hug"), ("fill", "Fill")],
                    {
                        let targets = targets.clone();
                        move |s, value, cx| {
                            let mode = parse_sizing(value);
                            s.patch_style(&targets, cx, move |style| {
                                if width {
                                    style.sizing.width = mode;
                                } else {
                                    style.sizing.height = mode;
                                }
                            });
                        }
                    },
                    window,
                    cx,
                ));
            }
            grid = grid.child(cell);
        }
        grid = grid.child(self.field_number(
            "property-rotation",
            "°",
            None,
            shared(hits, |e| normalize_angle(e.rotation)),
            "Mixed",
            {
                let targets = targets.clone();
                move |s: &mut AppView, text: &str, cx| {
                    let Some(value) = number(text) else { return };
                    let value = normalize_angle(value);
                    s.patch_targets(&targets, false, cx, move |hit| ElementPatch {
                        id: hit.element.id,
                        rotation: Some(value),
                        ..Default::default()
                    });
                }
            },
            FieldRule::number(None, None),
            window,
            cx,
        ));
        body = body.child(grid);

        if let Some(hit) = single {
            let open = self
                .cache
                .get("property-limits-open")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            body = body.child(div().w_full().flex().child(crate::ui::dock_action(
                "property-limits",
                "Min / max",
                cx,
            ).on_click(cx.listener(|s, _, _, cx| {
                let open = s
                    .cache
                    .get("property-limits-open")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                s.cache.insert("property-limits-open".into(), json!(!open));
                cx.notify();
            }))));
            if open {
                let target = hit.clone();
                let sizing = target.element.style.sizing.clone();
                let mut limits = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
                for (key, prefix, value) in [
                    ("minWidth", "Min", sizing.min_width),
                    ("maxWidth", "Max", sizing.max_width),
                    ("minHeight", "Min", sizing.min_height),
                    ("maxHeight", "Max", sizing.max_height),
                ] {
                    limits = limits.child(self.field_number(
                        &format!("property-limit-{key}"),
                        prefix,
                        None,
                        value,
                        "",
                        {
                            let target = target.clone();
                            let key = key.to_owned();
                            move |s: &mut AppView, text: &str, cx| {
                                let value = if text.trim().is_empty() {
                                    None
                                } else {
                                    let Some(value) = bounded(text, 0., f64::MAX) else {
                                        return;
                                    };
                                    Some(value)
                                };
                                let key = if key.eq_ignore_ascii_case("minwidth") {
                                    0
                                } else if key.eq_ignore_ascii_case("maxwidth") {
                                    1
                                } else if key.eq_ignore_ascii_case("minheight") {
                                    2
                                } else {
                                    3
                                };
                                s.patch_style(std::slice::from_ref(&target), cx, move |style| {
                                    match key {
                                        0 => style.sizing.min_width = value,
                                        1 => style.sizing.max_width = value,
                                        2 => style.sizing.min_height = value,
                                        _ => style.sizing.max_height = value,
                                    }
                                });
                            }
                        },
                        FieldRule::optional_number(Some(0.), None),
                        window,
                        cx,
                    ));
                }
                body = body.child(limits);
            }
        }

        let layout = shared(hits, |e| e.layout.clone());
        let boxes = hits.iter().all(|hit| hit.element.kind == ElementKind::Box);
        if boxes {
            body = body.child(self.field_choice(
                "property-flow",
                "Flow",
                Some(layout.as_ref().map(flow_value).unwrap_or("free")),
                &[("free", "Free"), ("stack", "Stack"), ("grid", "Grid")],
                {
                    let targets = targets.clone();
                    move |s, value, cx| {
                        s.patch_targets(&targets, true, cx, move |hit| {
                            let hug = value == "stack"
                                && hit.element.layout.is_free()
                                && !hit.element.children.is_empty();
                            let next = match value {
                                "stack" => ElementLayout::Stack {
                                    direction: StackDirection::Row,
                                    gap: 8.,
                                    padding: 0.,
                                    align: StackAlign::Start,
                                    justify: StackJustify::Start,
                                    wrap: false,
                                },
                                "grid" => ElementLayout::Grid {
                                    columns: 2,
                                    gap: 8.,
                                    padding: 0.,
                                },
                                _ => ElementLayout::Free,
                            };
                            let mut patch = ElementPatch {
                                id: hit.element.id,
                                layout: Some(next),
                                ..Default::default()
                            };
                            if hug {
                                let mut style = hit.element.style.clone();
                                style.sizing.width = SizingMode::Fit;
                                style.sizing.height = SizingMode::Fit;
                                patch.style = Some(style);
                            }
                            patch
                        });
                    }
                },
                cx,
            ));
            match &layout {
                Some(ElementLayout::Stack {
                    direction,
                    gap,
                    align,
                    justify,
                    wrap,
                    ..
                }) => {
                    body = body.child(self.field_choice(
                        "property-direction",
                        "Direction",
                        Some(match direction {
                            StackDirection::Row => "row",
                            StackDirection::Column => "column",
                        }),
                        &[("row", "Row"), ("column", "Column")],
                        {
                            let targets = targets.clone();
                            move |s, value, cx| {
                                let direction = if value == "row" {
                                    StackDirection::Row
                                } else {
                                    StackDirection::Column
                                };
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Stack {
                                        direction: current, ..
                                    } = &mut layout
                                    {
                                        *current = direction;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        cx,
                    ));
                    body = body.child(self.field_number(
                        "property-gap",
                        "G",
                        Some("px"),
                        Some(*gap),
                        "",
                        {
                            let targets = targets.clone();
                            move |s: &mut AppView, text: &str, cx| {
                                let Some(value) = bounded(text, 0., f64::MAX) else {
                                    return;
                                };
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Stack { gap, .. } = &mut layout {
                                        *gap = value;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        FieldRule::number(Some(0.), None),
                        window,
                        cx,
                    ));
                    body = body.child(self.padding_fields(&targets, window, cx));
                    body = body.child(self.field_choice(
                        "property-align",
                        "Align",
                        Some(match align {
                            StackAlign::Start => "start",
                            StackAlign::Center => "center",
                            StackAlign::End => "end",
                            StackAlign::Stretch => "stretch",
                        }),
                        &[
                            ("start", "Start"),
                            ("center", "Center"),
                            ("end", "End"),
                            ("stretch", "Stretch"),
                        ],
                        {
                            let targets = targets.clone();
                            move |s, value, cx| {
                                let align = match value {
                                    "center" => StackAlign::Center,
                                    "end" => StackAlign::End,
                                    "stretch" => StackAlign::Stretch,
                                    _ => StackAlign::Start,
                                };
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Stack { align: current, .. } = &mut layout
                                    {
                                        *current = align;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        cx,
                    ));
                    body = body.child(self.field_choice(
                        "property-justify",
                        "Justify",
                        Some(match justify {
                            StackJustify::Start => "start",
                            StackJustify::Center => "center",
                            StackJustify::End => "end",
                            StackJustify::SpaceBetween => "spaceBetween",
                        }),
                        &[
                            ("start", "Start"),
                            ("center", "Center"),
                            ("end", "End"),
                            ("spaceBetween", "Between"),
                        ],
                        {
                            let targets = targets.clone();
                            move |s, value, cx| {
                                let justify = match value {
                                    "center" => StackJustify::Center,
                                    "end" => StackJustify::End,
                                    "spaceBetween" => StackJustify::SpaceBetween,
                                    _ => StackJustify::Start,
                                };
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Stack {
                                        justify: current, ..
                                    } = &mut layout
                                    {
                                        *current = justify;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        cx,
                    ));
                    body = body.child(self.field_check(
                        "property-wrap",
                        "Wrap",
                        *wrap,
                        {
                            let targets = targets.clone();
                            move |s, cx| {
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Stack { wrap, .. } = &mut layout {
                                        *wrap = !*wrap;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        cx,
                    ));
                }
                Some(ElementLayout::Grid { columns, gap, .. }) => {
                    let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
                    grid = grid.child(self.field_number(
                        "property-columns",
                        "C",
                        None,
                        Some(f64::from(*columns)),
                        "",
                        {
                            let targets = targets.clone();
                            move |s: &mut AppView, text: &str, cx| {
                                let Some(value) =
                                    bounded(text, 1., f64::from(limits::MAX_GRID_COLUMNS))
                                else {
                                    return;
                                };
                                let columns = value.round() as u32;
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Grid {
                                        columns: current, ..
                                    } = &mut layout
                                    {
                                        *current = columns;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        FieldRule::number(Some(1.), Some(f64::from(limits::MAX_GRID_COLUMNS))),
                        window,
                        cx,
                    ));
                    grid = grid.child(self.field_number(
                        "property-grid-gap",
                        "G",
                        Some("px"),
                        Some(*gap),
                        "",
                        {
                            let targets = targets.clone();
                            move |s: &mut AppView, text: &str, cx| {
                                let Some(value) = bounded(text, 0., f64::MAX) else {
                                    return;
                                };
                                s.patch_targets(&targets, true, cx, move |hit| {
                                    let mut layout = hit.element.layout.clone();
                                    if let ElementLayout::Grid { gap, .. } = &mut layout {
                                        *gap = value;
                                    }
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }
                                });
                            }
                        },
                        FieldRule::number(Some(0.), None),
                        window,
                        cx,
                    ));
                    body = body.child(grid);
                    body = body.child(self.padding_fields(&targets, window, cx));
                }
                _ => {}
            }
        }
        body
    }

    fn padding_fields(
        &mut self,
        targets: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let padding = shared(targets, element_padding);
        let uniform = padding.as_ref().and_then(uniform_padding);
        let expanded = self
            .cache
            .get("property-padding-open")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let commit = {
            let targets = targets.to_vec();
            move |s: &mut AppView, text: &str, cx: &mut Context<AppView>| {
                let Some(value) = bounded(text, 0., f64::MAX) else {
                    return;
                };
                s.patch_padding(&targets, cx, move |_| ElementPadding {
                    top: value,
                    right: value,
                    bottom: value,
                    left: value,
                });
            }
        };
        let mut row = div().flex().items_center().gap_1().w_full();
        row = row.child(div().flex_1().min_w(px(0.)).child(self.field_number(
            "property-padding",
            "P",
            Some("px"),
            uniform,
            "Mixed",
            commit,
            FieldRule::number(Some(0.), None),
            window,
            cx,
        )));
        let t = crate::theme::tokens(cx);
        row = row.child(
            div()
                .id("property-padding-toggle")
                .flex_none()
                .w(px(crate::theme::CONTROL_SM))
                .h(px(crate::theme::CONTROL_SM))
                .min_h(px(crate::theme::CONTROL_SM))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .cursor_pointer()
                .hover(move |style| style.bg(t.surface_muted))
                .child(if expanded {
                    icon("chevron-down", 12., t.muted)
                } else {
                    icon("chevron-right", 12., t.muted)
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    let open = s
                        .cache
                        .get("property-padding-open")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    s.cache.insert("property-padding-open".into(), json!(!open));
                    cx.notify();
                })),
        );
        body = body.child(row);
        if expanded {
            let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
            for (side, index, prefix) in [
                ("top", 0usize, "T"),
                ("right", 1, "R"),
                ("bottom", 2, "B"),
                ("left", 3, "L"),
            ] {
                let value = padding.as_ref().map(|padding| match index {
                    0 => padding.top,
                    1 => padding.right,
                    2 => padding.bottom,
                    _ => padding.left,
                });
                let commit = {
                    let targets = targets.to_vec();
                    move |s: &mut AppView, text: &str, cx: &mut Context<AppView>| {
                        let Some(value) = bounded(text, 0., f64::MAX) else {
                            return;
                        };
                        s.patch_padding(&targets, cx, move |padding| {
                            with_padding_side(padding, index, value)
                        });
                    }
                };
                grid = grid.child(self.field_number(
                    &format!("property-padding-{side}"),
                    prefix,
                    Some("px"),
                    value,
                    "Mixed",
                    commit,
                    FieldRule::number(Some(0.), None),
                    window,
                    cx,
                ));
            }
            body = body.child(grid);
        }
        body
    }

    fn patch_padding(
        &mut self,
        targets: &[Hit],
        cx: &mut Context<Self>,
        change: impl Fn(ElementPadding) -> ElementPadding,
    ) {
        self.patch_targets(targets, true, cx, move |hit| {
            if hit.element.layout.is_free() {
                return ElementPatch {
                    id: hit.element.id,
                    ..Default::default()
                };
            }
            let next = change(element_padding(&hit.element));
            let shared = uniform_padding(&next);
            let mut style = hit.element.style.clone();
            style.padding = if shared.is_none() { Some(next) } else { None };
            ElementPatch {
                id: hit.element.id,
                layout: Some(with_layout_padding(
                    &hit.element.layout,
                    shared.unwrap_or(next.top),
                )),
                style: Some(style),
                ..Default::default()
            }
        });
    }

    fn appearance_section(
        &mut self,
        hits: &[Hit],
        multi: bool,
        kind: Option<&ElementKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let fill = shared(hits, |e| e.style.fill.clone());
        let stroke_colour = shared(hits, |e| e.style.stroke.color.clone());
        let stroke_width = shared(hits, |e| e.style.stroke.width);
        if kind != Some(&ElementKind::Line) {
            let colour = self.colour_field(
                "property-fill",
                "Fill",
                fill.as_ref().and_then(|fill| fill.as_deref()),
                fill.is_none(),
                "#ffffff",
                true,
                "fill",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, value: Option<String>, cx| {
                        s.remember_picked("fill", value.as_deref());
                        s.patch_style(&targets, cx, move |style| {
                            style.fill = value.clone();
                            style.references.fill = None;
                        });
                    }
                },
                window,
                cx,
            );
            body = body.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(div().flex_1().min_w(px(0.)).child(colour))
                    .child(self.style_picker(
                        "property-fill-style",
                        "Fill style",
                        false,
                        "fill",
                        shared(hits, |e| e.style.references.fill).flatten(),
                        &targets,
                        window,
                        cx,
                    )),
            );
        }
        let stroke = self.colour_field(
            "property-stroke",
            "Stroke",
            stroke_colour.as_ref().and_then(|colour| colour.as_deref()),
            stroke_colour.is_none(),
            "#000000",
            true,
            "stroke",
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, cx| {
                    s.remember_picked("stroke", value.as_deref());
                    s.patch_style(&targets, cx, move |style| {
                        style.stroke.color = value.clone();
                        style.references.stroke = None;
                    });
                }
            },
            window,
            cx,
        );
        let mut stroke_row = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(crate::theme::PROPS_ROW))
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(stroke)
                    .child(self.style_picker(
                        "property-stroke-style",
                        "Stroke style",
                        false,
                        "stroke",
                        shared(hits, |e| e.style.references.stroke).flatten(),
                        &targets,
                        window,
                        cx,
                    )),
            );
        let stroke_kind = kind
            .cloned()
            .unwrap_or_else(|| hits[0].element.kind.clone());
        let stroke_present = stroke_colour
            .as_ref()
            .and_then(|colour| colour.as_deref())
            .is_some_and(|colour| !colour.trim().is_empty());
        let shows_width = stroke_kind == ElementKind::Line
            || multi
            || stroke_present
            || (stroke_kind != ElementKind::Text && stroke_width.unwrap_or(0.) > 0.);
        if shows_width {
            stroke_row = stroke_row.child(
                div().flex_none().w(px(96.)).child(self.field_number_icon(
                    "property-stroke-width",
                    "line-weight",
                    Some("px"),
                    stroke_width,
                    "Mixed",
                    {
                        let targets = targets.clone();
                        move |s: &mut AppView, text: &str, cx| {
                            let Some(value) = bounded(text, 0., f64::MAX) else {
                                return;
                            };
                            s.patch_style(&targets, cx, move |style| style.stroke.width = value);
                        }
                    },
                    FieldRule::number(Some(0.), None),
                    window,
                    cx,
                )),
            );
        }
        body = body.child(stroke_row);
        let radius = shared(hits, |e| e.style.radius);
        let shows_radius = multi
            || kind.is_some_and(|kind| !matches!(kind, ElementKind::Text | ElementKind::Line))
            || radius.unwrap_or(0.) > 0.;
        if shows_radius {
            body = body.child(self.field_number_icon(
                "property-radius",
                "corner-radius",
                Some("px"),
                radius,
                "Mixed",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let Some(value) = bounded(text, 0., f64::MAX) else {
                            return;
                        };
                        s.patch_style(&targets, cx, move |style| style.radius = value);
                    }
                },
                FieldRule::number(Some(0.), None),
                window,
                cx,
            ));
        }
        let opacity = shared(hits, |e| e.style.opacity);
        let percent = opacity.map(|opacity| (opacity * 100.).round());
        let busy = self.properties_busy();
        let slider = self.field_slider(
            "property-opacity-slider",
            percent,
            {
                let targets = targets.clone();
                move |s: &mut AppView, percent, cx| {
                    let opacity = (percent.clamp(0., 100.)) / 100.;
                    s.patch_style(&targets, cx, move |style| style.opacity = opacity);
                }
            },
            window,
            cx,
        );
        body = body.child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(crate::theme::PROPS_ROW))
                .child(div().flex_none().w(px(92.)).child(self.field_number(
                    "property-opacity",
                    "O",
                    Some("%"),
                    percent,
                    "Mixed",
                    {
                        let targets = targets.clone();
                        move |s: &mut AppView, text: &str, cx| {
                            let Some(value) = bounded(text, 0., 100.) else {
                                return;
                            };
                            let opacity = value / 100.;
                            s.patch_style(&targets, cx, move |style| {
                                style.opacity = opacity;
                            });
                        }
                    },
                    FieldRule::number(Some(0.), Some(100.)),
                    window,
                    cx,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                    Slider::new(&slider)
                        .horizontal()
                        .w_full()
                        .h(px(crate::theme::PROPS_FIELD))
                        .bg(crate::theme::tokens(cx).border)
                        .text_color(crate::theme::tokens(cx).accent)
                        .disabled(busy),
                ),
                ),
        );
        body
    }

    fn content_section(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        kind: &ElementKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        if *kind == ElementKind::Image
            && let Some(hit) = single
        {
            let mut row = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3));
            let name = match hit.element.image {
                Some(id) => {
                    if let Some(image) = self.picture_thumbnail(id, cx) {
                        row = row.child(
                            div()
                                .flex_none()
                                .w(px(32.))
                                .h(px(32.))
                                .rounded(px(crate::theme::RADIUS_XS))
                                .border_1()
                                .border_color(crate::theme::tokens(cx).border)
                                .overflow_hidden()
                                .child(img(image).size_full().object_fit(ObjectFit::Cover)),
                        );
                    }
                    self.picture_name(id)
                }
                None => String::new(),
            };
            row = row.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(name),
            );
            row = row.child(self.property_action(
                crate::ui::dock_action("property-replace-picture", "Replace", cx),
                |s, cx| s.replace_image(cx),
                cx,
            ));
            body = body.child(row);
        }
        if *kind == ElementKind::Embed
            && let Some(hit) = single
        {
            let target = hit.clone();
            body = body.child(self.project_page_select(
                "property-embed-page",
                "Embed page…",
                hit.element.url.as_deref(),
                move |s: &mut AppView, path: Option<String>, cx| {
                    s.patch_targets(std::slice::from_ref(&target), false, cx, move |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            url: Some(path.clone()),
                            ..Default::default()
                        }
                    });
                },
                window,
                cx,
            ));
        }
        let media = matches!(
            kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        );
        if media {
            let embed = *kind == ElementKind::Embed;
            let url = shared(hits, |e| e.url.clone());
            body = body.child(self.field_text(
                "property-address",
                url.as_ref().and_then(|url| url.as_deref()),
                "Address",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let text = text.trim();
                        let valid = if embed {
                            valid_embed_address(text)
                        } else {
                            limits::valid_http_url(text)
                        };
                        if !valid {
                            s.error = Some(
                                if embed {
                                    "Enter an http(s) address or a boundary path starting with /."
                                } else {
                                    "Enter an http or https address without credentials."
                                }
                                .into(),
                            );
                            cx.notify();
                            return;
                        }
                        let url = Some((!text.is_empty()).then(|| text.to_owned()));
                        s.patch_targets(&targets, false, cx, move |hit| ElementPatch {
                            id: hit.element.id,
                            url: url.clone(),
                            ..Default::default()
                        });
                    }
                },
                window,
                cx,
            ));
        }
        body
    }

    fn code_section(&mut self, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let language = match &hit.element.kind {
            ElementKind::Code { language, .. } => language.clone(),
            _ => String::new(),
        };
        let source = match &hit.element.kind {
            ElementKind::Code { source, .. } => source.clone(),
            _ => String::new(),
        };
        let target = hit.clone();
        body = body.child(self.field_text(
            "property-code-language",
            Some(&language),
            "Language",
            move |s: &mut AppView, text: &str, cx| {
                let language = text.trim();
                if language.is_empty() {
                    return;
                }
                s.patch_targets(std::slice::from_ref(&target), false, cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        language: Some(language.to_owned()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        let target = hit.clone();
        body = body.child(self.code_field(
            "property-code",
            &language,
            &source,
            move |s: &mut AppView, text: &str, cx| {
                s.patch_targets(std::slice::from_ref(&target), false, cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        source: Some(text.to_owned()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        body
    }

    fn shadow_section(&mut self, hits: &[Hit], window: &mut Window, cx: &mut Context<Self>) -> Div {
        let targets = hits.to_vec();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let shadow = shared(hits, |e| e.style.shadow.clone());
        let colour = shared(hits, |e| e.style.shadow.color.clone());
        body = body.child(self.colour_field(
            "property-shadow-colour",
            "Shadow colour",
            colour.as_ref().and_then(|colour| colour.as_deref()),
            colour.is_none(),
            "#000000",
            true,
            "shadow",
            {
                let targets = targets.clone();
                move |s: &mut AppView, value: Option<String>, cx| {
                    s.patch_style(&targets, cx, move |style| {
                        style.shadow.color = value.clone();
                    });
                }
            },
            window,
            cx,
        ));
        let mut grid = div().grid().grid_cols(2).gap(px(crate::theme::PROPS_ROW)).w_full();
        for (key, prefix, value, axis) in [
            ("x", "X", shadow.as_ref().map(|shadow| shadow.x), 0),
            ("y", "Y", shadow.as_ref().map(|shadow| shadow.y), 1),
            ("blur", "B", shadow.as_ref().map(|shadow| shadow.blur), 2),
        ] {
            grid = grid.child(self.field_number(
                &format!("property-shadow-{key}"),
                prefix,
                Some("px"),
                value,
                "Mixed",
                {
                    let targets = targets.clone();
                    move |s: &mut AppView, text: &str, cx| {
                        let value = if axis == 2 {
                            bounded(text, 0., f64::MAX)
                        } else {
                            number(text)
                        };
                        let Some(value) = value else { return };
                        s.patch_style(&targets, cx, move |style| match axis {
                            0 => style.shadow.x = value,
                            1 => style.shadow.y = value,
                            _ => style.shadow.blur = value,
                        });
                    }
                },
                FieldRule::number((axis == 2).then_some(0.), None),
                window,
                cx,
            ));
        }
        body = body.child(grid);
        body
    }

    fn link_section(&mut self, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let target = hit.clone();
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        body = body.child(self.project_page_select(
            "property-link-page",
            "Link to…",
            hit.element.url.as_deref(),
            move |s: &mut AppView, path: Option<String>, cx| {
                s.patch_targets(std::slice::from_ref(&target), false, cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        url: Some(path.clone()),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        let target = hit.clone();
        let url = hit.element.url.clone().unwrap_or_default();
        body = body.child(self.field_text(
            "property-link-address",
            Some(&url),
            "https://example.com or /page",
            move |s: &mut AppView, text: &str, cx| {
                let text = text.trim();
                if !valid_link(text) {
                    s.error = Some(
                        "Enter an http(s) address, a boundary path starting with /, or leave empty."
                            .into(),
                    );
                    cx.notify();
                    return;
                }
                let url = Some((!text.is_empty()).then(|| text.to_owned()));
                s.patch_targets(std::slice::from_ref(&target), false, cx, move |hit| {
                    ElementPatch {
                        id: hit.element.id,
                        url: url.clone(),
                        ..Default::default()
                    }
                });
            },
            window,
            cx,
        ));
        if hit.element.url.is_some() {
            let target = hit.clone();
            body = body.child(div().w_full().flex().child(self.property_action(
                crate::ui::dock_action("property-remove-link", "Remove link", cx),
                move |s, cx| {
                    s.patch_targets(std::slice::from_ref(&target), false, cx, |hit| {
                        ElementPatch {
                            id: hit.element.id,
                            url: Some(None),
                            ..Default::default()
                        }
                    });
                },
                cx,
            )));
        }
        body
    }

    fn project_page_select(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        choose: impl Fn(&mut AppView, Option<String>, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = self.properties_busy();
        let pages = self.session.project().pages.clone();
        let selected = pages
            .iter()
            .find(|page| Some(page.path.as_str()) == value)
            .map(|page| page.path.clone())
            .unwrap_or_default();
        let (state, fresh) = self.fields.labelled_choice(
            key,
            pages
                .iter()
                .map(|page| crate::widgets::ChoiceOption {
                    label: format!("{} · {}", page.name, page.path),
                    value: page.path.clone(),
                })
                .collect(),
            &selected,
            window,
            cx,
        );
        if fresh {
            let choose = Rc::new(choose);
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let gpui_component::select::SelectEvent::Confirm(Some(path)) = event {
                    choose(s, Some(path.clone()), cx);
                }
            })
            .detach();
        }
        let t = crate::theme::tokens(cx);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .when(busy, |column| column.opacity(0.4).cursor_default())
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child(label.to_owned()),
            )
            .child(
                gpui_component::select::Select::new(&state)
                    .small()
                    .h(px(crate::theme::CONTROL_MD))
                    .placeholder("Project page…")
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .w_full()
                    .disabled(busy),
            )
    }

    fn linked_definition(&self, hit: &Hit) -> Option<desegnos_core::LinkedDefinition> {
        let project = self.session.project();
        let (_, element) = project.element(hit.element.id)?;
        let id = element.link?;
        project.linked.get(&id).cloned()
    }

    fn link_actions(
        &mut self,
        hits: &[Hit],
        single: Option<&Hit>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if hits.is_empty() {
            return None;
        }
        let project = self.session.project();
        let links = hits
            .iter()
            .map(|hit| {
                project
                    .element(hit.element.id)
                    .and_then(|(_, element)| element.link)
            })
            .collect::<Vec<_>>();
        let shared_link = (hits.len() > 1 && links.iter().all(|link| *link == links[0]))
            .then(|| links[0])
            .flatten();
        let single_link = single
            .and_then(|hit| project.element(hit.element.id))
            .and_then(|(_, element)| element.link);
        let can_link = hits.len() >= 2;
        let can_unlink = single.is_some_and(|hit| {
            single_link.is_some() || desegnos_core::link_location(project, hit.element.id).is_some()
        });
        let make_linkable = single.is_some() && single_link.is_none() && !can_unlink;
        if shared_link.is_none() && !can_link && !can_unlink && !make_linkable {
            return None;
        }
        let mut row = div()
            .w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_3));
        if let Some(id) = shared_link {
            let name = project
                .linked
                .get(&id)
                .map(|definition| definition.name.clone())
                .unwrap_or_else(|| "Linked element".into());
            row = row.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(format!("Linked · {name}")),
            );
            row = row.child(self.property_action(
                crate::ui::dock_action("property-unlink", "Unlink", cx),
                |s, cx| s.edit_selection("unlink", cx),
                cx,
            ));
            return Some(row);
        }
        if can_link || make_linkable {
            let label = if hits.len() > 1 {
                format!("Create linked element ({})", hits.len())
            } else {
                "Create linked element".to_owned()
            };
            row = row.child(self.property_action(
                crate::ui::dock_action("property-link", &label, cx),
                |s, cx| s.edit_selection("link", cx),
                cx,
            ));
        }
        if can_unlink {
            row = row.child(self.property_action(
                crate::ui::dock_action("property-unlink", "Unlink", cx),
                |s, cx| s.edit_selection("unlink", cx),
                cx,
            ));
        }
        Some(row)
    }

    fn picture_uri(&self, id: Uuid) -> Option<Arc<str>> {
        let project = self.session.project();
        if let Some(uri) = project.pictures.get(&id) {
            return Some(uri.clone());
        }
        let identity = project.imported_identity.as_ref()?;
        identity
            .assets
            .iter()
            .find(|asset| asset.id == id)
            .map(|asset| Arc::from(asset.data_uri.as_str()))
            .or_else(|| {
                identity
                    .photos
                    .iter()
                    .find(|photo| photo.id == id)
                    .map(|photo| photo.data_uri.clone())
            })
    }

    pub(super) fn picture_name(&self, id: Uuid) -> String {
        if let Some(identity) = self.session.project().imported_identity.as_ref() {
            if let Some(asset) = identity.assets.iter().find(|asset| asset.id == id) {
                return asset.name.clone();
            }
            if let Some(photo) = identity.photos.iter().find(|photo| photo.id == id) {
                return photo.name.clone();
            }
        }
        format!("Picture {}", &id.simple().to_string()[..8])
    }

    fn picture_thumbnail(&mut self, id: Uuid, cx: &mut Context<Self>) -> Option<Arc<Image>> {
        if let Some(image) = self.property_fields.images.get(&id) {
            return image.clone();
        }
        if self.property_fields.images_loading >= 2 {
            return None;
        }
        let uri = self.picture_uri(id)?;
        self.property_fields.images.insert(id, None);
        self.property_fields.images_loading += 1;
        cx.spawn(async move |app, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    let (_, thumbnail) = Project::prepare_picture(&uri, 64).ok()?;
                    let (mime, bytes) =
                        desegnos_core::limits::decode_image_data_uri(&thumbnail).ok()?;
                    Some(Arc::new(Image::from_bytes(
                        ImageFormat::from_mime_type(mime)?,
                        bytes,
                    )))
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                s.property_fields.images_loading =
                    s.property_fields.images_loading.saturating_sub(1);
                s.property_fields.images.insert(id, image);
                cx.notify();
            });
        })
        .detach();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{
        element_padding, normalize_angle, uniform_padding, valid_embed_address, valid_link,
        with_layout_padding, with_padding_side,
    };
    use desegnos_core::{
        ElementKind, ElementLayout, ElementPadding, StackAlign, StackDirection, StackJustify,
        empty_element,
    };

    #[test]
    fn links_accept_web_addresses_and_project_paths() {
        assert!(valid_link(""));
        assert!(valid_link("/pricing"));
        assert!(valid_link("https://example.com/a?b=1"));
        assert!(valid_link("http://example.com"));
        assert!(!valid_link("//example.com"));
        assert!(!valid_link("example.com"));
        assert!(!valid_link("https://user:secret@example.com"));
    }

    #[test]
    fn embeds_need_a_non_empty_target() {
        assert!(valid_embed_address("/contact"));
        assert!(valid_embed_address("https://example.com/embed"));
        assert!(!valid_embed_address(""));
        assert!(!valid_embed_address("example.com"));
    }

    #[test]
    fn angles_wrap_into_a_half_turn() {
        assert_eq!(normalize_angle(0.), 0.);
        assert_eq!(normalize_angle(360.), 0.);
        assert_eq!(normalize_angle(181.), -179.);
        assert_eq!(normalize_angle(-181.), 179.);
        assert_eq!(normalize_angle(90.005), 90.01);
    }

    #[test]
    fn padding_falls_back_to_the_layout_value_and_reads_uniform_sides() {
        let mut element = empty_element(
            ElementKind::Box,
            desegnos_core::Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
        );
        element.layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.,
            padding: 12.,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        assert_eq!(
            element_padding(&element),
            ElementPadding {
                top: 12.,
                right: 12.,
                bottom: 12.,
                left: 12.
            }
        );
        assert_eq!(uniform_padding(&element_padding(&element)), Some(12.));
        let sides = with_padding_side(element_padding(&element), 1, 4.);
        assert_eq!(uniform_padding(&sides), None);
        element.style.padding = Some(sides);
        assert_eq!(element_padding(&element), sides);
        assert_eq!(
            with_layout_padding(&element.layout, 6.),
            ElementLayout::Stack {
                direction: StackDirection::Row,
                gap: 8.,
                padding: 6.,
                align: StackAlign::Start,
                justify: StackJustify::Start,
                wrap: false
            }
        );
    }
}
