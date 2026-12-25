use super::*;
use gpui_component::input::{Input, InputEvent, InputState};

pub(super) fn drop_entered_newline(input: &Entity<InputState>, window: &mut Window, cx: &mut App) {
    let (value, cursor) = {
        let state = input.read(cx);
        (state.value(), state.cursor())
    };
    let (Some(before), Some(after)) = (value.get(..cursor), value.get(cursor..)) else {
        return;
    };
    let Some(before) = before.strip_suffix('\n') else {
        return;
    };
    let text = format!("{before}{after}");
    input.update(cx, |input, cx| input.set_value(text, window, cx));
}

impl AppView {
    fn canvas_text_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
        commit: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        match event {
            InputEvent::PressEnter { secondary: true } => {
                drop_entered_newline(input, window, cx);
                commit(self, cx);
                cx.stop_propagation();
                window.focus(&self.focus);
                cx.notify();
            }
            InputEvent::PressEnter { secondary: false } => {
                cx.stop_propagation();
            }
            InputEvent::Blur => {
                let field = input.read(cx).focus_handle(cx);
                commit(self, cx);
                if window.focused(cx).is_none_or(|focused| focused == field) {
                    window.focus(&self.focus);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn begin_text_draft(
        &mut self,
        page: Uuid,
        size: desegnos_core::PageSize,
        rect: Rect,
        click: bool,
        cx: &mut Context<Self>,
    ) {
        self.fields.reset_prefix("canvas-text:");
        self.text_draft = Some(TextDraft {
            page,
            size: size.id,
            origin: (size.x, size.y),
            rect: Rect {
                x: rect.x,
                y: rect.y,
                width: if click { 0. } else { rect.width },
                height: 0.,
            },
            hugs: click,
            field: format!("canvas-text:{}", Uuid::new_v4()),
        });
        self.clear_boundary_selection();
        self.boundary = Some((page, size.id));
        cx.notify();
    }

    fn draft_text_colour(&self, page: Uuid) -> String {
        if let Some(Some(colour)) = self.picked("text") {
            return colour;
        }
        let dark = self
            .session
            .project()
            .page(page)
            .is_ok_and(|page| page.color_scheme() == "dark");
        if dark {
            super::gestures::DARK_TEXT_COLOUR.to_owned()
        } else {
            desegnos_core::ElementTextStyle::default().color
        }
    }

    pub(super) fn commit_text_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.text_draft.take() else {
            return;
        };
        let text = self.fields.value(&draft.field, cx);
        self.fields.reset(&draft.field);
        if text.trim().is_empty() {
            cx.notify();
            return;
        }
        let mut element = empty_element(
            ElementKind::Text,
            Rect {
                x: draft.rect.x - draft.origin.0,
                y: draft.rect.y - draft.origin.1,
                width: draft.rect.width,
                height: 0.,
            },
        );
        element.text = text;
        element.style.text_style.size = new_text_size(
            self.session
                .project()
                .page(draft.page)
                .map(|p| p.output)
                .unwrap_or_default(),
        );
        element.style.text_style.color = self.draft_text_colour(draft.page);
        if draft.hugs {
            element.style.sizing.width = desegnos_core::SizingMode::Fit;
        } else {
            element.style.sizing.fix_text_dimensions(true, false);
        }
        element.style.sizing.height = desegnos_core::SizingMode::Fit;
        let index = self.insertion_index(draft.page, draft.size);
        self.execute(
            Command::InsertElements {
                page_id: draft.page,
                parent_id: None,
                index,
                elements: vec![element],
                picture_data_uri: None,
                size_id: Some(draft.size),
            },
            cx,
        );
        self.clear_elements();
        self.boundary = Some((draft.page, draft.size));
    }

    pub(super) fn text_draft_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.text_draft.clone()?;
        let key = draft.field.clone();
        let fresh = !self.fields.contains(&key);
        let input = self.fields.state(&key, "", FieldMode::Multiline, window, cx);
        if fresh {
            if draft.hugs {
                input.update(cx, |input, cx| input.set_soft_wrap(false, window, cx));
            }
            let watched = key.clone();
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.text_draft.as_ref().is_none_or(|d| d.field != watched) {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                } else {
                    s.canvas_text_event(input, event, window, cx, Self::commit_text_draft);
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let text = input.read(cx).value().to_string();
        let [x, y, zoom] = self.camera;
        let output = self
            .session
            .project()
            .page(draft.page)
            .map(|p| p.output)
            .unwrap_or_default();
        let font_size = new_text_size(output) * zoom;
        let colour = color(&self.draft_text_colour(draft.page));
        let width = if !draft.hugs {
            (draft.rect.width * zoom).max(24.)
        } else if text.is_empty() {
            24.
        } else {
            text.split('\n')
                .filter(|line| !line.is_empty())
                .map(|line| {
                    let shape = window.text_system().layout_line(
                        line,
                        px(font_size as f32),
                        &[TextRun {
                            len: line.len(),
                            font: font(crate::theme::FONT_UI),
                            color: colour,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }],
                        None,
                    );
                    f64::from(shape.width).ceil() + 24.
                })
                .fold(24., f64::max)
        };
        let line_height = desegnos_core::ElementTextStyle::default().line_height;
        let lines = text.split('\n').count() as f64;
        let measured = ((font_size * line_height).ceil() + 1.) * lines;
        let height = measured.max(f64::from(crate::theme::CONTROL_LG));
        Some(
            div()
                .absolute()
                .left(px((x - LEFT + draft.rect.x * zoom) as f32))
                .top(px((y - TOP + draft.rect.y * zoom) as f32))
                .w(px(width as f32))
                .h(px(height as f32))
                .border_1()
                .border_color(crate::theme::tokens(cx).accent)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input)
                        .appearance(false)
                        .px(px(0.))
                        .py(px(0.))
                        .w_full()
                        .h(px(height as f32))
                        .text_size(px(font_size as f32))
                        .line_height(relative(
                            desegnos_core::ElementTextStyle::default().line_height as f32,
                        ))
                        .text_color(colour),
                ),
        )
    }

    pub(super) fn start_inline_text(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_inline_format();
        self.inline_text = Some(target);
        if self.cef_inline_editing() {
            self.inline_rich_expected=self.rich_inline_source_for_target(target);
            if self.inline_rich_expected.is_none() &&
                desegnos_core::DocumentComponentIndex::for_layout(self.session.project(),target.0,target.2)
                    .is_ok_and(|index|index.binding(target.1).is_some()) {
                self.set_notice("Linked component text can be edited normally. Detach the component for substring formatting.",false,cx);
            }
            window.focus(&self.focus);
            self.start_cef_inline_edit(target.1);
        } else {
            self.fields.reset_prefix("inline-text:");
        }
    }

    pub(super) fn commit_inline_text(&mut self, cx: &mut Context<Self>) {
        if self.cef_inline_editing() {
            self.inline_format=None;
            self.inline_format_panel=None;
            self.commit_cef_inline_edit();
            return;
        }
        let Some(target) = self.inline_text.take() else {
            return;
        };
        let key = format!("inline-text:{}:{}", target.1, target.2);
        let text = self.fields.value(&key, cx);
        self.refresh();
        self.commit_property(target, "/text", &Value::Null, &text, cx);
    }

    pub(super) fn inline_text_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.cef_inline_editing() {
            return None;
        }
        let target = self.inline_text?;
        let hit = self
            .hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)?
            .clone();
        let rect = self.effective_hit_rect(&hit);
        let ts = &hit.element.style.text_style;
        let text_colour = color(&ts.color);
        let hugs_width = hit.element.style.sizing.width == desegnos_core::SizingMode::Fit;
        let key = format!("inline-text:{}:{}", target.1, target.2);
        let initial_text = self
            .editable_text_value(&hit)
            .unwrap_or_else(|| hit.element.text.clone());
        let (input, fresh) = match self.fields.existing_state(&key) {
            Some(input) => (input, false),
            None => (
                self.fields.state(
                    &key,
                    initial_text,
                    FieldMode::Multiline,
                    window,
                    cx,
                ),
                true,
            ),
        };
        if fresh {
            if hugs_width {
                input.update(cx, |input, cx| input.set_soft_wrap(false, window, cx));
            }
            if let Some(preview) = self.preview_style_patch(std::slice::from_ref(&hit), |style| {
                style.text_style.color = "transparent".into();
            }) {
                self.show_preview(preview, None);
            }
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.inline_text != Some(target) {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                } else {
                    s.canvas_text_event(input, event, window, cx, Self::commit_inline_text);
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let text = input.read(cx).value().to_string();
        let [x, y, zoom] = self.camera;
        let font_size = (ts.size * zoom).max(1.);
        let line_height = ts.line_height.max(1.0);
        let family: String = ts
            .font_family
            .split(',')
            .next()
            .map(|f| f.trim().trim_matches(['"', '\'']))
            .filter(|f| !f.is_empty())
            .unwrap_or(crate::theme::FONT_UI)
            .to_owned();
        let measured_text_width = text
            .split('\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                let shape = window.text_system().layout_line(
                    line,
                    px(font_size as f32),
                    &[TextRun {
                        len: line.len(),
                        font: font(family.clone()),
                        color: text_colour,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                f64::from(shape.width).ceil() + 8.
            })
            .fold(24., f64::max);
        let box_width = if !hugs_width {
            (rect.width * zoom).max(24.)
        } else {
            (measured_text_width + 16.).max(rect.width * zoom)
        };
        let lines = text.split('\n').count().max(1) as f64;
        let line_px = (font_size * line_height).ceil() + 1.;
        let text_height = (line_px * lines).max(line_px);
        let box_height = text_height
            .max(rect.height * zoom)
            .max(f64::from(crate::theme::CONTROL_LG));
        let input_width = if hugs_width || ts.align == desegnos_core::TextAlign::Left {
            box_width
        } else {
            measured_text_width.min(box_width)
        };
        let mut field = Input::new(&input)
            .appearance(false)
            .px(px(0.))
            .py(px(0.))
            .w(px(input_width as f32))
            .h(px(text_height as f32))
            .font_family(family)
            .text_size(px(font_size as f32))
            .line_height(relative(line_height as f32))
            .text_color(text_colour);
        field = match ts.weight {
            w if w >= 800 => field.font_weight(FontWeight::EXTRA_BOLD),
            w if w >= 700 => field.font_weight(FontWeight::BOLD),
            w if w >= 600 => field.font_weight(FontWeight::SEMIBOLD),
            w if w >= 500 => field.font_weight(FontWeight::MEDIUM),
            w if w <= 300 => field.font_weight(FontWeight::LIGHT),
            _ => field,
        };
        if ts.italic {
            field = field.italic();
        }
        let mut container = div()
            .absolute()
            .left(px((x - LEFT + rect.x * zoom) as f32))
            .top(px((y - TOP + rect.y * zoom) as f32))
            .w(px(box_width as f32))
            .h(px(box_height as f32))
            .flex()
            .flex_col()
            .border_1()
            .border_color(crate::theme::tokens(cx).accent)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation());
        container = match ts.vertical_align {
            desegnos_core::VerticalAlign::Top => container.justify_start(),
            desegnos_core::VerticalAlign::Middle => container.justify_center(),
            desegnos_core::VerticalAlign::Bottom => container.justify_end(),
        };
        container = match ts.align {
            desegnos_core::TextAlign::Left => container.items_start(),
            desegnos_core::TextAlign::Center => container.items_center(),
            desegnos_core::TextAlign::Right => container.items_end(),
        };
        Some(container.child(field))
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub(super) struct InlineFormat {
    pub id: Uuid,
    pub rect: Option<[f64;4]>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default, rename="underlineLocked")]
    pub underline_locked: bool,
    #[serde(default)]
    pub colour: String,
    #[serde(default)]
    pub link: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineFormatPanel { Colour, Link }

impl AppView {
    pub(super) fn rich_inline_source_for_target(&self,target:(Uuid,Uuid,Uuid))->Option<String>{
        let hit=self.hit_for_target(target)?;
        // Component text has explicit shared/master and instance override
        // semantics. Do not create a hidden rich local override that would
        // block subsequent master edits or Reset overrides.
        let project=self.session.project();
        let components=desegnos_core::DocumentComponentIndex::for_layout(project,target.0,target.2).ok()?;
        if components.binding(target.1).is_some(){return None;}
        let code=self.session.project().page(target.0).ok()?.size(target.2)?.document_source()?;
        let source=desegnos_core::rich_inline_source(&code.html,target.1)?;
        if source.trim().is_empty()&&!matches!(hit.element.kind,ElementKind::Text){return None;}
        Some(source)
    }

    pub(super) fn clear_inline_format(&mut self){
        self.inline_format=None;
        self.inline_format_panel=None;
        self.inline_rich_expected=None;
        self.fields.reset("inline-rich-value");
    }

    pub(super) fn open_inline_format_panel(&mut self,panel:InlineFormatPanel,window:&mut Window,cx:&mut Context<Self>){
        if self.inline_format.as_ref().and_then(|f|f.rect).is_none(){return;}
        if self.inline_format_panel==Some(panel){
            self.inline_format_panel=None;
            window.focus(&self.focus);
        } else {
            self.inline_format_panel=Some(panel);
        }
        self.fields.reset("inline-rich-value");cx.notify();
    }

    fn apply_inline_format(&mut self,action:&str,value:Option<&str>,window:&mut Window,cx:&mut Context<Self>){
        self.cef_inline_format(action,value);
        self.inline_format_panel=None;
        self.fields.reset("inline-rich-value");
        window.focus(&self.focus);
        cx.notify();
    }

    fn apply_inline_panel(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let value=self.fields.value("inline-rich-value",cx).trim().to_owned();
        match self.inline_format_panel{
            Some(InlineFormatPanel::Colour)=>{
                if let Some(hex)=super::property_colour::colour_hex(&value){
                    self.apply_inline_format("colour",Some(&hex),window,cx);
                }else if value.is_empty(){
                    self.apply_inline_format("colour",Some(""),window,cx);
                }else{self.set_notice("Enter a valid hex colour.",false,cx);}
            }
            Some(InlineFormatPanel::Link)=>{
                if value.is_empty()||desegnos_core::valid_link_url(&value){
                    self.apply_inline_format("link",Some(&value),window,cx);
                }else{self.set_notice("Enter a valid web address, page link, email or telephone link.",false,cx);}
            }
            None=>{}
        }
    }

    pub(super) fn inline_format_bar(&mut self,window:&mut Window,cx:&mut Context<Self>)->Option<Div>{
        let target=self.inline_text?;
        if !self.cef_inline_editing()||self.inline_rich_expected.is_none(){return None;}
        let selection=self.inline_format.clone().filter(|f|f.id==target.1)?;
        let [rx,ry,rw,rh]=selection.rect?;
        if ![rx,ry,rw,rh].iter().all(|v|v.is_finite())||rw<=0.||rh<=0.{return None;}
        let size=self.session.project().page(target.0).ok()?.size(target.2)?;
        let [x,y,z]=self.camera;
        let (vw,vh)=self.canvas_view(window);
        let ruler=if self.show_rulers{f64::from(super::view::RULER)}else{0.};
        let min_left=if !self.panels_hidden{(20.+f64::from(crate::theme::SPACE_4)+44.+f64::from(crate::theme::SPACE_3)).max(ruler+8.)}else{ruler+8.};
        let min_top=(ruler+8.).max(if self.panels_hidden{48.}else{8.});
        let width=310f64.min((vw-min_left-8.).max(1.));
        let compact=width<270.;
        let sel_left=x-LEFT+(size.x+rx)*z;
        let sel_top=y-TOP+(size.y+ry)*z;
        let sel_bottom=sel_top+rh*z;
        if sel_left+rw*z<0.||sel_left>vw||sel_bottom<0.||sel_top>vh{return None;}
        let bar_left=(sel_left+rw*z*0.5-width*0.5).clamp(min_left,(vw-width-8.).max(min_left));
        let panel=self.inline_format_panel;
        let height=if panel.is_some(){130.}else{34.};
        let bar_top=if sel_top-height-8.>=min_top{sel_top-height-8.}else{(sel_bottom+8.).clamp(min_top,(vh-height-8.).max(min_top))};
        let t=crate::theme::tokens(cx);
        let mut row=div().flex().items_center().gap(px(3.)).w_full();
        for (id,label,active) in [("bold","Bold",selection.bold),("italic","Italic",selection.italic),("underline","Underline",selection.underline)]{
            let short=if compact{&label[..1]}else{label};
            let button=self.button(&format!("inline-format-{id}"),short,move |s,w,cx|s.apply_inline_format(id,None,w,cx),cx).flex_1().px(px(4.));
            row=row.child(if id=="underline"&&selection.underline_locked{crate::ui::disabled(button).tooltip(|w,cx|gpui_component::tooltip::Tooltip::new("Underline comes from the text layer. Change it in Properties.").build(w,cx))}else if active{crate::ui::active(button,cx)}else{button});
        }
        for (id,label,panel_kind) in [("colour","Colour",InlineFormatPanel::Colour),("link","Link",InlineFormatPanel::Link)]{
            let b=self.button(&format!("inline-format-{id}"),label,move |s,w,cx| s.open_inline_format_panel(panel_kind,w,cx),cx).flex_1().px(px(4.));
            row=row.child(if panel==Some(panel_kind){crate::ui::active(b,cx)}else{b});
        }
        let mut bar=div().absolute().left(px(bar_left as f32)).top(px(bar_top as f32)).w(px(width as f32))
            .flex().flex_col().gap(px(5.)).p(px(3.)).rounded(px(crate::theme::RADIUS_SM))
            .border_1().border_color(t.border).bg(t.surface).shadow_md()
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
            .on_scroll_wheel(|_,_,cx|cx.stop_propagation())
            .child(row);
        if let Some(panel)=panel{
            let initial=match panel{InlineFormatPanel::Colour=>super::property_colour::colour_hex(&selection.colour).unwrap_or_else(||selection.colour.clone()),InlineFormatPanel::Link=>selection.link.clone()};
            let fresh=!self.fields.contains("inline-rich-value");
            let input=self.fields.state("inline-rich-value",initial,FieldMode::Single,window,cx);
            if fresh{
                cx.subscribe_in(&input,window,|s,_,event,w,cx|{if matches!(event,InputEvent::PressEnter{..}){s.apply_inline_panel(w,cx);cx.stop_propagation();}}).detach();
                input.update(cx,|state,cx|{
                    state.set_placeholder(if panel==InlineFormatPanel::Colour{"Hex colour"}else{"URL or page link"},window,cx);
                    state.focus(window,cx);
                });
            }
            let mut panel_row=div().w_full().flex().items_center().gap(px(4.))
                .child(div().flex_1().min_w(px(0.)).child(crate::ui::field_input(&input,cx)))
                .child(self.button("inline-format-apply","Apply",|s,w,cx|s.apply_inline_panel(w,cx),cx))
                .child(self.button("inline-format-clear","Clear",move|s,w,cx|s.apply_inline_format(if panel==InlineFormatPanel::Colour{"colour"}else{"link"},Some(""),w,cx),cx));
            if panel==InlineFormatPanel::Colour{
                let mut pins=div().id("inline-rich-pins").w_full().max_h(px(63.)).overflow_y_scroll().flex().flex_wrap().gap(px(4.));
                for (id,label,colour) in self.project_pinned_colours_with_ids(){
                    pins=pins.child(div().id(SharedString::from(format!("inline-token-{id}"))).size(px(21.)).rounded(px(3.)).bg(colour).border_1().border_color(t.border)
                        .cursor_pointer().tooltip(move|w,cx|gpui_component::tooltip::Tooltip::new(label.clone()).build(w,cx))
                        .on_click(cx.listener(move|s,_,w,cx|s.apply_inline_format("colour",Some(&format!("var(--colour-{id})")),w,cx))));
                }
                panel_row=div().w_full().flex().flex_col().gap(px(5.)).child(panel_row).child(pins);
            }
            bar=bar.child(panel_row);
        }
        Some(bar)
    }
}
