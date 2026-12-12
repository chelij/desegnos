use super::ai_models::{ai_catalogue_model, pricing_fields};
use super::panel_text::selectable_text;
use super::*;
use crate::widgets::ChoiceOption;
use gpui_component::select::SelectEvent;

fn ai_provider<'a>(ai: &'a Value, provider: &str) -> &'a Value {
    ai["providers"]
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"].as_str() == Some(provider)))
        .unwrap_or(&Value::Null)
}

fn ai_account(ai: &Value) -> &Value {
    ai["chatgpt"]["accounts"]
        .as_array()
        .and_then(|accounts| {
            accounts
                .iter()
                .find(|account| account["id"] == ai["chatgpt"]["activeAccountId"])
        })
        .unwrap_or(&Value::Null)
}

fn ai_connected(ai: &Value, uses_chatgpt: bool) -> bool {
    if uses_chatgpt {
        ai_account(ai)["connected"] == true
    } else {
        ai["credential"]["configured"] == true
    }
}

impl AppView {
    pub(super) fn ai_settings_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        if !ai["settings"].is_object() {
            return content.child(self.panel_button(
                "ai-retry",
                "Retry AI settings",
                false,
                false,
                |s, _, cx| s.invoke("get_ai_settings", json!({"refreshModels":true}), cx),
                cx,
            ));
        }
        let provider = ai["provider"].as_str().unwrap_or("openai").to_owned();
        let authentication = ai["authentication"].as_str().unwrap_or("apiKey").to_owned();
        let uses_chatgpt = provider == "openai" && authentication == "chatgpt";
        let uses_local = provider == "local";
        let uses_custom = provider == "custom";
        let settings = ai["settings"].clone();
        let provider_item = ai_provider(&ai, &provider);
        let provider_name = provider_item["name"].as_str().unwrap_or("OpenAI").to_owned();
        let pending_sign_in = ai["chatgpt"]["signIn"]["status"] == "awaitingBrowser";
        let mut choices = vec![];
        for item in ai["providers"].as_array().cloned().unwrap_or_default() {
            let id = item["id"].as_str().unwrap_or_default().to_owned();
            if id == "openai" {
                if item["signInSupported"] == true {
                    choices.push(ChoiceOption {
                        label: "ChatGPT plan".into(),
                        value: "openai-chatgpt".into(),
                    });
                }
                choices.push(ChoiceOption {
                    label: "API key".into(),
                    value: "openai".into(),
                });
            } else {
                choices.push(ChoiceOption {
                    label: item["name"].as_str().unwrap_or(&id).to_owned(),
                    value: id,
                });
            }
        }
        let selected = if uses_chatgpt {
            "openai-chatgpt"
        } else {
            provider.as_str()
        };
        let (state, fresh) =
            self.fields
                .labelled_choice("ai-provider", choices, selected, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    s.fields.reset_prefix("ai-key");
                    s.fields.reset_prefix("ai-price-");
                    s.fields.reset("ai-budget");
                    s.fields.reset("ai-model-picker");
                    s.cache.remove("ai-dirty");
                    let (provider, authentication) = if value == "openai-chatgpt" {
                        ("openai", Some("chatgpt"))
                    } else if value == "openai" {
                        ("openai", Some("apiKey"))
                    } else {
                        (value.as_str(), None)
                    };
                    let current = s.cache.get("ai").cloned().unwrap_or_default();
                    if current["provider"] != json!(provider) {
                        s.invoke("set_ai_provider", json!({"provider":provider}), cx);
                    }
                    if let Some(authentication) = authentication
                        && current["authentication"] != json!(authentication)
                    {
                        s.invoke(
                            "set_ai_authentication",
                            json!({"authentication":authentication}),
                            cx,
                        );
                    }
                }
            })
            .detach();
        }
        content = content
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Provider"),
            )
            .child(crate::ui::props_select(&state, None, cx).w_full());
        if uses_local || uses_custom {
            let endpoint = settings["endpoint"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if uses_local {
                        "http://127.0.0.1:11434/v1".into()
                    } else {
                        String::new()
                    }
                });
            content = content
                .child(self.fields.surface_input(
                    "ai-endpoint",
                    if uses_custom {
                        "Base URL"
                    } else {
                        "Server URL"
                    },
                    endpoint,
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child(self.panel_button(
                    "ai-connect-server",
                    "Connect",
                    false,
                    false,
                    |s, _, cx| {
                        s.save_ai_connection_setting(
                            "endpoint",
                            |s, cx| json!(s.fields.value("ai-endpoint", cx)),
                            cx,
                        )
                    },
                    cx,
                ));
        }
        if let Some(error) = ai["configurationError"].as_str() {
            content = content.child(
                selectable_text("ai-config-error", error, window, cx)
                    .text_color(crate::theme::tokens(cx).danger),
            );
        }
        content = self.ai_connection(
            &ai,
            &provider_name,
            uses_chatgpt,
            uses_local,
            pending_sign_in,
            content,
            window,
            cx,
        );
        let _ = self.fields.surface_input(
            "ai-model",
            "Model",
            settings["model"].as_str().unwrap_or_default().to_owned(),
            FieldMode::Single,
            window,
            cx,
        );
        let selected_model = self.fields.value("ai-model", cx);
        let model = ai_catalogue_model(&ai, &selected_model);
        content = self.ai_models(content, window, cx);
        if provider != "opencode-go" {
            content = content.child(
                self.fields.surface_input(
                    "ai-budget",
                    "Budget per generation (USD)",
                    settings["spendingLimitUsd"]
                        .as_f64()
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                    FieldMode::Single,
                    window,
                    cx,
                ),
            );
        }
        content = self.ai_features(&ai, &provider, uses_chatgpt, content, window, cx);
        content = self.ai_advanced(&ai, &model, content, window, cx);
        let dirty = self.ai_dirty(&ai, cx);
        let mut actions = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(crate::theme::SPACE_4))
            .pt(px(crate::theme::SPACE_5))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft);
        if dirty {
            actions = actions
                .child(self.panel_button(
                    "ai-reset",
                    "Reset changes",
                    false,
                    false,
                    |s, window, cx| s.reset_ai_settings(window, cx),
                    cx,
                ))
                .child(self.panel_button(
                    "ai-save",
                    "Save AI settings",
                    true,
                    false,
                    |s, _, cx| s.save_ai_settings(cx),
                    cx,
                ));
        }
        content.child(actions)
    }

    #[allow(clippy::too_many_arguments)]
    fn ai_connection(
        &mut self,
        ai: &Value,
        provider_name: &str,
        uses_chatgpt: bool,
        uses_local: bool,
        pending_sign_in: bool,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let account = ai_account(ai);
        let credential = ai["credential"].clone();
        let connected = if uses_chatgpt {
            account["connected"] == true
        } else {
            credential["configured"] == true
        };
        let identity = if uses_chatgpt {
            account["email"]
                .as_str()
                .or_else(|| account["label"].as_str())
                .unwrap_or("ChatGPT")
                .to_owned()
        } else {
            credential["maskedIdentifier"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{provider_name} API key"))
        };
        let initial = identity
            .chars()
            .next()
            .map(|letter| letter.to_uppercase().to_string())
            .unwrap_or_else(|| "A".into());
        content = content.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .p_3()
                .border_1()
                .border_color(chrome_color(0xe6e6e6, cx))
                .rounded_md()
                .child(
                    div()
                        .w(px(32.))
                        .h(px(32.))
                        .flex_shrink_0()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(chrome_color(0xf0f0f0, cx))
                        .child(initial),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().child(identity))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(if connected {
                                    rgb(0x2e9e5b)
                                } else {
                                    chrome_color(0x999999, cx)
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(chrome_color(0x666666, cx))
                                        .child(if connected {
                                            "Connected"
                                        } else {
                                            "Not connected"
                                        }),
                                ),
                        ),
                ),
        );
        let storage = self
            .cache
            .get("ai-key-storage")
            .and_then(Value::as_str)
            .unwrap_or("system")
            .to_owned();
        let chatgpt_storage = self
            .cache
            .get("ai-chatgpt-storage")
            .and_then(Value::as_str)
            .unwrap_or("system")
            .to_owned();
        let mut actions = div().flex().flex_wrap().gap_2();
        if uses_chatgpt {
            if ai["chatgpt"]["accounts"]
                .as_array()
                .is_some_and(|accounts| accounts.len() > 1)
                && let Some(active) = account["id"].as_str()
            {
                let mut switcher = vec![];
                for (index, item) in ai["chatgpt"]["accounts"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .enumerate()
                {
                    let id = item["id"].as_str().unwrap_or_default().to_owned();
                    let name = item["email"]
                        .as_str()
                        .or_else(|| item["label"].as_str())
                        .unwrap_or("ChatGPT account")
                        .to_owned();
                    switcher.push(ChoiceOption {
                        label: format!("{} ({})", name, index + 1),
                        value: id,
                    });
                }
                let (state, fresh) =
                    self.fields
                        .labelled_choice("ai-account", switcher, active, window, cx);
                if fresh {
                    cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                        if let SelectEvent::Confirm(Some(value)) = event {
                            s.invoke("select_chatgpt_account", json!({"accountId":value}), cx);
                        }
                    })
                    .detach();
                }
                actions = actions.child(
                    div().w(px(220.)).child(
                        crate::ui::props_select(&state, None, cx)
                            .w_full()
                            .disabled(pending_sign_in),
                    ),
                );
            }
            if account["id"].is_string() {
                actions = actions.child(self.panel_button(
                    "ai-add-account",
                    "Add account",
                    false,
                    pending_sign_in,
                    {
                        let storage = chatgpt_storage.clone();
                        move |s, _, cx| {
                            s.invoke(
                                "begin_chatgpt_sign_in",
                                json!({"storage":storage,"accountId":null}),
                                cx,
                            )
                        }
                    },
                    cx,
                ));
            }
            if account["connected"] == true {
                let id = account["id"].clone();
                actions = actions.child(self.panel_button(
                    "ai-reconnect",
                    "Reconnect",
                    false,
                    pending_sign_in,
                    {
                        let storage = chatgpt_storage.clone();
                        move |s, _, cx| {
                            s.invoke(
                                "begin_chatgpt_sign_in",
                                json!({"storage":storage,"accountId":id}),
                                cx,
                            )
                        }
                    },
                    cx,
                ));
            }
        } else if credential["configured"] == true {
            let replacing = self.cache.get("ai-replacing-key") == Some(&json!(true));
            actions = actions.child(self.panel_button(
                "ai-replace-key",
                if replacing { "Cancel" } else { "Replace key" },
                false,
                false,
                move |s, _, cx| {
                    if replacing {
                        s.cache.remove("ai-replacing-key");
                        s.fields.reset("ai-key");
                    } else {
                        s.cache.insert("ai-replacing-key".into(), json!(true));
                    }
                    cx.notify();
                },
                cx,
            ));
        }
        if uses_local && ai["settings"]["localAuthentication"] == true {
            actions = actions.child(self.panel_button(
                "ai-anonymous",
                "Use without a key",
                false,
                false,
                |s, _, cx| s.save_ai_connection_setting("localAuthentication", |_, _| json!(false), cx),
                cx,
            ));
        }
        actions = actions.child(self.panel_button(
            "ai-test",
            "Test connection",
            false,
            pending_sign_in || ai["readiness"]["canTest"] != true,
            |s, _, cx| s.invoke("test_ai_access", json!({}), cx),
            cx,
        ));
        content = content.child(actions);
        let mut keeps = div().flex().flex_wrap().gap_2();
        for (value, label) in [
            ("system", "Save securely on this device"),
            ("session", "Current session only"),
        ] {
            let current = if uses_chatgpt {
                chatgpt_storage.clone()
            } else {
                storage.clone()
            };
            let chatgpt = uses_chatgpt;
            keeps = keeps.child(self.panel_button(
                &format!("ai-keep-{value}"),
                &format!("{}{label}", if current == value { "✓ " } else { "" }),
                false,
                false,
                move |s, _, cx| {
                    let key = if chatgpt {
                        "ai-chatgpt-storage"
                    } else {
                        "ai-key-storage"
                    };
                    s.cache.insert(key.into(), json!(value));
                    cx.notify();
                },
                cx,
            ));
        }
        content = content.child(keeps);
        if uses_chatgpt {
            let storage_error = ai["chatgpt"]["storageError"].as_str();
            if let Some(error) = storage_error {
                content = content.child(
                    selectable_text("ai-chatgpt-storage-error", error, window, cx)
                        .text_color(crate::theme::tokens(cx).danger),
                );
            }
            let message = ai["chatgpt"]["message"].as_str().unwrap_or_default();
            if !message.is_empty()
                && storage_error != Some(message)
                && !matches!(
                    message,
                    "ChatGPT connected."
                        | "Signed out. Remote access was revoked."
                        | "Secure storage repaired."
                )
            {
                content = content.child(
                    selectable_text("ai-chatgpt-error", message, window, cx)
                        .text_color(crate::theme::tokens(cx).danger),
                );
            }
            if account["connected"] == true && account["planEnabled"] != true {
                content = content.child(
                    div()
                        .text_color(crate::theme::tokens(cx).danger)
                        .child("Your ChatGPT plan is not enabled for Desegnos."),
                );
            }
            if account["storageRepairRequired"] == true {
                let id = account["id"].clone();
                content = content.child(self.panel_button(
                    "ai-repair-account",
                    "Repair secure storage",
                    false,
                    pending_sign_in,
                    move |s, _, cx| {
                        s.invoke("retry_chatgpt_secure_storage", json!({"accountId":id}), cx)
                    },
                    cx,
                ));
            }
            if pending_sign_in {
                content = content.child(self.panel_button(
                    "ai-cancel-signin",
                    "Cancel sign-in",
                    false,
                    false,
                    |s, _, cx| s.invoke("cancel_chatgpt_sign_in", json!({}), cx),
                    cx,
                ));
                if let Some(message) = ai["chatgpt"]["signIn"]["message"].as_str() {
                    content = content.child(
                        selectable_text("ai-chatgpt-sign-in-message", message, window, cx)
                            .text_color(chrome_color(0x666666, cx)),
                    );
                }
            } else if account["connected"] != true {
                content = content.child(self.panel_button(
                    "ai-signin",
                    "Sign in with ChatGPT",
                    true,
                    false,
                    {
                        let storage = chatgpt_storage.clone();
                        let id = account["id"].clone();
                        move |s, _, cx| {
                            s.invoke(
                                "begin_chatgpt_sign_in",
                                json!({"storage":storage,"accountId":id}),
                                cx,
                            )
                        }
                    },
                    cx,
                ));
            }
            if account["id"].is_string() {
                let id = account["id"].clone();
                content = content.child(self.panel_button(
                    "ai-signout",
                    "Sign out",
                    false,
                    pending_sign_in,
                    move |s, _, cx| s.invoke("sign_out_chatgpt", json!({"accountId":id}), cx),
                    cx,
                ));
            }
            content = content.child(self.panel_button(
                "ai-usage",
                "Usage",
                false,
                false,
                |s, _, cx| s.invoke("open_chatgpt_usage", json!({}), cx),
                cx,
            ));
        } else {
            if let Some(error) = credential["vaultError"].as_str() {
                content = content.child(
                    selectable_text("ai-credential-error", error, window, cx)
                        .text_color(crate::theme::tokens(cx).danger),
                );
            }
            let replacing = self.cache.get("ai-replacing-key") == Some(&json!(true));
            if credential["configured"] != true || replacing {
                let has_key = credential["configured"] == true;
                let label = if has_key {
                    "Replacement API key".to_owned()
                } else {
                    format!("{provider_name} API key")
                };
                content = content
                    .child(self.fields.surface_input(
                        "ai-key",
                        &label,
                        "",
                        FieldMode::Password,
                        window,
                        cx,
                    ))
                    .child(self.panel_button(
                        "ai-connect-key",
                        "Connect",
                        true,
                        false,
                        |s, _, cx| {
                            let key = s.fields.value("ai-key", cx);
                            if key.trim().is_empty() {
                                return;
                            }
                            let storage = s
                                .cache
                                .get("ai-key-storage")
                                .and_then(Value::as_str)
                                .unwrap_or("system")
                                .to_owned();
                            s.invoke("set_ai_key", json!({"key":key,"storage":storage}), cx);
                            s.fields.reset("ai-key");
                            s.cache.remove("ai-replacing-key");
                        },
                        cx,
                    ));
            }
            if credential["configured"] == true {
                content = content.child(self.panel_button(
                    "ai-remove-key",
                    "Remove key",
                    false,
                    false,
                    |s, _, cx| s.invoke("remove_ai_key", json!({"image":false}), cx),
                    cx,
                ));
            }
        }
        content
    }

    fn ai_features(
        &mut self,
        ai: &Value,
        provider: &str,
        uses_chatgpt: bool,
        content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let saved = ai["settings"]["imageGeneration"] == true;
        let images = self
            .cache
            .get("ai-image-draft")
            .and_then(Value::as_bool)
            .unwrap_or(saved);
        let usable = ai["readiness"]["imagesUsable"] == true;
        let checking = ai["imageAccessChecking"] == true
            || ai["chatgpt"]["signIn"]["status"] == "awaitingBrowser";
        let caps = ai_provider(ai, provider);
        let connected = ai_connected(ai, uses_chatgpt);
        let status = if checking {
            "Checking…"
        } else if caps["capabilities"]["imageGeneration"] != true
            || ai["imageAccess"]["available"] == "no"
        {
            "Not available"
        } else if !connected {
            "Not connected"
        } else if ai["imageAccess"]["available"] == "yes" {
            "Available"
        } else {
            "Couldn't check"
        };
        let tone = if checking {
            crate::ui::ChipTone::Info
        } else if status == "Available" || status == "Not connected" {
            crate::ui::ChipTone::Neutral
        } else {
            crate::ui::ChipTone::Warning
        };
        let can_test = ai["readiness"]["canTest"] == true && !checking && !self.ai_dirty(ai, cx);
        let t = crate::theme::tokens(cx);
        let feature_row = |separated: bool| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::SPACE_7))
                .py(px(crate::theme::SPACE_3))
                .min_h(px(44.))
                .when(separated, |row| {
                    row.border_t_1().border_color(t.border_soft)
                })
        };
        let mut features = div()
            .mt(px(crate::theme::SPACE_3))
            .border_t_1()
            .border_b_1()
            .border_color(t.border_soft)
            .flex()
            .flex_col()
            .child(
                feature_row(false)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child("Image generation")
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(crate::theme::SPACE_3))
                                    .child(crate::ui::chip("ai-image-status", status, tone, cx))
                                    .child({
                                        let refresh =
                                            crate::ui::icon_button_sm("ai-refresh", "refresh", cx)
                                                .tooltip(crate::ui::tip("Check again"));
                                        if can_test {
                                            refresh.on_click(cx.listener(|s, _, _, cx| {
                                                s.invoke("test_ai_access", json!({}), cx);
                                            }))
                                        } else {
                                            crate::ui::disabled(refresh)
                                        }
                                    }),
                            ),
                    )
                    .child({
                        let switch = crate::ui::switch(
                            "ai-image-generation",
                            images && usable,
                            !usable || checking,
                            cx,
                        );
                        if usable && !checking {
                            switch.on_click(cx.listener(move |s, _, _, cx| {
                                s.cache.insert("ai-image-draft".into(), json!(!images));
                                s.cache.insert("ai-dirty".into(), json!(true));
                                cx.notify();
                            }))
                        } else {
                            switch
                        }
                    }),
            );
        if provider == "openai" {
            let open = self.cache.get("ai-image-key-open") == Some(&json!(true));
            let configured = ai["imageKey"]["configured"] == true;
            let mut row = div().flex().flex_wrap().gap_2();
            if ai["imageAccess"]["available"] != "yes" || configured {
                row = row.child(self.panel_button(
                    "ai-image-key-toggle",
                    if open {
                        "Cancel"
                    } else if configured {
                        "Replace image key"
                    } else {
                        "Add image key"
                    },
                    false,
                    false,
                    move |s, _, cx| {
                        s.cache.insert("ai-image-key-open".into(), json!(!open));
                        cx.notify();
                    },
                    cx,
                ));
            }
            if configured {
                row = row.child(self.panel_button(
                    "ai-remove-image-key",
                    "Remove image key",
                    false,
                    false,
                    |s, _, cx| s.invoke("remove_ai_key", json!({"image":true}), cx),
                    cx,
                ));
            }
            features = features.child(row);
            if open {
                features = self.ai_image_key_form(features, window, cx);
            }
            if let Some(error) = ai["imageKey"]["vaultError"].as_str()
                && (uses_chatgpt || ai["credential"]["vaultError"].as_str() != Some(error))
            {
                features = features.child(
                    selectable_text("ai-image-key-error", error, window, cx).text_color(t.danger),
                );
            }
            let needs_verification = [&ai["imageKeyAccess"], &ai["mainImageAccess"]]
                .iter()
                .any(|access| access["organizationVerification"] == true);
            if ai["imageAccess"]["available"] != "yes" && needs_verification {
                features = features.child(
                    selectable_text(
                        "ai-image-verification",
                        "Verify your OpenAI account to create pictures.",
                        window,
                        cx,
                    )
                    .text_color(t.danger),
                );
            }
        }
        features = features.child(
            feature_row(true)
                .child("Web search")
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child(if caps["capabilities"]["webSearch"] == true {
                            "Available"
                        } else {
                            "Not available"
                        }),
                ),
        );
        content.child(features)
    }

    fn ai_advanced(
        &mut self,
        ai: &Value,
        model: &Value,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let advanced = self.cache.get("ai-advanced") == Some(&json!(true));
        content = content.child(self.panel_button(
            "ai-advanced-toggle",
            if advanced {
                "▾ Advanced"
            } else {
                "▸ Advanced"
            },
            false,
            false,
            move |s, _, cx| {
                s.cache.insert("ai-advanced".into(), json!(!advanced));
                cx.notify();
            },
            cx,
        ));
        if !advanced {
            return content;
        }
        let settings = ai["settings"].clone();
        content = content.child(self.fields.surface_input(
            "ai-max-tokens",
            "Maximum output tokens",
            settings["maxOutputTokens"].to_string(),
            FieldMode::Single,
            window,
            cx,
        ));
        let current = preferred_reasoning(
            model,
            &settings,
            self.cache
                .get("ai-reasoning-value")
                .and_then(Value::as_str),
        )
        .unwrap_or_else(|| "medium".to_owned());
        let choices = model["reasoningEfforts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|level| level.as_str().map(str::to_owned))
            .map(|level| ChoiceOption {
                label: if level == "none" {
                    "Default".into()
                } else {
                    format!("{}{}", level[..1].to_uppercase(), &level[1..])
                },
                value: level,
            })
            .collect::<Vec<_>>();
        let (state, fresh) =
            self.fields
                .labelled_choice("ai-reasoning", choices, &current, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    s.cache.insert("ai-reasoning-value".into(), json!(value));
                    cx.notify();
                }
            })
            .detach();
        }
        content = content
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Reasoning effort"),
            )
            .child(crate::ui::props_select(&state, None, cx).w_full());
        if ai["provider"] != "opencode-go" {
            return content;
        }
        content = content.child(self.fields.surface_input(
            "ai-budget",
            "Budget per generation (USD)",
            settings["spendingLimitUsd"]
                .as_f64()
                .map(|value| value.to_string())
                .unwrap_or_default(),
            FieldMode::Single,
            window,
            cx,
        ));
        if ai["authentication"] == "chatgpt" || model["pricingRequired"] != true {
            return content;
        }
        let selected = self.fields.value("ai-model", cx);
        let pricing = settings["pricing"].clone();
        for field in pricing_fields("opencode-go", true) {
            let value = if pricing["model"] == json!(selected) {
                pricing[field.field].as_f64()
            } else {
                Some(0.)
            };
            content = content.child(self.fields.surface_input(
                field.key,
                field.label,
                value.map(|n| n.to_string()).unwrap_or_default(),
                FieldMode::Single,
                window,
                cx,
            ));
        }
        content
    }

    fn ai_dirty(&self, ai: &Value, cx: &Context<Self>) -> bool {
        let settings = ai["settings"].clone();
        if self.cache.get("ai-dirty") == Some(&json!(true)) {
            return true;
        }
        if self.fields.value("ai-model", cx) != settings["model"].as_str().unwrap_or_default() {
            return true;
        }
        if self.fields.contains("ai-budget")
            && self
                .fields
                .value("ai-budget", cx)
                .trim()
                .parse::<f64>()
                .ok()
                != settings["spendingLimitUsd"].as_f64()
        {
            return true;
        }
        if self.fields.contains("ai-max-tokens")
            && self
                .fields
                .value("ai-max-tokens", cx)
                .trim()
                .parse::<u32>()
                .ok()
                != settings["maxOutputTokens"]
                    .as_u64()
                    .map(|value| value as u32)
        {
            return true;
        }
        let selected_model = self.fields.value("ai-model", cx);
        let model_info = ai_catalogue_model(ai, &selected_model);
        let reasoning = if ai["provider"] == "opencode-go" {
            preferred_reasoning(
                &model_info,
                &settings,
                self.cache.get("ai-reasoning-value").and_then(Value::as_str),
            )
        } else {
            self.cache
                .get("ai-reasoning-value")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        if let Some(reasoning) = reasoning
            && settings["reasoningEffort"] != json!(reasoning)
        {
            return true;
        }
        if self.fields.contains("ai-endpoint")
            && self.fields.value("ai-endpoint", cx).trim()
                != settings["endpoint"].as_str().unwrap_or_default()
        {
            return true;
        }
        let images = settings["imageGeneration"] == true;
        if self
            .cache
            .get("ai-image-draft")
            .and_then(Value::as_bool)
            .is_some_and(|value| value != images)
        {
            return true;
        }
        self.ai_price_dirty(ai, cx)
    }

    fn ai_price_dirty(&self, ai: &Value, cx: &Context<Self>) -> bool {
        if ai["authentication"] == "chatgpt" {
            return false;
        }
        let model = self.fields.value("ai-model", cx);
        let info = ai_catalogue_model(ai, &model);
        let pricing = ai["settings"]["pricing"].clone();
        for field in pricing_fields(
            ai["provider"].as_str().unwrap_or_default(),
            info["pricingRequired"] == true,
        ) {
            if !self.fields.contains(field.key) {
                continue;
            }
            let expected = if pricing["model"] == json!(model) {
                pricing[field.field].as_f64()
            } else if info["pricingRequired"] != true {
                info[field.field].as_f64().or(Some(0.))
            } else {
                None
            };
            let typed = self.fields.value(field.key, cx);
            let typed = typed.trim();
            match expected {
                Some(expected) => {
                    if !typed.is_empty() && typed.parse::<f64>().ok() != Some(expected) {
                        return true;
                    }
                }
                None if !typed.is_empty() => return true,
                None => {}
            }
        }
        false
    }

    fn save_ai_connection_setting(
        &mut self,
        key: &str,
        value: impl FnOnce(&Self, &App) -> Value,
        cx: &mut Context<Self>,
    ) {
        let ai = self.cache.get("ai").unwrap_or(&Value::Null);
        let mut settings = ai["settings"].clone();
        settings[key] = value(self, cx);
        self.invoke(
            "save_ai_settings",
            json!({"settings":settings,"connectionOnly":true}),
            cx,
        );
    }

    fn save_ai_settings(&mut self, cx: &mut Context<Self>) {
        let mut settings = self
            .cache
            .get("ai")
            .map(|value| value["settings"].clone())
            .unwrap_or_default();
        settings["model"] = json!(self.fields.value("ai-model", cx));
        if let Ok(tokens) = self.fields.value("ai-max-tokens", cx).parse::<u32>() {
            settings["maxOutputTokens"] = json!(tokens);
        }
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let model_info =
            ai_catalogue_model(&ai, settings["model"].as_str().unwrap_or_default());
        if let Some(reasoning) = preferred_reasoning(
            &model_info,
            &settings,
            self.cache
                .get("ai-reasoning-value")
                .and_then(Value::as_str),
        ) {
            settings["reasoningEffort"] = json!(reasoning);
        }
        if let Ok(value) = self.fields.value("ai-budget", cx).parse::<f64>() {
            settings["spendingLimitUsd"] = json!(value);
        }
        if self
            .cache
            .get("ai")
            .is_some_and(|value| matches!(value["provider"].as_str(), Some("local" | "custom")))
            && self.fields.contains("ai-endpoint")
        {
            let endpoint = self.fields.value("ai-endpoint", cx);
            if endpoint != settings["endpoint"].as_str().unwrap_or_default() {
                self.error = Some("Connect the server before saving its model settings.".into());
                cx.notify();
                return;
            }
        }
        if let Some(images) = self.cache.get("ai-image-draft").and_then(Value::as_bool) {
            settings["imageGeneration"] = json!(images);
        }
        if !self.apply_ai_pricing(&mut settings, cx) {
            return;
        }
        self.invoke("save_ai_settings", json!({"settings":settings}), cx);
    }

    fn reset_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let settings = ai["settings"].clone();
        let model = settings["model"].as_str().unwrap_or_default().to_owned();
        let info = ai_catalogue_model(&ai, &model);
        let pricing = settings["pricing"].clone();
        let mut values = vec![
            ("ai-model".to_owned(), model.clone()),
            (
                "ai-budget".to_owned(),
                settings["spendingLimitUsd"]
                    .as_f64()
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            ),
            (
                "ai-max-tokens".to_owned(),
                settings["maxOutputTokens"].to_string(),
            ),
            (
                "ai-endpoint".to_owned(),
                settings["endpoint"].as_str().unwrap_or_default().to_owned(),
            ),
        ];
        for field in pricing_fields(
            ai["provider"].as_str().unwrap_or_default(),
            info["pricingRequired"] == true,
        ) {
            let value = if pricing["model"] == json!(model) {
                pricing[field.field].as_f64()
            } else if info["pricingRequired"] != true {
                info[field.field].as_f64().or(Some(0.))
            } else {
                None
            };
            values.push((
                field.key.to_owned(),
                value.map(|value| value.to_string()).unwrap_or_default(),
            ));
        }
        for (key, value) in values {
            if !self.fields.contains(&key) {
                continue;
            }
            let input = self.fields.state(&key, "", FieldMode::Single, window, cx);
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        for key in ["ai-dirty", "ai-image-draft", "ai-reasoning-value"] {
            self.cache.remove(key);
        }
        cx.notify();
    }

    fn ai_image_key_form(
        &mut self,
        mut features: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let storage = self
            .cache
            .get("ai-image-key-storage")
            .and_then(Value::as_str)
            .unwrap_or("system")
            .to_owned();
        features = features.child(self.fields.surface_input(
            "image-key",
            "Image API key",
            "",
            FieldMode::Password,
            window,
            cx,
        ));
        let mut row = div().flex().flex_wrap().gap_2();
        for (value, label) in [("system", "Secure storage"), ("session", "This session")] {
            row = row.child(self.panel_button(
                &format!("ai-image-keep-{value}"),
                &format!("{}{label}", if storage == value { "✓ " } else { "" }),
                false,
                false,
                move |s, _, cx| {
                    s.cache.insert("ai-image-key-storage".into(), json!(value));
                    cx.notify();
                },
                cx,
            ));
        }
        row = row.child(self.panel_button(
            "ai-connect-image-key",
            "Connect image key",
            false,
            false,
            |s, _, cx| {
                let key = s.fields.value("image-key", cx);
                if key.trim().is_empty() {
                    return;
                }
                let storage = s
                    .cache
                    .get("ai-image-key-storage")
                    .and_then(Value::as_str)
                    .unwrap_or("system")
                    .to_owned();
                s.invoke(
                    "set_ai_key",
                    json!({"image":true,"key":key,"storage":storage}),
                    cx,
                );
                s.fields.reset("image-key");
                s.cache.remove("ai-image-key-open");
            },
            cx,
        ));
        features.child(row)
    }
}

fn preferred_reasoning(
    model: &Value,
    settings: &Value,
    cached: Option<&str>,
) -> Option<String> {
    let levels = model["reasoningEfforts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|level| level.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    if levels.is_empty() {
        return cached
            .map(str::to_owned)
            .or_else(|| settings["reasoningEffort"].as_str().map(str::to_owned));
    }
    [cached, settings["reasoningEffort"].as_str()]
        .into_iter()
        .flatten()
        .find(|level| levels.iter().any(|supported| supported == level))
        .map(str::to_owned)
        .or_else(|| levels.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::preferred_reasoning;
    use serde_json::json;

    #[test]
    fn reasoning_falls_back_to_a_level_the_selected_model_advertises() {
        let model = json!({"reasoningEfforts":["low","high"]});
        assert_eq!(
            preferred_reasoning(&model, &json!({"reasoningEffort":"none"}), None).as_deref(),
            Some("low")
        );
        assert_eq!(
            preferred_reasoning(&model, &json!({"reasoningEffort":"none"}), Some("high"))
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            preferred_reasoning(&model, &json!({"reasoningEffort":"high"}), Some("none"))
                .as_deref(),
            Some("high")
        );
        assert_eq!(
            preferred_reasoning(
                &json!({"reasoningEfforts":["none"]}),
                &json!({"reasoningEffort":"high"}),
                None
            )
            .as_deref(),
            Some("none")
        );
    }
}
