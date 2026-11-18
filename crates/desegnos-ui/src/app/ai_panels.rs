use super::project_panels::{counted, find_element, thousands};
use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::{PendingRequest, RequestTarget};
use gpui_component::select::SelectEvent;

/// One frozen area of the current generation, with the prompt it was sent.
struct Area {
    page_id: Uuid,
    element_id: Uuid,
    page: String,
    label: String,
    prompt: String,
    attachments: Vec<String>,
    exists: bool,
    done: bool,
    edited: bool,
    conflict: String,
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
        let catalogue = ai["catalogue"].as_array().cloned().unwrap_or_default();
        let model = catalogue
            .iter()
            .find(|model| model["id"] == settings["model"])
            .cloned()
            .unwrap_or_default();
        let provider_name = ai["providers"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == json!(provider)))
            .and_then(|item| item["name"].as_str())
            .unwrap_or("OpenAI")
            .to_owned();
        let pending_sign_in = ai["chatgpt"]["signIn"]["status"] == "awaitingBrowser";
        // Provider: OpenAI signs in with a plan or a key; other providers use a key.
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
                        let mut settings = s
                            .cache
                            .get("ai")
                            .map(|value| value["settings"].clone())
                            .unwrap_or_default();
                        settings["endpoint"] = json!(s.fields.value("ai-endpoint", cx));
                        s.invoke(
                            "save_ai_settings",
                            json!({"settings":settings,"connectionOnly":true}),
                            cx,
                        );
                    },
                    cx,
                ));
        }
        if let Some(error) = ai["configurationError"].as_str() {
            content = content.child(
                div()
                    .text_color(crate::theme::tokens(cx).danger)
                    .child(error.to_owned()),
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
        // Model, budget and price ceilings.
        let _ = self.fields.surface_input(
            "ai-model",
            "Model",
            settings["model"].as_str().unwrap_or_default().to_owned(),
            FieldMode::Single,
            window,
            cx,
        );
        content = self.ai_models(content, window, cx);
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
        let account = ai["chatgpt"]["accounts"]
            .as_array()
            .and_then(|accounts| {
                accounts
                    .iter()
                    .find(|account| account["id"] == ai["chatgpt"]["activeAccountId"])
            })
            .cloned()
            .unwrap_or_default();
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
                |s, _, cx| {
                    let mut settings = s
                        .cache
                        .get("ai")
                        .map(|value| value["settings"].clone())
                        .unwrap_or_default();
                    settings["localAuthentication"] = json!(false);
                    s.invoke(
                        "save_ai_settings",
                        json!({"settings":settings,"connectionOnly":true}),
                        cx,
                    );
                },
                cx,
            ));
        }
        actions = actions.child(self.panel_button(
            "ai-test",
            "Test connection",
            false,
            pending_sign_in,
            |s, _, cx| s.invoke("test_ai_access", json!({}), cx),
            cx,
        ));
        content = content.child(actions);
        // Where the key or sign-in is kept.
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
            if let Some(error) = ai["chatgpt"]["storageError"].as_str() {
                content = content.child(
                    div()
                        .text_color(crate::theme::tokens(cx).danger)
                        .child(error.to_owned()),
                );
            }
            let message = ai["chatgpt"]["message"].as_str().unwrap_or_default();
            if !message.is_empty()
                && !matches!(
                    message,
                    "ChatGPT connected."
                        | "Signed out. Remote access was revoked."
                        | "Secure storage repaired."
                )
            {
                content = content.child(
                    div()
                        .text_color(crate::theme::tokens(cx).danger)
                        .child(message.to_owned()),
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
                        div()
                            .text_color(chrome_color(0x666666, cx))
                            .child(message.to_owned()),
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
            let id = account["id"].clone();
            content = content.child(self.panel_button(
                "ai-signout",
                "Sign out",
                false,
                pending_sign_in,
                move |s, _, cx| s.invoke("sign_out_chatgpt", json!({"accountId":id}), cx),
                cx,
            ));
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
                    div()
                        .text_color(crate::theme::tokens(cx).danger)
                        .child(error.to_owned()),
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
        let caps = ai["providers"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == json!(provider)))
            .cloned()
            .unwrap_or_default();
        let connected = if uses_chatgpt {
            ai["chatgpt"]["accounts"]
                .as_array()
                .and_then(|accounts| {
                    accounts
                        .iter()
                        .find(|account| account["id"] == ai["chatgpt"]["activeAccountId"])
                })
                .is_some_and(|account| account["connected"] == true)
        } else {
            ai["credential"]["configured"] == true
        };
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
        let mut features = div()
            .mt(px(crate::theme::SPACE_3))
            .border_t_1()
            .border_b_1()
            .border_color(t.border_soft)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_7))
                    .py(px(crate::theme::SPACE_3))
                    .min_h(px(44.))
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
            if let Some(error) = ai["imageKey"]["vaultError"].as_str() {
                features = features.child(div().text_color(t.danger).child(error.to_owned()));
            }
            let needs_verification = [&ai["imageKeyAccess"], &ai["mainImageAccess"]]
                .iter()
                .any(|access| access["organizationVerification"] == true);
            if ai["imageAccess"]["available"] != "yes" && needs_verification {
                features = features.child(
                    div()
                        .text_color(t.danger)
                        .child("Verify your OpenAI account to create pictures."),
                );
            }
        }
        features = features.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::SPACE_7))
                .py(px(crate::theme::SPACE_3))
                .min_h(px(44.))
                .border_t_1()
                .border_color(t.border_soft)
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
        let efforts = model["reasoningEfforts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|level| level.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let current = self
            .cache
            .get("ai-reasoning-value")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                settings["reasoningEffort"]
                    .as_str()
                    .unwrap_or("medium")
                    .to_owned()
            });
        let choices = efforts
            .iter()
            .map(|level| ChoiceOption {
                label: if level == "none" {
                    "Default".into()
                } else {
                    format!("{}{}", level[..1].to_uppercase(), &level[1..])
                },
                value: level.clone(),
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
        content
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Reasoning effort"),
            )
            .child(crate::ui::props_select(&state, None, cx).w_full())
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
        if let Some(reasoning) = self.cache.get("ai-reasoning-value").and_then(Value::as_str)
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
        let info = ai["catalogue"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == json!(model)))
            .cloned()
            .unwrap_or_default();
        let pricing = ai["settings"]["pricing"].clone();
        for (key, field) in [
            ("ai-price-input", "inputUsdPerMillion"),
            ("ai-price-output", "outputUsdPerMillion"),
            ("ai-price-request", "requestUsd"),
            ("ai-price-image", "imageUsd"),
        ] {
            if !self.fields.contains(key) {
                continue;
            }
            let expected = if pricing["model"] == json!(model) {
                pricing[field].as_f64()
            } else if info["pricingRequired"] != true {
                info[field].as_f64().or(Some(0.))
            } else {
                None
            };
            let typed = self.fields.value(key, cx);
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
        if let Some(reasoning) = self.cache.get("ai-reasoning-value").and_then(Value::as_str) {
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
        let info = ai["catalogue"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["id"] == json!(model)))
            .cloned()
            .unwrap_or_default();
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
        for (key, field) in [
            ("ai-price-input", "inputUsdPerMillion"),
            ("ai-price-output", "outputUsdPerMillion"),
            ("ai-price-request", "requestUsd"),
            ("ai-price-image", "imageUsd"),
        ] {
            let value = if pricing["model"] == json!(model) {
                pricing[field].as_f64()
            } else if info["pricingRequired"] != true {
                info[field].as_f64().or(Some(0.))
            } else {
                None
            };
            values.push((
                key.to_owned(),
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

    /// The AI conversation for the latest generation: what was sent, what came back, and how to
    /// continue it.
    pub(super) fn generation_panel(
        &mut self,
        content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // A past generation is shown in place of the live one, but only while it stays picked.
        let past = self
            .cache
            .get("get_past_generation")
            .filter(|value| !value.is_null())
            .cloned();
        let job = past
            .clone()
            .unwrap_or_else(|| self.cache.get("generation").cloned().unwrap_or_default());
        let status = job["status"].as_str().unwrap_or_default().to_owned();
        let working = past.is_none()
            && matches!(
                status.as_str(),
                "prepared" | "generating" | "ready" | "applying"
            );
        let terminal = matches!(
            status.as_str(),
            "applied" | "blocked" | "failed" | "unknown" | "cancelled" | "discarded"
        );
        let stale = stale_result(&job);
        let areas = self.generation_areas(&job);
        let provider = job["provider"]
            .as_str()
            .map(service_name)
            .unwrap_or("OpenAI");
        let sent = job["requirements"]["requestCount"]
            .as_u64()
            .unwrap_or(areas.len() as u64);
        let mut messages = div().flex().flex_col().gap_3();
        if past.is_some() {
            messages = messages.child(self.panel_button(
                "generation-back",
                "Back to current generation",
                false,
                false,
                |s, _, cx| {
                    s.cache.remove("get_past_generation");
                    cx.notify();
                },
                cx,
            ));
        }
        if job.is_null() || job["jobId"].is_null() {
            let messages = messages.child(
                div()
                    .text_color(chrome_color(0x666666, cx))
                    .child("No conversation yet."),
            );
            let messages = self.generation_past(messages, cx);
            return content.child(messages);
        }
        // What the user asked for.
        let mut sent_block = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .rounded_md()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(crate::theme::tracked(
                        format!("You → {provider}"),
                        crate::theme::TEXT_SM,
                        0.02,
                    )),
            )
            .child(counted(sent, "request", "requests"));
        for area in &areas {
            let status_word = if stale {
                "Not applied"
            } else if area.done {
                "Done"
            } else if working {
                "Working"
            } else if !area.conflict.is_empty() {
                "Needs your input"
            } else {
                "Needs attention"
            };
            let mut item = div().flex().flex_col().gap_1().child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child(format!("{} · {} · {status_word}", area.page, area.label)),
            );
            if !area.prompt.trim().is_empty() {
                item = item.child(div().child(area.prompt.clone()));
            }
            if !area.attachments.is_empty() {
                item = item.child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child(format!("Attached: {}", area.attachments.join(", "))),
                );
            }
            sent_block = sent_block.child(item);
        }
        messages = messages.child(sent_block);
        // What the AI answered.
        let mut reply = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .rounded_md()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(crate::theme::tracked(
                        provider.to_owned(),
                        crate::theme::TEXT_SM,
                        0.02,
                    )),
            );
        if working && job["candidate"].is_null() {
            let received = job["receivedBytes"].as_u64().unwrap_or(0);
            reply = reply.child(div().text_color(chrome_color(0x666666, cx)).child(
                if received > 0 {
                    format!("Writing… {} received", bytes(received))
                } else {
                    "Thinking…".to_owned()
                },
            ));
        }
        let reason = review_reason(&job);
        if !working && !reason.is_empty() {
            reply = reply.child(div().child(reason.clone()));
        }
        let candidate = &job["candidate"];
        if let Some(summary) = candidate["summary"]
            .as_str()
            .filter(|text| !text.is_empty())
        {
            reply = reply.child(div().child(summary.to_owned()));
        }
        for warning in generation_warnings(&job) {
            reply = reply.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(0x9a6b00))
                    .child(warning),
            );
        }
        let criticism = candidate["criticism"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !criticism.is_empty() {
            reply = reply.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("Design feedback ({})", criticism.len())),
            );
            for item in criticism {
                reply = reply
                    .child(div().child(item["message"].as_str().unwrap_or_default().to_owned()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(chrome_color(0x666666, cx))
                            .child(item["suggestion"].as_str().unwrap_or_default().to_owned()),
                    );
            }
        }
        let problems = validation_problems(&job);
        if !problems.is_empty() {
            reply = reply.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("Problems ({})", problems.len())),
            );
            for problem in problems {
                reply = reply.child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(0x9a6b00))
                        .child(problem),
                );
            }
        }
        // Per-change review.
        let requests = candidate["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !requests.is_empty() {
            reply = reply.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child("Changes in this reply"),
            );
            for request in requests {
                let area = request["elementId"].as_str().and_then(|id| {
                    Uuid::parse_str(id)
                        .ok()
                        .and_then(|id| areas.iter().find(|area| area.element_id == id))
                });
                let target = area
                    .map(|area| format!("{} · {}", area.page, area.label))
                    .unwrap_or_else(|| "Boundary".into());
                let done = request["status"] == "implemented";
                let conflict = request["status"] == "conflict";
                let mut row = div().flex().flex_col().gap_1().child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child(format!(
                            "{target} · {}",
                            if stale {
                                "Not applied"
                            } else if done {
                                "Done"
                            } else if working {
                                "Working"
                            } else if conflict {
                                "Needs your input"
                            } else {
                                "Needs attention"
                            }
                        )),
                );
                if let Some(explanation) = request["explanation"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                {
                    row = row.child(div().child(explanation.to_owned()));
                }
                reply = reply.child(row);
            }
        }
        // Only an AI-declared gap, plainly worded and not yet reworded, needs the user's input.
        let rejected = matches!(status.as_str(), "blocked" | "failed" | "unknown")
            && (job["validationEvents"].as_array().is_some_and(|events| {
                events
                    .iter()
                    .any(|event| event["elementId"].is_null() && event["kind"] == "replyStructure")
            }) || job["problemKind"] == "rejected");
        let mut blocked = vec![];
        if terminal && !rejected {
            for area in &areas {
                if area.edited {
                    continue;
                }
                if let Some(reason) = plain_reason(&area.conflict) {
                    blocked.push((area, reason));
                }
            }
        }
        if !blocked.is_empty() {
            reply = reply.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(crate::theme::tracked(
                        "Needs your input",
                        crate::theme::TEXT_SM,
                        0.02,
                    )),
            );
            for (area, reason) in blocked {
                let element_id = area.element_id;
                let fix = resolution_action(&area.conflict);
                let mut actions = div().flex().flex_wrap().gap_2().child(self.panel_button(
                    &format!("generation-resend-{element_id}"),
                    "Resend this request",
                    true,
                    false,
                    move |s, _, cx| {
                        let project = s.session.project();
                        s.invoke(
                            "prepare_generation",
                            json!({"projectId":project.id,"revision":project.revision,"elementIds":[element_id]}),
                            cx,
                        );
                    },
                    cx,
                ));
                actions = actions.child(self.panel_button(
                    &format!("generation-input-change-{element_id}"),
                    "Change request",
                    false,
                    false,
                    move |s, _, cx| s.edit_area_request(element_id, cx),
                    cx,
                ));
                if let Some(fix) = fix {
                    actions = actions.child(self.panel_button(
                        &format!("generation-fix-{element_id}"),
                        fix_label(fix),
                        false,
                        false,
                        move |s, _, cx| s.open_generation_fix(fix, cx),
                        cx,
                    ));
                }
                reply = reply
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(chrome_color(0x666666, cx))
                            .child(format!("{} · {}", area.page, area.label)),
                    )
                    .child(div().child(reason))
                    .child(actions);
            }
        }
        if working && status == "generating" {
            let id = job["jobId"].clone();
            reply = reply.child(self.panel_button(
                "generation-stop",
                "Stop",
                false,
                false,
                move |s, _, cx| s.invoke("cancel_generation", json!({"jobId":id}), cx),
                cx,
            ));
        }
        if !working && terminal {
            let retryable = stale || areas.iter().any(|area| area.exists && !area.done);
            let mut actions = div().flex().flex_wrap().gap_2();
            if retryable || status == "cancelled" {
                let id = job["jobId"].clone();
                actions = actions.child(self.panel_button(
                    "generation-retry",
                    "Try again",
                    false,
                    false,
                    move |s, _, cx| s.invoke("retry_generation", json!({"jobId":id}), cx),
                    cx,
                ));
            }
            if matches!(
                status.as_str(),
                "failed" | "unknown" | "cancelled" | "blocked"
            ) {
                let id = job["jobId"].clone();
                actions = actions.child(self.panel_button(
                    "generation-discard",
                    "Discard",
                    false,
                    false,
                    move |s, _, cx| s.invoke("discard_generation", json!({"jobId":id}), cx),
                    cx,
                ));
            }
            reply = reply.child(actions);
        }
        let proposals = candidate["decisionProposals"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !proposals.is_empty() {
            // Suggestions are listed for review only; applying a result never accepts them.
            reply = reply.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("Suggested rules ({})", proposals.len())),
            );
            for proposal in proposals {
                let topic = proposal["topic"]
                    .as_str()
                    .unwrap_or("Suggested rule")
                    .to_owned();
                let text = proposal["value"].as_str().unwrap_or_default().to_owned();
                reply = reply
                    .child(div().font_weight(FontWeight::BOLD).child(topic))
                    .child(div().child(text));
            }
        }
        if !working && !areas.is_empty() {
            reply = reply
                .child(self.fields.input(
                    "ai-reply",
                    "Reply to the AI",
                    "",
                    FieldMode::Multiline,
                    window,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.panel_button(
                            "ai-reply-discard",
                            "Discard draft",
                            false,
                            false,
                            |s, _, cx| {
                                s.fields.reset("ai-reply");
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(self.panel_button(
                            "ai-reply-send",
                            "Send",
                            true,
                            false,
                            |s, _, cx| s.send_generation_reply(cx),
                            cx,
                        )),
                );
        }
        messages = messages.child(reply);
        let request_details = self.cache.get("generation-request-details") == Some(&json!(true));
        messages = messages.child(self.panel_button(
            "generation-request-details",
            if request_details {
                "▾ Request details"
            } else {
                "▸ Request details"
            },
            false,
            false,
            move |s, _, cx| {
                s.cache
                    .insert("generation-request-details".into(), json!(!request_details));
                cx.notify();
            },
            cx,
        ));
        if request_details {
            let style = if job["generationMode"] == "strict" {
                "Precise"
            } else {
                "Flexible"
            };
            let id = job["settings"]["model"].as_str().unwrap_or_default().to_owned();
            let name = self
                .cache
                .get("ai")
                .and_then(|ai| ai["catalogue"].as_array())
                .and_then(|items| items.iter().find(|model| model["id"] == json!(id)))
                .and_then(|model| model["name"].as_str())
                .map(str::to_owned)
                .unwrap_or(id);
            for (label, value) in [("AI style", style.to_owned()), ("Model", name)] {
                messages = messages.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(chrome_color(0x666666, cx))
                                .child(label),
                        )
                        .child(div().child(value)),
                );
            }
        }
        if let Some(usage) = job["usage"].as_object() {
            messages = messages.child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child(format!(
                        "{} tokens sent · {} received",
                        thousands(
                            usage
                                .get("inputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                        ),
                        thousands(
                            usage
                                .get("outputTokens")
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                        )
                    )),
            );
        }
        let details = self.cache.get("generation-details") == Some(&json!(true));
        messages = messages.child(self.panel_button(
            "generation-details",
            if details {
                "▾ Technical details"
            } else {
                "▸ Technical details"
            },
            false,
            false,
            move |s, _, cx| {
                s.cache.insert("generation-details".into(), json!(!details));
                cx.notify();
            },
            cx,
        ));
        if details {
            // The React log's technical record; its `error` is a notice here, not a job field.
            let mut record = serde_json::Map::new();
            for (key, value) in [
                ("message", job.get("message")),
                ("providerError", job.get("providerError")),
                ("validationEvents", job.get("validationEvents")),
                (
                    "outcomes",
                    job.get("candidate")
                        .and_then(|candidate| candidate.get("requests")),
                ),
            ] {
                if let Some(value) = value.filter(|value| !value.is_null()) {
                    record.insert(key.to_owned(), value.clone());
                }
            }
            let text = serde_json::to_string_pretty(&Value::Object(record)).unwrap_or_default();
            messages = messages.child(
                div()
                    .font_family(crate::theme::FONT_MONO)
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child(text),
            );
        }
        let messages = self.generation_past(messages, cx);
        content.child(messages)
    }

    fn generation_past(&mut self, mut messages: Div, cx: &mut Context<Self>) -> Div {
        let history = self
            .cache
            .get("list_generations")
            .cloned()
            .unwrap_or_default();
        let jobs = history["jobs"].as_array().cloned().unwrap_or_default();
        let open = self.cache.get("past-generations") == Some(&json!(true));
        let t = crate::theme::tokens(cx);
        messages = messages.child(self.panel_button(
            "past-generations",
            &format!(
                "{} Past generations · {}",
                if open { "▾" } else { "▸" },
                jobs.len()
            ),
            false,
            false,
            move |s, _, cx| {
                s.cache.insert("past-generations".into(), json!(!open));
                cx.notify();
            },
            cx,
        ));
        if !open {
            return messages;
        }
        for generation in jobs {
            let id = generation["jobId"].clone();
            let project = self.session.project().id;
            let selected = self
                .cache
                .get("get_past_generation")
                .is_some_and(|value| value["jobId"] == id);
            let label = generation["firstRequest"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .or_else(|| generation["summary"].as_str())
                .unwrap_or("Earlier generation")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let when = format!(
                "{} · {}",
                past_when(&generation["createdAt"]),
                generation_status_label(generation["status"].as_str().unwrap_or_default())
            );
            let mut row = div()
                .id(SharedString::from(format!("past-generation-{id}")))
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(if selected { t.accent } else { t.border })
                .rounded(px(crate::theme::RADIUS_SM))
                .bg(if selected { t.selected } else { t.surface_raised })
                .text_color(t.text)
                .cursor_pointer()
                .hover(move |d| d.bg(t.surface_muted))
                .active(move |d| d.bg(t.surface_sunken))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child(when),
                );
            if !label.is_empty() {
                row = row.child(div().child(label));
            }
            if let Some(usage) = generation["usage"].as_object() {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child(format!(
                            "{} sent · {} received",
                            thousands(
                                usage
                                    .get("inputTokens")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0)
                            ),
                            thousands(
                                usage
                                    .get("outputTokens")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0)
                            )
                        )),
                );
            }
            messages = messages.child(row.on_click(cx.listener(move |s, _, _, cx| {
                s.invoke(
                    "get_past_generation",
                    json!({"projectId":project,"jobId":id}),
                    cx,
                )
            })));
        }
        if let Some(skipped) = history["skipped"].as_u64().filter(|count| *count > 0) {
            messages = messages.child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child(format!("{skipped} saved records could not be read.")),
            );
        }
        if history["truncated"] == true {
            messages = messages.child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Showing the latest 100 saved generations."),
            );
        }
        messages
    }

    fn generation_areas(&self, job: &Value) -> Vec<Area> {
        let project = self.session.project();
        let sent = sent_requests(job["requirements"]["markdown"].as_str().unwrap_or_default());
        let mut areas = vec![];
        for area in job["areas"].as_array().cloned().unwrap_or_default() {
            let Some(page_id) = area["pageId"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
            else {
                continue;
            };
            let Some(element_id) = area["elementId"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
            else {
                continue;
            };
            let page = project.page(page_id).ok();
            let element = page.and_then(|page| find_element(&page.elements, element_id));
            let current = project
                .requests
                .iter()
                .find(|request| {
                    request.targets.iter().any(
                        |target| matches!(target, RequestTarget::Element { id, .. } if *id == element_id),
                    )
                })
                .map(|request| request.text.clone());
            let edited = sent.get(&element_id).is_some_and(|(sent, _)| {
                current
                    .as_ref()
                    .is_some_and(|current| sent.trim() != current.trim())
            });
            let prompt = sent
                .get(&element_id)
                .map(|(text, _)| text.clone())
                .or(current)
                .unwrap_or_default();
            let attachments = sent.get(&element_id).map_or_else(
                || {
                    project
                        .requests
                        .iter()
                        .find(|request| {
                            request.targets.iter().any(|target| {
                                matches!(target, RequestTarget::Element { id, .. } if *id == element_id)
                            })
                        })
                        .map(|request| {
                            request
                                .attachments
                                .iter()
                                .map(|attachment| attachment.name.clone())
                                .collect::<Vec<String>>()
                        })
                        .unwrap_or_default()
                },
                |(_, attachments)| attachments.clone(),
            );
            let outcome = job["candidate"]["requests"]
                .as_array()
                .and_then(|requests| {
                    requests
                        .iter()
                        .find(|request| request["elementId"] == json!(element_id))
                })
                .cloned()
                .unwrap_or_default();
            areas.push(Area {
                page_id,
                element_id,
                page: page
                    .map(|page| page.name.clone())
                    .unwrap_or_else(|| "Removed boundary".into()),
                label: element
                    .map(|element| element.label())
                    .unwrap_or_else(|| "Removed layer".into()),
                prompt,
                attachments,
                exists: element.is_some(),
                done: outcome["status"] == "implemented",
                edited,
                conflict: if outcome["status"] == "conflict" {
                    outcome["explanation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    String::new()
                },
            });
        }
        areas
    }

    /// Open the surface a plain-language reason names as the place to fix it.
    fn open_generation_fix(&mut self, fix: &'static str, cx: &mut Context<Self>) {
        match fix {
            "aiSettings" => self.show_panel("ai", cx),
            "import" => self.show_panel("import", cx),
            _ => {
                self.cache.insert("brief-tab".into(), json!("decisions"));
                self.show_panel("project", cx);
            }
        }
    }

    fn edit_area_request(&mut self, element_id: Uuid, cx: &mut Context<Self>) {
        let request = self
            .session
            .project()
            .requests
            .iter()
            .find(|request| {
                request.targets.iter().any(
                    |target| matches!(target, RequestTarget::Element { id, .. } if *id == element_id),
                )
            })
            .cloned();
        if let Some(request) = request {
            self.fields.reset("request-text");
            self.cache.insert("editing-request".into(), json!(request));
            self.cache.remove("request-area");
            self.cache.remove("submitted-request");
        }
        self.show_panel("request", cx);
    }

    fn send_generation_reply(&mut self, cx: &mut Context<Self>) {
        let text = self.fields.value("ai-reply", cx);
        if text.trim().is_empty() {
            return;
        }
        let job = self
            .cache
            .get("get_past_generation")
            .filter(|value| !value.is_null())
            .or_else(|| self.cache.get("generation"))
            .cloned()
            .unwrap_or_default();
        let mut targets = vec![];
        for area in self.generation_areas(&job) {
            if !area.exists {
                continue;
            }
            targets.push(RequestTarget::Element {
                page: area.page_id,
                size: None,
                id: area.element_id,
            });
        }
        if targets.is_empty() {
            self.error = Some("There is no layer to reply about.".into());
            cx.notify();
            return;
        }
        let request = PendingRequest {
            id: Uuid::new_v4(),
            text,
            attachments: vec![],
            targets,
            area: None,
            requested_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            boundary_retry_order: vec![],
        };
        self.fields.reset("ai-reply");
        self.execute(Command::AddRequest { request }, cx);
        self.prepare_generation(cx);
    }

    /// The OpenAI image key has its own form below the feature rows.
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

fn service_name(provider: &str) -> &'static str {
    match provider {
        "anthropic" => "Anthropic",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "deepseek" => "DeepSeek",
        "custom" => "Custom API",
        "local" => "Local model",
        _ => "OpenAI",
    }
}

fn bytes(received: u64) -> String {
    if received < 1024 {
        format!("{received} bytes")
    } else {
        format!("{:.1} KB", received as f64 / 1024.)
    }
}

/// A saved generation's moment, as React's `toLocaleString()` shows it.
fn past_when(created_at: &Value) -> String {
    created_at
        .as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%m/%d/%Y, %-I:%M:%S %p")
                .to_string()
        })
        .unwrap_or_else(|| "Earlier generation".into())
}

fn generation_status_label(status: &str) -> &'static str {
    match status {
        "applied" | "ready" => "Done",
        "cancelled" | "discarded" => "Stopped",
        "failed" | "unknown" => "Failed",
        "blocked" => "Needs a decision",
        _ => "In progress",
    }
}

fn stale_result(job: &Value) -> bool {
    job["status"] == "blocked" && job["problemKind"] == "stale"
}

fn reason_text(reason: &str) -> String {
    reason.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn reason_words(text: &str) -> Vec<&str> {
    text.split(|value: char| !(value.is_alphanumeric() || value == '_'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// A model explanation may use punctuation freely but must not leak internals.
fn technical_reason(reason: &str) -> bool {
    let text = reason_text(reason);
    text.chars().any(|value| {
        matches!(
            value,
            '\n' | '\r' | '<' | '>' | '`' | '{' | '}' | '[' | ']' | '\\'
        )
    }) || text.to_ascii_lowercase().contains("data-desegnos")
        || has_uuid(&text)
        || reason_words(&text).into_iter().any(jargon_word)
        || has_camel_case(&text)
}

fn jargon_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "region"
            | "regions"
            | "candidate"
            | "candidates"
            | "schema"
            | "schemas"
            | "validate"
            | "validated"
            | "validates"
            | "validation"
            | "validator"
            | "selector"
            | "selectors"
            | "dossier"
            | "dossiers"
            | "revision"
            | "revisions"
            | "excerpt"
            | "excerpts"
            | "dom"
            | "css"
            | "html"
            | "javascript"
            | "stack"
            | "finite"
    )
}

/// `\b[\da-f]{8}-[\da-f-]{27,}\b`
fn has_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    for start in 0..bytes.len() {
        if start > 0 && word(bytes[start - 1]) {
            continue;
        }
        let head = &bytes[start..];
        if head.len() < 36 || !head[..8].iter().all(u8::is_ascii_hexdigit) || head[8] != b'-' {
            continue;
        }
        let tail = &head[9..];
        let mut run = 0;
        while run < tail.len() && (tail[run].is_ascii_hexdigit() || tail[run] == b'-') {
            run += 1;
        }
        if run >= 27 && tail.get(run).is_none_or(|byte| !word(*byte)) {
            return true;
        }
    }
    false
}

/// `\b[a-z]+[A-Z]\w*\b`: camelCase identifiers such as pageId leak implementation names.
fn has_camel_case(text: &str) -> bool {
    for word in reason_words(text) {
        let mut lowercase = 0;
        for value in word.chars() {
            if value.is_ascii_lowercase() {
                lowercase += 1;
            } else if value.is_ascii_uppercase() && lowercase > 0 {
                return true;
            } else {
                break;
            }
        }
    }
    false
}

/// The AI's own plain-language reason for an area, trimmed to its first sentence.
fn plain_reason(explanation: &str) -> Option<String> {
    let text = reason_text(explanation);
    if text.is_empty() || technical_reason(&text) {
        return None;
    }
    let mut rest = text.as_str();
    for (index, value) in text.char_indices() {
        if matches!(value, '.' | '!' | '?') {
            let end = index + value.len_utf8();
            let following = &text[end..];
            if following.is_empty() || following.starts_with(char::is_whitespace) {
                rest = &text[..end];
                break;
            }
        }
    }
    let sentence = if rest.chars().count() > 200 {
        format!("{}…", rest.chars().take(197).collect::<String>().trim_end())
    } else {
        rest.to_owned()
    };
    if sentence.ends_with(['.', '!', '?', '…']) {
        Some(sentence)
    } else {
        Some(format!("{sentence}."))
    }
}

/// Map a plain-language reason to the surface that can resolve it, when one applies.
fn resolution_action(reason: &str) -> Option<&'static str> {
    let lowered = reason_text(reason).to_ascii_lowercase();
    let words = reason_words(&lowered);
    let any = |list: &[&str]| words.iter().any(|word| list.contains(word));
    let pair = |first: &str, second: &str| {
        words
            .windows(2)
            .any(|window| window[0] == first && window[1] == second)
    };
    if any(&[
        "api",
        "credential",
        "account",
        "connect",
        "service",
        "payment",
        "booking",
        "database",
        "server",
        "backend",
        "hosting",
        "subscription",
        "component",
        "package",
        "library",
        "plugin",
        "dependency",
        "module",
        "signin",
        "login",
        "integrat",
        "capabilit",
    ]) || pair("sign", "in")
        || pair("log", "in")
    {
        return Some("aiSettings");
    }
    if any(&[
        "which",
        "choose",
        "prefer",
        "decide",
        "decision",
        "direction",
        "identity",
        "brand",
        "business",
        "company",
        "contact",
        "phone",
        "address",
        "email",
        "audience",
        "tone",
        "legal",
        "copyright",
    ]) {
        return Some("brief");
    }
    if any(&[
        "file",
        "asset",
        "photo",
        "image",
        "logo",
        "font",
        "icon",
        "screenshot",
        "document",
        "pdf",
        "upload",
        "template",
        "source",
    ]) {
        return Some("import");
    }
    None
}

fn fix_label(fix: &str) -> &'static str {
    match fix {
        "aiSettings" => "AI settings",
        "import" => "Import…",
        _ => "Project brief",
    }
}

fn review_reason(job: &Value) -> String {
    let status = job["status"].as_str().unwrap_or_default();
    if stale_result(job) {
        return "The boundary changed while the AI was working, so this result wasn't applied."
            .into();
    }
    if status == "applied" {
        if generation_warnings(job).is_empty() {
            if job["candidate"]["requests"]
                .as_array()
                .is_some_and(|requests| {
                    requests
                        .iter()
                        .any(|request| request["status"] == "conflict")
                })
                || job["problemKind"] == "partial"
            {
                return "Some requests were skipped. The rest was applied.".into();
            }
            return String::new();
        }
        return "Some changes were skipped. The rest was applied.".into();
    }
    if !matches!(status, "blocked" | "failed" | "unknown") {
        return String::new();
    }
    if job["providerError"].is_object() {
        return job["message"].as_str().unwrap_or_default().to_owned();
    }
    let incomplete = job["validationEvents"].as_array().is_some_and(|events| {
        events
            .iter()
            .any(|event| event["kind"] == "replyStructure" && event["elementId"].is_null())
    });
    if incomplete {
        return "The AI's reply was incomplete, so nothing was changed.".into();
    }
    if job["problemKind"] == "rejected" {
        return "The AI's reply couldn't be used, so nothing was changed.".into();
    }
    if status == "unknown" {
        return "Desegnos couldn't confirm whether the changes were applied.".into();
    }
    "The AI couldn't finish these requests, so nothing was changed.".into()
}

fn generation_warnings(job: &Value) -> Vec<String> {
    let mut warnings = vec![];
    for event in job["validationEvents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let disposition = event["disposition"].as_str().unwrap_or_default();
        let kind = event["kind"].as_str().unwrap_or_default();
        if !matches!(
            disposition,
            "dropped" | "skipped" | "conflicted" | "warning"
        ) || matches!(kind, "telemetryStorage" | "replyStructure")
        {
            continue;
        }
        let message = event["message"].as_str().unwrap_or_default().to_owned();
        if !warnings.contains(&message) {
            warnings.push(message);
        }
    }
    warnings
}

fn validation_problems(job: &Value) -> Vec<String> {
    let mut problems = vec![];
    for event in job["validationEvents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let message = event["message"].as_str().unwrap_or_default().to_owned();
        if !message.is_empty() && !problems.contains(&message) {
            problems.push(message);
        }
    }
    problems
}

/// Read the fenced JSON blocks a generation snapshot carries.
fn json_blocks(markdown: &str) -> Vec<Value> {
    let mut blocks = vec![];
    let mut fence = String::new();
    let mut lines: Vec<&str> = vec![];
    for line in markdown.split('\n') {
        if fence.is_empty() {
            if let Some(rest) = line.strip_prefix("```")
                && rest == "json"
            {
                fence = "```".into();
                lines.clear();
            }
        } else if line == fence {
            if let Ok(value) = serde_json::from_str(&lines.join("\n")) {
                blocks.push(value);
            }
            fence.clear();
        } else {
            lines.push(line);
        }
    }
    blocks
}

/// The requests a generation snapshot carries, by target layer: text and attachment names.
fn sent_requests(markdown: &str) -> std::collections::BTreeMap<Uuid, (String, Vec<String>)> {
    let mut sent = std::collections::BTreeMap::new();
    for block in json_blocks(markdown) {
        for request in block["requests"].as_array().cloned().unwrap_or_default() {
            let Some(text) = request["text"].as_str() else {
                continue;
            };
            let attachments: Vec<String> = request["attachments"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item["name"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            for target in request["targets"].as_array().cloned().unwrap_or_default() {
                if target["kind"] == "element"
                    && let Some(id) = target["elementId"]
                        .as_str()
                        .and_then(|value| Uuid::parse_str(value).ok())
                {
                    sent.insert(id, (text.to_owned(), attachments.clone()));
                }
            }
        }
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::{json_blocks, review_reason, sent_requests, service_name, stale_result};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn fenced_json_blocks_are_read() {
        let markdown = "Intro\n```json\n{\"requests\":[{\"text\":\"Make it blue\",\"targets\":[{\"kind\":\"element\",\"elementId\":\"6f6a6a2a-1111-4111-8111-111111111111\"}]}]}\n```\nDone";
        let blocks = json_blocks(markdown);
        assert_eq!(blocks.len(), 1);
        let text = blocks[0]["requests"][0]["text"]
            .as_str()
            .unwrap_or_default();
        assert_eq!(text, "Make it blue");
    }

    #[test]
    fn broken_blocks_are_skipped() {
        let blocks = json_blocks("```json\nnot json\n```\n```json\n{\"ok\":true}\n```");
        assert_eq!(blocks.len(), 1);
    }

    #[test]
    fn sent_prompts_name_their_layer() {
        let id = Uuid::new_v4();
        let markdown = format!(
            "```json\n{{\"requests\":[{{\"text\":\"Bigger heading\",\"targets\":[{{\"kind\":\"element\",\"elementId\":\"{id}\"}}]}}]}}\n```"
        );
        assert_eq!(
            sent_requests(&markdown).get(&id).map(|(text, _)| text.as_str()),
            Some("Bigger heading")
        );
    }

    #[test]
    fn stale_results_are_named() {
        let job = json!({"status":"blocked","problemKind":"stale"});
        assert!(stale_result(&job));
        assert!(review_reason(&job).contains("wasn't applied"));
        assert!(!stale_result(&json!({"status":"blocked"})));
    }

    #[test]
    fn services_read_like_the_ai_list() {
        assert_eq!(service_name("openrouter"), "OpenRouter");
        assert_eq!(service_name("local"), "Local model");
        assert_eq!(service_name("unknown"), "OpenAI");
    }
}
