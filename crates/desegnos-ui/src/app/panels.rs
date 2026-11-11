use super::*;
impl AppView {
    pub(super) fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(chrome_color(0xf5f5f5, cx))
            .text_color(chrome_color(0x1e1e1e, cx))
            .text_size(px(13.))
            .font_family("Liberation Sans")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up));
        body = body.child(self.render_header(cx));
        body = body.child(div().h(px(TOP as f32)).flex_none());
        let mut content = div()
            .id("home-content")
            .flex_1()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::BOLD)
                    .child("New project"),
            );
        let mut templates = div().flex().gap_4();
        for (template, label) in [
            (CanvasTemplate::Website, "Website"),
            (CanvasTemplate::AppScreen, "App screen"),
            (CanvasTemplate::SlideDeck, "Slide deck"),
            (CanvasTemplate::SocialImage, "Social image"),
        ] {
            templates = templates.child(
                div()
                    .id(SharedString::from(format!("new-{label}")))
                    .w(px(190.))
                    .h(px(126.))
                    .p_4()
                    .bg(chrome_color(0xffffff, cx))
                    .border_1()
                    .border_color(chrome_color(0xd4d4d4, cx))
                    .rounded_md()
                    .flex()
                    .items_end()
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(0x0d99ff)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| s.new_project(template, cx))),
            );
        }
        content = content.child(templates).child(self.button(
            "new-blank",
            "Blank canvas",
            |s, _, cx| s.new_project(CanvasTemplate::Blank, cx),
            cx,
        ));
        let recoveries = self.workspace["recoveries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for recovery in recoveries {
            let id = recovery["projectId"].clone();
            let discard_id = id.clone();
            let name = recovery["name"].as_str().unwrap_or("Untitled").to_owned();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(format!("Recover {name}"))
                    .child(self.button(
                        &format!("dismiss-recovery-{discard_id}"),
                        "Discard",
                        move |s, _, cx| {
                            s.modal = Some(Modal::Confirm {
                                title: "Discard this recovered draft?".into(),
                                command: "dismiss_recovery".into(),
                                args: json!({"projectId":discard_id}),
                            });
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("recover-{id}"),
                        "Recover",
                        move |s, _, cx| s.invoke("recover_project", json!({"projectId":id}), cx),
                        cx,
                    )),
            );
        }
        content = content.child(
            div()
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .child("Recent projects"),
        );
        let recent = self
            .cache
            .get("get_recent_projects")
            .and_then(|v| v["projects"].as_array())
            .cloned()
            .unwrap_or_default();
        for project in recent {
            let path = project["path"].clone();
            let title = project["name"].as_str().unwrap_or("Untitled").to_owned();
            let pinned = project["pinned"].as_bool().unwrap_or(false);
            let pinpath = path.clone();
            let forget_path = path.clone();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.button(
                        &format!("recent-{path}"),
                        &title,
                        move |s, _, cx| s.invoke("open_recent_project", json!({"path":path}), cx),
                        cx,
                    ))
                    .child(self.button(
                        &format!("forget-{forget_path}"),
                        "Forget",
                        move |s, _, cx| {
                            s.invoke("forget_recent_project", json!({"path":forget_path}), cx)
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("pin-{pinpath}"),
                        if pinned { "Unpin" } else { "Pin" },
                        move |s, _, cx| {
                            s.invoke(
                                "set_recent_project_pin",
                                json!({"path":pinpath,"pinned":!pinned}),
                                cx,
                            )
                        },
                        cx,
                    )),
            );
        }
        body = body.child(content);
        self.render_overlay(body, window, cx)
    }
    pub(super) fn render_overlay(
        &mut self,
        root: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut root = root;
        root = root.child(self.render_notices(cx));
        if self.panel == Some("palette") {
            root = root.child(self.palette_overlay(window, cx));
        } else if let Some(panel) = self.panel {
            root = root.child(self.render_panel(panel, window, cx));
        }
        if let Some(modal) = self.modal.clone() {
            let mut dialog = div()
                .w(px(520.))
                .max_h(px(720.))
                .p_5()
                .flex()
                .flex_col()
                .gap_4()
                .bg(chrome_color(0xffffff, cx))
                .border_1()
                .border_color(chrome_color(0xd4d4d4, cx))
                .rounded_md();
            match modal {
                Modal::Save => {
                    dialog = dialog
                        .child("Save project")
                        .child(self.fields.input(
                            "save-name",
                            "Name",
                            self.session.project().name.clone(),
                            FieldMode::Single,
                            window,
                            cx,
                        ))
                        .child(self.button(
                            "choose-save-location",
                            "Choose location…",
                            |s, _, cx| {
                                let name = s.fields.value("save-name", cx);
                                s.invoke("pick_project_save_path", json!({"name":name}), cx);
                            },
                            cx,
                        ))
                        .child(self.button("save-named", "Save", |s, _, cx| s.save_named(cx), cx));
                }
                Modal::SaveConflict(conflict) => {
                    dialog = dialog.child("The project file changed").child(
                        conflict["message"]
                            .as_str()
                            .unwrap_or("Choose how to save.")
                            .to_owned(),
                    );
                    let token = conflict["token"].clone();
                    dialog = dialog.child(self.button(
                        "save-conflict-copy",
                        "Save a copy",
                        move |s, _, cx| {
                            s.invoke(
                                "resolve_save_conflict",
                                json!({"token":token,"choice":"copy"}),
                                cx,
                            )
                        },
                        cx,
                    ));
                    if conflict["canReplace"] == true {
                        let token = conflict["token"].clone();
                        dialog = dialog.child(self.button(
                            "save-conflict-replace",
                            "Replace file",
                            move |s, _, cx| {
                                s.invoke(
                                    "resolve_save_conflict",
                                    json!({"token":token,"choice":"replace"}),
                                    cx,
                                )
                            },
                            cx,
                        ));
                    }
                }
                Modal::Quit => {
                    let updating = self.cache.contains_key("update-version");
                    let installing = self.pending.iter().any(|p| p.command == "install_update");
                    if installing {
                        let progress = self
                            .cache
                            .get("update-progress")
                            .cloned()
                            .unwrap_or_default();
                        dialog = dialog.child(if progress["installing"] == true {
                            "Installing update…".to_owned()
                        } else if let Some(percent) = progress["percent"].as_u64() {
                            format!("Downloading update… {percent}%")
                        } else {
                            "Downloading update…".to_owned()
                        });
                    } else {
                        dialog = dialog
                            .child(if updating {
                                "Install update and restart?"
                            } else {
                                "Close Desegnos?"
                            })
                            .child("Your open projects can be saved or kept for recovery.")
                            .child(self.button(
                                "save-all-close",
                                if updating {
                                    "Save all and install"
                                } else {
                                    "Save all and close"
                                },
                                |s, _, cx| {
                                    s.flush_properties(cx);
                                    s.cache.insert("quit-save-after-flush".into(), json!(true));
                                    s.invoke("get_workspace", json!({}), cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "close-with-recovery",
                                if updating {
                                    "Install and keep recovery"
                                } else {
                                    "Close and keep recovery"
                                },
                                |s, _, cx| {
                                    s.flush_properties(cx);
                                    s.cache.insert("quit-after-flush".into(), json!(true));
                                    s.invoke("get_workspace", json!({}), cx);
                                },
                                cx,
                            ));
                    }
                }
                Modal::UpdateInstalled => {
                    dialog = dialog.child("Update installed").child(self.button(
                        "restart-updated-editor",
                        "Restart Desegnos",
                        |s, _, cx| s.restart_updated_editor(cx),
                        cx,
                    ));
                }
                Modal::CloseProject(id) => {
                    let save_id = id.clone();
                    dialog = dialog
                        .child("Save changes before closing?")
                        .child(self.button(
                            "save-close-project",
                            "Save and close",
                            move |s, _, cx| {
                                s.cache.insert("close-after-save".into(), json!(save_id));
                                if s.session.project().id.to_string() == save_id {
                                    s.save(cx);
                                } else {
                                    s.invoke("switch_project", json!({"projectId":save_id}), cx);
                                }
                            },
                            cx,
                        ))
                        .child(self.button(
                            "discard-project",
                            "Discard",
                            move |s, _, cx| {
                                s.invoke(
                                    "close_project",
                                    json!({"projectId":id,"discard":true}),
                                    cx,
                                )
                            },
                            cx,
                        ));
                }
                Modal::GenerationReview => {
                    let job = self.cache.get("generation").cloned().unwrap_or_default();
                    let id = job["jobId"].clone();
                    dialog = dialog
                        .child("Generate design")
                        .child(format!(
                            "Estimated cost: ${:.4}",
                            job["estimateUsd"].as_f64().unwrap_or(0.)
                        ))
                        .child(self.button(
                            "start-generation",
                            "Generate",
                            move |s, _, cx| {
                                if let Some(retry) = s.cache.remove("retry-generation") {
                                    s.invoke("retry_generation", json!({"jobId":retry}), cx);
                                } else {
                                    s.invoke("start_generation", json!({"jobId":id}), cx);
                                }
                            },
                            cx,
                        ));
                }
                Modal::ExportReview => {
                    let job = self.cache.get("export").cloned().unwrap_or_default();
                    let id = job["jobId"].clone();
                    dialog = dialog
                        .child(if job["kind"] == "comment" {
                            "Update comment from code"
                        } else {
                            "Build export"
                        })
                        .child(job["message"].as_str().unwrap_or("").to_owned())
                        .child(format!(
                            "Estimated cost: ${:.4}",
                            job["estimateUsd"].as_f64().unwrap_or(0.)
                        ))
                        .child(self.button(
                            "start-export",
                            "Continue",
                            move |s, _, cx| s.invoke("start_export", json!({"jobId":id}), cx),
                            cx,
                        ));
                }
                Modal::Confirm {
                    title,
                    command,
                    args,
                } => {
                    dialog = dialog.child(title).child(self.button(
                        "confirm-operation",
                        "Continue",
                        move |s, _, cx| {
                            s.modal = None;
                            s.invoke(&command, args.clone(), cx);
                        },
                        cx,
                    ));
                }
            }
            if !matches!(self.modal, Some(Modal::UpdateInstalled))
                && !self.pending.iter().any(|p| p.command == "install_update")
            {
                dialog = dialog.child(self.button(
                    "cancel-dialog",
                    "Cancel",
                    |s, _, cx| {
                        s.modal = None;
                        s.cache.remove("quit-save-queue");
                        s.cache.remove("quit-save-after-flush");
                        s.cache.remove("quit-after-flush");
                        s.cache.remove("update-version");
                        s.cache.remove("close-after-save");
                        s.cache.remove("retry-generation");
                        s.cache.remove("playing-preview");
                        cx.notify();
                    },
                    cx,
                ));
            }
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000055))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(dialog),
            );
        }
        if self.choosing_file() {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000022))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        root
    }
    fn error_action(&self) -> Option<NoticeAction> {
        let (message, kind) = self.error_kind.as_ref()?;
        if self.error.as_deref() != Some(message.as_str()) {
            return None;
        }
        match kind.as_str() {
            "aiSettings" => Some(NoticeAction {
                label: "AI settings".into(),
                kind: NoticeActionKind::AiSettings,
                disabled: false,
            }),
            "saveLocation" => Some(NoticeAction {
                label: "Choose another location".into(),
                kind: NoticeActionKind::ChooseLocation,
                disabled: self.native_busy || !self.pending.is_empty(),
            }),
            _ => None,
        }
    }
    fn notice_list(&self) -> Vec<Notice> {
        let mut notices = self.notices.clone();
        if let Some(error) = &self.error {
            notices.push(Notice {
                id: u64::MAX - 4,
                variant: NoticeVariant::Error,
                title: None,
                message: error.clone(),
                action: self.error_action(),
                secondary: None,
                undo: false,
                show_dismiss: true,
                priority: false,
                details: None,
                created: self.error_at,
            });
        }
        if let Some(failure) = &self.open_failure {
            notices.push(Notice {
                id: u64::MAX - 3,
                variant: NoticeVariant::Warning,
                title: Some("Couldn't open your browser".into()),
                message: failure.message.clone(),
                action: Some(NoticeAction {
                    label: "Copy link".into(),
                    kind: NoticeActionKind::CopyLink(failure.url.clone()),
                    disabled: false,
                }),
                secondary: None,
                undo: false,
                show_dismiss: true,
                priority: false,
                details: None,
                created: Instant::now(),
            });
        }
        if let Some(failure) = &self.crash_failure {
            notices.push(Notice {
                id: u64::MAX - 2,
                variant: NoticeVariant::Warning,
                title: Some("Couldn't open your browser".into()),
                message: failure.url.clone(),
                action: Some(NoticeAction {
                    label: "Copy link".into(),
                    kind: NoticeActionKind::CopyLink(failure.url.clone()),
                    disabled: false,
                }),
                secondary: None,
                undo: false,
                show_dismiss: true,
                priority: false,
                details: None,
                created: Instant::now(),
            });
        }
        let crash = self
            .cache
            .get("pending_crash_report")
            .cloned()
            .unwrap_or_default();
        if crash.is_object() {
            notices.push(Notice {
                id: u64::MAX - 1,
                variant: NoticeVariant::Info,
                title: None,
                message: "Desegnos closed unexpectedly last time.".into(),
                action: Some(NoticeAction {
                    label: "Report on GitHub".into(),
                    kind: NoticeActionKind::ReportCrash,
                    disabled: false,
                }),
                secondary: Some(NoticeAction {
                    label: "Dismiss".into(),
                    kind: NoticeActionKind::DismissCrash,
                    disabled: false,
                }),
                undo: false,
                show_dismiss: false,
                priority: false,
                details: Some((
                    "What's included".into(),
                    crash["body"].as_str().unwrap_or_default().to_owned(),
                )),
                created: Instant::now(),
            });
        }
        if let Some(recovery) = self.workspace["recoveryError"].as_str()
            && !self
                .dismissed_recovery
                .contains(&format!("error:{recovery}"))
        {
            notices.push(Notice {
                id: u64::MAX,
                variant: NoticeVariant::Error,
                title: None,
                message: recovery.to_owned(),
                action: None,
                secondary: None,
                undo: false,
                show_dismiss: true,
                priority: false,
                details: None,
                created: self.recovery_at,
            });
        }
        notices
    }
    pub(super) fn prune_notices(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut changed = false;
        match &self.error {
            Some(message) if self.error_seen.as_deref() != Some(message.as_str()) => {
                self.error_seen = Some(message.clone());
                self.error_at = now;
            }
            None => {
                self.error_seen = None;
            }
            _ => {}
        }
        if self.error.is_some()
            && !self.notice_hovered
            && self.error_action().is_none()
            && self.error_at.elapsed() > Duration::from_secs(10)
        {
            self.error = None;
            self.error_seen = None;
            self.error_kind = None;
            changed = true;
        }
        let recovery = self.workspace["recoveryError"].as_str().map(str::to_owned);
        match &recovery {
            Some(message) if self.recovery_seen.as_deref() != Some(message.as_str()) => {
                self.recovery_seen = Some(message.clone());
                self.recovery_at = now;
            }
            None => {
                self.recovery_seen = None;
            }
            _ => {}
        }
        if let Some(message) = recovery
            && !self.notice_hovered
            && self.recovery_at.elapsed() > Duration::from_secs(10)
            && !self
                .dismissed_recovery
                .contains(&format!("error:{message}"))
        {
            self.dismissed_recovery.insert(format!("error:{message}"));
            changed = true;
        }
        let before = self.notices.len();
        if !self.notice_hovered {
            self.notices
                .retain(|notice| notice.created.elapsed() < Duration::from_secs(4));
        }
        if self.notices.len() != before {
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }
    pub(super) fn set_notice(&mut self, message: &str, undo: bool, cx: &mut Context<Self>) {
        self.next_notice += 1;
        let id = self.next_notice;
        self.notices.retain(|notice| notice.message != message);
        self.notices.push(Notice {
            id,
            variant: NoticeVariant::Info,
            title: None,
            message: message.into(),
            action: None,
            secondary: None,
            undo,
            show_dismiss: false,
            priority: false,
            details: None,
            created: Instant::now(),
        });
        cx.notify();
    }
    fn dismiss_notice(&mut self, id: u64) {
        self.notices.retain(|notice| notice.id != id);
    }
    fn run_notice_action(
        &mut self,
        id: u64,
        action: NoticeActionKind,
        cx: &mut Context<Self>,
    ) {
        match action {
            NoticeActionKind::AiSettings => {
                self.error = None;
                self.error_seen = None;
                self.error_kind = None;
                self.panel = Some("ai");
            }
            NoticeActionKind::ChooseLocation => {
                self.error = None;
                self.error_seen = None;
                self.error_kind = None;
                self.save_as(cx);
            }
            NoticeActionKind::CopyLink(url) => {
                self.cache.insert("copy-link".into(), json!(true));
                self.invoke("copy_text", json!({"text":url}), cx);
            }
            NoticeActionKind::ReportCrash => {
                self.invoke("open_crash_report", json!({}), cx);
            }
            NoticeActionKind::DismissCrash => {
                self.invoke("dismiss_crash_report", json!({}), cx);
            }
            NoticeActionKind::Undo => {
                self.dismiss_notice(id);
                self.invoke("undo_project", json!({}), cx);
            }
        }
        cx.notify();
    }
    fn notice_row(&self, notice: &Notice, cx: &Context<Self>) -> Stateful<Div> {
        let (background, border) = match notice.variant {
            NoticeVariant::Error => (0xffeeee, 0xd4d4d4),
            NoticeVariant::Warning => (0xffffff, 0xd4d4d4),
            NoticeVariant::Info => (0xdbeefe, 0xd4d4d4),
        };
        let id = notice.id;
        let mut actions = div().flex().items_center().gap_2().flex_none();
        if notice.undo {
            let action = NoticeActionKind::Undo;
            actions = actions.child(
                Button::new(SharedString::from(format!("notice-undo-{id}")))
                    .label("Undo")
                    .small()
                    .primary()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.run_notice_action(id, action.clone(), cx)
                    })),
            );
        }
        if let Some(action) = &notice.action {
            let kind = action.kind.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("notice-action-{id}")))
                    .label(action.label.clone())
                    .small()
                    .primary()
                    .disabled(action.disabled)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.run_notice_action(id, kind.clone(), cx)
                    })),
            );
        }
        if let Some(action) = &notice.secondary {
            let kind = action.kind.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("notice-secondary-{id}")))
                    .label(action.label.clone())
                    .small()
                    .disabled(action.disabled)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.run_notice_action(id, kind.clone(), cx)
                    })),
            );
        }
        if notice.show_dismiss && !notice.toast() {
            actions = actions.child(
                Button::new(SharedString::from(format!("notice-dismiss-{id}")))
                    .label("×")
                    .small()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.dismiss_notice(id);
                        if id == u64::MAX - 4 {
                            s.error = None;
                            s.error_seen = None;
                            s.error_kind = None;
                        }
                        if id == u64::MAX - 3 {
                            s.open_failure = None;
                        }
                        if id == u64::MAX - 2 {
                            s.crash_failure = None;
                        }
                        if id == u64::MAX {
                            if let Some(message) = s.workspace["recoveryError"].as_str() {
                                s.dismissed_recovery
                                    .insert(format!("error:{message}"));
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        let mut copy = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1();
        if let Some(title) = &notice.title {
            copy = copy.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()),
            );
        }
        copy = copy.child(div().child(notice.message.clone()));
        let mut column = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(copy)
                    .child(actions),
            );
        if let Some((summary, body)) = &notice.details {
            column = column.child(
                div()
                    .id(SharedString::from(format!("notice-details-{id}")))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .child(format!(
                        "{} {}",
                        if self.crash_details { "▾" } else { "▸" },
                        summary
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.crash_details = !s.crash_details;
                        cx.notify();
                    })),
            );
            if self.crash_details {
                column = column.child(
                    div()
                        .id(SharedString::from(format!("notice-details-body-{id}")))
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded_sm()
                        .bg(chrome_color(0xf5f5f5, cx))
                        .text_size(px(11.))
                        .child(body.clone()),
                );
            }
        }
        div()
            .id(SharedString::from(format!("notice-{id}")))
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(chrome_color(border, cx))
            .bg(chrome_color(background, cx))
            .text_color(chrome_color(
                if matches!(notice.variant, NoticeVariant::Error) {
                    0x9a2424
                } else {
                    0x1e1e1e
                },
                cx,
            ))
            .on_hover(cx.listener(|s, hovered, _, cx| {
                if s.notice_hovered != *hovered {
                    s.notice_hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(column)
    }
    fn render_notices(&self, cx: &Context<Self>) -> Div {
        let notices = self.notice_list();
        let top = notices
            .iter()
            .filter(|notice| !notice.toast())
            .max_by_key(|notice| notice.rank())
            .cloned();
        if let Some(notice) = top {
            return div()
                .absolute()
                .top(px((TOP + 8.) as f32))
                .left_0()
                .w_full()
                .px_3()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .max_w(px(760.))
                        .child(self.notice_row(&notice, cx)),
                );
        }
        let mut toasts = notices
            .iter()
            .filter(|notice| notice.toast())
            .cloned()
            .collect::<Vec<_>>();
        if toasts.len() > 3 {
            toasts.drain(..toasts.len() - 3);
        }
        toasts.reverse();
        if toasts.is_empty() {
            return div();
        }
        let mut stack = div()
            .absolute()
            .bottom(px(32.))
            .left_0()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2();
        for notice in toasts {
            stack = stack.child(
                div()
                    .w_full()
                    .max_w(px(480.))
                    .child(self.notice_row(&notice, cx)),
            );
        }
        stack
    }
    fn render_panel(
        &mut self,
        panel: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut body = div()
            .id("workspace-panel")
            .absolute()
            .right(px(12.))
            .top(px(52.))
            .bottom(px(36.))
            .w(px(520.))
            .bg(chrome_color(0xffffff, cx))
            .border_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .rounded_md()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .child(match panel {
                        "ai" => "AI settings",
                        "generation" => "Generations",
                        "history" => "History",
                        "menu" => "Menu",
                        "export" => "Export",
                        "request" => "Request",
                        "import" => "Import",
                        "project" => "Project",
                        "grid" => "Grid",
                        "rules" => "Design rules",
                        "settings" => "Settings",
                        "help" => "Keyboard shortcuts",
                        "updates" => "Updates",
                        "layout" => "Layout",
                        "styles" => "Styles",
                        "palette" => "Commands",
                        "edit" => "Edit and arrange",
                        "views" => "Saved views",
                        "insert" => "Insert",
                        "assets" => "Project pictures",
                        "paste" => "Paste",
                        _ => "Desegnos",
                    })
                    .child(div().flex_1())
                    .child(self.button(
                        "close-panel",
                        "Close",
                        |s, _, cx| {
                            s.panel = None;
                            cx.notify();
                        },
                        cx,
                    )),
            );
        let mut content = div()
            .id("panel-scroll")
            .flex_1()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3();
        match panel {
            "ai" => {
                content = self.ai_panel(content, window, cx);
            }
            "linked" => content = self.linked_panel(content, window, cx),
            "link" => content = self.link_panel(content, cx),
            "generation" => content = self.generation_panel(content, cx),
            "import" => content = self.import_panel(content, window, cx),
            "request" => content = self.request_panel(content, window, cx),
            "views" => content = self.views_panel(content, window, cx),
            "insert" => content = self.insert_panel(content, window, cx),
            "assets" => content = self.assets_panel(content, window, cx),
            "paste" => {
                content = content
                    .child(self.button(
                        "paste-linked",
                        "Paste linked copies",
                        |s, _, cx| s.paste_linked(cx),
                        cx,
                    ))
                    .child(self.button(
                        "paste-independent",
                        "Paste independent copies",
                        |s, _, cx| {
                            s.paste(false, cx);
                            s.panel = None;
                        },
                        cx,
                    ));
            }
            "layout" => content = self.layout_panel(content, window, cx),
            "styles" => content = self.styles_panel(content, window, cx),
            "grid" => content = self.grid_panel(content, window, cx),
            "rules" => content = self.rules_panel(content, window, cx),
            "edit" => content = self.edit_panel(content, cx),
            "menu" => content = self.menu_panel(content, window, cx),
            "history" => content = self.history_panel(content, window, cx),
            "settings" => content = self.settings_panel(content, window, cx),
            "project" => content = self.project_panel(content, window, cx),
            "export" => content = self.export_panel(content, cx),
            "help" => {
                for binding in self.available_bindings() {
                    content = content.child(format!(
                        "{}   {}",
                        binding["display"].as_str().unwrap_or_default(),
                        binding["label"].as_str().unwrap_or_default()
                    ));
                }
            }
            "updates" => {
                let update = self
                    .cache
                    .get("check_for_updates")
                    .cloned()
                    .unwrap_or_default();
                content = content.child(if update.is_null() {
                    "Checking for updates…".into()
                } else if update["newer"] == true {
                    format!(
                        "Version {} is available",
                        update["latest"]["version"].as_str().unwrap_or_default()
                    )
                } else {
                    format!(
                        "Desegnos {} is up to date",
                        update["current"].as_str().unwrap_or_default()
                    )
                });
                if update["newer"] == true
                    && let Some(url) = update["latest"]["url"].as_str()
                {
                    if update["installSupported"] == true
                        && let Some(version) = update["latest"]["version"].as_str()
                    {
                        let version = version.to_owned();
                        content = content.child(self.button(
                            "install-update",
                            "Install and restart",
                            move |s, _, cx| {
                                s.flush_properties(cx);
                                s.cache.insert("update-version".into(), json!(version));
                                s.modal = Some(Modal::Quit);
                                cx.notify();
                            },
                            cx,
                        ));
                    }
                    let url = url.to_owned();
                    content = content.child(self.button(
                        "download-update",
                        "Open release page",
                        move |s, _, cx| s.invoke("open_preview_link", json!({"url":url}), cx),
                        cx,
                    ));
                }
                if let Some(notes) = update["latest"]["notes"].as_str() {
                    content = content.child(notes.to_owned());
                }
            }
            _ => {}
        }
        body = body.child(content);
        body
    }
    fn ai_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let mut providers = div().flex().flex_wrap().gap_2();
        for provider in ai["providers"].as_array().cloned().unwrap_or_default() {
            let id = provider["id"].clone();
            let name = provider["name"].as_str().unwrap_or("Provider").to_owned();
            providers = providers.child(self.button(
                &format!("provider-{id}"),
                &name,
                move |s, _, cx| {
                    s.fields.reset_prefix("ai-");
                    s.invoke("set_ai_provider", json!({"provider":id}), cx);
                },
                cx,
            ));
        }
        content = content.child(providers);
        content = self.ai_accounts(content, window, cx);
        content = content
            .child(
                self.fields
                    .input("ai-key", "API key", "", FieldMode::Password, window, cx),
            )
            .child(self.button(
                "connect-key",
                "Connect key",
                |s, _, cx| {
                    let key = s.fields.value("ai-key", cx);
                    s.invoke("set_ai_key", json!({"key":key,"storage":"system"}), cx);
                    s.fields.reset("ai-key");
                },
                cx,
            ));
        content = content
            .child(self.fields.input(
                "ai-model",
                "Model",
                ai["settings"]["model"].as_str().unwrap_or("").to_owned(),
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.fields.input(
                "ai-budget",
                "Spending limit (USD)",
                ai["settings"]["spendingLimitUsd"].to_string(),
                FieldMode::Single,
                window,
                cx,
            ));
        if matches!(ai["provider"].as_str(), Some("local" | "custom")) {
            content = content.child(self.fields.input(
                "ai-endpoint",
                "Base URL",
                ai["settings"]["endpoint"].as_str().unwrap_or("").to_owned(),
                FieldMode::Single,
                window,
                cx,
            ));
            content = content.child(self.button(
                "connect-ai-endpoint",
                "Connect server",
                |s, _, cx| {
                    let mut settings = s
                        .cache
                        .get("ai")
                        .map(|v| v["settings"].clone())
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
            if ai["provider"] == "local" {
                let enabled = ai["settings"]["localAuthentication"] == true;
                content = content.child(self.button(
                    "local-authentication",
                    if enabled {
                        "✓ Server requires an API key"
                    } else {
                        "Server requires an API key"
                    },
                    move |s, _, cx| {
                        let mut settings = s
                            .cache
                            .get("ai")
                            .map(|v| v["settings"].clone())
                            .unwrap_or_default();
                        settings["localAuthentication"] = json!(!enabled);
                        s.invoke(
                            "save_ai_settings",
                            json!({"settings":settings,"connectionOnly":true}),
                            cx,
                        );
                    },
                    cx,
                ));
            }
        }
        content = self.ai_models(content, window, cx);
        content = content.child(self.button(
            "save-ai",
            "Save settings",
            |s, _, cx| {
                let mut settings = s
                    .cache
                    .get("ai")
                    .map(|v| v["settings"].clone())
                    .unwrap_or_default();
                settings["model"] = json!(s.fields.value("ai-model", cx));
                if let Ok(tokens) = s.fields.value("ai-max-tokens", cx).parse::<u32>() {
                    settings["maxOutputTokens"] = json!(tokens);
                }
                settings["reasoningEffort"] = json!(s.fields.value("ai-reasoning", cx));
                if s.cache
                    .get("ai")
                    .is_some_and(|v| matches!(v["provider"].as_str(), Some("local" | "custom")))
                {
                    let endpoint = s.fields.value("ai-endpoint", cx);
                    if endpoint != settings["endpoint"].as_str().unwrap_or("") {
                        s.error =
                            Some("Connect the server before saving its model settings.".into());
                        cx.notify();
                        return;
                    }
                }
                if let Ok(value) = s.fields.value("ai-budget", cx).parse::<f64>() {
                    settings["spendingLimitUsd"] = json!(value);
                }
                if !s.apply_ai_pricing(&mut settings, cx) {
                    return;
                }
                s.invoke("save_ai_settings", json!({"settings":settings}), cx);
            },
            cx,
        ));
        content
    }
}
