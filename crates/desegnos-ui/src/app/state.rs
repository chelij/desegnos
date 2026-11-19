use super::*;
impl AppView {
    pub(super) fn invoke(&mut self, command: &str, args: Value, cx: &mut Context<Self>) {
        if !self.grouping && Self::mutates_history(command) {
            self.history_group = 0;
            self.redo_group = 0;
        }
        // Each project open replaces any recovery banner still up, as React's
        // `requestProjectOpen` clears it before trying.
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
    fn mutates_history(command: &str) -> bool {
        matches!(
            command,
            "edit_project"
                | "undo_project"
                | "redo_project"
                | "__page"
                | "new_untitled_project"
                | "open_project"
                | "open_recent_project"
                | "switch_project"
                | "close_project"
                | "import_context"
                | "apply_generation"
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
    fn ordered(command: &str) -> bool {
        matches!(
            command,
            "__page"
                | "__close_project"
                | "get_workspace"
                | "edit_project"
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
                | "apply_generation"
                | "prepare_generation"
                | "prepare_export"
                | "keep_pointer_code"
                | "compact_history"
                | "autosave_project"
                | "close_preview"
        )
    }
    fn send_native(&mut self, command: &str, args: Value, cx: &mut Context<Self>) {
        if matches!(
            command,
            "start_generation" | "retry_generation" | "start_export"
        ) && let Some(id) = args["jobId"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        {
            self.job_started.insert(id, Instant::now());
        }
        let preview = (command == "prepare_export" && args["preview"] == true)
            .then_some(self.preview_epoch);
        let reply = self.backend.request(command, args.clone());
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
            )
            .then(|| self.session.project().id),
            started: Instant::now(),
            args,
            preview,
            reply,
        });
        cx.notify();
    }
    fn next_native(&mut self, cx: &mut Context<Self>) {
        if self.native_busy {
            return;
        }
        while let Some((mut command, mut args, project)) = self.native_queue.pop_front() {
            if project.is_some_and(|id| id != self.session.project().id) {
                self.error=Some("The project changed before that operation could run. Select the intended project and try again.".into());
                continue;
            }
            if command == "__close_project" {
                let id = args["projectId"].clone();
                if self.workspace["openProjects"]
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
            if matches!(
                command.as_str(),
                "edit_project" | "import_context" | "prepare_generation" | "prepare_export"
            ) {
                args["revision"] = json!(self.session.project().revision);
            }
            self.native_busy = true;
            self.send_native(&command, args, cx);
            break;
        }
    }
    pub(super) fn poll(&mut self, cx: &mut Context<Self>) {
        while let Ok((name, value)) = self.backend.events.try_recv() {
            if name == "update-progress" {
                self.cache.insert(name, value);
                cx.notify();
            }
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
                        p.started,
                        p.preview,
                        Err(json!({"message":"The native operation stopped before returning a result. Your work is kept for recovery."})),
                    ));
                }
            }
        }
        for (name, args, project, started, preview, result) in complete {
            if project.is_some_and(|id| id != self.session.project().id) {
                continue;
            }
            // A preview dismissed while its export was being prepared must not come back.
            if preview.is_some_and(|epoch| epoch != self.preview_epoch) {
                if let Ok(value) = &result
                    && let Some(id) = value["jobId"].as_str()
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
            match result {
                Ok(value) => self.receive(&name, args, value, cx),
                Err(error) => {
                    if name == "record_usage" {
                        eprintln!(
                            "Could not record editor activity: {}",
                            error["message"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| error.to_string())
                        );
                        cx.notify();
                        continue;
                    }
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
                    // Export failures stay in the export panel, as React's `exportError` does;
                    // its app-wide banner only carries the other errors.
                    let export_failure = matches!(
                        name.as_str(),
                        "prepare_export"
                            | "start_export"
                            | "get_export_job"
                            | "cancel_export"
                            | "pick_export_destination"
                    ) && !(name == "prepare_export" && args["preview"] == true);
                    // React's untitled-save form catches its own pick and save failures and
                    // shows them inside the dialog (`src/dock/properties.tsx`).
                    if matches!(name.as_str(), "save_untitled_project" | "pick_project_save_path") {
                        self.cache.insert("save-error".into(), json!(message.clone()));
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
                    } else if export_failure {
                        self.cache
                            .insert("export-error".into(), Value::String(message.clone()));
                    } else {
                        self.error = Some(message.clone());
                        self.error_kind = error["kind"]
                            .as_str()
                            .map(|kind| (message.clone(), kind.to_owned()));
                    }
                    if matches!(name.as_str(), "open_in_browser" | "open_preview_link")
                        && let Some(url) = error["url"].as_str()
                    {
                        self.open_failure = Some(OpenFailure {
                            message: message.clone(),
                            url: url.to_owned(),
                        });
                    }
                    if name == "open_crash_report"
                        && let Some(url) = error["url"].as_str()
                    {
                        self.crash_failure = Some(OpenFailure {
                            message: message.clone(),
                            url: url.to_owned(),
                        });
                    }
                    if name == "edit_project" {
                        self.history_group = 0;
                        self.redo_group = 0;
                        self.native_queue
                            .retain(|(command, _, _)| command != "edit_project");
                        self.refresh();
                    }
                    if error["kind"] == "aiSettings" {
                        self.panel = Some("ai");
                    }
                    if name == "get_identity_analysis" {
                        self.cache
                            .insert("identity-unavailable".into(), json!(true));
                    }
                    cx.notify();
                }
            }
            if Self::ordered(&name) {
                self.native_busy = false;
                self.next_native(cx);
            }
        }
        if self
            .preview_wait
            .is_some_and(|at| at.elapsed() > Duration::from_secs(15))
        {
            self.preview_wait = None;
            if self.web.is_some() {
                // The page never reported ready: keep the overlay, hide the frame and
                // offer a retry, as React's failed state does.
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
            if self.pending.iter().any(|p| {
                matches!(
                    p.command.as_str(),
                    "start_export" | "start_generation" | "retry_generation"
                )
            }) {
                cx.notify();
            }
            let generation = self.cache.get("generation").cloned().unwrap_or_default();
            if matches!(
                generation["status"].as_str(),
                Some("generating" | "applying")
            ) {
                self.invoke(
                    "get_generation",
                    json!({"projectId":self.session.project().id}),
                    cx,
                );
            }
            let export = self.cache.get("export").cloned().unwrap_or_default();
            if export["status"] == "sending" {
                self.invoke(
                    "get_export_job",
                    json!({"projectId":export["projectId"]}),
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
    /// What an undoable removal announces, named from the project as it was before the edit.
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
                // A linked size names its boundary too, as React does for a size's removal.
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
    fn receive(&mut self, name: &str, args: Value, value: Value, cx: &mut Context<Self>) {
        if name == "install_update" {
            self.modal = Some(Modal::UpdateInstalled);
            self.allow_close = true;
            self.restart_updated_editor(cx);
            return;
        }
        if name == "copy_text" && self.cache.remove("copy-link").is_some() {
            self.set_notice("Link copied.", false, cx);
        }
        if name == "copy_text" && self.cache.remove("crash-link").is_some() {
            self.cache.insert("crash-link-copied".into(), json!(true));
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
        if name == "edit_project"
            && args["command"]["type"] == "rename_project"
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
        self.cache.insert(name.into(), value.clone());
        if value.get("project").is_some() && value.get("openProjects").is_some() {
            self.accept_workspace(name, &value);
        }
        if let Some(workspace) = value.get("workspace") {
            self.accept_workspace(name, workspace);
            if value["status"] == "saved" {
                self.modal = None;
            }
        }
        // The new group replaces the layers it wrapped, so it takes over the selection
        // once the edit lands, as React's group action does.
        if name == "edit_project"
            && args["command"]["type"] == "group_elements"
            && let Some(page) = args["command"]["page_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
        {
            self.select_group_after_edit(page, &args["command"]["ids"]);
        }
        if previous_project != self.session.project().id && self.workspace["project"].is_object() {
            let id = self.session.project().id;
            self.invoke("get_generation", json!({"projectId":id}), cx);
            self.invoke("get_export_job", json!({"projectId":id}), cx);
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
            // React swaps the save dialog for the conflict notice (`saving.kind` becomes
            // `conflict`), so the modal it was shown from closes.
            self.modal = None;
            self.save_conflict = Some(value["conflict"].clone());
        }
        if value.get("catalogue").is_some() && value.get("credential").is_some() {
            self.cache.insert("ai".into(), value.clone());
        }
        if name == "pick_project_save_path"
            && let Some(path) = value.as_str()
        {
            self.cache.insert("save-path".into(), json!(path));
        }
        if matches!(
            name,
            "prepare_generation"
                | "start_generation"
                | "retry_generation"
                | "get_generation"
                | "cancel_generation"
                | "discard_generation"
                | "prepare_export"
                | "keep_pointer_code"
                | "start_export"
                | "get_export_job"
                | "cancel_export"
        ) && value["projectId"].is_string()
            && args["preview"] != true
        {
            let kind = if name.contains("export") || name == "keep_pointer_code" {
                "export"
            } else {
                "generation"
            };
            self.cache.insert(
                format!("{kind}:{}", value["projectId"].as_str().unwrap()),
                value.clone(),
            );
            if value["projectId"] != json!(self.session.project().id) {
                cx.notify();
                return;
            }
        }
        if matches!(
            name,
            "prepare_generation"
                | "start_generation"
                | "retry_generation"
                | "get_generation"
                | "cancel_generation"
                | "discard_generation"
        ) && !value.is_null()
        {
            self.cache.insert("generation".into(), value.clone());
            self.panel = Some("generation");
            if name == "prepare_generation" {
                self.invoke("start_generation", json!({"jobId":value["jobId"]}), cx);
            }
            if matches!(name, "start_generation" | "retry_generation") {
                self.modal = None;
            }
            // A finished result applies itself, including one restored with the project, as
            // React's automatic flow does. No suggested rule is accepted without the user.
            if value["status"] == "ready" {
                let attempts = value["attempts"].as_array().map_or(0, Vec::len);
                let key = format!(
                    "{}:{attempts}",
                    value["jobId"].as_str().unwrap_or_default()
                );
                let mut applied = self
                    .cache
                    .get("applied-generations")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if !applied.contains(&json!(key)) {
                    applied.push(json!(key));
                    self.cache
                        .insert("applied-generations".into(), json!(applied));
                    self.invoke(
                        "apply_generation",
                        json!({"jobId":value["jobId"],"acceptedDecisionIndices":json!([])}),
                        cx,
                    );
                }
            }
        }
        // Viewing an earlier generation is a detour; the live job stays in `generation`, and the
        // next real reply or refresh ends the detour.
        if name == "get_past_generation" && !value.is_null() {
            self.panel = Some("generation");
        }
        if matches!(
            name,
            "prepare_generation"
                | "start_generation"
                | "retry_generation"
                | "get_generation"
                | "cancel_generation"
                | "discard_generation"
        ) {
            self.cache.remove("get_past_generation");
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
            // A preview renders its own temporary folder; it never replaces the export job.
            if args["preview"] != true {
                self.cache.insert("export".into(), value.clone());
                if matches!(name, "prepare_export" | "start_export") {
                    self.cache.remove("export-error");
                }
                if matches!(name, "start_export" | "cancel_export") {
                    self.modal = None;
                }
                // A job that fails after it starts reports itself in the panel too.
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
                    self.web = None;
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
                | "apply_generation"
        ) {
            self.invoke("get_workspace", json!({}), cx);
            self.invoke("get_recent_projects", json!({}), cx);
        }
        if matches!(name, "set_recent_project_pin" | "forget_recent_project") {
            self.invoke("get_recent_projects", json!({}), cx);
        }
        if matches!(
            name,
            "restore_version"
                | "switch_alternative"
                | "create_alternative"
                | "rename_alternative"
                | "delete_alternative"
                | "compact_history"
        ) {
            self.invoke("get_project_history", json!({}), cx);
        }
        if name == "autosave_project" {
            self.invoke("get_workspace", json!({}), cx);
        }
        if name == "open_crash_report" {
            self.crash_failure = None;
            self.cache.insert("pending_crash_report".into(), Value::Null);
        }
        if matches!(name, "open_crash_report" | "dismiss_crash_report") {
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
            self.import_web = None;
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
        if name == "get_app_settings" {
            self.load_recent_commands(&value);
            self.load_paste_default(&value);
            self.load_export_folders(&value);
        }
        if matches!(
            name,
            "set_show_start_page" | "set_editor_theme" | "set_editor_layout"
        ) {
            self.invoke("get_app_settings", json!({}), cx);
        }
        if name == "set_project_location" || name == "pick_project_location" {
            self.invoke("get_project_location", json!({}), cx);
        }

        if name == "switch_project" && self.cache.contains_key("close-after-save") {
            self.save(cx);
        }
        if value["status"] == "saved" {
            self.set_notice("Project saved.", false, cx);
        }
        if value["status"] == "saved"
            && let Some(id) = self.cache.remove("close-after-save")
        {
            self.invoke("close_project", json!({"projectId":id,"discard":false}), cx);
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
                .filter(|p| p["dirty"] == true)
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
        let _ = args;
        self.next_native(cx);
        cx.notify();
    }
    fn accept_workspace(&mut self, name: &str, view: &Value) {
        let before = self.session.project().id;
        let revision = self.session.project().revision;
        let before_pages = self
            .session
            .project()
            .pages
            .iter()
            .map(|page| page.id)
            .collect::<Vec<_>>();
        // The native host also throttles recovery writes. Start the idle interval
        // after the latest committed edit, so its next tick cannot fall just
        // before a native write becomes due and leave the last edit waiting.
        if view["dirty"] == true
            && (view["project"]["revision"].as_u64() != Some(revision)
                || view["project"]["id"] != json!(before))
        {
            self.last_autosave = Instant::now();
        }
        if !view["project"].is_null() {
            match serde_json::from_value::<Project>(view["project"].clone())
                .and_then(|p| Session::new(p).map_err(serde::de::Error::custom))
            {
                Ok(session) => self.session = session,
                Err(e) => {
                    self.error = Some(format!("The native project could not be read: {e}"));
                    return;
                }
            }
            let after_pages = self
                .session
                .project()
                .pages
                .iter()
                .map(|page| page.id)
                .collect::<Vec<_>>();
            // An error about a boundary that was added or removed no longer describes the export.
            if after_pages != before_pages {
                self.cache.remove("export-error");
            }
            if before != self.session.project().id {
                self.import_web = None;
                self.import_html = None;
                self.import_images.clear();
                self.asset_thumbnails.clear();
                self.asset_loading = 0;
                self.inline_text = None;
                self.text_draft = None;
                self.request_draft = None;
                self.width_preview = None;
                self.width_slider = None;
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
                // The export folder is per project, so the field takes the new project's.
                self.fields.reset("export-folder");
                self.cache.remove("export-folder-watch");
                self.cache.remove("export-error");
                self.property_fields.clear();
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
                for kind in ["generation", "export"] {
                    let key = format!("{kind}:{}", self.session.project().id);
                    if let Some(job) = self.cache.get(&key).cloned() {
                        self.cache.insert(kind.into(), job);
                    } else {
                        self.cache.remove(kind);
                    }
                }
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                self.boundary = None;
                self.reference = None;
                self.pointer = None;
                self.pointer_start = None;
                self.needs_fit = true;
                self.web = None;
                self.preview_url = None;
            }
            if before != self.session.project().id || revision != self.session.project().revision {
                self.refresh();
            }
            if matches!(
                name,
                "new_untitled_project"
                    | "open_project"
                    | "open_recent_project"
                    | "switch_project"
                    | "recover_project"
            ) {
                self.home = false;
            }
        } else {
            self.play = None;
            self.home = true;
            self.web = None;
            self.preview_url = None;
        }
        self.workspace = view.clone();
    }
    pub(super) fn working(&self) -> bool {
        self.native_busy
            || !self.native_queue.is_empty()
            || self.pending.iter().any(|p| {
                matches!(
                    p.command.as_str(),
                    "prepare_generation"
                        | "start_generation"
                        | "retry_generation"
                        | "start_export"
                        | "analyze_identity"
                )
            })
            || self.cache.get("identity-analysis").is_some_and(|v| {
                matches!(
                    v["status"].as_str(),
                    Some("reading" | "analyzing" | "sending" | "generating")
                )
            })
            || self.cache.iter().any(|(key, value)| {
                (key.starts_with("generation:")
                    || key.starts_with("export:")
                    || key == "generation"
                    || key == "export")
                    && matches!(
                        value["status"].as_str(),
                        Some("generating" | "applying" | "sending")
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
            // A fresh form starts with no chosen file, as React's `useState(null)` does.
            self.cache.remove("save-path");
            self.cache.remove("save-error");
            self.modal = Some(Modal::Save);
            cx.notify();
        } else {
            self.invoke("save_project_checked", json!({"saveAs":false}), cx);
        }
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
        self.web = None;
        self.import_web = None;
        if let Some(version) = self.cache.get("update-version").cloned() {
            self.cache.remove("update-progress");
            self.modal = Some(Modal::Quit);
            self.invoke("install_update", json!({"version":version}), cx);
        } else {
            self.allow_close = true;
            cx.quit();
        }
    }
    pub(super) fn restart_updated_editor(&mut self, cx: &mut Context<Self>) {
        match self.backend.restart() {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
    pub(super) fn open_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.web.is_some() {
            // The page stays hidden until it reports back, so the overlay's loading state shows.
            let show = self.modal.is_none()
                && self.panel.is_none()
                && !self.home
                && self.preview_wait.is_none()
                && !self.preview_failed;
            if let Some(web) = &self.web {
                let _ = web.set_visible(show);
            }
            return;
        }
        let Some(url) = &self.preview_url else {
            return;
        };
        let source = serde_json::to_string(url).unwrap().replace('<', "\\u003c");
        let token = Uuid::new_v4().to_string();
        self.cache.insert("preview-token".into(), json!(token));
        let html = format!(
            r#"<!doctype html>
<style>body{{margin:0;background:white}}iframe{{width:100vw;height:100vh;border:0}}</style>
<iframe sandbox="allow-scripts allow-forms allow-popups allow-modals"></iframe>
<script>
const frame=document.querySelector('iframe');
function send(event){{window.ipc.postMessage(JSON.stringify({{event,token:'{token}'}}));}}
addEventListener('keydown',e=>{{if(e.key==='Escape'){{e.preventDefault();send('preview-escape');}}}},true);
addEventListener('message',e=>{{
  if(e.source!==frame.contentWindow||e.origin!=='null')return;
  if(e.data==='desegnos:preview-escape')send('preview-escape');
  if(e.data==='desegnos:preview-ready')send('preview-ready');
}});
frame.src={source};
</script>"#
        );
        let messages = self.messages.clone();
        let popups = self.messages.clone();
        // Choose the native host before the builder: on Wayland the WebView is built into a
        // GTK window, while X11 and other platforms keep Wry's embedded child.
        let host = browser::BrowserHost::preview(self.messages.clone(), token.clone());
        let builder = wry::WebViewBuilder::new()
            .with_html(html)
            .with_new_window_req_handler(move |url, _| {
                popups
                    .borrow_mut()
                    .push(json!({"event":"preview-link","token":token,"url":url}));
                wry::NewWindowResponse::Deny
            })
            .with_bounds(self.preview_bounds(window))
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
                self.web = Some(web);
                self.preview_wait = Some(Instant::now());
                cx.notify();
            }
            Err(e) => {
                self.error = Some(format!("Preview could not open: {e}"));
                self.preview_url = None;
                cx.notify();
            }
        }
    }
}
