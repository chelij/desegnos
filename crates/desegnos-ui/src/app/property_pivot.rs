//! Persistent CSS transform origin and its measured-canvas counterpart.
use super::*;
use super::property_fields::{FieldRule, LabeledText};
use desegnos_core::{CascadeLens, CascadeState, CascadeWriter, DocumentPivot, PivotCoordinate, pivot_compensation};

#[derive(Clone, Copy)]
pub(super) struct PivotControl {
    pub(super) value: DocumentPivot,
    pub(super) active: bool,
    pub(super) quad: super::scene_quad::SceneQuad,
}

impl AppView {
    pub(super) fn pivot_control(&self, hit: &Hit) -> Option<PivotControl> {
        if !self.is_document_hit(hit) || self.is_auto_fit_group(hit)
            || self.width_preview.is_some() || self.is_dormant_hit(hit)
            || self.request_locks_layer(hit.page,hit.size,hit.element.id) {
            return None;
        }
        let layout = self.session.project().page(hit.page).ok()?.size(hit.size)?;
        let source = layout.document_source()?;
        let index = source.layer_index().ok()?;
        let layer = index.get(hit.element.id)?;
        let quad = self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id)?;
        if !quad.basis_exact || quad.local_size.0 <= 0. || quad.local_size.1 <= 0. {
            return None;
        }
        let lens = CascadeLens::from_shared(source, f64::from(layout.width));
        let geometry = self.inspector_containers((hit.page, hit.size), hit.element.id);
        let lens = if let Some(geometry) = geometry { lens.with_container_geometry(geometry) } else { lens };
        let authored = lens.get(hit.element.id,CascadeState::Default,"transform-origin")
            .and_then(|decl| DocumentPivot::parse(&decl.resolved_value));
        let measured = DocumentPivot::percent(quad.origin_frac.0 * 100., quad.origin_frac.1 * 100.);
        let value = authored.unwrap_or(measured);
        let local = value.local(quad.local_size);
        let active = layer.transform_pivot_enabled
            || (local.0 - quad.local_size.0 / 2.).abs() > 0.01
            || (local.1 - quad.local_size.1 / 2.).abs() > 0.01;
        Some(PivotControl { value, active, quad })
    }

    pub(super) fn can_add_transform_origin(&self, hit: &Hit) -> bool {
        hit.editable && self.pivot_control(hit).is_some_and(|c| !c.active)
    }
    pub(super) fn add_transform_origin(&mut self, hit: &Hit, cx: &mut Context<Self>) {
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) {
            return;
        }
        if let Some(control) = self.pivot_control(hit) {
            if !control.active { self.set_transform_origin(hit, Some(control.value), cx); }
        }
    }
    pub(super) fn set_transform_origin(&mut self, hit: &Hit, pivot: Option<DocumentPivot>, cx: &mut Context<Self>) {
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) {
            return;
        }
        let Some(control) = self.pivot_control(hit) else {
            self.set_notice("This transform origin needs settled, planar artwork.",false,cx);
            return;
        };
        let project = self.session.project();
        let Some(layout) = project.page(hit.page).ok().and_then(|p| p.size(hit.size)) else { return; };
        let width = f64::from(layout.width);
        let geometry = self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision);
        let old = control.value.local(control.quad.local_size);
        let new = pivot.unwrap_or(DocumentPivot::CENTER).local(control.quad.local_size);
        let Some(compensation) = pivot_compensation(old,new,control.quad.self_linear) else {
            self.set_notice("Cannot move the origin of a singular transform.",false,cx);
            return;
        };
        let mut code = self.code_for_layout(hit.page,hit.size);
        match CascadeWriter::set_document_pivot(&mut code,hit.element.id,width,pivot,compensation,geometry) {
            Ok(()) => self.commit_layout_modifier(hit.page,hit.size,code,cx),
            Err(e) => self.set_notice(&e.to_string(),false,cx),
        }
    }

    pub(super) fn transform_origin_fields(&mut self, hit: &Hit, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let control = self.pivot_control(hit)?;
        if !control.active { return None; }
        let t = crate::theme::tokens(cx);
        let busy = self.properties_busy();
        let target = hit.clone();
        let row = div().flex().items_center().justify_between()
            .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child("Transform origin")
            .child(div().id("property-transform-origin-remove").tooltip(crate::ui::tip("Remove Transform origin"))
                .w(px(20.)).h(px(20.)).flex().items_center().justify_center().rounded(px(crate::theme::RADIUS_SM))
                .border_1().border_color(rgba(0x00000000)).hover(move|s|s.bg(t.surface_muted)).child(icon("close",10.,t.muted))
                .when(!busy,|el|{
                    el.cursor_pointer().focusable().tab_stop(true).focus(move|s|s.border_color(t.accent))
                        .on_click(cx.listener(move|s,_,_,cx|s.set_transform_origin(&target,None,cx)))
                }));
        let labels = ["Top left","Top center","Top right","Center left","Center","Center right","Bottom left","Bottom center","Bottom right"];
        let actual = control.value.local(control.quad.local_size);
        let mut grid = div().id("property-transform-origin-grid").flex().flex_col().flex_none()
            .p(px(crate::theme::SPACE_1)).rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(t.border).bg(t.surface_raised);
        for r in 0..3 {
            let mut line = div().flex();
            for c in 0..3 {
                let origin = DocumentPivot::percent(c as f64*50.,r as f64*50.);
                let pos = origin.local(control.quad.local_size);
                let active = (actual.0-pos.0).abs()<0.01 && (actual.1-pos.1).abs()<0.01;
                let h = hit.clone();
                line = line.child(div().id(("property-transform-origin-anchor",r*3+c))
                    .size(px(crate::theme::SPACE_6)).flex().justify_center().items_center()
                    .rounded(px(crate::theme::RADIUS_XS)).bg(if active {t.selected}else{t.surface_raised})
                    .hover(move|s|s.bg(t.surface_muted)).tooltip(crate::ui::tip(labels[r*3+c]))
                    .child(div().size(px(if active {8.} else {4.})).rounded_full().bg(if active {t.accent}else{t.muted}))
                    .when(!busy, |d| d.cursor_pointer().focusable().tab_stop(true).focus(move|d|d.bg(t.selected))
                        .on_click(cx.listener(move|s,_,_,cx|s.set_transform_origin(&h,Some(origin),cx)))));
            }
            grid = grid.child(line);
        }
        let x = control.value.x.css(); let y = control.value.y.css();
        let x_target = hit.clone();let y_target = hit.clone();
        let field_rule = || Some(FieldRule::new(|raw|PivotCoordinate::parse(raw).is_some(),"Use a percentage or pixels, e.g. 25% or 20px."));
        let x_field = self.field_labeled_text_with_rule(
            LabeledText{key:"property-transform-origin-x",label:"X",value:Some(&x),placeholder:"50%"},
            move|s,raw,cx|if let (Some(x),Some(current))=(PivotCoordinate::parse(raw),s.pivot_control(&x_target)){
                s.set_transform_origin(&x_target,Some(DocumentPivot{x,y:current.value.y}),cx)
            },field_rule(),window,cx);
        let y_field = self.field_labeled_text_with_rule(
            LabeledText{key:"property-transform-origin-y",label:"Y",value:Some(&y),placeholder:"50%"},
            move|s,raw,cx|if let (Some(y),Some(current))=(PivotCoordinate::parse(raw),s.pivot_control(&y_target)){
                s.set_transform_origin(&y_target,Some(DocumentPivot{x:current.value.x,y}),cx)
            },field_rule(),window,cx);
        Some(div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW)).child(row)
            .child(div().flex().items_center().gap_2().child(grid)
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap_1().child(x_field).child(y_field))))
    }
}
