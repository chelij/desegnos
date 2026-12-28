use super::*;
use desegnos_core::InputType;

fn insert_popover_origin(
    show_rulers: bool,
    scroll_offset_y: f32,
    popover_height: f32,
    viewport_height: f32,
) -> (f32, f32) {
    let base_top = TOP as f32 + super::tool_strip_inset(show_rulers) + crate::theme::SPACE_2 + 34. * 8.;
    (
        LEFT as f32 + super::tool_flyout_left(show_rulers),
        super::tool_flyout_top(base_top, scroll_offset_y, popover_height, viewport_height),
    )
}

fn armed_tool(kind: &str) -> &'static str {
    match kind {
        "text" => "text",
        "line" => "line",
        _ => "insert",
    }
}

impl AppView {
    pub(super) fn render_insert_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let tab = self
            .cache
            .get("insert-tab")
            .and_then(Value::as_str)
            .unwrap_or("elements")
            .to_owned();
        let selected = self
            .cache
            .get("insert-kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let insert_tabs = [("elements", "Elements"), ("blocks", "Blocks")];
        let active_insert_idx = insert_tabs.iter().position(|(k, _)| tab == *k).unwrap_or(0);
        let (insert_handles, insert_disabled) = self.roving_handles(
            "insert-tabs",
            &["elements", "blocks"],
            active_insert_idx,
            &[false, false],
            cx,
        );
        let mut tab_bar = crate::ui::segmented_track(cx).w_full();
        for (idx, (key, label)) in insert_tabs.into_iter().enumerate() {
            let btn = crate::ui::segmented_button(
                format!("insert-tab-{key}"),
                label,
                tab == key,
                crate::theme::CONTROL_SM,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.cache.insert("insert-tab".into(), json!(key));
                s.cache.remove("insert-sub");
                if key == "blocks" {
                    s.cache.remove("insert-kind");
                }
                cx.notify();
            }));
            tab_bar = tab_bar.child(Self::attach_roving_keys(
                btn,
                idx,
                insert_handles.clone(),
                insert_disabled.clone(),
                move |s, target, _, cx| {
                    let next_key = insert_tabs[target].0;
                    s.cache.insert("insert-tab".into(), json!(next_key));
                    s.cache.remove("insert-sub");
                    if next_key == "blocks" {
                        s.cache.remove("insert-kind");
                    }
                    cx.notify();
                },
                cx,
            ));
        }
        let mut content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(crate::ui::section_label("Insert", cx))
                    .child(
                        crate::ui::dock_link_action("project-pictures", "Assets", cx)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.cache.remove("insert-kind");
                                s.show_panel("assets", cx);
                            })),
                    ),
            )
            .child(tab_bar);
        if tab == "blocks" {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_1));
            for block in super::starter_blocks::STARTER_BLOCKS {
                let block_id = block.id;
                let row = div()
                    .id(SharedString::from(format!("insert-block-{block_id}")))
                    .w_full()
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_2))
                    .bg(t.surface_raised)
                    .border_1()
                    .border_color(t.border_soft)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus(move |d| d.border_color(t.accent))
                    .hover(move |d| d.bg(t.surface_muted))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(t.text)
                            .child(block.label),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(block.summary),
                    )
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.insert_starter_block(block_id, window, cx);
                    }));
                list = list.child(row);
            }
            content = content.child(list);
        } else if self
            .cache
            .get("insert-sub")
            .and_then(Value::as_str)
            == Some("shape")
        {
            let back = div()
                .id("insert-shape-back")
                .w_full()
                .h(px(26.))
                .px(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(rgba(0x00000000))
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .text_size(px(crate::theme::TEXT_XS))
                .font_weight(crate::theme::WEIGHT_MEDIUM)
                .text_color(t.muted)
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |d| d.border_color(t.accent))
                .hover(move |d| d.bg(t.surface_muted))
                .child(icon("chevron-left", 10., t.muted))
                .child("Shape")
                .on_click(cx.listener(|s, _, _, cx| {
                    s.cache.remove("insert-sub");
                    cx.notify();
                }));
            let mut shape_grid = div()
                .w_full()
                .grid()
                .grid_cols(2)
                .gap(px(crate::theme::SPACE_2));
            for (kind, label) in [
                ("box", "Rectangle"),
                ("ellipse", "Ellipse"),
                ("line", "Line"),
                ("polygon", "Polygon"),
                ("star", "Star"),
                ("pen", "Pen"),
                ("clip-shape", "Clip Shape"),
            ] {
                let item = div()
                    .id(SharedString::from(format!("insert-shape-{kind}")))
                    .h(px(28.))
                    .px(px(crate::theme::SPACE_3))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .flex()
                    .items_center()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.text)
                    .bg(t.surface_raised)
                    .border_1()
                    .border_color(t.border_soft)
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus(move |d| d.border_color(t.accent))
                    .hover(move |d| d.bg(t.surface_muted))
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.remove("insert-sub");
                        match kind {
                            "pen" => s.begin_pen_tool(cx),
                            "clip-shape" => s.begin_clip_shape_tool(cx),
                            _ => s.arm_insert(kind, cx),
                        }
                    }));
                shape_grid = shape_grid.child(item);
            }
            content = content.child(back).child(shape_grid);
        } else {
        let mut grid = div()
            .w_full()
            .grid()
            .grid_cols(2)
            .gap(px(crate::theme::SPACE_2));
        for (kind, label, needs_input) in [
            ("shape", "Shape", false),
            ("text", "Text", false),
            ("image", "Image…", false),
            ("logos", "Icons & Logos…", false),
            ("button", "Button", false),
            ("input", "Input", false),
            ("textarea", "Textarea", false),
            ("select", "Select", false),
            ("checkbox", "Checkbox", false),
            ("radio", "Radio", false),
            ("link", "Link", true),
            ("video", "Video", true),
            ("audio", "Audio", true),
            ("embed", "Embed", true),
            ("code", "Code", true),
        ] {
            let active = needs_input && selected == kind;
            let mut item = div()
                .id(SharedString::from(format!("insert-{kind}")))
                .h(px(28.))
                .px(px(crate::theme::SPACE_3))
                .rounded(px(crate::theme::RADIUS_SM))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(if active { t.accent_ink } else { t.text })
                .bg(if active {
                    t.selected
                } else {
                    t.surface_raised
                })
                .border_1()
                .border_color(if active { t.accent } else { t.border_soft })
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |d| d.border_color(t.accent))
                .hover(move |d| d.bg(t.surface_muted))
                .child(label);
            if kind == "shape" {
                item = item.child(icon("chevron-right", 10., t.muted));
            }
            item = item.on_click(cx.listener(move |s, _, _, cx| {
                if kind == "shape" {
                    s.cache.insert("insert-sub".into(), json!("shape"));
                    cx.notify();
                } else if kind == "image" {
                    s.panel = None;
                    s.cache.remove("insert-kind");
                    s.pick_image(cx);
                } else if kind == "logos" {
                    s.cache.remove("insert-kind");
                    s.cache.remove("insert-icon");
                    s.open_icon_library(cx);
                } else if needs_input {
                    s.cache.insert("insert-kind".into(), json!(kind));
                    cx.notify();
                } else {
                    s.arm_insert(kind, cx);
                }
            }));
            grid = grid.child(item);
        }
        content = content.child(grid);
        if matches!(selected.as_str(), "link" | "video" | "audio" | "embed") {
            content = content
                .child(self.fields.surface_input(
                    "insert-url",
                    "Address",
                    "",
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child(
                    div().w_full().flex().justify_end().child(
                        crate::ui::primary_button("place-element", "Place", cx).on_click(
                            cx.listener(|s, _, _, cx| {
                                if let Some(kind) = s
                                    .cache
                                    .get("insert-kind")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                {
                                    s.arm_insert(&kind, cx);
                                }
                            }),
                        ),
                    ),
                );
        } else if selected == "code" {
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
                ))
                .child(
                    div().w_full().flex().justify_end().child(
                        crate::ui::primary_button("place-element", "Place", cx).on_click(
                            cx.listener(|s, _, _, cx| {
                                if let Some(kind) = s
                                    .cache
                                    .get("insert-kind")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                {
                                    s.arm_insert(&kind, cx);
                                }
                            }),
                        ),
                    ),
                );
        }
        }
        let popover_height = if tab == "blocks" { 260. } else { 360. };
        let viewport_height = f32::from(window.viewport_size().height);
        let scroll_offset_y = f32::from(self.tool_strip_scroll.offset().y);
        let (left, top) = insert_popover_origin(self.show_rulers, scroll_offset_y, popover_height, viewport_height);
        let max_height =
            (viewport_height - TOP as f32 - crate::theme::STATUS_BAR_HEIGHT - 16.).max(120.);
        let frame = div()
            .id("insert-popover")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(268.))
            .max_h(px(max_height))
            .overflow_y_scroll()
            .p(px(crate::theme::POPUP_PADDING))
            .child(content);
        super::canvas_edit::popup_surface(frame, crate::theme::RADIUS_LG, cx)
            .on_mouse_down_out(cx.listener(|s, _, window, cx| {
                if s.panel == Some("insert") {
                    s.panel = None;
                    s.cache.remove("insert-kind");
                    s.cache.remove("insert-sub");
                    window.focus(&s.focus);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .into_any_element()
    }
    fn arm_insert(&mut self, kind: &str, cx: &mut Context<Self>) {
        self.cache.remove("insert-icon");
        let tool = armed_tool(kind);
        if tool == "insert" {
            self.cache.insert("insert-kind".into(), json!(kind));
        } else {
            self.cache.remove("insert-kind");
        }
        self.panel = None;
        self.set_tool(tool);
        cx.notify();
    }

    pub(super) fn place_armed_element(
        &mut self,
        mut rect: Rect,
        click: bool,
        drag: &Drag,
        cx: &mut Context<Self>,
    ) {
        let kind_key = self
            .cache
            .remove("insert-kind")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "box".to_owned());
        self.tool = "select";
        let icon=self.cache.remove("insert-icon");
        if matches!(kind_key.as_str(),"polygon"|"star") {
            let start=((f64::from(drag.start.x)-drag.camera[0])/drag.camera[2],
                (f64::from(drag.start.y)-drag.camera[1])/drag.camera[2]);
            let Some((page,size))=self.boundary_at(start.0,start.1)else{
                self.set_notice("Start the shape inside a layout.",false,cx);return;
            };
            if click {
                rect.width=120.;rect.height=120.;
                if drag.modifiers.alt {rect.x-=60.;rect.y-=60.;}
            }
            rect.x-=size.x;rect.y-=size.y;
            if self.request_locks_page(page){self.set_notice("This page is locked by a request.",false,cx);return;}
            let project=self.session.project();
            let Some(source)=project.page(page).ok().and_then(|p|p.size(size.id)).and_then(|layout|layout.document_source())else{
                self.set_notice("Choose an editable document layout.",false,cx);return;
            };
            let kind=if kind_key=="star"{desegnos_core::ParametricKind::Star}else{desegnos_core::ParametricKind::Polygon};
            let intent=super::transform::parametric_draw_intent(kind,rect,drag,click);
            let fill=self.shape_fill(project.page(page).ok().map_or("",|p|p.background.as_str())).unwrap_or_else(||"none".into());
            let fallback="#d9d9d9";
            // SVG paint uses real colors/pins, never an invalid CSS background gradient.
            let fill=if desegnos_core::CssGradient::parse(&fill).is_some(){fallback.into()}else{fill};
            let id=Uuid::new_v4();let size_id=size.id;
            match desegnos_core::insert_document_parametric_shape(source,id,rect,intent,&fill){
                Ok(code)=>{let command=desegnos_core::document_vector_command(page,size_id,source,code);self.execute(command,cx);
                    self.set_selected_element((page,id,size_id));self.boundary=Some((page,size_id));self.panel=None;}
                Err(error)=>self.set_notice(&error.to_string(),true,cx),
            }
            cx.notify();return;
        }
        if kind_key=="ui-icon"{
            let Some(payload)=icon else{return;};
            let project=self.session.project();
            if payload["projectId"]!=json!(project.id)||payload["sessionId"]!=json!(self.session.history().session_id){
                self.set_notice("Choose the icon again in this project.",false,cx);return;
            }
            let Some(slug)=payload["slug"].as_str()else{return;};
            let Some((page,size))=self.boundary_at(rect.x,rect.y)else{
                self.set_notice("Click inside a layout to place an icon.",false,cx);return;
            };
            let size_id=size.id;
            rect.x-=size.x;rect.y-=size.y;
            if click{rect.width=48.;rect.height=48.;}
            if self.request_locks_page(page){self.set_notice("This page is locked by a request.",false,cx);return;}
            let Some(source)=project.page(page).ok().and_then(|p|p.size(size_id)).and_then(|layout|layout.document_source())else{
                self.set_notice("Choose an editable document layout.",false,cx);return;
            };
            let ink=Self::for_background(empty_element(ElementKind::Line,rect),project.page(page).ok());
            let surface=project.page(page).ok().map(|p|p.background.clone());
            let ink=self.with_picked_colours(ink,surface.as_deref());
            let stroke=ink.style.references.stroke.map(|id|format!("var(--colour-{id})")).or(ink.style.stroke.color).unwrap_or_else(||"#111111".into());
            let id=Uuid::new_v4();
            match desegnos_core::insert_document_icon(source,id,slug,rect,&stroke){
                Ok(code)=>{
                    let command=desegnos_core::document_vector_command(page,size_id,source,code);
                    self.execute(command,cx);
                    self.set_selected_element((page,id,size_id));self.boundary=Some((page,size_id));self.panel=None;
                }
                Err(error)=>self.set_notice(&error.to_string(),true,cx),
            }
            cx.notify();return;
        }
        if kind_key == "text"
            && let Some((page, size)) = self.boundary_at(rect.x, rect.y)
        {
            self.begin_text_draft(page, size, rect, click, cx);
            self.panel = None;
            return;
        }
        let kind = match kind_key.as_str() {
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
        let target_at = self.boundary_at(rect.x, rect.y);
        let Some((page, size_id, origin_x, origin_y)) = target_at
            .map(|(page, size)| (page, size.id, size.x, size.y))
            .or_else(|| {
                let (page, size_id) = self.placement_target()?;
                let size = self.session.project().page(page).ok()?.size(size_id)?;
                Some((page, size_id, size.x, size.y))
            })
        else {
            self.error = Some("Draw a boundary first.".into());
            cx.notify();
            return;
        };
        if click {
            let (width, height) = desegnos_core::default_element_size(&kind);
            rect.width = width as f64;
            rect.height = (height as f64).max(1.);
        }
        rect.x -= origin_x;
        rect.y -= origin_y;
        let mut element = empty_element(kind, rect);
        if element.kind == ElementKind::Text {
            let output = self
                .session
                .project()
                .page(page)
                .map(|p| p.output)
                .unwrap_or_default();
            element.style.text_style.size = new_text_size(output);
        } else if element.kind == ElementKind::Line {
            element.style.stroke.width = 2.;
        }
        if matches!(
            element.kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        ) {
            element.url = Some(self.fields.value("insert-url", cx));
        }
        let surface = self
            .session
            .project()
            .page(page)
            .ok()
            .map(|p| p.background.clone());
        let element = Self::for_background(element, self.session.project().page(page).ok());
        let element = self.with_picked_colours(element, surface.as_deref());
        let id = element.id;
        let index = self.insertion_index(page, size_id);
        self.execute(
            Command::InsertElements {
                page_id: page,
                parent_id: None,
                index,
                elements: vec![element],
                picture_data_uri: None,
                size_id: Some(size_id),
            },
            cx,
        );
        self.fields.reset("insert-url");
        self.fields.reset("insert-language");
        self.fields.reset("insert-source");
        self.set_selected_element((page, id, size_id));
        self.boundary = Some((page, size_id));
        self.panel = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{TOP, armed_tool, insert_popover_origin};

    #[test]
    fn insert_text_and_line_route_to_native_tools() {
        assert_eq!(armed_tool("text"), "text");
        assert_eq!(armed_tool("line"), "line");
        assert_eq!(armed_tool("box"), "insert");
        assert_eq!(armed_tool("link"), "insert");
        assert_eq!(armed_tool("code"), "insert");
    }

    #[test]
    fn insert_popover_clears_tool_strip_and_top_ruler() {
        let (left, top) = insert_popover_origin(true, 0., 320., 900.);
        let tool_strip_right = 20. + crate::theme::SPACE_4 + 44.;
        let ruler_bottom = TOP as f32 + 20.;
        assert_eq!(left, 78.);
        assert!(left > tool_strip_right);
        assert!(top >= ruler_bottom);

        let (hidden_left, hidden_top) = insert_popover_origin(false, 0., 320., 900.);
        assert_eq!(hidden_left, left - 20.);
        assert_eq!(hidden_top, top - 20.);
        assert_eq!(hidden_left, super::super::tool_flyout_left(false));
        assert!(hidden_left > crate::theme::SPACE_4 + 44.);

        let (_, scrolled_top) = insert_popover_origin(true, -80., 320., 900.);
        assert_eq!(scrolled_top, top - 80.);

        let (_, clamped_short) = insert_popover_origin(true, 0., 320., 420.);
        let min_top = TOP as f32 + 8.;
        let max_top = (420. - 320. - crate::theme::STATUS_BAR_HEIGHT - 8.).max(min_top);
        assert_eq!(clamped_short, max_top);
    }
}
