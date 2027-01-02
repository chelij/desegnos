use super::*;

#[derive(PartialEq, Eq)]
pub(super) struct WorkspaceReplyScope {
    project: Uuid,
    session: Uuid,
    alternative: Option<String>,
    request_owner: Option<Uuid>,
}

impl WorkspaceReplyScope {
    fn current(workspace: &Value) -> Option<Self> {
        Some(Self {
            project: Uuid::parse_str(workspace["project"]["id"].as_str()?).ok()?,
            session: Uuid::parse_str(workspace["history"]["sessionId"].as_str()?).ok()?,
            alternative: workspace["activeAlternative"].as_str().map(str::to_owned),
            request_owner: workspace["requestOwner"].as_str().and_then(|id| Uuid::parse_str(id).ok()),
        })
    }

    fn tracks(command: &str) -> bool {
        matches!(command,
            "list_generations" | "get_request_history_entry"
            | "reply_to_request_history_entry" | "get_inline_edit" | "get_export_job")
    }
}

fn edit_command_code_scope(cmd: &Value) -> Option<(Uuid, Uuid)> {
    let parse_uuid = |obj: &Value, snake: &str, camel: &str| -> Option<Uuid> {
        obj[snake]
            .as_str()
            .or_else(|| obj[camel].as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
    };
    let cmd_type = cmd["type"].as_str().unwrap_or_default();
    if matches!(
        cmd_type,
        "remove_page_size"
            | "duplicate_page_size"
            | "adapt_layout"
            | "adapt_boundary_to_output"
            | "delete_page"
            | "project_find_replace"
    ) {
        return None;
    }
    let page_id = parse_uuid(cmd, "page_id", "pageId")?;
    if let Some(size_id) = parse_uuid(cmd, "size_id", "sizeId") {
        return Some((page_id, size_id));
    }
    if let Some(patches) = cmd["patches"].as_array()
        && !patches.is_empty()
    {
        let mut unified: Option<Uuid> = None;
        for patch in patches {
            let sid = parse_uuid(patch, "size_id", "sizeId")?;
            if let Some(prev) = unified {
                if prev != sid {
                    return None;
                }
            } else {
                unified = Some(sid);
            }
        }
        if let Some(size_id) = unified {
            return Some((page_id, size_id));
        }
    }
    if let Some(moves) = cmd["moves"].as_array()
        && !moves.is_empty()
        && cmd_type == "move_elements"
    {
        let mut unified: Option<Uuid> = None;
        for mv in moves {
            let sid = parse_uuid(mv, "size_id", "sizeId")?;
            if let Some(prev) = unified {
                if prev != sid {
                    return None;
                }
            } else {
                unified = Some(sid);
            }
        }
        if let Some(size_id) = unified {
            return Some((page_id, size_id));
        }
    }
    None
}

impl AppView {
    pub(super) fn refresh_version_history(&mut self, cx: &mut Context<Self>) {
        let project = json!(self.session.project().id);
        if self.cache.get("version-history-project") != Some(&project)
            || self.workspace["project"].is_null()
        {
            self.cache.remove("get_project_history");
            self.cache.remove("history-mode");
        }
        self.cache
            .insert("version-history-project".into(), project.clone());
        self.cache.remove("version-history-query");
        if self.workspace["project"].is_object() {
            let query = json!(Uuid::new_v4());
            self.cache
                .insert("version-history-query".into(), query.clone());
            self.invoke(
                "get_project_history",
                json!({"projectId": project, "query": query}),
                cx,
            );
        }
    }

    pub(super) fn command_in_flight(&self, command: &str) -> bool {
        self.pending.iter().any(|p| p.command == command)
            || self.native_queue.iter().any(|(queued, _, _)| queued == command)
    }

    pub(super) fn invoke(&mut self, command: &str, args: Value, cx: &mut Context<Self>) {
        if self.inline_rich_expected.is_some()&&self.cef_inline_editing()&&matches!(command,
            "save_project_checked"|"save_untitled_project"|"save_project_copy"|"switch_project"|"__close_project"|"close_project"|
            "new_untitled_project"|"open_project"|"open_recent_project"|"switch_alternative"|"restore_version"|"recover_project"|"prepare_export"|"preview_page") {
            self.inline_deferred_native=Some((command.into(),args,self.session.project().id));
            self.commit_inline_text(cx);
            return;
        }
        if matches!(
            command,
            "prepare_website_import_url"
                | "pick_website_import_source"
                | "prepare_identity_selection"
                | "analyze_identity"
                | "import_context"
                | "test_ai_access"
        ) && self.command_in_flight(command)
        {
            return;
        }
        if command == "switch_project" {
            self.paint_format = false;
            self.inline_deferred_mode = None;
            self.deferred_mode_after_edit = None;
            self.input_router.overlays.clear();
        }
        if matches!(command, "open_project" | "open_recent_project") {
            self.pending_recovery = None;
            self.recovery_confirm = false;
        }
        if matches!(
            command,
            "__page" | "edit_project" | "undo_project" | "redo_project"
        ) && self.width_preview.take().is_some()
        {
            self.refresh();
        }
        if command.starts_with("get_")
            && self
                .pending
                .iter()
                .any(|p| p.command == command && p.args == args)
        {
            return;
        }
        if command == "set_element_request_draft" {
            self.native_queue.retain(|(queued, value, _)| {
                queued != command || value["ownerId"] != args["ownerId"]
                    || value["elementId"] != args["elementId"]
            });
        }
        if Self::ordered(command) {
            let project = if !matches!(
                command,
                "get_workspace"
                    | "new_untitled_project"
                    | "open_project"
                    | "open_recent_project"
                    | "switch_project"
                    | "close_project"
                    | "__close_project"
                    | "recover_project"
                    | "set_element_request_draft"
            ) {
                Some(self.session.project().id)
            } else {
                None
            };
            self.native_queue.push_back((command.into(), args, project));
            self.next_native(cx);
        } else {
            self.send_native(command, args, cx);
        }
    }
    pub(super) fn mutates_history(command: &str) -> bool {
        matches!(
            command,
            "edit_project"
                | "rename_project"
                | "undo_project"
                | "redo_project"
                | "__page"
                | "new_untitled_project"
                | "open_project"
                | "open_recent_project"
                | "switch_project"
                | "close_project"
                | "import_context"
                | "restore_version"
                | "switch_alternative"
                | "create_alternative"
                | "rename_alternative"
                | "delete_alternative"
                | "compact_history"
                | "recover_project"
                | "resolve_save_conflict"
        )
    }
    pub(super) fn ordered(command: &str) -> bool {
        matches!(
            command,
            "__page"
                | "__close_project"
                | "get_workspace"
                | "edit_project"
                | "set_element_request_draft"
                | "rename_project"
                | "undo_project"
                | "redo_project"
                | "end_history_step"
                | "new_untitled_project"
                | "open_project"
                | "open_recent_project"
                | "switch_project"
                | "close_project"
                | "save_project_checked"
                | "save_untitled_project"
                | "save_project_copy"
                | "resolve_save_conflict"
                | "restore_version"
                | "switch_alternative"
                | "create_alternative"
                | "rename_alternative"
                | "delete_alternative"
                | "recover_project"
                | "import_context"
                | "import_website_pages"
                | "prepare_export"
                | "start_inline_edit"
                | "reply_to_request_history_entry"
                | "apply_inline_variation"
                | "apply_inline_proposed_code"
                | "pin_inline_variation"
                | "keep_pointer_code"
                | "compact_history"
                | "autosave_project"
                | "close_preview"
        )
    }
    fn send_native(&mut self, command: &str, mut args: Value, cx: &mut Context<Self>) {
        if command == "start_export"
            && let Some(id) = args["jobId"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        {
            self.job_started.insert(id, JobTiming {
                project: self.session.project().id,
                started: Instant::now(),
            });
        }
        let preview = (command == "prepare_export" && args["preview"] == true)
            .then_some(self.preview_epoch);
        let pending_args = if command == "set_web_search_settings" {
            json!({})
        } else {
            args.clone()
        };
        if let Some(object) = args.as_object_mut() {
            object.remove("_saveAfterCode");
            object.remove("_codeAlreadyApplied");
            object.remove("_discardCodeDrafts");
            object.remove("_selectionRelease");
            object.remove("_guideEdit");
            object.remove("_guideOwner");
            object.remove("_paletteEpoch");
            object.remove("_paletteValueOnly");
        }
        let wire_command = if command == "edit_project" && args.get("projectId").is_some() {
            "edit_project_delta"
        } else if command == "undo_project" && args.get("projectId").is_some() {
            "undo_project_delta"
        } else if command == "redo_project" && args.get("projectId").is_some() {
            "redo_project_delta"
        } else {
            command
        };
        let reply = if !advertises_picture_cache(wire_command)
            || !self.workspace["project"].is_object()
        {
            self.backend.request(wire_command, args)
        } else {
            let project = self.session.project();
            self.backend.request_with_picture_cache(
                wire_command, args, project.id, project.pictures.keys().copied(),
            )
        };
        self.pending.push(Pending {
            command: command.into(),
            project: matches!(
                command,
                "prepare_website_import_url"
                    | "pick_website_import_source"
                    | "prepare_identity_selection"
                    | "analyze_identity"
                    | "get_identity_analysis"
                    | "cancel_identity_analysis"
                    | "rename_project"
            )
            .then(|| self.session.project().id),
            workspace_scope: WorkspaceReplyScope::tracks(command)
                .then(|| WorkspaceReplyScope::current(&self.workspace)).flatten(),
            started: Instant::now(),
            args: pending_args,
            preview,
            reply,
        });
        cx.notify();
    }
    pub(super) fn request_draft_scope_changing(&self) -> bool {
        let changes_scope = |name: &str| {
            replaces_code_scope(name)
                || matches!(
                    name,
                    "__close_project" | "close_project" | "new_untitled_project"
                        | "open_project" | "open_recent_project" | "switch_project"
                        | "recover_project" | "rename_alternative" | "save_untitled_project"
                        | "save_project_checked" | "resolve_save_conflict"
                )
        };
        matches!(self.modal, Some(Modal::DiscardCodeDrafts { .. }))
            || self.pending.iter().any(|p| changes_scope(&p.command))
            || self.native_queue.iter().any(|(name, _, _)| changes_scope(name))
    }

    pub(super) fn code_scope_changing(&self) -> bool {
        matches!(self.modal, Some(Modal::DiscardCodeDrafts { .. }))
            || self.pending.iter().any(|p| replaces_code_scope(&p.command))
    }

    fn next_native(&mut self, cx: &mut Context<Self>) {
        if self.native_busy {
            return;
        }
        while let Some((mut command, mut args, project)) = self.native_queue.pop_front() {
            if args.get("_paletteEpoch").and_then(Value::as_u64).is_some_and(|epoch|epoch!=self.input_router.tab_epoch()){
                continue;
            }
            if command=="edit_project"&&args["_paletteValueOnly"]==true
                && let Ok(Command::UpdateColourStyle{mut style})=serde_json::from_value::<Command>(args["command"].clone()){
                let Some(current)=self.session.project().styles.colours.iter().find(|c|c.id==style.id)else{continue;};
                style.name=current.name.clone();
                args["command"]=json!(Command::UpdateColourStyle{style});
            }
            if let Some(owner) = args.get("_guideOwner")
                && owner != &self.workspace["requestOwner"]
            {
                self.finish_guide_edit(&args, cx);
                continue;
            }
            if project.is_some_and(|id| id != self.session.project().id) {
                self.finish_guide_edit(&args, cx);
                self.error=Some("The project changed before that operation could run. Select the intended project and try again.".into());
                continue;
            }
            if replaces_code_scope(&command)
                && args["_discardCodeDrafts"] != true
                && self.code.has_recoverable_drafts(self.session.project().id)
            {
                self.fields.reset("history-branch");
                self.modal = Some(Modal::DiscardCodeDrafts {
                    project: self.session.project().id,
                    session: self.workspace["history"]["sessionId"].clone(),
                    command,
                    args,
                });
                cx.notify();
                continue;
            }
            if command == "__close_project" {
                let id = args["projectId"].clone();
                if self.has_code_drafts_for(&id) || self.workspace["openProjects"]
                    .as_array()
                    .is_some_and(|tabs| {
                        tabs.iter()
                            .any(|tab| tab["id"] == id && tab["dirty"] == true)
                    })
                {
                    self.modal = Some(Modal::CloseProject(id.as_str().unwrap_or_default().into()));
                    cx.notify();
                    return;
                }
                command = "close_project".into();
                args["discard"] = json!(false);
            }
            if matches!(
                command.as_str(),
                "save_project_checked"
                    | "save_untitled_project"
                    | "save_project_copy"
                    | "prepare_export"
                    | "reply_to_request_history_entry"
            ) && args["_codeAlreadyApplied"] != true
            {
                let id = self.session.project().id;
                if self.code.has_conflict_for(id, None) {
                    let msg = match command.as_str() {
                        "reply_to_request_history_entry" => {
                            self.cache.remove("reply-failed-saved-view");
                            self.cache.insert(
                                "reply_to_request_history_entry-error".into(),
                                json!("Resolve the Code conflict before sending this reply."),
                            );
                            None
                        }
                        "prepare_export" if args["preview"] != true => {
                            self.cache.insert(
                                "export-error".into(),
                                json!("Resolve the Code conflict before exporting."),
                            );
                            None
                        }
                        "prepare_export" => {
                            self.preview_page = None;
                            Some("Resolve the Code conflict before opening Preview.")
                        }
                        _ => Some("Resolve the Code conflict before saving."),
                    };
                    if let Some(text) = msg {
                        self.error = Some(text.into());
                    }
                    self.cache.remove("close-after-save");
                    self.cache.remove("quit-save-queue");
                    cx.notify();
                    continue;
                }
                let layouts = self.code.drafts_to_apply(id, None, cx);
                if !layouts.is_empty() {
                    args["_codeAlreadyApplied"] = json!(true);
                    args = json!({
                        "command": Command::PublishCodeDrafts { layouts },
                        "_saveAfterCode": {"name": command, "args": args},
                    });
                    command = "edit_project".into();
                    if self.width_preview.take().is_some() {
                        self.refresh();
                    }
                }
            }
            if command == "__page" {
                let Some(id) = args["pageId"]
                    .as_str()
                    .and_then(|id| Uuid::parse_str(id).ok())
                else {
                    continue;
                };
                let Ok(page) = self.session.project().page(id) else {
                    continue;
                };
                let values = &args["values"];
                let edit = Command::UpdatePage {
                    page_id: id,
                    name: values["name"].as_str().unwrap_or(&page.name).into(),
                    path: values["path"].as_str().unwrap_or(&page.path).into(),
                    background: values["background"]
                        .as_str()
                        .unwrap_or(&page.background)
                        .into(),
                    included: values["included"].as_bool().unwrap_or(page.included),
                };
                command = "edit_project".into();
                args = json!({"command":edit});
            }
            if command == "edit_project"
                && !matches!(
                    args["command"]["type"].as_str(),
                    Some("apply_code_drafts" | "publish_code_drafts")
                )
                && args["_codeAlreadyApplied"] != true
            {
                let id = self.session.project().id;
                let code_scope = edit_command_code_scope(&args["command"]);
                if self.code.has_conflict_for(id, code_scope) {
                    self.fields.inputs.clear();
                    self.web_preview_css = None;
                    self.set_notice(
                        "Resolve the Code conflict in the Code drawer before editing this layout.",
                        true,
                        cx,
                    );
                    cx.notify();
                    continue;
                }
                let layouts = self.code.drafts_to_apply(id, code_scope, cx);
                if !layouts.is_empty() {
                    let current = self.session.project();
                    if let Err(err) = current.apply(
                        current.revision,
                        Command::PublishCodeDrafts {
                            layouts: layouts.clone(),
                        },
                    ) {
                        self.fields.inputs.clear();
                        self.web_preview_css = None;
                        self.set_notice(
                            &format!("Fix the Code draft before editing visually: {err}"),
                            true,
                            cx,
                        );
                        cx.notify();
                        continue;
                    }
                    args["_codeAlreadyApplied"] = json!(true);
                    args = json!({
                        "command": Command::PublishCodeDrafts { layouts },
                        "_saveAfterCode": {"name": command, "args": args},
                    });
                    command = "edit_project".into();
                    if self.width_preview.take().is_some() {
                        self.refresh();
                    }
                }
            }
            if matches!(
                command.as_str(),
                "edit_project"
                    | "rename_project"
                    | "import_context"
                    | "prepare_export"
            ) {
                args["revision"] = json!(self.session.project().revision);
            }
            if matches!(command.as_str(), "undo_project" | "redo_project")
                && self.workspace["project"].is_object()
                && args.get("revision").is_none()
            {
                let project = self.session.project();
                args["projectId"] = json!(project.id);
                args["revision"] = json!(project.revision);
            }
            self.native_busy = true;
            self.send_native(&command, args, cx);
            break;
        }
    }
    fn finish_guide_edit(&mut self, args: &Value, cx: &mut Context<Self>) {
        if self.guide_edit.as_ref().is_some_and(|edit| args["_guideEdit"] == json!(edit.token)) {
            self.guide_edit = None;
            cx.notify();
        }
    }

    pub(super) fn poll_with_window(&mut self, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
        let mut inline_edit_notice = false;
        let mut workspace_updated = false;
        let mut app_settings_updated = false;
        let mut checkpoint_notice = None;
        let mut mcp_requests = Vec::new();
        while let Ok((name, value)) = self.backend.events.try_recv() {
            if name == "shutdown-requested" {
                cx.quit();
                return;
            }
            if name == "mcp-ui-request" {
                mcp_requests.push(value);
                continue;
            }
            if name == "update-progress" {
                self.cache.insert(name, value);
                cx.notify();
            } else if name == "inline-edit-updated" {
                if let Some(pid) = value["projectId"].as_str() {
                    let owner_suffix = value["owner"]
                        .as_str()
                        .map(|o| format!(":{o}"))
                        .unwrap_or_default();
                    let working_key = format!("inline-working:{pid}{owner_suffix}");
                    if let Some(working) = value["working"].as_bool() {
                        if working {
                            self.cache.insert(working_key, json!(true));
                        } else {
                            if owner_suffix.is_empty() {
                                let prefix = format!("inline-working:{pid}");
                                self.cache.retain(|k, _| !k.starts_with(&prefix));
                            } else {
                                self.cache.remove(&working_key);
                            }
                            let cache_key = format!("inline-edit:{pid}{owner_suffix}");
                            if let Some(cached) = self.cache.get_mut(&cache_key)
                                && cached["status"] == "working"
                            {
                                cached["status"] = json!("finished");
                            }
                        }
                    }
                    if pid == self.session.project().id.to_string() {
                        inline_edit_notice = true;
                    }
                    cx.notify();
                }
            } else if name == "workspace-updated" {
                workspace_updated = true;
                if value["enterCanvas"] == true {
                    self.cache.insert("mcp-enter-canvas".into(), json!(true));
                }
            } else if name == "app-settings-updated" {
                app_settings_updated = true;
            } else if name == "project-checkpoint-updated"
                && value["projectId"] == json!(self.session.project().id)
            {
                checkpoint_notice = Some(value);
            }
        }
        for req in mcp_requests {
            let Some(id) = req["id"].as_u64() else {
                continue;
            };
            let action = req["action"].as_str().unwrap_or_default().to_owned();
            let args = req["args"].clone();
            let reply = if let Some(win) = window.as_deref_mut() {
                self.handle_mcp_ui_request(&action, args, win, cx)
            } else {
                Err("No active editor window is available for this UI request.".to_owned())
            };
            self.backend.respond_mcp_ui(id, reply);
        }
        if workspace_updated {
            self.invoke("get_workspace", json!({}), cx);
        }
        if app_settings_updated {
            self.invoke("get_app_settings", json!({}), cx);
        }
        let mut complete = vec![];
        let mut index = 0;
        while index < self.pending.len() {
            match self.pending[index].reply.try_recv() {
                Ok(value) => {
                    let pending = self.pending.remove(index);
                    complete.push((
                        pending.command,
                        pending.args,
                        pending.project,
                        pending.workspace_scope,
                        pending.started,
                        pending.preview,
                        value,
                    ));
                }
                Err(TryRecvError::Empty) => index += 1,
                Err(TryRecvError::Disconnected) => {
                    let p = self.pending.remove(index);
                    complete.push((
                        p.command,
                        p.args,
                        p.project,
                        p.workspace_scope,
                        p.started,
                        p.preview,
                        Err(json!({"message":"The native operation stopped before returning a result. Your work is kept for recovery."})),
                    ));
                }
            }
        }
        for (name, args, project, scope, started, preview, result) in complete {
            self.finish_guide_edit(&args, cx);
            let released_selection = if self.released_selection.as_ref().is_some_and(|release| {
                args["_selectionRelease"] == json!(release.token)
            }) {
                cx.notify();
                self.released_selection.take()
            } else { None };
            if project.is_some_and(|id| id != self.session.project().id)
                || scope.is_some() && scope != WorkspaceReplyScope::current(&self.workspace)
                || (name == "get_project_history"
                    && args.get("query") != self.cache.get("version-history-query"))
            {
                if Self::ordered(&name) {
                    self.native_busy = false;
                    self.next_native(cx);
                }
                continue;
            }
            if preview.is_some_and(|epoch| epoch != self.preview_epoch) {
                if let Ok(reply) = &result
                    && let Some(id) = reply.metadata().and_then(|value| value["jobId"].as_str())
                {
                    self.invoke("cancel_export", json!({"jobId": id}), cx);
                }
                if Self::ordered(&name) {
                    self.native_busy = false;
                    self.next_native(cx);
                }
                continue;
            }
            let elapsed = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
            let ok = result.is_ok();
            let failure = result
                .as_ref()
                .err()
                .map(|error| error["message"].as_str().map(str::to_owned).unwrap_or_else(|| error.to_string()));
            self.usage.command(
                &name,
                &args,
                elapsed,
                ok,
                failure.as_deref(),
                usage::now_ms(),
            );
            let release = if name == "edit_project" {
                self.released_geometry_preview.take()
            } else {
                None
            };
            let prior_revision = self.session.project().revision;
            if release.is_some() {
                self.display_project = None;
                self.drag_preview_page = None;
                self.minimap_geometry.borrow_mut().take();
            }
            match result {
                Ok(value) => {
                    self.receive(&name, args, value, cx);
                    if let Some(page) = release
                        && self.session.project().revision == prior_revision
                    {
                        self.refresh_geometry_page(page, None);
                        cx.notify();
                    }
                }
                Err(error) => {
                    if let Some(selection) = released_selection {
                        selection.restore_failed_move(self);
                    }
                    if name == "edit_project" {
                        self.cef_canvas.clear_live_rects_on_failed_commit();
                    }
                    if let Some(page) = release {
                        self.refresh_geometry_page(page, None);
                    }
                    if name == "set_element_request_draft" {
                        self.cache.remove("exit-after-request-drafts");
                    }
                    if name == "get_element_request_drafts"
                        && let Ok(owner) = serde_json::from_value::<Uuid>(args["ownerId"].clone())
                        && Some(owner) == self.request_owner_id()
                    {
                        self.request_drafts_loaded.insert(owner);
                    }
                    if matches!(
                        name.as_str(),
                        "get_web_search_settings"
                            | "set_web_search_settings"
                            | "remove_web_search_key"
                            | "check_temporary_web_search"
                            | "pull_temporary_web_search_image"
                            | "run_temporary_web_search_setup"
                            | "cancel_temporary_web_search_setup"
                    ) {
                        if matches!(
                            name.as_str(),
                            "pull_temporary_web_search_image" | "run_temporary_web_search_setup"
                        ) {
                            self.cache.remove("web-search-temporary-active-label");
                        }
                        self.cache.remove("web-search-temporary-notice");
                        self.cache.insert("web-search-settings-error".into(), json!(
                            error["message"].as_str().unwrap_or("Could not update Web Search preferences.")
                        ));
                        cx.notify();
                    } else if name == "record_usage" {
                        eprintln!(
                            "Could not record editor activity: {}",
                            error["message"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| error.to_string())
                        );
                        cx.notify();
                    } else {
                    if name == "install_update" {
                        self.modal = None;
                        self.cache.remove("update-version");
                    }
                    if name == "import_website_pages" {
                        self.clear_import_progress();
                    }
                    if name == "edit_project" && args["command"]["type"] == "set_grid_settings" {
                        self.cache.remove("grid-save");
                    }
                    if matches!(name.as_str(), "prepare_export" | "start_export")
                        && self.preview_url.is_none()
                    {
                        self.cache.remove("playing-preview");
                    }
                    let message = error["message"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| error.to_string());
                    if name == "list_generations"
                        && args["projectId"] == json!(self.session.project().id)
                    {
                        self.cache.insert(format!("{name}-error"), Value::String(message));
                        cx.notify();
                    } else if matches!(name.as_str(), "get_request_history_entry" | "reply_to_request_history_entry") {
                        if self.request_history_matches(&args) {
                            if name == "reply_to_request_history_entry" {
                                self.cache.remove("reply-failed-saved-view");
                            }
                            self.cache.insert(format!("{name}-error"), json!(message));
                        }
                        cx.notify();
                    } else {
                    let export_failure = matches!(
                        name.as_str(),
                        "prepare_export"
                            | "start_export"
                            | "get_export_job"
                            | "cancel_export"
                            | "pick_export_destination"
                    ) && !(name == "prepare_export" && args["preview"] == true);
                    if matches!(name.as_str(), "save_untitled_project" | "pick_project_save_path") {
                        self.cache.insert("save-error".into(), json!(message.clone()));
                        self.cache.remove("close-after-save");
                        self.cache.remove("quit-save-queue");
                    } else if matches!(name.as_str(), "save_project_checked" | "switch_project") {
                        self.cache.remove("close-after-save");
                        self.cache.remove("quit-save-queue");
                        self.error = Some(message);
                        self.error_kind = error["kind"]
                            .as_str()
                            .map(|kind| (self.error.clone().unwrap_or_default(), kind.to_owned()));
                    } else if matches!(name.as_str(), "open_project" | "open_recent_project")
                        && error["code"] == "pendingRecovery"
                    {
                        self.pending_recovery = Some((
                            error["projectId"].as_str().unwrap_or_default().to_owned(),
                            error["path"].as_str().unwrap_or_default().to_owned(),
                        ));
                        self.recovery_confirm = false;
                        self.error = None;
                        self.error_kind = None;
                    } else if matches!(
                        name.as_str(),
                        "get_mcp_settings" | "set_mcp_enabled" | "rotate_mcp_token"
                    ) {
                        self.cache
                            .insert("mcp-settings-error".into(), Value::String(message.clone()));
                        if name != "get_mcp_settings" {
                            self.error = Some(message.clone());
                            self.error_kind = error["kind"]
                                .as_str()
                                .map(|kind| (message.clone(), kind.to_owned()));
                        }
                    } else if export_failure {
                        self.cache
                            .insert("export-error".into(), Value::String(message.clone()));
                    } else if let Some(url) = error["url"].as_str().filter(|_| matches!(
                        name.as_str(), "open_in_browser" | "open_preview_link" | "open_crash_report"
                    )) {
                        let failure = OpenFailure { message: message.clone(), url: url.to_owned() };
                        if name == "open_crash_report" {
                            self.cache.remove("crash-link-copied");
                            self.crash_failure = Some(failure);
                        } else {
                            self.open_failure = Some(failure);
                        }
                    } else {
                        self.error = Some(message.clone());
                        self.error_kind = error["kind"]
                            .as_str()
                            .map(|kind| (message.clone(), kind.to_owned()));
                        if name == "edit_project" {
                            self.fields.inputs.clear();
                            self.web_preview_css = None;
                        }
                    }
                    if name == "edit_project" {
                        self.deferred_mode_after_edit = None;
                        self.released_selection = None;
                        self.guide_edit = None;
                        self.code.clear_pending_after_apply();
                        if args.get("_saveAfterCode").is_some() {
                            self.cache.remove("close-after-save");
                            self.cache.remove("quit-save-queue");
                            if matches!(self.modal, Some(Modal::Save)) {
                                self.cache.insert("save-error".into(), error["message"].clone());
                            }
                        }
                        self.native_queue.retain(|(command, queued_args, _)| {
                            command != "edit_project"
                                && !(command == "prepare_export" && queued_args["preview"] == true)
                        });
                        if args.get("projectId").is_some()
                            || matches!(args["command"]["type"].as_str(),Some("apply_code_drafts" | "publish_code_drafts"))
                        {
                            self.resync_workspace();
                        }
                        self.refresh();
                    }
                    if matches!(name.as_str(), "undo_project" | "redo_project")
                        && args.get("projectId").is_some()
                    {
                        self.native_queue.retain(|(command, _, _)| {
                            !matches!(command.as_str(), "undo_project" | "redo_project")
                        });
                        self.resync_workspace();
                    }
                    if error["kind"] == "aiSettings" && name != "get_ai_settings" {
                        self.open_settings(SettingsSection::Ai, cx);
                    }
                    if name == "get_identity_analysis" {
                        self.cache
                            .insert("identity-unavailable".into(), json!(true));
                    }
                    cx.notify();
                    }
                    }
                }
            }
            if Self::ordered(&name) {
                self.native_busy = false;
                self.next_native(cx);
            }
        }
        if !self.saving_element_requests() && self.cache.remove("exit-after-request-drafts").is_some() {
            self.finish_exit_or_update(cx);
            return;
        }
        if inline_edit_notice
            && !self.pending.iter().any(|p| p.command == "get_inline_edit")
        {
            self.invoke(
                "get_inline_edit",
                json!({"projectId": self.session.project().id}),
                cx,
            );
        }
        if let Some(value) = checkpoint_notice
            && value["projectId"] == json!(self.session.project().id)
        {
            if self.panel == Some("history") && !self.panels_hidden && value["error"].is_null() {
                self.refresh_version_history(cx);
            }
            let mut error_changed = false;
            if let Some(workspace) = self.workspace.as_object_mut() {
                if let Some(error) = value["error"].as_str() {
                    workspace.insert(
                        "recoveryError".into(),
                        json!(format!("Could not checkpoint the edit: {error}")),
                    );
                    error_changed = true;
                } else if workspace
                    .get("recoveryError")
                    .and_then(Value::as_str)
                    .is_some_and(|error| error.starts_with("Could not checkpoint the edit:"))
                {
                    workspace.insert("recoveryError".into(), Value::Null);
                    error_changed = true;
                }
            }
            if error_changed {
                cx.notify();
            }
        }
        if self
            .preview_wait
            .is_some_and(|at| at.elapsed() > Duration::from_secs(15))
        {
            self.preview_wait = None;
            if self.preview_cef.is_some() {
                self.preview_failed = true;
                cx.notify();
            }
        }
        if self.workspace["dirty"] == true
            && self.last_autosave.elapsed()
                > Duration::from_millis(desegnos_core::limits::AUTOSAVE_INTERVAL_MS)
        {
            self.last_autosave = Instant::now();
            if !self.pending.iter().any(|p| p.command == "autosave_project")
                && !self
                    .native_queue
                    .iter()
                    .any(|(name, _, _)| name == "autosave_project")
            {
                self.invoke("autosave_project", json!({}), cx);
            }
        }
        if self.usage_due() {
            self.flush_usage(cx);
        }
        if self.last_poll.elapsed() > Duration::from_millis(400) {
            self.last_poll = Instant::now();
            if self.pending.iter().any(|p| p.command == "start_export") {
                cx.notify();
            }
            if self
                .cache
                .get("inline-edit")
                .is_some_and(|v| v["status"] == "working")
                && !self.pending.iter().any(|p| p.command == "get_inline_edit")
            {
                self.invoke(
                    "get_inline_edit",
                    json!({"projectId": self.session.project().id}),
                    cx,
                );
            }
            let draft_run = self.request_owner_id().map(|id| format!("sent-element-requests:{id}"));
            if draft_run.as_ref().is_some_and(|key| self.cache.contains_key(key))
                && !self.cache.contains_key("inline-edit")
                && !self.pending.iter().any(|p| p.command == "get_inline_edit")
            {
                self.invoke("get_inline_edit", json!({"projectId":self.session.project().id}), cx);
            }
            let export_project = self.cache.get("export").and_then(|v| {
                (v["status"] == "sending").then(|| v["projectId"].clone())
            });
            if let Some(project_id) = export_project {
                self.invoke(
                    "get_export_job",
                    json!({"projectId":project_id}),
                    cx,
                );
            }
            if self.cache.get("identity-analysis").is_some_and(|v| {
                matches!(
                    v["status"].as_str(),
                    Some("reading" | "analyzing" | "sending" | "generating")
                )
            }) {
                self.invoke("get_identity_analysis", json!({}), cx);
            }
            if self
                .cache
                .get("ai")
                .is_some_and(|v| v["chatgpt"]["signIn"]["status"] == "awaitingBrowser")
            {
                self.invoke("get_ai_settings", json!({"refreshModels":false}), cx);
            }
        }
        self.prune_notices(cx);
    }

    fn removal_message(&self, command: &Value) -> Option<String> {
        let project = self.session.project();
        let id = |value: &Value| value.as_str().and_then(|id| Uuid::parse_str(id).ok());
        let count = |key: &str| command[key].as_array().map_or(0, Vec::len);
        match command["type"].as_str()? {
            "delete_items" => {
                if let Some(linked) = id(&command["linked_ids"][0])
                    .and_then(|id| project.linked.get(&id))
                {
                    return Some(format!("Removed {}.", linked.name));
                }
                if let Some(page) = id(&command["size_ids"][0][0])
                    .and_then(|id| project.page(id).ok())
                {
                    return Some(match id(&command["size_ids"][0][1])
                        .and_then(|id| page.size(id))
                    {
                        Some(size) => format!("Removed {} · {}.", page.name, size.label),
                        None => format!("Removed {}.", page.name),
                    });
                }
                if let Some(page) = id(&command["page_ids"][0])
                    .and_then(|id| project.page(id).ok())
                {
                    return Some(format!("Removed {}.", page.name));
                }
                let removed = count("elements")
                    + count("reference_ids")
                    + count("pointer_ids")
                    + count("request_ids");
                (removed > 0).then(|| {
                    format!(
                        "{removed} {} deleted.",
                        if removed == 1 { "item" } else { "items" }
                    )
                })
            }
            "delete_page" => {
                let page = project.page(id(&command["page_id"])?).ok()?;
                Some(format!("Removed {}.", page.name))
            }
            "remove_page_size" => {
                let page = project.page(id(&command["page_id"])?).ok()?;
                let size = page.size(id(&command["size_id"])?)?;
                Some(format!("Removed the {} size.", size.label))
            }
            "remove_linked_definition" => Some(
                match id(&command["id"]).and_then(|id| project.linked.get(&id)) {
                    Some(linked) => format!("Removed {}.", linked.name),
                    None => "Removed this linked element.".into(),
                },
            ),
            _ => None,
        }
    }
    fn receive(&mut self, name: &str, args: Value, reply: ReplyValue, cx: &mut Context<Self>) {
        let (mut value, typed_project, typed_picture_ids, saved_workspace) = match reply {
            ReplyValue::Value(value) => (value, None, None, false),
            ReplyValue::Workspace(workspace) => (
                workspace.metadata,
                Some(workspace.project),
                workspace.picture_ids,
                false,
            ),
            ReplyValue::Saved(workspace) => (
                json!({
                    "status": "saved",
                    "workspace": workspace.metadata,
                }),
                Some(workspace.project),
                workspace.picture_ids,
                true,
            ),
        };
        if name == "get_element_request_drafts" {
            self.receive_element_request_drafts(&args, value);
            cx.notify();
            return;
        }
        if name == "set_element_request_draft" {
            return;
        }
        if matches!(name, "get_mcp_settings" | "set_mcp_enabled" | "rotate_mcp_token") {
            self.cache.remove("mcp-settings-error");
            if let Some(err) = value["error"].as_str().filter(|s| !s.is_empty()) {
                if name == "set_mcp_enabled" {
                    self.error = Some(err.to_owned());
                    self.error_kind = Some((err.to_owned(), "command".into()));
                }
            } else if name == "set_mcp_enabled"
                && self.error.as_deref().is_some_and(|e| e.contains("MCP"))
            {
                self.error = None;
                self.error_kind = None;
            }
            self.cache.insert("mcp-settings".into(), value);
            cx.notify();
            return;
        }
        if matches!(
            name,
            "get_web_search_settings"
                | "set_web_search_settings"
                | "remove_web_search_key"
                | "check_temporary_web_search"
                | "pull_temporary_web_search_image"
                | "run_temporary_web_search_setup"
        ) {
            self.cache.remove("web-search-settings-error");
            if matches!(
                name,
                "pull_temporary_web_search_image" | "run_temporary_web_search_setup"
            ) {
                self.cache.remove("web-search-temporary-active-label");
            }
            if matches!(
                name,
                "get_web_search_settings" | "set_web_search_settings" | "remove_web_search_key"
            ) {
                let keep_temp_draft = name == "get_web_search_settings"
                    && self.pending.iter().any(|job| {
                        matches!(
                            job.command.as_str(),
                            "pull_temporary_web_search_image" | "run_temporary_web_search_setup"
                        )
                    });
                if !keep_temp_draft {
                    self.cache.remove("web-search-provider-draft");
                }
                self.fields.reset_prefix("web-search-setting-");
            }
            if name == "check_temporary_web_search" {
                self.cache.remove("web-search-temporary-notice");
            }
            let outcome_msg = value["temporarySetupOutcome"]["message"]
                .as_str()
                .map(str::to_owned);
            self.cache.insert("web-search-settings-view".into(), value);
            if name == "remove_web_search_key" {
                self.set_notice("Saved Firecrawl key removed.", false, cx);
            } else if name == "set_web_search_settings" {
                self.set_notice("Web Search preferences saved.", false, cx);
            } else if name == "pull_temporary_web_search_image" {
                self.cache.remove("web-search-temporary-notice");
                self.set_notice("SearXNG image downloaded and ready.", false, cx);
            } else if name == "run_temporary_web_search_setup"
                && let Some(msg) = outcome_msg
            {
                self.cache
                    .insert("web-search-temporary-notice".into(), json!(msg));
                self.set_notice(&msg, false, cx);
            }
            cx.notify();
            return;
        }
        if name == "cancel_temporary_web_search_setup" {
            let notice = if self
                .pending
                .iter()
                .any(|job| job.command == "run_temporary_web_search_setup")
            {
                "Canceling Temporary SearXNG setup…"
            } else {
                "SearXNG image download canceled."
            };
            self.set_notice(notice, false, cx);
            cx.notify();
            return;
        }

        if name == "install_update" {
            self.modal = Some(Modal::UpdateInstalled);
            self.allow_close = true;
            self.restart_updated_editor(cx);
            return;
        }
        if matches!(name, "undo_project" | "redo_project") {
            self.set_notice(
                if name == "undo_project" {
                    "Change undone."
                } else {
                    "Change redone."
                },
                false,
                cx,
            );
        }
        if name == "edit_project" {
            let removal = self.removal_message(&args["command"]);
            if let Some(message) = removal {
                self.set_notice(&message, true, cx);
            }
        }
        if (name == "rename_project"
            || (name == "edit_project" && args["command"]["type"] == "rename_project"))
            && self.panel == Some("rename")
        {
            self.panel = None;
        }
        if name == "edit_project"
            && args["command"]["type"] == "set_grid_settings"
            && self.cache.remove("grid-save").is_some()
            && self.panel == Some("grid")
        {
            self.panel = None;
        }
        let previous_project = self.session.project().id;
        let before_history = matches!(name, "undo_project" | "redo_project")
            .then(|| self.session.project().clone());
        let previous_scope = WorkspaceReplyScope::current(&self.workspace);
        let previous_draft_owner = matches!(name, "rename_alternative" | "delete_alternative")
            .then(|| requests::RequestDraftOwner::new(previous_project, &self.workspace));
        if name == "list_generations" && args["projectId"] != json!(previous_project) {
            return;
        }
        if matches!(name, "list_generations" | "get_request_history_entry" | "reply_to_request_history_entry")
            && (self.workspace["project"].is_null() || args["projectId"] != json!(previous_project))
        {
            return;
        }
        if name == "get_request_history_entry" && !self.request_history_matches(&args) {
            return;
        }
        if name == "get_request_history_entry" {
            self.cache.remove("get_request_history_entry-error");
        }
        if matches!(name, "edit_project" | "undo_project" | "redo_project")
            && value.get("geometryDelta").is_some()
        {
            self.accept_geometry_delta(&value);
        }
        if name == "rename_project" {
            self.accept_rename(&value);
        }
        if let Some(project) = typed_project {
            if saved_workspace {
                if let Some(workspace) = value.get_mut("workspace") {
                    self.accept_typed_workspace(name, project, typed_picture_ids, workspace, cx);
                }
                self.modal = None;
            } else {
                self.accept_typed_workspace(name, project, typed_picture_ids, &mut value, cx);
            }
        } else if value.get("project").is_some() && value.get("openProjects").is_some() {
            self.accept_workspace(name, &mut value, cx);
        } else if value.get("workspace").is_some() {
            if let Some(workspace) = value.get_mut("workspace") {
                self.accept_workspace(name, workspace, cx);
            }
            if value["status"] == "saved" {
                self.modal = None;
            }
        }
        if let Some(before) = before_history
            && self.session.project().id == before.id
            && self.session.project().revision != before.revision
        {
            self.reconcile_history_selection(&before);
        }
        if name == "edit_project" && matches!(args["command"]["type"].as_str(),Some("apply_code_drafts" | "publish_code_drafts")) {
            if let Ok(layouts) = serde_json::from_value(args["command"]["layouts"].clone()) {
                self.code.accept_drafts(previous_project, layouts, cx);
            }
            let save = &args["_saveAfterCode"];
            if let Some(command) = save["name"].as_str() {
                self.native_queue.push_front((
                    command.to_owned(),
                    save["args"].clone(),
                    Some(previous_project),
                ));
            }
            if let Some(pending) = self.code.take_pending_after_apply(previous_project) {
                self.dispatch_pending_after_code_apply(pending, cx);
            }
        }
        if let Some(mut owner) = previous_draft_owner {
            let key = if name == "rename_alternative" { "from" } else { "name" };
            if let Some(branch) = args[key].as_str() {
                owner.alternative = Some(branch.to_owned());
                if let Some(draft) = self.suspended_requests.remove(&owner)
                    && name == "rename_alternative"
                {
                    owner.alternative = args["to"].as_str().map(|to| to.trim().to_owned());
                    self.suspended_requests.insert(owner, draft);
                }
            }
        }
        if name == "close_project"
            && let Some(project) = args["projectId"].as_str().and_then(|id| Uuid::parse_str(id).ok())
        {
            self.forget_closed_project(project);
        }
        if let (Some(previous), Some(current)) = (
            previous_scope, WorkspaceReplyScope::current(&self.workspace)
        ) && previous.project == current.project && previous != current {
            self.clear_job_view(current.project);
            self.clear_request_history_selection();
            self.fields.reset_prefix("request-history-reply:");
            if self.panel == Some("generation") {
                self.show_panel("generation", cx);
            }
            self.invoke("get_export_job", json!({"projectId":current.project}), cx);
            self.invoke("get_inline_edit", json!({"projectId":current.project}), cx);
        }
        self.cache.insert(name.into(), value.clone());
        if name == "edit_project"
            && args["command"]["type"] == "group_elements"
            && let Some(page) = args["command"]["page_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
        {
            self.select_group_after_edit(page, &args["command"]["ids"]);
        }
        if previous_project != self.session.project().id && self.workspace["project"].is_object() {
            self.code.clear_pending_after_apply();
            let id = self.session.project().id;
            self.invoke("get_export_job", json!({"projectId":id}), cx);
            self.invoke("get_inline_edit", json!({"projectId":id}), cx);
            if self.panel == Some("generation") {
                self.show_panel("generation", cx);
            }
        }
        if matches!(name, "get_workspace" | "get_app_settings")
            && !self.cache.contains_key("startup-restored")
            && self.cache.contains_key("get_workspace")
            && self.cache.contains_key("get_app_settings")
        {
            self.cache.insert("startup-restored".into(), json!(true));
            if self.workspace["project"].is_null()
                && self
                    .cache
                    .get("get_app_settings")
                    .is_some_and(|v| v["showStartPage"] == false)
            {
                self.new_project(CanvasTemplate::Blank, cx);
            }
        }
        if value["status"] == "conflict" {
            self.modal = None;
            self.save_conflict = Some(value["conflict"].clone());
            self.cache.remove("close-after-save");
            self.cache.remove("quit-save-queue");
        }
        if matches!(
            name,
            "save_project_checked"
                | "save_untitled_project"
                | "save_project_copy"
                | "resolve_save_conflict"
        ) && value["status"] == "cancelled"
        {
            self.cache.remove("close-after-save");
            self.cache.remove("quit-save-queue");
        }
        if value.get("catalogue").is_some() && value.get("credential").is_some() {
            self.cache.insert("ai".into(), value.clone());
        }
        if name == "pick_project_save_path"
            && let Some(path) = value.as_str()
        {
            self.cache.insert("save-path".into(), json!(path));
        }
        if name == "get_export_job" && value.is_null() {
            self.cache.remove("export");
            self.cache.remove(&format!("export:{}", self.session.project().id));
        }
        if name == "list_generations" {
            self.cache.remove("list_generations-error");
        }
        if name == "get_inline_edit"
            && value.is_null()
            && let Some(pid) = args["projectId"].as_str()
        {
            if let Some(owner) = self.workspace["requestOwner"].as_str() {
                self.cache.remove(&format!("inline-edit:{pid}:{owner}"));
                self.cache.remove(&format!("inline-working:{pid}:{owner}"));
            }
        }
        if matches!(
            name,
            "start_inline_edit"
                | "get_inline_edit"
                | "cancel_inline_edit"
                | "apply_inline_variation"
                | "apply_inline_proposed_code"
                | "discard_inline_variations"
                | "pin_inline_variation"
                | "reply_to_request_history_entry"
        ) && !value.is_null()
        {
            if let Some(pid) = value["projectId"].as_str() {
                let owner_suffix = value["owner"]
                    .as_str()
                    .map(|o| format!(":{o}"))
                    .unwrap_or_default();
                self.cache
                    .insert(format!("inline-edit:{pid}{owner_suffix}"), value.clone());
                let working_key = format!("inline-working:{pid}{owner_suffix}");
                if value["status"] == "working" {
                    self.cache.insert(working_key, json!(true));
                } else {
                    self.cache.remove(&working_key);
                }
            }
            self.settle_element_requests(name, &args, &value, cx);
            if matches!(
                value["status"].as_str(),
                Some("applied" | "message" | "variations" | "cancelled")
            ) {
                self.cache.remove("pending-retry-focus");
            }
            if matches!(name, "pin_inline_variation" | "apply_inline_proposed_code") {
                self.invoke("get_workspace", json!({}), cx);
            }
            if matches!(name, "apply_inline_variation" | "discard_inline_variations" | "cancel_inline_edit")
                && matches!(value["status"].as_str(), Some("applied" | "cancelled" | "message"))
            {
                self.variation_previews.clear();
                self.cache.remove("variation-strip-origin");
            }
            if name == "discard_inline_variations"
                && args["variationIndex"].is_null()
                && value["status"] == "cancelled"
                && value["projectId"] == json!(self.session.project().id)
            {
                let dismissed = format!("inline-dismissed:{}", self.session.project().id);
                self.cache.insert(dismissed, value["runId"].clone());
                self.cache.remove("inline-edit");
                self.cache.remove("inline-bar-focused");
                self.cache.remove("inline-bar-pos");
            }
            if value["projectId"] == json!(self.session.project().id) {
                let history_id = value
                    .get("threadId")
                    .filter(|v| v.is_string())
                    .unwrap_or(&value["runId"]);
                let changed = self.cache.get("inline-edit").is_none_or(|run| {
                    run["runId"] != value["runId"]
                        || run["status"] != value["status"]
                        || run["history"].as_array().map(Vec::len)
                            != value["history"].as_array().map(Vec::len)
                });
                if name == "reply_to_request_history_entry" && self.request_history_matches(&args) {
                    if value["status"] == "failed" {
                        let err_msg = value["error"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| value["summary"].as_str().filter(|s| !s.trim().is_empty()))
                            .unwrap_or("Request failed.");
                        self.cache.insert("reply_to_request_history_entry-error".into(), json!(err_msg));
                        self.cache.insert("reply-failed-saved-view".into(), value.clone());
                        self.fields.reset(&format!("request-history-reply:{}", args["requestId"].as_str().unwrap_or_default()));
                    } else {
                        self.cache.remove("reply-failed-saved-view");
                        self.cache.remove("last-request-history-reply-args");
                        self.fields.reset(&format!("request-history-reply:{}", args["requestId"].as_str().unwrap_or_default()));
                        let thread_id = if history_id.is_string() {
                            history_id.clone()
                        } else {
                            args["requestId"].clone()
                        };
                        self.select_request_history(json!({
                            "projectId": value["projectId"],
                            "requestId": thread_id,
                            "source": "inline"
                        }), cx);
                    }
                } else if matches!(name, "start_inline_edit" | "get_inline_edit")
                    && self.cache.get("request-history-selection").is_some_and(|sel| {
                        sel["projectId"] == value["projectId"]
                            && (sel["requestId"] == *history_id || sel["requestId"] == value["runId"])
                    })
                {
                    if value["status"] == "failed" {
                        let track_reply_error = self.cache.contains_key("reply_to_request_history_entry-error")
                            || self.cache.get("pending-retry-focus").and_then(Value::as_str)
                                == Some("request-history-reply-retry")
                            || self.cache.get("reply-failed-saved-view").is_some_and(|v| {
                                v["threadId"] == *history_id || v["runId"] == *history_id
                            });
                        if track_reply_error {
                            let err_msg = value["error"]
                                .as_str()
                                .filter(|s| !s.trim().is_empty())
                                .or_else(|| value["summary"].as_str().filter(|s| !s.trim().is_empty()))
                                .unwrap_or("Request failed.");
                            self.cache.insert("reply_to_request_history_entry-error".into(), json!(err_msg));
                            self.cache.insert("reply-failed-saved-view".into(), value.clone());
                        }
                    } else if matches!(
                        value["status"].as_str(),
                        Some("applied" | "message" | "variations" | "cancelled")
                    ) {
                        self.cache.remove("reply_to_request_history_entry-error");
                        self.cache.remove("reply-failed-saved-view");
                        self.cache.remove("last-request-history-reply-args");
                    }
                }
                if changed {
                    self.refresh_request_history("inline", history_id, cx);
                }
            }
            let dismissed = format!("inline-dismissed:{}", self.session.project().id);
            let stale_non_terminal = self.cache.get("inline-edit").is_some_and(|cur| {
                cur["runId"] == value["runId"]
                    && matches!(
                        cur["status"].as_str(),
                        Some("applied" | "cancelled" | "message" | "failed")
                    )
                    && matches!(value["status"].as_str(), Some("working" | "variations"))
            });
            if value["projectId"] == json!(self.session.project().id)
                && self.cache.get(&dismissed) != Some(&value["runId"])
                && !stale_non_terminal
            {
                self.cache.insert("inline-edit".into(), value.clone());
                let run_id = value["runId"].as_str().unwrap_or_default().to_owned();
                let already_refreshed = self
                    .cache
                    .get("inline-edit-refreshed-run")
                    .and_then(Value::as_str)
                    == Some(run_id.as_str());
                if !run_id.is_empty()
                    && !already_refreshed
                    && value["status"] == "applied"
                    && value["changed"] == true
                {
                    self.cache
                        .insert("inline-edit-refreshed-run".into(), json!(run_id));
                    self.invoke("get_workspace", json!({}), cx);
                }
            }
        }
        if matches!(
            name,
            "prepare_export"
                | "keep_pointer_code"
                | "start_export"
                | "get_export_job"
                | "cancel_export"
        )
            && value["projectId"].is_string()
            && args["preview"] != true
        {
            self.cache.insert(
                format!("export:{}", value["projectId"].as_str().unwrap()),
                value.clone(),
            );
            if value["projectId"] != json!(self.session.project().id) {
                cx.notify();
                return;
            }
        }
        if matches!(
            name,
            "prepare_export"
                | "keep_pointer_code"
                | "start_export"
                | "get_export_job"
                | "cancel_export"
        ) && !value.is_null()
        {
            if args["preview"] != true {
                self.cache.insert("export".into(), value.clone());
                if matches!(name, "prepare_export" | "start_export") {
                    self.cache.remove("export-error");
                }
                if matches!(name, "start_export" | "cancel_export") {
                    self.modal = None;
                }
                if name == "start_export"
                    && matches!(value["status"].as_str(), Some("failed" | "cancelled"))
                    && let Some(message) = value["message"].as_str().filter(|text| !text.is_empty())
                {
                    self.cache.insert("export-error".into(), json!(message));
                }
            }
            if value["status"] == "ready" {
                self.native_queue
                    .push_front(("get_workspace".into(), json!({}), None));
            }
            if let Some(url) = value.pointer("/result/previewUrl").and_then(Value::as_str) {
                if self.preview_url.as_deref() != Some(url)
                    || matches!(name, "prepare_export" | "start_export")
                {
                    self.close_preview_cef();
                }
                self.preview_url = Some(url.into());
                self.preview_failed = false;
                if args["preview"] == true {
                    self.preview_revision = Some(self.session.project().revision);
                }
            }
        }
        if name == "pick_export_destination"
            && let Some(path) = value.get("path").and_then(Value::as_str)
        {
            self.remember_export_folder(path.to_owned(), cx);
        }
        if name == "save_ai_settings" {
            for key in ["ai-dirty", "ai-image-draft", "ai-reasoning-value"] {
                self.cache.remove(key);
            }
        }

        if name == "edit_project"
            && matches!(
                args["command"]["type"].as_str(),
                Some("add_request" | "update_request")
            )
            && self.cache.get("submitted-request").is_some_and(|r| {
                r["id"] == args["command"]["request"]["id"]
                    && r["text"] == json!(self.fields.value("request-text", cx))
            })
        {
            self.fields.reset("request-text");
            for key in [
                "submitted-request",
                "editing-request",
                "request-area",
                "request-targets",
                "request-attachments",
            ] {
                self.cache.remove(key);
            }
        }
        if matches!(
            name,
            "save_project_checked"
                | "save_untitled_project"
                | "save_project_copy"
                | "resolve_save_conflict"
        ) {
            self.invoke("get_recent_projects", json!({}), cx);
        }
        if matches!(name, "set_recent_project_pin" | "forget_recent_project") {
            self.invoke("get_recent_projects", json!({}), cx);
        }
        if self.panel == Some("history")
            && !self.panels_hidden
            && (previous_project != self.session.project().id
                || value["status"] == "saved"
                || matches!(
                    name,
                    "close_project"
                        | "restore_version"
                        | "switch_alternative"
                        | "create_alternative"
                        | "rename_alternative"
                        | "delete_alternative"
                        | "compact_history"
                ))
        {
            self.refresh_version_history(cx);
        }
        if name == "autosave_project"
            && let Some(workspace) = self.workspace.as_object_mut()
        {
            workspace.insert("recoveryError".into(), value.clone());
        }
        if matches!(name, "open_crash_report" | "dismiss_crash_report") {
            self.crash_details = false;
            self.crash_failure = None;
            self.cache.insert("pending_crash_report".into(), Value::Null);
            self.invoke("pending_crash_report", json!({}), cx);
        }
        if name == "close_project" {
            self.modal = None;
            self.set_notice("Project closed.", false, cx);
        }
        if name == "switch_project" && value["project"].is_object() {
            self.set_notice("Switched project.", false, cx);
        }
        if name == "recover_project" || name == "dismiss_recovery" {
            self.start_discard = None;
            self.invoke("get_workspace", json!({}), cx);
        }
        if name == "recover_project" {
            self.pending_recovery = None;
            self.recovery_confirm = false;
        }
        if matches!(
            name,
            "prepare_website_import_url" | "pick_website_import_source"
        ) && !value.is_null()
        {
            self.import_images.clear();
            self.cache.retain(|key, _| {
                !key.starts_with("identity-")
                    && !key.starts_with("finding-")
                    && !key.starts_with("import-page-")
                    && !key.starts_with("review-")
            });
            self.cache.insert("website-import".into(), value.clone());
        }
        if matches!(
            name,
            "analyze_identity" | "get_identity_analysis" | "cancel_identity_analysis"
        ) {
            self.cache.insert("identity-analysis".into(), value.clone());
            if name == "get_identity_analysis" {
                self.cache.remove("identity-unavailable");
            }
        }
        if name == "import_website_pages" {
            self.import_worker = None;
            self.import_html = None;
            self.clear_import_progress();
            self.panel = None;
            let pages = value["pages"].as_u64().unwrap_or_default();
            let layers = value["layers"].as_u64().unwrap_or_default();
            let left_out = value["warnings"].as_array().map_or(0, Vec::len);
            let mut message = format!(
                "Imported {pages} {} with {layers} {}",
                if pages == 1 { "page" } else { "pages" },
                if layers == 1 { "layer" } else { "layers" }
            );
            if left_out > 0 {
                message.push_str(&format!(
                    "; {left_out} item{} left out",
                    if left_out == 1 { "" } else { "s" }
                ));
            }
            message.push('.');
            self.set_notice(&message, false, cx);
        }
        if name == "prepare_identity_selection" {
            self.cache
                .insert("identity-selection".into(), value.clone());
        }
        if name == "get_app_settings"
            && let Some(layout) = value
                .get("editorLayout")
                .and_then(|v| serde_json::from_value::<super::dock::Layout>(v.clone()).ok())
        {
            self.dock_layout = layout;
        }
        if name == "set_paste_mode" {
            self.load_paste_default(&value);
        }
        if name == "get_app_settings" {
            self.load_recent_commands(&value);
            self.load_paste_default(&value);
            self.load_export_folders(&value);
        }
        if name == "set_diagnostics_opt_in" {
            self.cache.insert("get_app_settings".into(), value.clone());
            if value["diagnosticsOptIn"] != true {
                self.cache.insert("pending_crash_report".into(), Value::Null);
            }
        }
        if matches!(
            name,
            "set_show_start_page"
                | "set_request_enter_sends"
                | "set_editor_theme"
                | "set_editor_layout"
        ) {
            self.invoke("get_app_settings", json!({}), cx);
        }
        if name == "set_editor_ui_scale" {
            if let Some(settings) = self.cache.get_mut("get_app_settings") {
                settings["editorUiScale"] = value["editorUiScale"].clone();
            } else {
                self.cache.insert("get_app_settings".into(), value.clone());
            }
        }
        if name == "set_project_location" || name == "pick_project_location" {
            self.invoke("get_project_location", json!({}), cx);
        }

        if name == "switch_project" && self.cache.contains_key("close-after-save") {
            self.save(cx);
        }
        if value["status"] == "saved" && value["workspace"]["recoveryError"].is_null() {
            self.set_notice("Project saved.", false, cx);
        }
        if value["status"] == "saved"
            && let Some(id) = self.cache.remove("close-after-save")
        {
            self.invoke("__close_project", json!({"projectId":id}), cx);
        }
        if name == "switch_project" && self.cache.contains_key("quit-save-queue") {
            self.save(cx);
        }
        if name == "get_workspace" && self.cache.remove("quit-after-flush").is_some() {
            self.finish_exit_or_update(cx);
        }
        if name == "get_workspace" && self.cache.remove("quit-save-after-flush").is_some() {
            let queue = self.workspace["openProjects"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|p| p["dirty"] == true || self.has_code_drafts_for(&p["id"]))
                .map(|p| p["id"].clone())
                .collect::<Vec<_>>();
            self.cache.insert("quit-save-queue".into(), json!(queue));
            self.continue_quit_saves(cx);
        }
        if value["status"] == "saved" && self.cache.contains_key("quit-save-queue") {
            if let Some(queue) = self
                .cache
                .get_mut("quit-save-queue")
                .and_then(Value::as_array_mut)
                && !queue.is_empty()
            {
                queue.remove(0);
            }
            self.continue_quit_saves(cx);
        }
        self.next_native(cx);
        cx.notify();
    }
    fn accept_rename(&mut self, view: &Value) {
        let Some(project_id) = view["projectId"].as_str().and_then(|id| Uuid::parse_str(id).ok())
        else {
            return;
        };
        let (Some(name), Some(previous), Some(revision)) = (
            view["name"].as_str(),
            view["previousRevision"].as_u64(),
            view["revision"].as_u64(),
        ) else {
            return;
        };
        if project_id != self.session.project().id {
            return;
        }
        if previous != self.session.project().revision {
            self.resync_workspace();
            return;
        }
        if self.session.apply_rename(revision, name.to_owned()).is_err() {
            self.resync_workspace();
            return;
        }
        if view["dirty"] == true {
            self.last_autosave = Instant::now();
        }
        if let Some(project) = self.workspace["project"].as_object_mut() {
            project.insert("name".into(), json!(name));
            project.insert("revision".into(), json!(revision));
        }
        if let Some(workspace) = self.workspace.as_object_mut() {
            for key in [
                "dirty",
                "canUndo",
                "canRedo",
                "history",
                "openProjects",
                "anyDirty",
            ] {
                if let Some(value) = view.get(key) {
                    workspace.insert(key.into(), value.clone());
                }
            }
        }
    }

    fn accept_geometry_delta(&mut self, view: &Value) {
        let Ok(delta) = serde_json::from_value::<desegnos_core::GeometryDelta>(view["geometryDelta"].clone()) else {
            self.resync_workspace();
            return;
        };
        let Some(mut metadata) = view["metadata"].as_object().cloned() else {
            self.resync_workspace();
            return;
        };
        let page = delta.page_id;
        let size = delta.size_id;
        let has_changes = delta.has_changes();
        let before_project = has_changes.then(|| self.session.project().clone());
        if self.session.apply_geometry_delta(delta).is_err() {
            self.resync_workspace();
            return;
        }
        if let Some(before_project) = before_project {
            self.cef_canvas
                .sync_live_rects_for_transition(&before_project, self.session.project());
        }
        if metadata.get("dirty") == Some(&Value::Bool(true)) {
            self.last_autosave = Instant::now();
        }
        let project = self.session.project();
        metadata.insert("project".into(), json!({
            "id": project.id,
            "name": project.name,
            "revision": project.revision,
        }));
        self.workspace = Value::Object(metadata);
        if has_changes {
            self.refresh_geometry_page(page, Some(size));
        }
    }

    fn resync_workspace(&mut self) {
        self.native_queue
            .retain(|(name, _, _)| name != "get_workspace");
        self.native_queue
            .push_front(("get_workspace".into(), json!({}), None));
    }

    pub(super) fn accept_workspace(&mut self, name: &str, view: &mut Value, cx: &mut Context<Self>) {
        let project = take_workspace_project(view);
        if project.is_null() {
            self.adopt_workspace(name, view, None, None, cx);
            return;
        }
        let omitted = project["picturesOmitted"] == true;
        let picture_ids = if omitted {
            match serde_json::from_value::<Vec<Uuid>>(project["pictureIds"].clone()) {
                Ok(ids) => Some(ids),
                Err(_) => {
                    self.resync_workspace();
                    return;
                }
            }
        } else {
            None
        };
        let mut project = project;
        if omitted
            && let Some(fields) = project.as_object_mut()
        {
            fields.remove("picturesOmitted");
            fields.remove("pictureIds");
        }
        match serde_json::from_value::<Project>(project) {
            Ok(project) => self.adopt_workspace(name, view, Some(project), picture_ids, cx),
            Err(error) => {
                self.error = Some(format!("The native project could not be read: {error}"));
            }
        }
    }

    fn accept_typed_workspace(
        &mut self,
        name: &str,
        project: Project,
        picture_ids: Option<Vec<Uuid>>,
        view: &mut Value,
        cx: &mut Context<Self>,
    ) {
        self.adopt_workspace(name, view, Some(project), picture_ids, cx);
    }

    fn adopt_workspace(
        &mut self,
        name: &str,
        view: &mut Value,
        project: Option<Project>,
        picture_ids: Option<Vec<Uuid>>,
        cx: &mut Context<Self>,
    ) {
        let before = self.session.project().id;
        let revision = self.session.project().revision;
        let before_pages = self
            .session
            .project()
            .pages
            .iter()
            .map(|page| page.id)
            .collect::<Vec<_>>();
        let Some(mut project) = project else {
            self.finish_workspace_adoption(name, view, false, before, revision, before_pages);
            return;
        };
        if view["dirty"] == true && (project.revision != revision || project.id != before) {
            self.last_autosave = Instant::now();
        }
        if let Some(picture_ids) = picture_ids {
            let current = self.session.project();
            if project.id != current.id || !picture_ids.iter().eq(current.pictures.keys()) {
                self.resync_workspace();
                return;
            }
            project.pictures = current.pictures.clone();
        }
        let before_project = (project.id == before && !replaces_code_scope(name))
            .then(|| self.session.project().clone());
        match Session::adopt(project) {
            Ok(session) => self.session = session,
            Err(error) => {
                self.error = Some(format!("The native project could not be read: {error}"));
                return;
            }
        }
        if let Some(before_project) = before_project {
            self.cef_canvas
                .sync_live_rects_for_transition(&before_project, self.session.project());
        }
        if replaces_code_scope(name) {
            let project = self.session.project().id;
            self.code.forget_project(project);
            if self.cache.get("pending-cut").is_some_and(|cut| cut["projectId"] == json!(project)) {
                self.cache.remove("pending-cut");
            }
            self.width_preview = None;
            self.cef_canvas.invalidate_document();
        } else if self.code.update_draft_owners(self.session.project()) {
            self.set_notice("Undo the removal to recover your Code drafts.", true, cx);
        }
        self.finish_workspace_adoption(name, view, true, before, revision, before_pages);
    }

    fn finish_workspace_adoption(
        &mut self,
        name: &str,
        view: &mut Value,
        has_project: bool,
        before: Uuid,
        revision: u64,
        before_pages: Vec<Uuid>,
    ) {
        let previous_owner = self.workspace["project"].is_object()
            .then(|| requests::RequestDraftOwner::new(before, &self.workspace));
        let next_owner = has_project
            .then(|| requests::RequestDraftOwner::new(self.session.project().id, view));
        let same_session = self.workspace["history"]["sessionId"].is_string()
            && self.workspace["history"]["sessionId"] == view["history"]["sessionId"];
        let follows_owner = has_project && before == self.session.project().id && same_session
            && (name == "rename_alternative" || self.workspace["untitled"] == true && view["untitled"] == false);
        let changes_owner = previous_owner != next_owner && !follows_owner;
        if self.workspace["requestOwner"] != view["requestOwner"] {
            self.clear_request_owner_view();
        }
        let had_project = previous_owner.is_some();
        if changes_owner && let Some(owner) = previous_owner {
            self.suspend_request_draft(owner);
        }
        if has_project {
            let after_pages = self
                .session
                .project()
                .pages
                .iter()
                .map(|page| page.id)
                .collect::<Vec<_>>();
            if after_pages != before_pages {
                self.cache.remove("export-error");
            }
            if changes_owner && had_project {
                if self.play.is_some(){
                    self.restore_play_editor_context(before);
                    self.set_tool("select");
                }
                self.tab_workspaces.insert(
                    before,
                    TabWorkspaceState {
                        show_rulers: self.show_rulers,
                        show_guides: self.show_guides,
                        canvas_paused: self.canvas_paused,
                        camera: self.camera,
                        needs_fit: self.needs_fit,
                        selected: self.selected,
                        additional: self.additional.clone(),
                        selected_items: self.selected_items.clone(),
                        boundary: self.boundary,
                        reference: self.reference,
                        pointer: self.pointer,
                        collapsed_layers: self.collapsed_layers.clone(),
                    },
                );
            }
            if changes_owner&&self.cache.remove("insert-icon").is_some(){
                self.cache.remove("insert-kind");
                self.set_tool("select");
            }
            if before != self.session.project().id {
                if self.import_worker.is_some()
                    || self.import_html.is_some()
                    || self.cache.contains_key("import-token")
                {
                    self.native_queue.push_back(("cancel_website_import".into(), json!({}), None));
                }
                self.import_worker = None;
                self.import_html = None;
                self.cache.remove("import-token");
                self.import_images.clear();
                self.asset_thumbnails.clear();
                self.asset_loading = 0;
                self.inline_text = None;
                self.clear_inline_format();
                self.inline_deferred_native=None;
                self.inline_deferred_mode=None;
                self.deferred_mode_after_edit=None;
                self.paint_format=false;
                self.text_draft = None;
                self.layer_field = None;
                self.vector_edit = None;
                self.input_router.overlays.clear();
                self.fields.reset_prefix("request-element:");
                self.fields.reset("layer-rename-input");
                self.fields.reset("view-rename-input");
                self.fields.reset("layers-search");
                self.cache.remove("layer-rename");
                self.cache.remove("view-rename");
                if self.panel == Some("menu") {
                    self.panel = None;
                }
                self.width_preview = None;
                self.fields.reset("asset-search");
                self.cache.remove("asset-page");
                self.cache.retain(|key, _| {
                    !key.starts_with("identity-")
                        && !key.starts_with("finding-")
                        && !key.starts_with("review-")
                        && !key.starts_with("import-")
                        && key != "website-import"
                });
                for key in [
                    "rule-edit",
                    "rule-scope",
                    "rule-protected",
                    "style-edit",
                    "style-edit-italic",
                ] {
                    self.cache.remove(key);
                }
                self.fields.reset_prefix("rule-input-");
                self.fields.reset_prefix("style-edit-");
                self.fields.reset_prefix("property");
                self.clear_request_history_selection();
                self.cache.remove("request-history-limit");
                self.fields.reset("export-folder");
                self.cache.remove("export-folder-watch");
                self.cache.remove("export-error");
                for key in ["inline-edit", "list_generations-error", "list_generations", "request-list-first"] {
                    self.cache.remove(key);
                }
                self.fields.clear();
                for prefix in [
                    "canvas-text:",
                    "request-",
                    "boundary-",
                    "layout-",
                    "project-name",
                    "brief-",
                    "view-name-",
                    "reference-",
                    "pointer-comment-",
                ] {
                    self.fields.reset_prefix(prefix);
                }
                for key in [
                    "editing-request",
                    "submitted-request",
                    "request-area",
                    "request-targets",
                    "request-attachments",
                ] {
                    self.cache.remove(key);
                }
                self.play = None;
                self.cache.remove("playing-preview");
                let export_key = format!("export:{}", self.session.project().id);
                if let Some(job) = self.cache.get(&export_key).cloned() {
                    self.cache.insert("export".into(), job);
                } else {
                    self.cache.remove("export");
                }
                self.pointer_start = None;
                self.close_preview_cef();
                self.preview_url = None;
            }
            if changes_owner {
                self.fields.pickers.clear();
                self.colour_hover_preview=false;
                self.cache.remove("property-signature");
                self.display_project=None;
                self.web_preview_css=None;
                self.reset_tint_preview();
                let next_id = self.session.project().id;
                let saved = self
                    .tab_workspaces
                    .get(&next_id)
                    .cloned()
                    .unwrap_or_default();
                self.show_rulers = saved.show_rulers;
                self.show_guides = saved.show_guides;
                self.canvas_paused = saved.canvas_paused;
                self.camera = saved.camera;
                self.needs_fit = saved.needs_fit;
                self.selected = saved.selected;
                self.additional = saved.additional;
                self.selected_items = saved.selected_items;
                self.boundary = saved.boundary;
                self.selected_boundary = None;
                self.additional_boundaries.clear();
                self.reference = saved.reference;
                self.pointer = saved.pointer;
                self.collapsed_layers = saved.collapsed_layers;
                self.input_router.bump_tab_epoch();
                self.input_router.overlays.clear();
                self.cef_canvas.clear_pending_picks();
                self.discard_active_gesture_for_tab_switch();
                self.image_crop = None;
                self.inline_text = None;
                self.clear_inline_format();
                self.inline_deferred_native=None;
                self.inline_deferred_mode=None;
                self.deferred_mode_after_edit=None;
                self.paint_format=false;
                self.text_draft = None;
                self.layer_field = None;
                self.vector_edit = None;
                self.cache.remove("layer-rename");
                self.cache.remove("view-rename");
                self.fields.reset("layer-rename-input");
                self.fields.reset("view-rename-input");
                self.fields.reset("layers-search");
                if self.panel == Some("menu") {
                    self.panel = None;
                }
                self.reset_grid_draft();
                self.released_selection = None;
                self.guide_edit = None;
                self.guide_hover = None;
                if let Some(owner) = next_owner {
                    self.restore_request_draft(&owner);
                }
            }
            if matches!(
                name,
                "new_untitled_project"
                    | "open_project"
                    | "open_recent_project"
                    | "switch_project"
                    | "recover_project"
            ) || (name == "get_workspace" && self.cache.remove("mcp-enter-canvas").is_some())
            {
                self.home = false;
            }
            if changes_owner||before != self.session.project().id
                || revision != self.session.project().revision
                || replaces_code_scope(name)
            {
                self.refresh();
            }
        } else {
            if had_project {
                self.release_last_project();
            }
            self.home = true;
        }
        view["project"] = if has_project {
            json!({
                "id": self.session.project().id,
                "name": self.session.project().name,
                "revision": self.session.project().revision,
            })
        } else {
            Value::Null
        };
        self.workspace = view.clone();
    }
    fn clear_job_view(&mut self, project: Uuid) {
        for kind in ["export", "inline-dismissed"] {
            self.cache.remove(&format!("{kind}:{project}"));
        }
        for key in [
            "export", "inline-edit", "inline-edit-refreshed-run",
            "list_generations", "list_generations-error",
            "get_export_job", "export-error", "request-list-first",
        ] {
            self.cache.remove(key);
        }
    }

    fn forget_closed_project(&mut self, project: Uuid) {
        self.tab_workspaces.remove(&project);
        self.code.forget_project(project);
        self.suspended_requests.retain(|owner, _| owner.project != project);
        self.forget_closed_request_drafts(project);
        self.job_started.retain(|_, timing| timing.project != project);
        for kind in ["export", "inline-dismissed", "sent-element-requests"] {
            self.cache.remove(&format!("{kind}:{project}"));
        }
        let inline_prefix = format!("inline-edit:{project}");
        let working_prefix = format!("inline-working:{project}");
        self.cache
            .retain(|k, _| !k.starts_with(&inline_prefix) && !k.starts_with(&working_prefix));
        let id = json!(project);
        self.cache.retain(|_, value| value["projectId"] != id);
    }

    fn release_last_project(&mut self) {
        let closed = self.session.project().id;
        self.clear_job_view(closed);
        self.clear_request_history_selection();
        if self.panel != Some("settings") {
            self.panel = None;
        }
        self.session = Self::home_session();
        self.colour_hover_preview=false;
        self.display_project = None;
        self.released_selection = None;
        self.guide_edit = None;
        self.input_router.bump_tab_epoch();
        self.cef_canvas.clear_pending_picks();
        self.discard_active_gesture_for_tab_switch();
        self.image_crop = None;
        self.fields.reset_prefix("request-");
        self.fields.reset_prefix("property");
        self.fields.reset_prefix("canvas-text:");
        self.fields.reset("inline-followup");
        self.fields.clear();
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.boundary = None;
        self.selected_boundary = None;
        self.additional_boundaries.clear();
        self.reference = None;
        self.pointer = None;
        self.pointer_start = None;
        self.inline_text = None;
                self.clear_inline_format();
                self.inline_deferred_native=None;
                self.inline_deferred_mode=None;
                self.deferred_mode_after_edit=None;
                self.paint_format=false;
        self.text_draft = None;
        self.input_router.overlays.clear();
        self.polygon_points.clear();
        self.polygon_redo.clear();
        self.history_trigger_focus = None;
        self.history_trigger_local = false;
        self.nudge_interrupted = true;
        self.request_cursor = None;
        self.play = None;
        self.width_preview = None;
        self.close_preview_cef();
        self.preview_url = None;
        self.preview_wait = None;
        self.preview_page = None;
        self.preview_revision = None;
        self.preview_epoch = self.preview_epoch.wrapping_add(1);
        if self.import_worker.is_some()
            || self.import_html.is_some()
            || self.cache.contains_key("import-token")
        {
            self.native_queue.push_back(("cancel_website_import".into(), json!({}), None));
        }
        self.import_worker = None;
        self.import_html = None;
        self.cache.remove("import-token");
        self.import_images.clear();
        self.asset_thumbnails.clear();
        self.asset_loading = 0;
        if self.cache.remove("insert-icon").is_some(){self.cache.remove("insert-kind");self.set_tool("select");}
        self.reference_images.clear();
        self.cache.retain(|key, _| !key.starts_with("import-")
            && !key.starts_with("identity-") && key != "website-import"
            && key != "request-attachments");
        self.needs_fit = true;
    }

    pub(super) fn pending_edit_project_count(&self) -> usize {
        self.pending
            .iter()
            .filter(|p| p.command == "edit_project")
            .count()
            + self
                .native_queue
                .iter()
                .filter(|(command, ..)| command == "edit_project")
                .count()
    }

    pub(super) fn has_pending_edit_project(&self) -> bool {
        self.pending_edit_project_count() > 0
    }

    pub(super) fn flush_deferred_mode_after_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.has_pending_edit_project() || self.cef_inline_editing() {
            return;
        }
        if let Some((mode, owner)) = self.deferred_mode_after_edit.take()
            && owner == self.session.project().id
        {
            match mode {
                "play" => self.toggle_play(window, cx),
                "preview" => self.preview(window, cx),
                _ => {}
            }
        }
    }

    pub(super) fn working(&self) -> bool {
        self.native_busy
            || !self.native_queue.is_empty()
            || self.any_inline_request_busy()
            || self.any_export_busy()
            || self.pending.iter().any(|p| p.command == "analyze_identity")
            || self.cache.get("identity-analysis").is_some_and(|v| {
                matches!(
                    v["status"].as_str(),
                    Some("reading" | "analyzing" | "sending" | "generating")
                )
            })
    }
    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        if self.workspace["project"].is_null() {
            return;
        }
        if self.workspace["untitled"] == true {
            self.fields.reset("save-name");
            self.cache.remove("save-path");
            self.cache.remove("save-error");
            self.modal = Some(Modal::Save);
            cx.notify();
        } else {
            self.invoke("save_project_checked", json!({"saveAs":false}), cx);
        }
    }
    pub(super) fn has_code_drafts_for(&self, id: &Value) -> bool {
        id.as_str().and_then(|id| Uuid::parse_str(id).ok())
            .is_some_and(|id| self.code.has_drafts(Some(id)))
    }
    pub(super) fn save_as(&mut self, cx: &mut Context<Self>) {
        if self.workspace["untitled"] == true || self.workspace["project"].is_null() {
            self.save(cx);
            return;
        }
        self.flush_properties(cx);
        self.invoke("save_project_checked", json!({"saveAs":true}), cx);
    }
    pub(super) fn save_named(&mut self, cx: &mut Context<Self>) {
        self.cache.remove("save-error");
        let name = self.fields.value("save-name", cx);
        let path = self.cache.get("save-path").cloned().unwrap_or(Value::Null);
        self.invoke(
            "save_untitled_project",
            json!({"name":name,"path":path}),
            cx,
        );
    }
    pub(super) fn continue_quit_saves(&mut self, cx: &mut Context<Self>) {
        let next = self
            .cache
            .get("quit-save-queue")
            .and_then(Value::as_array)
            .and_then(|q| q.first())
            .cloned();
        if let Some(id) = next {
            if self.workspace["project"]["id"] == id {
                self.save(cx);
            } else {
                self.invoke("switch_project", json!({"projectId":id}), cx);
            }
        } else {
            self.cache.remove("quit-save-queue");
            self.finish_exit_or_update(cx);
        }
    }
    pub(super) fn finish_exit_or_update(&mut self, cx: &mut Context<Self>) {
        if self.code.has_drafts(None) {
            self.modal = Some(Modal::Quit);
            cx.notify();
            return;
        }
        if self.saving_element_requests() {
            self.cache.insert("exit-after-request-drafts".into(), json!(true));
            return;
        }
        self.close_preview_cef();
        self.import_worker = None;
        if let Some(version) = self.cache.get("update-version").cloned() {
            self.cache.remove("update-progress");
            self.modal = Some(Modal::Quit);
            self.invoke("install_update", json!({"version":version}), cx);
        } else if self.cache.remove("restart-interface").is_some() {
            self.flush_usage(cx);
            self.restart_updated_editor(cx);
        } else {
            self.allow_close = true;
            cx.quit();
        }
    }
    pub(super) fn restart_updated_editor(&mut self, cx: &mut Context<Self>) {
        match self.backend.restart() {
            Ok(()) => {
                self.allow_close = true;
                cx.quit();
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
    pub(super) fn open_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_cef.is_some() || self.preview_failed {
            return;
        }
        let Some(url) = self.preview_url.clone() else {
            return;
        };
        let token = Uuid::new_v4().to_string();
        self.cache.insert("preview-token".into(), json!(token));
        let limits = self.preview_viewport_limits();
        if self.try_open_cef_preview(&url, &token, limits, window, cx) {
            self.preview_wait = Some(Instant::now());
            cx.notify();
            return;
        }
        self.fail_cef_preview("Preview could not open because the bundled CEF worker is unavailable.", cx);
    }

    pub(super) fn fail_cef_preview(&mut self, message: &str, cx: &mut Context<Self>) {
        self.close_preview_cef();
        self.preview_wait = None;
        self.preview_failed = true;
        self.error = Some(message.to_owned());
        cx.notify();
    }

    fn preview_viewport_limits(&self) -> [u32; 2] {
        let project = self.session.project();
        let layout = self
            .active_layout_in(project)
            .filter(|(page, _)| self.preview_page.is_none_or(|id| id == page.id))
            .map(|(_, layout)| layout)
            .or_else(|| {
                self.preview_page
                    .and_then(|id| project.page(id).ok())
                    .and_then(|page| page.sizes.first())
            });
        layout.map_or([1440, 900], |size| [size.width, size.height])
    }
}

fn replaces_code_scope(command: &str) -> bool {
    matches!(command, "switch_alternative" | "create_alternative" | "delete_alternative" | "restore_version")
}

fn advertises_picture_cache(command: &str) -> bool {
    !matches!(
        command,
        "get_workspace"
            | "list_generations"
            | "get_request_history_entry"
            | "reply_to_request_history_entry"
            | "get_export_job"
            | "get_identity_analysis"
            | "get_app_settings"
            | "get_ai_settings"
            | "get_web_search_settings"
            | "get_mcp_settings"
            | "set_mcp_enabled"
            | "rotate_mcp_token"
            | "check_temporary_web_search"
            | "cancel_temporary_web_search_setup"
            | "get_project_history"
            | "set_editor_ui_scale"
            | "set_editor_layout"
            | "set_recent_commands"
            | "record_usage"
            | "end_history_step"
            | "autosave_project"
            | "rename_project"
    )
}

fn take_workspace_project(view: &mut Value) -> Value {
    view.get_mut("project").map(Value::take).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::{advertises_picture_cache, take_workspace_project};
    use serde_json::json;

    #[test]
    fn advertises_pictures_for_workspace_replies_and_unknown_commands() {
        for command in [
            "edit_project",
            "edit_project_delta",
            "undo_project_delta",
            "redo_project_delta",
            "save_project_checked",
            "save_project_copy",
            "import_context",
            "import_website_pages",
            "keep_pointer_code",
            "recover_project",
            "get_future_workspace_reply",
        ] {
            assert!(advertises_picture_cache(command), "{command}");
        }
        for command in [
            "get_workspace",
            "get_app_settings",
            "list_generations",
            "get_export_job",
            "get_identity_analysis",
            "get_ai_settings",
            "autosave_project",
            "rename_project",
        ] {
            assert!(!advertises_picture_cache(command), "{command}");
        }
    }

    #[test]
    fn takes_nested_workspace_project_and_keeps_missing_as_null() {
        let mut view = json!({"status": "saved", "workspace": {"project": {"id": "p"}, "dirty": true}});
        let project = take_workspace_project(&mut view["workspace"]);
        assert_eq!(project["id"], "p");
        assert!(view["workspace"]["project"].is_null());
        assert_eq!(view["workspace"]["dirty"], true);

        let mut empty = json!({"openProjects": []});
        assert!(take_workspace_project(&mut empty).is_null());
        assert!(empty.get("project").is_none());
    }
}
