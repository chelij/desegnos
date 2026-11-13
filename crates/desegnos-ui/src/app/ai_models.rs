use super::*;
use gpui_component::select::SelectEvent;

impl AppView {
    pub(super) fn ai_models(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let catalogue = if ai["authentication"] == "chatgpt" {
            &ai["chatgpt"]["models"]
        } else {
            &ai["catalogue"]
        };
        let models = catalogue
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let selected = self.fields.value("ai-model", cx);
        let (state, fresh) = self
            .fields
            .choice("ai-model-picker", models, &selected, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, |s, _, event, window, cx| {
                if let SelectEvent::Confirm(Some(model)) = event {
                    let input = s
                        .fields
                        .state("ai-model", "", FieldMode::Single, window, cx);
                    input.update(cx, |input, cx| input.set_value(model.clone(), window, cx));
                    s.fields.reset_prefix("ai-price-");
                    cx.notify();
                }
            })
            .detach();
        }
        content = content.child(
            crate::ui::props_select(&state, None, cx)
                .placeholder("Choose a model")
                .w_full(),
        );
        let info = catalogue
            .as_array()
            .and_then(|all| all.iter().find(|m| m["id"] == selected))
            .cloned()
            .unwrap_or_default();
        if let Some(limit) = info["contextWindowTokens"].as_u64() {
            content = content.child(format!("Context: {limit} tokens"));
        }
        if let Some(reason) = ai["readiness"]["blockedReason"].as_str() {
            content = content.child(reason.to_owned());
        }
        if let Some(result) = self
            .cache
            .get("test_ai_access")
            .and_then(|v| v["message"].as_str())
        {
            content = content.child(result.to_owned());
        }
        if let Some(reason) = ai["imageAccess"]["reason"].as_str() {
            content = content.child(reason.to_owned());
        }
        if ai["authentication"] != "chatgpt" {
            content = content.child(
                div()
                    .mt_3()
                    .font_weight(FontWeight::BOLD)
                    .child("Price ceilings (USD)"),
            );
            let pricing = &ai["settings"]["pricing"];
            for (key, label, field) in [
                (
                    "ai-price-input",
                    "Input per million tokens",
                    "inputUsdPerMillion",
                ),
                (
                    "ai-price-output",
                    "Output per million tokens",
                    "outputUsdPerMillion",
                ),
                ("ai-price-request", "Per request", "requestUsd"),
                ("ai-price-image", "Per image", "imageUsd"),
            ] {
                let value = if pricing["model"] == selected {
                    pricing[field].as_f64()
                } else if info["pricingRequired"] != true {
                    info[field].as_f64().or(Some(0.))
                } else {
                    None
                };
                content = content.child(self.fields.surface_input(
                    key,
                    label,
                    value.map(|n| n.to_string()).unwrap_or_default(),
                    FieldMode::Single,
                    window,
                    cx,
                ));
            }
            content = content.child(self.button(
                "ai-subscription-prices",
                "Use subscription with no extra charges",
                |s, window, cx| {
                    for key in [
                        "ai-price-input",
                        "ai-price-output",
                        "ai-price-request",
                        "ai-price-image",
                    ] {
                        let input = s.fields.state(key, "0", FieldMode::Single, window, cx);
                        input.update(cx, |input, cx| input.set_value("0", window, cx));
                    }
                },
                cx,
            ));
        }
        content
    }
    pub(super) fn apply_ai_pricing(
        &mut self,
        settings: &mut Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .cache
            .get("ai")
            .is_some_and(|a| a["authentication"] == "chatgpt")
        {
            return true;
        }
        let mut pricing = json!({"model":settings["model"]});
        let mut specified = false;
        let mut missing = false;
        for (key, field) in [
            ("ai-price-input", "inputUsdPerMillion"),
            ("ai-price-output", "outputUsdPerMillion"),
            ("ai-price-request", "requestUsd"),
            ("ai-price-image", "imageUsd"),
        ] {
            let text = self.fields.value(key, cx);
            if !text.trim().is_empty() {
                specified = true;
            }
            let value = if text.trim().is_empty() {
                missing = true;
                0.
            } else {
                match text
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n >= 0.)
                {
                    Some(value) => value,
                    None => {
                        self.error = Some("Prices must be nonnegative numbers.".into());
                        cx.notify();
                        return false;
                    }
                }
            };
            pricing[field] = json!(value);
        }
        if specified && missing {
            self.error = Some(
                "Enter every price ceiling; use 0 for charges included in your subscription."
                    .into(),
            );
            cx.notify();
            return false;
        }
        if specified {
            settings["pricing"] = pricing;
        }
        true
    }
}
