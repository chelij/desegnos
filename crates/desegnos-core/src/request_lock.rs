use crate::{Command, Element, Error, PageCode, Project, Result};
use std::{borrow::Cow, collections::BTreeSet, sync::RwLock};
use uuid::Uuid;

/// A live inline Request's known write targets. The native job owns this
/// lease; a Session only holds a weak reference. It is never saved as artwork.
pub struct RequestLayerLock {
    page: Uuid,
    size: Uuid,
    ids: RwLock<BTreeSet<Uuid>>,
}

const LOCKED: &str = "AI is editing this layer. Wait for the request to finish or cancel it.";

impl RequestLayerLock {
    pub fn new(page: Uuid, size: Uuid) -> Self {
        Self {
            page,
            size,
            ids: RwLock::default(),
        }
    }

    /// Only lock existing layers in this request's destination, not draft-only
    /// UUIDs or a layout used as read-only context.
    pub fn add(&self, project: &Project, ids: &[Uuid]) -> Vec<Uuid> {
        if ids.is_empty() {
            return self.ids().iter().copied().collect();
        }
        let Some(size) = project
            .page(self.page)
            .ok()
            .and_then(|page| page.size(self.size))
        else {
            return vec![];
        };
        let existing = crate::elements::find_element;
        let authored = size
            .code
            .as_ref()
            .map(|code| crate::focused_page_html(&code.html, ids))
            .unwrap_or_default();
        let mut live = self
            .ids
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &id in ids {
            if existing(&size.elements, id).is_some()
                || crate::elements::link_location(project, id)
                    .is_some_and(|loc| existing(&size.elements, loc.instance).is_some())
                || authored.iter().any(|html| html.id == id)
            {
                live.insert(id);
            }
        }
        live.iter().copied().collect()
    }

    fn ids(&self) -> std::sync::RwLockReadGuard<'_, BTreeSet<Uuid>> {
        self.ids
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn check_command(&self, command: &Command) -> Result<()> {
        let ids = self.ids();
        if ids.is_empty() {
            return Ok(());
        }
        let layout = (self.page, self.size);
        let affected = match command {
            Command::SetLayoutCode {
                page_id, size_id, ..
            } => (*page_id, *size_id) == layout,
            Command::ApplyCodeDrafts { layouts } => layouts
                .iter()
                .any(|code| (code.page_id, code.size_id) == layout),
            Command::UpdateElements { patches, .. } => {
                patches.iter().any(|patch| ids.contains(&patch.id))
            }
            Command::TransformCanvas { elements, .. } => elements
                .iter()
                .any(|(_, patches)| patches.iter().any(|patch| ids.contains(&patch.id))),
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
                    && Uuid::parse_str(selector_id).is_ok_and(|id| ids.contains(&id))
            }
            Command::MoveElements { moves } | Command::NudgeElements { moves, .. } => {
                moves.iter().any(|movement| ids.contains(&movement.id))
            }
            Command::StackElements { ids: changed, .. } => {
                changed.iter().any(|id| ids.contains(id))
            }
            _ => false,
        };
        crate::validation::ensure(!affected, LOCKED)
    }

    pub(crate) fn check_rects<'a>(
        &self,
        page: Uuid,
        size: Uuid,
        mut changed: impl Iterator<Item = &'a Element>,
    ) -> Result<()> {
        if (page, size) == (self.page, self.size) {
            let ids = self.ids();
            crate::validation::ensure(!changed.any(|root| contains_locked(root, &ids)), LOCKED)?;
        }
        Ok(())
    }

    pub(crate) fn check_project(&self, before: &Project, after: &Project) -> Result<()> {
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
        if !old.elements.ptr_eq(&new.elements) || changed_shared {
            let virtual_target = !before.linked.is_empty()
                && ids
                    .iter()
                    .any(|id| crate::elements::find_element(&old.elements, *id).is_none());
            let use_stored = !changed_shared && !virtual_target;
            let (a, b): (Cow<'_, [Element]>, Cow<'_, [Element]>) = if use_stored {
                (
                    Cow::Borrowed(old.elements.as_slice()),
                    Cow::Borrowed(new.elements.as_slice()),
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
        if old.code != new.code {
            let empty = PageCode::default();
            let a = old.code.as_deref().unwrap_or(&empty);
            let b = new.code.as_deref().unwrap_or(&empty);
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
