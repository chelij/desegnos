use super::*;
use super::input_router::{FocusScope, resolve_focus_scope};

/// The editor never stores a draft gesture in project history. Each draft
/// keeps just the data its tool edits and swaps snapshots on Undo/Redo.
#[derive(Debug, Clone)]
pub(super) struct DraftHistory<T> {
    past: Vec<T>,
    future: Vec<T>,
}

impl<T> Default for DraftHistory<T> {
    fn default() -> Self { Self { past: vec![], future: vec![] } }
}

impl<T: PartialEq> DraftHistory<T> {
    pub(super) fn record(&mut self, before: T, current: &T) {
        if &before == current { return; }
        self.past.push(before);
        self.future.clear();
        if self.past.len() > 512 {
            // Retain the original empty draft even if older intermediate
            // drag snapshots are pruned.
            self.past.remove(1);
        }
    }

    pub(super) fn can_step(&self, redo: bool) -> bool {
        if redo { !self.future.is_empty() } else { !self.past.is_empty() }
    }

    pub(super) fn step(&mut self, current: &mut T, redo: bool) -> bool {
        let (from, to) = if redo { (&mut self.future, &mut self.past) }
                        else { (&mut self.past, &mut self.future) };
        let Some(next) = from.pop() else { return false };
        to.push(std::mem::replace(current, next));
        true
    }
}

impl AppView {
    pub(super) fn capture_history_trigger_focus(&mut self, window: &mut Window, cx: &mut App) {
        self.history_trigger_focus = window.focused(cx);
        self.history_trigger_local = !self.should_handle_project_history(window, cx);
    }

    pub(super) fn restore_history_trigger_focus(&mut self, window: &mut Window) {
        self.history_trigger_local = false;
        if let Some(focus) = self.history_trigger_focus.take() {
            // The menu/palette is a command surface, never the history owner.
            window.focus(&focus);
        }
    }

    pub(super) fn history_label(&self, redo: bool) -> String {
        let verb = if redo { "Redo" } else { "Undo" };
        if let Some(tool) = self.draft_history_label(redo) {
            return format!("{verb} {tool}");
        }
        let history = &self.workspace["history"];
        let Some(position) = history["position"].as_u64() else { return verb.into() };
        let target = position + u64::from(redo);
        let action = history["entries"].as_array().and_then(|entries| entries.iter().find(|entry|
            entry["position"].as_u64() == Some(target)
        )).and_then(|entry| entry["label"].as_str()).filter(|action| *action != "Opened project");
        action.map_or_else(|| verb.into(), |action| {
            let mut text = action.splitn(2, ' ');
            let word = text.next().unwrap_or_default();
            let word = match word {
                "Added" => "Add", "Removed" => "Remove", "Moved" => "Move",
                "Changed" => "Change", "Edited" => "Edit", "Deleted" => "Delete",
                "Renamed" => "Rename", "Nudged" => "Nudge", "Transformed" => "Transform",
                "Rotated" => "Rotate", "Pasted" => "Paste", "Grouped" => "Group",
                "Ungrouped" => "Ungroup", "Styled" => "Style", word => word,
            };
            let rest = text.next().map_or(String::new(), |rest| format!(" {rest}"));
            format!("{verb} {word}{rest}")
        })
    }

    pub(super) fn draft_history_label(&self, redo: bool) -> Option<&'static str> {
        use super::vector_draw::VectorEditMode;
        match self.vector_edit.as_ref() {
            Some(VectorEditMode::DrawPen { history, .. }) if history.can_step(redo) => return Some("Pen point"),
            Some(VectorEditMode::DrawClip { history, .. }) if history.can_step(redo) => return Some("clip point"),
            _ => {}
        }
        if self.tool == "request" && self.request_shape == "polygon"
            && (if redo { !self.polygon_redo.is_empty() } else { !self.polygon_points.is_empty() })
        {
            return Some("polygon point");
        }
        self.image_crop.as_ref().filter(|crop| crop.history.can_step(redo)).map(|_| "crop move")
    }

    fn step_canvas_draft(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
        use super::vector_draw::VectorEditMode;
        let vector = match self.vector_edit.as_mut() {
            Some(VectorEditMode::DrawPen { history, nodes, cursor, snap_guides, .. }
                | VectorEditMode::DrawClip { history, nodes, cursor, snap_guides, .. }) => {
                let changed = history.step(nodes, redo);
                if changed {
                    *cursor = None;
                    *snap_guides = [None, None];
                }
                changed || !nodes.is_empty()
            }
            _ => false,
        };
        if vector { return true; }
        if self.tool == "request" && self.request_shape == "polygon" {
            let (from, to) = if redo { (&mut self.polygon_redo, &mut self.polygon_points) }
                             else { (&mut self.polygon_points, &mut self.polygon_redo) };
            if let Some(point) = from.pop() {
                to.push(point);
                self.request_cursor = None;
                return true;
            }
            if !self.polygon_points.is_empty() { return true; }
        }
        if let Some(crop) = self.image_crop.as_mut() {
            let mut focal = (crop.fx, crop.fy);
            if crop.history.step(&mut focal, redo) {
                self.preview_image_crop(focal.0, focal.1, cx);
            }
            return true;
        }
        self.text_draft.is_some() || self.inline_text.is_some()
    }

    pub(super) fn reconcile_history_selection(&mut self, before: &Project) {
        let current = self.session.project();
        let active = self.boundary;
        let changed_layouts = current.pages.iter().flat_map(|page| {
            let old = before.page(page.id).ok();
            page.sizes.iter().filter_map(move |size| {
                let previous = old.and_then(|page| page.size(size.id));
                (previous != Some(size)).then_some((page.id, size, previous))
            })
        }).collect::<Vec<_>>();
        let choice = changed_layouts.iter()
            .find(|(page, size, _)| active == Some((*page, size.id)))
            .or_else(|| (changed_layouts.len() == 1).then(|| &changed_layouts[0]));
        let Some(&(page, size, previous)) = choice else { return };
        let bounds = size.rect();
        let layout = (page, size.id);
        let (mut ids, restored_subtrees) = changed_history_layers(previous, size);
        let document_index = size.document_source().and_then(|code| code.layer_index().ok());
        ids.retain(|id| document_index.as_ref().is_some_and(|index| index.get(*id).is_some())
            || size.document_source().is_some_and(|code| code.has_dormant_hook(*id))
            || history_element(size.elements().as_slice(), *id).is_some());
        // Do not turn an explicit surviving multi-selection into its logical
        // ancestor when all of those selected roots were affected.
        let selected_roots: BTreeSet<_> = self.selected.into_iter().chain(self.additional.iter().copied())
            .filter_map(|(p,id,s)| ((p,s)==layout).then_some(id)).collect();
        let explicit_multi = selected_roots.len()>1 && selected_roots.is_subset(&ids);
        if !restored_subtrees && !explicit_multi
            && let Some(code) = size.document_source()
            && let Some(index) = document_index.as_ref()
        {
            let current_group = self.selected
                .filter(|(p, _, s)| (*p, *s) == layout && self.additional.is_empty())
                .map(|(_, id, _)| id);
            collapse_history_logical_groups(&mut ids, code, index, f64::from(size.width), current_group);
        }

        if !ids.is_empty() {
            let first = self.selected.filter(|selected| selected.0 == page && selected.2 == size.id
                && ids.remove(&selected.1)).or_else(|| ids.pop_first().map(|id| (page, id, size.id)));
            self.clear_links();
            self.replace_selected(first);
            self.additional = ids.into_iter().map(|id| (layout.0, id, layout.1)).collect();
            self.boundary = Some(layout);
        } else if active != Some(layout) {
            self.activate_boundary_without_selection(layout.0, layout.1);
        } else {
            let survives = |(_page, id, _size)| size.document_source().and_then(|code| code.layer_index().ok())
                .is_some_and(|index| index.get(id).is_some())
                || size.document_source().is_some_and(|code| code.has_dormant_hook(id))
                || history_element(size.elements().as_slice(), id).is_some();
            let selection_lost = self.selected.is_some_and(|key| (key.0, key.2) == layout && !survives(key));
            self.additional.retain(|key| (key.0, key.2) != layout || survives(*key));
            if selection_lost {
                self.selected = self.additional.pop_first();
            }
        }
        if active != Some(layout) {
            self.history_reveal = Some(bounds);
        }
    }

    /// Keyboard, palette, menu and toolbar share the same ownership order.
    /// For keyboard input the normal key dispatch owns local history; other
    /// entry points dispatch the exact same input actions to that owner.
    pub(super) fn route_history(&mut self, redo: bool, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.play.is_some(){
            if keyboard&&self.focus.is_focused(window){return false;}
            return true;
        }
        if self.input_router.has_active_gesture() { return true; }
        let preview = self.preview_has_focus(window);
        let form = !self.should_handle_project_history(window, cx);
        let scope = resolve_focus_scope(
            false, form && !preview, preview,
            self.modal.is_some() || self.panel == Some("settings") || !self.input_router.overlays.is_empty(),
            self.draft_history_label(redo).is_some() || self.text_draft.is_some() || self.image_crop.is_some(),
        );
        match scope {
            FocusScope::ActiveGesture => return true,
            FocusScope::EmbeddedCef | FocusScope::FormTextInput => {
                if keyboard { return false; }
                let keystroke = || {
                    super::actions::action_gpui_keys(if redo{"redo"}else{"undo"}).first().and_then(|key|Keystroke::parse(key).ok())
                };
                if preview {
                    if let Some(key) = keystroke() {
                        if let Some(preview) = &self.preview_cef {
                            preview.send_key(&key, false);
                            preview.send_key(&key, true);
                        }
                    }
                } else if self.cef_inline_editing() {
                    if let Some(key) = keystroke() {
                        self.cef_key(&key, false, window);
                        self.cef_key(&key, true, window);
                    }
                } else if let Some(focus) = window.focused(cx) {
                    if redo {
                        focus.dispatch_action(&gpui_component::input::Redo, window, cx);
                    } else {
                        focus.dispatch_action(&gpui_component::input::Undo, window, cx);
                    }
                }
                return true;
            }
            FocusScope::TopOverlay => return false,
            FocusScope::ActiveTool | FocusScope::Canvas => {}
        }
        if self.home || self.workspace["project"].is_null() { return false; }
        if !self.step_canvas_draft(redo, cx) {
            // No project step may be fired under an active draft.
            if redo {
                if self.can_redo_action() { self.invoke("redo_project", json!({}), cx); }
            } else if self.can_undo_action() {
                self.invoke("undo_project", json!({}), cx);
            }
        }
        cx.notify();
        true
    }
}

fn history_element(elements: &[Element], id: Uuid) -> Option<&Element> {
    elements.iter().find_map(|item| {
        if item.id == id { Some(item) } else { history_element(&item.children, id) }
    })
}

fn collapse_history_logical_groups(
    ids: &mut BTreeSet<Uuid>,
    code: &desegnos_core::SharedPageCode,
    index: &desegnos_core::LayerIndex,
    width: f64,
    selected: Option<Uuid>,
) {
    // History reports changed physical placements. A boxless nested group
    // has no placement of its own; requiring its ID would turn Undo into
    // a loose multi-selection and break the next group resize.
    let groups: BTreeMap<_, _> = code.logical_groups().keys().filter_map(|&group| {
        let roots = index.logical_paint_roots(group);
        let painted: Vec<_> = roots.iter().copied().filter(|&id|
            index.logical_members(id).is_none()
                || !desegnos_core::document_hook_declares_no_box(code,id,width)
        ).collect();
        (!painted.is_empty()
            && (painted.len() > 1 || ids.contains(&group) || selected == Some(group))
            && painted.iter().all(|id| ids.contains(id)))
            .then_some((group,roots))
    }).collect();
    for (&group, roots) in &groups {
        let mut ancestor = index.editor_parent(group);
        let mut covered = false;
        while let Some(parent) = ancestor {
            if groups.contains_key(&parent) {
                covered = true;
                break;
            }
            ancestor = index.editor_parent(parent);
        }
        if !covered {
            for id in roots { ids.remove(id); }
            ids.insert(group);
        }
    }
}

/// A restored subtree is one selection target, not every physical DOM node.
/// Structural siblings and enclosing containers may change their index entries
/// as a consequence of restoring/removing children, without being edited by
/// the history action. Use the editor ancestry so boxless logical groups and
/// physical Fit/mask groups reconcile through the same rule.
fn history_restored_roots(
    ids: &mut BTreeSet<Uuid>,
    previous: Option<&desegnos_core::LayerIndex>,
    current: &desegnos_core::LayerIndex,
) -> bool {
    let restored: BTreeSet<_> = current.document_order().iter().copied()
        .filter(|id| previous.is_none_or(|old| old.get(*id).is_none())).collect();
    if restored.is_empty() { return false; }
    let ancestors = |id| std::iter::successors(current.editor_parent(id),
        |parent| current.editor_parent(*parent));
    let roots: BTreeSet<_> = restored.iter().copied()
        .filter(|&id| !ancestors(id).any(|parent| restored.contains(&parent))).collect();
    // Existing ancestors of a restored target can have structural metadata or
    // derived CSS changes; select the target itself. Existing descendants of
    // a newly restored group (e.g. redo Group) likewise belong to that root.
    let enclosing: BTreeSet<_> = roots.iter().flat_map(|&root| ancestors(root)).collect();
    ids.retain(|id| roots.contains(id) || (!enclosing.contains(id)
        && !ancestors(*id).any(|parent| roots.contains(&parent))));
    ids.extend(roots);
    true
}

fn changed_history_layers(previous: Option<&desegnos_core::PageSize>, current: &desegnos_core::PageSize) -> (BTreeSet<Uuid>, bool) {
    let mut ids = BTreeSet::new();
    fn native(before: &[Element], after: &[Element], ids: &mut BTreeSet<Uuid>) {
        for layer in after {
            let Some(old) = history_element(before, layer.id) else {
                ids.insert(layer.id);
                continue;
            };
            if old == layer { continue; }
            let lhs = Element { children: vec![], ..old.clone() };
            let rhs = Element { children: vec![], ..layer.clone() };
            if lhs != rhs { ids.insert(layer.id); }
            native(before, &layer.children, ids);
        }
    }
    native(previous.map_or(&[], |layout| layout.elements().as_slice()), current.elements().as_slice(), &mut ids);
    let mut restored_subtrees = false;
    if let Some(new) = &current.code() {
        let before = previous.and_then(|layout| layout.code());
        if before != Some(new) {
            ids.extend(desegnos_core::changed_layer_css(before.map_or("", |code| code.css.as_str()), &new.css));
            ids.extend(new.dormant_layers().iter().filter_map(|(&id, source)| {
                (before.and_then(|code| code.dormant_layers().get(&id)) != Some(source)).then_some(id)
            }));
            if let Ok(index) = new.layer_index() {
                let old_index = before.and_then(|code| code.layer_index().ok());
                let structural_presence_changed = old_index.as_ref().is_none_or(|old| {
                    old.document_order().iter().any(|&id| index.get(id).is_none())
                        || index.document_order().iter().any(|&id| old.get(id).is_none())
                });
                for &id in index.document_order() {
                    let entry = index.get(id).expect("indexed order");
                    let old = old_index.as_ref().and_then(|index| index.get(id));
                    if old == Some(entry) { continue; }
                    if structural_presence_changed && let Some(old) = old {
                        // Removing or restoring a child changes the parent's
                        // children list, not its own paint/style/identity.
                        let mut own = entry.clone();
                        own.children.clone_from(&old.children);
                        if &own == old { continue; }
                    }
                    ids.insert(id);
                }
                restored_subtrees = history_restored_roots(&mut ids, old_index.as_deref(), &index);
            }
        }
    }
    (ids, restored_subtrees)
}

#[cfg(test)]
mod tests {
    use super::DraftHistory;

    #[test]
    fn empty_draft_consumes_the_final_undo_and_keeps_redo_until_new_input() {
        let mut history = DraftHistory::default();
        let mut current = vec![1];
        history.record(vec![], &current);
        assert!(history.step(&mut current, false));
        assert!(current.is_empty());
        assert!(!history.step(&mut current, false));
        assert!(history.step(&mut current, true));
        assert_eq!(current, [1]);
        assert!(history.step(&mut current, false));
        current.push(2);
        history.record(vec![], &current);
        assert!(!history.step(&mut current, true));
    }

    #[test]
    fn subtree_history_reconciles_restored_roots_not_children_or_existing_parent() {
        use super::changed_history_layers;
        use desegnos_core::{BoundaryKind, PageCode, PageSize, SharedPageCode};
        use std::collections::{BTreeMap,BTreeSet};
        use uuid::Uuid;
        let [outer,group,a,b,peer,other]=[91,92,93,94,95,96].map(Uuid::from_u128);
        let full=format!("<section data-d='{outer}' data-d-group='group'><div data-d='{group}' data-d-group='group'><img data-d='{a}' src='data:image/png;base64,AA=='><i data-d='{b}'></i></div><div data-d='{peer}'></div></section><p data-d='{other}'>Peer</p>");
        let missing_group=format!("<section data-d='{outer}' data-d-group='group'><div data-d='{peer}'></div></section><p data-d='{other}'>Peer</p>");
        let missing_child=full.replace(&format!("<i data-d='{b}'></i>"),"");
        let css=format!("[data-d='{group}']{{width:100px}}[data-d='{a}']{{width:90px}}[data-d='{b}']{{width:10px}}");
        let size=|html:String,css:String| {
            let mut size=PageSize::new_document(Uuid::from_u128(100),"Desktop".into(),900,600,BoundaryKind::Page,0.,0.);
            size.replace_file_code(Some(SharedPageCode::new(PageCode{html,css,js:String::new()})));
            size
        };
        let lhs=size(missing_group.clone(),String::new());
        let rhs=size(full.clone(),css.clone());
        assert_eq!(changed_history_layers(Some(&lhs),&rhs),(BTreeSet::from([group]),true),"physical group restore");
        assert_eq!(changed_history_layers(Some(&rhs),&lhs).0.intersection(&BTreeSet::from([outer,peer,other])).copied().collect::<BTreeSet<_>>(),BTreeSet::new(),"removal does not select an untouched enclosing container");
        let child=size(missing_child,css.replace(&format!("[data-d='{b}']{{width:10px}}"),""));
        assert_eq!(changed_history_layers(Some(&child),&rhs),(BTreeSet::from([b]),true),"nested child restore");
        let missing_multi=size(missing_group.replace(&format!("<div data-d='{peer}'></div>"),""),String::new());
        assert_eq!(changed_history_layers(Some(&missing_multi),&rhs),(BTreeSet::from([group,peer]),true),"disjoint restored roots");
        let leaf=size(full.clone(),css.replace("width:10px","width:20px"));
        assert_eq!(changed_history_layers(Some(&leaf),&rhs),(BTreeSet::from([b]),false),"ordinary leaf edit keeps leaf selection");
        // An independent surviving edit in the same history step remains a
        // selection target, and a new logical parent owns its restored members.
        let independent=size(missing_group.replace("Peer</p>","Old</p>"),String::new());
        assert_eq!(changed_history_layers(Some(&independent),&rhs),(BTreeSet::from([group,other]),true));
        let mut logical=size(format!("<div data-d='{group}' data-d-kind='group'></div><i data-d='{a}'></i><i data-d='{b}'></i>"),String::new());
        let code=logical.document_source().unwrap().clone().with_logical_groups(BTreeMap::from([(group,vec![a,b])])).unwrap();
        logical.replace_file_code(Some(code));
        let empty=size(String::new(),String::new());
        assert_eq!(changed_history_layers(Some(&empty),&logical),(BTreeSet::from([group]),true),"logical subtree restore");
    }

    #[test]
    fn nested_logical_history_keeps_group_selection_without_swallowing_individual_edits() {
        use super::collapse_history_logical_groups;
        use desegnos_core::{PageCode, SharedPageCode};
        use std::collections::{BTreeMap,BTreeSet};
        let [outer, inner, a, b, peer] = [81,82,83,84,85].map(uuid::Uuid::from_u128);
        let code=SharedPageCode::new(PageCode {
            html:format!("<main><div data-d='{outer}' data-d-kind='group'></div><div class='inner' data-d='{inner}' data-d-kind='group'></div><i data-d='{a}'></i><i data-d='{b}'></i><i data-d='{peer}'></i></main>"),
            css:format!("[data-d='{outer}'], .inner {{display:contents}} @media (min-width:1000px) {{.inner{{display:block}}}}"),
            js:String::new(),
        }).with_logical_groups(BTreeMap::from([
            (outer,vec![inner,b]),(inner,vec![a]),
        ])).unwrap();
        let index=code.layer_index().unwrap();
        let select=|ids,width,current| {
            let mut changed=ids;
            collapse_history_logical_groups(&mut changed,&code,&index,width,current);
            changed
        };
        assert_eq!(select(BTreeSet::from([a,b,peer]),800.,None),BTreeSet::from([outer,peer]));
        assert_eq!(select(BTreeSet::from([a]),800.,Some(a)),BTreeSet::from([a]));
        assert_eq!(select(BTreeSet::from([a]),800.,Some(inner)),BTreeSet::from([inner]));
        assert_eq!(select(BTreeSet::from([a,b]),1200.,None),BTreeSet::from([a,b]));
        assert_eq!(select(BTreeSet::from([a,b,inner]),1200.,None),BTreeSet::from([outer]));
    }
}
