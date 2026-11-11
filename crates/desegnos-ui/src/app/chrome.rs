use super::*;

impl AppView {
    pub(super) fn choosing_file(&self) -> bool {
        fn picker(name: &str) -> bool {
            matches!(
                name,
                "open_project"
                    | "save_project_copy"
                    | "pick_project_save_path"
                    | "pick_export_destination"
                    | "pick_website_import_source"
                    | "pick_project_location"
            )
        }
        self.pending.iter().any(|p| {
            picker(&p.command) || p.command == "save_project_checked" && p.args["saveAs"] == true
        }) || self.native_queue.iter().any(|(name, args, _)| {
            picker(name) || name == "save_project_checked" && args["saveAs"] == true
        })
    }
    pub(super) fn show_panel(&mut self, panel: &'static str, cx: &mut Context<Self>) {
        self.panel = Some(panel);
        match panel {
            "history" => self.invoke("get_project_history", json!({}), cx),
            "ai" => self.invoke("get_ai_settings", json!({"refreshModels":false}), cx),
            "settings" => {
                self.invoke("get_app_settings", json!({}), cx);
                self.invoke("get_project_location", json!({}), cx);
            }
            "generation" => {
                self.invoke(
                    "get_generation",
                    json!({"projectId":self.session.project().id}),
                    cx,
                );
                self.invoke(
                    "list_generations",
                    json!({"projectId":self.session.project().id}),
                    cx,
                );
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.invoke("__close_project", json!({"projectId":id}), cx);
    }

    pub(super) fn prepare_generation(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        let elements = self
            .selection()
            .iter()
            .map(|h| h.element.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        self.invoke("prepare_generation",json!({"projectId":project.id,"revision":project.revision,"elementIds":if elements.is_empty(){None}else{Some(elements)}}),cx);
    }

    pub(super) fn prepare_export(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        let destination = self
            .cache
            .get("export-path")
            .cloned()
            .unwrap_or(Value::Null);
        self.invoke("prepare_export", json!({"projectId":project.id,"revision":project.revision,"preview":false,"destination":destination}), cx);
    }

    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let mut tabs = div()
            .h(px(40.))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .child(self.button(
                "home",
                "desegnos",
                |s, _, cx| {
                    s.flush_properties(cx);
                    s.hold_pan = false;
                    s.hold_zoom = false;
                    s.cache.remove("playing-preview");
                    s.play = None;
                    s.home = true;
                    s.web = None;
                    s.preview_url = None;
                    cx.notify();
                },
                cx,
            ));
        for tab in self.workspace["openProjects"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let id = tab["id"].as_str().unwrap_or_default().to_owned();
            let switch = id.clone();
            let label = format!(
                "{}{}",
                tab["name"].as_str().unwrap_or("Untitled"),
                if tab["dirty"] == true { " •" } else { "" }
            );
            tabs = tabs.child(
                div()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .bg(chrome_color(
                        if tab["active"] == true {
                            0xe9e9e9
                        } else {
                            0xffffff
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("tab-{id}"),
                        &label,
                        move |s, _, cx| {
                            s.flush_properties(cx);
                            s.home = false;
                            s.invoke("switch_project", json!({"projectId":switch}), cx);
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("close-tab-{id}"),
                        "×",
                        move |s, _, cx| s.close_tab(id.clone(), cx),
                        cx,
                    )),
            );
        }
        tabs = tabs.child(self.button(
            "add-project",
            "+",
            |s, _, cx| {
                s.home = true;
                cx.notify();
            },
            cx,
        ));
        let commands = div()
            .h(px(44.))
            .flex()
            .items_center()
            .px_2()
            .gap_1()
            .child(self.button("menu", "Menu", |s, _, cx| s.show_panel("menu", cx), cx))
            .child(self.button("save", "Save", |s, _, cx| s.save(cx), cx))
            .child(self.button(
                "undo",
                "Undo",
                |s, _, cx| s.invoke("undo_project", json!({}), cx),
                cx,
            ))
            .child(self.button(
                "redo",
                "Redo",
                |s, _, cx| s.invoke("redo_project", json!({}), cx),
                cx,
            ))
            .child(self.button(
                "history",
                "History",
                |s, _, cx| s.show_panel("history", cx),
                cx,
            ))
            .child(div().flex_1())
            .child(self.button("ai-settings", "AI", |s, _, cx| s.show_panel("ai", cx), cx))
            .child(self.button(
                "generation",
                "Generate",
                |s, _, cx| s.prepare_generation(cx),
                cx,
            ))
            .child(self.button(
                "export",
                "Export",
                |s, _, cx| s.show_panel("export", cx),
                cx,
            ))
            .child(self.button(
                "play",
                if self.play.is_some() || self.cache.contains_key("playing-preview") {
                    "Stop"
                } else {
                    "Play"
                },
                |s, w, cx| s.toggle_play(w, cx),
                cx,
            ))
            .child(self.button(
                "preview",
                if self.preview_url.is_some() {
                    "Close preview"
                } else {
                    "Preview"
                },
                |s, w, cx| s.preview(w, cx),
                cx,
            ));
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(TOP as f32))
            .bg(chrome_color(0xffffff, cx))
            .border_b_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .flex()
            .flex_col()
            .child(tabs)
            .child(commands)
    }

    pub(super) fn menu_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        content = content
            .child(self.button(
                "menu-new",
                "New project",
                |s, _, cx| {
                    s.flush_properties(cx);
                    s.web = None;
                    s.preview_url = None;
                    s.play = None;
                    s.hold_pan = false;
                    s.hold_zoom = false;
                    s.cache.remove("playing-preview");
                    s.panel = None;
                    s.home = true;
                    cx.notify();
                },
                cx,
            ))
            .child(self.button(
                "menu-open",
                "Open project…",
                |s, w, cx| {
                    s.panel = None;
                    s.open(w, cx);
                },
                cx,
            ));
        if self.workspace["project"].is_object() {
            content = content
                .child(self.button(
                    "menu-save",
                    "Save",
                    |s, _, cx| {
                        s.panel = None;
                        s.save(cx);
                    },
                    cx,
                ))
                .child(self.button(
                    "menu-save-as",
                    "Save as…",
                    |s, _, cx| {
                        s.panel = None;
                        s.save_as(cx);
                    },
                    cx,
                ))
                .child(self.button(
                    "menu-copy",
                    "Save a copy…",
                    |s, _, cx| {
                        s.flush_properties(cx);
                        s.panel = None;
                        s.invoke("save_project_copy", json!({}), cx);
                    },
                    cx,
                ))
                .child(self.button(
                    "menu-close",
                    "Close project",
                    |s, _, cx| {
                        s.panel = None;
                        s.close_tab(s.session.project().id.to_string(), cx);
                    },
                    cx,
                ))
                .child(self.button(
                    "menu-import",
                    "Import context…",
                    |s, _, cx| s.show_panel("import", cx),
                    cx,
                ))
                .child(self.button(
                    "menu-edit",
                    "Edit and arrange",
                    |s, _, cx| s.show_panel("edit", cx),
                    cx,
                ))
                .child(self.button(
                    "menu-fit",
                    "Fit all boundaries",
                    |s, w, cx| {
                        s.fit(w);
                        s.panel = None;
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.button(
                    "menu-history",
                    "Version history",
                    |s, _, cx| s.show_panel("history", cx),
                    cx,
                ))
                .child(self.button(
                    "menu-generation",
                    "Generation history",
                    |s, _, cx| s.show_panel("generation", cx),
                    cx,
                ));
        }
        content
            .child(self.button(
                "menu-settings",
                "Settings",
                |s, _, cx| s.show_panel("settings", cx),
                cx,
            ))
            .child(self.button(
                "menu-ai",
                "AI settings",
                |s, _, cx| s.show_panel("ai", cx),
                cx,
            ))
            .child(self.button(
                "menu-updates",
                "Check for updates",
                |s, _, cx| {
                    s.invoke("check_for_updates", json!({}), cx);
                    s.show_panel("updates", cx);
                },
                cx,
            ))
            .child(self.button(
                "menu-help",
                "Keyboard shortcuts",
                |s, _, cx| s.show_panel("help", cx),
                cx,
            ))
    }
}
