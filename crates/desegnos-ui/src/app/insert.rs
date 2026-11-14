use super::*;
use desegnos_core::InputType;

impl AppView {
    pub(super) fn insert_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        content = content.child(self.button(
            "project-pictures",
            "Project pictures",
            |s, _, cx| s.show_panel("assets", cx),
            cx,
        ));
        for (kind, label) in [
            ("box", "Rectangle"),
            ("text", "Text"),
            ("ellipse", "Ellipse"),
            ("line", "Line"),
            ("image", "Image…"),
            ("button", "Button"),
            ("link", "Link"),
            ("input", "Input"),
            ("textarea", "Textarea"),
            ("select", "Select"),
            ("checkbox", "Checkbox"),
            ("radio", "Radio"),
            ("video", "Video"),
            ("audio", "Audio"),
            ("embed", "Embed"),
            ("code", "Code"),
        ] {
            content = content.child(self.button(
                &format!("insert-{kind}"),
                &format!(
                    "{label}{}",
                    if self.cache.get("insert-kind") == Some(&json!(kind)) {
                        " ✓"
                    } else {
                        ""
                    }
                ),
                move |s, _, cx| {
                    if kind == "image" {
                        s.pick_image(cx);
                    } else {
                        s.cache.insert("insert-kind".into(), json!(kind));
                        cx.notify();
                    }
                },
                cx,
            ));
        }
        let kind = self
            .cache
            .get("insert-kind")
            .and_then(Value::as_str)
            .unwrap_or("box");
        if matches!(kind, "link" | "video" | "audio" | "embed") {
            content = content.child(self.fields.surface_input(
                "insert-url",
                "Address",
                "",
                FieldMode::Single,
                window,
                cx,
            ));
        }
        if kind == "code" {
            content = content
                .child(self.fields.surface_input(
                    "insert-language",
                    "Language",
                    "javascript",
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child(self.fields.surface_input(
                    "insert-source",
                    "Code",
                    "",
                    FieldMode::Multiline,
                    window,
                    cx,
                ));
        }
        content.child(self.button(
            "place-element",
            "Insert",
            |s, _, cx| s.place_element(cx),
            cx,
        ))
    }
    fn place_element(&mut self, cx: &mut Context<Self>) {
        let kind = match self
            .cache
            .get("insert-kind")
            .and_then(Value::as_str)
            .unwrap_or("box")
        {
            "text" => ElementKind::Text,
            "ellipse" => ElementKind::Ellipse,
            "line" => ElementKind::Line,
            "button" => ElementKind::Button,
            "link" => ElementKind::Link,
            "input" => ElementKind::Input {
                input_type: InputType::Text,
            },
            "textarea" => ElementKind::Textarea,
            "select" => ElementKind::Select {
                options: vec!["Option 1".into(), "Option 2".into()],
            },
            "checkbox" => ElementKind::Checkbox,
            "radio" => ElementKind::Radio,
            "video" => ElementKind::Video,
            "audio" => ElementKind::Audio,
            "embed" => ElementKind::Embed,
            "code" => ElementKind::Code {
                language: self.fields.value("insert-language", cx),
                source: self.fields.value("insert-source", cx),
            },
            _ => ElementKind::Box,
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
        let Some((page, size)) = target else {
            self.error = Some("Draw a boundary first.".into());
            cx.notify();
            return;
        };
        let (width, height) = desegnos_core::default_element_size(&kind);
        let mut element = empty_element(
            kind,
            Rect {
                x: 40.,
                y: 40.,
                width: width as f64,
                height: height as f64,
            },
        );
        if element.kind == ElementKind::Text {
            let output = self
                .session
                .project()
                .page(page)
                .map(|p| p.output)
                .unwrap_or_default();
            element.style.text_style.size = new_text_size(output);
        }
        if matches!(
            element.kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        ) {
            element.url = Some(self.fields.value("insert-url", cx));
        }
        // A new layer must not repeat the fill of the box, or boundary, it is drawn into,
        // and on a dark page it starts with light text and lines.
        let container = self.hit().filter(|h| h.element.kind.holds_children());
        let surface = container
            .and_then(|h| h.element.style.fill.clone())
            .or_else(|| {
                self.session
                    .project()
                    .page(page)
                    .ok()
                    .map(|p| p.background.clone())
            });
        let element = Self::for_background(element, self.session.project().page(page).ok());
        let element = self.with_picked_colours(element, surface.as_deref());
        let id = element.id;
        let parent = container.map(|h| h.element.id);
        let index = self
            .hit()
            .filter(|_| parent.is_some())
            .map(|h| h.element.children.len())
            .unwrap_or_else(|| {
                self.session
                    .project()
                    .page(page)
                    .map(|p| p.elements.len())
                    .unwrap_or(0)
            });
        self.execute(
            Command::InsertElements {
                page_id: page,
                parent_id: parent,
                index,
                elements: vec![element],
                picture_data_uri: None,
                size_id: Some(size),
            },
            cx,
        );
        self.selected = Some((page, id, size));
        self.additional.clear();
        self.selected_items.clear();
        self.panel = None;
    }
}
