use crate::{Command, Element, Error, PageCode, Project, Result};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::RwLock,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLayerTarget {
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub element_id: Uuid,
}

/// A live inline Request's known write targets. The native job owns this
/// lease; a Session only holds a weak reference. It is never saved as artwork.
pub struct RequestLayerLock {
    page: Uuid,
    size: Uuid,
    ids: RwLock<BTreeSet<Uuid>>,
    locked_pages: RwLock<BTreeSet<Uuid>>,
    committed_reorders: RwLock<Vec<crate::DocumentSiblingOrder>>,
    extra_targets: RwLock<BTreeMap<(Uuid, Uuid), BTreeSet<Uuid>>>,
}

const LOCKED: &str = "AI is editing this layer. Wait for the request to finish or cancel it.";
const PAGE_LOCKED: &str = "AI is editing this page. Wait for the request to finish or cancel it.";

impl RequestLayerLock {
    pub fn new(page: Uuid, size: Uuid) -> Self {
        Self {
            page,
            size,
            ids: RwLock::default(),
            locked_pages: RwLock::default(),
            committed_reorders: RwLock::default(),
            extra_targets: RwLock::default(),
        }
    }

    pub(crate) fn record_reorders(&self, orders: Vec<crate::DocumentSiblingOrder>) {
        if !orders.is_empty() {
            self.committed_reorders.write().unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(orders);
        }
    }

    pub fn committed_reorders(&self) -> Vec<crate::DocumentSiblingOrder> {
        self.committed_reorders.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Lock an entire page (across all of its independent layouts) from initiation
    /// until the request finishes or is cancelled. Other pages remain editable.
    pub fn lock_page(&self, page_id: Uuid) {
        self.locked_pages
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(page_id);
    }

    pub(crate) fn scope(&self) -> (Uuid, Uuid) { (self.page, self.size) }

    /// Lock existing layers in exactly this layout, never a same-ID hook on
    /// another artboard. Draft-only IDs do not acquire a live lease.
    pub fn add_in_layout(&self, project: &Project, page: Uuid, size: Uuid, ids: &[Uuid]) -> Vec<Uuid> {
        let existing: BTreeSet<_> = ids.iter().copied().filter(|id| {
            !project.element_subtree_ids_in_layout(page, size, *id).is_empty()
                || project.page(page).ok().and_then(|p| p.size(size)).is_some_and(|layout| {
                    layout.document_source().is_none() && layout.code().is_some_and(|code|
                        !crate::focused_page_html(&code.html, &[*id]).is_empty())
                })
        }).collect();
        if (page, size) == (self.page, self.size) {
            self.ids.write().unwrap_or_else(std::sync::PoisonError::into_inner).extend(existing);
        } else if !existing.is_empty() {
            self.extra_targets.write().unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry((page, size)).or_default().extend(existing);
        }
        self.all_locked_ids()
    }

    pub fn add(&self, project: &Project, ids: &[Uuid]) -> Vec<Uuid> {
        self.add_in_layout(project, self.page, self.size, ids)
    }

    pub fn locked_targets(&self) -> Vec<RequestLayerTarget> {
        let mut result: Vec<_> = self.ids().iter().map(|&element_id| RequestLayerTarget {
            page_id:self.page,size_id:self.size,element_id,
        }).collect();
        for (&(page_id,size_id), ids) in self.extra_targets.read()
            .unwrap_or_else(std::sync::PoisonError::into_inner).iter()
        {
            result.extend(ids.iter().map(|&element_id| RequestLayerTarget {page_id,size_id,element_id}));
        }
        result.sort_unstable();
        result
    }

    fn all_locked_ids(&self) -> Vec<Uuid> {
        let mut all: BTreeSet<Uuid> = self.ids().iter().copied().collect();
        for set in self
            .extra_targets
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
        {
            all.extend(set.iter().copied());
        }
        all.into_iter().collect()
    }

    fn locked_pages(&self) -> std::sync::RwLockReadGuard<'_, BTreeSet<Uuid>> {
        self.locked_pages
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn command_touches_page(command: &Command, page_id: Uuid) -> bool {
        match command {
            Command::SetLayoutCode { page_id: p, .. }
            | Command::ReplaceLayoutArtwork { page_id: p, .. }
            | Command::RemovePageSize { page_id: p, .. }
            | Command::AddPageSize { page_id: p, .. }
            | Command::DeletePage { page_id: p }
            | Command::UpdateElements { page_id: p, .. }
            | Command::InsertElements { page_id: p, .. }
            | Command::PatchLayoutCss { page_id: p, .. }
            | Command::SetLayoutCodeMode { page_id: p, .. }
            | Command::RemoveDocumentLayers { page_id: p, .. }
            | Command::PlaceDocumentLayers { page_id: p, .. }
            | Command::StackElements { page_id: p, .. }
            | Command::RemoveElements { page_id: p, .. }
            | Command::GroupElements { page_id: p, .. }
            | Command::UngroupElements { page_id: p, .. }
            | Command::ConvertLayoutLayer { page_id: p, .. }
            | Command::UpdateElementSemantics { page_id: p, .. }
            | Command::SetComponentOverrides { page_id: p, .. }
            | Command::ResetComponentOverrides { page_id: p, .. }
            | Command::ElementToReference { page_id: p, .. }
            | Command::RestoreAuthoredCut { page_id: p, .. }
            | Command::LinkDocumentLayer { page_id: p, .. }
            | Command::UnlinkLayoutLayers { page_id: p, .. }
            | Command::SetAppearOnScroll { page_id: p, .. }
            | Command::InsertLayoutCodeElement { page_id: p, .. }
            | Command::MoveDocumentToReference { page_id: p, .. }
            | Command::DuplicateDocumentLayers { page_id: p, .. }
            | Command::DuplicateSlide { source_page_id: p, .. }
            | Command::StructureDocumentLayers { page_id: p, .. } => *p == page_id,
            Command::SetSlideTransitions { page_ids, .. } => page_ids.contains(&page_id),
            Command::AddPointer { pointer } if pointer.has_builtin_web_action() => {
                matches!(pointer.from, crate::PointerSource::Element { page_id: p, .. } if p == page_id)
            }
            Command::ApplyCodeDrafts { layouts } | Command::PublishCodeDrafts { layouts } => {
                layouts.iter().any(|c| c.page_id == page_id)
            }
            Command::TransformCanvas { elements, .. } => {
                elements.iter().any(|(p, _)| *p == page_id)
            }
            Command::MoveElements { moves } | Command::NudgeElements { moves, .. } => {
                moves.iter().any(|m| m.to_page_id == page_id)
            }
            Command::ReorderDocumentLayers { orders } => {
                orders.iter().any(|o| o.page_id == page_id)
            }
            Command::DeleteItems {
                elements,
                page_ids,
                size_ids,
                ..
            } => {
                page_ids.contains(&page_id)
                    || size_ids.iter().any(|(p, _)| *p == page_id)
                    || elements.iter().any(|(p, _)| *p == page_id)
            }
            Command::MoveDocumentClipboard { .. } => true,
            _ => false,
        }
    }

    fn ids(&self) -> std::sync::RwLockReadGuard<'_, BTreeSet<Uuid>> {
        self.ids
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn check_command(&self, project: &Project, command: &Command) -> Result<()> {
        // Do not hold a read lock while recursively reading it: the request
        // may be acquiring a write lock to publish newly discovered IDs.
        if let Command::EditBatch { commands, .. } = command {
            for command in commands {
                crate::validation::ensure(!matches!(command, Command::EditBatch { .. }),
                    "An edit batch cannot contain another batch.")?;
                self.check_command(project, command)?;
            }
            return Ok(());
        }
        {
            let pages = self.locked_pages();
            if pages.iter().any(|&p| Self::command_touches_page(command, p)) {
                return Err(Error(PAGE_LOCKED.into()));
            }
            if let Command::ProjectFindReplace {
                query,
                scope,
                case_sensitive,
                ..
            } = command
                && !pages.is_empty()
                && crate::project_find_matches(project, query, scope, *case_sensitive)
                    .iter()
                    .any(|m| pages.contains(&m.page_id))
            {
                return Err(Error(PAGE_LOCKED.into()));
            }
            if let Command::SetPointerOverlay { pointer_id, .. }
            | Command::SetPointerScrollToSection { pointer_id, .. } = command
                && let Some(ptr) = project.pointers.iter().find(|ptr| ptr.id == *pointer_id)
                && let crate::PointerSource::Element { page_id, .. } = ptr.from
                && pages.contains(&page_id)
            {
                return Err(Error(PAGE_LOCKED.into()));
            }
        }
        let extras: Vec<((Uuid, Uuid), BTreeSet<Uuid>)> = self
            .extra_targets
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for ((p, s), extra_ids) in extras {
            if !extra_ids.is_empty() {
                let sub = RequestLayerLock {
                    page: p,
                    size: s,
                    ids: RwLock::new(extra_ids),
                    locked_pages: RwLock::default(),
                    committed_reorders: RwLock::default(),
                    extra_targets: RwLock::default(),
                };
                sub.check_command(project, command)?;
            }
        }
        let ids = self.ids();
        if ids.is_empty() {
            return Ok(());
        }
        let layout = (self.page, self.size);
        let page_size = project.page(self.page).ok().and_then(|page| page.size(self.size));
        let elements = page_size.map(|size| size.elements().as_slice());
        let editor_index = page_size.and_then(|size| size.document_source())
            .and_then(|code| code.layer_index().ok());
        let touches_id = |id: Uuid| -> bool {
            ids.contains(&id)
                || elements.is_some_and(|roots| {
                    crate::elements::find_element(roots, id)
                        .is_some_and(|el| contains_locked(el, &ids))
                })
                || editor_index.as_ref().is_some_and(|index| {
                    let reaches = |mut node, ancestor| {
                        while let Some(parent) = index.editor_parent(node) {
                            if parent == ancestor { return true; }
                            node = parent;
                        }
                        false
                    };
                    ids.iter().any(|&locked| reaches(locked, id) || reaches(id, locked))
                })
        };
        let ids_vec = || ids.iter().copied().collect::<Vec<_>>();
        let affected = match command {
            Command::EditBatch { .. } => unreachable!("batches were checked before acquiring the lock"),
            Command::SetLayoutCode {
                page_id, size_id, ..
            }
            | Command::ReplaceLayoutArtwork {
                page_id, size_id, ..
            }
            | Command::RemovePageSize { page_id, size_id } => (*page_id, *size_id) == layout,
            Command::DeletePage { page_id } => *page_id == self.page,
            Command::DuplicateSlide { source_page_id, .. } => *source_page_id == self.page,
            Command::SetSlideTransitions { page_ids, .. } => page_ids.contains(&self.page),
            Command::UpdateSlideDeck { settings } => {
                settings.transitions.get(&self.page)
                    != project.styles.slide_deck.transitions.get(&self.page)
                    || settings.presenter_notes.get(&self.page)
                        != project.styles.slide_deck.presenter_notes.get(&self.page)
            }
            Command::ApplyCodeDrafts { layouts } | Command::PublishCodeDrafts { layouts } => layouts
                .iter()
                .any(|code| (code.page_id, code.size_id) == layout),
            Command::UpdateElements { page_id, patches } => {
                *page_id == self.page && patches.iter().any(|patch| patch.size_id.is_none_or(|size| size == self.size) && touches_id(patch.id))
            }
            Command::TransformCanvas { elements, .. } => elements
                .iter()
                .any(|(page, patches)| *page == self.page && patches.iter().any(|patch| patch.size_id.is_none_or(|size| size == self.size) && touches_id(patch.id))),
            Command::PatchLayoutCss {
                page_id,
                size_id,
                selector_id,
                ..
            }
            | Command::SetLayoutCodeMode {
                page_id,
                size_id,
                selector_id,
                ..
            } => {
                (*page_id, *size_id) == layout
                    && crate::page_code::selector_target_layer_id(selector_id)
                        .is_some_and(touches_id)
            }
            Command::RemoveDocumentLayers { page_id, size_id, ids } => {
                (*page_id, *size_id) == layout && ids.iter().any(|id| touches_id(*id))
            }
            Command::PlaceDocumentLayers { page_id, size_id, placements } => {
                // `touches_id` checks both locked descendants and locked ancestors,
                // allowing independent unlocked sibling geometry while A is locked.
                (*page_id, *size_id) == layout
                    && placements.iter().any(|placement| touches_id(placement.id))
            }
            Command::MoveElements { moves } | Command::NudgeElements { moves, .. } => {
                moves.iter().any(|movement| touches_id(movement.id))
            }
            Command::StackElements {
                page_id,
                ids: changed,
            }
            | Command::RemoveElements {
                page_id,
                ids: changed,
            }
            | Command::GroupElements {
                page_id,
                ids: changed,
            } => *page_id == self.page && changed.iter().any(|id| touches_id(*id)),
            // These change DOM ancestry and the cascade for the whole affected subtree.
            // An atomic clipboard move can also remove a subtree from a different layout.
            Command::MoveDocumentClipboard { .. } => true,
            Command::MoveDocumentToReference { page_id,size_id,.. } =>
                (*page_id,*size_id)==layout,
            Command::DuplicateDocumentLayers { page_id, size_id, .. } => (*page_id, *size_id) == layout,
            Command::StructureDocumentLayers { page_id, size_id, .. } => (*page_id, *size_id) == layout,
            Command::ReorderDocumentLayers { orders } => orders.iter().any(|order| {
                (order.page_id, order.size_id) == layout
                    && (order.moving.iter().any(|id| touches_id(*id))
                        || order.parent.is_some_and(touches_id))
            }),
            Command::UngroupElements { page_id, id } => *page_id == self.page && touches_id(*id),
            Command::ConvertLayoutLayer {
                page_id,
                size_id,
                id,
                ..
            } => (*page_id, *size_id) == layout && touches_id(*id),
            Command::UpdateElementSemantics {
                page_id,
                size_id,
                element_id,
                ..
            }
            | Command::SetComponentOverrides {
                page_id,
                size_id,
                element_id,
                ..
            }
            | Command::ResetComponentOverrides {
                page_id,
                size_id,
                element_id,
            } => (*page_id, *size_id) == layout && touches_id(*element_id),
            Command::ElementToReference {
                page_id,
                element_id,
                size_id,
                ..
            } => {
                *page_id == self.page
                    && size_id.is_none_or(|size| size == self.size)
                    && touches_id(*element_id)
            }
            Command::RestoreAuthoredCut {
                page_id,
                size_id,
                html,
                css,
                js,
                insertions,
                ..
            } => {
                if (*page_id, *size_id) != layout {
                    false
                } else {
                    let locked = ids_vec();
                    js.is_some()
                        || insertions.iter().any(|ins| {
                            ins.parent_id.is_some_and(touches_id)
                                || ins.elements.iter().any(|el| contains_locked(el, &ids))
                        })
                        || !crate::focused_page_html(&html.text, &locked).is_empty()
                        || !crate::focused_page_html(&html.expected, &locked).is_empty()
                        || css.as_ref().is_some_and(|draft| {
                            locked.iter().any(|id| {
                                let needle = id.to_string();
                                draft.text.contains(&needle) || draft.expected.contains(&needle)
                            })
                        })
                }
            }
            Command::ProjectFindReplace {
                query,
                scope,
                case_sensitive,
                ..
            } => crate::project_find_matches(project, query, scope, *case_sensitive)
                .iter()
                .any(|m| {
                    m.page_id == self.page
                        && m.size_id.is_none_or(|s| s == self.size)
                        && m.element_id.is_none_or(touches_id)
                }),
            Command::DeleteItems {
                elements,
                page_ids,
                size_ids,
                ..
            } => {
                page_ids.contains(&self.page)
                    || size_ids.contains(&layout)
                    || elements
                        .iter()
                        .any(|(page, id)| *page == self.page && touches_id(*id))
            }
            Command::LinkDocumentLayer { page_id, size_id, .. } => (*page_id, *size_id) == layout,
            Command::SetAppearOnScroll{page_id,size_id,ids:changed,..}=>
                (*page_id,*size_id)==layout&&changed.iter().any(|&id|touches_id(id)),
            Command::AddPointer { pointer } if pointer.has_builtin_web_action() => {
                matches!(
                    pointer.from,
                    crate::PointerSource::Element {
                        page_id,
                        element_id,
                        size_id,
                    } if page_id == self.page
                        && size_id.is_none_or(|s| s == self.size)
                        && touches_id(element_id)
                )
            }
            Command::SetPointerOverlay { pointer_id, .. }
            | Command::SetPointerScrollToSection { pointer_id, .. } => project
                .pointers
                .iter()
                .find(|ptr| ptr.id == *pointer_id)
                .is_some_and(|ptr| {
                    matches!(
                        ptr.from,
                        crate::PointerSource::Element {
                            page_id,
                            element_id,
                            size_id,
                        } if page_id == self.page
                            && size_id.is_none_or(|s| s == self.size)
                            && touches_id(element_id)
                    )
                }),
            Command::UnlinkLayoutLayers {page_id,size_id,ids:changed}=>{
                (*page_id,*size_id)==layout && changed.iter().any(|&id|{
                    crate::link_location_in_layout(project,*page_id,*size_id,id)
                        .is_some_and(|binding|touches_id(binding.instance))
                })
            }
            Command::LinkElements { ids: changed, .. }
            | Command::UnlinkElements { ids: changed } => changed.iter().any(|id| touches_id(*id)),
            Command::RemoveLinkedDefinition { id } => {
                project.linked.contains_key(id)
                    && elements.is_some_and(|roots| {
                        roots
                            .iter()
                            .any(|el| contains_linked_locked(el, *id, &ids))
                    })
            }
            Command::InsertLayoutCodeElement {
                page_id,
                size_id,
                parent_id,
                element_id,
                ..
            } => {
                (*page_id, *size_id) == layout
                    && (Uuid::parse_str(element_id).is_ok_and(touches_id)
                        || parent_id
                            .as_deref()
                            .and_then(|raw| Uuid::parse_str(raw).ok())
                            .is_some_and(touches_id))
            }
            _ => false,
        };
        crate::validation::ensure(!affected, LOCKED)
    }

    pub(crate) fn check_rects<'a>(
        &self,
        page: Uuid,
        size: Uuid,
        changed: impl Iterator<Item = &'a Element>,
    ) -> Result<()> {
        if self.locked_pages().contains(&page) {
            return Err(Error(PAGE_LOCKED.into()));
        }
        let items: Vec<&Element> = changed.collect();
        if (page, size) == (self.page, self.size) {
            let ids = self.ids();
            crate::validation::ensure(!items.iter().any(|root| contains_locked(root, &ids)), LOCKED)?;
        }
        if let Some(extra_ids) = self
            .extra_targets
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(page, size))
        {
            crate::validation::ensure(
                !items.iter().any(|root| contains_locked(root, extra_ids)),
                LOCKED,
            )?;
        }
        Ok(())
    }

    pub(crate) fn check_project(&self, before: &Project, after: &Project) -> Result<()> {
        if before.styles != after.styles {
            let changed_vars = changed_style_var_needles(&before.styles, &after.styles);
            if !changed_vars.is_empty() {
                let pages = self.locked_pages();
                for &page_id in pages.iter() {
                    if let Ok(page) = before.page(page_id)
                        && page_uses_any_var(page, &changed_vars)
                    {
                        return Err(Error(PAGE_LOCKED.into()));
                    }
                }
                let primary_ids = self.ids();
                if !primary_ids.is_empty()
                    && layout_ids_use_any_var(before, self.page, self.size, &primary_ids, &changed_vars)
                {
                    return Err(Error(LOCKED.into()));
                }
                for ((p, s), extra_ids) in self
                    .extra_targets
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                {
                    if !extra_ids.is_empty()
                        && layout_ids_use_any_var(before, *p, *s, extra_ids, &changed_vars)
                    {
                        return Err(Error(LOCKED.into()));
                    }
                }
            }
        }
        {
            let pages = self.locked_pages();
            for &page_id in pages.iter() {
                let old_page = before.page(page_id).ok();
                let new_page = after.page(page_id).ok();
                if old_page != new_page {
                    return Err(Error(PAGE_LOCKED.into()));
                }
            }
        }
        let extras: Vec<((Uuid, Uuid), BTreeSet<Uuid>)> = self
            .extra_targets
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        for ((p, s), extra_ids) in extras {
            if !extra_ids.is_empty() {
                let sub = RequestLayerLock {
                    page: p,
                    size: s,
                    ids: RwLock::new(extra_ids),
                    locked_pages: RwLock::default(),
                    committed_reorders: RwLock::default(),
                    extra_targets: RwLock::default(),
                };
                sub.check_project(before, after)?;
            }
        }
        let ids = self.ids();
        if ids.is_empty() {
            return Ok(());
        }
        let lock_error = || Error(LOCKED.into());
        let (old_page, new_page) = (
            before.page(self.page)?,
            after.page(self.page).map_err(|_| lock_error())?,
        );
        let (old, new) = (
            old_page.size(self.size).ok_or_else(lock_error)?,
            new_page.size(self.size).ok_or_else(lock_error)?,
        );
        let changed_shared = before.styles != after.styles || before.linked != after.linked;
        if !old.elements().ptr_eq(&new.elements()) || changed_shared {
            let virtual_target = !before.linked.is_empty()
                && ids
                    .iter()
                    .any(|id| crate::elements::find_element(&old.elements(), *id).is_none());
            let use_stored = !changed_shared && !virtual_target;
            let (a, b): (Cow<'_, [Element]>, Cow<'_, [Element]>) = if use_stored {
                (
                    Cow::Borrowed(old.elements().as_slice()),
                    Cow::Borrowed(new.elements().as_slice()),
                )
            } else {
                (
                    Cow::Owned(crate::elements::resolve_layout_elements(
                        before, old_page, self.size,
                    )),
                    Cow::Owned(crate::elements::resolve_layout_elements(
                        after, new_page, self.size,
                    )),
                )
            };
            for &id in ids.iter() {
                if !same_path(&a, &b, id) {
                    return Err(lock_error());
                }
            }
        }
        if old.code() != new.code() {
            if let (Some(a), Some(b)) = (old.document_source(), new.document_source())
                && a.dormant_layers() != b.dormant_layers()
                && ids.iter().any(|&id| a.has_dormant_hook(id) || b.has_dormant_hook(id))
            {
                return Err(lock_error());
            }
            let empty = PageCode::default();
            let a = old.code().map(|source| source.as_ref()).unwrap_or(&empty);
            let b = new.code().map(|source| source.as_ref()).unwrap_or(&empty);
            // Arbitrary script can reach any element, even without an ID in its text.
            if a.js != b.js {
                return Err(lock_error());
            }
            let ids = ids.iter().copied().collect::<Vec<_>>();
            if a.html != b.html && markup(&a.html, &ids) != markup(&b.html, &ids) {
                return Err(lock_error());
            }
            let rules = |code| {
                let mut out = vec![];
                crate::visit_focused_css_rules(code, &ids, usize::MAX, |rule| {
                    out.push(rule);
                    true
                });
                out
            };
            if rules(a) != rules(b) {
                return Err(lock_error());
            }
        }
        Ok(())
    }
}

fn changed_style_var_needles(before: &crate::ProjectStyles, after: &crate::ProjectStyles) -> Vec<String> {
    use crate::web_codegen::token_slug;

    fn changed<'a, T: PartialEq>(old: &'a [T], new: &'a [T]) -> impl Iterator<Item = &'a T> {
        old.iter().filter(|item| !new.contains(item))
            .chain(new.iter().filter(|item| !old.contains(item)))
    }

    let mut needles = BTreeSet::new();
    for colour in changed(&before.colours, &after.colours) {
        needles.insert(format!("--colour-{}", colour.id));
        needles.insert(format!("--token-{}", token_slug(&colour.name)));
    }
    for text in changed(&before.text, &after.text) {
        for property in ["font-family", "font-size", "font-weight", "line-height", "letter-spacing", "font-style"] {
            needles.insert(format!("--text-{}-{property}", text.id));
        }
    }
    for entry in changed(&before.tokens.spacing, &after.tokens.spacing)
        .chain(changed(&before.tokens.radii, &after.tokens.radii))
        .chain(changed(&before.tokens.shadows, &after.tokens.shadows))
    {
        needles.insert(format!("--token-{}", token_slug(&entry.name)));
    }
    for dark in changed(&before.tokens.dark_colours, &after.tokens.dark_colours) {
        needles.insert(format!("--token-{}", token_slug(&dark.name)));
        for colour in before.colours.iter().chain(&after.colours) {
            if colour.id == dark.id || colour.name.eq_ignore_ascii_case(&dark.name) {
                needles.insert(format!("--colour-{}", colour.id));
            }
        }
    }
    needles.into_iter().collect()
}

fn page_uses_any_var(page: &crate::Page, needles: &[String]) -> bool {
    for size in &page.sizes {
        if let Some(code) = size.code()
            && crate::page_code::document_uses_style_variables(code, None, needles)
        {
            return true;
        }
        if elements_use_any_var(&size.elements(), needles) {
            return true;
        }
    }
    false
}

fn elements_use_any_var(elements: &[Element], needles: &[String]) -> bool {
    for el in elements {
        if let Some(id) = el.style.references.fill
            && needles.iter().any(|n| n == &format!("--colour-{id}"))
        {
            return true;
        }
        if let Some(id) = el.style.references.stroke
            && needles.iter().any(|n| n == &format!("--colour-{id}"))
        {
            return true;
        }
        if let Some(id) = el.style.references.text_colour
            && needles.iter().any(|n| n == &format!("--colour-{id}"))
        {
            return true;
        }
        if let Some(id) = el.style.references.text
            && needles.iter().any(|n| n.starts_with(&format!("--text-{id}-")))
        {
            return true;
        }
        if elements_use_any_var(&el.children, needles) {
            return true;
        }
    }
    false
}

fn layout_ids_use_any_var(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    ids: &BTreeSet<Uuid>,
    needles: &[String],
) -> bool {
    let Ok(page) = project.page(page_id) else {
        return false;
    };
    let Some(size) = page.size(size_id) else {
        return false;
    };
    if let Some(code) = size.code()
        && crate::page_code::document_uses_style_variables(code, Some(ids), needles)
    {
        return true;
    }
    for &id in ids {
        if let Some(el) = crate::elements::find_element(&size.elements(), id)
            && elements_use_any_var(std::slice::from_ref(el), needles)
        {
            return true;
        }
    }
    false
}

fn markup<'a>(html: &'a str, ids: &[Uuid]) -> Vec<(Uuid, &'a str)> {
    crate::focused_page_html(html, ids)
        .into_iter()
        .map(|layer| (layer.id, layer.element))
        .collect()
}

fn contains_locked(node: &Element, ids: &BTreeSet<Uuid>) -> bool {
    ids.contains(&node.id)
        || node
            .children
            .iter()
            .any(|child| contains_locked(child, ids))
}

fn contains_linked_locked(node: &Element, def_id: Uuid, ids: &BTreeSet<Uuid>) -> bool {
    (node.link == Some(def_id) && contains_locked(node, ids))
        || node
            .children
            .iter()
            .any(|child| contains_linked_locked(child, def_id, ids))
}

fn path<'a>(roots: &'a [Element], id: Uuid, out: &mut Vec<&'a Element>) -> bool {
    for node in roots {
        out.push(node);
        if node.id == id || path(&node.children, id, out) {
            return true;
        }
        out.pop();
    }
    false
}

fn same_path(a: &[Element], b: &[Element], id: Uuid) -> bool {
    let (mut a_path, mut b_path) = (vec![], vec![]);
    let found = path(a, id, &mut a_path);
    if found != path(b, id, &mut b_path) {
        return false;
    }
    if !found {
        return true;
    } // The target exists only in the authored HTML.
    a_path.pop() == b_path.pop()
        && a_path.len() == b_path.len()
        && a_path.iter().zip(b_path).all(|(a, b)| {
            a.id == b.id
                && a.rect == b.rect
                && a.rotation == b.rotation
                && a.visible == b.visible
                && a.style == b.style
                && a.layout == b.layout
        })
}

#[cfg(test)]
mod sibling_lock_tests {
    use super::*;
    use crate::{Appearance, DocumentPlacement, DocumentSiblingOrder, PageCode, Rect, Viewport};

    #[test]
    fn duplicate_document_hooks_lock_only_the_qualified_layout_and_its_descendants() {
        let mut project = Project::new("Repeated hooks".into(),
            Viewport {width:1440,height:900}, Appearance::Light).unwrap();
        let (root, desktop_child, phone_child) = (Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4());
        let page = project.home_page_id;
        let desktop = project.pages[0].base_size_id();
        let code = |child| PageCode {html:format!(
            r#"<div data-d="{root}"><div data-d="{child}">Child</div></div>"#),
            css:String::new(),js:String::new()};
        project.pages[0].sizes[0].replace_file_code(Some(code(desktop_child).into()));
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.width = 390;
        phone.replace_file_code(Some(code(phone_child).into()));
        let phone_id = phone.id;
        project.pages[0].sizes.push(phone);
        assert_eq!(project.element_subtree_ids_in_layout(page,phone_id,root), BTreeSet::from([root,phone_child]));
        let lock = RequestLayerLock::new(page, phone_id);
        lock.add_in_layout(&project,page,phone_id,&[root]);
        assert_eq!(lock.locked_targets(),vec![RequestLayerTarget {page_id:page,size_id:phone_id,element_id:root}]);
        let edit = |size_id,id| Command::UpdateElements {page_id:page, patches:vec![crate::ElementPatch {
            id,size_id:Some(size_id),name:Some(Some("Manual".into())),..Default::default()
        }]};
        assert!(lock.check_command(&project,&edit(desktop,root)).is_ok());
        assert!(lock.check_command(&project,&edit(desktop,desktop_child)).is_ok());
        assert!(lock.check_command(&project,&edit(phone_id,phone_child)).is_err());
        assert!(lock.check_command(&project,&edit(phone_id,root)).is_err());
        let edited = project.apply(project.revision, edit(desktop,root)).unwrap();
        assert!(lock.check_project(&project,&edited).is_ok());
        lock.add_in_layout(&project,page,desktop,&[root]);
        assert_eq!(lock.locked_targets().len(),2);
        assert!(lock.check_command(&project,&edit(desktop,root)).is_err());
    }

    #[test]
    fn locking_a_allows_independent_sibling_b_move_remove_and_reorder() {
        let mut project =
            Project::new("Lock".into(), Viewport { width: 1440, height: 900 }, Appearance::Light)
                .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let code = PageCode {
            html: format!(
                r#"<!doctype html><html><body><div data-d="{a}">A</div><div data-d="{b}">B</div></body></html>"#
            ),
            css: String::new(),
            js: String::new(),
        };
        project = project
            .apply(
                project.revision,
                Command::SetLayoutCode { page_id, size_id, code },
            )
            .unwrap();

        let lock = RequestLayerLock::new(page_id, size_id);
        lock.add(&project, &[a]);

        let rect = Rect { x: 200., y: 0., width: 100., height: 40. };
        let moved_rect = Rect { x: 230., y: 0., width: 100., height: 40. };

        // Unlocked sibling B operations succeed.
        assert!(lock
            .check_command(
                &project,
                &Command::PlaceDocumentLayers {
                    page_id,
                    size_id,
                    placements: vec![DocumentPlacement { id: b, before: rect, after: moved_rect }],
                },
            )
            .is_ok());
        assert!(lock
            .check_command(
                &project,
                &Command::RemoveDocumentLayers { page_id, size_id, ids: vec![b] },
            )
            .is_ok());
        assert!(lock
            .check_command(
                &project,
                &Command::ReorderDocumentLayers {
                    orders: vec![DocumentSiblingOrder {
                        page_id,
                        size_id,
                        parent: None,
                        before: vec![a, b],
                        after: vec![b, a],
                        moving: vec![b],
                    }],
                },
            )
            .is_ok());

        // Locked A operations are refused.
        assert!(lock
            .check_command(
                &project,
                &Command::PlaceDocumentLayers {
                    page_id,
                    size_id,
                    placements: vec![DocumentPlacement { id: a, before: rect, after: moved_rect }],
                },
            )
            .is_err());
        assert!(lock
            .check_command(
                &project,
                &Command::RemoveDocumentLayers { page_id, size_id, ids: vec![a] },
            )
            .is_err());
        assert!(lock
            .check_command(
                &project,
                &Command::ReorderDocumentLayers {
                    orders: vec![DocumentSiblingOrder {
                        page_id,
                        size_id,
                        parent: None,
                        before: vec![a, b],
                        after: vec![b, a],
                        moving: vec![a],
                    }],
                },
            )
            .is_err());
    }
}
