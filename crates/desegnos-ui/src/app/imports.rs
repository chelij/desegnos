use super::*;
use super::panel_text::selectable_text;
const EXTRACTOR: &str = include_str!("../../assets/website-extractor.js");
fn script_json(value: &Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

impl AppView {
    pub(super) fn reading_website(&self) -> bool {
        self.pending.iter().any(|p| {
            matches!(
                p.command.as_str(),
                "prepare_website_import_url" | "pick_website_import_source"
            )
        })
    }

    pub(super) fn identity_analysis_active(&self) -> bool {
        self.cache.get("identity-analysis").is_some_and(|v| {
            matches!(
                v["status"].as_str(),
                Some("reading" | "analyzing" | "sending" | "generating")
            )
        })
    }
}

impl AppView {
    pub(super) fn import_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if !self.fields.contains("import-url") {
            let address = self
                .fields
                .state("import-url", "", FieldMode::Single, window, cx);
            cx.subscribe_in(&address, window, |_, _, event, _, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let reading = self.reading_website()
            || self.command_in_flight("prepare_website_import_url")
            || self.command_in_flight("pick_website_import_source");
        let capturing = self.import_worker.is_some()
            || self.import_html.is_some()
            || self.cache.contains_key("import-token");
        let url_empty = self.fields.value("import-url", cx).trim().is_empty();
        content = content
            .child(self.fields.surface_input(
                "import-url",
                "Website address",
                "",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.panel_button(
                "read-website",
                if reading { "Reading…" } else { "Read" },
                false,
                reading || capturing || url_empty,
                |s, _, cx| {
                    let url = s.fields.value("import-url", cx);
                    if url.trim().is_empty() {
                        return;
                    }
                    s.invoke(
                        "prepare_website_import_url",
                        json!({"url":url,"extractor":EXTRACTOR}),
                        cx,
                    );
                },
                cx,
            ));
        for (kind, label) in [
            ("folder", "Choose folder…"),
            ("zip", "Choose ZIP…"),
            ("file", "Choose HTML files…"),
        ] {
            content = content.child(self.panel_button(
                &format!("import-{kind}"),
                label,
                false,
                reading || capturing,
                move |s, _, cx| {
                    s.invoke(
                        "pick_website_import_source",
                        json!({"kind":kind,"extractor":EXTRACTOR}),
                        cx,
                    )
                },
                cx,
            ));
        }
        let source = self
            .cache
            .get("website-import")
            .cloned()
            .unwrap_or_default();
        if source.is_null() {
            return content;
        }
        content = content.child(
            div()
                .font_weight(FontWeight::BOLD)
                .child(source["name"].as_str().unwrap_or("Source").to_owned()),
        );
        let pages_list = source["pages"].as_array().cloned().unwrap_or_default();
        if pages_list.is_empty() {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child("No importable pages were found in this source."),
            );
        }
        let mut chosen = 0;
        for page in pages_list {
            let route = page["route"].as_str().unwrap_or_default().to_owned();
            let key = format!("import-page-{route}");
            let enabled = self.cache.get(&key) != Some(&json!(false));
            if enabled {
                chosen += 1;
            }
            content = content.child(
                crate::ui::check_row(
                    SharedString::from(format!("pick-{key}")),
                    page["title"].as_str().unwrap_or(&route).to_owned(),
                    enabled,
                    cx,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.cache.insert(key.clone(), json!(!enabled));
                    cx.notify();
                })),
            );
        }
        let capturing = self.import_worker.is_some()
            || self.import_html.is_some()
            || self.cache.contains_key("import-token");
        let import_label = if capturing {
            "Importing…".to_owned()
        } else if chosen == 1 {
            "Import page".to_owned()
        } else if chosen > 1 {
            format!("Import {chosen} pages")
        } else {
            "Import pages".to_owned()
        };
        let import_btn = crate::ui::primary_button("render-import", import_label, cx);
        let import_btn = if chosen == 0 || capturing {
            crate::ui::disabled(import_btn)
        } else {
            import_btn.on_click(cx.listener(|s, _, _, cx| s.start_website_capture(cx)))
        };
        content = content.child(import_btn);
        if capturing {
            content = content.child(self.button(
                "cancel-import",
                "Stop import",
                |s, _, cx| {
                    s.import_worker = None;
                    s.import_html = None;
                    s.cache.remove("import-token");
                    s.clear_import_progress();
                    s.invoke("cancel_website_import", json!({}), cx);
                },
                cx,
            ));
        }
        if let Some(message) = self.cache.get("import-progress").and_then(Value::as_str) {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(chrome_color(0x666666, cx))
                    .child(message.to_owned()),
            );
        }
        for warning in source["skipped"].as_array().cloned().unwrap_or_default() {
            if let Some(text) = warning.as_str() {
                content = content.child(text.to_owned());
            }
        }
        let identity = source["identitySource"].clone();
        if !identity.is_null() {
            let source_id = identity["id"].clone();
            content = content.child(
                div()
                    .mt(px(crate::theme::SPACE_6))
                    .child(crate::ui::h3("Brand and content", cx)),
            );
            for file in identity["files"].as_array().cloned().unwrap_or_default() {
                let id = file["id"].clone();
                let key = format!("identity-file-{id}");
                let selected = self.cache.get(&key) != Some(&json!(false));
                content = content.child(
                    crate::ui::check_row(
                        SharedString::from(key.clone()),
                        file["name"].as_str().unwrap_or("File").to_owned(),
                        selected,
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.insert(key.clone(), json!(!selected));
                        cx.notify();
                    })),
                );
            }
            let checking_identity = self.command_in_flight("prepare_identity_selection");
            let analyzing_identity =
                self.command_in_flight("analyze_identity") || self.identity_analysis_active();
            let canceling_identity = self.command_in_flight("cancel_identity_analysis");
            let importing_identity = self.command_in_flight("import_context");
            let identity_busy = checking_identity
                || analyzing_identity
                || canceling_identity
                || importing_identity;
            let id = source_id.clone();
            content = content.child(self.panel_button(
                "identity-pick",
                if checking_identity { "Checking…" } else { "Check selection" },
                false,
                identity_busy,
                move |s, _, cx| {
                    let files = s
                        .cache
                        .get("website-import")
                        .and_then(|v| v["identitySource"]["files"].as_array())
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .filter(|f| {
                            s.cache.get(&format!("identity-file-{}", f["id"]))
                                != Some(&json!(false))
                        })
                        .map(|f| f["id"].clone())
                        .collect::<Vec<_>>();
                    s.invoke(
                        "prepare_identity_selection",
                        json!({"sourceId":id,"fileIds":files}),
                        cx,
                    );
                },
                cx,
            ));
            let selection = self
                .cache
                .get("identity-selection")
                .cloned()
                .unwrap_or_default();
            if let Some(message) = selection["message"].as_str() {
                content = content.child(message.to_owned());
            }
            if selection["fits"] == true {
                content = content.child(self.panel_button(
                    "analyze-brand",
                    if analyzing_identity {
                        "Analyzing…"
                    } else {
                        "Analyze selected files with AI"
                    },
                    false,
                    identity_busy,
                    move |s, _, cx| {
                        let files = s
                            .cache
                            .get("identity-selection")
                            .map(|v| v["fileIds"].clone())
                            .unwrap_or_default();
                        s.invoke(
                            "analyze_identity",
                            json!({"sourceId":source_id,"fileIds":files}),
                            cx,
                        );
                    },
                    cx,
                ));
            }
        }
        let analysis = self
            .cache
            .get("identity-analysis")
            .cloned()
            .unwrap_or_default();
        if !analysis.is_null() {
            if let Some(message) = analysis["message"].as_str().filter(|text| !text.is_empty()) {
                content = content.child(selectable_text("import-ai-message", message, window, cx));
            }
            if analysis["candidate"].is_object() {
                let candidate = &analysis["candidate"];
                if let Some(summary) = candidate["summary"].as_str().filter(|text| !text.is_empty()) {
                    content = content.child(selectable_text("import-ai-summary", summary, window, cx));
                }
                for (index, finding) in candidate["findings"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                {
                    let key = format!("finding-{index}");
                    let enabled = self.cache.get(&key) != Some(&json!(false));
                    content = content.child(
                        crate::ui::check_row(
                            SharedString::from(key.clone()),
                            finding["value"]
                                .as_str()
                                .or_else(|| finding["text"].as_str())
                                .unwrap_or("Brand finding")
                                .to_owned(),
                            enabled,
                            cx,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cache.insert(key.clone(), json!(!enabled));
                            cx.notify();
                        })),
                    );
                }
                content = self.identity_review(content, &analysis, cx);
            } else if self.identity_analysis_active() {
                let canceling_identity = self.command_in_flight("cancel_identity_analysis");
                content = content.child(self.panel_button(
                    "cancel-analysis",
                    if canceling_identity {
                        "Stopping…"
                    } else {
                        "Stop analysis"
                    },
                    false,
                    canceling_identity,
                    |s, _, cx| {
                        let id = s
                            .cache
                            .get("identity-analysis")
                            .map(|v| v["jobId"].clone())
                            .unwrap_or_default();
                        s.invoke("cancel_identity_analysis", json!({"jobId":id}), cx)
                    },
                    cx,
                ));
            }
        }
        content
    }
    fn start_website_capture(&mut self, cx: &mut Context<Self>) {
        if self.import_worker.is_some() || self.import_html.is_some() {
            return;
        }
        self.clear_import_progress();
        let source = self
            .cache
            .get("website-import")
            .cloned()
            .unwrap_or_default();
        let pages = source["pages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| {
                self.cache.get(&format!(
                    "import-page-{}",
                    p["route"].as_str().unwrap_or_default()
                )) != Some(&json!(false))
            })
            .take(desegnos_core::limits::MAX_IMPORT_PAGES)
            .collect::<Vec<_>>();
        if pages.is_empty() {
            self.error = Some("Select at least one page to import.".into());
            cx.notify();
            return;
        }
        let token = Uuid::new_v4().to_string();
        self.cache.insert("import-token".into(), json!(token));
        self.cache
            .insert("import-project".into(), json!(self.session.project().id));
        self.cache.insert(
            "import-session".into(),
            self.workspace["history"]["sessionId"].clone(),
        );
        let Some(site_base) = source["extractorUrl"].as_str().and_then(|raw| {
            preview_cef::loopback_origin(raw)?;
            let without_query = raw.split(['?', '#']).next()?;
            let slash = without_query.rfind('/')?;
            Some(without_query[..=slash].to_owned())
        }) else {
            self.error = Some("The website import server address is invalid.".into());
            cx.notify();
            return;
        };
        let config = script_json(&json!({"token":token,"source":source,"pages":pages}));
        self.import_html = Some((site_base, config));
        cx.notify();
    }
    pub(super) fn clear_import_progress(&mut self) {
        self.cache.remove("import-progress");
    }
    pub(super) fn open_import_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((origin, config)) = self.import_html.take() else {
            return;
        };
        let Some(binary) = canvas_worker::executable() else {
            self.error = Some("The bundled CEF website renderer was not found.".into());
            cx.notify();
            return;
        };
        let viewport = canvas_worker::Viewport {
            width: 1440,
            height: 900,
            dpr: 1.0,
        };
        let (worker, inbox) =
            match canvas_worker::Worker::start_preview(binary, viewport, false, true, &origin, "") {
                Ok(pair) => pair,
                Err(e) => {
                    self.error = Some(format!("The website renderer couldn't open: {e}"));
                    cx.notify();
                    return;
                }
            };
        let host_url = format!("{origin}__desegnos_import.html");
        worker.send(json!({
            "cmd": "load",
            "url": host_url,
            "width": 1440,
            "height": 900,
            "scale": 1.0,
        }));
        let session = Uuid::new_v4();
        self.import_worker = Some((session, worker));
        let mut started = false;
        cx.spawn_in(window, async move |entity, cx| {
            while let Some((events, _paint)) = inbox.next().await {
                let keep = entity
                    .update_in(cx, |app, _, cx| {
                        if !app
                            .import_worker
                            .as_ref()
                            .is_some_and(|(id, _)| *id == session)
                        {
                            return false;
                        }
                        for event in events {
                            match event {
                                canvas_worker::Event::Ipc(body) => {
                                    if let Ok(value) = serde_json::from_str::<Value>(&body) {
                                        if value["event"] == "import-host-ready" && !started {
                                            started = true;
                                            if let Some((_, w)) = &app.import_worker {
                                                w.script(format!("window.startImport({config})"));
                                            }
                                            continue;
                                        }
                                        app.browser_message(value, cx);
                                    }
                                }
                                canvas_worker::Event::Error(err) => {
                                    app.import_worker = None;
                                    app.clear_import_progress();
                                    app.error = Some(format!("Website import failed: {err}"));
                                    cx.notify();
                                    return false;
                                }
                                canvas_worker::Event::Ready => {}
                            }
                        }
                        app.import_worker
                            .as_ref()
                            .is_some_and(|(id, _)| *id == session)
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }
    pub(super) fn browser_message(&mut self, row: Value, cx: &mut Context<Self>) {
        if row["event"] == "preview-link"
            && self.cache.get("preview-token") == row.get("token")
            && let Some(url) = row["url"].as_str().filter(|u| u.len() <= 2048)
        {
            self.modal = Some(Modal::Confirm {
                title: format!("Open {url} in your browser?"),
                command: "open_preview_link".into(),
                args: json!({"url":url}),
            });
            cx.notify();
            return;
        }
        if row["event"] == "preview-ready" && self.cache.get("preview-token") == row.get("token") {
            self.preview_wait = None;
            self.preview_failed = false;
            cx.notify();
            return;
        }
        if row["event"] == "preview-escape" && self.cache.get("preview-token") == row.get("token") {
            self.cache.remove("playing-preview");
            self.close_preview_cef();
            self.preview_url = None;
            self.invoke("close_preview", json!({}), cx);
            return;
        }
        if self.cache.get("import-token") != row.get("token") {
            return;
        }
        if row["event"] == "import-progress" {
            self.cache
                .insert("import-progress".into(), row["message"].clone());
            cx.notify();
        }
        if row["event"] == "import-captured" {
            self.import_worker = None;
            self.cache.remove("import-token");
            self.clear_import_progress();
            if self.cache.get("import-project") != Some(&json!(self.session.project().id))
                || self.cache.get("import-session")
                    != Some(&self.workspace["history"]["sessionId"])
            {
                self.invoke("cancel_website_import", json!({}), cx);
                self.error = Some(
                    "The active project or alternative changed. Import those pages again in the intended project."
                        .into(),
                );
                cx.notify();
                return;
            }
            self.cache
                .insert("import-warnings".into(), row["warnings"].clone());
            self.invoke(
                "import_website_pages",
                json!({"captures":row["captures"]}),
                cx,
            );
        }
    }
}
