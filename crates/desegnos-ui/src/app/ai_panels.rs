use super::ai_models::ai_catalogue_model;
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

pub(super) fn provider_choice_options(providers: &[Value]) -> Vec<ChoiceOption> {
    let mut choices = Vec::new();
    let mut chatgpt = None;
    for item in providers {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        if id == "openai" {
            choices.push(ChoiceOption {
                label: "OpenAI".into(),
                value: "openai".into(),
            });
            if item["signInSupported"] == true {
                chatgpt = Some(ChoiceOption {
                    label: "ChatGPT plan".into(),
                    value: "openai-chatgpt".into(),
                });
            }
        } else {
            choices.push(ChoiceOption {
                label: item["name"].as_str().unwrap_or(&id).to_owned(),
                value: id,
            });
        }
    }
    if let Some(option) = chatgpt {
        choices.push(option);
    }
    choices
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
        let choices = provider_choice_options(
            ai["providers"].as_array().map(Vec::as_slice).unwrap_or(&[]),
        );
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
                    s.fields.reset("ai-image-model-picker");
                    s.cache.remove("ai-image-model");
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
                    .text_color(crate::theme::tokens(cx).muted)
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
        let saved_model = settings["model"].as_str().unwrap_or_default().to_owned();
        let _ = self.fields.surface_input(
            "ai-model",
            "Model",
            saved_model.clone(),
            FieldMode::Single,
            window,
            cx,
        );
        if self.fields.value("ai-model", cx).is_empty()
            && !saved_model.is_empty()
            && self.cache.get("ai-dirty") != Some(&json!(true))
        {
            let input = self.fields.state("ai-model", "", FieldMode::Single, window, cx);
            input.update(cx, |input, cx| input.set_value(saved_model, window, cx));
        }
        let selected_model = self.fields.value("ai-model", cx);
        let model = ai_catalogue_model(&ai, &selected_model);
        content = self.ai_models(content, window, cx);
        content = content.child(
            div()
                .text_size(px(11.))
                .text_color(crate::theme::tokens(cx).muted)
                .child("Spending limits are managed in your provider’s dashboard."),
        );
        content = self.ai_features(&ai, &provider, uses_chatgpt, content, window, cx);
        content = self.ai_advanced(&ai, &model, content, window, cx);
        let dirty = self.ai_dirty(&ai, cx);
        let actions = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(crate::theme::SPACE_4))
            .pt(px(crate::theme::SPACE_5))
            .border_t_1()
            .border_color(crate::theme::tokens(cx).border_soft)
            .child(self.panel_button(
                "ai-reset",
                "Reset changes",
                false,
                !dirty,
                |s, window, cx| s.reset_ai_settings(window, cx),
                cx,
            ))
            .child(self.panel_button(
                "ai-save",
                "Save AI settings",
                true,
                !dirty,
                |s, _, cx| s.save_ai_settings(cx),
                cx,
            ));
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
        let t = crate::theme::tokens(cx);
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .bg(t.surface_raised)
                .border_1()
                .border_color(t.border)
                .rounded_md()
                .child(div().text_color(t.text).child(identity))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(t.muted)
                        .child(if connected {
                            "Connected"
                        } else {
                            "Not connected"
                        }),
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
        let replacing = self.cache.get("ai-replacing-key") == Some(&json!(true));
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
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
            actions = actions.child(self.panel_button(
                "ai-remove-key",
                "Remove key",
                false,
                false,
                |s, _, cx| s.invoke("remove_ai_key", json!({"image":false}), cx),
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
        let testing_ai = self.command_in_flight("test_ai_access");
        actions = actions.child(self.panel_button(
            "ai-test",
            if testing_ai { "Testing…" } else { "Test connection" },
            false,
            pending_sign_in || testing_ai || ai["readiness"]["canTest"] != true,
            |s, _, cx| s.invoke("test_ai_access", json!({}), cx),
            cx,
        ));
        if uses_chatgpt {
            if account["id"].is_string() {
                let id = account["id"].clone();
                actions = actions.child(self.panel_button(
                    "ai-signout",
                    "Sign out",
                    false,
                    pending_sign_in,
                    move |s, _, cx| s.invoke("sign_out_chatgpt", json!({"accountId":id}), cx),
                    cx,
                ));
            }
            actions = actions.child(self.panel_button(
                "ai-usage",
                "Usage",
                false,
                false,
                |s, _, cx| s.invoke("open_chatgpt_usage", json!({}), cx),
                cx,
            ));
        }
        content = content.child(actions);
        let show_storage = if uses_chatgpt {
            !connected || pending_sign_in
        } else {
            credential["configured"] != true || replacing
        };
        if show_storage {
            let keep_choices = [
                ("system", "Save securely on this device"),
                ("session", "Current session only"),
            ];
            let current_val = if uses_chatgpt {
                chatgpt_storage.as_str()
            } else {
                storage.as_str()
            };
            let active_keep = keep_choices.iter().position(|(v, _)| *v == current_val).unwrap_or(0);
            let (keep_handles, keep_disabled) = self.roving_handles(
                if uses_chatgpt { "ai-keep-chatgpt" } else { "ai-keep-key" },
                &["system", "session"],
                active_keep,
                &[false, false],
                cx,
            );
            let mut keeps = crate::ui::segmented_track(cx).w_full();
            for (idx, (value, label)) in keep_choices.into_iter().enumerate() {
                let current = if uses_chatgpt {
                    chatgpt_storage.clone()
                } else {
                    storage.clone()
                };
                let chatgpt = uses_chatgpt;
                let btn = crate::ui::segmented_button(
                    SharedString::from(format!("ai-keep-{value}")),
                    label,
                    current == value,
                    crate::theme::CONTROL_SM,
                    cx,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    let key = if chatgpt {
                        "ai-chatgpt-storage"
                    } else {
                        "ai-key-storage"
                    };
                    s.cache.insert(key.into(), json!(value));
                    cx.notify();
                }));
                keeps = keeps.child(Self::attach_roving_keys(
                    btn,
                    idx,
                    keep_handles.clone(),
                    keep_disabled.clone(),
                    move |s, target, _, cx| {
                        let key = if chatgpt {
                            "ai-chatgpt-storage"
                        } else {
                            "ai-key-storage"
                        };
                        s.cache.insert(key.into(), json!(keep_choices[target].0));
                        cx.notify();
                    },
                    cx,
                ));
            }
            content = content.child(keeps);
        }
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
                            .text_color(t.muted),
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
        } else {
            if let Some(error) = credential["vaultError"].as_str() {
                content = content.child(
                    selectable_text("ai-credential-error", error, window, cx)
                        .text_color(crate::theme::tokens(cx).danger),
                );
            }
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
        let selected_image_model = self
            .cache
            .get("ai-image-model")
            .and_then(Value::as_str)
            .or_else(|| ai["settings"]["imageModel"].as_str())
            .is_some_and(|model| !model.trim().is_empty());
        let saved = ai["settings"]["imageGeneration"] == true;
        let images = self
            .cache
            .get("ai-image-draft")
            .and_then(Value::as_bool)
            .unwrap_or(saved);
        let checking = ai["imageAccessChecking"] == true
            || ai["chatgpt"]["signIn"]["status"] == "awaitingBrowser";
        let caps = ai_provider(ai, provider);
        let connected = ai_connected(ai, uses_chatgpt);
        let usable = ai["readiness"]["imagesUsable"] == true
            || (connected && selected_image_model);
        let status = if checking {
            "Checking…"
        } else if !connected {
            "Not connected"
        } else if selected_image_model || ai["imageAccess"]["available"] == "yes" {
            "Available"
        } else if caps["capabilities"]["imageGeneration"] != true
            || ai["imageAccess"]["available"] == "no"
        {
            "Not available"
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
        let t = crate::theme::tokens(cx);
        let advanced = self.cache.get("ai-advanced") == Some(&json!(true));
        content = content.child(
            div()
                .id("ai-advanced-toggle")
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .py(px(crate::theme::SPACE_1))
                .cursor_pointer()
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_MEDIUM)
                .text_color(t.muted)
                .hover(move |d| d.text_color(t.text))
                .child(crate::icons::icon(
                    if advanced {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    t.muted,
                ))
                .child("Advanced")
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.cache.insert("ai-advanced".into(), json!(!advanced));
                    cx.notify();
                })),
        );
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
        content
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(crate::theme::tokens(cx).muted)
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
        if let Some(image_model) = self.cache.get("ai-image-model").and_then(Value::as_str)
            && image_model.trim() != settings["imageModel"].as_str().unwrap_or_default()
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
        let model = self.fields.value("ai-model", cx);
        if !model.is_empty() {
            settings["model"] = json!(model);
        }
        if let Some(image_model) = self.cache.get("ai-image-model").and_then(Value::as_str) {
            let trimmed = image_model.trim();
            settings["imageModel"] = if trimmed.is_empty() {
                Value::Null
            } else {
                json!(trimmed)
            };
        }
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
        let values = vec![
            ("ai-model".to_owned(), model),
            (
                "ai-max-tokens".to_owned(),
                settings["maxOutputTokens"].to_string(),
            ),
            (
                "ai-endpoint".to_owned(),
                settings["endpoint"].as_str().unwrap_or_default().to_owned(),
            ),
        ];
        for (key, value) in values {
            if !self.fields.contains(&key) {
                continue;
            }
            let input = self.fields.state(&key, "", FieldMode::Single, window, cx);
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.fields.reset("ai-model-picker");
        self.fields.reset("ai-image-model-picker");
        for key in [
            "ai-dirty",
            "ai-image-draft",
            "ai-image-model",
            "ai-reasoning-value",
        ] {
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
        let img_keep_choices = [("system", "Secure storage"), ("session", "This session")];
        let active_img_keep = img_keep_choices.iter().position(|(v, _)| storage == *v).unwrap_or(0);
        let (img_handles, img_disabled) = self.roving_handles(
            "ai-image-keep",
            &["system", "session"],
            active_img_keep,
            &[false, false],
            cx,
        );
        let mut keeps = crate::ui::segmented_track(cx).w_full();
        for (idx, (value, label)) in img_keep_choices.into_iter().enumerate() {
            let btn = crate::ui::segmented_button(
                SharedString::from(format!("ai-image-keep-{value}")),
                label,
                storage == value,
                crate::theme::CONTROL_SM,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.cache.insert("ai-image-key-storage".into(), json!(value));
                cx.notify();
            }));
            keeps = keeps.child(Self::attach_roving_keys(
                btn,
                idx,
                img_handles.clone(),
                img_disabled.clone(),
                move |s, target, _, cx| {
                    s.cache
                        .insert("ai-image-key-storage".into(), json!(img_keep_choices[target].0));
                    cx.notify();
                },
                cx,
            ));
        }
        features = features.child(keeps);
        let image_key_empty = self.fields.value("image-key", cx).trim().is_empty();
        let setting_key = self.command_in_flight("set_ai_key");
        let row = div().flex().flex_wrap().gap_2().child(self.panel_button(
            "ai-connect-image-key",
            "Connect image key",
            false,
            image_key_empty || setting_key,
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
    use super::{preferred_reasoning, provider_choice_options};
    use serde_json::json;

    #[test]
    fn provider_dropdown_labels_openai_and_places_chatgpt_last() {
        let providers = vec![
            json!({"id": "openai", "name": "OpenAI", "signInSupported": true}),
            json!({"id": "anthropic", "name": "Anthropic", "signInSupported": false}),
            json!({"id": "google", "name": "Google", "signInSupported": false}),
            json!({"id": "local", "name": "Local", "signInSupported": false}),
        ];
        let options = provider_choice_options(&providers);
        assert_eq!(options.len(), 5);
        assert_eq!(options[0].label, "OpenAI");
        assert_eq!(options[0].value, "openai");
        assert_eq!(options.last().unwrap().label, "ChatGPT plan");
        assert_eq!(options.last().unwrap().value, "openai-chatgpt");
        assert!(options.iter().all(|opt| opt.label != "API key"));
    }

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
