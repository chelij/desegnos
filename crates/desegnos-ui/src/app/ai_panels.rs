use super::*;

impl AppView {
    pub(super) fn ai_accounts(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let sign_in = ai["providers"].as_array().is_some_and(|providers| {
            providers
                .iter()
                .any(|p| p["id"] == ai["provider"] && p["signInSupported"] == true)
        });
        content = content.child(div().font_weight(FontWeight::BOLD).child("Connection"));
        for (method, label) in [("apiKey", "API key"), ("chatgpt", "ChatGPT")] {
            if method == "chatgpt" && !sign_in {
                continue;
            }
            content = content.child(self.button(
                &format!("auth-{method}"),
                &format!(
                    "{}{}",
                    label,
                    if ai["authentication"] == method {
                        " ✓"
                    } else {
                        ""
                    }
                ),
                move |s, _, cx| {
                    s.invoke(
                        "set_ai_authentication",
                        json!({"authentication":method}),
                        cx,
                    )
                },
                cx,
            ));
        }
        if sign_in {
            for account in ai["chatgpt"]["accounts"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                let id = account["id"].clone();
                let active = ai["chatgpt"]["activeAccountId"] == id;
                content = content.child(self.button(
                    &format!("account-{id}"),
                    &format!(
                        "{}{}",
                        account["label"].as_str().unwrap_or("ChatGPT account"),
                        if active { " ✓" } else { "" }
                    ),
                    move |s, _, cx| s.invoke("select_chatgpt_account", json!({"accountId":id}), cx),
                    cx,
                ));
                if account["storageRepairRequired"] == true {
                    let id = account["id"].clone();
                    content = content.child(self.button(
                        &format!("repair-account-{id}"),
                        "Retry secure storage",
                        move |s, _, cx| {
                            s.invoke("retry_chatgpt_secure_storage", json!({"accountId":id}), cx)
                        },
                        cx,
                    ));
                }
                let id = account["id"].clone();
                content = content.child(self.button(
                    &format!("signout-{id}"),
                    "Sign out",
                    move |s, _, cx| s.invoke("sign_out_chatgpt", json!({"accountId":id}), cx),
                    cx,
                ));
            }
            if ai["chatgpt"]["signIn"]["status"] == "awaitingBrowser" {
                content = content
                    .child(
                        ai["chatgpt"]["signIn"]["message"]
                            .as_str()
                            .unwrap_or("Complete sign-in in your browser.")
                            .to_owned(),
                    )
                    .child(self.button(
                        "cancel-chatgpt",
                        "Cancel sign-in",
                        |s, _, cx| s.invoke("cancel_chatgpt_sign_in", json!({}), cx),
                        cx,
                    ));
            } else {
                content = content.child(self.button(
                    "signin-chatgpt",
                    "Sign in to ChatGPT",
                    |s, _, cx| s.invoke("begin_chatgpt_sign_in", json!({"storage":"system"}), cx),
                    cx,
                ));
            }
            content = content.child(self.button(
                "chatgpt-usage",
                "Open ChatGPT usage",
                |s, _, cx| s.invoke("open_chatgpt_usage", json!({}), cx),
                cx,
            ));
        }
        for field in ["configurationError", "modelsError"] {
            if let Some(error) = ai[field].as_str() {
                content = content.child(
                    div()
                        .text_color(chrome_color(0x9a2424, cx))
                        .child(error.to_owned()),
                );
            }
        }
        content = content
            .child(self.button(
                "test-ai",
                "Check access",
                |s, _, cx| s.invoke("test_ai_access", json!({}), cx),
                cx,
            ))
            .child(self.button(
                "refresh-ai-models",
                "Refresh models",
                |s, _, cx| s.invoke("get_ai_settings", json!({"refreshModels":true}), cx),
                cx,
            ))
            .child(self.button(
                "remove-key",
                "Remove API key",
                |s, _, cx| s.invoke("remove_ai_key", json!({"image":false}), cx),
                cx,
            ));
        let credential = &ai["credential"];
        if credential["configured"] == true {
            content = content.child(format!(
                "Connected · {} · {}",
                credential["maskedIdentifier"].as_str().unwrap_or_default(),
                credential["storage"].as_str().unwrap_or_default()
            ));
        }
        if let Some(error) = credential["vaultError"].as_str() {
            content = content.child(error.to_owned()).child(self.button(
                "connect-key-session",
                "Use key for this session",
                |s, _, cx| {
                    let key = s.fields.value("ai-key", cx);
                    s.invoke("set_ai_key", json!({"key":key,"storage":"session"}), cx);
                    s.fields.reset("ai-key");
                },
                cx,
            ));
        }
        for (key, label, value) in [
            (
                "ai-max-tokens",
                "Maximum output tokens",
                ai["settings"]["maxOutputTokens"].to_string(),
            ),
            (
                "ai-reasoning",
                "Reasoning effort",
                ai["settings"]["reasoningEffort"]
                    .as_str()
                    .unwrap_or("medium")
                    .to_owned(),
            ),
        ] {
            content =
                content.child(
                    self.fields
                        .input(key, label, value, FieldMode::Single, window, cx),
                );
        }
        let image = ai["settings"]["imageGeneration"] == true;
        content = content.child(self.button(
            "toggle-image-generation",
            if image {
                "✓ Generate images"
            } else {
                "Generate images"
            },
            move |s, _, cx| {
                let mut settings = s
                    .cache
                    .get("ai")
                    .map(|v| v["settings"].clone())
                    .unwrap_or_default();
                settings["imageGeneration"] = json!(!image);
                s.invoke("save_ai_settings", json!({"settings":settings}), cx);
            },
            cx,
        ));
        content = content
            .child(self.fields.input(
                "image-key",
                "Image API key",
                "",
                FieldMode::Password,
                window,
                cx,
            ))
            .child(self.button(
                "connect-image-key",
                "Connect image key",
                |s, _, cx| {
                    let key = s.fields.value("image-key", cx);
                    s.invoke(
                        "set_ai_key",
                        json!({"image":true,"key":key,"storage":"system"}),
                        cx,
                    );
                    s.fields.reset("image-key");
                },
                cx,
            ))
            .child(self.button(
                "remove-image-key",
                "Remove image key",
                |s, _, cx| s.invoke("remove_ai_key", json!({"image":true}), cx),
                cx,
            ));
        content
    }

    pub(super) fn generation_panel(
        &mut self,
        mut content: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let job = self.cache.get("generation").cloned().unwrap_or_default();
        content = content.child(
            job["message"]
                .as_str()
                .unwrap_or("No generation has started.")
                .to_owned(),
        );
        if let Some(id) = job["jobId"].as_str() {
            let id = id.to_owned();
            content = content.child(format!(
                "{} · {} bytes received",
                job["status"].as_str().unwrap_or_default(),
                job["receivedBytes"].as_u64().unwrap_or(0)
            ));
            if job["status"] == "generating" {
                let id = id.clone();
                content = content.child(self.button(
                    "stop-generation",
                    "Stop",
                    move |s, _, cx| s.invoke("cancel_generation", json!({"jobId":id}), cx),
                    cx,
                ));
            }
            if matches!(
                job["status"].as_str(),
                Some("failed" | "unknown" | "cancelled" | "blocked")
            ) {
                let id = id.clone();
                content = content.child(self.button(
                    "retry-generation",
                    "Review retry",
                    move |s, _, cx| {
                        s.cache.insert("retry-generation".into(), json!(id));
                        s.modal = Some(Modal::GenerationReview);
                        cx.notify();
                    },
                    cx,
                ));
            }
            if job["status"] == "ready" {
                if let Some(summary) = job["candidate"]["summary"].as_str() {
                    content = content.child(summary.to_owned());
                }
                let key = format!("generation-decisions-{id}");
                let accepted = self
                    .cache
                    .entry(key.clone())
                    .or_insert_with(|| job["recommendedDecisionIndices"].clone())
                    .clone();
                for (index, proposal) in job["candidate"]["decisionProposals"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .enumerate()
                {
                    let selected = accepted
                        .as_array()
                        .is_some_and(|items| items.contains(&json!(index)));
                    let key = key.clone();
                    let label = format!(
                        "{}{}",
                        if selected { "✓ " } else { "" },
                        proposal["topic"].as_str().unwrap_or("Suggested rule")
                    );
                    content = content
                        .child(self.button(
                            &format!("generation-rule-{index}"),
                            &label,
                            move |s, _, cx| {
                                let mut items = s
                                    .cache
                                    .get(&key)
                                    .and_then(Value::as_array)
                                    .cloned()
                                    .unwrap_or_default();
                                if selected {
                                    items.retain(|v| v != &json!(index));
                                } else {
                                    items.push(json!(index));
                                }
                                s.cache.insert(key.clone(), json!(items));
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(proposal["value"].as_str().unwrap_or_default().to_owned())
                        .child(
                            proposal["rationale"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                        );
                }
                if let Some(error) = job["dossierError"].as_str() {
                    content = content.child(error.to_owned());
                }
                let id = id.clone();
                content = content.child(self.button(
                    "apply-generation",
                    "Apply design",
                    move |s, _, cx| {
                        s.invoke(
                            "apply_generation",
                            json!({"jobId":id,"acceptedDecisionIndices":s.cache.get(&format!("generation-decisions-{id}")).cloned().unwrap_or(json!([]))}),
                            cx,
                        )
                    },
                    cx,
                ));
            }
            if matches!(
                job["status"].as_str(),
                Some("ready" | "failed" | "unknown" | "cancelled" | "blocked")
            ) {
                let id = id.clone();
                content = content.child(self.button(
                    "discard-generation",
                    "Discard",
                    move |s, _, cx| s.invoke("discard_generation", json!({"jobId":id}), cx),
                    cx,
                ));
            }
            if let Some(usage) = job["usage"].as_object() {
                content = content.child(format!(
                    "Input: {} tokens · Output: {} tokens",
                    usage
                        .get("inputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    usage
                        .get("outputTokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                ));
            }
            content = content.child(self.button(
                "generation-details",
                "Details",
                |s, _, cx| {
                    let shown = s.cache.get("generation-details") == Some(&json!(true));
                    s.cache.insert("generation-details".into(), json!(!shown));
                    cx.notify();
                },
                cx,
            ));
            if self.cache.get("generation-details") == Some(&json!(true)) {
                if let Some(reply) = job["rawReply"].as_str() {
                    content = content.child(reply.to_owned());
                }
                for event in job["validationEvents"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    if let Some(message) = event["message"].as_str() {
                        content = content.child(message.to_owned());
                    }
                }
            }
        }
        content = content.child(
            div()
                .mt_3()
                .font_weight(FontWeight::BOLD)
                .child("Past generations"),
        );
        for generation in self
            .cache
            .get("list_generations")
            .and_then(|v| v["jobs"].as_array())
            .cloned()
            .unwrap_or_default()
        {
            let id = generation["jobId"].clone();
            let project = self.session.project().id;
            content = content.child(self.button(
                &format!("past-generation-{id}"),
                generation["summary"].as_str().unwrap_or("Generation"),
                move |s, _, cx| {
                    s.invoke(
                        "get_past_generation",
                        json!({"projectId":project,"jobId":id}),
                        cx,
                    )
                },
                cx,
            ));
        }
        content
    }
}
