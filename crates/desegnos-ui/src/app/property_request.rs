//! The per-layer and per-boundary request box: one request that targets only this item.
use super::*;
use desegnos_core::{PendingRequest, RequestTarget};
use gpui_component::input::Input;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl AppView {
    /// The request selected on the canvas, when it is the only selected item.
    pub(super) fn selected_request(&self) -> Option<PendingRequest> {
        if self.selected_items.len() != 1 {
            return None;
        }
        let Some(CanvasItem::Request(id)) = self.selected_items.iter().next() else {
            return None;
        };
        self.session
            .project()
            .requests
            .iter()
            .find(|request| request.id == *id)
            .cloned()
    }

    /// The request that targets only this layer, if the design has one queued.
    pub(super) fn element_request(&self, element_id: Uuid) -> Option<PendingRequest> {
        self.session.project().requests.iter().find(|request| {
            request.targets.len() == 1
                && matches!(request.targets[0], RequestTarget::Element { id, .. } if id == element_id)
        }).cloned()
    }

    pub(super) fn boundary_request(&self, page_id: Uuid) -> Option<PendingRequest> {
        self.session.project().requests.iter().find(|request| {
            request.targets.len() == 1
                && matches!(request.targets[0], RequestTarget::Boundary { page, .. } if page == page_id)
        }).cloned()
    }

    pub(super) fn set_element_request(
        &mut self,
        element_id: Uuid,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let existing = self.element_request(element_id);
        if text.trim().is_empty() {
            if let Some(request) = existing {
                self.execute(
                    desegnos_core::Command::RemoveRequests {
                        ids: vec![request.id],
                    },
                    cx,
                );
            }
            return;
        }
        if let Some(mut request) = existing {
            request.text = text.to_owned();
            self.execute(desegnos_core::Command::UpdateRequest { request }, cx);
            return;
        }
        let Some((page, _)) = self.session.project().element(element_id) else {
            return;
        };
        let (page_id, size) = (page.id, page.base_size_id());
        let request = PendingRequest {
            id: Uuid::new_v4(),
            text: text.to_owned(),
            attachments: vec![],
            targets: vec![RequestTarget::Element {
                page: page_id,
                size: Some(size),
                id: element_id,
            }],
            area: None,
            requested_at: now(),
            boundary_retry_order: vec![],
        };
        self.execute(desegnos_core::Command::AddRequest { request }, cx);
    }

    pub(super) fn set_boundary_request(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let existing = self.boundary_request(page_id);
        if text.trim().is_empty() {
            if let Some(request) = existing {
                self.execute(
                    desegnos_core::Command::RemoveRequests {
                        ids: vec![request.id],
                    },
                    cx,
                );
            }
            return;
        }
        if let Some(mut request) = existing {
            request.text = text.to_owned();
            self.execute(desegnos_core::Command::UpdateRequest { request }, cx);
            return;
        }
        let request = PendingRequest {
            id: Uuid::new_v4(),
            text: text.to_owned(),
            attachments: vec![],
            targets: vec![RequestTarget::Boundary {
                page: page_id,
                size: Some(size_id),
            }],
            area: None,
            requested_at: now(),
            boundary_retry_order: vec![],
        };
        self.execute(desegnos_core::Command::AddRequest { request }, cx);
    }

    /// The Request control: a small text area that saves the item's own request.
    pub(super) fn request_box(
        &mut self,
        key: &str,
        text: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.property_state(
            key,
            text,
            "What should happen here?",
            FieldMode::Multiline,
            false,
            Rc::new(commit),
            window,
            cx,
        );
        let t = crate::theme::tokens(cx);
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
                    .child("Request"),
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
            )
    }
}
