use super::*;
const EXTRACTOR: &str = include_str!("../../assets/website-extractor.js");
fn script_json(value: &Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

impl AppView {
    /// A website read is in flight, from the address or a picked source.
    pub(super) fn reading_website(&self) -> bool {
        self.pending.iter().any(|p| {
            matches!(
                p.command.as_str(),
                "prepare_website_import_url" | "pick_website_import_source"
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
            // The Read button follows the address, as React's does.
            cx.subscribe_in(&address, window, |_, _, event, _, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let reading = self.reading_website();
        content = content
            .child(self.fields.surface_input(
                "import-url",
                "Website address",
                "",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "read-website",
                if reading { "Reading…" } else { "Read" },
                |s, _, cx| {
                    let url = s.fields.value("import-url", cx);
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
            content = content.child(self.button(
                &format!("import-{kind}"),
                label,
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
        let mut chosen = 0;
        for page in source["pages"].as_array().cloned().unwrap_or_default() {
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
        content = content
            .child(self.button(
                "render-import",
                &if chosen == 1 {
                    "Import page".to_owned()
                } else {
                    format!("Import {chosen} pages")
                },
                |s, _, cx| s.start_website_capture(cx),
                cx,
            ))
            .child(self.button(
                "cancel-import",
                "Stop import",
                |s, _, cx| {
                    s.import_web = None;
                    s.import_html = None;
                    s.cache.remove("import-token");
                    s.clear_import_progress();
                    s.invoke("cancel_website_import", json!({}), cx);
                },
                cx,
            ));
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
            let id = source_id.clone();
            content = content.child(self.button(
                "identity-pick",
                "Check selection",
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
                content = content.child(self.button(
                    "analyze-brand",
                    "Analyze selected files with AI",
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
            content = content.child(analysis["message"].as_str().unwrap_or_default().to_owned());
            if analysis["candidate"].is_object() {
                let candidate = &analysis["candidate"];
                content =
                    content.child(candidate["summary"].as_str().unwrap_or_default().to_owned());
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
            } else {
                content = content.child(self.button(
                    "cancel-analysis",
                    "Stop analysis",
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
        if self.import_web.is_some() || self.import_html.is_some() {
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
        let config = script_json(&json!({"token":token,"source":source,"pages":pages}));
        self.import_html = Some(format!(
            r#"<!doctype html><style>body{{margin:0}}iframe{{border:0}}</style><script>
const config={config};const post=(event,payload={{}})=>window.ipc.postMessage(JSON.stringify({{event,token:config.token,...payload}}));
async function capture(page,width){{return new Promise((resolve,reject)=>{{const id=Array.from(crypto.getRandomValues(new Uint8Array(16)),b=>b.toString(16).padStart(2,'0')).join(''),frame=document.createElement('iframe');frame.width=width;frame.height=width>=700?900:844;frame.sandbox='allow-scripts allow-same-origin';let timer=setTimeout(()=>done('That page took too long to render.'),32000);
function done(error,value){{clearTimeout(timer);removeEventListener('message',message);frame.remove();error?reject(Error(error)):resolve(value);}}
function message(e){{if(e.source!==frame.contentWindow||e.origin!==new URL(config.source.extractorUrl).origin||e.data?.id!==id)return;if(e.data.type==='desegnos-extract'){{let c=e.data.capture;c.site=config.source.name;c.route=page.route;c.scripts=c.scripts.map(s=>({{...s,src:s.src?.startsWith(config.source.baseUrl)?s.src.slice(config.source.baseUrl.length):s.src}}));done(null,c);}}else if(e.data.type==='desegnos-extract-error')done(e.data.message);}}
addEventListener('message',message);frame.src=config.source.extractorUrl+'?id='+encodeURIComponent(id)+'&url='+encodeURIComponent(page.url)+'&width='+width;document.body.append(frame);}});}}
addEventListener('DOMContentLoaded',async()=>{{let captures=[],warnings=[];for(let i=0;i<config.pages.length;i++){{const page=config.pages[i];post('import-progress',{{message:'Rendering '+(page.title||page.route)+' ('+(i+1)+'/'+config.pages.length+')'}});for(const width of [1440,390]){{try{{captures.push(await capture(page,width));}}catch(error){{warnings.push(page.route+': '+error.message);}}}}}}post('import-captured',{{captures,warnings}});}});
</script>"#
        ));
        cx.notify();
    }
    pub(super) fn clear_import_progress(&mut self) {
        self.cache.remove("import-progress");
    }
    pub(super) fn open_import_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(html) = self.import_html.take() else {
            return;
        };
        let messages = self.messages.clone();
        // The import renders in the background: an invisible GTK widget on Wayland, and the
        // existing hidden embedded child on X11 and the other platforms.
        let host = browser::BrowserHost::background();
        let builder = wry::WebViewBuilder::new()
            .with_html(html)
            .with_bounds(wry::Rect {
                position: wry::dpi::LogicalPosition::new(0., 0.).into(),
                size: wry::dpi::LogicalSize::new(1., 1.).into(),
            })
            .with_ipc_handler(move |r| {
                if let Ok(value) = serde_json::from_str(r.body()) {
                    messages.borrow_mut().push(value);
                }
            });
        let built = if host.is_gtk() {
            host.build(builder)
        } else {
            builder
                .build_as_child(window)
                .map(browser::BrowserView::embedded)
        };
        match built {
            Ok(web) => {
                let _ = web.set_visible(false);
                self.import_web = Some(web);
            }
            Err(e) => {
                self.error = Some(format!("The website renderer couldn't open: {e}"));
                cx.notify();
            }
        }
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
            self.web = None;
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
            self.import_web = None;
            self.cache.remove("import-token");
            self.clear_import_progress();
            if self.cache.get("import-project") != Some(&json!(self.session.project().id)) {
                self.error = Some(
                    "The active project changed. Import those pages again in the intended project."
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
