use super::*;
use gpui_component::input::InputEvent;

impl AppView {
    pub(super) fn palette_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !self.fields.contains("command-search") {
            let input = self
                .fields
                .state("command-search", "", FieldMode::Single, window, cx);
            cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        content = content.child(self.fields.input(
            "command-search",
            "Search commands",
            "",
            FieldMode::Single,
            window,
            cx,
        ));
        let query = self.fields.value("command-search", cx).to_lowercase();
        for binding in self.available_bindings() {
            let label = binding["label"].as_str().unwrap_or_default();
            if !label.to_lowercase().contains(&query) {
                continue;
            }
            let action = binding["action"].as_str().unwrap_or_default().to_owned();
            let key = binding["paletteKey"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let id = format!("palette-{action}-{key}");
            content = content.child(self.button(
                &id,
                &format!(
                    "{}   {}",
                    label,
                    binding["display"].as_str().unwrap_or_default()
                ),
                move |s, w, cx| {
                    s.panel = None;
                    w.focus(&s.focus);
                    s.perform(&action, &key, w, cx);
                },
                cx,
            ));
        }
        content
    }
    pub(super) fn edit_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        for (action, label) in [
            ("copy", "Copy"),
            ("cut", "Cut"),
            ("paste", "Paste"),
            ("duplicate", "Duplicate"),
            ("forward", "Bring forward"),
            ("backward", "Send backward"),
            ("front", "Bring to front"),
            ("back", "Send to back"),
            ("group", "Group"),
            ("ungroup", "Ungroup"),
            ("stack", "Stack"),
            ("link", "Link selected layers"),
            ("unlink", "Unlink"),
            ("alignLeft", "Align left"),
            ("alignCentre", "Align centres"),
            ("alignRight", "Align right"),
            ("alignTop", "Align top"),
            ("alignMiddle", "Align middle"),
            ("alignBottom", "Align bottom"),
            ("distributeHorizontal", "Distribute horizontally"),
            ("distributeVertical", "Distribute vertically"),
            ("flipHorizontal", "Flip horizontally"),
            ("flipVertical", "Flip vertically"),
            ("toggleHidden", "Hide/show"),
            ("toggleLocked", "Lock/unlock"),
            ("delete", "Delete"),
        ] {
            content = content.child(self.button(
                &format!("edit-{action}"),
                label,
                move |s, w, cx| {
                    s.panel = None;
                    s.perform(action, "", w, cx);
                },
                cx,
            ));
        }
        content
    }
}
