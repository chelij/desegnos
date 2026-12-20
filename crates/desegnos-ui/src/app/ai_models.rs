use super::*;
use crate::widgets::ChoiceOption;
use gpui_component::select::SelectEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PricingField {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) field: &'static str,
}

const INPUT_CEILING: PricingField = PricingField {
    key: "ai-price-input",
    label: "Input ceiling (USD / million)",
    field: "inputUsdPerMillion",
};
const OUTPUT_CEILING: PricingField = PricingField {
    key: "ai-price-output",
    label: "Output ceiling (USD / million)",
    field: "outputUsdPerMillion",
};
const REQUEST_CEILING: PricingField = PricingField {
    key: "ai-price-request",
    label: "Request ceiling (USD)",
    field: "requestUsd",
};
const IMAGE_CEILING: PricingField = PricingField {
    key: "ai-price-image",
    label: "Image ceiling (USD)",
    field: "imageUsd",
};

const BASE_PRICING_FIELDS: &[PricingField] = &[INPUT_CEILING, OUTPUT_CEILING];
const ALL_PRICING_FIELDS: &[PricingField] = &[
    INPUT_CEILING,
    OUTPUT_CEILING,
    REQUEST_CEILING,
    IMAGE_CEILING,
];
const OPENROUTER_PRICING_FIELDS: &[PricingField] = ALL_PRICING_FIELDS;

pub(super) fn ai_catalogue(ai: &Value) -> &Value {
    if ai["authentication"] == "chatgpt" {
        &ai["chatgpt"]["models"]
    } else {
        &ai["catalogue"]
    }
}

pub(super) fn ai_catalogue_model(ai: &Value, id: &str) -> Value {
    ai_catalogue(ai)
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == json!(id)))
        .cloned()
        .unwrap_or_default()
}

pub(super) fn pricing_fields(provider: &str, pricing_required: bool) -> &'static [PricingField] {
    if !pricing_required {
        &[]
    } else if provider == "openrouter" {
        OPENROUTER_PRICING_FIELDS
    } else {
        BASE_PRICING_FIELDS
    }
}

pub(super) fn text_model_choices(ai: &Value, selected: &str) -> (Vec<ChoiceOption>, bool) {
    let mut choices: Vec<ChoiceOption> = ai_catalogue(ai)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .map(|id| ChoiceOption {
            label: id.to_owned(),
            value: id.to_owned(),
        })
        .collect();
    if selected.is_empty() || choices.iter().any(|c| c.value == selected) {
        return (choices, false);
    }
    let unlisted_after_refresh = !choices.is_empty() && ai["modelsError"].is_null();
    let label = if unlisted_after_refresh {
        format!("{selected} (not listed)")
    } else {
        selected.to_owned()
    };
    choices.insert(
        0,
        ChoiceOption {
            label,
            value: selected.to_owned(),
        },
    );
    (choices, unlisted_after_refresh)
}

impl AppView {
    pub(super) fn ai_models(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").unwrap_or(&Value::Null);
        let catalogue = ai_catalogue(ai);
        let selected = {
            let current = self.fields.value("ai-model", cx);
            if current.is_empty() {
                ai["settings"]["model"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            } else {
                current
            }
        };
        let (choices, unlisted_after_refresh) = text_model_choices(ai, &selected);
        let (state, fresh) = self
            .fields
            .labelled_choice("ai-model-picker", choices, &selected, window, cx);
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
        let can_refresh = ai["readiness"]["canRefreshModels"] == true
            && ai["chatgpt"]["signIn"]["status"] != "awaitingBrowser"
            && self.fields.value("ai-key", cx).trim().is_empty()
            && (!self.fields.contains("ai-endpoint")
                || self.fields.value("ai-endpoint", cx).trim()
                    == ai["settings"]["endpoint"].as_str().unwrap_or_default());
        let refresh = crate::ui::icon_button_sm("ai-refresh-models", "refresh", cx)
            .tooltip(crate::ui::tip("Refresh models"));
        let refresh = if can_refresh {
            refresh.on_click(cx.listener(|s, _, _, cx| {
                s.invoke("get_ai_settings", json!({"refreshModels":true}), cx)
            }))
        } else {
            crate::ui::disabled(refresh)
        };
        let t = crate::theme::tokens(cx);
        content = content
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Text model"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        crate::ui::props_select(&state, None, cx)
                            .placeholder("Choose a model")
                            .flex_1()
                            .min_w(px(0.)),
                    )
                    .child(refresh),
            );
        if unlisted_after_refresh {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Saved model is not in the provider’s current list."),
            );
        }
        let selected_image = self
            .cache
            .get("ai-image-model")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                ai["settings"]["imageModel"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            });
        let mut image_choices = vec![ChoiceOption {
            label: "Provider default".into(),
            value: String::new(),
        }];
        for item in catalogue.as_array().into_iter().flatten() {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            if item["imageOutput"] != true {
                continue;
            }
            let label = item["name"]
                .as_str()
                .filter(|name| !name.is_empty() && *name != id)
                .map(|name| format!("{name} ({id})"))
                .unwrap_or_else(|| id.to_owned());
            image_choices.push(ChoiceOption {
                label,
                value: id.to_owned(),
            });
        }
        if !selected_image.is_empty()
            && !image_choices.iter().any(|choice| choice.value == selected_image)
        {
            image_choices.push(ChoiceOption {
                label: selected_image.clone(),
                value: selected_image.clone(),
            });
        }
        let (image_state, image_fresh) = self.fields.labelled_choice(
            "ai-image-model-picker",
            image_choices,
            &selected_image,
            window,
            cx,
        );
        if image_fresh {
            cx.subscribe_in(&image_state, window, |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(model)) = event {
                    s.cache.insert("ai-image-model".into(), json!(model));
                    s.cache.insert("ai-dirty".into(), json!(true));
                    cx.notify();
                }
            })
            .detach();
        }
        content = content
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Image model"),
            )
            .child(
                crate::ui::props_select(&image_state, None, cx)
                    .placeholder("Provider default")
                    .w_full(),
            );
        let info = catalogue
            .as_array()
            .and_then(|all| all.iter().find(|m| m["id"] == selected))
            .unwrap_or(&Value::Null);
        if let Some(limit) = info["contextWindowTokens"].as_u64() {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(format!("Context: {limit} tokens")),
            );
        }
        if ai["readiness"]["canRefreshModels"] == true
            && let Some(reason) = ai["readiness"]["blockedReason"].as_str()
        {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.danger)
                    .child(reason.to_owned()),
            );
        }
        if let Some(result) = self
            .cache
            .get("test_ai_access")
            .and_then(|v| v["message"].as_str())
        {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(result.to_owned()),
            );
        }
        if let Some(reason) = ai["imageAccess"]["reason"].as_str() {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(reason.to_owned()),
            );
        }
        content
    }
    pub(super) fn apply_ai_pricing(
        &mut self,
        settings: &mut Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let ai = self.cache.get("ai").unwrap_or(&Value::Null);
        if ai["authentication"] == "chatgpt" {
            return true;
        }
        let model = settings["model"].as_str().unwrap_or_default();
        let info = ai_catalogue_model(ai, model);
        let entries = pricing_fields(
            ai["provider"].as_str().unwrap_or_default(),
            ai["provider"] == "opencode-go" || info["pricingRequired"] == true,
        );
        let existing = settings["pricing"].clone();
        let read = |key: &str| self.fields.value(key, cx);
        let collected = collect_opencode_pricing(model, entries, &existing, read);
        match collected {
            Ok(Some(pricing)) => settings["pricing"] = pricing,
            Ok(None) => {}
            Err(PricingError::InvalidNumber) => {
                self.error = Some("Prices must be nonnegative numbers.".into());
                cx.notify();
                return false;
            }
            Err(PricingError::Missing) => {
                self.error = Some(
                    "Enter every price ceiling; use 0 for charges included in your subscription."
                        .into(),
                );
                cx.notify();
                return false;
            }
        }
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PricingError {
    InvalidNumber,
    Missing,
}

fn collect_opencode_pricing(
    model: &str,
    entries: &[PricingField],
    existing: &Value,
    read: impl Fn(&str) -> String,
) -> Result<Option<Value>, PricingError> {
    collect_pricing(model, entries, existing, |key| {
        let typed = read(key);
        if !typed.trim().is_empty() {
            return typed;
        }
        if existing["model"] == json!(model) {
            entries
                .iter()
                .find(|field| field.key == key)
                .and_then(|field| existing[field.field].as_f64())
                .map(|value| value.to_string())
                .unwrap_or_else(|| "0".into())
        } else {
            "0".into()
        }
    })
}

fn collect_pricing(
    model: &str,
    entries: &[PricingField],
    existing: &Value,
    read: impl Fn(&str) -> String,
) -> Result<Option<Value>, PricingError> {
    let mut pricing = json!({"model":model});
    let mut specified = false;
    let mut missing = false;
    for field in entries {
        let text = read(field.key);
        let text = text.trim();
        if !text.is_empty() {
            specified = true;
        }
        let value = if text.is_empty() {
            missing = true;
            0.
        } else {
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.)
                .ok_or(PricingError::InvalidNumber)?
        };
        pricing[field.field] = json!(value);
    }
    if specified && missing {
        return Err(PricingError::Missing);
    }
    if !specified {
        return Ok(None);
    }
    for field in ALL_PRICING_FIELDS {
        if entries.iter().any(|visible| visible.field == field.field) {
            continue;
        }
        let value = if existing["model"] == json!(model) {
            existing[field.field].as_f64().unwrap_or(0.)
        } else {
            0.
        };
        pricing[field.field] = json!(value);
    }
    Ok(Some(pricing))
}

#[cfg(test)]
mod tests {
    use super::{
        PricingError, ai_catalogue, ai_catalogue_model, collect_opencode_pricing, collect_pricing,
        pricing_fields,
    };
    use serde_json::json;

    #[test]
    fn collapsed_subscription_ceilings_keep_an_explicit_quote_and_bind_zero_to_a_new_model() {
        let fields = pricing_fields("opencode-go", true);
        let explicit = json!({
            "model":"deepseek-v4.1-flash",
            "inputUsdPerMillion":0.5,
            "outputUsdPerMillion":1.5,
            "requestUsd":0.01,
            "imageUsd":0.02
        });
        let kept = collect_opencode_pricing(
            "deepseek-v4.1-flash",
            fields,
            &explicit,
            |_| String::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(kept, explicit);

        let moved = collect_opencode_pricing("kimi-k3", fields, &explicit, |_| String::new())
            .unwrap()
            .unwrap();
        assert_eq!(moved["model"], "kimi-k3");
        assert_eq!(moved["inputUsdPerMillion"], 0.0);
        assert_eq!(moved["outputUsdPerMillion"], 0.0);
        assert_eq!(moved["requestUsd"], 0.0);
        assert_eq!(moved["imageUsd"], 0.0);
    }

    #[test]
    fn subscription_ceilings_hide_request_and_image_fields_but_default_them_to_zero() {
        let fields = pricing_fields("opencode-go", true);
        assert_eq!(
            fields
                .iter()
                .map(|field| (field.key, field.label, field.field))
                .collect::<Vec<_>>(),
            [
                (
                    "ai-price-input",
                    "Input ceiling (USD / million)",
                    "inputUsdPerMillion"
                ),
                (
                    "ai-price-output",
                    "Output ceiling (USD / million)",
                    "outputUsdPerMillion"
                )
            ]
        );
        let pricing = collect_pricing(
            "deepseek-v4.1-flash",
            fields,
            &json!({}),
            |key| match key {
                "ai-price-input" | "ai-price-output" => "0".into(),
                _ => String::new(),
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            pricing,
            json!({
                "model":"deepseek-v4.1-flash",
                "inputUsdPerMillion":0.0,
                "outputUsdPerMillion":0.0,
                "requestUsd":0.0,
                "imageUsd":0.0
            })
        );
    }

    #[test]
    fn hidden_same_model_fees_are_preserved_and_other_models_start_at_zero() {
        let fields = pricing_fields("opencode-go", true);
        let existing = json!({
            "model":"deepseek-v4.1-flash",
            "inputUsdPerMillion":0.0,
            "outputUsdPerMillion":0.0,
            "requestUsd":1.5,
            "imageUsd":0.25
        });
        let read = |key: &str| match key {
            "ai-price-input" | "ai-price-output" => "0".into(),
            _ => String::new(),
        };
        let same = collect_pricing("deepseek-v4.1-flash", fields, &existing, read)
            .unwrap()
            .unwrap();
        assert_eq!(same["requestUsd"], 1.5);
        assert_eq!(same["imageUsd"], 0.25);
        let changed = collect_pricing("another-model", fields, &existing, read)
            .unwrap()
            .unwrap();
        assert_eq!(changed["requestUsd"], 0.0);
        assert_eq!(changed["imageUsd"], 0.0);
    }

    #[test]
    fn chatgpt_models_come_from_the_account_catalogue() {
        let ai = json!({
            "authentication":"chatgpt",
            "catalogue":[{"id":"api-model"}],
            "chatgpt":{"models":[{"id":"plan-model"}]}
        });
        assert_eq!(ai_catalogue(&ai)[0]["id"], "plan-model");
        assert_eq!(ai_catalogue_model(&ai, "plan-model")["id"], "plan-model");
    }

    #[test]
    fn every_visible_openrouter_ceiling_is_still_required() {
        let fields = pricing_fields("openrouter", true);
        assert_eq!(fields.len(), 4);
        let result = collect_pricing("vendor/model", fields, &json!({}), |key| match key {
            "ai-price-input" | "ai-price-output" => "0".into(),
            _ => String::new(),
        });
        assert!(matches!(result, Err(PricingError::Missing)));
        assert!(pricing_fields("openrouter", false).is_empty());
    }

    #[test]
    fn metered_ceilings_still_reject_negative_values() {
        let fields = pricing_fields("custom", true);
        let result = collect_pricing("custom-model", fields, &json!({}), |key| match key {
            "ai-price-input" => "-1".into(),
            "ai-price-output" => "0".into(),
            _ => String::new(),
        });
        assert!(matches!(result, Err(PricingError::InvalidNumber)));
    }

    #[test]
    fn saved_text_model_remains_visible_when_catalogue_empty_failed_or_missing_it() {
        use super::text_model_choices;

        // Loading / empty catalog keeps saved model visible without unlisted warning.
        let empty = json!({"catalogue": [], "modelsError": null});
        let (choices, unlisted) = text_model_choices(&empty, "gemini-4-hydrogen");
        assert!(!unlisted);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].value, "gemini-4-hydrogen");
        assert_eq!(choices[0].label, "gemini-4-hydrogen");

        // Failed catalog refresh keeps saved model visible without unlisted warning.
        let failed = json!({"catalogue": [{"id": "gemini-2.5-pro"}], "modelsError": "timeout"});
        let (choices, unlisted) = text_model_choices(&failed, "gemini-4-hydrogen");
        assert!(!unlisted);
        assert_eq!(choices[0].value, "gemini-4-hydrogen");
        assert_eq!(choices[0].label, "gemini-4-hydrogen");

        // Successful refresh that omits saved model keeps exact saved value and flags unlisted state.
        let refreshed = json!({"catalogue": [{"id": "gemini-2.5-pro"}], "modelsError": null});
        let (choices, unlisted) = text_model_choices(&refreshed, "gemini-4-hydrogen");
        assert!(unlisted);
        assert_eq!(choices[0].value, "gemini-4-hydrogen");
        assert!(choices[0].label.contains("not listed"));
        assert_eq!(choices[1].value, "gemini-2.5-pro");

        // Successful refresh that includes saved model lists it normally.
        let present = json!({"catalogue": [{"id": "gemini-4-hydrogen"}], "modelsError": null});
        let (choices, unlisted) = text_model_choices(&present, "gemini-4-hydrogen");
        assert!(!unlisted);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].value, "gemini-4-hydrogen");
        assert_eq!(choices[0].label, "gemini-4-hydrogen");
    }
}
