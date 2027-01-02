use super::code_targets::{self, Tab, Targets};
use super::*;
use gpui_component::input::{Input, InputEvent, InputState, RopeExt as _};

#[path = "code_drawer_format.rs"]
mod formatting;
#[path = "code_drawer_colours.rs"]
mod colours;
#[path = "code_drawer_assist.rs"]
mod assist;

pub(super) const DEFAULT_WIDTH: f64 = 480.;
const MIN_WIDTH: f64 = 260.;
const MAX_WIDTH: f64 = 840.;
const CANVAS_RESERVE: f64 = 200.;
const EDITOR_SHORTCUTS: &str = "DesegnosCode > Input";
const HIGHLIGHT_QUIET: Duration = Duration::from_millis(40);

gpui::actions!(desegnos_code, [Apply]);

pub(crate) fn bind_keys(cx:&mut App) {
    use super::actions::action_gpui_keys;
    use gpui_component::input::{MoveToStart,MoveToEnd,Redo,Undo,Search,Paste};
    let mut keys=Vec::new();
    for key in action_gpui_keys("applyCode"){keys.push(KeyBinding::new(&key,Apply,Some(EDITOR_SHORTCUTS)));}
    for key in action_gpui_keys("codeStart"){keys.push(KeyBinding::new(&key,MoveToStart,Some(EDITOR_SHORTCUTS)));}
    for key in action_gpui_keys("codeEnd"){keys.push(KeyBinding::new(&key,MoveToEnd,Some(EDITOR_SHORTCUTS)));}
    for key in action_gpui_keys("undo"){keys.push(KeyBinding::new(&key,Undo,Some(EDITOR_SHORTCUTS)));}
    for key in action_gpui_keys("redo"){
        keys.push(KeyBinding::new(&key,Redo,Some(EDITOR_SHORTCUTS)));
        keys.push(KeyBinding::new(&key,Redo,Some("Input")));
    }
    for key in action_gpui_keys("findCode"){keys.push(KeyBinding::new(&key,Search,Some(EDITOR_SHORTCUTS)));}
    for key in action_gpui_keys("pasteChoice"){keys.push(KeyBinding::new(&key,Paste,Some("Input")));}
    cx.bind_keys(keys);
}

pub(super) fn dock_width_for_split(window: f64, dock: f64) -> f64 {
    dock.min((window - LEFT - MIN_WIDTH - CANVAS_RESERVE).max(200.))
}

pub(super) fn split_width(window: f64, dock: f64, preferred: f64) -> f64 {
    let max = (window - LEFT - dock - CANVAS_RESERVE).clamp(0., MAX_WIDTH);
    preferred.clamp(MIN_WIDTH.min(max), max)
}

type EditorKey = (Uuid, Uuid, Uuid);

struct Editor {
    input: Entity<InputState>,
    focus: FocusHandle,
    source: String,
    baseline: SharedString,
    dirty: bool,
    conflict: bool,
    range: Option<std::ops::Range<usize>>,
    assist:assist::Assistance,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DomScope {
    pub session: Uuid,
    pub artboard: (Uuid, Uuid),
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PendingAfterCodeApply {
    pub(super) project: Uuid,
    pub(super) request_args: Value,
    pub(super) notice: Option<String>,
    pub(super) clear_request_draft: bool,
    pub(super) clear_inline_followup: bool,
    pub(super) clear_open_element_request: bool,
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    pub(super) tab: Tab,
    pub(super) keep_tab_on_jump: bool,
    layout: Option<EditorKey>,
    revision: Option<u64>,
    editors: BTreeMap<Tab, Editor>,
    saved_drafts: BTreeMap<EditorKey, BTreeMap<Tab, Editor>>,
    removed_owners: BTreeSet<EditorKey>,
    pending_transforms: BTreeMap<(EditorKey, Tab), String>,
    pub(super) pending_after_apply: Option<PendingAfterCodeApply>,
    focus_next: bool,
    task: Option<Task<()>>,
    jump: Option<(EditorKey, Tab, Uuid)>,
    jump_task: Option<Task<()>>,
    targets: Targets,
    pub dom_scope: Option<DomScope>,
    pub request: u64,
    pub dom_rects: Vec<Rect>,
    assistance_scope:Option<(EditorKey,Tab)>,
}

impl State {
    pub(super) fn set_pending_after_apply(&mut self, pending: PendingAfterCodeApply) {
        self.pending_after_apply = Some(pending);
    }

    pub(super) fn take_pending_after_apply(
        &mut self,
        project: Uuid,
    ) -> Option<PendingAfterCodeApply> {
        let pending = self.pending_after_apply.take()?;
        (pending.project == project).then_some(pending)
    }

    pub(super) fn clear_pending_after_apply(&mut self) -> Option<PendingAfterCodeApply> {
        self.pending_after_apply.take()
    }

    pub(super) fn has_pending_after_apply(&self, project: Uuid) -> bool {
        self.pending_after_apply
            .as_ref()
            .is_some_and(|pending| pending.project == project)
    }

    #[cfg(test)]
    pub(super) fn set_tab_state_for_test(
        &mut self,
        tab: super::code_targets::Tab,
        dirty: bool,
        conflict: bool,
    ) {
        let ed = self
            .editors
            .get_mut(&tab)
            .unwrap_or_else(|| panic!("expected mounted Code editor for {}", tab.key()));
        ed.dirty = dirty;
        ed.conflict = conflict;
    }

    #[cfg(test)]
    pub(super) fn tab_text_for_test(&self, tab: super::code_targets::Tab, cx: &App) -> String {
        self.editors
            .get(&tab)
            .unwrap_or_else(|| panic!("expected mounted Code editor for {}", tab.key()))
            .input
            .read(cx)
            .value()
            .to_string()
    }

    #[cfg(test)]
    pub(super) fn set_tab_text_for_test(
        &mut self,
        tab: super::code_targets::Tab,
        text: String,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = {
            let ed = self
                .editors
                .get_mut(&tab)
                .unwrap_or_else(|| panic!("expected mounted Code editor for {}", tab.key()));
            ed.dirty = text != ed.baseline.as_ref();
            ed.input.clone()
        };
        input.update(cx, |state, cx| state.set_value(text, window, cx));
    }

    #[cfg(test)]
    pub(super) fn reset_tab_to_baseline_for_test(
        &mut self,
        tab: super::code_targets::Tab,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (input, baseline) = {
            let ed = self
                .editors
                .get_mut(&tab)
                .unwrap_or_else(|| panic!("expected mounted Code editor for {}", tab.key()));
            ed.dirty = false;
            ed.conflict = false;
            (ed.input.clone(), ed.baseline.to_string())
        };
        input.update(cx, |state, cx| state.set_value(baseline, window, cx));
    }
    fn buffers(
        &self,
    ) -> impl Iterator<Item = (EditorKey, &BTreeMap<Tab, Editor>)> {
        self.layout
            .map(|key| (key, &self.editors))
            .into_iter()
            .chain(self.saved_drafts.iter().map(|(&key, tabs)| (key, tabs)))
    }

    pub fn has_drafts(&self, project: Option<Uuid>) -> bool {
        self.buffers().any(|(key, tabs)| {
            project.is_none_or(|project| key.0 == project)
                && !self.removed_owners.contains(&key)
                && tabs.values().any(|editor| editor.dirty)
        })
    }

    pub fn has_recoverable_drafts(&self, project: Uuid) -> bool {
        self.buffers().any(|(key, tabs)| {
            key.0 == project && tabs.values().any(|editor| editor.dirty)
        })
    }

    pub fn update_draft_owners(&mut self, project: &Project) -> bool {
        let missing = missing_draft_owners(project, self.buffers().filter_map(|(key, tabs)| {
            tabs.values().any(|editor| editor.dirty).then_some(key)
        }));
        let newly_removed = missing.iter().any(|key| !self.removed_owners.contains(key));
        self.removed_owners.retain(|key| key.0 != project.id);
        self.removed_owners.extend(missing);
        newly_removed
    }

    pub fn forget_project(&mut self, project: Uuid) {
        self.saved_drafts.retain(|(id, _, _), _| *id != project);
        self.removed_owners.retain(|key| key.0 != project);
        self.pending_transforms.retain(|(key, _), _| key.0 != project);
        if self.layout.is_some_and(|(id, _, _)| id == project) {
            self.layout = None;
            self.revision = None;
            self.editors.clear();
            self.jump = None;
            self.jump_task.take();
            self.clear_highlights();
        }
    }

    pub fn has_conflict_for(&self, project: Uuid, only: Option<(Uuid, Uuid)>) -> bool {
        self.buffers().any(|(key, tabs)| {
            key.0 == project
                && !self.removed_owners.contains(&key)
                && only.is_none_or(|target| target == (key.1, key.2))
                && tabs.values().any(|editor| editor.conflict)
        })
    }

    pub fn drafts_to_apply(
        &self,
        project: Uuid,
        only: Option<(Uuid, Uuid)>,
        cx: &App,
    ) -> Vec<desegnos_core::LayoutCodeDraft> {
        collect_scope_drafts(
            self.buffers().map(|(key, tabs)| {
                let snapshots: BTreeMap<Tab, (String, String, bool)> = tabs
                    .iter()
                    .map(|(&tab, editor)| {
                        (
                            tab,
                            (
                                editor.source.clone(),
                                editor.input.read(cx).text().to_string(),
                                editor.dirty,
                            ),
                        )
                    })
                    .collect();
                (key, snapshots)
            }),
            &self.removed_owners,
            project,
            only,
        )
    }

    pub fn accept_drafts(
        &mut self,
        project: Uuid,
        layouts: Vec<desegnos_core::LayoutCodeDraft>,
        cx: &App,
    ) {
        for draft in layouts {
            let key = (project, draft.page_id, draft.size_id);
            let mut to_reload = Vec::new();
            let editors = if self.layout == Some(key) {
                Some(&mut self.editors)
            } else {
                self.saved_drafts.get_mut(&key)
            };
            let Some(editors) = editors else { continue };
            for (tab, written) in [(Tab::Html, draft.html), (Tab::Css, draft.css), (Tab::Js, draft.js)] {
                let transformed_from = self.pending_transforms.remove(&(key, tab));
                if let Some(written) = written
                    && let Some(editor) = editors.get_mut(&tab)
                    && editor.source == written.expected
                {
                    let current_text = editor.input.read(cx).text().to_string();
                    let stamped_current_matches = tab == Tab::Html
                        && current_text != written.text
                        && desegnos_core::stamp_code_draft_data_d_hooks(
                            &written.expected,
                            &current_text,
                            desegnos_core::deterministic_code_draft_hook_seed(
                                project,
                                draft.page_id,
                                draft.size_id,
                                &current_text,
                            ),
                        )
                        .html
                            == written.text;
                    if stamped_current_matches
                        || should_reload_after_accepted_draft(
                            &current_text,
                            &written.text,
                            transformed_from.as_deref(),
                        )
                    {
                        to_reload.push(tab);
                        continue;
                    }
                    editor.dirty = current_text != written.text;
                    editor.baseline = written.text.clone().into();
                    editor.source = written.text;
                    editor.conflict = false;
                }
            }
            for tab in to_reload {
                editors.remove(&tab);
            }
        }
    }

    pub fn clear_dom(&mut self) {
        self.request = self.request.wrapping_add(1);
        self.dom_rects.clear();
        self.dom_scope = None;
    }

    fn clear_highlights(&mut self) -> bool {
        let mut changed = !self.targets.is_empty() || !self.dom_rects.is_empty();
        self.targets = Targets::default();
        self.task.take();
        if let Some(editor)=self.editors.get_mut(&self.tab){
            changed|=editor.assist.completion.is_some();editor.assist.dismiss_completion(editor.range.as_ref());
        }
        self.clear_dom();
        changed
    }
}

fn collect_scope_drafts(
    buffers: impl IntoIterator<Item = (EditorKey, BTreeMap<Tab, (String, String, bool)>)>,
    removed_owners: &BTreeSet<EditorKey>,
    project: Uuid,
    only: Option<(Uuid, Uuid)>,
) -> Vec<desegnos_core::LayoutCodeDraft> {
    buffers
        .into_iter()
        .filter(|(key, _)| {
            key.0 == project
                && !removed_owners.contains(key)
                && only.is_none_or(|target| target == (key.1, key.2))
        })
        .filter_map(|((_, page_id, size_id), tabs)| {
            let draft = |tab| {
                let (expected, text, dirty) = tabs.get(&tab)?;
                if !*dirty {
                    return None;
                }
                let text = if tab == Tab::Html
                    && !text.to_ascii_lowercase().contains("data-desegnos-model")
                {
                    let seed = desegnos_core::deterministic_code_draft_hook_seed(
                        project, page_id, size_id, text,
                    );
                    desegnos_core::stamp_code_draft_data_d_hooks(expected, text, seed).html
                } else {
                    text.clone()
                };
                Some(desegnos_core::CodeDraft {
                    expected: expected.clone(),
                    text,
                })
            };
            let (html, css, js) = (draft(Tab::Html), draft(Tab::Css), draft(Tab::Js));
            (html.is_some() || css.is_some() || js.is_some()).then_some(
                desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html,
                    css,
                    js,
                },
            )
        })
        .collect()
}

fn should_reload_after_accepted_draft(
    current_text: &str,
    written_text: &str,
    transformed_from: Option<&str>,
) -> bool {
    current_text != written_text
        && transformed_from.is_some_and(|before| current_text == before)
}

fn build_transformed_layout_draft(
    page_id: Uuid,
    size_id: Uuid,
    base: &desegnos_core::PageCode,
    next: desegnos_core::PageCode,
    open_tabs: &BTreeMap<Tab, (String, bool)>,
) -> Option<desegnos_core::LayoutCodeDraft> {
    let build_tab = |tab: Tab, base_text: &str, next_text: String| {
        let (expected, dirty) = open_tabs
            .get(&tab)
            .map(|(source, dirty)| (source.clone(), *dirty))
            .unwrap_or_else(|| (base_text.to_owned(), false));
        if next_text == expected && !dirty {
            return None;
        }
        Some(desegnos_core::CodeDraft {
            expected,
            text: next_text,
        })
    };
    let html = build_tab(Tab::Html, &base.html, next.html);
    let css = build_tab(Tab::Css, &base.css, next.css);
    let js = build_tab(Tab::Js, &base.js, next.js);
    (html.is_some() || css.is_some() || js.is_some()).then_some(desegnos_core::LayoutCodeDraft {
        page_id,
        size_id,
        html,
        css,
        js,
    })
}

fn missing_draft_owners(
    project: &Project,
    owners: impl IntoIterator<Item = EditorKey>,
) -> BTreeSet<EditorKey> {
    owners.into_iter().filter(|&(id, page, size)| {
        id == project.id && project.page(page).ok().and_then(|p| p.size(size)).is_none()
    }).collect()
}

impl AppView {
    pub(super) fn code_for_layout(&self, page_id: Uuid, size_id: Uuid) -> desegnos_core::PageCode {
        let project = self.session.project();
        if let Ok(page) = project.page(page_id)
            && let Some(code) = page.size(size_id).and_then(|size| size.code().map(|source| source.as_ref()))
        {
            return code.clone();
        }
        desegnos_core::generate_layout_code(project, page_id, size_id).unwrap_or_default()
    }

    fn code_boundary(&self) -> Option<(Uuid, &desegnos_core::PageSize)> {
        let (page, layout) = self.active_layout_in(self.session.project())?;
        Some((page.id, layout))
    }

    pub(super) fn code_is_docked(&self) -> bool {
        self.code.open
            && !self.home
            && !self.presenting()
            && !self.session.project().pages.is_empty()
    }

    pub(super) fn code_split_width(&self, window_width: f64) -> f64 {
        if self.code_is_docked() {
            split_width(
                window_width,
                self.dock_width(window_width),
                self.dock_layout.code_width,
            )
        } else {
            0.
        }
    }

    pub(super) fn open_code_css_for_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.tab = Tab::Css;
        self.code.keep_tab_on_jump = true;
        if !self.code.open {
            self.toggle_code_pane(window, cx);
        } else {
            self.code.focus_next = true;
            self.code.jump = None;
            cx.notify();
        }
    }

    pub(super) fn toggle_code_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = f64::from(window.viewport_size().width);
        let before = self.right_inset(width);
        self.code.open = !self.code.open;
        self.code.focus_next = self.code.open;
        if !self.code.open {
            self.code.jump = None;
            self.code.jump_task.take();
            self.code.clear_highlights();
            if let Some(editor)=self.code.editors.get_mut(&self.code.tab){
                editor.assist.analysis_task.take();
            }
            self.code.assistance_scope=None;
            window.focus(&self.focus);
        }
        self.camera[0] += (before - self.right_inset(width)) / 2.;
        if self.code.open
            && let Some((_, size)) = self.code_boundary()
        {
            let rect = size.rect();
            let (left, _, view_width, _) = self.surface_box(window);
            let zoom = self.camera[2];
            let page_left = self.camera[0] + rect.x * zoom;
            let page_width = rect.width * zoom;
            if page_width <= view_width
                && (page_left < left || page_left + page_width > left + view_width)
            {
                self.camera[0] = left + (view_width - page_width) / 2. - rect.x * zoom;
            }
        }
        cx.notify();
    }

    pub(super) fn resize_code_pane(&mut self, w: f64, x: f64, offset: f64) {
        let before = self.code_split_width(w);
        let dock = self.dock_width(w);
        self.dock_layout.code_width = split_width(w, dock, w - dock - x + offset).max(MIN_WIDTH);
        self.camera[0] += (before - self.code_split_width(w)) / 2.;
    }

    pub(super) fn code_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.code.open
            && self.code.editors.get(&self.code.tab).is_some_and(|editor| {
                editor.focus.is_focused(window) || editor.focus.contains_focused(window, cx)
            })
    }

    pub(super) fn find_code(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.code_is_docked() || self.code_scope_changing() {
            return false;
        }
        let Some(editor) = self.code.editors.get(&self.code.tab) else {
            return false;
        };
        let focus = editor.focus.clone();
        window.defer(cx, move |window, cx| {
            focus.dispatch_action(&gpui_component::input::Search, window, cx);
        });
        true
    }

    fn jump_to_selected_code(
        &mut self,
        key: EditorKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.code.tab;
        let target = self.selected.filter(|&(page, _, size)| (page, size) == (key.1, key.2));
        let next = target.map(|(_, id, _)| (key, tab, id));
        if next == self.code.jump {
            return;
        }
        let previous = std::mem::replace(&mut self.code.jump, next);
        self.code.jump_task.take();
        let Some((_, _, id)) = next else { return };
        let Some(editor) = self.code.editors.get(&tab) else { return };
        let input = editor.input.clone();
        let source = input.read(cx).text().clone();
        let snapshot = source.clone();
        let html_snapshot = if matches!(tab, Tab::Css | Tab::Js) {
            self.code
                .editors
                .get(&Tab::Html)
                .map(|ed| ed.input.read(cx).text().to_string())
                .or_else(|| {
                    desegnos_core::generate_layout_code(self.session.project(), key.1, key.2)
                        .ok()
                        .map(|code| code.html)
                })
        } else {
            None
        };
        let keep_tab = std::mem::take(&mut self.code.keep_tab_on_jump);
        let fallback = !keep_tab
            && tab != Tab::Html
            && previous.is_none_or(|(old, _, element)| old != key || element != id);
        let background = cx.background_executor().clone();
        self.code.jump_task = Some(cx.spawn_in(window, async move |app, cx| {
            let position = background
                .spawn(async move {
                    let at = code_targets::element_offset(
                        tab,
                        &snapshot.to_string(),
                        html_snapshot.as_deref(),
                        id,
                    )?;
                    Some(snapshot.offset_to_position(at))
                })
                .await;
            let _ = app.update_in(cx, |app, window, cx| {
                if !app.code.open || app.code.tab != tab || app.code.jump != next || app.selected != target
                    || app.code.editors.get(&tab).is_none_or(|editor| editor.input != input)
                    || input.read(cx).text() != &source
                {
                    return;
                }
                if let Some(position) = position {
                    let focus = window.focused(cx);
                    input.update(cx, |field, cx| {
                        field.set_cursor_position(position, window, cx);
                        field.scroll_position_to_top(position, cx);
                    });
                    if let Some(focus) = focus {
                        window.focus(&focus);
                    } else {
                        window.blur();
                    }
                } else if fallback {
                    app.code.tab = Tab::Html;
                    app.code.clear_highlights();
                }
                cx.notify();
            });
        }));
    }

    fn code_editing(&self, window: &Window) -> bool {
        self.code.open
            && self
                .code
                .editors
                .get(&self.code.tab)
                .is_some_and(|editor| editor.focus.is_focused(window))
    }

    fn code_input_changed(
        &mut self,
        tab: Tab,
        input: Entity<InputState>,
        content_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.code.open || self.code.tab != tab {
            return;
        }
        let Some(editor) = self
            .code
            .editors
            .get_mut(&tab)
            .filter(|editor| editor.input == input)
        else {
            return;
        };
        if content_changed {
            let stale=!editor.assist.diagnostics.is_empty()||editor.assist.completion.is_some();
            editor.assist.changed();
            if stale{cx.notify();}
            let dirty = input.read(cx).text() != editor.baseline.as_ref();
            if std::mem::replace(&mut editor.dirty, dirty) != dirty {
                cx.notify();
            }
        }
        if !window.is_window_active() || !editor.focus.is_focused(window) {
            let had_popup=editor.assist.completion.is_some();
            editor.assist.dismiss_completion(editor.range.as_ref());
            editor.range = None;
            if self.code.clear_highlights()||had_popup{cx.notify();}
            if content_changed{self.schedule_code_diagnostics(window,cx);}
            return;
        }
        let range = input.update(cx, |field, cx| {
            let range = field.selected_text_range(true, window, cx)?.range;
            let text = field.text();
            Some(text.offset_utf16_to_offset(range.start)..text.offset_utf16_to_offset(range.end))
        });
        if !content_changed && editor.range == range {
            return;
        }
        editor.range = range.clone();
        if editor.assist.completion.is_some(){cx.notify();}
        editor.assist.hide_completion();
        let generation=editor.assist.generation;
        let owner=self.code.layout;
        self.code.task.take();
        let Some(range) = range else {
            if content_changed{self.schedule_code_diagnostics(window,cx);}
            return
        };
        let source = input.read(cx).text().clone();
        let timer = cx.background_executor().timer(HIGHLIGHT_QUIET);
        let background = cx.background_executor().clone();
        self.code.task = Some(cx.spawn_in(window, async move |app, cx| {
            timer.await;
            let search_range=range.clone();
            let snapshot=source.clone();
            let (targets,completion) = background
                .spawn(async move {
                    let text=source.to_string();
                    let completion=(tab==Tab::Css&&search_range.is_empty())
                        .then(||desegnos_core::css_var_completion(&text,search_range.start)).flatten();
                    (code_targets::targets(tab,&text,search_range),completion)
                }).await;
            let _ = app.update_in(cx, |app, window, cx| {
                if !app.code.open||app.code.layout!=owner||app.code.tab!=tab||!window.is_window_active(){return;}
                let locked=app.code_layout_read_only();
                let Some(editor)=app.code.editors.get_mut(&tab)else{return};
                if editor.input!=input||!editor.focus.is_focused(window)||editor.assist.generation!=generation
                    ||editor.range.as_ref()!=Some(&range)||input.read(cx).text()!=&snapshot{return}
                let changed=editor.assist.completion!=completion;
                editor.assist.completion=if locked{None}else{completion};
                if app.code.targets!=targets{
                    app.code.targets = targets;
                    app.code.clear_dom();
                    cx.notify();
                }else if changed{cx.notify();}
            });
        }));
        if content_changed{self.schedule_code_diagnostics(window,cx);}
    }

    pub(super) fn refresh_code_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.code.editors.get(&self.code.tab) {
            self.code_input_changed(self.code.tab, editor.input.clone(), false, window, cx);
        }
    }

    fn code_editor(
        &mut self,
        tab: Tab,
        source: String,
        baseline: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Editor {
        code_targets::register_languages();
        let input = cx.new(|cx| {
            let mut field = InputState::new(window, cx)
                .code_editor(tab.language_name())
                .soft_wrap(false)
                .line_number(true)
                .searchable(true)
                .default_value(baseline.clone());
            field.lsp.document_color_provider = Some(std::rc::Rc::new(colours::CodeColours(tab)));
            field
        });
        let focus = input.focus_handle(cx);
        let changes = cx.subscribe_in(&input, window, move |view, input, event, window, cx| {
            view.code_input_changed(
                tab,
                input.clone(),
                matches!(event, InputEvent::Change),
                window,
                cx,
            );
            if matches!(event, InputEvent::Blur) && !view.code_has_focus(window, cx) {
                view.auto_apply_valid_code_draft_on_blur(cx);
            }
        });
        let cursor = cx.observe_in(&input, window, move |view, input, window, cx| {
            view.code_input_changed(tab, input, false, window, cx);
        });
        Editor {
            input,
            focus,
            source,
            baseline,
            _subscriptions: [changes, cursor],
            range: None,
            assist:Default::default(),
            dirty: false,
            conflict: false,
        }
    }

    fn prepare_code_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Uuid> {
        let (page, size) = self.code_boundary().map(|(page, size)| (page, size.id))?;
        let project = self.session.project();
        let key = (project.id, page, size);
        let revision = project.revision;
        if self.code.layout != Some(key) {
            self.code.focus_next |= self.code_has_focus(window, cx);
            if let Some(previous) = self.code.layout.replace(key) {
                for editor in self.code.editors.values_mut(){
                    editor.assist.analysis_task.take();editor.assist.dismiss_completion(editor.range.as_ref());editor.range=None;
                }
                let mut dirty = std::mem::take(&mut self.code.editors);
                dirty.retain(|_, editor| editor.dirty);
                if !dirty.is_empty() {
                    self.code.saved_drafts.insert(previous, dirty);
                }
            }
            self.code.revision = None;
            self.code.editors = self.code.saved_drafts.remove(&key).unwrap_or_default();
            self.code.clear_highlights();
        }
        let tab = self.code.tab;
        let reload = !self.code.editors.contains_key(&tab);
        if reload || self.code.revision != Some(revision) {
            let code = self.code_for_layout(page, size);
            let shown: Vec<_> = self
                .code
                .editors
                .keys()
                .copied()
                .chain(reload.then_some(tab))
                .collect();
            for tab in shown {
                let source = match tab {
                    Tab::Html => &code.html,
                    Tab::Css => &code.css,
                    Tab::Js => &code.js,
                };
                let existing = self.code.editors.get_mut(&tab);
                if let Some(editor) = existing {
                    if editor.source == *source {
                        editor.conflict = false;
                        continue;
                    }
                    if editor.input.read(cx).text() == source.as_str() {
                        editor.source.clone_from(source);
                        editor.baseline = source.clone().into();
                        editor.dirty = false;
                        editor.conflict = false;
                        continue;
                    }
                    if editor.dirty {
                        editor.conflict = true;
                        continue;
                    }
                    self.code.focus_next |= self.code.tab == tab && editor.focus.is_focused(window);
                }
                let baseline =
                    SharedString::from(formatting::display_source(tab.key(), source).into_owned());
                let editor = self.code_editor(tab, source.clone(), baseline, window, cx);
                self.code.editors.insert(tab, editor);
            }
            self.code.revision = Some(revision);
        }
        if std::mem::take(&mut self.code.focus_next) {
            let focus = self.code.editors.get(&tab)?.focus.clone();
            window.defer(cx, move |window, _| window.focus(&focus));
        }
        self.jump_to_selected_code(key, window, cx);
        Some(page)
    }

    pub(super) fn apply_code(&mut self, cx: &mut Context<Self>) {
        if self.native_busy {
            return;
        }
        let Some((project, page, size)) = self.code.layout else {
            return;
        };
        if self.session.project().id != project || self.code_artboard() != Some((page, size)) {
            return;
        }
        let layouts = self.code.drafts_to_apply(project, Some((page, size)), cx);
        if !layouts.is_empty() {
            self.execute(Command::PublishCodeDrafts { layouts }, cx);
        }
    }

    pub(super) fn auto_apply_valid_code_draft_on_blur(&mut self, cx: &mut Context<Self>) {
        if self.native_busy {
            return;
        }
        let Some((project, page, size)) = self.code.layout else {
            return;
        };
        if self.session.project().id != project || self.code_artboard() != Some((page, size)) {
            return;
        }
        if self.code.has_conflict_for(project, Some((page, size))) {
            return;
        }
        let layouts = self.code.drafts_to_apply(project, Some((page, size)), cx);
        if layouts.is_empty() {
            return;
        }
        let current = self.session.project();
        if current
            .apply(
                current.revision,
                Command::PublishCodeDrafts {
                    layouts: layouts.clone(),
                },
            )
            .is_ok()
        {
            self.execute(Command::PublishCodeDrafts { layouts }, cx);
        }
    }

    pub(super) fn dispatch_pending_after_code_apply(
        &mut self,
        pending: PendingAfterCodeApply,
        cx: &mut Context<Self>,
    ) {
        if pending.clear_request_draft {
            self.request_draft = None;
            self.cache.remove("request-targets");
            self.cache.remove("request-area");
            self.fields.reset("request-draft");
        }
        if pending.clear_inline_followup {
            self.fields.reset("inline-followup");
        }
        if pending.clear_open_element_request {
            self.input_router.overlays.close_element_request();
        }
        self.request_variations=1;
        if self.panel != Some("generation") {
            self.cache.remove("inline-started-from-history");
        }
        self.invoke("start_inline_edit", pending.request_args, cx);
        if let Some(notice) = pending.notice {
            self.set_notice(&notice, false, cx);
        }
    }

    pub(super) fn run_request_after_code_drafts(
        &mut self,
        scope: Option<(Uuid, Uuid)>,
        pending: PendingAfterCodeApply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let project = self.session.project().id;
        if self.code.has_drafts(Some(project)) {
            if self.code.has_conflict_for(project, scope) {
                self.set_notice(
                    "Resolve the Code conflict before sending an AI request.",
                    true,
                    cx,
                );
                return false;
            }
            let layouts = self.code.drafts_to_apply(project, scope, cx);
            if !layouts.is_empty() {
                self.code.set_pending_after_apply(pending);
                self.execute(Command::PublishCodeDrafts { layouts }, cx);
                cx.notify();
                return true;
            }
        }
        window.focus(&self.focus);
        self.dispatch_pending_after_code_apply(pending, cx);
        cx.notify();
        true
    }

    fn commit_transformed_code(
        &mut self,
        project: Uuid,
        page_id: Uuid,
        size_id: Uuid,
        base: &desegnos_core::PageCode,
        next: desegnos_core::PageCode,
        cx: &mut Context<Self>,
    ) {
        let key = (project, page_id, size_id);
        let open_tabs: BTreeMap<Tab, (String, bool)> = [Tab::Html, Tab::Css, Tab::Js]
            .into_iter()
            .filter_map(|tab| {
                self.code
                    .editors
                    .get(&tab)
                    .map(|ed| (tab, (ed.source.clone(), ed.dirty)))
            })
            .collect();
        let Some(draft) =
            build_transformed_layout_draft(page_id, size_id, base, next, &open_tabs)
        else {
            return;
        };
        for (tab, has_draft) in [
            (Tab::Html, draft.html.is_some()),
            (Tab::Css, draft.css.is_some()),
            (Tab::Js, draft.js.is_some()),
        ] {
            if has_draft && let Some(ed) = self.code.editors.get(&tab) {
                self.code
                    .pending_transforms
                    .insert((key, tab), ed.input.read(cx).text().to_string());
            }
        }
        self.execute(
            Command::ApplyCodeDrafts {
                layouts: vec![draft],
            },
            cx,
        );
    }

    fn format_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.code_scope_changing() || self.code_layout_read_only() {
            return;
        }
        if !self.native_busy
            && let Some((project, page_id, size_id)) = self.code.layout
            && self.session.project().id == project
            && self.code_artboard() == Some((page_id, size_id))
            && !self.code.has_conflict_for(project, Some((page_id, size_id)))
            && let Ok(page) = self.session.project().page(page_id)
            && page.size(size_id).is_some()
            && let Ok(base) =
                desegnos_core::generate_layout_code(self.session.project(), page_id, size_id)
        {
            let mut current = base.clone();
            for t in [Tab::Html, Tab::Css, Tab::Js] {
                if let Some(ed) = self.code.editors.get(&t)
                    && ed.dirty
                {
                    let text = ed.input.read(cx).text().to_string();
                    match t {
                        Tab::Html => current.html = text,
                        Tab::Css => current.css = text,
                        Tab::Js => current.js = text,
                    }
                }
            }
            let rewrite_hooks=page.size(size_id).and_then(|size|size.document_source())
                .is_none_or(|doc|desegnos_core::document_cleanup_can_rewrite_hooks(&current,doc));
            let (after_slots, materialized) = if rewrite_hooks { desegnos_core::materialize_model_slots(
                self.session.project(),
                page_id,
                size_id,
                &current,
            ) }else{(current.clone(),0)};
            let (mut humanized, renamed) = if rewrite_hooks {desegnos_core::with_editor_layout_elements(
                self.session.project(),
                page,
                size_id,
                |elements| desegnos_core::humanize_class_names(&after_slots, elements),
            )}else{(after_slots,0)};
            if materialized > 0 || renamed > 0 {
                humanized.html = formatting::display_source("html", &humanized.html).into_owned();
                humanized.css = formatting::display_source("css", &humanized.css).into_owned();
                humanized.js = formatting::display_source("js", &humanized.js).into_owned();
                self.commit_transformed_code(project, page_id, size_id, &base, humanized, cx);
                let msg = match (materialized, renamed) {
                    (m, n) if m > 0 && n > 0 => format!(
                        "Formatted code, expanded {m} {}, and renamed {n} {}.",
                        if m == 1 { "layer" } else { "layers" },
                        if n == 1 { "class" } else { "classes" },
                    ),
                    (m, _) if m > 0 => format!(
                        "Formatted code and expanded {m} {} into HTML/CSS.",
                        if m == 1 { "layer" } else { "layers" },
                    ),
                    (_, n) => format!(
                        "Formatted code and renamed {n} {}.",
                        if n == 1 { "class" } else { "classes" },
                    ),
                };
                self.set_notice(&msg, false, cx);
                return;
            }
        }
        let tab = self.code.tab;
        let Some(editor) = self.code.editors.get(&tab) else {
            return;
        };
        editor.input.update(cx, |input, cx| {
            let source = input.text().to_string();
            if let std::borrow::Cow::Owned(formatted) =
                formatting::display_source(tab.key(), &source)
                && formatted != source
            {
                let end = input.text().offset_to_offset_utf16(input.text().len());
                input.replace_text_in_range(Some(0..end), &formatted, window, cx);
            }
            input.focus(window, cx);
        });
    }

    fn clean_up_code(&mut self, cx: &mut Context<Self>) {
        self.input_router.overlays.close_code_cleanup_menu();
        if self.native_busy || self.code_scope_changing() || self.code_layout_read_only() {
            return;
        }
        let Some((project, page_id, size_id)) = self.code.layout else {
            return;
        };
        if self.session.project().id != project
            || self.code_artboard() != Some((page_id, size_id))
            || self.code.has_conflict_for(project, Some((page_id, size_id)))
        {
            return;
        }
        let Ok(page) = self.session.project().page(page_id) else {
            return;
        };
        let Some(size) = page.size(size_id) else {
            return;
        };
        let Ok(base) = desegnos_core::generate_layout_code(self.session.project(), page_id, size_id) else {
            return;
        };
        let mut current = base.clone();
        for tab in [Tab::Html, Tab::Css, Tab::Js] {
            if let Some(editor) = self.code.editors.get(&tab)
                && editor.dirty
            {
                let text = editor.input.read(cx).text().to_string();
                match tab {
                    Tab::Html => current.html = text,
                    Tab::Css => current.css = text,
                    Tab::Js => current.js = text,
                }
            }
        }
        let rewrite_hooks=size.document_source().is_none_or(|doc|desegnos_core::document_cleanup_can_rewrite_hooks(&current,doc));
        let cleaned_result = if let Some(doc_source) = size.document_source() {
            desegnos_core::clean_document_code_report(&current, Some(doc_source))
        } else {
            let mut live_ids = BTreeSet::new();
            fn collect_ids(elements: &[desegnos_core::Element], out: &mut BTreeSet<Uuid>) {
                for el in elements {
                    out.insert(el.id);
                    collect_ids(&el.children, out);
                }
            }
            collect_ids(&size.elements(), &mut live_ids);
            desegnos_core::clean_orphaned_code(&current, &live_ids).map(|cleaned|(cleaned,false))
        };
        let (after_orphan, removed, preserved_runtime) = match cleaned_result {
            Ok((Some((cleaned, count)),preserved)) => (cleaned, count,preserved),
            Ok((None,preserved)) => (current, 0,preserved),
            Err(error) => {
                self.error = Some(error.0);
                cx.notify();
                return;
            }
        };
        let (after_slots, materialized) = if rewrite_hooks {desegnos_core::materialize_model_slots(
            self.session.project(),
            page_id,
            size_id,
            &after_orphan,
        )}else{(after_orphan,0)};
        let (mut final_code, renamed) = if rewrite_hooks {desegnos_core::with_editor_layout_elements(
            self.session.project(),
            page,
            size_id,
            |elements| desegnos_core::humanize_class_names(&after_slots, elements),
        )}else{(after_slots,0)};
        let stamped_hooks = if rewrite_hooks && size.document_source().is_some() {
            let seed = desegnos_core::deterministic_code_draft_hook_seed(
                self.session.project().id,
                page_id,
                size_id,
                &final_code.html,
            );
            let stamped = desegnos_core::ensure_generated_data_d_hooks(&final_code.html, None, seed);
            let count = stamped.assigned_ids.len();
            if count > 0 {
                final_code.html = stamped.html;
            }
            count
        } else {
            0
        };
        if removed == 0 && materialized == 0 && renamed == 0 && stamped_hooks == 0 {
            self.set_notice(if preserved_runtime {
                "Kept CSS because scripts may use it. Review unused rules in Code."
            }else if !rewrite_hooks{
                "No provably unused CSS found. Kept authored hooks."
            }else{
                "No unused code, model placeholders, or legacy class names found."
            }, false, cx);
            return;
        }
        if materialized > 0 || renamed > 0 || stamped_hooks > 0 {
            final_code.html = formatting::display_source("html", &final_code.html).into_owned();
            final_code.css = formatting::display_source("css", &final_code.css).into_owned();
            final_code.js = formatting::display_source("js", &final_code.js).into_owned();
        }
        self.commit_transformed_code(project, page_id, size_id, &base, final_code, cx);
        let mut parts = Vec::new();
        if removed > 0 {
            parts.push(format!(
                "removed {removed} unused {}",
                if removed == 1 { "item" } else { "items" }
            ));
        }
        if materialized > 0 {
            parts.push(format!(
                "expanded {materialized} {} into HTML/CSS",
                if materialized == 1 { "layer" } else { "layers" }
            ));
        }
        if renamed > 0 {
            parts.push(format!(
                "renamed {renamed} {}",
                if renamed == 1 { "class" } else { "classes" }
            ));
        }
        if stamped_hooks > 0 {
            parts.push(format!(
                "made {stamped_hooks} HTML {} selectable",
                if stamped_hooks == 1 { "element" } else { "elements" }
            ));
        }
        if preserved_runtime {parts.push("kept CSS that scripts may use".into());}
        let summary = parts.join(", ");
        let mut chars = summary.chars();
        let msg = match chars.next() {
            Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
            None => "Cleaned up code.".into(),
        };
        self.set_notice(&msg, false, cx);
    }

    fn ai_clean_up_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input_router.overlays.close_code_cleanup_menu();
        if self.inline_request_busy() {
            self.set_notice("Wait for the current AI request to finish.", true, cx);
            return;
        }
        let Some((page_id, size_id)) = self.code_artboard() else {
            return;
        };
        let project = self.session.project();
        let Ok(session_id) =
            serde_json::from_value::<Uuid>(self.workspace["history"]["sessionId"].clone())
        else {
            self.set_notice("Could not start AI clean up: no active session.", true, cx);
            return;
        };
        let prompt = "Clean up unused and dead code in this layout's HTML, CSS, and JS. Remove orphaned element markup, unused CSS rules, duplicate or unused @keyframes, and dead JS handlers that no longer match any element on the canvas. Preserve every visible element, layout placement, and active interactive behavior unchanged.";
        let pending = PendingAfterCodeApply {
            project: project.id,
            request_args: serde_json::json!({
                "projectId": project.id,
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": Vec::<Uuid>::new(),
                "areaRect": Value::Null,
                "prompt": prompt,
                "history": null,
                "expectedOwner": self.workspace["requestOwner"],
                "expectedScope": [session_id, self.workspace["activeAlternative"]],
                "generationMode": desegnos_core::GenerationMode::Page,
            }),
            notice: Some("Started AI code clean up.".into()),
            clear_request_draft: false,
            clear_inline_followup: false,
            clear_open_element_request: false,
        };
        self.run_request_after_code_drafts(Some((page_id, size_id)), pending, window, cx);
    }

    fn code_artboard(&self) -> Option<(Uuid, Uuid)> {
        let (page, boundary) = self.code_boundary()?;
        (self.code.layout == Some((self.session.project().id, page, boundary.id)))
            .then_some((page, boundary.id))
    }

    pub(super) fn code_selectors(&self, artboard: (Uuid, Uuid)) -> BTreeSet<String> {
        let mut selectors = self.code.targets.selectors.clone();
        let mut missing = self.code.targets.ids.clone();
        if missing.is_empty() {
            return selectors;
        }
        for hit in &self.hits {
            if (hit.page, hit.size) == artboard && hit.painted {
                missing.remove(&hit.element.id);
                if missing.is_empty() {
                    break;
                }
            }
        }
        selectors.extend(missing.into_iter().map(code_targets::id_selector));
        selectors
    }

    pub(super) fn code_highlight_rects(&self, window: &Window) -> Vec<Rect> {
        if self.code.targets.is_empty()
            || !window.is_window_active()
            || !self.code_editing(window)
            || self.preview_open()
        {
            return vec![];
        }
        let Some(artboard) = self.code_artboard() else {
            return vec![];
        };
        let ids = &self.code.targets.ids;
        let mut rects = Vec::new();
        if !ids.is_empty() {
            rects.extend(
                self.hits
                    .iter()
                    .filter(|h| {
                        (h.page, h.size) == artboard && h.painted && ids.contains(&h.element.id)
                    })
                    .map(|h| self.effective_hit_rect(h)),
            );
        }
        if self
            .code
            .dom_scope
            .is_some_and(|scope| scope.artboard == artboard)
            && let Some(world) = self
                .canvas_project()
                .page(artboard.0)
                .ok()
                .and_then(|page| page.sizes.iter().find(|s| s.id == artboard.1))
                .map(|size| size.rect())
        {
            rects.extend(self.code.dom_rects.iter().map(|r| Rect {
                x: r.x + world.x,
                y: r.y + world.y,
                ..*r
            }));
        }
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let [x, y, zoom] = self.camera;
        rects.retain(|r| {
            x + r.x * zoom < right
                && x + (r.x + r.width) * zoom > left
                && y + r.y * zoom < bottom
                && y + (r.y + r.height) * zoom > top
        });
        rects
    }

    pub(super) fn wants_code_dom(&self, window: &Window) -> bool {
        self.code_artboard().is_some()
            && !self.code.targets.is_empty()
            && self.code_editing(window)
            && window.is_window_active()
            && !self.preview_open()
    }

    pub(super) fn render_code_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let window_width = f64::from(window.viewport_size().width);
        let width = self.code_split_width(window_width) as f32;
        if width <= 0. {
            return None;
        }
        self.prepare_code_editor(window, cx)?;
        self.sync_code_assistance(window,cx);
        self.schedule_code_diagnostics(window,cx);
        let (compact_header, header_height, menu_right, menu_width) =
            code_drawer_header_metrics(width);
        let diagnostic=self.render_diagnostic_row(cx);
        let popup=self.render_token_popup(width,header_height,window,cx);
        let locked=self.code_layout_read_only();
        if locked && self.input_router.overlays.has_code_cleanup_menu() {
            self.input_router.overlays.close_code_cleanup_menu();
        }
        let tab = self.code.tab;
        let editor = self.code.editors.get(&tab)?;
        let input_bounds=editor.assist.bounds.clone();
        let (input, conflict) = (editor.input.clone(), editor.conflict);
        let any_dirty = self.code.editors.values().any(|e| e.dirty);
        let any_conflict = self.code.editors.values().any(|e| e.conflict);
        let scope_changing = self.code_scope_changing();
        let t = crate::theme::tokens(cx);

        let code_tabs = [
            (Tab::Html, "HTML", "code-tab-html"),
            (Tab::Css, "CSS", "code-tab-css"),
            (Tab::Js, "JS", "code-tab-js"),
        ];
        let active_code_idx = code_tabs.iter().position(|(id, _, _)| *id == tab).unwrap_or(0);
        let (code_handles, code_disabled) = self.roving_handles(
            "code-drawer-tabs",
            &["html", "css", "js"],
            active_code_idx,
            &[false, false, false],
            cx,
        );
        let switch_code_tab = Rc::new(|s: &mut AppView, id: Tab, cx: &mut Context<AppView>| {
            if let Some(editor) = s.code.editors.get_mut(&s.code.tab) {
                editor.assist.analysis_task.take();
                editor.assist.dismiss_completion(editor.range.as_ref());
            }
            s.cache.remove("code-confirm-reload");
            s.code.tab = id;
            if let Some(editor) = s.code.editors.get_mut(&id) {
                editor.range = None;
            }
            s.code.clear_highlights();
            cx.notify();
        });
        let mut tabs = div().flex().items_center().gap(px(2.)).flex_shrink_0();
        for (idx, (id, label, name)) in code_tabs.into_iter().enumerate() {
            let active = tab == id;
            let tab_editor = self.code.editors.get(&id);
            let modified = tab_editor.is_some_and(|e| e.dirty);
            let tab_conflict = tab_editor.is_some_and(|e| e.conflict);
            let dot_color = if tab_conflict {
                t.warning
            } else if modified {
                t.muted
            } else {
                rgba(0x00000000)
            };
            let tab_tip = if tab_conflict {
                format!("{label} (source changed on canvas)")
            } else if modified {
                format!("{label} (unsaved draft)")
            } else {
                label.to_owned()
            };
            let switch_click = switch_code_tab.clone();
            let switch_key = switch_code_tab.clone();
            let btn = crate::ui::tab(name, label, active, cx)
                .h(px(26.))
                .min_h(px(26.))
                .px(px(if width < 340. { 5. } else { 8. }))
                .gap(px(3.))
                .text_size(px(crate::theme::TEXT_XS))
                .tooltip(crate::ui::tip(tab_tip))
                .on_click(cx.listener(move |s, _, _, cx| {
                    switch_click(s, id, cx);
                    s.code.focus_next = true;
                }))
                .child(div().size(px(4.)).flex_none().rounded_full().bg(dot_color));
            tabs = tabs.child(Self::attach_roving_keys(
                btn,
                idx,
                code_handles.clone(),
                code_disabled.clone(),
                move |s, target, _, cx| {
                    let target_tab = code_tabs[target].0;
                    switch_key(s, target_tab, cx);
                },
                cx,
            ));
        }

        let selected = if self.code_editing(window) && !self.code.targets.is_empty() {
            let artboard = self.code_artboard();
            let matched: Vec<String> = self
                .code
                .targets
                .ids
                .iter()
                .filter_map(|id| {
                    self.hits
                        .iter()
                        .find(|h| h.element.id == *id && artboard.is_none_or(|ab| (h.page, h.size) == ab))
                        .map(|h| h.element.label())
                })
                .collect();
            if let Some(first) = matched.first() {
                if matched.len() > 1 {
                    Some(format!("{first} (+{})", matched.len() - 1))
                } else {
                    Some(first.clone())
                }
            } else {
                self.code
                    .targets
                    .selectors
                    .iter()
                    .next()
                    .cloned()
                    .or_else(|| self.hit().map(|hit| hit.element.label()))
            }
        } else {
            self.hit().map(|hit| hit.element.label())
        };
        let apply = crate::ui::primary_button("code-drawer-apply", "Apply", cx)
            .h(px(26.))
            .px(px(8.))
            .tooltip(crate::ui::tip(super::actions::action_tooltip("applyCode","Apply")));
        let apply = if any_dirty && !any_conflict && !self.native_busy && !locked {
            apply.on_click(cx.listener(|s, _, _, cx| s.apply_code(cx)))
        } else {
            crate::ui::disabled(apply)
        };
        let close = crate::ui::close_button_with_tip("code-drawer-close", "Close Code", cx)
            .on_click(cx.listener(|s, _, window, cx| s.toggle_code_pane(window, cx)));
        let find_btn = crate::ui::ghost_button("code-find", "Find", cx)
            .h(px(26.))
            .px(px(6.))
            .tooltip(crate::ui::tip(super::actions::action_tooltip("findCode","Find in code")))
            .on_click(cx.listener(|s, _, window, cx| {
                s.find_code(window, cx);
            }));
        let format_btn = crate::ui::ghost_button("code-format", "Format", cx)
            .h(px(26.))
            .px(px(6.))
            .tooltip(crate::ui::tip("Format active tab"));
        let format_btn = if !locked && !any_conflict && !self.native_busy {
            format_btn.on_click(cx.listener(|s, _, window, cx| s.format_code(window, cx)))
        } else {
            crate::ui::disabled(format_btn)
        };
        let cleanup_btn = crate::ui::ghost_button("code-cleanup", "Clean up", cx)
            .h(px(26.))
            .px(px(6.))
            .tooltip(crate::ui::tip("Clean up unused code"));
        let cleanup_btn = if !locked && !any_conflict && !self.native_busy {
            cleanup_btn.on_click(cx.listener(|s, _, _, cx| {
                if s.input_router.overlays.has_code_cleanup_menu() {
                    s.input_router.overlays.close_code_cleanup_menu();
                } else {
                    s.input_router.overlays.open_code_cleanup_menu();
                }
                cx.notify();
            }))
        } else {
            crate::ui::disabled(cleanup_btn)
        };
        let header = if compact_header {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(8.))
                .py(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .border_b_1()
                .border_color(t.border)
                .child(
                    div()
                        .h(px(26.))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.))
                        .child(tabs)
                        .child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(3.))
                                .child(apply)
                                .child(close),
                        ),
                )
                .child(
                    div()
                        .h(px(26.))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(find_btn)
                        .child(format_btn)
                        .child(cleanup_btn),
                )
        } else {
            div()
                .h(px(38.))
                .w_full()
                .flex_shrink_0()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .border_b_1()
                .border_color(t.border)
                .child(tabs)
                .child(div().flex_1().min_w(px(0.)).when_some(
                    selected.filter(|_| width >= 465.),
                    |d, label| {
                        d.child(
                            div()
                                .max_w_full()
                                .overflow_hidden()
                                .truncate()
                                .px(px(6.))
                                .rounded(px(crate::theme::RADIUS_SM))
                                .bg(t.surface_raised)
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child(label),
                        )
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(3.))
                        .child(find_btn)
                        .child(format_btn)
                        .child(cleanup_btn)
                        .child(apply)
                        .child(close),
                )
        };
        let dragging = matches!(
            self.input_router.dock_resize_drag().map(|d| d.axis),
            Some(dock::Resize::Code { .. })
        );
        let splitter = div()
            .id("code-pane-splitter")
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(7.))
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(if dragging {
                Hsla::from(t.focus).alpha(0.32)
            } else {
                rgba(0x00000000).into()
            })
            .hover(move |d| d.bg(Hsla::from(t.focus).alpha(0.22)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    let w = f64::from(window.viewport_size().width);
                    let edge = w - s.right_inset(w);
                    let prev_layout = s.dock_layout.clone();
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::DockResize(
                            super::input_router::DockResizeDrag {
                                axis: dock::Resize::Code {
                                    offset: f64::from(e.position.x) - edge,
                                },
                                prev_layout,
                            },
                        ),
                    );
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        Some(
            crate::ui::isolate_floating_div(
                div()
                    .absolute()
                    .right(px(self.dock_width(window_width) as f32))
                    .top(px(TOP as f32))
                    .bottom(px(crate::theme::STATUS_BAR_HEIGHT))
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .bg(t.surface)
                    .border_l_1()
                    .border_color(t.border)
                    .overflow_hidden()
                    .key_context("DesegnosCode")
                    .on_action(cx.listener(|s, _: &Apply, window, cx| {
                        if s.code_editing(window) {
                            s.apply_code(cx);
                        }
                    })),
            )
            .child(header)
                .children(diagnostic)
                .when(locked&&!scope_changing,|d|d.child(div().px(px(8.)).py(px(4.)).text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted).child("Code locked by active request.")))
                .when(conflict, |d| {
                    let active_dirty = self.code.editors.get(&tab).is_some_and(|e| e.dirty);
                    let tab_slug = match tab {
                        Tab::Html => "html",
                        Tab::Css => "css",
                        Tab::Js => "js",
                    };
                    let (scope_page, scope_size) = self
                        .code
                        .layout
                        .map(|(_, p, s)| (p, s))
                        .unwrap_or_default();
                    let reload_scope = format!(
                        "{}:{}:{}:{}:{}",
                        self.session.project().id,
                        scope_page,
                        scope_size,
                        tab_slug,
                        self.session.project().revision
                    );
                    let confirming = active_dirty
                        && self.cache.get("code-confirm-reload").and_then(Value::as_str)
                            == Some(reload_scope.as_str());
                    let reload_scope_click = reload_scope.clone();
                    d.child(
                        div()
                            .id("code-conflict-banner")
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .px(px(8.))
                            .py(px(4.))
                            .border_b_1()
                            .border_color(t.border)
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(if confirming {
                                "Discard unsaved edits in this tab?"
                            } else {
                                "Source changed on the canvas."
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(confirming, |row| {
                                        row.child(
                                            crate::ui::ghost_button(
                                                "code-reload-cancel",
                                                "Cancel",
                                                cx,
                                            )
                                            .h(px(24.))
                                            .px(px(6.))
                                            .on_click(cx.listener(|s, _, _, cx| {
                                                s.cache.remove("code-confirm-reload");
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .child(
                                        crate::ui::ghost_button(
                                            "code-reload",
                                            if confirming {
                                                "Discard & reload"
                                            } else {
                                                "Reload"
                                            },
                                            cx,
                                        )
                                        .h(px(24.))
                                        .px(px(6.))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if active_dirty && !confirming {
                                                s.cache.insert(
                                                    "code-confirm-reload".into(),
                                                    json!(reload_scope_click),
                                                );
                                                cx.notify();
                                                return;
                                            }
                                            s.cache.remove("code-confirm-reload");
                                            s.code.editors.remove(&s.code.tab);
                                            s.code.clear_highlights();
                                            s.code.focus_next = true;
                                            cx.notify();
                                        })),
                                    ),
                            ),
                    )
                })
                .when(!conflict && any_conflict, |d| {
                    let other = [
                        (Tab::Html, "HTML"),
                        (Tab::Css, "CSS"),
                        (Tab::Js, "JS"),
                    ]
                    .into_iter()
                    .find(|(id, _)| self.code.editors.get(id).is_some_and(|e| e.conflict));
                    if let Some((other_tab, other_label)) = other {
                        d.child(
                            div()
                                .id("code-cross-tab-conflict-banner")
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.))
                                .px(px(8.))
                                .py(px(4.))
                                .border_b_1()
                                .border_color(t.border)
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.warning)
                                .child(format!("{other_label} tab has canvas changes."))
                                .child(
                                    crate::ui::ghost_button(
                                        "code-switch-conflict-tab",
                                        format!("Open {other_label}"),
                                        cx,
                                    )
                                    .h(px(24.))
                                    .px(px(6.))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.cache.remove("code-confirm-reload");
                                        s.code.tab = other_tab;
                                        s.code.clear_highlights();
                                        s.code.focus_next = true;
                                        cx.notify();
                                    })),
                                ),
                        )
                    } else {
                        d
                    }
                })
                .child(
                    div().flex_1().min_h(px(0.)).px(px(8.)).py(px(4.)).relative().child(
                        Input::new(&input)
                            .disabled(locked)
                            .appearance(false)
                            .size_full()
                            .font_family(crate::theme::FONT_MONO)
                            .text_size(px(crate::theme::TEXT_SM)),
                    ).child(gpui::canvas(move|bounds,_,_|input_bounds.set(Some(bounds)),|_,_,_,_|{})
                        .absolute().top(px(4.)).left(px(8.)).right(px(8.)).bottom(px(4.))),
                )
                .child(splitter)
                .children(popup)
                .when(self.input_router.overlays.has_code_cleanup_menu(), |d| {
                    let ai_busy = self.inline_request_busy();
                    let option = |id: &'static str, title: &'static str, detail: &'static str, disabled: bool| {
                        let base = div()
                            .id(id)
                            .w_full()
                            .px(px(crate::theme::SPACE_3))
                            .py(px(crate::theme::SPACE_2))
                            .rounded(px(crate::theme::RADIUS_SM))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if disabled { t.muted } else { t.text })
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child(detail),
                            );
                        if disabled {
                            base.opacity(0.6)
                        } else {
                            base.cursor_pointer().hover(move |d| d.bg(t.surface_muted))
                        }
                    };
                    let menu = div()
                        .id("code-cleanup-menu")
                        .absolute()
                        .top(px(header_height))
                        .right(px(menu_right))
                        .w(px(menu_width))
                        .p(px(crate::theme::SPACE_2))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            option(
                                "code-cleanup-quick",
                                "Quick clean up",
                                "Remove orphaned elements, unused CSS, and keyframes.",
                                false,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.clean_up_code(cx))),
                        )
                        .child(
                            option(
                                "code-cleanup-ai",
                                "AI clean up",
                                if ai_busy {
                                    "Finish the current AI request first."
                                } else {
                                    "Run an AI request to remove dead code."
                                },
                                ai_busy,
                            )
                            .when(!ai_busy, |item| {
                                item.on_click(cx.listener(|s, _, window, cx| {
                                    s.ai_clean_up_code(window, cx);
                                }))
                            }),
                        );
                    d.child(
                        super::canvas_edit::popup_surface(menu, crate::theme::RADIUS_MD, cx)
                            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                                if s.input_router.overlays.close_code_cleanup_menu() {
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CANVAS_RESERVE, EDITOR_SHORTCUTS, LEFT, Tab, build_transformed_layout_draft,
        collect_scope_drafts, dock_width_for_split, missing_draft_owners,
        should_reload_after_accepted_draft, split_width,
    };
    use gpui::{KeyBindingContextPredicate, KeyContext};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn apply_and_inline_request_draft_collection_include_all_dirty_tabs_for_layout() {
        use uuid::Uuid;

        let project = Uuid::new_v4();
        let page1 = Uuid::new_v4();
        let size1 = Uuid::new_v4();
        let page2 = Uuid::new_v4();
        let size2 = Uuid::new_v4();

        let mut tabs1 = BTreeMap::new();
        tabs1.insert(Tab::Html, ("<p>old</p>".into(), "<p>new</p>".into(), true));
        tabs1.insert(Tab::Css, (".a{}".into(), ".a{color:red}".into(), true));
        tabs1.insert(Tab::Js, ("// clean".into(), "// clean".into(), false));

        let mut tabs2 = BTreeMap::new();
        tabs2.insert(Tab::Js, ("".into(), "console.log(1);".into(), true));

        let buffers = vec![
            ((project, page1, size1), tabs1),
            ((project, page2, size2), tabs2),
        ];

        let scoped = collect_scope_drafts(
            buffers.clone(),
            &BTreeSet::new(),
            project,
            Some((page1, size1)),
        );
        assert_eq!(scoped.len(), 1);
        assert!(scoped[0].html.is_some());
        assert!(scoped[0].css.is_some());
        assert!(scoped[0].js.is_none());

        let all = collect_scope_drafts(buffers, &BTreeSet::new(), project, None);
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn transformed_code_draft_applies_cleanly_and_signals_reload_without_conflict() {
        use desegnos_core::{Appearance, Command, PageCode, Project, Viewport};

        let mut project = Project::new(
            "Transform draft".into(),
            Viewport { width: 1200, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let base = desegnos_core::generate_layout_code(&project, page_id, size_id).unwrap();

        let mut open_tabs = BTreeMap::new();
        open_tabs.insert(Tab::Html, (base.html.clone(), true));
        open_tabs.insert(Tab::Css, (base.css.clone(), false));

        let next = PageCode {
            html: format!("{}\n<!-- formatted -->", base.html),
            css: format!("{}\n/* cleaned */", base.css),
            js: base.js.clone(),
        };
        let draft = build_transformed_layout_draft(page_id, size_id, &base, next.clone(), &open_tabs)
            .expect("draft built");
        assert!(draft.html.is_some());
        assert!(draft.css.is_some());
        assert!(draft.js.is_none());

        project = project
            .apply(project.revision, Command::ApplyCodeDrafts { layouts: vec![draft] })
            .unwrap();
        let committed = project.page(page_id).unwrap().size(size_id).unwrap().code().unwrap();
        assert_eq!(committed.html, next.html);
        assert_eq!(committed.css, next.css);

        assert!(should_reload_after_accepted_draft("dirty-before", "formatted-after", Some("dirty-before")));
        assert!(!should_reload_after_accepted_draft("dirty-typed-more", "formatted-after", Some("dirty-before")));
        assert!(!should_reload_after_accepted_draft("dirty-typed-more", "applied-text", None));
    }

    #[test]
    fn deleted_draft_owners_are_excluded_until_undo_restores_their_layout() {
        use desegnos_core::{Appearance, Project, Viewport};
        use uuid::Uuid;

        let mut project = Project::new(
            "Draft owner test".into(),
            Viewport { width: 1200, height: 800 },
            Appearance::Light,
        ).unwrap();
        let page = &mut project.pages[0];
        let mut tablet = page.sizes[0].clone();
        tablet.id = Uuid::new_v4();
        tablet.width = 800;
        tablet.x += 1400.;
        page.sizes.push(tablet);
        let page_id = page.id;
        let tablet_id = page.sizes[1].id;
        let desktop = (project.id, page_id, page.sizes[0].id);
        let draft_to_remove = (project.id, page_id, tablet_id);
        let inactive_project = (Uuid::new_v4(), page_id, Uuid::new_v4());
        let owners = [desktop, draft_to_remove, inactive_project];

        let tablet = project.pages[0].sizes.pop().unwrap();
        assert_eq!(missing_draft_owners(&project, owners), [draft_to_remove].into());
        project.pages[0].sizes.push(tablet);
        assert!(missing_draft_owners(&project, owners).is_empty());
    }

    #[test]
    fn code_shortcuts_match_nested_input_but_not_other_inputs() {
        let shortcuts = KeyBindingContextPredicate::parse(EDITOR_SHORTCUTS).unwrap();
        let code = KeyContext::parse("DesegnosCode").unwrap();
        let input = KeyContext::parse("Input").unwrap();
        assert_eq!(shortcuts.depth_of(&[code, input.clone()]), Some(2));
        assert_eq!(shortcuts.depth_of(&[input]), None);
    }

    #[test]
    fn splits_the_available_viewport_without_covering_the_canvas_or_dock() {
        assert_eq!(dock_width_for_split(760., 600.), 300.);
        assert_eq!(
            split_width(760., dock_width_for_split(760., 600.), 480.),
            260.
        );
        for (window, dock, want, used) in [
            (1380., 264., 480., 480.),
            (1200., 264., 90., 260.),
            (1800., 264., 1200., 840.),
            (760., 264., 480., 296.),
            (600., 264., 480., 136.),
            (450., 264., 480., 0.),
        ] {
            let got = split_width(window, dock, want);
            assert_eq!(got, used);
            let space = window - LEFT - dock;
            assert!(space - got >= CANVAS_RESERVE.min(space));
        }
    }

    #[test]
    fn rejected_apply_code_drafts_cancels_ai_clean_up_and_keeps_draft() {
        use super::{PendingAfterCodeApply, State};
        use desegnos_core::{
            Appearance, CodeDraft, Command, ElementKind, LayoutCodeDraft, PageCode, Project, Rect,
            Viewport, empty_element,
        };

        let mut project = Project::new(
            "AiCleanUpGate".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let element = empty_element(
            ElementKind::Text,
            Rect { x: 20., y: 20., width: 200., height: 40. },
        );
        let el_id = element.id;
        let initial_css = ".copy { font-size: 16px; }".to_owned();
        project.pages[0].sizes[0].replace_file_code(Some((PageCode {
            html: format!("<p class=\"copy\" data-d=\"{el_id}\">Hello</p>"),
            css: initial_css.clone(),
            js: String::new(),
        }).into()));

        let mut drawer = State::default();
        let cleanup = PendingAfterCodeApply {
            project: project.id,
            request_args: serde_json::json!({
                "projectId": project.id,
                "pageId": page_id,
                "sizeId": size_id,
                "prompt": "Clean up unused and dead code",
            }),
            notice: Some("Started AI code clean up.".into()),
            clear_request_draft: false,
            clear_inline_followup: false,
            clear_open_element_request: false,
        };
        drawer.set_pending_after_apply(cleanup.clone());
        assert!(drawer.has_pending_after_apply(project.id));

        let stale_css = ".copy { font-size: 15px; }".to_owned();
        let proposed_css = ".copy { font-size: 20px; }".to_owned();
        let rejected = project.apply(
            project.revision,
            Command::ApplyCodeDrafts {
                layouts: vec![LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(CodeDraft {
                        expected: stale_css,
                        text: proposed_css,
                    }),
                    js: None,
                }],
            },
        );
        assert!(rejected.unwrap_err().0.contains("changed since you started editing"));

        let cancelled = drawer.clear_pending_after_apply();
        assert_eq!(cancelled, Some(cleanup.clone()));
        assert!(!drawer.has_pending_after_apply(project.id));
        assert_eq!(drawer.take_pending_after_apply(project.id), None);

        drawer.set_pending_after_apply(cleanup.clone());
        let valid_css = ".copy { font-size: 20px; }".to_owned();
        let applied = project
            .apply(
                project.revision,
                Command::ApplyCodeDrafts {
                    layouts: vec![LayoutCodeDraft {
                        page_id,
                        size_id,
                        html: None,
                        css: Some(CodeDraft {
                            expected: initial_css,
                            text: valid_css.clone(),
                        }),
                        js: None,
                    }],
                },
            )
            .expect("valid CSS draft applies");
        assert_eq!(
            applied.pages[0].sizes[0].code().unwrap().css,
            valid_css
        );
        assert_eq!(drawer.take_pending_after_apply(project.id), Some(cleanup));
        assert!(!drawer.has_pending_after_apply(project.id));
    }

    #[test]
    fn rejected_apply_code_drafts_cancels_inline_request_and_retains_prompt_and_draft() {
        use super::{PendingAfterCodeApply, State};
        use desegnos_core::{
            Appearance, CodeDraft, Command, ElementKind, LayoutCodeDraft, PageCode, Project, Rect,
            Viewport, empty_element,
        };

        let mut project = Project::new(
            "InlineRequestGate".into(),
            Viewport { width: 1280, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let element = empty_element(
            ElementKind::Text,
            Rect { x: 20., y: 20., width: 200., height: 40. },
        );
        let el_id = element.id;
        let initial_css = ".copy { font-size: 16px; }".to_owned();
        project.pages[0].sizes[0].replace_file_code(Some((PageCode {
            html: format!("<p class=\"copy\" data-d=\"{el_id}\">Hello</p>"),
            css: initial_css.clone(),
            js: String::new(),
        }).into()));

        let mut drawer = State::default();
        let mut prompt_draft = Some("Make the heading bolder".to_owned());
        let mut dirty_code_draft = ".copy { font-size: 22px; }".to_owned();
        let pending_request = PendingAfterCodeApply {
            project: project.id,
            request_args: serde_json::json!({
                "projectId": project.id,
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": [el_id],
                "prompt": prompt_draft.as_deref().unwrap(),
            }),
            notice: None,
            clear_request_draft: true,
            clear_inline_followup: true,
            clear_open_element_request: false,
        };
        drawer.set_pending_after_apply(pending_request.clone());

        let rejected = project.apply(
            project.revision,
            Command::ApplyCodeDrafts {
                layouts: vec![LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(CodeDraft {
                        expected: ".copy { font-size: 15px; }".into(),
                        text: dirty_code_draft.clone(),
                    }),
                    js: None,
                }],
            },
        );
        assert!(rejected.unwrap_err().0.contains("changed since you started editing"));
        drawer.clear_pending_after_apply();
        assert_eq!(drawer.take_pending_after_apply(project.id), None);
        assert_eq!(prompt_draft.as_deref(), Some("Make the heading bolder"));
        assert_eq!(dirty_code_draft, ".copy { font-size: 22px; }");

        dirty_code_draft = ".copy { font-size: 18px; }".into();
        drawer.set_pending_after_apply(pending_request);
        project
            .apply(
                project.revision,
                Command::ApplyCodeDrafts {
                    layouts: vec![LayoutCodeDraft {
                        page_id,
                        size_id,
                        html: None,
                        css: Some(CodeDraft {
                            expected: initial_css,
                            text: dirty_code_draft,
                        }),
                        js: None,
                    }],
                },
            )
            .expect("fixed draft applies");
        let dispatched = drawer
            .take_pending_after_apply(project.id)
            .expect("pending inline request dispatches after successful apply");
        if dispatched.clear_request_draft {
            prompt_draft = None;
        }
        assert!(prompt_draft.is_none());
        assert_eq!(dispatched.request_args["prompt"], "Make the heading bolder");
    }

    #[test]
    fn compact_header_and_cleanup_menu_fit_within_min_width_without_clipping() {
        use super::{MIN_WIDTH, code_drawer_header_metrics};

        for width in [MIN_WIDTH as f32, 280.0, 339.0, 399.0, 400.0, 419.0, 420.0, 520.0] {
            let (compact, header_h, menu_right, menu_w) = code_drawer_header_metrics(width);
            assert_eq!(compact, width < 420.0);
            assert_eq!(header_h, if compact { 64.0 } else { 38.0 });
            assert!(menu_right >= 8.0, "menu right inset at {width}px");
            assert!(
                menu_right + menu_w <= width - 8.0 + 1e-4,
                "cleanup menu [{menu_right}, + {menu_w}] overflows drawer width {width}px"
            );
            let tab_px = if width < 340.0 { 5.0 } else { 8.0 };
            let tabs_budget = (32.0 + 7.0 + 2.0 * tab_px)
                + (24.0 + 7.0 + 2.0 * tab_px)
                + (16.0 + 7.0 + 2.0 * tab_px)
                + 4.0;
            let apply_close_budget = (36.0 + 16.0) + 3.0 + 24.0;
            if compact {
                assert!(
                    16.0 + tabs_budget + 6.0 + apply_close_budget <= width,
                    "compact row 1 clips Apply/Close at {width}px"
                );
                let secondary_budget = (26.0 + 12.0) + 4.0 + (42.0 + 12.0) + 4.0 + (52.0 + 12.0);
                assert!(
                    16.0 + secondary_budget <= width,
                    "compact row 2 clips Find/Format/Clean up at {width}px"
                );
            } else {
                let all_controls = 16.0 + tabs_budget + 6.0 + 162.0 + 3.0 + apply_close_budget;
                assert!(
                    all_controls <= width,
                    "single-row header clips controls at {width}px"
                );
            }
        }
    }
}

fn code_drawer_header_metrics(width: f32) -> (bool, f32, f32, f32) {
    let compact_header = width < 420.0;
    let header_height = if compact_header { 64.0 } else { 38.0 };
    let menu_right = if compact_header { 8.0 } else { 56.0 };
    let menu_width = (width - menu_right - 8.0).clamp(180.0, 236.0);
    (compact_header, header_height, menu_right, menu_width)
}
