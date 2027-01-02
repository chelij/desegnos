use super::*;
#[path = "request_history_panel.rs"]
mod request_history_panel;
use gpui_component::input::{Input, InputEvent};
use super::panel_text::selectable_text;
const TOAST_LIFETIME: Duration = Duration::from_secs(4);
const FADE_IN: Duration = Duration::from_millis(160);
const TOAST_FADE_OUT: Duration = Duration::from_millis(200);
const MODAL_SCRIM: u8 = 0x73;
const FILE_SCRIM: u8 = 0x22;

pub(super) fn ease_standard(delta: f32) -> f32 {
    1. - (1. - delta).powi(3)
}

impl AppView {
    pub(super) fn render_overlay(
        &mut self,
        root: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut root = root;
        if self.pending_recovery.is_some() {
            root = root.child(self.recovery_banner(cx));
        }
        if self.save_conflict.is_some() {
            root = root.child(self.save_conflict_banner(cx));
        }
        if let Some(panel) = self.panel {
            root = root.child(self.render_panel(panel, window, cx));
        }
        if !(self.panel.is_some_and(|panel| panel != "menu") || self.preview_open())
            && self.input_router.floating_panel_drag().is_some()
        {
            self.input_router.take_gesture();
        }
        root = root.child(self.render_notices(window, cx));
        if self.input_router.overlays.is_palette_open() {
            root = root.child(self.palette_overlay(window, cx));
        }
        if self.input_router.overlays.paste_choice().is_some() {
            root = root.child(self.render_paste_choice(window, cx));
        }
        if self.project_find_open() {
            root = root.child(self.render_project_find_replace(window, cx));
        }
        if self.choosing_file() {
            root = root.child(
                crate::ui::isolate_floating_div(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(rgba(u32::from(FILE_SCRIM))),
                ),
            );
        }
        if let Some(modal) = self.modal.clone() {
            let t = crate::theme::tokens(cx);
            let title: String;
            let mut body = div()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_5))
                .min_w(px(0.));
            let mut actions = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(crate::theme::SPACE_3));
            match modal {
                Modal::Save => {
                    title = "Save project".into();
                    let location = self
                        .cache
                        .get("save-path")
                        .and_then(Value::as_str)
                        .or_else(|| {
                            self.cache
                                .get("get_project_location")
                                .and_then(|l| l["path"].as_str())
                        })
                        .unwrap_or("Choose a location…")
                        .to_owned();
                    body = body
                        .child(self.fields.input(
                            "save-name",
                            "Project name",
                            self.session.project().name.clone(),
                            FieldMode::Single,
                            window,
                            cx,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(crate::theme::SPACE_3))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.muted)
                                        .child("Location"),
                                )
                                .child(div().text_sm().text_color(t.muted).child(location))
                                .child(self.button(
                                    "choose-save-location",
                                    "Choose location…",
                                    |s, _, cx| {
                                        s.cache.remove("save-error");
                                        let name = s.fields.value("save-name", cx);
                                        s.invoke(
                                            "pick_project_save_path",
                                            json!({"name":name}),
                                            cx,
                                        );
                                    },
                                    cx,
                                )),
                        );
                    if let Some(error) = self.cache.get("save-error").and_then(Value::as_str) {
                        body = body
                            .child(div().text_sm().text_color(t.danger).child(error.to_owned()));
                    }
                    let saving = self
                        .pending
                        .iter()
                        .any(|p| p.command == "save_untitled_project");
                    let save_disabled =
                        self.fields.value("save-name", cx).trim().is_empty() || saving;
                    let save_button = crate::ui::primary_button(
                        "save-named",
                        if saving { "Saving…" } else { "Save project" },
                        cx,
                    );
                    let save_button = if save_disabled {
                        crate::ui::disabled(save_button)
                    } else {
                        save_button.on_click(cx.listener(|s, _, _, cx| s.save_named(cx)))
                    };
                    actions = actions.child(save_button);
                }
                Modal::Quit => {
                    let updating = self.cache.contains_key("update-version");
                    let resizing = self.cache.contains_key("restart-interface");
                    let installing = self.pending.iter().any(|p| p.command == "install_update");
                    if installing {
                        let progress = self
                            .cache
                            .get("update-progress")
                            .cloned()
                            .unwrap_or_default();
                        title = if updating {
                            "Installing update".into()
                        } else {
                            "Updating Desegnos".into()
                        };
                        body = body.child(if progress["installing"] == true {
                            "Installing update…".to_owned()
                        } else if let Some(percent) = progress["percent"].as_u64() {
                            format!("Downloading update… {percent}%")
                        } else {
                            "Downloading update…".to_owned()
                        });
                    } else {
                        let action = if updating {
                            "Install and restart Desegnos"
                        } else if resizing {
                            "Restart Desegnos"
                        } else {
                            "Close Desegnos"
                        };
                        let has_unsaved = self.workspace["anyDirty"] == true
                            || self.workspace["dirty"] == true
                            || self.code.has_drafts(None);
                        title = format!("{action}?");
                        body = body.child(self.quit_message(action));
                        if has_unsaved {
                            actions = actions
                                .child(
                                    crate::ui::primary_button(
                                        "save-all-close",
                                        if updating {
                                            "Save all and install"
                                        } else if resizing {
                                            "Save all and restart"
                                        } else {
                                            "Save all and close"
                                        },
                                        cx,
                                    )
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.flush_properties(cx);
                                        s.cache.insert("quit-save-after-flush".into(), json!(true));
                                        s.invoke("get_workspace", json!({}), cx);
                                    })),
                                )
                                .when(!self.code.has_drafts(None), |actions| {
                                    actions.child(crate::ui::button(
                                        "close-with-recovery",
                                        if updating {
                                            "Install and keep recovery"
                                        } else if resizing {
                                            "Restart and keep recovery"
                                        } else {
                                            "Close and keep recovery"
                                        },
                                        cx,
                                    ).on_click(cx.listener(|s, _, _, cx| {
                                        s.flush_properties(cx);
                                        s.cache.insert("quit-after-flush".into(), json!(true));
                                        s.invoke("get_workspace", json!({}), cx);
                                    })))
                                });
                        } else {
                            actions = actions.child(
                                crate::ui::primary_button(
                                    "close-with-recovery",
                                    if updating {
                                        "Install anyway"
                                    } else if resizing {
                                        "Restart anyway"
                                    } else {
                                        "Close anyway"
                                    },
                                    cx,
                                )
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.flush_properties(cx);
                                    s.cache.insert("quit-after-flush".into(), json!(true));
                                    s.invoke("get_workspace", json!({}), cx);
                                })),
                            );
                        }
                    }
                }
                Modal::UpdateInstalled => {
                    title = "Update installed".into();
                    actions = actions.child(
                        crate::ui::primary_button(
                            "restart-updated-editor",
                            "Restart Desegnos",
                            cx,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.restart_updated_editor(cx))),
                    );
                }
                Modal::CloseProject(id) => {
                    let name = self.workspace["openProjects"]
                        .as_array()
                        .and_then(|tabs| {
                            tabs.iter()
                                .find(|tab| tab["id"].as_str() == Some(id.as_str()))
                                .and_then(|tab| tab["name"].as_str())
                        })
                        .unwrap_or("Untitled")
                        .to_owned();
                    let save_id = id.clone();
                    title = "Save your changes?".into();
                    body = body.child(format!("Save “{name}” before you close this project?"));
                    actions = actions
                        .child(
                            crate::ui::primary_button("save-close-project", "Save", cx).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.cache.insert("close-after-save".into(), json!(save_id));
                                    if s.session.project().id.to_string() == save_id {
                                        s.save(cx);
                                    } else {
                                        s.invoke("switch_project", json!({"projectId":save_id}), cx);
                                    }
                                }),
                            ),
                        )
                        .child(crate::ui::button("discard-project", "Discard", cx)
                            .text_color(t.danger)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.invoke(
                                    "close_project",
                                    json!({"projectId":id,"discard":true}),
                                    cx,
                                )
                            })));
                }
                Modal::DiscardCodeDrafts {
                    project,
                    session,
                    command,
                    args,
                } => {
                    title = "Unsaved Code drafts".into();
                    body = body.child("Save your drafts before changing versions, or discard them and continue.");
                    actions = actions.child(crate::ui::button("discard-code-drafts", "Discard drafts", cx)
                        .text_color(t.danger)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.modal = None;
                            if s.session.project().id == project
                                && s.workspace["history"]["sessionId"] == session
                            {
                                let mut args = args.clone();
                                args["_discardCodeDrafts"] = json!(true);
                                s.invoke(&command, args, cx);
                            }
                            cx.notify();
                        })));
                }
                Modal::Confirm {
                    title: heading,
                    command,
                    args,
                } => {
                    title = heading;
                    actions = actions.child(
                        crate::ui::primary_button("confirm-operation", "Continue", cx).on_click(
                            cx.listener(move |s, _, _, cx| {
                                s.modal = None;
                                s.invoke(&command, args.clone(), cx);
                            }),
                        ),
                    );
                }
            }
            if !matches!(self.modal, Some(Modal::UpdateInstalled))
                && !self.pending.iter().any(|p| p.command == "install_update")
            {
                actions = actions.child(self.button(
                    "cancel-dialog",
                    "Cancel",
                    |s, _, cx| {
                        s.modal = None;
                        s.cache.remove("quit-save-queue");
                        s.cache.remove("quit-save-after-flush");
                        s.cache.remove("quit-after-flush");
                        s.cache.remove("update-version");
                        s.cache.remove("restart-interface");
                        s.cache.remove("close-after-save");
                        s.cache.remove("playing-preview");
                        cx.notify();
                    },
                    cx,
                ));
            }
            let dialog = div()
                .w(px(420.))
                .max_w(px(f32::from(window.viewport_size().width) - 32.))
                .max_h(px(f32::from(window.viewport_size().height) - 48.))
                .p(px(crate::theme::SPACE_6))
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_3))
                .bg(t.surface_raised)
                .border_1()
                .border_color(t.border)
                .rounded(px(crate::theme::RADIUS_LG))
                .shadow(t.shadow_3())
                .child(if title.is_empty() {
                    div().into_any_element()
                } else {
                    div()
                        .text_size(px(crate::theme::TEXT_LG))
                        .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                        .child(crate::theme::tracked(
                            title,
                            crate::theme::TEXT_LG,
                            -0.015,
                        ))
                        .into_any_element()
                })
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_SM))
                        .line_height(px(19.))
                        .text_color(t.text)
                        .child(body),
                )
                .child(actions);
            root = root.child(
                modal_scrim()
                    .capture_key_down(cx.listener(
                        |s, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                s.modal = None;
                                s.cache.remove("quit-save-queue");
                                s.cache.remove("quit-save-after-flush");
                                s.cache.remove("quit-after-flush");
                                s.cache.remove("update-version");
                                s.cache.remove("restart-interface");
                                s.cache.remove("close-after-save");
                                s.cache.remove("playing-preview");
                                cx.stop_propagation();
                                cx.notify();
                            }
                        },
                    ))
                    .child(dialog),
            );
        }
        root
    }
    pub(super) fn quit_message(&self, action: &str) -> String {
        let identity = self
            .cache
            .get("identity-analysis")
            .cloned()
            .unwrap_or_default();
        let analyzing = identity["status"] == "analyzing";
        let inline_running = self.any_inline_request_busy();
        let export_running = self.any_export_busy();
        let generating = inline_running || export_running || analyzing;
        let plan = if analyzing {
            identity["authentication"].as_str().or_else(|| {
                self.cache
                    .get("ai")
                    .and_then(|ai| ai["authentication"].as_str())
            }) == Some("chatgpt")
        } else {
            self.cache
                .get("ai")
                .and_then(|ai| ai["authentication"].as_str())
                == Some("chatgpt")
        };
        let leaving = if action == "Close Desegnos" {
            "Closing"
        } else {
            "Restarting"
        };
        let dirty = self.workspace["anyDirty"] == true || self.workspace["dirty"] == true;
        let mut message = String::new();
        if self
            .cache
            .get("identity-unavailable")
            .is_some_and(|unavailable| unavailable.as_bool() == Some(true))
        {
            message.push_str(&format!(
                "Identity analysis status could not be checked. {leaving} may interrupt submitted work, which may still use your plan or credits. "
            ));
        }
        if generating {
            let what = if inline_running {
                "An AI request is still running."
            } else if export_running {
                "An AI export is still running."
            } else {
                "Identity analysis is still running."
            };
            let charge = if plan {
                "submitted work may still use your ChatGPT plan or credits"
            } else {
                "your AI provider may still charge for submitted work"
            };
            message.push_str(&format!(
                "{what} {leaving} may interrupt the request, and {charge}. Its outcome will be shown as uncertain when you return. "
            ));
        }
        if dirty {
            message.push_str("There are changes that have not been saved to their files. ");
        }
        if self.code.has_drafts(None) {
            message.push_str("There are unapplied Code drafts. Save all to keep them, or cancel to review them. ");
        }
        message.push_str(&format!("{action}?"));
        message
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
        let inline_storage_error = self
            .cache
            .get("ai")
            .filter(|ai| self.showing_settings(SettingsSection::Ai) && ai["authentication"] == "chatgpt")
            .and_then(|ai| ai["chatgpt"]["storageError"].as_str());
        if let Some(error) = &self.error
            && inline_storage_error != Some(error.as_str())
        {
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
                leaving: None,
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
                leaving: None,
            });
        }
        if let Some(failure) = &self.crash_failure {
            let copied = self
                .cache
                .get("crash-link-copied")
                .is_some_and(|value| value.as_bool() == Some(true));
            notices.push(Notice {
                id: u64::MAX - 2,
                variant: NoticeVariant::Warning,
                title: Some("Couldn't open your browser".into()),
                message: "Copy the link to report the crash.".into(),
                action: Some(NoticeAction {
                    label: if copied { "Copied".into() } else { "Copy link".into() },
                    kind: NoticeActionKind::CopyCrashLink(failure.url.clone()),
                    disabled: copied,
                }),
                secondary: None,
                undo: false,
                show_dismiss: true,
                priority: false,
                details: None,
                created: Instant::now(),
                leaving: None,
            });
        }
        let crash = self
            .cache
            .get("pending_crash_report")
            .cloned()
            .unwrap_or_default();
        if crash.is_object() {
            let crash_busy = self.pending.iter().any(|pending|
                matches!(pending.command.as_str(), "open_crash_report" | "dismiss_crash_report"));
            notices.push(Notice {
                id: u64::MAX - 1,
                variant: NoticeVariant::Info,
                title: None,
                message: "Desegnos closed unexpectedly last time.".into(),
                action: Some(NoticeAction {
                    label: "Report on GitHub".into(),
                    kind: NoticeActionKind::ReportCrash,
                    disabled: crash_busy,
                }),
                secondary: Some(NoticeAction {
                    label: "Dismiss".into(),
                    kind: NoticeActionKind::DismissCrash,
                    disabled: crash_busy,
                }),
                undo: false,
                show_dismiss: false,
                priority: false,
                details: Some((
                    "What's included".into(),
                    crash["body"].as_str().unwrap_or_default().to_owned(),
                )),
                created: Instant::now(),
                leaving: None,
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
                leaving: None,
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
        if !self.notice_hovered {
            for notice in &mut self.notices {
                if notice.toast()
                    && notice.leaving.is_none()
                    && notice.created.elapsed() >= TOAST_LIFETIME
                {
                    notice.leaving = Some(now);
                    changed = true;
                }
            }
        }
        let before = self.notices.len();
        self.notices.retain(|notice| {
            !notice
                .leaving
                .is_some_and(|leaving| leaving.elapsed() >= TOAST_FADE_OUT)
        });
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
            leaving: None,
        });
        cx.notify();
    }
    fn dismiss_notice(&mut self, id: u64) {
        self.notices.retain(|notice| notice.id != id);
    }
    fn dismiss_notice_surface(&mut self, id: u64, cx: &mut Context<Self>) {
        self.dismiss_notice(id);
        if id == u64::MAX - 4 {
            self.error = None;
            self.error_seen = None;
            self.error_kind = None;
        }
        if id == u64::MAX - 3 {
            self.open_failure = None;
        }
        if id == u64::MAX - 2 {
            self.crash_failure = None;
            self.cache.remove("crash-link-copied");
        }
        if id == u64::MAX
            && let Some(message) = self.workspace["recoveryError"].as_str()
        {
            self.dismissed_recovery.insert(format!("error:{message}"));
        }
        cx.notify();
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
                self.open_settings(SettingsSection::Ai, cx);
            }
            NoticeActionKind::ChooseLocation => {
                self.error = None;
                self.error_seen = None;
                self.error_kind = None;
                self.save_as(cx);
            }
            NoticeActionKind::CopyLink(url) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.set_notice("Link copied.", false, cx);
            }
            NoticeActionKind::CopyCrashLink(url) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                self.cache.insert("crash-link-copied".into(), json!(true));
            }
            NoticeActionKind::ReportCrash => {
                self.cache.remove("crash-link-copied");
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
    fn notice_row(&self, notice: &Notice, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let toast = notice.toast();
        let (background, border, strong) = match notice.variant {
            NoticeVariant::Error => (t.danger_tint, t.notice_error_border, t.danger),
            NoticeVariant::Warning => (t.warning_tint, t.notice_warning_border, t.warning),
            NoticeVariant::Info if toast => (t.surface_raised, t.border, t.text),
            NoticeVariant::Info => (t.accent_tint, t.accent_border, t.accent_ink),
        };
        let id = notice.id;
        let mut actions = notice_actions();
        let action_button = |key: &str, label: &str, kind: NoticeActionKind,
                             primary: bool, disabled: bool| {
            let button = notice_button(
                SharedString::from(format!("notice-{key}-{id}")), label, primary, cx,
            );
            if disabled { return crate::ui::disabled(button); }
            button
                .focusable().tab_stop(true)
                .focus(move |d| d.border_color(t.text))
                .on_click(cx.listener(move |s, _, _, cx| s.run_notice_action(id, kind.clone(), cx)))
        };
        if notice.undo {
            actions = actions.child(action_button("undo", "Undo", NoticeActionKind::Undo, true, false));
        }
        if let Some(action) = &notice.action {
            actions = actions.child(action_button("action", &action.label, action.kind.clone(), true, action.disabled));
        }
        if let Some(action) = &notice.secondary {
            actions = actions.child(action_button("secondary", &action.label, action.kind.clone(), false, action.disabled));
        }
        if notice.show_dismiss && !toast {
            actions = actions.child(
                crate::ui::square_action_frame(
                    SharedString::from(format!("notice-dismiss-{id}")),
                    crate::theme::CONTROL_SM,
                )
                    .border_color(rgba(0x00000000))
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted))
                    .child(icon("close", 16., t.text))
                    .focusable().tab_stop(true)
                    .focus(move |d| d.border_color(t.accent))
                    .on_click(cx.listener(move |s, _, _, cx| s.dismiss_notice_surface(id, cx))),
            );
        }
        let tip_text = match &notice.title {
            Some(title) if !title.is_empty() => format!("{title}: {}", notice.message),
            _ => notice.message.clone(),
        };
        let mut copy = div()
            .id(SharedString::from(format!("notice-copy-{id}")))
            .flex_1()
            .min_w(px(0.))
            .flex()
            .items_baseline()
            .gap(px(crate::theme::SPACE_4))
            .px(px(crate::theme::SPACE_3))
            .when(toast, |d| d.overflow_hidden().whitespace_nowrap())
            .tooltip(crate::ui::tip(tip_text));
        if let Some(title) = &notice.title {
            copy = copy.child(
                div()
                    .flex_none()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    .text_color(strong)
                    .child(title.clone()),
            );
        }
        copy = copy.child(
            div()
                .min_w(px(0.))
                .when(toast, |d| d.truncate())
                .child(notice.message.clone()),
        );
        let row = div()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_5))
            .child(copy)
            .child(actions);
        let mut column = div()
            .min_w(px(0.))
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .child(row);
        if let Some((summary, body)) = &notice.details {
            column = column.child(
                div()
                    .id(SharedString::from(format!("notice-details-{id}")))
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .cursor_pointer()
                    .focusable().tab_stop(true)
                    .border_1().border_color(rgba(0x00000000))
                    .focus(move |d| d.border_color(t.accent))
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .child(crate::icons::icon(
                        if self.crash_details {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.,
                        t.muted,
                    ))
                    .child(summary.clone())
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
                        .p(px(crate::theme::SPACE_4))
                        .rounded(px(crate::theme::RADIUS_MD))
                        .bg(t.surface)
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_family(crate::theme::FONT_MONO)
                        .child(selectable_text(SharedString::from(format!("notice-report-text-{id}")), body, window, cx)),
                );
            }
        }
        let card = div()
            .id(SharedString::from(format!("notice-{id}")))
            .occlude()
            .min_w(px(0.))
            .flex()
            .child(column)
            .min_h(px(if toast {
                crate::theme::CONTROL_MD
            } else {
                32.
            }))
            .when(toast, |d| {
                d.py(px(crate::theme::SPACE_3))
                    .px(px(crate::theme::POPUP_PADDING))
                    .rounded(px(crate::theme::RADIUS_LG))
            })
            .when(!toast, |d| {
                d.py(px(crate::theme::SPACE_3))
                    .px(px(crate::theme::POPUP_PADDING))
                    .rounded(px(crate::theme::RADIUS_LG))
            })
            .border_1()
            .border_color(border)
            .bg(background)
            .text_size(px(crate::theme::TEXT_MD))
            .text_color(t.text)
            .shadow(t.shadow_2())
            .on_hover(cx.listener(|s, hovered, _, cx| {
                if s.notice_hovered != *hovered {
                    s.notice_hovered = *hovered;
                    cx.notify();
                }
            }));
        if crate::platform::prefers_reduced_motion() {
            return if toast && notice.leaving.is_some() {
                div().into_any_element()
            } else {
                card.into_any_element()
            };
        }
        if !toast {
            let fade = self.notice_fades.get(&id).copied().unwrap_or_default();
            return card
                .with_animation(
                    SharedString::from(format!("notice-enter-{id}-{fade}")),
                    Animation::new(FADE_IN).with_easing(ease_standard),
                    |element, delta| element.opacity(delta),
                )
                .into_any_element();
        }
        match notice.leaving {
            None => card.with_animation(
                SharedString::from(format!("notice-in-{id}")),
                Animation::new(FADE_IN).with_easing(ease_standard),
                |element, delta| element.opacity(delta).top(px(6. * (1. - delta))),
            ),
            Some(_) => card.with_animation(
                SharedString::from(format!("notice-out-{id}")),
                Animation::new(TOAST_FADE_OUT).with_easing(ease_standard),
                |element, delta| element.opacity(1. - delta).top(px(4. * delta)),
            ),
        }
        .into_any_element()
    }
    fn render_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let notices = self.notice_list();
        let live = notices.iter().map(|notice| notice.id).collect::<BTreeSet<_>>();
        self.notice_fades.retain(|id, _| live.contains(id));
        let mut raised = Vec::new();
        for id in live {
            if !self.notice_fades.contains_key(&id) {
                raised.push(id);
            }
        }
        for id in raised {
            self.next_fade += 1;
            self.notice_fades.insert(id, self.next_fade);
        }
        let window_width = f64::from(window.viewport_size().width);
        let raw_left = if self.panels_hidden || self.home || self.presenting() {
            12.
        } else {
            tool_strip_inset(self.show_rulers) as f64 + 52.
        };
        let raw_right = if self.home || self.presenting() {
            12.
        } else {
            self.right_inset(window_width)
        };
        let (left_inset, right_inset) = if window_width - raw_left - raw_right >= 200. {
            (raw_left as f32, raw_right as f32)
        } else {
            (12., 12.)
        };
        let top = notices
            .iter()
            .filter(|notice| !notice.toast())
            .max_by_key(|notice| notice.rank())
            .cloned();
        if let Some(notice) = top {
            return div()
                .absolute()
                .top(px(TOP as f32 + crate::theme::SPACE_3))
                .left(px(left_inset))
                .right(px(right_inset))
                .px(px(crate::theme::SPACE_4))
                .flex()
                .justify_center()
                .child(
                    crate::ui::isolate_floating(
                        div()
                            .id("top-notice-card")
                            .min_w(px(0.))
                            .max_w(px(620.))
                            .flex()
                            .child(self.notice_row(&notice, window, cx)),
                    ),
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
        if toasts.is_empty() {
            return div();
        }
        let mut stack = div()
            .absolute()
            .bottom(px(96.))
            .left(px(left_inset))
            .right(px(right_inset))
            .px(px(crate::theme::SPACE_4))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
        for notice in toasts {
            stack = stack.child(
                crate::ui::isolate_floating_div(
                    div()
                        .max_w(px(480.))
                        .flex()
                        .child(self.notice_row(&notice, window, cx)),
                ),
            );
        }
        stack
    }
    fn recovery_banner(&self, cx: &Context<Self>) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let Some((project_id, path)) = self.pending_recovery.clone() else {
            return div().into_any_element();
        };
        let busy = self.native_busy || !self.pending.is_empty();
        let mut actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
        if self.recovery_confirm {
            actions = actions
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .child("Discard recovered changes?"),
                )
                .child(
                    recovery_button(
                        "recovery-discard",
                        "Discard recovered changes",
                        RecoveryTone::Danger,
                        busy,
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.native_busy || !s.pending.is_empty() {
                            return;
                        }
                        s.recovery_confirm = false;
                        s.invoke(
                            "open_project",
                            json!({"folder":false,"path":path,"discardRecovery":true}),
                            cx,
                        );
                    })),
                )
                .child(
                    recovery_button("recovery-cancel", "Cancel", RecoveryTone::Plain, busy, cx)
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.native_busy || !s.pending.is_empty() {
                                return;
                            }
                            s.recovery_confirm = false;
                            cx.notify();
                        })),
                );
        } else {
            actions = actions
                .child(
                    recovery_button(
                        "recovery-recover",
                        "Recover",
                        RecoveryTone::Primary,
                        busy,
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.native_busy || !s.pending.is_empty() {
                            return;
                        }
                        s.invoke("recover_project", json!({"projectId":project_id}), cx)
                    })),
                )
                .child(
                    recovery_button(
                        "recovery-open-saved",
                        "Open saved version",
                        RecoveryTone::Plain,
                        busy,
                        cx,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.native_busy || !s.pending.is_empty() {
                            return;
                        }
                        s.recovery_confirm = true;
                        cx.notify();
                    })),
                );
        }
        actions = actions.child(
            crate::ui::close_button("recovery-dismiss", cx).on_click(cx.listener(
                |s, _, _, cx| {
                    s.pending_recovery = None;
                    s.recovery_confirm = false;
                    cx.notify();
                },
            )),
        );
        let row = div()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_4))
            .min_w(px(0.))
            .py(px(crate::theme::SPACE_2))
            .px(px(crate::theme::SPACE_4))
            .rounded(px(crate::theme::RADIUS_LG))
            .border_1()
            .border_color(t.notice_warning_border)
            .bg(t.warning_tint)
            .text_color(t.warning)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    .child("Unsaved changes from an earlier session"),
            )
            .child(actions);
        let banner = div()
            .id("recovery-banner")
            .occlude()
            .absolute()
            .top(px(TOP as f32))
            .left_0()
            .w_full()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .child(
                div()
                    .px(px(crate::theme::SPACE_5))
                    .py(px(crate::theme::SPACE_3))
                    .child(row),
            );
        banner.into_any_element()
    }
    fn save_conflict_banner(&self, cx: &Context<Self>) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let Some(conflict) = self.save_conflict.clone() else {
            return div().into_any_element();
        };
        let file = conflict["fileName"].as_str().unwrap_or_default();
        let sentence = match conflict["kind"].as_str() {
            Some("changed") => format!("“{file}” changed on disk."),
            Some("differentProject") => format!("“{file}” belongs to another project."),
            _ => "This file cannot be replaced.".to_owned(),
        };
        let mut actions = notice_actions();
        let token = conflict["token"].clone();
        actions = actions.child(
            notice_button("save-conflict-copy".into(), "Save as copy", true, cx).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.save_conflict = None;
                    s.invoke(
                        "resolve_save_conflict",
                        json!({"token":token,"choice":"copy"}),
                        cx,
                    )
                }),
            ),
        );
        if conflict["canReplace"] == true {
            let token = conflict["token"].clone();
            actions = actions.child(
                notice_button("save-conflict-replace".into(), "Replace it", false, cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.save_conflict = None;
                        s.invoke(
                            "resolve_save_conflict",
                            json!({"token":token,"choice":"replace"}),
                            cx,
                        )
                    }),
                ),
            );
        }
        let token = conflict["token"].clone();
        actions = actions.child(
            crate::ui::close_button("save-conflict-dismiss", cx).on_click(cx.listener(
                move |s, _, _, cx| {
                    s.save_conflict = None;
                    s.cache.remove("close-after-save");
                    s.cache.remove("quit-save-queue");
                    s.invoke(
                        "resolve_save_conflict",
                        json!({"token":token,"choice":"cancel"}),
                        cx,
                    )
                },
            )),
        );
        let row = div()
            .flex()
            .items_center()
            .gap(px(1.))
            .min_w(px(0.))
            .min_h(px(crate::theme::CONTROL_MD + crate::theme::POPUP_PADDING * 2. + 2.))
            .my(px(crate::theme::SPACE_3))
            .mx(px(crate::theme::SPACE_5))
            .p(px(crate::theme::POPUP_PADDING))
            .border_1()
            .border_color(t.border)
            .rounded(px(crate::theme::RADIUS_XL))
            .bg(t.surface_raised)
            .shadow(t.shadow_2())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .px(px(crate::theme::SPACE_3))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.text)
                    .child(sentence),
            )
            .child(actions);
        let banner = div()
            .id("save-conflict-banner")
            .occlude()
            .absolute()
            .top(px(TOP as f32))
            .left_0()
            .w_full()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .child(
                div()
                    .px(px(crate::theme::SPACE_5))
                    .py(px(crate::theme::SPACE_4))
                    .child(row),
            );
        banner.into_any_element()
    }

    fn render_panel(
        &mut self,
        panel: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if panel == "menu" {
            return self.render_menu_dropdown(window, cx).into_any_element();
        }
        if panel == "settings" {
            return self.render_settings(window, cx);
        }
        if panel == "insert" {
            return self.render_insert_popover(window, cx);
        }
        let rect = self.panel_rect(panel, window);
        let compact_history = panel == "generation"
            && self.cache.contains_key("request-history-selection")
            && request_history_panel::compact_history(rect.height);
        let header = self.surface_header(
            panel,
            rect,
            match panel {
                "style" => "Style guide",
                "generation" => "Request history",
                "history" => "Version history",
                "export" => "Export",
                "import" => "Import",
                "project" => "Project brief",
                "grid" => "Snap settings",
                "rules" => "Design rules",
                "help" => "Keyboard shortcuts",
                "updates" => "Updates",
                "layout" => "Layout",
                "styles" => "Styles",
                "edit" => "Edit and arrange",
                "views" => "Saved views",
                "insert" => "Insert",
                "assets" => "Assets",
                "rename" => "Rename project",
                _ => "Desegnos",
            },
            cx,
        );
        let mut body = div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .overflow_hidden();
        if panel == "project" {
            body = body.child(self.brief_tabs(cx));
        }
        let mut content = div()
            .id(if panel == "generation" && self.cache.contains_key("request-history-selection") {
                ElementId::from("request-detail-scroll")
            } else {
                ElementId::from((ElementId::from("panel-content"), panel))
            })
            .w_full()
            .min_w(px(0.))
            .flex_none()
            .p(px(if compact_history { crate::theme::SPACE_4 } else { crate::theme::SPACE_6 }))
            .flex()
            .flex_col()
            .gap(px(if compact_history { crate::theme::SPACE_4 } else { crate::theme::SPACE_6 }));
        let mut footer: Option<AnyElement> = None;
        match panel {
            "linked" => content = self.linked_panel(content, window, cx),
            "generation" => {
                let (top_bar, body_content, reply_footer) =
                    self.request_history_panel(content, rect, window, cx);
                if let Some(top_bar) = top_bar {
                    body = body.child(
                        div()
                            .flex_none()
                            .w_full()
                            .px(px(crate::theme::SPACE_6))
                            .py(px(crate::theme::SPACE_3))
                            .border_b_1()
                            .border_color(crate::theme::tokens(cx).border_soft)
                            .bg(crate::theme::tokens(cx).surface_raised)
                            .child(top_bar),
                    );
                }
                content = body_content;
                footer = reply_footer;
            }
            "link" => content = self.link_panel(content, cx),
            "import" => content = self.import_panel(content, window, cx),
            "views" => content = self.saved_views_panel(content, window, cx),
            "assets" => { let (assets, navigation) = self.assets_panel(content, window, cx); content=assets; footer=navigation; },
            "layout" => content = self.layout_panel(content, window, cx),
            "styles" => content = self.styles_panel(content, window, cx),
            "grid" => content = self.grid_panel(content, window, cx),
            "rules" => content = self.rules_panel(content, window, cx),
            "edit" => content = self.edit_panel(content, cx),
            "history" => content = self.history_panel(content, window, cx),
            "project" => content = self.project_panel(content, window, cx),
            "export" => {
                let (body_content, action_footer) = self.export_panel(content, window, cx);
                content = body_content;
                footer = Some(action_footer);
            }
            "style" => content = self.style_guide_panel(content, window, cx),
            "help" => {
                let t = crate::theme::tokens(cx);
                let bindings = super::actions::keymap()
                    .iter()
                    .filter(|binding| binding["sheet"]!=false&&!super::actions::shortcut_label(binding["action"].as_str().unwrap_or_default()).is_empty())
                    .cloned()
                    .collect::<Vec<_>>();
                for group in [
                    "Tools",
                    "Edit",
                    "Arrange",
                    "Selection",
                    "View",
                    "Run",
                    "File",
                    "Help",
                ] {
                    let items = bindings
                        .iter()
                        .filter(|binding| binding["group"] == group)
                        .cloned()
                        .collect::<Vec<_>>();
                    if items.is_empty() {
                        continue;
                    }
                    let mut section = div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(
                            crate::ui::section_label(group, cx)
                                .mb(px(crate::theme::SPACE_2)),
                        );
                    for binding in items {
                        section = section.child(
                            div()
                                .w_full()
                                .min_h(px(crate::theme::CONTROL_SM))
                                .py(px(crate::theme::SPACE_2))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(crate::theme::SPACE_4))
                                .border_b_1()
                                .border_color(t.border_soft)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .truncate()
                                        .whitespace_nowrap()
                                        .text_size(px(crate::theme::TEXT_SM))
                                        .text_color(t.text)
                                        .child(
                                            binding["label"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .to_owned(),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(crate::theme::TEXT_XS))
                                        .text_color(t.muted)
                                        .whitespace_nowrap()
                                        .child(
                                            super::actions::shortcut_label(binding["action"].as_str().unwrap_or_default()),
                                        ),
                                ),
                        );
                    }
                    content = content.child(section);
                }
                content = content.child(
                    div()
                        .text_size(px(crate::theme::TEXT_SM))
                        .line_height(px(17.))
                        .text_color(t.muted)
                        .child("Hold Space while dragging to pan. Alt+drag duplicates the selected layers. Escape stops Play, closes a preview, or cancels the current gesture."),
                );
            }
            "rename" => {
                let name = self.session.project().name.clone();
                let fresh = !self.fields.contains("rename-project");
                let input = self.fields.state(
                    "rename-project",
                    name.clone(),
                    FieldMode::Single,
                    window,
                    cx,
                );
                content = content.child(self.fields.input(
                    "rename-project",
                    "Project name",
                    name,
                    FieldMode::Single,
                    window,
                    cx,
                ));
                footer = Some(
                    crate::ui::primary_button(
                        "rename-project-submit",
                        "Rename project",
                        cx,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        let name = s.fields.value("rename-project", cx).trim().to_owned();
                        if !name.is_empty() {
                            s.execute(Command::RenameProject { name }, cx);
                        }
                    }))
                    .into_any_element(),
                );
                if fresh {
                    cx.subscribe_in(&input, window, |s, _, event, _, cx| {
                        if !matches!(event, InputEvent::PressEnter { secondary: false }) {
                            return;
                        }
                        let name = s.fields.value("rename-project", cx).trim().to_owned();
                        if !name.is_empty() {
                            s.execute(Command::RenameProject { name }, cx);
                        }
                    })
                    .detach();
                    input.update(cx, |input, cx| input.focus(window, cx));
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
                                s.cache.remove("identity-unavailable");
                                s.invoke("get_identity_analysis", json!({}), cx);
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
                    content = content.child(selectable_text("release-notes", notes, window, cx).text_sm());
                }
            }
            _ => {}
        }
        body = body.child(
            div().id(("panel-scroll", usize::from(panel == "generation" && self.cache.contains_key("request-history-selection"))))
                .flex_1().min_h(px(0.)).overflow_y_scroll()
                .when(panel=="assets", |body|body.track_scroll(&self.asset_scroll))
                .child(content),
        );
        if let Some(footer) = footer {
            body = body.child(
                div()
                    .flex_none()
                    .w_full()
                    .px(px(crate::theme::SPACE_6))
                    .py(px(if compact_history { crate::theme::SPACE_2 } else { crate::theme::SPACE_4 }))
                    .border_t_1()
                    .border_color(crate::theme::tokens(cx).border_soft)
                    .bg(crate::theme::tokens(cx).surface_raised)
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(crate::theme::SPACE_2))
                    .child(footer),
            );
        }
        self.floating_card(
            panel,
            rect,
            true,
            div().size_full().flex().flex_col().child(header).child(body),
            cx,
        ).into_any_element()
    }

    fn panel_rect(&self, panel: &'static str, window: &Window) -> Rect {
        let viewport = window.viewport_size();
        let vw = f64::from(viewport.width);
        let vh = f64::from(viewport.height);
        let (width, height) = match panel {
            "generation" => {
                let max_h = (vh - TOP - f64::from(crate::theme::STATUS_BAR_HEIGHT) - 24.).max(440.);
                (380., 600.0_f64.min(max_h))
            }
            "request" => (340., 440.),
            "settings" => (640., 600.),
            "grid" => {
                let guide_rows = self.ruler_guides().count().min(6) as f64;
                let extra_guides = if guide_rows > 0. {
                    12. + guide_rows * 36.
                } else {
                    0.
                };
                let max_h = (vh - TOP - f64::from(crate::theme::STATUS_BAR_HEIGHT) - 24.).max(320.);
                (380., (660. + extra_guides).min(max_h))
            }
            "rename" | "edit" => (380., 300.),
            "export" | "history" | "views" | "insert" => (400., 400.),
            _ => (400., 550.),
        };
        let mut default = Rect {
            x: vw - self.panel_right(vw) - width - 12.,
            y: TOP + 12.,
            width,
            height,
        };
        if panel == "settings" {
            default.x = (vw - width) / 2.;
            default.y = (vh - height) / 2.;
        }
        if panel == "generation" && !self.home {
            let anchor = self.selection().first()
                .and_then(|h| self.request_target_rect(&desegnos_core::RequestTarget::Element {
                    page: h.page, size: Some(h.size), id: h.element.id,
                }))
                .or_else(|| {
                    let (page, size) = self.boundary?;
                    let page = self.session.project().page(page).ok()?;
                    page.sizes.iter().find(|s| s.id == size).map(|size| size.rect())
                })
                .or_else(|| self.session.project().pages.first()?.sizes.first().map(|s| s.rect()));
            let [x, y, z] = self.camera;
            let min_left = LEFT + 12.;
            let min_top = TOP + 12.;
            let max_left = default.x.max(min_left);
            let max_top = (vh - f64::from(crate::theme::STATUS_BAR_HEIGHT) - height - 12.).max(min_top);
            (default.x, default.y) = anchor.map_or((min_left, min_top), |r| {
                let left = x + r.x * z;
                let right = left + r.width * z;
                let top = y + r.y * z;
                let bottom = top + r.height * z;
                if right + 12. <= max_left {
                    (right + 12., top.clamp(min_top, max_top))
                } else if left - width - 12. >= min_left {
                    (left - width - 12., top.clamp(min_top, max_top))
                } else if bottom + 12. <= max_top {
                    (left.clamp(min_left, max_left), bottom + 12.)
                } else if top - height - 12. >= min_top {
                    (left.clamp(min_left, max_left), top - height - 12.)
                } else {
                    (min_left, min_top)
                }
            });
        }
        self.floating.rect(panel, default, window)
    }

    fn surface_header(&self, panel: &'static str, rect: Rect, title: &str, cx: &Context<Self>) -> Div {
        let header = Self::pane_header(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(crate::theme::TEXT_MD))
                .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                .text_color(crate::theme::tokens(cx).text)
                .child(title.to_owned()),
            crate::ui::close_button("close-panel", cx)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, window, cx| {
                    s.on_close_request_history_panel();
                    s.panel = None;
                    if s.input_router.floating_panel_drag().is_some() {
                    s.input_router.take_gesture();
                }
                    window.focus(&s.focus);
                    cx.notify();
                })),
            cx,
        );
        self.floating_header(header, panel, rect, cx)
    }

    fn pane_header(title: Div, close: Stateful<Div>, cx: &Context<Self>) -> Div {
        let t = crate::theme::tokens(cx);
        div()
            .h(px(36.))
            .min_h(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_4))
            .px(px(crate::theme::SPACE_4))
            .border_b_1()
            .border_color(t.border_soft)
            .bg(t.surface_header)
            .child(title)
            .child(close)
    }

    fn render_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = crate::theme::tokens(cx);
        let section = self.settings_section;
        let rect = self.panel_rect("settings", window);
        let content = div()
            .id(SharedString::from(format!("settings-content-{}", section.slug())))
            .flex_none()
            .min_w(px(0.))
            .p(px(crate::theme::SPACE_6))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_5));
        let content = match section {
            SettingsSection::General => self.general_settings_panel(content, window, cx),
            SettingsSection::Appearance => self.appearance_settings_panel(content, cx),
            SettingsSection::Ai => self.ai_settings_panel(content, window, cx),
            SettingsSection::WebSearch => self.web_search_panel(content, window, cx),
            SettingsSection::Mcp => self.mcp_settings_panel(content, window, cx),
        };
        let header = Self::pane_header(
            div().flex_1().min_w(px(0.)).truncate()
                .text_size(px(crate::theme::TEXT_LG))
                .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                .text_color(t.text)
                .child("Settings"),
            crate::ui::close_button("close-settings", cx)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|s, _, window, cx| {
                    s.clear_settings_credentials();
                    s.panel = None;
                    if s.input_router.floating_panel_drag().is_some() {
                    s.input_router.take_gesture();
                }
                    window.focus(&s.focus);
                    cx.notify();
                })),
            cx,
        );
        let header = self.floating_header(header, "settings", rect, cx);
        let settings_slugs: Vec<&str> = SettingsSection::ALL.iter().map(|s| s.slug()).collect();
        let active_settings_idx = SettingsSection::ALL
            .iter()
            .position(|&t| t == section)
            .unwrap_or(0);
        let settings_disabled = vec![false; SettingsSection::ALL.len()];
        let (settings_handles, settings_disabled_rc) = self.roving_handles(
            "settings-tabs",
            &settings_slugs,
            active_settings_idx,
            &settings_disabled,
            cx,
        );
        let mut tabs = div()
            .flex()
            .flex_wrap()
            .gap(px(2.))
            .flex_none()
            .border_b_1()
            .border_color(t.border_soft)
            .px(px(crate::theme::SPACE_6));
        for (idx, tab) in SettingsSection::ALL.into_iter().enumerate() {
            let btn = crate::ui::tab(
                SharedString::from(format!("settings-tab-{}", tab.slug())),
                tab.label(),
                tab == section,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.open_settings(tab, cx);
            }));
            tabs = tabs.child(Self::attach_roving_keys(
                btn,
                idx,
                settings_handles.clone(),
                settings_disabled_rc.clone(),
                |s, target, _, cx| {
                    if let Some(&sec) = SettingsSection::ALL.get(target) {
                        s.open_settings(sec, cx);
                    }
                },
                cx,
            ));
        }
        let scroll = div()
            .id(SharedString::from(format!("settings-scroll-{}", section.slug())))
            .flex_1().min_h(px(0.)).overflow_y_scroll()
            .child(content);
        modal_scrim()
            .occlude()
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if !e.keystroke.modifiers.modified() && e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    s.clear_settings_credentials();
                    s.panel = None;
                    if s.input_router.floating_panel_drag().is_some() {
                        s.input_router.take_gesture();
                    }
                    window.focus(&s.focus);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, window, cx| {
                cx.stop_propagation();
                s.clear_settings_credentials();
                s.panel = None;
                if s.input_router.floating_panel_drag().is_some() {
                    s.input_router.take_gesture();
                }
                window.focus(&s.focus);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.floating_card(
                "settings",
                rect,
                true,
                div().size_full().flex().flex_col().child(header).child(tabs).child(scroll),
                cx,
            ))
            .into_any_element()

    }

    fn mcp_settings_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let settings = self.cache.get("mcp-settings").cloned().unwrap_or(Value::Null);
        let enabled = settings["enabled"].as_bool().unwrap_or(false);
        let running = settings["running"].as_bool().unwrap_or(false);
        let url = settings["url"].as_str().map(str::to_owned);
        let token = settings["token"].as_str().map(str::to_owned);
        let stdio_path = settings["stdioBinaryPath"]
            .as_str()
            .unwrap_or("desegnos-mcp")
            .to_owned();
        let tool_count = settings["toolCount"].as_u64().unwrap_or(0);
        let error = settings["error"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.cache
                    .get("mcp-settings-error")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_owned);
        let busy = self.mcp_toggle_busy();
        let status_text = if running {
            format!("Running on localhost ({tool_count} tools available)")
        } else if error.is_some() {
            "Could not start".to_owned()
        } else if enabled || busy {
            "Starting…".to_owned()
        } else {
            "Disabled".to_owned()
        };

        content = content
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_1))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                            .text_color(t.text)
                            .child("Live Editor MCP Server"),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Connect external coding and design agents directly to the open Desegnos canvas over localhost HTTP or the desegnos-mcp stdio bridge."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(if running { t.text } else { t.muted })
                            .child(status_text),
                    )
                    .child(self.focusable_panel_button(
                        "mcp-toggle-enabled",
                        if running { "Disable MCP" } else { "Enable MCP" },
                        !running,
                        busy,
                        move |s, _, cx| {
                            s.toggle_mcp_enabled(cx);
                        },
                        cx,
                    )),
            );

        if let Some(err) = error {
            content = content.child(
                selectable_text("mcp-settings-error-text", &err, window, cx)
                    .text_sm()
                    .text_color(t.danger),
            );
        }

        if let (Some(url_str), Some(token_str)) = (url, token) {
            let http_config = serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "desegnos": {
                        "url": url_str,
                        "headers": {
                            "Authorization": format!("Bearer {token_str}")
                        }
                    }
                }
            }))
            .unwrap_or_default();
            let stdio_config = serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "desegnos": {
                        "command": stdio_path
                    }
                }
            }))
            .unwrap_or_default();
            let http_copied = self
                .cache
                .get("mcp-http-copied")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let stdio_copied = self
                .cache
                .get("mcp-stdio-copied")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            content = content
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_2))
                        .p(px(crate::theme::SPACE_3))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_muted)
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child("Streamable HTTP endpoint"),
                        )
                        .child(
                            selectable_text("mcp-url-value", &url_str, window, cx)
                                .text_sm()
                                .text_color(t.text),
                        )
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child("Bearer token"),
                        )
                        .child(
                            selectable_text("mcp-token-value", &token_str, window, cx)
                                .text_xs()
                                .text_color(t.text),
                        )
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child("Stdio bridge executable"),
                        )
                        .child(
                            selectable_text("mcp-stdio-path", &stdio_path, window, cx)
                                .text_xs()
                                .text_color(t.text),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(crate::theme::SPACE_2))
                        .child(self.focusable_panel_button(
                            "mcp-copy-stdio-config",
                            if stdio_copied { "Copied stdio config" } else { "Copy stdio config" },
                            true,
                            false,
                            move |s, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(stdio_config.clone()));
                                s.cache.insert("mcp-stdio-copied".into(), json!(true));
                                cx.spawn(async move |view, cx| {
                                    Timer::after(Duration::from_millis(1600)).await;
                                    let _ = view.update(cx, |s, cx| {
                                        s.cache.remove("mcp-stdio-copied");
                                        cx.notify();
                                    });
                                })
                                .detach();
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(self.focusable_panel_button(
                            "mcp-copy-http-config",
                            if http_copied { "Copied HTTP config" } else { "Copy HTTP config" },
                            false,
                            false,
                            move |s, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(http_config.clone()));
                                s.cache.insert("mcp-http-copied".into(), json!(true));
                                cx.spawn(async move |view, cx| {
                                    Timer::after(Duration::from_millis(1600)).await;
                                    let _ = view.update(cx, |s, cx| {
                                        s.cache.remove("mcp-http-copied");
                                        cx.notify();
                                    });
                                })
                                .detach();
                                cx.notify();
                            },
                            cx,
                        ))
                        .child(self.focusable_panel_button(
                            "mcp-rotate-token",
                            "Regenerate token",
                            false,
                            busy,
                            move |s, _, cx| {
                                s.invoke("rotate_mcp_token", json!({}), cx);
                            },
                            cx,
                        )),
                );
        }
        content
    }

    fn saved_views_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let views = self.session.project().views.clone();
        if views.is_empty() {
            content = content.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child("No saved views yet. Save the current camera position to jump back quickly."),
            );
        } else {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2));
            for view in views {
                let id = view.id;
                let id_str = id.to_string();
                let renaming = self
                    .cache
                    .get("views-panel-rename")
                    .and_then(Value::as_str)
                    == Some(id_str.as_str());
                let mut row = div()
                    .w_full()
                    .min_h(px(crate::theme::CONTROL_MD))
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border_soft)
                    .bg(t.surface_raised)
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2));
                if renaming {
                    let key = "views-panel-rename-input";
                    let fresh = !self.fields.contains(key);
                    let state = self.fields.state(
                        key,
                        view.name.clone(),
                        FieldMode::Single,
                        window,
                        cx,
                    );
                    if fresh {
                        state.update(cx, |input, cx| input.focus(window, cx));
                        let expected = id_str.clone();
                        cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
                            if matches!(event, InputEvent::Blur)
                                || matches!(event, InputEvent::PressEnter { secondary: false })
                            {
                                if s.cache
                                    .get("views-panel-rename")
                                    .and_then(Value::as_str)
                                    != Some(expected.as_str())
                                {
                                    return;
                                }
                                let name = input.read(cx).value().trim().to_owned();
                                s.cache.remove("views-panel-rename");
                                s.fields.reset(key);
                                if !name.is_empty() {
                                    s.rename_saved_view(id, name, cx);
                                }
                                window.focus(&s.focus);
                                cx.notify();
                            }
                        })
                        .detach();
                    }
                    row = row.child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .capture_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape" {
                                    cx.stop_propagation();
                                    s.cache.remove("views-panel-rename");
                                    s.fields.reset(key);
                                    window.focus(&s.focus);
                                    cx.notify();
                                }
                            }))
                            .child(crate::ui::field_input(&state, cx)),
                    );
                } else {
                    let jump_x = view.x;
                    let jump_y = view.y;
                    let jump_zoom = view.zoom;
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("view-label-{id}")))
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(t.text)
                            .cursor_pointer()
                            .child(view.name.clone())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.camera = [jump_x + LEFT, jump_y + TOP, jump_zoom];
                                s.panel = None;
                                cx.notify();
                            })),
                    );
                }
                let mut row_actions = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(crate::theme::SPACE_1));
                if !renaming {
                    let rename_id = id_str.clone();
                    row_actions = row_actions
                        .child(
                            crate::ui::icon_button_sm(
                                SharedString::from(format!("view-go-{id}")),
                                "arrow-right",
                                cx,
                            )
                            .tooltip(crate::ui::tip("Go to view"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.camera = [view.x + LEFT, view.y + TOP, view.zoom];
                                s.panel = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::button(
                                SharedString::from(format!("view-rename-{id}")),
                                "Rename",
                                cx,
                            )
                            .h(px(crate::theme::CONTROL_SM))
                            .min_h(px(crate::theme::CONTROL_SM))
                            .px(px(crate::theme::SPACE_3))
                            .text_size(px(crate::theme::TEXT_XS))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.fields.reset("views-panel-rename-input");
                                s.cache.insert("views-panel-rename".into(), json!(rename_id));
                                cx.notify();
                            })),
                        );
                }
                row_actions = row_actions.child(
                    crate::ui::icon_button_sm(
                        SharedString::from(format!("view-remove-{id}")),
                        "trash",
                        cx,
                    )
                    .tooltip(crate::ui::tip("Delete view"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(Command::RemoveNamedView { view_id: id }, cx);
                    })),
                );
                row = row.child(row_actions);
                list = list.child(row);
            }
            content = content.child(list);
        }
        content.child(div().flex().child(self.button(
            "save-current-view",
            "Save current view",
            |s, _, cx| s.save_view("", cx),
            cx,
        )))
    }

    pub(super) fn project_find_open(&self) -> bool {
        self.cache
            .get("project-find-open")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub(super) fn open_project_find_replace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_transient_overlays(cx);
        self.input_router.overlays.close_palette();
        self.cache.insert("project-find-open".into(), json!(true));
        if let Some(input) = self.fields.existing_state("project-find-query") {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn close_project_find_replace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cache.remove("project-find-open");
        window.focus(&self.focus);
        cx.notify();
    }

    fn jump_to_find_match(
        &mut self,
        found: desegnos_core::ProjectFindMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_properties(cx);
        let target_size = found.size_id.or_else(|| {
            self.session
                .project()
                .page(found.page_id)
                .ok()
                .and_then(|page| page.sizes.first())
                .map(|size| size.id)
        });
        if let Some(size_id) = target_size {
            self.additional.clear();
            self.selected_items.clear();
            self.reference = None;
            self.pointer = None;
            self.boundary = Some((found.page_id, size_id));
            if let Some(element_id) = found.element_id {
                self.selected = Some((found.page_id, element_id, size_id));
                let rect = self
                    .hits
                    .iter()
                    .find(|hit| {
                        hit.page == found.page_id
                            && hit.size == size_id
                            && hit.element.id == element_id
                    })
                    .map(|hit| hit.rect)
                    .or_else(|| {
                        self.session
                            .project()
                            .page(found.page_id)
                            .ok()
                            .and_then(|page| page.size(size_id))
                            .map(|size| size.rect())
                    });
                if let Some(rect) = rect {
                    self.camera = self.fit_camera(window, rect);
                }
            } else {
                self.selected = None;
                if let Some(rect) = self
                    .session
                    .project()
                    .page(found.page_id)
                    .ok()
                    .and_then(|page| page.size(size_id))
                    .map(|size| size.rect())
                {
                    self.camera = self.fit_camera(window, rect);
                }
            }
        }
        self.close_project_find_replace(window, cx);
    }

    fn render_project_find_replace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.fields.contains("project-find-query") {
            let input = self.fields.state(
                "project-find-query",
                "",
                FieldMode::Single,
                window,
                cx,
            );
            input.update(cx, |input, cx| {
                input.set_placeholder("Find text, URL, or colour", window, cx);
                input.focus(window, cx);
            });
            cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        if !self.fields.contains("project-find-replace") {
            let input = self.fields.state(
                "project-find-replace",
                "",
                FieldMode::Single,
                window,
                cx,
            );
            input.update(cx, |input, cx| {
                input.set_placeholder("Replace with", window, cx);
            });
            cx.subscribe_in(&input, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let find_input = self.fields.state(
            "project-find-query",
            "",
            FieldMode::Single,
            window,
            cx,
        );
        let replace_input = self.fields.state(
            "project-find-replace",
            "",
            FieldMode::Single,
            window,
            cx,
        );
        let query = self.fields.value("project-find-query", cx);
        let query_empty = query.trim().is_empty();
        let replacement = self.fields.value("project-find-replace", cx);
        let scope = project_find_scope_from_cache(&self.cache);
        let case_sensitive = self
            .cache
            .get("project-find-case")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let matches = if query_empty {
            Vec::new()
        } else {
            desegnos_core::project_find_matches(
                self.session.project(),
                &query,
                scope,
                case_sensitive,
            )
        };
        let match_count = matches.len();
        let t = crate::theme::tokens(cx);

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(px(crate::theme::SPACE_6))
            .py(px(crate::theme::SPACE_4))
            .border_b_1()
            .border_color(t.border_soft)
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_MD))
                    .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    .text_color(t.text)
                    .child("Find and replace"),
            )
            .child(
                crate::ui::close_button("project-find-close", cx).on_click(cx.listener(
                    |s, _, window, cx| {
                        s.close_project_find_replace(window, cx);
                    },
                )),
            );

        let find_keys: Vec<&str> = PROJECT_FIND_SCOPES.iter().map(|(v, _)| *v).collect();
        let active_find_idx = PROJECT_FIND_SCOPES
            .iter()
            .position(|(v, _)| *v == scope)
            .unwrap_or(0);
        let find_disabled = vec![false; PROJECT_FIND_SCOPES.len()];
        let (find_handles, find_disabled_rc) = self.roving_handles(
            "project-find-scope",
            &find_keys,
            active_find_idx,
            &find_disabled,
            cx,
        );
        let mut scope_track = crate::ui::segmented_track(cx).flex_1();
        for (idx, (value, label)) in PROJECT_FIND_SCOPES.into_iter().enumerate() {
            let selected = scope == value;
            let btn = crate::ui::segmented_button(
                SharedString::from(format!("project-find-scope-{value}")),
                label,
                selected,
                crate::theme::CONTROL_SM,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.cache.insert("project-find-scope".into(), json!(value));
                cx.notify();
            }));
            scope_track = scope_track.child(Self::attach_roving_keys(
                btn,
                idx,
                find_handles.clone(),
                find_disabled_rc.clone(),
                |s, target, _, cx| {
                    if let Some((val, _)) = PROJECT_FIND_SCOPES.get(target) {
                        s.cache.insert("project-find-scope".into(), json!(val));
                        cx.notify();
                    }
                },
                cx,
            ));
        }

        let controls = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .px(px(crate::theme::SPACE_6))
            .py(px(crate::theme::SPACE_4))
            .border_b_1()
            .border_color(t.border_soft)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .w(px(56.))
                            .flex_none()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Find"),
                    )
                    .child(div().flex_1().min_w(px(0.)).child(Input::new(&find_input).small())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .w(px(56.))
                            .flex_none()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Replace"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .child(Input::new(&replace_input).small()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_4))
                    .child(scope_track)
                    .child(
                        crate::ui::check_row(
                            "project-find-case",
                            "Match case",
                            case_sensitive,
                            cx,
                        )
                        .flex_none()
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cache
                                .insert("project-find-case".into(), json!(!case_sensitive));
                            cx.notify();
                        })),
                    ),
            );

        let mut list = div()
            .id("project-find-results")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(crate::theme::SPACE_2));

        if query_empty {
            list = list.child(
                div()
                    .p(px(crate::theme::SPACE_4))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child("Enter text, a URL, or a hex colour to search across all pages and layouts."),
            );
        } else if matches.is_empty() {
            list = list.child(
                div()
                    .p(px(crate::theme::SPACE_4))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child(format!("No matches for \"{}\".", query.trim())),
            );
        } else {
            const MAX_SHOWN: usize = 200;
            for (index, item) in matches.iter().take(MAX_SHOWN).enumerate() {
                let preview = truncate_preview(&item.preview, 96);
                let target = item.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("project-find-row-{index}")))
                        .w_full()
                        .px(px(crate::theme::SPACE_4))
                        .py(px(crate::theme::SPACE_2))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus(move |d| d.border_color(t.accent))
                        .hover(move |d| d.bg(t.surface_muted))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            s.jump_to_find_match(target.clone(), window, cx);
                        }))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(crate::theme::SPACE_3))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .truncate()
                                        .text_size(px(crate::theme::TEXT_XS))
                                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                                        .text_color(t.text)
                                        .child(item.location.clone()),
                                )
                                .child(crate::ui::badge(item.field, cx).flex_none()),
                        )
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child(preview),
                        ),
                );
            }
            if match_count > MAX_SHOWN {
                list = list.child(
                    div()
                        .px(px(crate::theme::SPACE_4))
                        .py(px(crate::theme::SPACE_2))
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child(format!(
                            "Showing first {MAX_SHOWN} of {match_count} matches."
                        )),
                );
            }
        }

        let can_replace = !query_empty && match_count > 0;
        let replace_btn = crate::ui::primary_button("project-find-replace-all", "Replace all", cx);
        let replace_btn = if can_replace {
            let scope_owned = scope.to_owned();
            replace_btn.on_click(cx.listener(move |s, _, _, cx| {
                if s.execute_edit_commands(
                    vec![Command::ProjectFindReplace {
                        query: query.clone(),
                        replacement: replacement.clone(),
                        scope: scope_owned.clone(),
                        case_sensitive,
                    }],
                    cx,
                ) {
                    s.set_notice(
                        &format!(
                            "Replaced {match_count} {}",
                            if match_count == 1 { "match" } else { "matches" }
                        ),
                        false,
                        cx,
                    );
                }
                cx.notify();
            }))
        } else {
            crate::ui::disabled(replace_btn)
        };

        let footer = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_4))
            .px(px(crate::theme::SPACE_6))
            .py(px(crate::theme::SPACE_4))
            .border_t_1()
            .border_color(t.border_soft)
            .child(
                div()
                    .font_family(crate::theme::FONT_MONO)
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(project_find_count_label(match_count, query_empty)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        crate::ui::button("project-find-cancel", "Close", cx).on_click(
                            cx.listener(|s, _, window, cx| {
                                s.close_project_find_replace(window, cx);
                            }),
                        ),
                    )
                    .child(replace_btn),
            );

        let max_h = (f32::from(window.viewport_size().height) * 0.72).clamp(320., 560.);
        let card = div()
            .w_full()
            .max_w(px(580.))
            .h(px(max_h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_XL))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .shadow(t.shadow_2())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(controls)
            .child(list)
            .child(footer);

        modal_scrim()
            .occlude()
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key.eq_ignore_ascii_case("escape") {
                    s.close_project_find_replace(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, window, cx| {
                    cx.stop_propagation();
                    s.close_project_find_replace(window, cx);
                }),
            )
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(card)
            .into_any_element()
    }
}

const PROJECT_FIND_SCOPES: [(&str, &str); 4] = [
    ("all", "All"),
    ("text", "Text"),
    ("url", "URLs"),
    ("colour", "Colours"),
];

fn project_find_scope_from_cache(cache: &BTreeMap<String, Value>) -> &'static str {
    match cache.get("project-find-scope").and_then(Value::as_str) {
        Some("text") => "text",
        Some("url") => "url",
        Some("colour") => "colour",
        _ => "all",
    }
}

fn project_find_count_label(count: usize, query_empty: bool) -> String {
    if query_empty {
        "Type to search".into()
    } else if count == 0 {
        "No matches".into()
    } else if count == 1 {
        "1 match".into()
    } else {
        format!("{count} matches")
    }
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn modal_scrim() -> Div {
    div()
        .absolute()
        .inset_0()
        .bg(rgba(u32::from(MODAL_SCRIM)))
        .flex()
        .items_center()
        .justify_center()
}

fn notice_actions() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(crate::theme::SPACE_3))
        .ml_auto()
        .whitespace_nowrap()
}

fn notice_button(
    id: SharedString,
    label: &str,
    primary: bool,
    cx: &Context<AppView>,
) -> Stateful<Div> {
    let t = crate::theme::tokens(cx);
    let button = div()
        .id(id)
        .h(px(crate::theme::CONTROL_MD))
        .min_h(px(crate::theme::CONTROL_MD))
        .flex()
        .items_center()
        .justify_center()
        .px(px(crate::theme::SPACE_4))
        .rounded(px(crate::theme::RADIUS_SM))
        .border_1()
        .text_size(px(crate::theme::TEXT_SM))
        .font_weight(crate::theme::WEIGHT_MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label.to_owned());
    if primary {
        button
            .border_color(t.accent_strong)
            .bg(t.accent_strong)
            .text_color(t.accent_on)
            .hover(move |d| {
                d.bg(t.accent_strong_hover)
                    .border_color(t.accent_strong_hover)
            })
    } else {
        button
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_color(t.text)
            .hover(move |d| d.bg(t.surface_muted))
    }
}

#[derive(Clone, Copy)]
enum RecoveryTone {
    Plain,
    Primary,
    Danger,
}

fn recovery_button(
    id: &'static str,
    label: &str,
    tone: RecoveryTone,
    disabled: bool,
    cx: &Context<AppView>,
) -> Stateful<Div> {
    let t = crate::theme::tokens(cx);
    let button = div()
        .id(id)
        .h(px(crate::theme::CONTROL_SM))
        .min_h(px(crate::theme::CONTROL_SM))
        .flex()
        .items_center()
        .justify_center()
        .px(px(crate::theme::SPACE_3))
        .rounded(px(crate::theme::RADIUS_SM))
        .border_1()
        .border_color(t.notice_warning_border)
        .bg(rgba(0x00000000))
        .text_color(t.warning)
        .text_size(px(crate::theme::TEXT_XS))
        .font_weight(crate::theme::WEIGHT_SEMIBOLD)
        .whitespace_nowrap()
        .child(label.to_owned());
    let button = match tone {
        RecoveryTone::Primary => button
            .bg(t.warning)
            .text_color(t.warning_tint)
            .border_color(t.warning)
            .hover(move |d| d.opacity(0.92)),
        RecoveryTone::Danger => button
            .text_color(t.danger)
            .hover(move |d| d.bg(t.danger_tint).border_color(t.danger)),
        RecoveryTone::Plain => button.hover(move |d| d.bg(t.warning_tint)),
    };
    if disabled {
        crate::ui::disabled(button)
    } else {
        button.cursor_pointer()
    }
}

#[cfg(test)]
mod project_find_tests {
    use super::{project_find_count_label, project_find_scope_from_cache, truncate_preview};
    use desegnos_core::{
        Appearance, CanvasTemplate, Command, ElementKind, Project, Rect, Session, empty_element,
        project_find_matches,
    };
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    #[test]
    fn project_find_replace_scope_and_match_wiring() {
        let mut cache: BTreeMap<String, Value> = BTreeMap::new();
        assert_eq!(project_find_scope_from_cache(&cache), "all");
        cache.insert("project-find-scope".into(), json!("text"));
        assert_eq!(project_find_scope_from_cache(&cache), "text");
        cache.insert("project-find-scope".into(), json!("url"));
        assert_eq!(project_find_scope_from_cache(&cache), "url");
        cache.insert("project-find-scope".into(), json!("colour"));
        assert_eq!(project_find_scope_from_cache(&cache), "colour");
        cache.insert("project-find-scope".into(), json!("invalid"));
        assert_eq!(project_find_scope_from_cache(&cache), "all");

        assert_eq!(project_find_count_label(0, true), "Type to search");
        assert_eq!(project_find_count_label(0, false), "No matches");
        assert_eq!(project_find_count_label(1, false), "1 match");
        assert_eq!(project_find_count_label(3, false), "3 matches");
        assert_eq!(truncate_preview("hello\n  world", 20), "hello world");
        assert_eq!(truncate_preview("abcdef", 4), "abcd…");

        let mut project =
            Project::untitled("Find fixture".into(), Appearance::Light, CanvasTemplate::Website)
                .unwrap();
        let mut el = empty_element(
            ElementKind::Text,
            Rect {
                x: 10.,
                y: 10.,
                width: 200.,
                height: 40.,
            },
        );
        el.name = Some("Hero".into());
        el.text = "Acme Launch".into();
        el.url = Some("https://acme.example".into());
        el.style.fill = Some("#112233".into());
        project.pages[0].sizes[0].replace_legacy_elements(vec![el].into());

        assert_eq!(project_find_matches(&project, "acme", "text", false).len(), 1);
        assert_eq!(project_find_matches(&project, "acme", "text", true).len(), 0);
        assert_eq!(project_find_matches(&project, "acme.example", "url", false).len(), 1);
        assert_eq!(project_find_matches(&project, "#112233", "colour", false).len(), 1);
        assert_eq!(project_find_matches(&project, "acme", "all", false).len(), 2);

        let mut session = Session::new(project).unwrap();
        let rev = session.project().revision;
        session
            .execute(
                rev,
                Command::ProjectFindReplace {
                    query: "Acme".into(),
                    replacement: "Nova".into(),
                    scope: "text".into(),
                    case_sensitive: true,
                },
            )
            .unwrap();
        assert_eq!(
            project_find_matches(session.project(), "Nova", "text", true).len(),
            1
        );
        assert_eq!(
            project_find_matches(session.project(), "Acme", "text", true).len(),
            0
        );
    }
}
