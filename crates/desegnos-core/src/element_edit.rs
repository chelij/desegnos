use crate::elements::{
    Element, ElementKind, ElementLayout, ElementMeta, ElementShadow, ElementSizing, ElementStroke,
    ElementStyle, ElementTextStyle, InputType, LinkLocation, LinkedDefinition, LinkedPasteInstance,
    SizingMode, StackAlign, StackDirection, StackJustify, StyleReferences, collect_ids,
    collect_link_instances, collect_nested_ids, collect_resolved_ids, default_layer_name_base,
    definition_master, find_element, find_element_mut, link_location, link_location_index,
    remove_element, resolve_element, resolve_elements, resolve_layout_elements,
    same_element_structure, tree_has_link, validate_element_rect, validate_element_url,
};
use crate::limits::{MAX_ELEMENT_CODE_CHARS, MAX_ELEMENT_CONTEXT, MAX_ELEMENT_NAME_CHARS};
use crate::{
    Error, Result, attachments::RequestAttachment, limits::MAX_PROMPT_CHARS, model::Page,
    model::PageSize, model::Project, model::Rect, validation::ensure, validation::validate_text,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

impl Project {
    pub fn element(&self, id: Uuid) -> Option<(&Page, &Element)> {
        self.element_with_size(id)
            .map(|(page, _, element)| (page, element))
    }

    pub fn element_with_size(&self, id: Uuid) -> Option<(&Page, &PageSize, &Element)> {
        self.pages.iter().find_map(|page| {
            page.sizes.iter().find_map(|size| {
                find_element(&size.elements(), id).map(|element| (page, size, element))
            })
        })
    }

    pub fn element_mut(&mut self, id: Uuid) -> Option<&mut Element> {
        let (page, size) = self.stored_layout_owner(id)?;
        find_element_mut(self.page_mut(page).ok()?.size_mut(size)?.legacy_model_mut()?, id)
    }

    fn stored_layout_owner(&self, id: Uuid) -> Option<(Uuid, Uuid)> {
        self.element_with_size(id)
            .map(|(page, size, _)| (page.id, size.id))
    }

    pub(crate) fn layout_owner(&self, id: Uuid) -> Option<(Uuid, Uuid)> {
        self.stored_layout_owner(id)
            .or_else(|| self.stored_layout_owner(link_location(self, id)?.instance))
            .or_else(|| {
                let mut layouts = self.pages.iter().flat_map(|page| page.sizes.iter().map(move |size| (page.id, size)))
                    .filter(|(_, size)| Self::document_layout_has_layer(size, id));
                let (page, size) = layouts.next()?;
                layouts.next().is_none().then_some((page, size.id))
            })
    }

    pub(crate) fn resolve_layer_layout(
        &self,
        page_id: Uuid,
        explicit_size: Option<Uuid>,
        id: Uuid,
    ) -> Option<Uuid> {
        let page = self.page(page_id).ok()?;
        let has_in_size = |size: &crate::PageSize| {
            find_element(&size.elements(), id).is_some() || Self::document_layout_has_layer(size, id)
        };
        if let Some(size_id) = explicit_size {
            return page.size(size_id).filter(|s| has_in_size(s)).map(|s| s.id);
        }
        let base_id = page.base_size_id();
        if page.size(base_id).is_some_and(has_in_size) {
            return Some(base_id);
        }
        page.sizes.iter().find(|s| has_in_size(s)).map(|s| s.id)
    }

    pub(crate) fn any_layout_owner(&self, id: Uuid) -> Option<(Uuid, Uuid)> {
        if let Some(unique) = self.layout_owner(id) {
            return Some(unique);
        }
        let mut matched_page: Option<Uuid> = None;
        let mut preferred_size: Option<Uuid> = None;
        for page in &self.pages {
            let base_id = page.base_size_id();
            for size in &page.sizes {
                if Self::document_layout_has_layer(size, id)
                    || find_element(&size.elements(), id).is_some()
                {
                    if let Some(prev_page) = matched_page
                        && prev_page != page.id
                    {
                        return None;
                    }
                    matched_page = Some(page.id);
                    if preferred_size.is_none() || size.id == base_id {
                        preferred_size = Some(size.id);
                    }
                }
            }
        }
        matched_page.zip(preferred_size)
    }

    pub(crate) fn document_layout_has_layer(layout: &crate::PageSize, id: Uuid) -> bool {
        layout.document_source().is_some_and(|code| {
            code.layer_index().is_ok_and(|index| index.get(id).is_some()) || code.has_dormant_hook(id)
        })
    }

    pub(crate) fn edit_layout_id(
        &self,
        page_id: Uuid,
        explicit: Option<Uuid>,
        ids: impl IntoIterator<Item = Uuid>,
    ) -> Result<Uuid> {
        let page = self.page(page_id)?;
        let mut target = explicit;
        for id in ids {
            if target
                .and_then(|size| page.size(size))
                .is_some_and(|size| find_element(&size.elements(), id).is_some()
                    || Self::document_layout_has_layer(size, id))
            {
                continue;
            }
            let (owner_page, owner_size) = self
                .layout_owner(id)
                .or_else(|| {
                    let mut matches = page.sizes.iter().filter(|size| Self::document_layout_has_layer(size, id));
                    let first = matches.next()?;
                    matches.next().is_none().then_some((page_id, first.id))
                })
                .ok_or_else(|| Error("This layer no longer exists or belongs to more than one layout.".into()))?;
            ensure(
                owner_page == page_id && target.is_none_or(|size| size == owner_size),
                "The layer does not belong to the selected layout.",
            )?;
            target = Some(owner_size);
        }
        let target = target
            .or_else(|| (page.sizes.len() == 1).then(|| page.base_size_id()))
            .ok_or_else(|| Error("Choose the layout to edit.".into()))?;
        ensure(page.size(target).is_some(), "This layout no longer exists.")?;
        Ok(target)
    }

    pub(crate) fn edit_roots_mut(
        &mut self,
        page_id: Uuid,
        explicit: Option<Uuid>,
        ids: impl IntoIterator<Item = Uuid>,
    ) -> Result<&mut Vec<Element>> {
        let size = self.edit_layout_id(page_id, explicit, ids)?;
        let (roots,_)=self.page_mut(page_id)?.size_mut(size).expect("validated layout").legacy_parts_mut()?;
        Ok(&mut *roots)
    }

    pub fn element_subtree_ids_in_layout(&self, page_id: Uuid, size_id: Uuid, id: Uuid) -> BTreeSet<Uuid> {
        let Ok(page) = self.page(page_id) else { return BTreeSet::new() };
        let Some(size) = page.size(size_id) else { return BTreeSet::new() };
        if let Some(code) = size.document_source() {
            if let Ok(index) = code.layer_index()
                && let Ok(ids) = index.editor_subtree(&[id])
            {
                return ids;
            }
            if let Ok(layer) = crate::document_layer_projection(self, page_id, size_id, id) {
                let mut ids = BTreeSet::new();
                collect_ids(std::slice::from_ref(&layer), &mut ids);
                return ids;
            }
            return BTreeSet::new();
        }
        let mut ids = BTreeSet::new();
        if let Some(element) = find_element(&size.elements(), id) {
            collect_resolved_ids(self, std::slice::from_ref(element), &mut ids);
        } else if let Some(element) = find_element(&resolve_layout_elements(self, page, size_id), id) {
            collect_ids(std::slice::from_ref(element), &mut ids);
        }
        ids
    }

    pub fn element_subtree_ids(&self, element_id: Uuid) -> BTreeSet<Uuid> {
        let mut ids = BTreeSet::new();
        if let Some((_, element)) = self.element(element_id) {
            collect_resolved_ids(self, std::slice::from_ref(element), &mut ids);
        } else if let Some(location) = link_location(self, element_id) {
            let definition = self.linked.get(&location.definition);
            if let Some(definition) = definition {
                let mut node = &definition.master;
                for index in &location.path {
                    match node.children.get(*index) {
                        Some(child) => node = child,
                        None => return ids,
                    }
                }
                ids.insert(element_id);
                let mut path = Vec::new();
                collect_nested_ids(location.instance, node, &mut path, &mut ids);
            }
        } else if let Some((page, size)) = self.any_layout_owner(element_id)
            && let Some(index) = self.page(page).ok().and_then(|page| page.size(size))
                .and_then(|layout| layout.document_source())
                .and_then(|code| code.layer_index().ok())
            && let Ok(subtree) = index.editor_subtree(&[element_id])
        {
            ids = subtree;
        }
        ids
    }

    pub(crate) fn editable_element_mut(&mut self, id: Uuid) -> Option<&mut Element> {
        let location = link_location(self, id);
        match location {
            None => self.element_mut(id),
            Some(location) => {
                let definition = self.linked.get_mut(&location.definition)?;
                let mut node = &mut definition.master;
                for index in &location.path {
                    node = node.children.get_mut(*index)?;
                }
                Some(node)
            }
        }
    }

    pub fn preview_text_alignment(
        &self,
        targets: &[(Uuid, Uuid, Uuid)],
        align: crate::TextAlign,
        vertical: crate::VerticalAlign,
    ) -> Result<Option<Self>> {
        let mut preview = None;
        let link_index = (targets.len() > 1 && !self.linked.is_empty())
            .then(|| link_location_index(self));
        for &(page, size, id) in targets {
            self.edit_layout_id(page, Some(size), [id])?;
            let location = match &link_index {
                Some(index) => index.get(&id).cloned(),
                None => link_location(self, id),
            };
            let stored = if let Some(location) = location {
                self.definition_node(&location)?
            } else {
                self.element(id)
                    .map(|(_, element)| element)
                    .ok_or_else(|| Error("This layer no longer exists.".into()))?
            };
            let style = &stored.style.text_style;
            if style.align == align && style.vertical_align == vertical {
                continue;
            }
            let element = preview.get_or_insert_with(|| self.clone())
                .editable_element_mut(id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            element.style.text_style.align = align;
            element.style.text_style.vertical_align = vertical;
        }
        Ok(preview)
    }

    pub(crate) fn remove_editable_element(&mut self, id: Uuid) -> bool {
        if let Some((page, size)) = self.stored_layout_owner(id)
            && let Ok(roots) = self.edit_roots_mut(page, Some(size), [])
        {
            return remove_element(roots, id).is_some();
        }
        let Some(location) = link_location(self, id) else {
            return false;
        };
        let Some((last, parent)) = location.path.split_last() else {
            return false;
        };
        let Some(definition) = self.linked.get_mut(&location.definition) else {
            return false;
        };
        let mut node = &mut definition.master;
        for index in parent {
            match node.children.get_mut(*index) {
                Some(child) => node = child,
                None => return false,
            }
        }
        if *last < node.children.len() {
            node.children.remove(*last);
            return true;
        }
        false
    }

    pub(crate) fn insert_visible_elements(
        &mut self, page_id: Uuid, parent_id: Option<Uuid>, index: usize, elements: Vec<Element>,
        picture_data_uri: Option<String>, size_id: Option<Uuid>,
    ) -> Result<()> {
        let size_id = self.edit_layout_id(page_id, size_id, parent_id)?;
        if let Some(code) = self.page(page_id)?.size(size_id).and_then(|layout| layout.document_source()) {
            if code.html.trim().is_empty() {
                crate::commands::initialize_new_document_layout(self, page_id, size_id)?;
            }
            return self.insert_document_elements(page_id, size_id, parent_id, index, elements, picture_data_uri);
        }

        let roots: Vec<_> = elements.iter().map(|layer| layer.id).collect();
        self.insert_elements(page_id, parent_id, index, elements, picture_data_uri, Some(size_id))?;
        self.publish_visible_legacy_insertion(page_id, size_id, parent_id, index, &roots)?;
        Ok(())
    }

    fn insert_document_elements(
        &mut self, page_id: Uuid, size_id: Uuid, parent_id: Option<Uuid>, index: usize,
        mut elements: Vec<Element>, picture_data_uri: Option<String>,
    ) -> Result<()> {
        ensure(!elements.is_empty(), "Add at least one element.")?;
        if let Some(uri) = picture_data_uri {
            let (picture, data) = crate::project_assets::store_picture_data(&uri)?;
            self.pictures.insert(picture, data);
            for element in &mut elements {
                if matches!(element.kind, ElementKind::Image) && element.image.is_none() {
                    element.image = Some(picture);
                }
            }
        }
        let mut used = used_default_names(self);
        assign_default_names(&mut elements, &mut used);
        for element in &elements {
            element.validate(self)?;
        }
        let page = self.page(page_id)?;
        let layout = page.size(size_id).expect("validated layout");
        let base = layout.code().expect("document layout").clone();
        let before = base.layer_index()?;
        let parent_layout = if let Some(id) = parent_id {
            let parent = crate::document_layers::editor_document_layer(self, layout, id)?;
            ensure(!parent.meta.document_icon && parent.kind.holds_children() && !before.locked_by_ancestry(id), "Choose an unlocked box.")?;
            let components = crate::DocumentComponentIndex::from_code(self, &base)?;
            ensure(components.binding(id).is_none(),
                "Add shared content in the component definition.")?;
            parent.layout
        } else { ElementLayout::Free };
        let siblings = if let Some(id) = parent_id {
            before.get(id).ok_or_else(|| Error("This box no longer exists.".into()))?.children.as_slice()
        } else { before.roots() };
        let (html, css) = crate::web_codegen::document_insert_fragment(self, page, &base, &elements, &parent_layout)?;
        let mut transaction = crate::DocTransaction::begin(&base);
        transaction.edit_code(|code| {
            if parent_id.is_none() {
                insert_root_document_html(&mut code.html, &html, siblings, index)?;
            } else if let Some(sibling) = siblings.get(index) {
                let slices = crate::focused_page_html(&code.html, &[*sibling]);
                let [slice] = slices.as_slice() else { return Err(Error("This sibling no longer exists.".into())); };
                let start = slice.element.as_ptr() as usize - code.html.as_ptr() as usize;
                code.html.insert_str(start, &html);
            } else {
                let after_sibling = siblings.last().copied();
                insert_pasted_html_snippet(&mut code.html, &html, after_sibling, parent_id);
            }
            append_css_block(&mut code.css, &css);
            let after = crate::SharedPageCode::new(code.clone()).layer_index()?;
            for element in &elements {
                ensure(after.get(element.id).is_some_and(|entry| entry.parent == parent_id),
                    "The new layer did not land in the selected box.")?;
            }
            Ok(())
        })?;
        self.commit_layout_document(page_id, size_id, &base, transaction)?;
        let mut notes = BTreeMap::new();
        crate::DocumentLayerNotes::collect(&elements, &mut notes);
        if !notes.is_empty() {
            self.document_layer_notes.entry(size_id).or_default().extend(notes);
        }
        Ok(())
    }

    fn publish_visible_legacy_insertion(
        &mut self, page_id: Uuid, size_id: Uuid, parent_id: Option<Uuid>, index: usize, roots: &[Uuid],
    ) -> Result<()> {
        let layout = self.page(page_id)?.size(size_id).expect("validated layout");
        let Some(code) = layout.code().filter(|code| !code.html.trim().is_empty()) else {
            return Ok(());
        };
        let mut parents = Vec::new();
        let siblings = if let Some(parent_id) = parent_id {
            let mut nodes = layout.elements().as_slice();
            for index in path_to_element(nodes, parent_id).ok_or_else(|| Error("This box no longer exists.".into()))? {
                let parent = &nodes[index];
                parents.push(parent.id);
                nodes = &parent.children;
            }
            parents.reverse();
            nodes
        } else {
            layout.elements().as_slice()
        };
        let following = siblings.iter().skip(index.saturating_add(roots.len()))
            .map(|element| element.id).collect::<Vec<_>>();
        let (fragments, css) = crate::web_codegen::render_legacy_fragments(self, page_id, size_id, code, roots)
            .ok_or_else(|| Error("These layers could not be rendered in the destination layout.".into()))?;
        let mut markup = String::new();
        for id in roots {
            markup.push_str(fragments.get(id).ok_or_else(||
                Error("The inserted layer is missing from the destination layout.".into()))?);
        }
        let Some(html) = crate::code_index::insert_rendered_fragments(
            &code.html, &parents, &following, &markup,
        )? else { return Ok(()) };
        let html = crate::web_codegen::attach_linked_slot_ids_for_layout(self, page_id, size_id, &html);
        let mut updated = code.clone();
        updated.html = html;
        updated.css = css;
        self.page_mut(page_id)?.size_mut(size_id).expect("validated layout").try_replace_file_code(Some(updated))?;
        Ok(())
    }

    pub(crate) fn insert_elements(
        &mut self,
        page_id: Uuid,
        parent_id: Option<Uuid>,
        index: usize,
        mut elements: Vec<Element>,
        picture_data_uri: Option<String>,
        size_id: Option<Uuid>,
    ) -> Result<()> {
        ensure(!elements.is_empty(), "Add at least one element.")?;
        if let Some(uri) = picture_data_uri {
            let (picture, data) = crate::project_assets::store_picture_data(&uri)?;
            self.pictures.insert(picture, data);
            for element in &mut elements {
                if matches!(element.kind, ElementKind::Image) && element.image.is_none() {
                    element.image = Some(picture);
                }
            }
        }
        let mut used = used_default_names(self);
        assign_default_names(&mut elements, &mut used);
        self.insert_original_elements(page_id, parent_id, index, elements, size_id)
    }

    pub(crate) fn insert_original_elements(
        &mut self, page_id: Uuid, parent_id: Option<Uuid>, index: usize,
        elements: Vec<Element>, size_id: Option<Uuid>,
    ) -> Result<()> {
        ensure(!elements.is_empty(), "Add at least one element.")?;
        let roots = self.edit_roots_mut(page_id, size_id, parent_id)?;
        let children: &mut Vec<Element> = match parent_id {
            None => roots,
            Some(parent_id) => {
                let parent = find_element_mut(roots, parent_id)
                    .ok_or_else(|| Error("This box no longer exists.".into()))?;
                ensure(
                    parent.kind.holds_children(),
                    "Only a box or a group can hold children.",
                )?;
                &mut parent.children
            }
        };
        let at = index.min(children.len());
        children.splice(at..at, elements);
        Ok(())
    }

    pub(crate) fn update_elements(
        &mut self,
        page_id: Uuid,
        patches: Vec<ElementPatch>,
    ) -> Result<()> {
        self.update_elements_scoped(page_id, patches).map(|_| ())
    }

    pub(crate) fn update_elements_scoped(
        &mut self,
        page_id: Uuid,
        patches: Vec<ElementPatch>,
    ) -> Result<Option<Uuid>> {
        ensure(!patches.is_empty(), "Choose a layer to change.")?;
        let targets = patches
            .iter()
            .map(|patch| self.edit_layout_id(page_id, patch.size_id, [patch.id]))
            .collect::<Result<Vec<_>>>()?;
        let link_index = (patches.len() > 1 && !self.linked.is_empty())
            .then(|| link_location_index(self));
        let mut hook_indices: HashMap<Uuid, crate::authored_geometry::HtmlHookIndex> =
            HashMap::new();
        let mut single_size = Some(targets[0]);
        let mut touched_linked = false;
        let mut added_picture = false;
        for (mut patch, size) in patches.into_iter().zip(targets.iter().copied()) {
            if single_size != Some(size) {
                single_size = None;
            }
            let picture = patch
                .picture_data_uri
                .take()
                .map(|uri| {
                    let (id, data) = crate::project_assets::store_picture_data(&uri)?;
                    self.pictures.insert(id, data);
                    added_picture = true;
                    Ok::<_, Error>(id)
                })
                .transpose()?;
            if let Some(picture) = picture {
                patch.image = Some(Some(picture));
            }
            let image_path = patch.image.flatten().map(|id| {
                crate::export::picture_export_path_for_mime(id, self.picture_mime(id).as_deref())
            });
            if self.page(page_id)?.size(size).is_some_and(|layout|
                Self::document_layout_has_layer(layout, patch.id)
            ) {
                touched_linked |= crate::DocumentComponentIndex::for_layout(self, page_id, size)?
                    .binding(patch.id).is_some();
                self.apply_document_layer_patch(page_id, size, patch, image_path)?;
                continue;
            }
            let location = match &link_index {
                Some(index) => index.get(&patch.id).cloned(),
                None => link_location(self, patch.id),
            };
            if let Some(location) = location {
                touched_linked = true;
                let id = patch.id;
                let linked_before = (location.path.is_empty() && patch.rect.is_some()).then(|| {
                    self.page(page_id)
                        .ok()
                        .and_then(|page| page.size(size))
                        .and_then(|layout| find_element(&layout.elements(), id))
                        .map(|element| element.rect)
                }).flatten();
                let content = AuthoredContent::for_patch(self.definition_node(&location)?, &patch, image_path);
                let authored_style = if patch.style.is_some() || patch.layout.is_some() || patch.rotation.is_some() {
                    let node = self.definition_node(&location)?;
                    Some((crate::web_codegen::sidebar_style(node), node.rotation, node.style.flip_x, node.style.flip_y))
                } else {
                    None
                };
                self.apply_linked_patch(&location, patch, picture)?;
                if let Some(before) = linked_before
                    && let Some(layout) = self.page_mut(page_id)?.size_mut(size)
                    && let Some(after) = find_element(&layout.elements(), id).map(|element| element.rect)
                    && let layout_width = f64::from(layout.width)
                    && let Some(code) = layout.legacy_code_mut().filter(|code| !code.html.trim().is_empty())
                {
                    let mut document = crate::DocTransaction::begin(code);
                    document.place(id, before, after, layout_width)?;
                    *code = document.commit(code)?;
                }
                let changes = if let Some((old, rotation, flip_x, flip_y)) = authored_style {
                    let node = self.linked_node_mut(location.definition, &location.path)?;
                    let changes = inspector_changes(old, crate::web_codegen::sidebar_style(node));
                    if node.rotation != rotation || node.style.flip_x != flip_x || node.style.flip_y != flip_y {
                        node.style.artwork_transform.get_or_insert(crate::ArtworkTransform::IDENTITY);
                    }
                    changes
                } else { BTreeMap::new() };
                if !changes.is_empty() || content.changed() {
                    for layout in self.pages.iter_mut().flat_map(|page| &mut page.sizes) {
                        let mut instances = Vec::new();
                        collect_link_instances(layout.elements(), location.definition, &mut instances);
                        let Some(code) = layout.legacy_code_mut().filter(|code| !code.html.trim().is_empty()) else { continue; };
                        if instances.is_empty() {
                            continue;
                        }
                        let mut layout_hooks = (!changes.is_empty() && !content.changed() && instances.len() > 1)
                            .then(|| crate::authored_geometry::HtmlHookIndex::parse(&code.html));
                        for root in instances {
                            let id = if location.path.is_empty() { root }
                                else { crate::elements::nested_element_id(root, &location.path) };
                            if content.changed() {
                                content.apply(code, id)?;
                                layout_hooks = None;
                            }
                            if !changes.is_empty() {
                                let hook = match &layout_hooks {
                                    Some(hooks) => hooks.hook(id)?,
                                    None => crate::authored_geometry::hook(&code.html, id)?,
                                };
                                if hook == crate::authored_geometry::Hook::Author {
                                    crate::page_code::patch_inspector_css(&mut code.css, id, changes.clone());
                                    let (folded, count) = crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
                                    if count > 0 {
                                        code.css = folded;
                                    }
                                }
                            }
                        }
                    }
                    if content.changed() {
                        hook_indices.clear();
                    }
                }
                continue;
            }
            let layout = self.page_mut(page_id)?.size_mut(size).expect("validated layout");
            let layout_width = f64::from(layout.width);
            let (roots, source) = layout.legacy_parts_mut()?;
            let target = find_element_mut(roots, patch.id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            let id = patch.id;
            let mut patch = patch;
            if let Some(locked) = patch.locked
                && let Some(code) = source.as_mut()
                && crate::authored_geometry::hook(&code.html, id)?
                    == crate::authored_geometry::Hook::Author
            {
                let mut document = crate::DocTransaction::begin(code);
                document.set_layer_lock(id, locked)?;
                let committed = document.commit(code)?;
                target.locked = committed
                    .layer_index()?
                    .get(id)
                    .and_then(|entry| entry.editor_locked)
                    .ok_or_else(|| Error("The authored layer lock did not survive the document edit.".into()))?;
                *code = committed;
                patch.locked = None;
                hook_indices.remove(&size);
            }
            let before = target.rect;
            let content = AuthoredContent::for_patch(target, &patch, image_path);
            let authored_style = if (patch.style.is_some() || patch.layout.is_some()
                || patch.rotation.is_some() || patch.visible.is_some())
                && let Some(code) = source.as_ref().filter(|code| !code.html.trim().is_empty())
            {
                let hooks = hook_indices
                    .entry(size)
                    .or_insert_with(|| crate::authored_geometry::HtmlHookIndex::parse(&code.html));
                if hooks.hook(id)? == crate::authored_geometry::Hook::Author {
                    Some((crate::web_codegen::sidebar_style(target), target.rotation, target.style.flip_x, target.style.flip_y))
                } else {
                    None
                }
            } else {
                None
            };
            let has_explicit_rect = patch.rect.is_some();
            let old_text = (target.kind == ElementKind::Text).then(|| target.text.clone());
            let old_text_style = (target.kind == ElementKind::Text).then(|| target.style.text_style.clone());
            patch.apply(target)?;
            if target.kind == ElementKind::Text
                && !has_explicit_rect
                && (old_text.as_deref() != Some(target.text.as_str())
                    || old_text_style.as_ref() != Some(&target.style.text_style))
            {
                let available_width = (layout_width - target.rect.x).max(0.0);
                crate::text_layout::refit_text_element_rect(target, available_width);
            }
            if let Some(code) = source.as_mut().filter(|code| !code.html.trim().is_empty()) {
                let mut document = crate::DocTransaction::begin(code);
                document.place(id, before, target.rect, layout_width)?;
                *code = document.commit(code)?;
                if content.changed() {
                    content.apply(code, id)?;
                    hook_indices.remove(&size);
                }
                if let Some((old, rotation, flip_x, flip_y)) = authored_style {
                    let changes = inspector_changes(old, crate::web_codegen::sidebar_style(target));
                    crate::page_code::patch_inspector_css(&mut code.css, id, changes);
                    let (folded, count) = crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
                    if count > 0 {
                        code.css = folded;
                    }
                    if target.rotation != rotation || target.style.flip_x != flip_x || target.style.flip_y != flip_y {
                        target.style.artwork_transform.get_or_insert(crate::ArtworkTransform::IDENTITY);
                    }
                }
            }
        }
        let mut refitted_group = false;
        if let Ok(page) = self.page_mut(page_id) {
            for size in &targets {
                if let Some(layout) = page.size_mut(*size)
                    && let Some(roots)=layout.legacy_model_mut()
                    && refit_auto_groups(roots)
                {
                    refitted_group = true;
                }
            }
        }
        Ok((!touched_linked && !added_picture && !refitted_group)
            .then_some(single_size)
            .flatten())
    }

    pub(crate) fn set_document_component_overrides(
        &mut self, page: Uuid, size: Uuid, id: Uuid, overrides: crate::ComponentOverrides,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size).ok_or_else(|| Error("This document no longer exists.".into()))?;
        let old_code = layout.code().ok_or_else(|| Error("This layout has no source.".into()))?.clone();
        let layers = old_code.layer_index()?;
        ensure(!layers.locked_by_ancestry(id), "Unlock this layer before changing its component overrides.")?;
        let index = crate::DocumentComponentIndex::from_code(self, &old_code)?;
        let binding = index.instance(id).ok_or_else(|| Error("Only a component instance has overrides.".into()))?;
        let definition = self.linked.get(&binding.definition)
            .ok_or_else(|| Error("The shared component definition no longer exists.".into()))?;
        let mut view = crate::document_layers::editor_document_layer(self, layout, id)?;
        view.meta.component_overrides = binding.overrides.clone();
        let before = crate::elements::resolved_instance(&view, definition);
        view.meta.component_overrides = overrides.clone();
        let after = crate::elements::resolved_instance(&view, definition);
        for (subject, slot_binding) in index.subjects(id) {
            let resolve_node = |root: &Element| -> Result<Element> {
                let mut element = root;
                for &at in &slot_binding.path {
                    element = element.children.get(at)
                        .ok_or_else(|| Error("A component slot changed before the override was applied.".into()))?;
                }
                Ok(element.clone())
            };
            let old = resolve_node(&before)?;
            let new = resolve_node(&after)?;
            let override_entry_changed = match slot_binding.slot {
                Some(slot_id) => binding.overrides.children.get(&slot_id) != overrides.children.get(&slot_id),
                None => {
                    binding.overrides.text != overrides.text
                        || binding.overrides.fill != overrides.fill
                        || binding.overrides.text_color != overrides.text_color
                        || binding.overrides.stroke_color != overrides.stroke_color
                        || binding.overrides.link != overrides.link
                        || binding.overrides.image != overrides.image
                        || binding.overrides.visible != overrides.visible
                }
            };
            let node_changed = old.text != new.text
                || old.url != new.url
                || old.image != new.image
                || old.visible != new.visible
                || !inspector_style_diff(&old, &new).is_empty()
                || (overrides.is_empty() && old.style.fill != new.style.fill);
            if (override_entry_changed || node_changed) && layers.locked_by_ancestry(subject) {
                return Err(Error(
                    "Unlock every locked layer inside this component before changing or resetting its overrides."
                        .into(),
                ));
            }
        }
        let mut transaction = crate::DocTransaction::begin(&old_code);
        transaction.edit_code(|code| {
            for (subject, binding) in index.subjects(id) {
                let node = |root: &Element| -> Result<Element> {
                    let mut element = root;
                    for &at in &binding.path {
                        element = element.children.get(at)
                            .ok_or_else(|| Error("A component slot changed before the override was applied.".into()))?;
                    }
                    Ok(element.clone())
                };
                let old = node(&before)?;
                let new = node(&after)?;
                let patch = ElementPatch {
                    id: subject,
                    text: (old.text != new.text).then(|| new.text.clone()),
                    url: (old.url != new.url).then(|| new.url.clone()),
                    image: (old.image != new.image).then_some(new.image),
                    ..Default::default()
                };
                let image_path = new.image.map(|picture| crate::export::picture_export_path_for_mime(
                    picture, self.picture_mime(picture).as_deref(),
                ));
                AuthoredContent::for_patch(&old, &patch, image_path)
                    .with_document_role(&old_code,subject).apply(code, subject)?;
                let mut css = inspector_style_diff(&old, &new);
                if overrides.is_empty() && old.style.fill != new.style.fill && !css.contains_key("background-image") {
                    css.insert("background-image".into(), None);
                }
                if old.visible != new.visible {
                    css.remove("visibility");
                    code.html = crate::code_index::with_editor_visibility(&code.html, subject, new.visible)?;
                }
                crate::page_code::patch_inspector_code(code, subject, css);
            }
            let data = (!overrides.is_empty()).then(|| serde_json::to_string(&overrides))
                .transpose().map_err(|_| Error("The component overrides could not be encoded.".into()))?;
            code.html = crate::code_index::patch_layer_attributes(
                &code.html, id, &[(crate::DOCUMENT_COMPONENT_OVERRIDE_ATTR, data.as_deref())],
            )?;
            crate::DocumentComponentIndex::from_code(self, &code.clone().into())?;
            Ok(())
        })?;
        self.commit_layout_document(page, size, &old_code, transaction)
    }

    fn document_shared_binding(
        &mut self, page: Uuid, size: Uuid, id: Uuid,
    ) -> Result<Option<(Uuid, crate::DocumentComponentBinding)>> {
        let index = crate::DocumentComponentIndex::for_layout(self, page, size)?;
        let Some(binding) = index.binding(id).cloned() else { return Ok(None) };
        let definition = index.instance(binding.instance)
            .ok_or_else(|| Error("This component instance no longer exists.".into()))?.definition;
        let legacy_owners: Vec<_> = self.pages.iter().flat_map(|page|
            page.sizes.iter().filter(|layout| crate::elements::tree_has_link(&layout.elements(), definition))
                .map(|layout|(page.id,layout.id))
        ).collect();
        if !legacy_owners.is_empty() {
            *self = crate::prepare_document_layouts(self,&legacy_owners).map_err(|error| Error(format!(
                "The shared edit cannot preserve all of its old instances. {error}"
            )))?;
        }
        Ok(Some((definition, binding)))
    }

    fn document_master_subject(&self, definition: Uuid, slot: Option<Uuid>) -> Result<&Element> {
        let master = &self.linked.get(&definition).ok_or_else(|| Error("The component definition no longer exists.".into()))?.master;
        if let Some(slot) = slot {
            find_element(&master.children, slot).ok_or_else(|| Error("The component slot no longer exists.".into()))
        } else { Ok(master) }
    }

    fn refresh_linked_canonical_source(&mut self, definition: Uuid, preferred: Option<(Uuid, Uuid, Uuid)>) {
        let donor = preferred
            .filter(|&(p, s, id)| {
                self.page(p)
                    .ok()
                    .and_then(|pg| pg.size(s))
                    .and_then(|l| l.code())
                    .and_then(|c| crate::DocumentComponentIndex::from_code(self, c).ok())
                    .and_then(|idx| idx.instance(id).cloned())
                    .is_some_and(|inst| inst.definition == definition && inst.overrides.is_empty())
            })
            .or_else(|| {
                for pg in &self.pages {
                    for sz in &pg.sizes {
                        let Some(code) = sz.code() else { continue };
                        let Ok(idx) = crate::DocumentComponentIndex::from_code(self, code) else { continue };
                        if let Some(inst) = idx
                            .instances()
                            .find(|i| i.definition == definition && i.overrides.is_empty())
                        {
                            return Some((pg.id, sz.id, inst.id));
                        }
                    }
                }
                None
            });
        if let Some((p, s, id)) = donor
            && let Ok(Some(bundle)) = self.capture_authored_copy(&[(p, s, id)])
            && let Some(def) = self.linked.get_mut(&definition)
        {
            def.master.meta.component_source = Some(bundle);
        }
    }

    fn share_document_component_text(
        &mut self, page: Uuid, size: Uuid, id: Uuid, after: &str,
    ) -> Result<bool> {
        let Some((definition, binding)) = self.document_shared_binding(page, size, id)? else { return Ok(false) };
        let before = self.document_master_subject(definition, binding.slot)?.text.clone();
        let drafts = crate::draft_document_component_change(
            self, definition, binding.slot,
            crate::DocumentComponentSourceChange::Text { before: &before, after },
        )?;
        for draft in drafts {
            self.apply_document_draft(draft)?;
        }
        self.linked_node_mut(definition, &binding.path)?.text = after.to_owned();
        self.refresh_linked_canonical_source(definition, Some((page, size, binding.instance)));
        Ok(true)
    }


    fn share_document_component_colors(
        &mut self, page: Uuid, size: Uuid, id: Uuid, style: &mut crate::ElementStyle,
        geometry: Option<&crate::BrowserLayerContainers>,
    ) -> Result<()> {
        use crate::DocumentComponentSourceChange;
        let layer = |project: &Project| {
            let layout = project.page(page)?.size(size)
                .ok_or_else(|| Error("This layout no longer exists.".into()))?;
            let mut current = crate::document_layers::editor_document_layer(project, layout, id)?;
            if let Some(geometry) = geometry
                && let Some(code) = layout.code().filter(|code| code.has_container_queries())
            {
                current.style = crate::CascadeLens::for_project(project, code, f64::from(layout.width))
                    .with_container_geometry(geometry).element_style(id, &current.style);
            }
            Ok::<_, Error>(current)
        };
        if self.linked.is_empty() { return Ok(()); }
        let current = layer(self)?;
        let text = style.references.text_colour != current.style.references.text_colour
            || style.text_style.color != current.style.text_style.color;
        let fill = style.references.fill != current.style.references.fill || style.fill != current.style.fill;
        if !fill && !text { return Ok(()); }
        let Some((definition, binding)) = self.document_shared_binding(page, size, id)? else { return Ok(()) };
        let master = self.document_master_subject(definition, binding.slot)?.clone();
        let css_value = |reference: Option<Uuid>, literal: Option<&str>| {
            reference.map(|id| format!("var(--colour-{id})")).or_else(|| literal.map(str::to_owned))
        };
        if text {
            let before = css_value(master.style.references.text_colour, Some(&master.style.text_style.color));
            let after = css_value(style.references.text_colour, Some(&style.text_style.color))
                .expect("text always has a colour");
            for draft in crate::draft_document_component_change(self, definition, binding.slot,
                DocumentComponentSourceChange::TextColor { before: before.as_deref(), after: &after })? {
                self.apply_document_draft(draft)?;
            }
            let shared = &mut self.linked_node_mut(definition, &binding.path)?.style;
            shared.text_style.color = style.text_style.color.clone();
            shared.references.text_colour = style.references.text_colour;
        }
        if fill {
            let before = css_value(master.style.references.fill, master.style.fill.as_deref());
            let after = css_value(style.references.fill, style.fill.as_deref());
            for draft in crate::draft_document_component_change(self, definition, binding.slot,
                DocumentComponentSourceChange::FillColor { before: before.as_deref(), after: after.as_deref().unwrap_or("transparent") })? {
                self.apply_document_draft(draft)?;
            }
            let shared = &mut self.linked_node_mut(definition, &binding.path)?.style;
            shared.fill = style.fill.clone();
            shared.references.fill = style.references.fill;
        }
        self.refresh_linked_canonical_source(definition, Some((page, size, binding.instance)));
        let current = layer(self)?;
        if text {
            style.text_style.color = current.style.text_style.color;
            style.references.text_colour = current.style.references.text_colour;
        }
        if fill {
            style.fill = current.style.fill;
            style.references.fill = current.style.references.fill;
        }
        Ok(())
    }

    fn apply_dormant_layer_patch(&mut self, page: Uuid, size: Uuid, patch: ElementPatch) -> Result<()> {
        let layout = self.page(page)?.size(size).ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let base = layout.document_source().ok_or_else(|| Error("This layout has no document.".into()))?.clone();
        let id = patch.id;
        let mut layers = base.dormant_layers().clone();
        let source = layers.get_mut(&id)
            .ok_or_else(|| Error("Show the recovered parent layer before editing its children.".into()))?;
        let fragment = crate::LayerIndex::parse(&source.html)?;
        let live = base.layer_index()?;
        ensure(!source.parent.is_some_and(|parent| live.locked_by_ancestry(parent)),
            "Unlock the original container before changing this recovered layer.")?;
        ensure(!fragment.locked_by_ancestry(id) || patch.locked == Some(false),
            "Unlock this layer before changing it.")?;
        ensure(patch == ElementPatch {
            id, size_id: patch.size_id, visible: patch.visible, name: patch.name.clone(), locked: patch.locked,
            ..Default::default()
        }, "Show this recovered layer before editing its artwork.")?;
        let mut attrs = Vec::new();
        if let Some(name) = &patch.name { attrs.push(("data-d-name", name.as_deref())); }
        if let Some(locked) = patch.locked { attrs.push(("data-d-locked", Some(if locked { "true" } else { "false" }))); }
        if patch.visible == Some(true) {
            attrs.extend([("hidden", None), ("data-d-visible", None)]);
        }
        if !attrs.is_empty() {
            source.html = crate::code_index::patch_layer_attributes(&source.html, id, &attrs)?;
        }
        let mut tx = crate::DocTransaction::begin(&base);
        if patch.visible == Some(true) {
            let source = layers.remove(&id).expect("validated dormant root");
            let dom = dom_query::Document::from(base.html.as_str());
            ensure(source.parent.is_some() || dom.select("main").nodes().len() <= 1,
                "This document has more than one main region. The recovered layer is still hidden.")?;
            ensure(collect_all_html_ids(&source.html).is_disjoint(&collect_all_html_ids(&base.html)),
                "Showing this recovered layer would reuse an existing HTML ID. Rename it in Code first.")?;
            let width = f64::from(layout.width);
            let active_ids = base.layer_index()?.document_order().iter().copied().collect();
            tx.replace_dormant_layers(layers)?;
            tx.edit_code(|code| {
                let restore = source.html.trim();
                if let Some(parent) = source.parent {
                    let entry = live.get(parent).ok_or_else(|| Error("The original container no longer exists.".into()))?;
                    let earlier_hidden = base.dormant_layers().values().filter(|other| {
                        other.parent == source.parent && other.order < source.order
                    }).count();
                    let before = entry.children.get(source.order.saturating_sub(earlier_hidden)).and_then(|&next| {
                        let parsed = dom.select(&format!(r#"[data-d="{next}"],[data-desegnos-id="{next}"]"#));
                        let next_node = parsed.nodes().first()?;
                        let physical = next_node.parent()?;
                        (crate::layer_index::layer_hook(&physical).ok().flatten() == Some(parent)).then_some(next)
                    });
                    if let Some(next) = before {
                        let nodes = crate::focused_page_html(&code.html, &[next]);
                        let [node] = nodes.as_slice() else {
                            return Err(Error("A sibling changed before the recovered layer could be shown.".into()));
                        };
                        let at = node.element.as_ptr() as usize - code.html.as_ptr() as usize;
                        code.html.insert_str(at, restore);
                    } else {
                        insert_pasted_html_snippet(&mut code.html, restore, None, Some(parent));
                    }
                } else {
                    insert_pasted_html_snippet(&mut code.html, restore, None, None);
                }
                append_css_block(&mut code.css, &source.css);
                let after = crate::LayerIndex::parse(&code.html)?;
                ensure(after.get(id).is_some_and(|layer| layer.parent == source.parent && !layer.html_hidden),
                    "This artwork cannot be restored in its original document container.")?;
                ensure_recovery_stationary(&base, code, width, active_ids)
                    .map_err(|cause| Error(format!("The recovered layer is still hidden. {cause}")))
            })?;
        } else {
            tx.replace_dormant_layers(layers)?;
        }
        self.commit_layout_document(page, size, &base, tx)
    }

    fn apply_document_layer_patch(
        &mut self, page: Uuid, size: Uuid, mut patch: ElementPatch, image_path: Option<String>,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let document = layout.document_source().ok_or_else(|| Error("This layout has no document.".into()))?;
        if document.has_dormant_hook(patch.id) {
            return self.apply_dormant_layer_patch(page, size, patch);
        }
        let layers = document.layer_index()?;
        let owner = layers.get(patch.id).ok_or_else(|| Error("This document layer no longer exists.".into()))?;
        if owner.virtual_group {
            ensure(owner.editor_locked != Some(true) || patch.locked == Some(false),
                "Unlock this layer before changing it.")?;
            ensure(layers.editor_parent(patch.id).is_none_or(|parent| !layers.locked_by_ancestry(parent)),
                "Unlock the layer's parent before changing it.")?;
            ensure(
                patch.rect.is_none()
                    && patch.rotation.is_none()
                    && patch.style.is_none()
                    && patch.text.is_none()
                    && patch.url.is_none()
                    && patch.path.is_none()
                    && patch.source.is_none()
                    && patch.language.is_none()
                    && patch.image.is_none()
                    && patch.layout.is_none(),
                "Edit a group's layers individually or convert it to a Stack to style the group container.",
            )?;
            let id = patch.id;
            let mut before = crate::document_layers::editor_document_layer(self, layout, id)?;
            let rename = patch.name.is_some();
            let lock = patch.locked.is_some();
            let visibility = patch.visible.is_some();
            let ratio_lock = patch.aspect_ratio_locked;
            let update_image_note = patch.image_source.is_some();
            patch.apply(&mut before)?;
            let source = layout.code().expect("document layout").clone();
            if rename || lock || visibility || ratio_lock.is_some() {
                let mut metadata = source.private_layer_metadata().clone();
                let properties = metadata.entry(id).or_default();
                if properties.kind.is_none() {
                    properties.kind = Some("group".into());
                }
                if rename {
                    properties.label = Some(before.name.unwrap_or_default());
                }
                if lock {
                    properties.locked = Some(before.locked);
                }
                if visibility {
                    properties.visible = Some(before.visible);
                    properties.logical_hidden = Some(!before.visible);
                }
                if let Some(locked) = ratio_lock {
                    properties.aspect_ratio_locked = locked.then_some(true);
                }
                let mut transaction = crate::DocTransaction::begin(&source);
                transaction.replace_private_layer_metadata(metadata)?;
                self.commit_layout_document(page, size, &source, transaction)?;
            }
            if update_image_note {
                self.document_layer_notes.entry(size).or_default().entry(id).or_default()
                    .image_source = before.meta.image_source;
            }
            return Ok(());
        }
        let _owner_ui_icon = owner.ui_icon;
        let managed_embed = owner.embed_page.is_some();
        let isolated_name = owner.isolated_name;
        let private = document.private_layer_metadata().get(&patch.id);
        let private_name = private.is_some_and(|properties| properties.label.is_some());
        let private_lock = private.is_some_and(|properties| properties.locked.is_some());
        let private_visibility = private.is_some_and(|properties| properties.visible.is_some());
        let isolated_lock = owner.isolated_lock;
        ensure(owner.editor_locked != Some(true) || patch.locked == Some(false),
            "Unlock this layer before changing it.")?;
        ensure(layers.editor_parent(patch.id).is_none_or(|parent| !layers.locked_by_ancestry(parent)),
            "Unlock the layer's parent before changing it.")?;
        if let Some(text) = patch.text.clone()
            && self.share_document_component_text(page, size, patch.id, &text)?
        {
            patch.text = None;
        }
        if let Some(style) = &mut patch.style {
            self.share_document_component_colors(page, size, patch.id, style, patch.document_style_containers.as_ref())?;
        }
        let layout = self.page(page)?.size(size).expect("validated layout");
        let layout_width = f64::from(layout.width);
        let id = patch.id;
        let placement = patch.rect.take().map(|after| {
            let before = patch.document_before.take().ok_or_else(||
                Error("Use measured canvas geometry to move or resize this layer.".into()))?;
            Ok::<_, Error>(crate::DocumentPlacement { id, before, after })
        }).transpose()?;
        ensure(
            patch.path.is_none(),
            "This layer property must be edited through its document source.",
        )?;
        let mut before = crate::document_layers::editor_document_layer(self, layout, id)?;
        let document_icon = owner.ui_icon || before.meta.document_icon;
        let style_geometry = patch.document_style_containers.take();
        if let Some(geometry) = style_geometry.as_ref() {
            let source = layout.code().filter(|code| code.has_container_queries())
                .ok_or_else(|| Error("The inspector's container geometry is no longer applicable.".into()))?;
            ensure(patch.style.is_some()
                && std::iter::once(geometry.outer.as_slice())
                    .chain(geometry.child.as_deref())
                    .all(|containers| containers.len() <= 64 && containers.iter()
                        .all(|container| container.width.is_finite() && container.width >= 0.)),
                "Invalid inspected container geometry.")?;
            let underlying=crate::document_box_stroke_base(source,id);
            let vector=document_icon||matches!(before.kind,ElementKind::Path{..}|ElementKind::Line);
            let stroke=before.style.stroke.clone();let pin=before.style.references.stroke;
            let fill=before.style.fill.clone();let fill_pin=before.style.references.fill;
            before.style = crate::CascadeLens::for_project(self, underlying.as_ref().unwrap_or(source), layout_width)
                .with_container_geometry(geometry).element_style(id, &before.style);
            if vector{before.style.stroke=stroke;before.style.references.stroke=pin;}
            if document_icon{before.style.fill=fill;before.style.references.fill=fill_pin;}
        }
        if matches!(before.kind, ElementKind::Embed)
            && let Some(address) = patch.url.as_ref().and_then(|value| value.as_deref())
        {
            crate::elements::validate_embed_url(address)?;
        }
        let mut content = AuthoredContent::for_patch(&before, &patch, image_path)
            .with_document_role(layout.document_source().expect("document layout"),id);
        let wrote_multiline_plain_text = content
            .text
            .as_deref()
            .is_some_and(|t| t.contains('\n'))
            && !matches!(
                before.kind,
                ElementKind::Input { .. }
                    | ElementKind::Select { .. }
                    | ElementKind::Textarea
                    | ElementKind::Code { .. }
            );
        let embed_address = if managed_embed { content.address.take() } else { None };
        let mut after = before.clone();
        let update_image_note = patch.image_source.is_some();
        let rename = patch.name.is_some();
        let lock = patch.locked.is_some();
        let visibility = patch.visible.is_some();
        let ratio_lock = patch.aspect_ratio_locked;
        let rotation = patch.rotation;
        let edits_snippet = patch.source.is_some() || patch.language.is_some();
        patch.apply(&mut after)?;
        let mut css = inspector_style_diff(&before, &after);
        if visibility {
            css.remove("visibility");
            css.remove("display");
            css.remove("--desegnos-initial-display");
        }
        if let Some(rotation) = rotation {
            let code = layout.code().expect("document layout");
            let lens = crate::CascadeLens::for_project(self, code, layout_width);
            let rest_tf = lens.get(id, crate::CascadeState::Default, "transform");
            let rest_rot = lens.get(id, crate::CascadeState::Default, "rotate");
            let has_any_transform_rule = rest_tf.is_some()
                || crate::css_ast::has_state_dependent_property_for_element(
                    &code.html,
                    &code.css,
                    id,
                    "transform",
                    layout_width,
                );
            let rewritten_tf = match rest_tf {
                Some(ref decl) => rewrite_rest_transform_rotation(
                    &decl.raw_value,
                    &decl.resolved_value,
                    rotation,
                    has_any_transform_rule,
                )?,
                None => None,
            };
            let next_tf = rewritten_tf.or_else(|| {
                has_any_transform_rule.then(|| {
                    if rotation.abs() > 1e-6 {
                        format!("rotate({rotation}deg)")
                    } else {
                        "none".into()
                    }
                })
            });
            if let Some(next_tf) = next_tf {
                css.insert("transform".into(), Some(next_tf));
                if rest_rot.is_some() {
                    css.insert("rotate".into(), Some("0deg".into()));
                } else {
                    css.insert("rotate".into(), None);
                }
            } else {
                css.insert("rotate".into(), Some(format!("{rotation}deg")));
            }
        }
        if (after.style.flip_x, after.style.flip_y) != (before.style.flip_x, before.style.flip_y) {
            css.insert("scale".into(), Some(format!("{} {}",
                if after.style.flip_x { -1 } else { 1 },
                if after.style.flip_y { -1 } else { 1 },
            )));
        }
        let vector = document_icon||matches!(after.kind, ElementKind::Path { .. } | ElementKind::Line);
        let fill_changed = vector && (after.style.fill != before.style.fill
            || after.style.references.fill != before.style.references.fill);
        let stroke_changed = vector && (after.style.stroke.color != before.style.stroke.color
            || after.style.references.stroke != before.style.references.stroke);
        let stroke_width_changed = vector && after.style.stroke.width != before.style.stroke.width;
        let stroke_style_changed = vector && after.style.stroke.style != before.style.stroke.style;
        if document_icon {
            ensure(!stroke_style_changed&&after.style.stroke.sides==before.style.stroke.sides,
                "UI icons use their SVG outline. Edit SVG line style or individual shapes in Code.")?;
        }
        let box_align=crate::document_vector::box_stroke_alignment(layout.code().expect("document layout"),id);
        if vector {
            for name in ["background", "background-color", "border", "border-color", "border-top",
                "border-bottom", "border-left", "border-right"] {
                css.remove(name);
            }
        }
        let clip_changed = after.style.clip_path != before.style.clip_path;
        let tint_effect = before.style.color_filter.is_some_and(|filter| matches!(filter.kind, crate::ColorFilterKind::Tint(_)))
            || after.style.color_filter.is_some_and(|filter| matches!(filter.kind, crate::ColorFilterKind::Tint(_)));
        let source = layout.code().expect("document layout").clone();
        let blur_changed = before.style.layer_blur != after.style.layer_blur;
        let update_filter_chain = (blur_changed
            && !crate::page_code::is_wrapped_control_html(&source.html, id))
            || (tint_effect && (blur_changed || before.style.color_filter != after.style.color_filter
                || before.style.references.tint != after.style.references.tint));
        let mut transaction = crate::DocTransaction::begin(&source);
        if let Some(placement) = placement {
            transaction.place_document_layers(vec![placement], layout_width)?;
        }
        transaction.edit_code(|code| {
            if box_align.is_some(){*code=crate::document_vector::restore_box_stroke_base(code,id)?;}
            content.apply(code, id)?;
            if let Some(address) = &embed_address {
                ensure(crate::web_codegen::contains_managed_embed_guard(&code.html, page),
                    "Edit this iframe's custom embed behavior in Code.")?;
                let embedded = if let Some(address) = address {
                    if address.starts_with('/') {
                        let target = self.pages.iter().find(|target| target.path == *address)
                            .ok_or_else(|| Error("Choose an existing project page.".into()))?;
                        ensure(target.id != page, "A page cannot embed itself.")?;
                        let pages: Vec<_> = std::iter::once(page).chain(self.pages.iter()
                            .filter(|entry| entry.id != page && entry.included && entry.output.needs_ai())
                            .map(|entry| entry.id)).collect();
                        let plan = crate::export::plan_canvas_export(self,&pages,Uuid::new_v4())?;
                        let filename = plan.pages.iter().find(|entry| entry.page_id == target.id)
                            .filter(|entry| !entry.file.is_empty()).map(|entry| entry.file.clone())
                            .ok_or_else(|| Error("Include the target page before embedding it.".into()))?;
                        Some((target.id.to_string(),filename))
                    } else { None }
                } else { None };
                let attrs = if let Some((target,filename)) = &embedded {
                    [("data-desegnos-embed-page",Some(target.as_str())),
                        ("data-desegnos-embed-src",Some(filename.as_str())),
                        ("src",None),("sandbox",Some("allow-scripts"))]
                } else {
                    [("data-desegnos-embed-page",None),("data-desegnos-embed-src",None),
                        ("src",address.as_deref()),("sandbox",Some(""))]
                };
                code.html = crate::code_index::patch_layer_attributes(&code.html,id,&attrs)?;
            }
            if edits_snippet
                && let ElementKind::Code { language, source } = &after.kind
            {
                code.html = crate::code_index::edit_document_code_snippet(&code.html,id,language,source)?;
            }
            let paint = |reference: Option<Uuid>, literal: &Option<String>| {
                reference.map(|id| format!("var(--colour-{id})")).or_else(|| literal.clone())
            };
            let update_paint=if document_icon{crate::update_document_icon_paint}else{crate::update_document_pen_paint};
            if fill_changed {
                let val = paint(after.style.references.fill, &after.style.fill);
                *code = update_paint(code, id, crate::DocumentPenPaintEdit::Fill(val.as_deref()))?;
            }
            if stroke_changed {
                let val = paint(after.style.references.stroke, &after.style.stroke.color);
                *code = update_paint(code, id, crate::DocumentPenPaintEdit::Stroke(val.as_deref()))?;
            }
            if stroke_width_changed {
                *code = update_paint(code, id, crate::DocumentPenPaintEdit::StrokeWidth(after.style.stroke.width))?;
                if !document_icon{*code=crate::document_vector::refresh_vector_stroke_width(code,id)?;}
            }
            if stroke_style_changed{
                *code=crate::set_document_stroke(code,id,layout_width,after.rect,crate::DocumentStrokeEdit::LineStyle(after.style.stroke.style.as_str()))?;
            }
            if clip_changed {
                *code = crate::set_document_clip(code, id, after.style.clip_path.as_ref())?;
            }
            let mut attrs = Vec::new();
            if rename && !private_name {
                if isolated_name {
                    attrs.push((crate::layer_index::ISOLATED_EDITOR_LABEL,Some(after.name.as_deref().unwrap_or(""))));
                } else { attrs.push(("data-d-name",after.name.as_deref())); }
            }
            if lock && !private_lock {
                let key=if isolated_lock {crate::layer_index::ISOLATED_EDITOR_LOCK} else {"data-d-locked"};
                attrs.push((key,Some(if after.locked {"true"} else {"false"})));
            }
            if visibility {
                code.html = if private_visibility {
                    crate::code_index::with_private_editor_visibility(&code.html,id,after.visible)?
                } else if source.logical_groups().contains_key(&id) {
                    crate::code_index::with_logical_group_visibility(&code.html, id, after.visible)?
                } else {
                    crate::code_index::with_editor_visibility(&code.html, id, after.visible)?
                };
                const DISPLAY_TOKEN: &str = "--desegnos-initial-display";
                if after.visible && (code.html.contains(DISPLAY_TOKEN) || code.css.contains(DISPLAY_TOKEN))
                    && crate::resolve_element_css_property_for_width(
                        &code.html, &code.css, id, DISPLAY_TOKEN, layout_width,
                    ).is_some()
                {
                    css.insert(DISPLAY_TOKEN.into(),
                        crate::web_codegen::sidebar_style(&after).get(DISPLAY_TOKEN).cloned());
                }
            }
            if !attrs.is_empty() {
                code.html = crate::code_index::patch_layer_attributes(&code.html, id, &attrs)?;
            }
            if update_filter_chain {
                css.remove("filter");
                crate::document_effects::patch_document_filter_with_geometry(self, code, &before, &after, layout_width,style_geometry.as_ref())?;
            }
            if before.style.backdrop_blur != after.style.backdrop_blur {
                let shared_now = crate::SharedPageCode::new(code.clone());
                let mut chain = crate::document_effects::CssFilterChain::parse_for_project(
                    Some(self),
                    &shared_now,
                    id,
                    layout_width,
                    "backdrop-filter",
                    Some("-webkit-backdrop-filter"),
                    style_geometry.as_ref(),
                )?;
                chain.set_blur_px(
                    after.style.backdrop_blur,
                    crate::document_effects::VarFilterPolicy::PreserveTokenOrRefuse,
                )?;
                let composed = chain.to_css();
                css.insert("backdrop-filter".into(), Some(composed.clone()));
                css.insert("-webkit-backdrop-filter".into(), Some(composed));
            }
            if before.style.padding != after.style.padding
                && let (Some(bp), Some(ap)) = (before.style.padding, after.style.padding)
            {
                let side_diffs = [
                    ("padding-top", bp.top, ap.top),
                    ("padding-right", bp.right, ap.right),
                    ("padding-bottom", bp.bottom, ap.bottom),
                    ("padding-left", bp.left, ap.left),
                ];
                let changed_count = side_diffs
                    .iter()
                    .filter(|(_, b, a)| (*b - *a).abs() > 1e-6)
                    .count();
                if changed_count > 0 && changed_count < 4 {
                    css.remove("padding");
                    for (prop, b, a) in side_diffs {
                        if (b - a).abs() > 1e-6 {
                            let rounded = (a * 100.0).round() / 100.0;
                            let val = if (rounded - rounded.round()).abs() < 1e-6 {
                                format!("{}px", rounded.round() as i64)
                            } else {
                                format!("{rounded}px")
                            };
                            css.insert(prop.into(), Some(val));
                        } else {
                            css.remove(prop);
                        }
                    }
                }
            }
            if after.style.stroke.sides.is_all()
                && let Some(Some(border_val)) = css.get("border").cloned()
            {
                for side_prop in ["border-top", "border-right", "border-bottom", "border-left"] {
                    if css.get(side_prop).is_some_and(|v| v.is_none() || v.as_deref() == Some("none")) {
                        css.insert(side_prop.into(), Some(border_val.clone()));
                    }
                }
            }
            let text_color_changed = before.style.text_style.color != after.style.text_style.color;
            let box_fill_changed = before.style.fill != after.style.fill
                || before.style.references.fill != after.style.references.fill;
            if text_color_changed || box_fill_changed {
                let shared_now = crate::SharedPageCode::new(code.clone());
                let lens = crate::CascadeLens::for_project(self, &shared_now, layout_width);
                let clip_decl = lens
                    .get(id, crate::CascadeState::Default, "background-clip")
                    .or_else(|| lens.get(id, crate::CascadeState::Default, "-webkit-background-clip"));
                let clip_layers: Vec<String> = clip_decl
                    .as_ref()
                    .map(|d| {
                        crate::css_ast::split_top_level_commas(&d.resolved_value)
                            .into_iter()
                            .map(|s| s.trim().to_ascii_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                let has_text_clip = clip_layers.iter().any(|c| c == "text");
                let transparent_fill = lens
                    .get(id, crate::CascadeState::Default, "-webkit-text-fill-color")
                    .is_some_and(|d| d.resolved_value.trim().eq_ignore_ascii_case("transparent"));
                let raw_img_decl = lens.get(id, crate::CascadeState::Default, "background-image");
                let raw_img = raw_img_decl
                    .as_ref()
                    .map(|d| d.raw_value.as_str())
                    .unwrap_or("");
                let resolved_img = raw_img_decl
                    .as_ref()
                    .map(|d| d.resolved_value.as_str())
                    .unwrap_or("");
                let split_non_empty = |val: &str| -> Vec<String> {
                    if val.trim().is_empty() || val.trim().eq_ignore_ascii_case("none") {
                        Vec::new()
                    } else {
                        crate::css_ast::split_top_level_commas(val)
                            .into_iter()
                            .map(|s| s.trim().to_owned())
                            .collect()
                    }
                };
                let raw_img_layers = split_non_empty(raw_img);
                let resolved_img_layers = split_non_empty(resolved_img);
                let whole_list_var_multi = raw_img_layers.len() != resolved_img_layers.len()
                    && resolved_img_layers.len() > 1
                    && has_text_clip;
                if whole_list_var_multi {
                    return Err(Error(
                        "This multi-layer background comes from a single CSS variable and cannot be partially edited here without breaking its token link. Edit it in Code."
                            .into(),
                    ));
                }
                let img_layers: Vec<String> =
                    if raw_img_layers.len() == resolved_img_layers.len() || resolved_img_layers.is_empty() {
                        raw_img_layers
                    } else {
                        resolved_img_layers
                    };
                let is_transparent_placeholder = |s: &str| {
                    let compact: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                    if compact.eq_ignore_ascii_case("linear-gradient(transparent,transparent)") {
                        return true;
                    }
                    crate::elements::CssGradient::parse(s).is_some_and(|g| {
                        !g.stops.is_empty()
                            && g.stops.iter().all(|st| {
                                let c = st.color.trim();
                                c.eq_ignore_ascii_case("transparent")
                                    || (c.starts_with('#') && c.len() == 9 && c.ends_with("00"))
                                    || c.eq_ignore_ascii_case("rgba(0,0,0,0)")
                                    || c.eq_ignore_ascii_case("rgba(0, 0, 0, 0)")
                            })
                    })
                };
                let has_visible_bg_color = lens
                    .get(id, crate::CascadeState::Default, "background-color")
                    .is_some_and(|d| {
                        let v = d.resolved_value.trim().to_ascii_lowercase();
                        !v.is_empty()
                            && v != "transparent"
                            && v != "rgba(0, 0, 0, 0)"
                            && v != "#0000"
                            && v != "#00000000"
                    })
                    || before.style.fill.as_deref().is_some_and(|f| {
                        !f.trim().is_empty()
                            && !f.eq_ignore_ascii_case("transparent")
                            && !f.to_ascii_lowercase().contains("gradient(")
                    });

                if text_color_changed {
                    let is_gradient_text_after = after
                        .style
                        .text_style
                        .color
                        .to_ascii_lowercase()
                        .contains("gradient(");

                    if !box_fill_changed {
                        css.remove("background");
                        css.remove("background-color");
                    }

                    if is_gradient_text_after {
                        css.remove("background");
                        let next_grad = after.style.text_style.color.trim().to_owned();
                        css.insert("-webkit-text-fill-color".into(), Some("transparent".into()));
                        css.insert("color".into(), Some("transparent".into()));
                        if has_text_clip && !img_layers.is_empty() {
                            let mut next_imgs = Vec::with_capacity(img_layers.len());
                            let mut next_clips = Vec::with_capacity(img_layers.len());
                            for (i, img) in img_layers.iter().enumerate() {
                                let clip_for_i = clip_layers
                                    .get(i % clip_layers.len())
                                    .map(String::as_str)
                                    .unwrap_or("border-box");
                                if clip_for_i == "text" {
                                    next_imgs.push(next_grad.clone());
                                    next_clips.push("text".to_owned());
                                } else {
                                    next_imgs.push(img.clone());
                                    next_clips.push(clip_for_i.to_owned());
                                }
                            }
                            let joined_clips = next_clips.join(", ");
                            css.insert("background-image".into(), Some(next_imgs.join(", ")));
                            css.insert("background-clip".into(), Some(joined_clips.clone()));
                            css.insert("-webkit-background-clip".into(), Some(joined_clips));
                        } else if !img_layers.is_empty() {
                            let box_count = img_layers.len();
                            let mut next_imgs = vec![next_grad];
                            next_imgs.extend(img_layers.iter().cloned());
                            let mut next_clips = vec!["text".to_owned()];
                            for i in 0..box_count {
                                let c = if clip_layers.is_empty() {
                                    "border-box".to_owned()
                                } else {
                                    clip_layers[i % clip_layers.len()].clone()
                                };
                                next_clips.push(c);
                            }
                            let joined_clips = next_clips.join(", ");
                            css.insert("background-image".into(), Some(next_imgs.join(", ")));
                            css.insert("background-clip".into(), Some(joined_clips.clone()));
                            css.insert("-webkit-background-clip".into(), Some(joined_clips));
                            for (prop, default_val) in [
                                ("background-size", "auto"),
                                ("background-position", "0% 0%"),
                                ("background-position-x", "0%"),
                                ("background-position-y", "0%"),
                                ("background-repeat", "repeat"),
                                ("background-origin", "padding-box"),
                                ("background-attachment", "scroll"),
                                ("background-blend-mode", "normal"),
                            ] {
                                if let Some(d) = lens.get(id, crate::CascadeState::Default, prop) {
                                    let parts = crate::css_ast::split_top_level_commas(&d.raw_value);
                                    if parts.len() > 1 {
                                        let mut padded = Vec::with_capacity(box_count + 1);
                                        padded.push(default_val.to_owned());
                                        for i in 0..box_count {
                                            padded.push(parts[i % parts.len()].trim().to_owned());
                                        }
                                        css.insert(prop.into(), Some(padded.join(", ")));
                                    }
                                }
                            }
                        } else if has_visible_bg_color {
                            css.insert(
                                "background-image".into(),
                                Some(format!("{next_grad}, linear-gradient(transparent, transparent)")),
                            );
                            css.insert("background-clip".into(), Some("text, border-box".into()));
                            css.insert("-webkit-background-clip".into(), Some("text, border-box".into()));
                        } else {
                            css.insert("background-image".into(), Some(next_grad));
                            css.insert("background-clip".into(), Some("text".into()));
                            css.insert("-webkit-background-clip".into(), Some("text".into()));
                        }
                    } else if has_text_clip || transparent_fill {
                        css.insert("-webkit-text-fill-color".into(), Some("currentcolor".into()));
                        if has_text_clip {
                            let mut kept_indices = Vec::new();
                            let mut kept_imgs = Vec::new();
                            let mut kept_clips = Vec::new();
                            for (i, img) in img_layers.iter().enumerate() {
                                let c = clip_layers
                                    .get(i % clip_layers.len())
                                    .map(String::as_str)
                                    .unwrap_or("border-box");
                                if c != "text" && !is_transparent_placeholder(img) {
                                    kept_indices.push(i);
                                    kept_imgs.push(img.clone());
                                    kept_clips.push(c.to_owned());
                                }
                            }
                            if !kept_imgs.is_empty() {
                                if kept_imgs
                                    .iter()
                                    .any(|img| crate::authored_geometry::has_css_var_function(img))
                                    && kept_imgs.len() != img_layers.len()
                                {
                                    if raw_img_decl.as_ref().is_some_and(|d| {
                                        crate::authored_geometry::has_css_var_function(&d.resolved_value)
                                    }) {
                                        return Err(Error(
                                            "This multi-layer gradient uses an unresolved CSS variable. Edit it in Code."
                                                .into(),
                                        ));
                                    }
                                }
                                let clips_str = kept_clips.join(", ");
                                css.insert("background-clip".into(), Some(clips_str.clone()));
                                css.insert("-webkit-background-clip".into(), Some(clips_str));
                                css.insert("background-image".into(), Some(kept_imgs.join(", ")));
                                for prop in [
                                    "background-size",
                                    "background-position",
                                    "background-position-x",
                                    "background-position-y",
                                    "background-repeat",
                                    "background-origin",
                                    "background-attachment",
                                    "background-blend-mode",
                                ] {
                                    if let Some(d) = lens.get(id, crate::CascadeState::Default, prop) {
                                        let parts =
                                            crate::css_ast::split_top_level_commas(&d.raw_value);
                                        if parts.len() > 1 {
                                            let reindexed: Vec<String> = kept_indices
                                                .iter()
                                                .map(|&idx| parts[idx % parts.len()].trim().to_owned())
                                                .collect();
                                            css.insert(prop.into(), Some(reindexed.join(", ")));
                                        }
                                    }
                                }
                            } else {
                                css.insert("background-clip".into(), Some("border-box".into()));
                                css.insert("-webkit-background-clip".into(), Some("border-box".into()));
                                if after.style.fill.is_none() || has_visible_bg_color {
                                    css.insert("background-image".into(), Some("none".into()));
                                }
                            }
                        }
                    }
                } else if box_fill_changed && has_text_clip && !img_layers.is_empty() {
                    css.remove("background");
                    let text_entries: Vec<(usize, String)> = img_layers
                        .iter()
                        .enumerate()
                        .filter_map(|(i, img)| {
                            let c = clip_layers
                                .get(i % clip_layers.len())
                                .map(String::as_str)
                                .unwrap_or("border-box");
                            (c == "text").then(|| (i, img.clone()))
                        })
                        .collect();
                    if !text_entries.is_empty() {
                        let next_fill = after
                            .style
                            .references
                            .fill
                            .map(|rid| format!("var(--colour-{rid})"))
                            .or_else(|| after.style.fill.clone());
                        match next_fill {
                            Some(val) if val.to_ascii_lowercase().contains("gradient(") => {
                                let mut next_imgs: Vec<String> =
                                    text_entries.iter().map(|(_, img)| img.clone()).collect();
                                let mut next_clips = vec!["text".to_owned(); text_entries.len()];
                                next_imgs.push(val);
                                next_clips.push("border-box".to_owned());
                                let clips_str = next_clips.join(", ");
                                css.insert("background-image".into(), Some(next_imgs.join(", ")));
                                css.insert("background-clip".into(), Some(clips_str.clone()));
                                css.insert("-webkit-background-clip".into(), Some(clips_str));
                                css.insert("background-color".into(), Some("transparent".into()));
                            }
                            Some(solid_val) => {
                                let mut next_imgs: Vec<String> =
                                    text_entries.iter().map(|(_, img)| img.clone()).collect();
                                let mut next_clips = vec!["text".to_owned(); text_entries.len()];
                                next_imgs.push("linear-gradient(transparent, transparent)".to_owned());
                                next_clips.push("border-box".to_owned());
                                let clips_str = next_clips.join(", ");
                                css.insert("background-image".into(), Some(next_imgs.join(", ")));
                                css.insert("background-clip".into(), Some(clips_str.clone()));
                                css.insert("-webkit-background-clip".into(), Some(clips_str));
                                css.insert("background-color".into(), Some(solid_val));
                            }
                            None => {
                                let next_imgs: Vec<String> =
                                    text_entries.iter().map(|(_, img)| img.clone()).collect();
                                let next_clips = vec!["text".to_owned(); text_entries.len()];
                                let clips_str = next_clips.join(", ");
                                css.insert("background-image".into(), Some(next_imgs.join(", ")));
                                css.insert("background-clip".into(), Some(clips_str.clone()));
                                css.insert("-webkit-background-clip".into(), Some(clips_str));
                                css.insert("background-color".into(), Some("transparent".into()));
                            }
                        }
                    }
                }
            }
            if let Some(Some(next_shadow_css)) = css.get("box-shadow").cloned()
                && next_shadow_css != "none"
            {
                let shared_now = crate::SharedPageCode::new(code.clone());
                let lens = crate::CascadeLens::for_project(self, &shared_now, layout_width);
                if let Some(raw_shadow_decl) =
                    lens.get(id, crate::CascadeState::Default, "box-shadow")
                    && crate::authored_geometry::has_css_var_function(&raw_shadow_decl.raw_value)
                {
                    let raw_parts = crate::css_ast::split_top_level_commas(&raw_shadow_decl.raw_value);
                    let next_parts = crate::css_ast::split_top_level_commas(&next_shadow_css);
                    let collect_shadows = |st: &crate::ElementStyle| -> Vec<crate::ElementShadow> {
                        let mut list = Vec::new();
                        if st.shadow.color.is_some() {
                            list.push(st.shadow.clone());
                        }
                        list.extend(st.shadows.iter().filter(|s| s.color.is_some()).cloned());
                        list
                    };
                    let before_list = collect_shadows(&before.style);
                    let after_list = collect_shadows(&after.style);
                    if raw_parts.len() == before_list.len()
                        && next_parts.len() == after_list.len()
                    {
                        let mut used = vec![false; before_list.len()];
                        let mut merged = Vec::with_capacity(after_list.len());
                        for (a_idx, after_sh) in after_list.iter().enumerate() {
                            let matched_before = if before_list.get(a_idx) == Some(after_sh)
                                && !used[a_idx]
                            {
                                Some(a_idx)
                            } else {
                                before_list
                                    .iter()
                                    .enumerate()
                                    .position(|(b_idx, b_sh)| !used[b_idx] && b_sh == after_sh)
                            };
                            if let Some(b_idx) = matched_before {
                                used[b_idx] = true;
                                merged.push(raw_parts[b_idx].trim().to_owned());
                            } else {
                                merged.push(next_parts[a_idx].trim().to_owned());
                            }
                        }
                        css.insert("box-shadow".into(), Some(merged.join(", ")));
                    }
                }
            }
            let replacing_parsed_gradient_with_solid = css.contains_key("background-color")
                && !css.contains_key("background-image")
                && css.get("background").is_none_or(Option::is_none)
                && before
                    .style
                    .fill
                    .as_deref()
                    .is_some_and(|f| {
                        crate::elements::CssGradient::parse(f).is_some()
                            && !crate::elements::is_css_dot_pattern(f)
                    })
                && after
                    .style
                    .fill
                    .as_deref()
                    .is_none_or(|f| crate::elements::CssGradient::parse(f).is_none() && !crate::elements::is_css_dot_pattern(f));
            if replacing_parsed_gradient_with_solid {
                let shared_now = crate::SharedPageCode::new(code.clone());
                let lens = crate::CascadeLens::for_project(self, &shared_now, layout_width);
                let preserve_stack_or_pattern = lens
                    .get(id, crate::CascadeState::Default, "background-image")
                    .is_some_and(|d| {
                        d.raw_value.contains("--desegnos-fill-")
                            || crate::elements::is_css_dot_pattern(&d.raw_value)
                            || crate::elements::is_css_dot_pattern(&d.resolved_value)
                            || crate::css_ast::split_top_level_commas(&d.raw_value).len() > 1
                    });
                if !preserve_stack_or_pattern {
                    css.insert("background-image".into(), Some("none".into()));
                }
            }
            let preserves_newlines_via_br = wrote_multiline_plain_text && {
                let doc = dom_query::Document::from(code.html.as_str());
                let sel = doc.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
                sel.nodes()
                    .first()
                    .is_some_and(|n| n.descendants_it().any(|d| d.node_name().as_deref() == Some("br")))
            };
            let ws_preserves_newlines = |val: &str| -> bool {
                matches!(
                    val.trim().to_ascii_lowercase().as_str(),
                    "pre" | "pre-wrap" | "pre-line" | "break-spaces"
                )
            };
            if wrote_multiline_plain_text && !preserves_newlines_via_br && !css.contains_key("white-space") {
                let shared_now = crate::SharedPageCode::new(code.clone());
                let lens = crate::CascadeLens::for_project(self, &shared_now, layout_width);
                let current_ws_preserves = lens
                    .get(id, crate::CascadeState::Default, "white-space")
                    .is_some_and(|d| ws_preserves_newlines(&d.resolved_value));
                if !current_ws_preserves {
                    css.insert("white-space".into(), Some("pre-line".into()));
                }
            }
            crate::CascadeWriter::apply_inspector_declarations_with_geometry(code, id, layout_width, css, style_geometry.as_ref())?;
            if wrote_multiline_plain_text && !preserves_newlines_via_br {
                let shared_after = crate::SharedPageCode::new(code.clone());
                let lens_after = crate::CascadeLens::for_project(self, &shared_after, layout_width);
                let verified_ws = lens_after
                    .get(id, crate::CascadeState::Default, "white-space")
                    .is_some_and(|d| ws_preserves_newlines(&d.resolved_value));
                ensure(
                    verified_ws,
                    "This layer's CSS locks white-space so multiline text would collapse. Edit white-space or insert <br> in Code.",
                )?;
            }
            if let Some(align)=box_align.as_deref(){*code=crate::document_vector::set_box_stroke_align(code,id,layout_width,align)?;}
            Ok(())
        })?;
        if rename && private_name || lock && private_lock || visibility && private_visibility || ratio_lock.is_some() {
            let mut metadata = source.private_layer_metadata().clone();
            if rename && private_name || lock && private_lock || visibility && private_visibility {
                let properties = metadata.get_mut(&id).expect("private layer metadata");
                if rename && private_name { properties.label = Some(after.name.unwrap_or_default()); }
                if lock && private_lock { properties.locked = Some(after.locked); }
                if visibility && private_visibility {
                    properties.visible = Some(after.visible);
                    if source.logical_groups().contains_key(&id) {
                        properties.logical_hidden = Some(!after.visible);
                    }
                }
            }
            if let Some(locked) = ratio_lock {
                if locked {
                    metadata.entry(id).or_default().aspect_ratio_locked = Some(true);
                } else if let Some(properties) = metadata.get_mut(&id) {
                    properties.aspect_ratio_locked = None;
                    if properties.is_empty() {
                        metadata.remove(&id);
                    }
                }
            }
            transaction.replace_private_layer_metadata(metadata)?;
        }
        self.commit_layout_document(page, size, &source, transaction)?;
        if update_image_note {
            self.document_layer_notes.entry(size).or_default().entry(id).or_default()
                .image_source = after.meta.image_source;
        }
        Ok(())
    }

    fn apply_linked_patch(
        &mut self,
        location: &LinkLocation,
        mut patch: ElementPatch,
        picture: Option<Uuid>,
    ) -> Result<()> {
        if let Some(picture) = picture {
            let node = self.definition_node(location)?;
            ensure(
                matches!(node.kind, ElementKind::Image),
                "Only an image element uses a picture.",
            )?;
            patch.image = Some(Some(picture));
        }
        if location.path.is_empty() {
            if let Some(name) = patch.name.take() {
                let name = name
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty());
                if let Some(name) = &name {
                    validate_text(name, "Layer name", MAX_ELEMENT_NAME_CHARS, false)?;
                }
                if let Some(element) = self.element_mut(location.instance) {
                    element.name = name;
                }
            }
            if let Some(name) = patch.linked_name.take().flatten() {
                self.rename_definition(location.definition, &name)?;
            }
            if let Some(rect) = patch.rect.take() {
                validate_element_rect(&rect)?;
                let definition = self
                    .linked
                    .get_mut(&location.definition)
                    .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
                definition.master.rect.width = rect.width;
                definition.master.rect.height = rect.height;
                let instance = self
                    .element_mut(location.instance)
                    .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                instance.rect.x = rect.x;
                instance.rect.y = rect.y;
            }
            if let Some(visible) = patch.visible.take()
                && let Some(element) = self.element_mut(location.instance)
            {
                element.visible = visible;
            }
            if let Some(locked) = patch.locked.take()
                && let Some(element) = self.element_mut(location.instance)
            {
                element.locked = locked;
            }
        }
        let node = self.linked_node_mut(location.definition, &location.path)?;
        patch.apply(node)?;
        Ok(())
    }

    fn linked_node(&self, definition: Uuid, path: &[usize]) -> Result<&Element> {
        let definition = self
            .linked
            .get(&definition)
            .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
        let mut node = &definition.master;
        for index in path {
            node = node
                .children
                .get(*index)
                .ok_or_else(|| Error("This linked layer no longer exists.".into()))?;
        }
        Ok(node)
    }

    fn linked_node_mut(&mut self, definition: Uuid, path: &[usize]) -> Result<&mut Element> {
        let definition = self
            .linked
            .get_mut(&definition)
            .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
        let mut node = &mut definition.master;
        for index in path {
            node = node
                .children
                .get_mut(*index)
                .ok_or_else(|| Error("This linked layer no longer exists.".into()))?;
        }
        Ok(node)
    }

    fn insert_definition(&mut self, name: String, content: &Element) -> Uuid {
        let id = Uuid::new_v4();
        self.linked.insert(
            id,
            LinkedDefinition {
                id,
                name,
                master: definition_master(content),
            },
        );
        id
    }

    fn link_element(&mut self, id: Uuid, definition: Uuid) {
        if let Some(element) = self.element_mut(id) {
            element.link = Some(definition);
            element.children.clear();
        }
    }

    pub fn resolve_layout_elements(&self, page_id: Uuid, size_id: Uuid) -> Result<Vec<Element>> {
        let page = self.page(page_id)?;
        ensure(
            page.size(size_id).is_some(),
            "This size is not part of the boundary.",
        )?;
        Ok(resolve_layout_elements(self, page, size_id))
    }

    fn definition_node(&self, location: &LinkLocation) -> Result<&Element> {
        self.linked_node(location.definition, &location.path)
    }

    fn promote_to_linked(&mut self, element_id: Uuid, name: String) -> Result<()> {
        let content = self
            .element(element_id)
            .map(|(_, element)| resolve_element(self, element))
            .ok_or_else(|| Error("This layer no longer exists.".into()))?;
        let definition = self.insert_definition(name, &content);
        self.link_element(element_id, definition);
        Ok(())
    }

    fn rename_definition(&mut self, definition: Uuid, name: &str) -> Result<()> {
        validate_text(name, "Linked element name", MAX_ELEMENT_NAME_CHARS, true)?;
        ensure(
            !self.linked.iter().any(|(other, item)| {
                *other != definition && item.name.eq_ignore_ascii_case(name.trim())
            }),
            "A linked element with this name already exists.",
        )?;
        let item = self
            .linked
            .get_mut(&definition)
            .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
        item.name = name.trim().into();
        Ok(())
    }

    fn unique_link_name(&self, base: Option<&str>) -> String {
        let taken = |name: &str| {
            self.linked
                .values()
                .any(|item| item.name.eq_ignore_ascii_case(name))
        };
        if let Some(base) = base.map(str::trim).filter(|base| !base.is_empty()) {
            let base: String = base.chars().take(MAX_ELEMENT_NAME_CHARS).collect();
            if !taken(&base) {
                return base;
            }
        }
        let mut number = 1;
        loop {
            let name = format!("Linked {number}");
            if !taken(&name) {
                return name;
            }
            number += 1;
        }
    }

    pub(crate) fn unlink_layout_layers(&mut self,page:Uuid,size:Uuid,ids:Vec<Uuid>)->Result<()>{
        ensure(!ids.is_empty(),"Select a linked layer to unlink.")?;
        let layout=self.page(page)?.size(size)
            .ok_or_else(||Error("The selected layout no longer exists.".into()))?;
        if let Some(base)=layout.document_source().cloned(){
            let layers=base.layer_index()?;
            let index=crate::DocumentComponentIndex::from_code(self,&base)?;
            let mut instances=BTreeSet::new();
            for id in ids{
                ensure(layers.get(id).is_some()||base.has_dormant_hook(id),
                    "This layer no longer exists in the selected layout.")?;
                ensure(!layers.locked_by_ancestry(id),"Unlock this layer before unlinking it.")?;
                if let Some(binding)=index.binding(id){
                    ensure(!layers.locked_by_ancestry(binding.instance),"Unlock this layer before unlinking it.")?;
                    instances.insert(binding.instance);
                }
            }
            ensure(!instances.is_empty(),"These layers are not linked.")?;
            let mut transaction=crate::DocTransaction::begin(&base);
            transaction.edit_code(|code|{
                for instance in instances{
                    code.html=crate::code_index::patch_layer_attributes(&code.html,instance,&[
                        (crate::DOCUMENT_COMPONENT_ATTR,None),
                        (crate::DOCUMENT_COMPONENT_OVERRIDE_ATTR,None),
                    ])?;
                    for (layer,binding) in index.subjects(instance){
                        if binding.slot.is_some(){
                            code.html=crate::code_index::patch_layer_attributes(&code.html,layer,&[
                                (crate::DOCUMENT_COMPONENT_SLOT_ATTR,None),
                            ])?;
                        }
                    }
                }
                Ok(())
            })?;
            return self.commit_layout_document(page,size,&base,transaction);
        }
        let mut instances=BTreeSet::new();
        for id in ids{
            if let Some(location)=crate::link_location_in_layout(self,page,size,id){
                instances.insert(location.instance);
            }else{
                ensure(find_element(layout.elements(),id).is_some(),"This layer no longer exists in the selected layout.")?;
            }
        }
        ensure(!instances.is_empty(),"These layers are not linked.")?;
        for instance in instances{
            let roots=self.page(page)?.size(size)
                .ok_or_else(||Error("The selected layout no longer exists.".into()))?.elements();
            let mut concrete=find_element(roots,instance).map(|element|resolve_element(self,element))
                .ok_or_else(||Error("This linked layer no longer exists.".into()))?;
            concrete.link=None;
            let roots=self.page_mut(page)?.size_mut(size)
                .and_then(|layout|layout.legacy_model_mut())
                .ok_or_else(||Error("The selected layout no longer exists.".into()))?;
            *find_element_mut(roots,instance)
                .ok_or_else(||Error("This linked layer no longer exists.".into()))?=concrete;
        }
        Ok(())
    }

    pub(crate) fn link_document_layer(
        &mut self, page: Uuid, size: Uuid, id: Uuid, rects: &BTreeMap<Uuid, Rect>,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("The selected layout no longer exists.".into()))?;
        ensure(Self::document_layout_has_layer(layout, id), "Choose a document layer to link.")?;
        let layout_width = f64::from(layout.width);
        let initial = layout.code().expect("document layout").clone();
        let initial_index = initial.layer_index()?;
        ensure(!initial_index.locked_by_ancestry(id), "Unlock this layer before linking it.")?;
        let was_virtual_group = initial_index.get(id).is_some_and(|entry| entry.virtual_group);
        if was_virtual_group {
            let physical_members: Vec<Uuid> = initial_index
                .logical_paint_roots(id)
                .into_iter()
                .filter(|pid| initial_index.get(*pid).is_some_and(|e| !e.virtual_group))
                .collect();
            ensure(!physical_members.is_empty(), "This group has no artwork to link.")?;
            let subtree = initial_index.editor_subtree(&[id])?;
            ensure(
                subtree.iter().all(|member| !initial_index.locked_by_ancestry(*member)),
                "Unlock every layer in this group before linking it.",
            )?;
            let components = crate::DocumentComponentIndex::from_code(self, &initial)?;
            ensure(
                subtree.iter().all(|member| {
                    components.binding(*member).is_none() && components.instance(*member).is_none()
                }),
                "Link an unlocked layer that does not already belong to a component.",
            )?;
            let mut member_rects = BTreeMap::new();
            for &member in &physical_members {
                let rect = *rects.get(&member)
                    .ok_or_else(|| Error("Measure every child before linking this artwork.".into()))?;
                validate_element_rect(&rect)?;
                member_rects.insert(member, rect);
            }
            let union = Rect {
                x: member_rects.values().map(|r| r.x).fold(f64::INFINITY, f64::min),
                y: member_rects.values().map(|r| r.y).fold(f64::INFINITY, f64::min),
                width: 0.,
                height: 0.,
            };
            let bounds = Rect {
                width: member_rects.values().map(|r| r.x + r.width).fold(f64::NEG_INFINITY, f64::max) - union.x,
                height: member_rects.values().map(|r| r.y + r.height).fold(f64::NEG_INFINITY, f64::max) - union.y,
                ..union
            };
            let initial_lens = crate::CascadeLens::for_project(self, &initial, layout_width);
            let parse_px = |raw: &str| -> Option<f64> {
                let s = crate::css_ast::strip_css_important(raw).trim();
                if s == "0" {
                    return Some(0.0);
                }
                s.strip_suffix("px")?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
            };
            let first_phys = physical_members[0];
            let mut ancestor_chain = Vec::new();
            let mut cur_parent = initial_index.get(first_phys).and_then(|e| e.parent);
            while let Some(pid) = cur_parent {
                if initial_index.get(pid).is_some_and(|e| !e.virtual_group) {
                    ancestor_chain.push(pid);
                }
                cur_parent = initial_index.get(pid).and_then(|e| e.parent);
            }
            for &anc_id in &ancestor_chain {
                let has_transform = initial_lens
                    .get(anc_id, crate::CascadeState::Default, "transform")
                    .is_some_and(|d| {
                        let v = d.resolved_value.trim().to_ascii_lowercase();
                        !v.is_empty() && v != "none"
                    });
                ensure(
                    !has_transform,
                    "This group's transformed parent cannot be converted into a linked wrapper without moving artwork.",
                )?;
            }
            let positioned_cb = ancestor_chain.iter().copied().find(|&anc_id| {
                initial_lens
                    .get(anc_id, crate::CascadeState::Default, "position")
                    .is_some_and(|d| {
                        matches!(
                            d.resolved_value.trim().to_ascii_lowercase().as_str(),
                            "relative" | "absolute" | "fixed" | "sticky"
                        )
                    })
            });
            let (cb_x, cb_y) = if let Some(cb_id) = positioned_cb {
                let border_left = initial_lens
                    .get(cb_id, crate::CascadeState::Default, "border-left-width")
                    .and_then(|d| parse_px(&d.resolved_value))
                    .unwrap_or(0.0);
                let border_top = initial_lens
                    .get(cb_id, crate::CascadeState::Default, "border-top-width")
                    .and_then(|d| parse_px(&d.resolved_value))
                    .unwrap_or(0.0);
                if let Some(cb_rect) = rects.get(&cb_id) {
                    (cb_rect.x + border_left, cb_rect.y + border_top)
                } else if let Some((ox, oy)) = physical_members.iter().find_map(|&m| {
                    let is_abs = initial_lens
                        .get(m, crate::CascadeState::Default, "position")
                        .is_some_and(|d| d.resolved_value.trim().eq_ignore_ascii_case("absolute"));
                    if !is_abs {
                        return None;
                    }
                    let left = initial_lens
                        .get(m, crate::CascadeState::Default, "left")
                        .and_then(|d| parse_px(&d.resolved_value))?;
                    let top = initial_lens
                        .get(m, crate::CascadeState::Default, "top")
                        .and_then(|d| parse_px(&d.resolved_value))?;
                    let mr = member_rects.get(&m)?;
                    Some((mr.x - left, mr.y - top))
                }) {
                    (ox, oy)
                } else {
                    let mut sum_x = 0.0;
                    let mut sum_y = 0.0;
                    let mut resolved_all = true;
                    let mut cur = Some(cb_id);
                    while let Some(aid) = cur {
                        let pos = initial_lens
                            .get(aid, crate::CascadeState::Default, "position")
                            .map(|d| d.resolved_value.trim().to_ascii_lowercase())
                            .unwrap_or_default();
                        if matches!(pos.as_str(), "relative" | "absolute" | "fixed" | "sticky") {
                            let l = initial_lens
                                .get(aid, crate::CascadeState::Default, "left")
                                .and_then(|d| parse_px(&d.resolved_value));
                            let t = initial_lens
                                .get(aid, crate::CascadeState::Default, "top")
                                .and_then(|d| parse_px(&d.resolved_value));
                            let bl = initial_lens
                                .get(aid, crate::CascadeState::Default, "border-left-width")
                                .and_then(|d| parse_px(&d.resolved_value))
                                .unwrap_or(0.0);
                            let bt = initial_lens
                                .get(aid, crate::CascadeState::Default, "border-top-width")
                                .and_then(|d| parse_px(&d.resolved_value))
                                .unwrap_or(0.0);
                            match (l, t) {
                                (Some(lv), Some(tv)) => {
                                    sum_x += lv + bl;
                                    sum_y += tv + bt;
                                }
                                _ => {
                                    resolved_all = false;
                                    break;
                                }
                            }
                        }
                        cur = initial_index.get(aid).and_then(|e| e.parent).filter(|p| {
                            initial_index.get(*p).is_some_and(|e| !e.virtual_group)
                        });
                    }
                    ensure(
                        resolved_all,
                        "Measure the positioned parent before converting this group into a linked component.",
                    )?;
                    (sum_x, sum_y)
                }
            } else {
                (0.0, 0.0)
            };
            let local_bounds = Rect {
                x: bounds.x - cb_x,
                y: bounds.y - cb_y,
                width: bounds.width,
                height: bounds.height,
            };
            let physical_subtree = document_subtree_ids(&initial_index, &physical_members)?;
            let compared: BTreeSet<Uuid> = initial_index
                .document_order()
                .iter()
                .copied()
                .filter(|other| initial_index.get(*other).is_some_and(|e| !e.virtual_group))
                .collect();
            let (cascade, stationary) =
                AuthoredCascadeSnapshot::capture(&initial, layout_width, compared).partition(&physical_subtree);
            let mut next = (*initial).clone();
            ensure(
                crate::code_index::wrap_authored_elements_in_code(
                    &mut next.html,
                    id,
                    &physical_members,
                    None,
                    false,
                )?,
                "This logical group cannot be wrapped into a linked component without rewriting its markup.",
            )?;
            let marker = format!(r#"<div data-d="{id}""#);
            let label_attr = initial
                .private_layer_metadata()
                .get(&id)
                .and_then(|props| props.label.as_deref())
                .filter(|label| !label.is_empty())
                .map(|label| format!(r#" data-d-name="{}""#, crate::code_index::escape_html_text(label).replace('"', "&quot;")))
                .unwrap_or_default();
            next.html = next.html.replacen(
                &marker,
                &format!(r#"{marker} data-d-group="group"{label_attr}"#),
                1,
            );
            cascade.preserve_after_reparent(&mut next);
            set_document_structure_rect(&mut next, id, local_bounds, false);
            for &member in &physical_members {
                let rect = member_rects[&member];
                set_document_structure_rect(
                    &mut next,
                    member,
                    Rect { x: rect.x - bounds.x, y: rect.y - bounds.y, ..rect },
                    false,
                );
            }
            stationary.preserve_after_reparent(&mut next);
            let mut groups = initial.logical_groups().clone();
            let mut metadata = initial.private_layer_metadata().clone();
            groups.remove(&id);
            metadata.remove(&id);
            let mut materialize_tx = crate::DocTransaction::begin(&initial);
            materialize_tx.replace_document(next);
            materialize_tx.replace_logical_groups_and_metadata(groups, metadata)?;
            self.commit_layout_document(page, size, &initial, materialize_tx)?;
        }
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("The selected layout no longer exists.".into()))?;
        let before = layout.code().expect("document layout").clone();
        let components = crate::DocumentComponentIndex::from_code(self, &before)?;
        let mut draft = crate::document_layers::editor_document_layer(self, layout, id)?;
        fn measure(
            element: &mut Element,
            origin: (f64, f64),
            rects: &BTreeMap<Uuid, Rect>,
            components: &crate::DocumentComponentIndex,
            require_exact_rect: bool,
        ) -> Result<()> {
            ensure(
                !element.locked
                    && components.binding(element.id).is_none()
                    && components.instance(element.id).is_none(),
                "Link an unlocked layer that does not already belong to a component.",
            )?;
            let next_origin = if let Some(&rect) = rects.get(&element.id)
                && (require_exact_rect || validate_element_rect(&rect).is_ok())
            {
                validate_element_rect(&rect)?;
                element.rect = Rect {
                    x: rect.x - origin.0,
                    y: rect.y - origin.1,
                    ..rect
                };
                (rect.x, rect.y)
            } else if require_exact_rect {
                return Err(Error(
                    "Measure every child before linking this artwork.".into(),
                ));
            } else {
                element.rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    width: element.rect.width.max(1.0),
                    height: element.rect.height.max(1.0),
                };
                origin
            };
            for child in &mut element.children {
                measure(
                    child,
                    next_origin,
                    rects,
                    components,
                    require_exact_rect,
                )?;
            }
            Ok(())
        }
        measure(&mut draft, (0., 0.), rects, &components, was_virtual_group)?;
        let name = self.unique_link_name(Some(&draft.label()));
        let definition = self.insert_definition(name, &draft);
        fn bind_children(code: &mut crate::PageCode, nodes: &[Element]) -> Result<()> {
            for node in nodes {
                let value = node.id.to_string();
                code.html = crate::code_index::patch_layer_attributes(&code.html, node.id, &[
                    (crate::DOCUMENT_COMPONENT_SLOT_ATTR, Some(&value)),
                ])?;
                bind_children(code, &node.children)?;
            }
            Ok(())
        }
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.edit_code(|code| {
            code.html = crate::attach_document_component_root(
                &code.html, id, definition, &Default::default(),
            )?;
            bind_children(code, &draft.children)?;
            crate::DocumentComponentIndex::from_code(self, &code.clone().into())?;
            Ok(())
        })?;
        self.commit_layout_document(page, size, &before, transaction)?;
        self.refresh_linked_canonical_source(definition, Some((page, size, id)));
        Ok(())
    }

    pub(crate) fn link_document_layers(
        &mut self,
        page: Uuid,
        size: Uuid,
        source_id: Uuid,
        ids: &[Uuid],
        rects: &BTreeMap<Uuid, Rect>,
    ) -> Result<()> {
        ensure(!ids.is_empty(), "Choose a layer to link.")?;
        if ids.len() == 1 {
            return self.link_document_layer(page, size, ids[0], rects);
        }
        let mut unique = BTreeSet::new();
        ensure(
            ids.iter().all(|id| unique.insert(*id)),
            "A layer was selected twice.",
        )?;
        ensure(unique.contains(&source_id), "Choose one of the selected layers as the source.")?;
        let layout = self
            .page(page)?
            .size(size)
            .ok_or_else(|| Error("The selected layout no longer exists.".into()))?;
        for &id in ids {
            ensure(
                Self::document_layout_has_layer(layout, id),
                "Choose document layers in the same layout to link.",
            )?;
        }
        let before = layout.code().expect("document layout").clone();
        let components = crate::DocumentComponentIndex::from_code(self, &before)?;
        let index = before.layer_index()?;
        for &id in ids {
            ensure(
                !index.locked_by_ancestry(id),
                "Unlock these layers before linking them.",
            )?;
        }
        let mut drafts = BTreeMap::new();
        fn measure_tree(
            element: &mut Element,
            origin: (f64, f64),
            rects: &BTreeMap<Uuid, Rect>,
            components: &crate::DocumentComponentIndex,
            allow_existing_component: bool,
        ) -> Result<()> {
            ensure(
                !element.locked
                    && (allow_existing_component
                        || (components.binding(element.id).is_none()
                            && components.instance(element.id).is_none())),
                "Link unlocked layers that do not already belong to another component.",
            )?;
            let next_origin = if let Some(&rect) = rects.get(&element.id)
                && validate_element_rect(&rect).is_ok()
            {
                element.rect = Rect {
                    x: rect.x - origin.0,
                    y: rect.y - origin.1,
                    ..rect
                };
                (rect.x, rect.y)
            } else {
                element.rect = Rect {
                    x: 0.0,
                    y: 0.0,
                    width: element.rect.width.max(1.0),
                    height: element.rect.height.max(1.0),
                };
                origin
            };
            for child in &mut element.children {
                measure_tree(
                    child,
                    next_origin,
                    rects,
                    components,
                    allow_existing_component,
                )?;
            }
            Ok(())
        }
        for &id in ids {
            let mut draft = crate::document_layers::editor_document_layer(self, layout, id)?;
            measure_tree(&mut draft, (0.0, 0.0), rects, &components, id == source_id)?;
            drafts.insert(id, draft);
        }
        let source_draft = drafts
            .get(&source_id)
            .ok_or_else(|| Error("The source layer no longer exists.".into()))?
            .clone();
        let definition = if let Some(inst) = components.instance(source_id) {
            inst.definition
        } else {
            let name = self.unique_link_name(Some(&source_draft.label()));
            self.insert_definition(name, &source_draft)
        };
        fn bind_matching_slots(
            code: &mut crate::PageCode,
            master: &[Element],
            target: &[Element],
        ) -> Result<()> {
            for (m, t) in master.iter().zip(target.iter()) {
                let value = m.id.to_string();
                code.html = crate::code_index::patch_layer_attributes(
                    &code.html,
                    t.id,
                    &[(crate::DOCUMENT_COMPONENT_SLOT_ATTR, Some(&value))],
                )?;
                bind_matching_slots(code, &m.children, &t.children)?;
            }
            Ok(())
        }
        let master_children = self
            .linked
            .get(&definition)
            .map(|d| d.master.children.clone())
            .unwrap_or_default();
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.edit_code(|code| {
            for &id in ids {
                if components.instance(id).is_some_and(|i| i.definition == definition) {
                    continue;
                }
                let draft = &drafts[&id];
                code.html = crate::attach_document_component_root(
                    &code.html,
                    id,
                    definition,
                    &Default::default(),
                )?;
                bind_matching_slots(code, &master_children, &draft.children)?;
            }
            crate::DocumentComponentIndex::from_code(self, &code.clone().into())?;
            Ok(())
        })?;
        self.commit_layout_document(page, size, &before, transaction)?;
        self.refresh_linked_canonical_source(definition, Some((page, size, source_id)));
        Ok(())
    }

    pub(crate) fn rename_linked_definition(&mut self, id: Uuid, name: String) -> Result<()> {
        let trimmed = name.trim();
        ensure(!trimmed.is_empty(), "Enter a name for this linked element.")?;
        let cleaned: String = trimmed.chars().take(120).collect();
        let definition = self
            .linked
            .get_mut(&id)
            .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
        definition.name = cleaned;
        Ok(())
    }

    pub(crate) fn paste_document_linked(
        &mut self,
        page: Uuid,
        size: Uuid,
        source_ids: &[Uuid],
        offset: [f64; 2],
        rects: &BTreeMap<Uuid, Rect>,
    ) -> Result<()> {
        ensure(!source_ids.is_empty(), "Copy a layer before pasting a linked copy.")?;
        for &source_id in source_ids {
            let layout = self
                .page(page)?
                .size(size)
                .ok_or_else(|| Error("The selected layout no longer exists.".into()))?;
            let code = layout
                .code()
                .ok_or_else(|| Error("This layout has no editable document.".into()))?;
            let components = crate::DocumentComponentIndex::from_code(self, code)?;
            if components.instance(source_id).is_none() {
                self.link_document_layer(page, size, source_id, rects)?;
            }
        }
        let targets: Vec<(Uuid, Uuid, Uuid)> = source_ids.iter().map(|&id| (page, size, id)).collect();
        let bundle = self
            .capture_authored_copy(&targets)?
            .ok_or_else(|| Error("Could not copy linked layers.".into()))?;
        let (commands, _) = self.plan_authored_paste_at(&bundle, page, size, None, offset)?;
        for command in commands {
            *self = self.apply(self.revision, command)?;
        }
        Ok(())
    }

    pub(crate) fn insert_linked_document_instance(
        &mut self,
        page: Uuid,
        size: Uuid,
        definition: Uuid,
        x: f64,
        y: f64,
    ) -> Result<()> {
        let def = self
            .linked
            .get(&definition)
            .cloned()
            .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
        if let Some(bundle) = def.master.meta.component_source.clone() {
            let target_has_source = self
                .page(page)
                .ok()
                .and_then(|p| p.size(size))
                .and_then(|layout| layout.code())
                .and_then(|code| crate::DocumentComponentIndex::from_code(self, code).ok())
                .is_some_and(|components| {
                    components.instances().any(|inst| inst.definition == definition)
                });
            let parsed_same_source_live = serde_json::from_value::<AuthoredCopyBundle>(bundle.clone())
                .ok()
                .and_then(|b| b.items.first().map(|item| (item.source_page, item.source_size, item.source_id)))
                .is_some_and(|(sp, ss, sid)| {
                    sp == page
                        && ss == size
                        && self.page(sp).ok().and_then(|p| p.size(ss)).is_some_and(|l| Self::document_layout_has_layer(l, sid))
                });
            let offset = if target_has_source && parsed_same_source_live {
                [24.0, 24.0]
            } else {
                [0.0, 0.0]
            };
            if let Ok((commands, pasted_ids)) =
                self.plan_authored_paste_at(&bundle, page, size, None, offset)
            {
                for command in commands {
                    *self = self.apply(self.revision, command)?;
                }
                if let Some(&new_id) = pasted_ids.first()
                    && let Ok(components) = crate::DocumentComponentIndex::for_layout(self, page, size)
                    && components
                        .instance(new_id)
                        .is_some_and(|inst| !inst.overrides.is_empty())
                {
                    self.set_document_component_overrides(page, size, new_id, Default::default())?;
                }
                return Ok(());
            }
        }
        let find_donor = |require_clean: bool| -> Option<(Uuid, Uuid, Uuid, bool)> {
            self.page(page)
                .ok()
                .and_then(|p| p.size(size))
                .and_then(|layout| layout.code())
                .and_then(|code| crate::DocumentComponentIndex::from_code(self, code).ok())
                .and_then(|components| {
                    components
                        .instances()
                        .find(|inst| {
                            inst.definition == definition
                                && (!require_clean || inst.overrides.is_empty())
                        })
                        .map(|inst| (page, size, inst.id, true))
                })
                .or_else(|| {
                    for src_page in &self.pages {
                        for src_size in &src_page.sizes {
                            let Some(code) = src_size.code() else { continue };
                            let Ok(components) =
                                crate::DocumentComponentIndex::from_code(self, code)
                            else {
                                continue;
                            };
                            if let Some(inst) = components.instances().find(|inst| {
                                inst.definition == definition
                                    && (!require_clean || inst.overrides.is_empty())
                            }) {
                                return Some((src_page.id, src_size.id, inst.id, false));
                            }
                        }
                    }
                    None
                })
        };
        let donor = find_donor(true).or_else(|| find_donor(false));
        if let Some((src_page, src_size, existing_id, same_layout)) = donor {
            let bundle = self
                .capture_authored_copy(&[(src_page, src_size, existing_id)])?
                .ok_or_else(|| Error("Could not copy linked layer.".into()))?;
            let offset = if same_layout { [24.0, 24.0] } else { [0.0, 0.0] };
            let (commands, pasted_ids) =
                self.plan_authored_paste_at(&bundle, page, size, None, offset)?;
            for command in commands {
                *self = self.apply(self.revision, command)?;
            }
            if let Some(&new_id) = pasted_ids.first()
                && let Ok(components) = crate::DocumentComponentIndex::for_layout(self, page, size)
                && components
                    .instance(new_id)
                    .is_some_and(|inst| !inst.overrides.is_empty())
            {
                self.set_document_component_overrides(page, size, new_id, Default::default())?;
            }
            return Ok(());
        }
        let mut element = def.master.clone();
        let new_root_id = Uuid::new_v4();
        fn assign_fresh_ids(node: &mut Element, root_id: Option<Uuid>) {
            node.id = root_id.unwrap_or_else(Uuid::new_v4);
            for child in &mut node.children {
                assign_fresh_ids(child, None);
            }
        }
        let slot_ids: Vec<Uuid> = {
            fn collect_slots(nodes: &[Element], out: &mut Vec<Uuid>) {
                for node in nodes {
                    out.push(node.id);
                    collect_slots(&node.children, out);
                }
            }
            let mut out = Vec::new();
            collect_slots(&def.master.children, &mut out);
            out
        };
        assign_fresh_ids(&mut element, Some(new_root_id));
        element.rect.x = x;
        element.rect.y = y;
        element.link = None;
        let child_new_ids: Vec<Uuid> = {
            fn collect_slots(nodes: &[Element], out: &mut Vec<Uuid>) {
                for node in nodes {
                    out.push(node.id);
                    collect_slots(&node.children, out);
                }
            }
            let mut out = Vec::new();
            collect_slots(&element.children, &mut out);
            out
        };
        let index = self
            .page(page)?
            .size(size)
            .and_then(|l| l.code())
            .and_then(|c| c.layer_index().ok())
            .map_or(0, |idx| idx.roots().len());
        self.insert_document_elements(page, size, None, index, vec![element], None)?;
        let before = self
            .page(page)?
            .size(size)
            .and_then(|l| l.code())
            .cloned()
            .ok_or_else(|| Error("This layout has no editable document.".into()))?;
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.edit_code(|code| {
            code.html = crate::attach_document_component_root(
                &code.html,
                new_root_id,
                definition,
                &Default::default(),
            )?;
            for (new_id, slot_id) in child_new_ids.iter().zip(slot_ids.iter()) {
                let value = slot_id.to_string();
                code.html = crate::code_index::patch_layer_attributes(
                    &code.html,
                    *new_id,
                    &[(crate::DOCUMENT_COMPONENT_SLOT_ATTR, Some(&value))],
                )?;
            }
            crate::DocumentComponentIndex::from_code(self, &code.clone().into())?;
            Ok(())
        })?;
        self.commit_layout_document(page, size, &before, transaction)
    }

    pub(crate) fn link_elements(&mut self, ids: Vec<Uuid>, source_id: Option<Uuid>) -> Result<()> {
        ensure(!ids.is_empty(), "Choose a layer to link.")?;
        let owner = self.layout_owner(ids[0]);
        ensure(
            owner.is_some() && ids.iter().all(|id| self.layout_owner(*id) == owner),
            "Linked layers must belong to the same layout.",
        )?;
        let mut unique = BTreeSet::new();
        ensure(
            ids.iter().all(|id| unique.insert(*id)),
            "A layer was selected twice.",
        )?;
        let mut contents = Vec::with_capacity(ids.len());
        for id in &ids {
            let (_, element) = self
                .element(*id)
                .ok_or_else(|| Error("These layers no longer exist.".into()))?;
            ensure(element.link.is_none(), "These layers are already linked.")?;
            contents.push((*id, resolve_element(self, element)));
        }
        if contents.len() == 1 {
            let name = self.unique_link_name(Some(&contents[0].1.label()));
            return self.promote_to_linked(contents[0].0, name);
        }
        let winner = source_id
            .and_then(|source| contents.iter().find(|(id, _)| *id == source))
            .unwrap_or(&contents[0])
            .1
            .clone();
        for (_, content) in &contents {
            ensure(
                same_element_structure(&winner, content),
                "Different structure, can't link",
            )?;
        }
        let name = self.unique_link_name(Some(&winner.label()));
        let definition = self.insert_definition(name, &winner);
        for (id, _) in &contents {
            self.link_element(*id, definition);
        }
        Ok(())
    }

    pub(crate) fn unlink_elements(&mut self,ids:Vec<Uuid>)->Result<()>{
        ensure(!ids.is_empty(),"Select a linked layer to unlink.")?;
        let mut groups=BTreeMap::<(Uuid,Uuid),Vec<Uuid>>::new();
        for id in ids{
            let mut owners=Vec::new();
            for page in &self.pages{
                for size in &page.sizes{
                    let binding=crate::link_location_in_layout(self,page.id,size.id,id);
                    if binding.is_some()||find_element(size.elements(),id).is_some()
                        ||Self::document_layout_has_layer(size,id){
                        owners.push((page.id,size.id,binding.is_some()));
                    }
                }
            }
            ensure(owners.len()<=1,"Choose the layout containing the linked layer to unlink.")?;
            if let Some((page,size,true))=owners.pop(){
                groups.entry((page,size)).or_default().push(id);
            }
        }
        ensure(!groups.is_empty(),"These layers are not linked.")?;
        for ((page,size),ids) in groups{self.unlink_layout_layers(page,size,ids)?;}
        Ok(())
    }

    pub(crate) fn delete_linked_definition(&mut self,id:Uuid)->Result<()>{
        ensure(self.linked.contains_key(&id),"This linked element no longer exists.")?;
        let mut groups=BTreeMap::<(Uuid,Uuid),Vec<Uuid>>::new();
        for page in &self.pages{
            for size in &page.sizes{
                let mut instances=Vec::new();
                if size.document_source().is_some(){
                    let index=crate::DocumentComponentIndex::for_layout(self,page.id,size.id)?;
                    instances.extend(index.instances().filter(|item|item.definition==id).map(|item|item.id));
                }else{
                    collect_link_instances(size.elements(),id,&mut instances);
                }
                if !instances.is_empty(){groups.insert((page.id,size.id),instances);}
            }
        }
        for ((page,size),instances) in groups{self.unlink_layout_layers(page,size,instances)?;}
        self.linked.remove(&id);
        Ok(())
    }

    pub(crate) fn remove_linked_definition(&mut self, id: Uuid) -> Result<()> {
        ensure(
            self.linked.contains_key(&id),
            "This linked element no longer exists.",
        )?;
        ensure(
            !self.pages.iter().any(|page| {
                page.sizes
                    .iter()
                    .any(|size| tree_has_link(&size.elements(), id) || (size.elements().is_empty()
                        && crate::DocumentComponentIndex::for_layout(self, page.id, size.id)
                            .is_ok_and(|index| index.instances().any(|item| item.definition == id))))
            }),
            "This linked element is still used on the canvas.",
        )?;
        self.linked.remove(&id);
        Ok(())
    }

    pub(crate) fn paste_linked_instances(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        items: Vec<LinkedPasteInstance>,
    ) -> Result<()> {
        ensure(!items.is_empty(), "Choose a layer to paste.")?;
        let mut link_index = (items.len() > 1 && !self.linked.is_empty())
            .then(|| link_location_index(self));
        for item in items {
            ensure(!item.id.is_nil(), "A pasted layer needs an identifier.")?;
            ensure(
                self.element(item.id).is_none(),
                "A pasted layer already exists.",
            )?;
            self.edit_layout_id(page_id, Some(size_id), item.parent_id)?;
            ensure(
                item.page_id == page_id
                    && self.layout_owner(item.source_id) == Some((page_id, size_id)),
                "Linked layers must belong to the same layout.",
            )?;
            let existing = match &link_index {
                Some(index) => index.get(&item.source_id).cloned(),
                None => link_location(self, item.source_id),
            };
            let definition = match existing.or_else(|| link_location(self, item.source_id)) {
                Some(location) => location.definition,
                None => {
                    let content = self
                        .element(item.source_id)
                        .map(|(_, element)| resolve_element(self, element))
                        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                    let name = self.unique_link_name(Some(&content.label()));
                    let definition = self.insert_definition(name, &content);
                    self.link_element(item.source_id, definition);
                    if let Some(index) = &mut link_index {
                        index.insert(
                            item.source_id,
                            LinkLocation {
                                definition,
                                instance: item.source_id,
                                page_id: item.page_id,
                                path: Vec::new(),
                            },
                        );
                    }
                    definition
                }
            };
            let mut instance = self
                .linked
                .get(&definition)
                .map(|item| item.master.clone())
                .ok_or_else(|| Error("This linked element no longer exists.".into()))?;
            instance.id = item.id;
            instance.rect = item.rect;
            instance.link = Some(definition);
            instance.children.clear();
            instance.name = None;
            instance.meta = ElementMeta::default();
            self.insert_visible_elements(
                item.page_id,
                item.parent_id,
                item.index,
                vec![instance],
                None,
                Some(size_id),
            )?;
        }
        Ok(())
    }

    pub(crate) fn nudge_elements(
        &mut self,
        moves: Vec<ElementMove>,
        dx: f64,
        dy: f64,
    ) -> Result<Option<(Uuid, Uuid)>> {
        ensure(!moves.is_empty(), "Choose a layer to move.")?;
        ensure(dx.is_finite() && dy.is_finite(), "Invalid nudge distance.")?;
        let mut pages: BTreeMap<Uuid, Vec<ElementMove>> = BTreeMap::new();
        for movement in moves {
            pages.entry(movement.to_page_id).or_default().push(movement);
        }
        let single_page = pages.len() == 1;
        let mut local_layout = None;
        for (page_id, moves) in pages {
            let page = self.page(page_id)?;
            let mut by_layout = BTreeMap::new();
            let mut patches = Vec::with_capacity(moves.len());
            for movement in moves {
                let size_id = self.edit_layout_id(page_id, movement.size_id, [movement.id])?;
                let resolved = by_layout.entry(size_id).or_insert_with(|| {
                    let layout = page.size(size_id).expect("validated layout");
                    resolve_elements(self, &layout.elements())
                });
                let rect = find_element(resolved, movement.id)
                    .ok_or_else(|| Error("This layer no longer exists.".into()))?
                    .rect;
                patches.push(ElementPatch {
                    id: movement.id,
                    rect: Some(Rect {
                        x: rect.x + dx,
                        y: rect.y + dy,
                        ..rect
                    }),
                    size_id: Some(size_id),
                    ..Default::default()
                });
            }
            let size_id = self.update_elements_scoped(page_id, patches)?;
            if single_page {
                local_layout = size_id.map(|size_id| (page_id, size_id));
            }
        }
        Ok(local_layout)
    }

    fn reorder_siblings(&mut self, moves: &[ElementMove]) -> Result<Option<Option<(Uuid, Uuid)>>> {
        type Container = (Uuid, Uuid, Option<Uuid>);
        let mut groups = BTreeMap::<Container, Vec<&ElementMove>>::new();
        let mut picked = BTreeSet::new();
        for movement in moves {
            let Some((page, layout, element)) = self.element_with_size(movement.id) else {
                return Ok(None);
            };
            if page.id != movement.to_page_id
                || movement.size_id.is_some_and(|id| id != layout.id)
                || element.rect != movement.rect
            {
                return Ok(None);
            }
            let mut path = path_to_element(&layout.elements(), movement.id).expect("stored layer");
            path.pop();
            let parent = path.iter().fold(None::<&Element>, |parent, &index| {
                let children = parent.map_or(layout.elements().as_slice(), |p| &p.children);
                Some(&children[index])
            });
            if parent.map(|p| p.id) != movement.to_parent_id
                || parent.is_some_and(|p| p.link.is_some())
            {
                return Ok(None);
            }
            ensure(picked.insert(movement.id), "A layer was moved twice in one step.")?;
            groups.entry((page.id, layout.id, movement.to_parent_id)).or_default().push(movement);
        }
        let mut local_layout: Option<(Uuid, Uuid)> = None;
        let mut single_layout = true;
        for ((page, size, parent), moves) in groups {
            match local_layout {
                None => local_layout = Some((page, size)),
                Some(prev) if prev != (page, size) => single_layout = false,
                _ => {}
            }
            let layout = self.page_mut(page)?.size_mut(size).expect("stored layout");
            let path = parent.map(|id| path_to_element(&layout.elements(), id).expect("stored parent"));
            let (roots,source) = layout.legacy_parts_mut()?;
            let siblings = container_mut(roots, path.as_deref().unwrap_or_default());
            let before: Vec<_> = siblings.iter().map(|element| element.id).collect();
            let mut after: Vec<_> = before.iter().copied().filter(|id| !picked.contains(id)).collect();
            for movement in moves {
                after.insert(movement.index.min(after.len()), movement.id);
            }
            if before == after {
                continue;
            }
            if let Some(code) = source.as_mut().filter(|c| !c.html.trim().is_empty())
                && let Some(html) = crate::code_index::reorder_authored_siblings(&code.html, &before, &after)?
            {
                code.html = html;
            }
            let indices: BTreeMap<_, _> = after.into_iter().enumerate().map(|(i, id)| (id, i)).collect();
            siblings.sort_unstable_by_key(|element| indices[&element.id]);
        }
        Ok(Some(single_layout.then_some(local_layout).flatten()))
    }

    pub(crate) fn move_elements(&mut self, moves: Vec<ElementMove>) -> Result<Option<(Uuid, Uuid)>> {
        ensure(!moves.is_empty(), "Choose a layer to move.")?;
        if let Some(local_layout) = self.reorder_siblings(&moves)? {
            return Ok(local_layout);
        }
        let link_index = (moves.len() > 1 && !self.linked.is_empty())
            .then(|| link_location_index(self));
        let mut hook_indices: HashMap<(Uuid, Uuid), crate::authored_geometry::HtmlHookIndex> =
            HashMap::new();
        let mut moving = BTreeSet::new();
        let mut stored = Vec::new();
        let mut linked = Vec::new();
        let mut single_layout: Option<(Uuid, Uuid)> = None;
        let mut is_single_layout = true;
        for movement in moves {
            ensure(
                moving.insert(movement.id),
                "A layer was moved twice in one step.",
            )?;
            validate_element_rect(&movement.rect)?;
            let source = self
                .layout_owner(movement.id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            let page = movement.to_page_id;
            let size = self.edit_layout_id(
                page,
                movement
                    .size_id
                    .or_else(|| (page == source.0).then_some(source.1)),
                movement.to_parent_id,
            )?;
            let crosses_layout = source != (page, size);
            let destination = self.page(page)?.size(size).expect("validated layout");
            let destination_document = destination.document_source();
            ensure(
                !crosses_layout || movement.size_id.is_some(),
                "Choose a destination layout before moving a layer across layouts.",
            )?;
            if crosses_layout {
                is_single_layout = false;
            } else {
                match single_layout {
                    None => single_layout = Some(source),
                    Some(prev) if prev != source => is_single_layout = false,
                    _ => {}
                }
            }
            if let Some(parent) = movement.to_parent_id {
                self.edit_layout_id(page, Some(size), [parent])?;
            }
            if let Some((_, element)) = self.element(movement.id) {
                if crosses_layout {
                    fn has_link(element: &Element) -> bool {
                        element.link.is_some() || element.children.iter().any(has_link)
                    }
                    ensure(
                        !has_link(element),
                        "Unlink this layer before moving it to another layout.",
                    )?;
                }
                if let Some(parent) = movement.to_parent_id {
                    if let Some(code) = destination_document {
                        let index = code.layer_index()?;
                        let parent_element = crate::document_layers::editor_document_layer(self,destination,parent)?;
                        let bindings = crate::DocumentComponentIndex::from_code(self,code)?;
                        ensure(!parent_element.meta.document_icon && parent_element.kind.holds_children() && !index.locked_by_ancestry(parent)
                            && index.logical_members(parent).is_none() && bindings.binding(parent).is_none(),
                            "Choose an unlocked document box outside shared artwork to receive the layer.")?;
                    } else {
                        let parent_element = self.element(parent)
                            .map(|(_, element)| element)
                            .ok_or_else(|| Error("The destination box no longer exists.".into()))?;
                        ensure(
                            parent_element.kind.holds_children() && parent_element.link.is_none(),
                            "Only an unlinked box or group can receive a moved layer.",
                        )?;
                    }
                    ensure(
                        parent != element.id && find_element(&element.children, parent).is_none(),
                        "A layer cannot be moved into itself.",
                    )?;
                }
                let old = self.page(source.0)?.size(source.1).expect("validated layout");
                let path = path_to_element(&old.elements(), movement.id).expect("selected stored layer");
                let (&index, parent_path) = path.split_last().expect("nonempty element path");
                let mut parents = Vec::new();
                let mut nodes = &old.elements()[..];
                for &step in parent_path {
                    parents.push(nodes[step].id);
                    nodes = &nodes[step].children;
                }
                let old_parent = parents.last().copied();
                let structural = crosses_layout || old_parent != movement.to_parent_id
                    || index != movement.index.min(nodes.len().saturating_sub(1));
                let mut project_insert = structural;
                let mut reparent_authored = false;
                if structural && let Some(code) = old.code().filter(|code| !code.html.trim().is_empty()) {
                    use crate::authored_geometry::{Hook, HtmlHookIndex};
                    let hooks = hook_indices
                        .entry(source)
                        .or_insert_with(|| HtmlHookIndex::parse(&code.html));
                    let has_code = |id: Uuid| {
                        [id.to_string(), id.simple().to_string()].iter()
                            .any(|key| code.css.contains(key) || code.js.contains(key))
                    };
                    let is_generated_layer = |id: Uuid| {
                        let doc = dom_query::Document::from(code.html.as_str());
                        doc.select(&format!("[data-d=\"{id}\"][data-desegnos-layer],[data-desegnos-id=\"{id}\"][data-desegnos-layer]"))
                            .exists()
                    };
                    let mut any_slot = false;
                    let mut any_author = false;
                    let mut all_generated = true;
                    for id in self.element_subtree_ids(movement.id) {
                        let hook = hooks.hook(id)?;
                        let generated = hook == Hook::Author && is_generated_layer(id) && !code.js.contains(&id.to_string());
                        if !generated {
                            all_generated = false;
                        }
                        if crosses_layout && !generated {
                            ensure(
                                hook != Hook::Author && !has_code(id),
                                "This layer uses authored markup or code. Move it in Code so its styling and behavior stay intact.",
                            )?;
                        }
                        any_slot |= hook == Hook::Model;
                        any_author |= hook == Hook::Author;
                    }
                    if any_author && !crosses_layout {
                        reparent_authored = true;
                        project_insert = false;
                    } else if crosses_layout && all_generated && any_author {
                        project_insert = true;
                    } else if !any_slot && !crosses_layout {
                        project_insert = false;
                        for parent in parents {
                            project_insert |= hooks.hook(parent)? == Hook::Model;
                        }
                    }
                }
                let parent_changed = old_parent != movement.to_parent_id;
                let into_document = crosses_layout && destination_document.is_some();
                stored.push((movement, source, size, structural, project_insert, reparent_authored, parent_changed, into_document));
            } else {
                is_single_layout = false;
                ensure(
                    !crosses_layout,
                    "Unlink this layer before moving it to another layout.",
                )?;
                let location = match &link_index {
                    Some(index) => index.get(&movement.id).cloned(),
                    None => link_location(self, movement.id),
                }
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                let (index, parent_path) = location
                    .path
                    .split_last()
                    .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                ensure(
                    movement.index == *index,
                    "Reorder layers inside a linked element in one copy.",
                )?;
                if let Some(parent) = movement.to_parent_id {
                    let parent = match &link_index {
                        Some(index) => index.get(&parent).cloned(),
                        None => link_location(self, parent),
                    }
                    .ok_or_else(|| Error("Move the box this layer sits in.".into()))?;
                    ensure(
                        parent.instance == location.instance && parent.path == parent_path,
                        "A layer inside a linked element keeps its parent.",
                    )?;
                }
                linked.push((location, movement.rect));
            }
        }
        let touched_linked = !linked.is_empty();
        for (location, rect) in linked {
            self.linked_node_mut(location.definition, &location.path)?
                .rect = rect;
        }
        let mut lifted = Vec::with_capacity(stored.len());
        let mut moved_to = BTreeMap::new();
        for (movement, source, size, structural, project_insert, reparent_authored, parent_changed, into_document) in stored {
            let layout = self.page_mut(source.0)?.size_mut(source.1).expect("validated layout");
            let layout_width = f64::from(layout.width);
            let (roots,source_code) = layout.legacy_parts_mut()?;
            let mut element = remove_element(roots, movement.id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            if let Some(code) = source_code.as_mut().filter(|code| !code.html.trim().is_empty()) {
                if structural && !reparent_authored {
                    let mut removed = BTreeSet::new();
                    collect_ids(std::slice::from_ref(&element), &mut removed);
                    let mut retained = BTreeSet::new();
                    collect_ids(roots, &mut retained);
                    let html = crate::code_index::remove_authored_elements(&code.html, &removed, &retained)?;
                    if let Some(cleaned) = crate::code_index::clean_removed_code(code, html, &removed) {
                        *code = cleaned.into();
                    }
                } else if !structural {
                    let mut document = crate::DocTransaction::begin(code);
                    document.place(element.id, element.rect, movement.rect, layout_width)?;
                    *code = document.commit(code)?;
                }
            }
            element.rect = movement.rect;
            let destination = (movement.to_page_id, size);
            if source != destination {
                let mut ids = BTreeSet::new();
                collect_ids(std::slice::from_ref(&element), &mut ids);
                moved_to.extend(ids.into_iter().map(|id| (id, destination)));
            }
            lifted.push((movement, size, element, project_insert, reparent_authored, parent_changed, into_document));
        }
        for (movement, size, element, project_insert, reparent_authored, parent_changed, into_document) in lifted {
            if into_document {
                self.insert_visible_elements(movement.to_page_id, movement.to_parent_id,
                    movement.index, vec![element], None, Some(size))?;
                continue;
            }
            let moved_id = element.id;
            let mut subtree_ids = BTreeSet::new();
            if reparent_authored && parent_changed {
                collect_ids(std::slice::from_ref(&element), &mut subtree_ids);
            }
            self.insert_original_elements(movement.to_page_id, movement.to_parent_id, movement.index, vec![element], Some(size))?;
            if reparent_authored {
                let layout = self.page_mut(movement.to_page_id)?.size_mut(size).expect("validated layout");
                let next_sibling = {
                    let path = movement
                        .to_parent_id
                        .and_then(|pid| path_to_element(&layout.elements(), pid));
                    let (roots,_) = layout.legacy_parts_mut()?;
                    let siblings = container_mut(roots, path.as_deref().unwrap_or_default());
                    siblings
                        .iter()
                        .position(|el| el.id == moved_id)
                        .and_then(|pos| siblings.get(pos + 1))
                        .map(|el| el.id)
                };
                let layout_width = f64::from(layout.width);
                if let Some(code) = layout.legacy_code_mut().filter(|c| !c.html.trim().is_empty())
                    && let Some(reparented) = crate::code_index::reparent_authored_element(
                        &code.html,
                        moved_id,
                        movement.to_parent_id,
                        next_sibling,
                    )?
                {
                    let before = parent_changed.then(|| {
                        AuthoredCascadeSnapshot::capture(code, layout_width, subtree_ids)
                    });
                    code.html = reparented;
                    if let Some(before) = before {
                        before.preserve_after_reparent(code);
                        if let Some(updated_css) = crate::web_codegen::set_reparented_position(
                            &code.html,
                            &code.css,
                            moved_id,
                            movement.rect.x,
                            movement.rect.y,
                        ) {
                            code.css = updated_css;
                        } else {
                            let is_abs = crate::authored_geometry::is_element_absolutely_positioned(
                                &code.html,
                                &code.css,
                                moved_id,
                                layout_width,
                            );
                            ensure(
                                !is_abs,
                                "This layer is positioned by a shared or custom CSS selector. Reparent it in Code so its position stays intact.",
                            )?;
                        }
                    }
                }
            } else if project_insert {
                self.publish_visible_legacy_insertion(
                    movement.to_page_id, size, movement.to_parent_id, movement.index, &[moved_id],
                )?;
            }
        }
        if !moved_to.is_empty() {
            use crate::model::{PointerSource, PointerTarget, RequestTarget};
            for request in &mut self.requests {
                for target in &mut request.targets {
                    if let RequestTarget::Element { page, size, id } = target
                        && let Some((next_page, next_size)) = moved_to.get(id)
                    {
                        *page = *next_page;
                        *size = Some(*next_size);
                    }
                }
            }
            for pointer in &mut self.pointers {
                if let PointerSource::Element {
                    page_id,
                    size_id,
                    element_id,
                } = &mut pointer.from
                    && let Some((page, size)) = moved_to.get(element_id)
                {
                    *page_id = *page;
                    if size_id.is_some() {
                        *size_id = Some(*size);
                    }
                }
                if let PointerTarget::Element {
                    page_id,
                    size_id,
                    element_id,
                } = &mut pointer.to
                    && let Some((page, size)) = moved_to.get(element_id)
                {
                    *page_id = *page;
                    if size_id.is_some() {
                        *size_id = Some(*size);
                    }
                }
            }
        }
        Ok((is_single_layout && !touched_linked).then_some(single_layout).flatten())
    }

    pub fn document_layer_removal_source(
        &self, page: Uuid, size: Uuid, id: Uuid,
    ) -> Result<Vec<String>> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let mut source = Vec::new();
        self.plan_element_removal_with_source(layout, &[id], &mut |text| source.push(text.to_owned()))?;
        Ok(source)
    }

    pub(crate) fn plan_element_removal(
        &self, layout: &crate::PageSize, ids: &[Uuid],
    ) -> Result<(BTreeSet<Uuid>, Option<crate::PageCode>)> {
        self.plan_element_removal_with_source(layout, ids, &mut |_| {})
    }

    fn plan_element_removal_with_source(
        &self, layout: &crate::PageSize, ids: &[Uuid], source: &mut dyn FnMut(&str),
    ) -> Result<(BTreeSet<Uuid>, Option<crate::PageCode>)> {
        if layout.elements().is_empty() && let Some(code) = layout.code() {
            let layers = code.layer_index()?;
            let mut deleted = layers.editor_subtree(ids)?;
            if !code.logical_groups().is_empty() {
                let dom = dom_query::Document::from(code.html.as_str());
                loop {
                    let mut expanded = false;
                    for (&group_id, members) in code.logical_groups() {
                        if !deleted.contains(&group_id)
                            && members.iter().all(|member| deleted.contains(member))
                            && (layers.get(group_id).is_some_and(|e| e.virtual_group)
                                || dom
                                    .select(&format!(r#"[data-d="{group_id}"]"#))
                                    .nodes()
                                    .first()
                                    .is_some_and(|node| {
                                        node.attr("data-d-group").as_deref() == Some("group")
                                    }))
                        {
                            deleted.insert(group_id);
                            expanded = true;
                        }
                    }
                    if !expanded {
                        break;
                    }
                }
            }
            ensure(deleted.iter().all(|id| !layers.locked_by_ancestry(*id)),
                "Unlock the selected artwork before cutting or removing it.")?;
            let dom_deleted: BTreeSet<Uuid> = deleted
                .iter()
                .copied()
                .filter(|id| !layers.get(*id).is_some_and(|e| e.virtual_group))
                .collect();
            let retained: BTreeSet<Uuid> = layers.document_order().iter().copied()
                .filter(|id| !deleted.contains(id) && !layers.get(*id).is_some_and(|e| e.virtual_group))
                .collect();
            let mut working = (**code).clone();
            if working.html.contains("data-d-vector-clip") {
                for &id in &dom_deleted {
                    if crate::document_vector_path(&working, id, crate::DocumentVector::Clip)?.is_some() {
                        working = crate::set_document_clip(&working, id, None)?;
                    }
                }
            }
            let removed_html = crate::code_index::remove_authored_elements(&working.html, &dom_deleted, &retained)?;
            let after = crate::code_index::clean_removed_code_with_source(&working, removed_html, &dom_deleted, source).map(|mut code|{
                crate::document_mask::cleanup_unused_modifier_rules(&mut code);code
            });
            return Ok((deleted, after));
        }
        let mut deleted = BTreeSet::new();
        for &id in ids {
            let element = find_element(&layout.elements(), id)
                .ok_or_else(|| Error("Choose the entire linked element to remove it.".into()))?;
            if layout.code().is_some() && !deleted.contains(&id) {
                collect_resolved_ids(self, std::slice::from_ref(element), &mut deleted);
            } else {
                deleted.insert(id);
            }
        }
        let code = if let Some(code) = layout.code() {
            let mut retained = BTreeSet::new();
            collect_resolved_ids(self, &layout.elements(), &mut retained);
            retained.retain(|id| !deleted.contains(id));
            let html = crate::code_index::remove_authored_elements(&code.html, &deleted, &retained)?;
            crate::code_index::clean_removed_code_with_source(code, html, &deleted, source)
        } else {
            None
        };
        Ok((deleted, code))
    }

    pub fn capture_authored_cut(
        &self, page_id: Uuid, size_id: Uuid, ids: &[Uuid],
    ) -> Result<Option<crate::Command>> {
        let layout = self.page(page_id)?.size(size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let Some(code) = layout.code() else { return Ok(None) };
        if !code.logical_groups().is_empty() {
            let index = code.layer_index()?;
            ensure(ids.iter().all(|&id| index.logical_members(id).is_none()
                && index.editor_parent(id) == index.get(id).and_then(|layer| layer.parent)),
                "Cut cannot yet preserve this logical group. No artwork was removed.")?;
        }
        let (deleted, Some(expected)) = self.plan_element_removal(layout, ids)? else {
            return Ok(None);
        };
        fn collect(
            elements: &[Element], parent: Option<Uuid>, page: Uuid, size: Uuid,
            deleted: &BTreeSet<Uuid>, insertions: &mut Vec<crate::CanvasInsertion>,
            pictures: &mut BTreeSet<Uuid>,
        ) {
            for (index, element) in elements.iter().enumerate() {
                if deleted.contains(&element.id) {
                    crate::project_assets::collect_element_pictures(std::slice::from_ref(element), pictures);
                    insertions.push(crate::CanvasInsertion {
                        page_id: page, size_id: Some(size), parent_id: parent, index,
                        elements: vec![element.clone()],
                    });
                } else {
                    collect(&element.children, Some(element.id), page, size, deleted, insertions, pictures);
                }
            }
        }
        let mut insertions = Vec::new();
        let mut ids = BTreeSet::new();
        collect(&layout.elements(), None, page_id, size_id, &deleted, &mut insertions, &mut ids);
        let mut remaining = BTreeSet::new();
        for file in [&expected.html, &expected.css, &expected.js] {
            crate::project_assets::collect_document_picture_ids(file, &mut remaining);
        }
        ids.extend(code.referenced_picture_ids().difference(&remaining).copied());
        let pictures: BTreeMap<Uuid, String> = ids.into_iter()
            .filter_map(|id| self.picture_uri(id).map(|uri| (id, uri.to_string())))
            .collect();
        ensure(pictures.len() <= crate::limits::MAX_IMPORTED_PICTURES
               && pictures.values().map(String::len).sum::<usize>() <= crate::limits::MAX_IMPORTED_PICTURE_TOTAL,
            "Cut fewer pictures at a time so the original artwork can be restored.")?;
        ensure(
            pictures.iter().all(|(&id, uri)| crate::project_assets::inline_image_id(uri) == id),
            "This selection includes an imported identity picture. Cutting it could lose the picture, so nothing was cut.",
        )?;
        let cut_draft = |before: &str, after: String| (before != after)
            .then(|| crate::CodeDraft { expected: after, text: before.to_owned() });
        Ok(Some(crate::Command::RestoreAuthoredCut {
            page_id, size_id, initialize_empty_layout: false, html: crate::CodeDraft { expected: expected.html, text: code.html.clone() },
            css: cut_draft(&code.css, expected.css),
            js: cut_draft(&code.js, expected.js),
            insertions, pictures, logical_groups: Default::default(), dormant_layers: Default::default(),
            private_layer_metadata: Default::default(),
        }))
    }

    pub fn capture_authored_copy(
        &self,
        targets: &[(Uuid, Uuid, Uuid)],
    ) -> Result<Option<serde_json::Value>> {
        self.capture_authored_copy_with_assets(targets, true)
    }

    pub(crate) fn capture_authored_copy_with_assets(
        &self, targets: &[(Uuid, Uuid, Uuid)], include_assets: bool,
    ) -> Result<Option<serde_json::Value>> {
        if targets.is_empty() {
            return Ok(None);
        }
        let recovered = targets.iter().any(|&(page, size, id)| {
            self.page(page).ok().and_then(|page| page.size(size)).and_then(|layout| layout.document_source())
                .is_some_and(|code| code.has_dormant_hook(id))
        });
        if recovered {
            let mut pictures = BTreeSet::new();
            let mut items = Vec::new();
            for &(source_page, source_size, source_id) in targets {
                let source = self.page(source_page)?.size(source_size)
                    .and_then(|layout| layout.document_source())
                    .and_then(|code| code.dormant_layers().get(&source_id))
                    .ok_or_else(|| Error("Copy complete recovered roots separately from visible artwork.".into()))?;
                let index = crate::LayerIndex::parse(&source.html)?;
                if include_assets {
                    crate::project_assets::collect_document_picture_ids(&source.html, &mut pictures);
                    crate::project_assets::collect_document_picture_ids(&source.css, &mut pictures);
                }
                items.push(AuthoredCopyItem {
                    source_page, source_size, source_id, element: None,
                    subtree_ids: index.document_order().iter().copied().collect(),
                    class_names: Default::default(), owned_clips: Default::default(),
                    markup: None, html_ids: Vec::new(), instance_css: Vec::new(), rest_priority_values: Default::default(),
                    shared_css: Vec::new(), inherited_vars: Default::default(), js_listeners: Vec::new(), dormant: Some(source.clone()),
                    attached_dormant: Default::default(), private_layer_metadata: Default::default(),
                });
            }
            let bundle = AuthoredCopyBundle { items, pictures: self.clipboard_picture_assets(pictures)?,
                logical_groups: Default::default(), group_parent_anchors:Default::default(),group_parent_deltas:Default::default() };
            return serde_json::to_value(bundle).map(Some)
                .map_err(|error| Error(format!("Could not copy recovered artwork: {error}")));
        }
        let mut items = Vec::new();
        let mut picture_ids = BTreeSet::new();
        let mut any_authored = false;
        let mut logical_groups = crate::LogicalGroups::new();
        let mut group_parent_anchors=BTreeMap::new();
        let mut roots = targets.to_vec();
        for &(page_id, size_id, root) in targets {
            let Some(code) = self.page(page_id)?.size(size_id).and_then(|l| l.document_source())
                .filter(|code| !code.logical_groups().is_empty()) else { continue };
            let index = code.layer_index()?;
            for id in index.editor_subtree(&[root])? {
                let Some(members) = index.logical_members(id) else { continue };
                logical_groups.insert(id, members.to_vec());
                roots.extend(members.iter().map(|&member| (page_id, size_id, member)));
            }
        }
        if !logical_groups.is_empty() {
            let (page, size, _) = targets[0];
            ensure(roots.iter().all(|&(p, s, _)| (p, s) == (page, size)),
                "Copy logical groups from one document layout at a time.")?;
            let code = self.page(page)?.size(size).and_then(|l| l.document_source())
                .ok_or_else(|| Error("This group no longer has source artwork.".into()))?;
            let index = code.layer_index()?;
            let root_ids: BTreeSet<_> = roots.iter().map(|&(_, _, id)| id).collect();
            roots = index.document_order().iter().copied().filter(|id| root_ids.contains(id)).filter(|id| {
                let mut parent = index.get(*id).and_then(|layer| layer.parent);
                while let Some(id) = parent {
                    if root_ids.contains(&id) { return false; }
                    parent = index.get(id).and_then(|layer| layer.parent);
                }
                true
            }).map(|id| (page, size, id)).collect();
            let dom_roots: Vec<Uuid> = roots
                .iter()
                .map(|&(_, _, id)| id)
                .filter(|id| !index.get(*id).is_some_and(|e| e.virtual_group))
                .collect();
            group_parent_anchors = copy_group_parent_anchors(&code.html, &dom_roots)?;
        }

        for (page_id, size_id, root_id) in roots {
            let layout = self
                .page(page_id)?
                .size(size_id)
                .ok_or_else(|| Error("This layout no longer exists.".into()))?;
            let element = find_element(&layout.elements(), root_id);
            let mut subtree_ids = if let Some(element) = element {
                if include_assets {
                    crate::project_assets::collect_element_pictures(
                        std::slice::from_ref(element), &mut picture_ids,
                    );
                }
                self.element_subtree_ids(root_id)
            } else if let Some(code) = layout.code() {
                let index = code.layer_index()?;
                document_subtree_ids(&index, &[root_id])?
            } else {
                return Err(Error("This layer no longer exists.".into()));
            };
            let mut markup = None;
            let mut html_ids = Vec::new();
            let mut instance_css = Vec::new();
            let mut rest_priority_values = BTreeMap::new();
            let mut shared_css = Vec::new();
            let mut inherited_vars = BTreeMap::new();
            let mut js_listeners = Vec::new();
            let mut owned_clips = BTreeMap::new();
            let mut class_names = BTreeSet::new();

            if let Some(code) = layout
                .code()
                .filter(|code| !code.html.trim().is_empty())
            {
                let doc = dom_query::Document::from(code.html.as_str());
                let selector = format!(r#"[data-d="{root_id}"],[data-desegnos-id="{root_id}"]"#);
                let found = doc.select(&selector).nodes().iter().copied().find(|node| {
                    !(node.node_name().as_deref() == Some("template")
                        && node.attr("data-desegnos-model").is_some())
                });
                if let Some(node) = found {
                    any_authored = true;
                    markup = crate::focused_page_html(&code.html, &[root_id]).first()
                        .map(|slice| slice.element.to_owned())
                        .or_else(|| Some(node.html().to_string()));
                    for root in std::iter::once(node).chain(node.descendants_it()) {
                        if root.is_element()
                            && let Some(id) = crate::layer_index::layer_hook(&root)?
                        {
                            subtree_ids.insert(id);
                        }
                    }
                    let mut id_set = BTreeSet::new();
                    collect_dom_hooks(node, &mut id_set, &mut class_names);
                    html_ids = id_set.iter().cloned().collect();
                    js_listeners = crate::authored_geometry::capture_element_js_listeners(
                        &code.js, &html_ids,
                    );
                    let mut clip_free_code = None;
                    if element.is_none() && code.html.contains("data-d-vector-clip") {
                        for &id in &subtree_ids {
                            if let Some(path) = crate::document_vector_path(code, id, crate::DocumentVector::Clip)? {
                                owned_clips.insert(id, path);
                                let mut source: crate::PageCode = clip_free_code.take().unwrap_or_else(|| (**code).clone());
                                remove_or_install_clip_on_copy(&mut source, id, None)?;
                                clip_free_code = Some(source);
                            }
                        }
                    }

                    let css = clip_free_code.as_ref().map_or(code.css.as_str(), |source| source.css.as_str());
                    let fill_overlay_blocks =
                        crate::document_fills::extract_fill_overlay_blocks_for_copy(css, &subtree_ids);
                    let mut authored_css = crate::document_mask::strip_modifier_rules_for_copy(
                        &crate::document_fills::strip_fill_overlay_blocks_for_copy(css, &subtree_ids),
                    );
                    instance_css.extend(fill_overlay_blocks);
                    for &id in &subtree_ids {
                        let values = crate::css_ast::rest_priority_override_values(css,id);
                        if !values.is_empty() {
                            for property in values.keys() {
                                authored_css=crate::css_ast::remove_rest_priority_override(&authored_css,id,property);
                            }
                            rest_priority_values.insert(id,values);
                        }
                    }
                    let mut css_sources = vec![authored_css.as_str()];
                    for (_, body_start, body_end, _) in
                        crate::code_index::find_inline_style_blocks(&code.html)
                    {
                        let body = &code.html[body_start..body_end];
                        if !body.trim().is_empty() {
                            css_sources.push(body);
                        }
                    }
                    for css_src in css_sources {
                        extract_scoped_css_for_copy(
                            css_src,
                            &subtree_ids,
                            &id_set,
                            &class_names,
                            &mut instance_css,
                            &mut shared_css,
                        );
                    }
                    inherited_vars = collect_inherited_vars_for_copy(
                        code,
                        f64::from(layout.width),
                        root_id,
                        markup.as_deref(),
                        &instance_css,
                        &shared_css,
                        &rest_priority_values,
                    );
                }
            }

            let is_virtual_group = logical_groups.contains_key(&root_id)
                && layout.document_source()
                    .and_then(|code| code.layer_index().ok())
                    .and_then(|idx| idx.get(root_id).cloned())
                    .is_some_and(|entry| entry.virtual_group);
            if is_virtual_group {
                any_authored = true;
                subtree_ids = BTreeSet::from([root_id]);
            }
            ensure(element.is_some() || markup.is_some() || is_virtual_group, "This artwork has no copyable document source.")?;
            if include_assets {
                for source in markup.iter().chain(&instance_css).chain(&shared_css)
                    .chain(rest_priority_values.values().flat_map(|props|props.values()))
                    .chain(js_listeners.iter().map(|(_, code)| code))
                {
                    crate::project_assets::collect_document_picture_ids(source, &mut picture_ids);
                }
            }
            let attached_dormant = layout.document_source().map_or_else(BTreeMap::new, |code| {
                code.dormant_layers().iter().filter(|(_, source)|
                    source.parent.is_some_and(|id| subtree_ids.contains(&id)))
                    .map(|(&id, source)| (id, source.clone())).collect()
            });
            if include_assets {
                for fragment in attached_dormant.values() {
                    crate::project_assets::collect_document_picture_ids(&fragment.html, &mut picture_ids);
                    crate::project_assets::collect_document_picture_ids(&fragment.css, &mut picture_ids);
                }
            }
            let private_layer_metadata = layout.document_source().map(|source|
                subtree_ids.iter().filter_map(|id| source.private_layer_metadata().get(id).cloned().map(|label| (*id, label)))
                    .collect()).unwrap_or_default();
            items.push(AuthoredCopyItem {
                source_page: page_id,
                source_size: size_id,
                source_id: root_id,
                element: element.cloned(),
                subtree_ids,
                class_names,
                owned_clips,
                markup,
                html_ids,
                instance_css,
                rest_priority_values,
                shared_css,
                inherited_vars,
                js_listeners,
                dormant: None,
                attached_dormant, private_layer_metadata,
            });
        }

        if !any_authored || items.is_empty() {
            return Ok(None);
        }

        let bundle = AuthoredCopyBundle { items, pictures: self.clipboard_picture_assets(picture_ids)?,
            logical_groups, group_parent_anchors,group_parent_deltas:Default::default() };
        serde_json::to_value(bundle)
            .map(Some)
            .map_err(|e| Error(format!("Could not serialize copied artwork: {e}")))
    }

    fn clipboard_picture_assets(&self, ids: BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, String>> {
        let pictures: BTreeMap<_, _> = ids.into_iter()
            .filter_map(|id| self.picture_uri(id).map(|uri| (id, uri.to_string())))
            .collect();
        ensure(pictures.len() <= crate::limits::MAX_IMPORTED_PICTURES
            && pictures.values().map(String::len).sum::<usize>() <= crate::limits::MAX_IMPORTED_PICTURE_TOTAL,
            "Copy fewer pictures at a time.")?;
        Ok(pictures)
    }

    pub(crate) fn document_reference_scope(
        &self, bundle: &serde_json::Value,
    ) -> Result<((Uuid,Uuid,Uuid),BTreeSet<Uuid>,BTreeSet<Uuid>)> {
        let decoded:AuthoredCopyBundle=serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The stored reference artwork could not be read.".into()))?;
        let [item]=decoded.items.as_slice() else {
            return Err(Error("This reference needs one document artwork root.".into()));
        };
        ensure(decoded.logical_groups.is_empty() && item.attached_dormant.is_empty()
            && item.dormant.is_none() && item.element.is_none() && decoded.pictures.is_empty(),
            "Choose a visible standalone layer rather than a flat group or recovered artwork.")?;
        let markup=item.markup.as_deref().ok_or_else(|| Error("The reference artwork has no markup.".into()))?;
        let index=crate::LayerIndex::parse(markup)?;
        ensure(index.roots()==[item.source_id] && !item.source_id.is_nil(),
            "The reference artwork has no unique source root.")?;
        let hooks:BTreeSet<_>=index.document_order().iter().copied().collect();
        ensure(hooks==item.subtree_ids,"The reference artwork's stored layer identity is inconsistent.")?;
        let mut pictures=BTreeSet::new();
        crate::project_assets::collect_document_picture_ids(markup,&mut pictures);
        for css in item.instance_css.iter().chain(&item.shared_css)
            .chain(item.rest_priority_values.values().flat_map(|props|props.values()))
        {
            crate::project_assets::collect_document_picture_ids(css,&mut pictures);
        }
        pictures.retain(|&id| self.has_picture(id));
        Ok(((item.source_page,item.source_size,item.source_id),hooks,pictures))
    }

    pub fn validate_authored_cut_snapshot(&self, saved: &serde_json::Value) -> Result<()> {
        let snapshot: AuthoredCopyBundle = serde_json::from_value(saved.clone())
            .map_err(|_| Error("The cut artwork could not be read. Cut it again.".into()))?;
        let targets = snapshot.items.iter()
            .map(|item| (item.source_page, item.source_size, item.source_id))
            .collect::<Vec<_>>();
        let mut source_snapshot=saved.clone();
        if let Some(object)=source_snapshot.as_object_mut(){object.remove("groupParentDeltas");}
        ensure(self.capture_authored_copy(&targets)?.as_ref() == Some(&source_snapshot),
            "The cut artwork changed after it was selected. Cut it again to keep the latest edits.")
    }

    pub fn authored_clipboard_is_document_only(&self, bundle: &serde_json::Value) -> bool {
        serde_json::from_value::<AuthoredCopyBundle>(bundle.clone()).is_ok_and(|bundle| {
            !bundle.items.is_empty() && bundle.items.iter().all(|entry| {
                entry.element.is_none()
                    && (entry.markup.is_some()
                        || entry.dormant.is_some()
                        || bundle.logical_groups.contains_key(&entry.source_id))
                    && self.page(entry.source_page).ok().and_then(|p| p.size(entry.source_size))
                        .is_some_and(|layout| layout.elements().is_empty())
            })
        })
    }

    pub fn authored_group_clipboard_motion_roots(&self,bundle:&serde_json::Value,page:Uuid,size:Uuid)
        -> Result<Option<BTreeMap<Uuid,Uuid>>>
    {
        let snapshot:AuthoredCopyBundle=serde_json::from_value(bundle.clone())
            .map_err(|_|Error("The copied artwork could not be read.".into()))?;
        if snapshot.logical_groups.is_empty()||!snapshot.items.iter().all(|item|
            (item.source_page,item.source_size)==(page,size)){return Ok(None);}
        let layout=self.page(page)?.size(size).filter(|layout|layout.document_source().is_some())
            .ok_or_else(||Error("The copied group no longer has a document.".into()))?;
        let code=layout.document_source().expect("validated layout");
        let index = code.layer_index()?;
        let roots: Vec<_> = snapshot.items.iter()
            .map(|item| item.source_id)
            .filter(|id| !index.get(*id).is_some_and(|e| e.virtual_group))
            .collect();
        let mut contexts = copy_group_parent_anchors(&code.html, &roots)?;
        contexts.retain(|id,_|!snapshot.logical_groups.contains_key(id)||
            !crate::document_hook_declares_no_box(code,*id,f64::from(layout.width)));
        Ok(Some(contexts))
    }

    pub fn authored_clipboard_selection(bundle: &serde_json::Value) -> Vec<Uuid> {
        let Ok(bundle) = serde_json::from_value::<AuthoredCopyBundle>(bundle.clone()) else {
            return vec![];
        };
        let members: BTreeSet<_> = bundle.logical_groups.values().flatten().copied().collect();
        bundle.items.into_iter().filter_map(|item|
            (!members.contains(&item.source_id)).then_some(item.source_id)
        ).collect()
    }

    pub(crate) fn move_document_clipboard(
        &mut self,
        bundle: &serde_json::Value,
        page: Uuid,
        size: Uuid,
        parent: Option<Uuid>,
        offset: [f64; 2],
    ) -> Result<()> {
        ensure(offset.iter().all(|value| value.is_finite()), "A clipboard move needs finite coordinates.")?;
        ensure(self.authored_clipboard_is_document_only(bundle),
            "This clipboard move contains legacy artwork.")?;
        self.validate_authored_cut_snapshot(bundle)?;
        let destination = self.page(page)?.size(size)
            .ok_or_else(|| Error("The paste layout no longer exists.".into()))?;
        if destination.document_source().is_none()
            && (!destination.elements().is_empty() || destination.code().is_some())
        {
            *self = crate::canvas_document::prepare_document_layout(self,page,size)?;
        }
        let destination = self.page(page)?.size(size)
            .ok_or_else(|| Error("The paste layout no longer exists.".into()))?;
        let snapshot: AuthoredCopyBundle = serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The cut artwork could not be read. Cut it again.".into()))?;
        if !snapshot.logical_groups.is_empty() && parent.is_none()
            && snapshot.items.iter().all(|item| (item.source_page, item.source_size) == (page, size))
        {
            if offset == [0., 0.] { return Ok(()); }
            let before = Rect { x: 0., y: 0., width: 1., height: 1. };
            let source = destination.document_source()
                .ok_or_else(|| Error("The cut document no longer exists.".into()))?;
            let width = f64::from(destination.width);
            let placements = snapshot.items.iter().filter(|item| {
                !snapshot.logical_groups.contains_key(&item.source_id)
                    || !crate::document_hook_declares_no_box(source, item.source_id, width)
            })
                .map(|item| {
                    let [x,y]=group_clipboard_delta(&snapshot.group_parent_deltas,item.source_id,offset)?;
                    Ok(crate::DocumentPlacement {
                        id:item.source_id,before,after:Rect{x,y,..before},
                    })
                }).collect::<Result<Vec<_>>>()?;
            let mut candidate = self.apply(self.revision, crate::Command::PlaceDocumentLayers {
                page_id: page, size_id: size, placements,
            })?;
            candidate.revision = self.revision;
            *self = candidate;
            return Ok(());
        }
        if destination.code().is_none_or(|code| code.html.trim().is_empty()) {
            crate::commands::initialize_new_document_layout(self, page, size)?;
        }
        let mut source_layouts: BTreeMap<(Uuid, Uuid), Vec<Uuid>> = BTreeMap::new();
        let mut moved_by_layout: BTreeMap<(Uuid, Uuid), BTreeSet<Uuid>> = BTreeMap::new();
        let mut same_layout_cascade = None;
        for item in &snapshot.items {
            source_layouts.entry((item.source_page, item.source_size)).or_default().push(item.source_id);
        }
        for ((from_page, from_size), ids) in source_layouts {
            let layout = self.page(from_page)?.size(from_size)
                .ok_or_else(|| Error("The cut layout no longer exists.".into()))?;
            let before = layout.code().cloned()
                .ok_or_else(|| Error("The cut document no longer exists.".into()))?;
            if snapshot.items.iter().all(|item| item.dormant.is_some()) {
                let mut layers = before.dormant_layers().clone();
                let mut deleted = BTreeSet::new();
                for id in ids {
                    let source = layers.remove(&id).ok_or_else(|| Error("This recovered layer moved before Paste.".into()))?;
                    let fragment = crate::LayerIndex::parse(&source.html)?;
                    ensure(!fragment.locked_by_ancestry(id), "Unlock this layer before moving it.")?;
                    deleted.extend(fragment.document_order());
                }
                let mut transaction = crate::DocTransaction::begin(&before);
                transaction.replace_dormant_layers(layers)?;
                self.commit_layout_document(from_page, from_size, &before, transaction)?;
                moved_by_layout.insert((from_page, from_size), deleted);
                continue;
            }
            let (deleted, after) = self.plan_element_removal(layout, &ids)?;
            let archived_ids = |layers: &mut crate::DormantLayers| -> Result<BTreeSet<Uuid>> {
                let moving: Vec<_> = layers.iter().filter(|(_, fragment)|
                    fragment.parent.is_some_and(|id| deleted.contains(&id))).map(|(&id, _)| id).collect();
                let mut ids = BTreeSet::new();
                for root in moving {
                    let fragment = layers.remove(&root).expect("looked up archive");
                    let index = crate::LayerIndex::parse(&fragment.html)?;
                    ensure(index.document_order().iter().all(|&id| !index.locked_by_ancestry(id)),
                        "Unlock the recovered artwork before moving its container.")?;
                    ids.extend(index.document_order());
                }
                Ok(ids)
            };
            let mut after = after.ok_or_else(|| Error("The cut artwork no longer exists.".into()))?;
            if (from_page, from_size) == (page, size) {
                same_layout_cascade = Some(AuthoredCascadeSnapshot::capture(
                    &before, f64::from(layout.width), deleted.clone(),
                ));
                let index = before.layer_index()?;
                let retained = index.document_order().iter().copied()
                    .filter(|id| !deleted.contains(id)).collect();
                after.html = crate::code_index::remove_authored_elements(&before.html, &deleted, &retained)?
                    .ok_or_else(|| Error("The cut artwork no longer exists.".into()))?;
                after.css = before.css.clone();
                after.js = before.js.clone();
            }
            if !snapshot.logical_groups.is_empty() {
                let stationary = before.layer_index()?.document_order().iter().copied()
                    .filter(|id| !deleted.contains(id)).collect();
                ensure_clipboard_stationary(&before, &after, f64::from(layout.width), stationary)?;
            }
            let mut transaction = crate::DocTransaction::begin(&before);
            let mut dormant = before.dormant_layers().clone();
            let moved_archive = archived_ids(&mut dormant)?;
            if !moved_archive.is_empty() {
                transaction.replace_dormant_layers(dormant)?;
            }
            transaction.replace_document(after);
            if !before.logical_groups().is_empty() {
                let mut groups = before.logical_groups().clone();
                groups.retain(|group, _| !deleted.contains(group));
                ensure(groups.values().flatten().all(|id| !deleted.contains(id)),
                    "Cut the entire logical group to keep its membership. No artwork was moved.")?;
                transaction.replace_logical_groups(groups)?;
            }
            self.commit_layout_document(from_page, from_size, &before, transaction)?;
            moved_by_layout.insert((from_page, from_size), deleted.into_iter().chain(moved_archive).collect());
        }
        let (commands, _) = self.plan_authored_clipboard(bundle, page, size, parent, offset, true)?;
        for (&(_, source_size), ids) in &moved_by_layout {
            if source_size == size { continue; }
            let notes = self.document_layer_notes.get_mut(&source_size).map_or_else(Vec::new, |source| {
                ids.iter().filter_map(|id| source.remove(id).map(|note| (*id, note))).collect::<Vec<_>>()
            });
            if !notes.is_empty() {
                self.document_layer_notes.entry(size).or_default().extend(notes);
            }
        }
        let moved = |from_page: Uuid, from_size: Option<Uuid>, id: Uuid| {
            moved_by_layout.iter().any(|(&(p, s), ids)| {
                (p, s) != (page, size)
                    && p == from_page && from_size.is_none_or(|layout| layout == s) && ids.contains(&id)
            })
        };
        for request in &mut self.requests {
            for target in &mut request.targets {
                if let crate::RequestTarget::Element { page: from_page, size: from_size, id } = target
                    && moved(*from_page, *from_size, *id)
                {
                    *from_page = page;
                    *from_size = Some(size);
                }
            }
        }
        for pointer in &mut self.pointers {
            if let crate::PointerSource::Element { page_id, size_id, element_id } = &mut pointer.from
                && moved(*page_id, *size_id, *element_id)
            {
                *page_id = page;
                *size_id = Some(size);
            }
            if let crate::PointerTarget::Element { page_id, size_id, element_id } = &mut pointer.to
                && moved(*page_id, *size_id, *element_id)
            {
                *page_id = page;
                *size_id = Some(size);
            }
        }
        let [paste]: [crate::Command; 1] = commands.try_into()
            .map_err(|_| Error("The document move could not be prepared atomically.".into()))?;
        let mut pasted = self.apply(self.revision, paste)?;
        if let Some(cascade) = same_layout_cascade {
            let before = pasted.page(page)?.size(size).and_then(|size| size.code().cloned())
                .ok_or_else(|| Error("The destination document no longer exists.".into()))?;
            let mut after = (*before).clone();
            cascade.preserve_after_reparent(&mut after);
            let mut transaction = crate::DocTransaction::begin(&before);
            transaction.replace_document(after);
            pasted.commit_layout_document(page, size, &before, transaction)?;
        }
        pasted.revision = self.revision;
        *self = pasted;
        Ok(())
    }

    pub fn plan_authored_paste(
        &self,
        bundle: &serde_json::Value,
        target_page_id: Uuid,
        target_size_id: Uuid,
        target_parent_id: Option<Uuid>,
        offset: f64,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard(bundle, target_page_id, target_size_id, target_parent_id, [offset, offset], false)
    }

    pub fn plan_authored_cut_paste(
        &self,
        bundle: &serde_json::Value,
        target_page_id: Uuid,
        target_size_id: Uuid,
        target_parent_id: Option<Uuid>,
        offset: f64,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard(bundle, target_page_id, target_size_id, target_parent_id, [offset, offset], true)
    }

    pub fn plan_authored_cut_paste_at(
        &self, bundle: &serde_json::Value, page: Uuid, size: Uuid, parent: Option<Uuid>,
        offset: [f64; 2],
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard(bundle, page, size, parent, offset, true)
    }

    pub fn plan_authored_paste_at(
        &self, bundle: &serde_json::Value, page: Uuid, size: Uuid, parent: Option<Uuid>,
        offset: [f64; 2],
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard(bundle, page, size, parent, offset, false)
    }

    pub(crate) fn plan_authored_paste_at_page_root(
        &self,
        bundle: &serde_json::Value,
        page: Uuid,
        size: Uuid,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard_with_placement(bundle, page, size, None, [0., 0.], false, true)
    }

    pub fn authored_clipboard_uses_flow_layout(&self, bundle: &serde_json::Value) -> bool {
        let Ok(parsed) = serde_json::from_value::<AuthoredCopyBundle>(bundle.clone()) else {
            return false;
        };
        if parsed.items.is_empty() {
            return false;
        }
        let mut saw_markup = false;
        for item in &parsed.items {
            if item.element.is_some() {
                return false;
            }
            let Some(markup) = item.markup.as_deref() else {
                continue;
            };
            saw_markup = true;
            let live_source = self
                .page(item.source_page)
                .ok()
                .and_then(|p| p.size(item.source_size))
                .and_then(|s| s.document_source().map(|code| (code.clone(), f64::from(s.width))))
                .filter(|(code, _)| {
                    code.layer_index()
                        .is_ok_and(|idx| idx.get(item.source_id).is_some())
                });
            let (code, width) = match live_source {
                Some(pair) => pair,
                None => {
                    let mut combined_css = String::new();
                    for rule in item.shared_css.iter().chain(item.instance_css.iter()) {
                        combined_css.push_str(rule);
                        combined_css.push('\n');
                    }
                    (
                        crate::SharedPageCode::new(crate::PageCode {
                            html: markup.to_owned(),
                            css: combined_css,
                            js: String::new(),
                        }),
                        1440.0,
                    )
                }
            };
            let lens = crate::CascadeLens::for_project(self, &code, width);
            let is_out_of_flow = lens
                .get(item.source_id, crate::CascadeState::Default, "position")
                .is_some_and(|decl| {
                    matches!(
                        decl.resolved_value.trim().to_ascii_lowercase().as_str(),
                        "absolute" | "fixed"
                    )
                });
            if is_out_of_flow {
                return false;
            }
        }
        saw_markup
    }

    fn plan_authored_clipboard(
        &self,
        bundle: &serde_json::Value,
        target_page_id: Uuid,
        target_size_id: Uuid,
        target_parent_id: Option<Uuid>,
        offset: [f64; 2],
        preserve_document_ids: bool,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        self.plan_authored_clipboard_with_placement(
            bundle,
            target_page_id,
            target_size_id,
            target_parent_id,
            offset,
            preserve_document_ids,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_authored_clipboard_with_placement(
        &self,
        bundle: &serde_json::Value,
        target_page_id: Uuid,
        target_size_id: Uuid,
        target_parent_id: Option<Uuid>,
        offset: [f64; 2],
        preserve_document_ids: bool,
        force_page_root: bool,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        ensure(offset.iter().all(|value| value.is_finite()), "A clipboard move needs finite coordinates.")?;
        let mut bundle: AuthoredCopyBundle = serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The copied artwork could not be read. Copy it again.".into()))?;
        ensure(!bundle.items.is_empty(), "There is no copied artwork to paste.")?;
        bundle.pictures.retain(|&id, uri| self.picture_uri(id).as_deref() != Some(uri.as_str()));

        let target_layout = self
            .page(target_page_id)?
            .size(target_size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let had_code = target_layout.code().is_some();
        let original_code = target_layout.code().cloned();
        let mut next_code = match original_code.as_deref() {
            Some(code) => code.clone(),
            None if target_layout.elements().is_empty() =>
                crate::canvas_document::new_document_source(self,target_page_id,target_size_id)?.into_inner(),
            None => crate::generate_layout_code(self,target_page_id,target_size_id)?,
        };

        if bundle.items.iter().any(|item| item.dormant.is_some()) {
            ensure(target_parent_id.is_none() && target_layout.elements().is_empty()
                && bundle.logical_groups.is_empty() && bundle.items.iter().all(|item| item.dormant.is_some()),
                "Paste recovered roots into a standalone layout, separately from visible artwork.")?;
            return self.plan_dormant_paste(bundle, target_page_id, target_size_id, original_code, next_code, preserve_document_ids);
        }
        let has_groups = !bundle.logical_groups.is_empty();
        let has_archive = bundle.items.iter().any(|item| !item.attached_dormant.is_empty());
        if has_archive {
            ensure(target_layout.elements().is_empty()
                && (target_layout.code().is_none() || target_layout.document_source().is_some())
                && bundle.items.iter().all(|item| item.element.is_none() && item.markup.is_some()),
                "Paste containers with recovered children into a document layout.")?;
        }
        let copies_private_layer_metadata = bundle.items.iter().any(|item| !item.private_layer_metadata.is_empty());
        if copies_private_layer_metadata {
            ensure(target_layout.elements().is_empty() &&
                (target_layout.document_source().is_some() || original_code.is_none())
                && bundle.items.iter().all(|item| {
                    item.element.is_none()
                        && (item.markup.is_some() || bundle.logical_groups.contains_key(&item.source_id))
                }),
                "Paste artwork with private layer metadata into a document layout.")?;
        }
        let empty_baseline = (original_code.is_none() && target_layout.elements().is_empty()
            && (!bundle.pictures.is_empty() || has_groups || has_archive || copies_private_layer_metadata)).then(|| crate::SharedPageCode::new(next_code.clone()));
        let initialize_empty_layout = empty_baseline.is_some();
        let mut used_html_ids = collect_all_html_ids(&next_code.html);
        if has_archive && let Some(code) = &original_code {
            for source in code.dormant_layers().values() {
                used_html_ids.extend(collect_all_html_ids(&source.html));
            }
        }
        let mut new_dormant = crate::DormantLayers::new();
        let mut grouped_uuids = BTreeMap::new();
        let mut grouped_html_ids = BTreeMap::new();
        let mut grouped_parent_keys=BTreeMap::new();
        let mut grouped_after=BTreeMap::new();
        let mut new_groups = crate::LogicalGroups::new();
        let mut measured_group_offsets = Vec::new();
        let mut hidden_by_group = BTreeSet::new();
        if has_groups {
            ensure(target_layout.elements().is_empty() &&
                (target_layout.code().is_none() || target_layout.document_source().is_some()) &&
                bundle.items.iter().all(|item| {
                    item.element.is_none()
                        && (item.markup.is_some() || bundle.logical_groups.contains_key(&item.source_id))
                }),
                "Paste logical groups into standalone document artwork.")?;
            let occupied = original_code.as_ref().map(|code| code.layer_index()).transpose()?;
            for item in &bundle.items {
                for id in item.subtree_ids.iter().copied().chain([item.source_id]).collect::<BTreeSet<_>>() {
                    let new = if preserve_document_ids { id } else { Uuid::new_v4() };
                    ensure(grouped_uuids.insert(id, new).is_none()
                        && !occupied.as_ref().is_some_and(|index| index.get(new).is_some()),
                        "The pasted group has overlapping document hooks.")?;
                }
                let new_root = grouped_uuids[&item.source_id];
                for old_id in &item.html_ids {
                    ensure(!grouped_html_ids.contains_key(old_id), "Copied group IDs are ambiguous.")?;
                    let candidate = reserve_clipboard_html_id(&mut used_html_ids, old_id, new_root);
                    grouped_html_ids.insert(old_id.clone(), candidate);
                }
                for id in item.owned_clips.keys() {
                    if let Some(new) = grouped_uuids.get(id) {
                        grouped_html_ids.insert(format!("d-clip-{id}"), format!("d-clip-{new}"));
                    }
                }
            }
            let remap = |id| grouped_uuids.get(id).copied()
                .ok_or_else(|| Error("The clipboard is missing a group fragment.".into()));
            for (group, members) in &bundle.logical_groups {
                let mapped = members.iter().map(remap).collect::<Result<Vec<_>>>()?;
                hidden_by_group.extend(mapped.iter().copied());
                new_groups.insert(remap(group)?, mapped);
            }
            let roots: Vec<_> = bundle.items.iter()
                .filter(|item| item.markup.is_some())
                .map(|item| item.source_id)
                .collect();
            let root_ids: BTreeSet<_> = roots.iter().copied().collect();
            let parent_receipt=&bundle.group_parent_anchors;
            ensure(parent_receipt.is_empty() || parent_receipt.keys().copied().collect::<BTreeSet<_>>()==root_ids
                && parent_receipt.values().all(|key|parent_receipt.get(key)==Some(key)),
                "The clipboard has inconsistent group source parents.")?;
            let same_scope=target_parent_id.is_none()&&bundle.items.iter().all(|item|
                (item.source_page,item.source_size)==(target_page_id,target_size_id));
            let spans_contexts=parent_receipt.values().copied().collect::<BTreeSet<_>>().len()>1;
            if same_scope {
                match copy_group_parent_anchors(&next_code.html,&roots) {
                    Ok(anchors)=>{
                        grouped_parent_keys=anchors;
                        grouped_after=grouped_parent_keys.values().copied().map(|id|(id,id)).collect();
                    }
                    Err(error) if spans_contexts=>return Err(error),
                    Err(_)=>{}
                }
            }else{
                ensure(!spans_contexts,
                    "This group uses different authored containers. Paste it in its original layout to preserve their appearance.")?;
            }
        }
        let mut pasted_private_layer_metadata = BTreeMap::new();
        let mut pasted_elements = Vec::with_capacity(bundle.items.len());
        let mut pasted_root_ids = Vec::with_capacity(bundle.items.len());
        let mut render_with_pictures = None;
        if !bundle.pictures.is_empty() && bundle.items.iter().any(|item| item.markup.is_none()) {
            let mut render = self.clone();
            render.store_pasted_pictures(bundle.pictures.clone())?;
            render_with_pictures = Some(render);
        }

        for item in bundle.items {
            let same_layout =
                item.source_page == target_page_id && item.source_size == target_size_id;
            let mut element = item.element;
            let mut uuid_map = BTreeMap::new();
            let pure_markup = element.is_none();
            if !preserve_document_ids && let Some(element) = &mut element {
                renew_copied_element_ids(element, &mut uuid_map);
            }
            for id in item.subtree_ids.iter().copied().chain([item.source_id]) {
                uuid_map.entry(id).or_insert_with(|| {
                    if preserve_document_ids { id } else { Uuid::new_v4() }
                });
            }
            let uuid_map = if has_groups { &grouped_uuids } else { &uuid_map };
            let new_root_id = uuid_map[&item.source_id];
            for (id, label) in &item.private_layer_metadata {
                ensure(item.subtree_ids.contains(id), "Copied layer metadata does not belong to the copied artwork.")?;
                let fresh = uuid_map.get(id).ok_or_else(|| Error("Copied layer metadata lost its new hook.".into()))?;
                ensure(pasted_private_layer_metadata.insert(*fresh, label.clone()).is_none(),
                    "Copied layer metadata was assigned twice.")?;
            }
            let before_rect = element.as_ref().map(|el| el.rect).unwrap_or(Rect {
                x: 0., y: 0., width: 1., height: 1.,
            });
            let item_offset=if has_groups&&same_layout&&target_parent_id.is_none()
                && !bundle.group_parent_deltas.is_empty()
                && !(bundle.logical_groups.contains_key(&item.source_id)
                    && original_code.as_ref().is_some_and(|code|
                        crate::document_hook_declares_no_box(code,item.source_id,f64::from(target_layout.width))))
            {
                group_clipboard_delta(&bundle.group_parent_deltas,item.source_id,offset)?
            }else{offset};
            let after_rect = Rect { x: before_rect.x + item_offset[0], y: before_rect.y + item_offset[1], ..before_rect };
            if let Some(element) = &mut element {
                element.rect = after_rect;
            }

            let mut html_id_map = BTreeMap::new();
            if !has_groups {
                for old_id in &item.html_ids {
                    let candidate = reserve_clipboard_html_id(&mut used_html_ids, old_id, new_root_id);
                    html_id_map.insert(old_id.clone(), candidate);
                }
                for id in item.owned_clips.keys() {
                    if let Some(new) = uuid_map.get(id) {
                        html_id_map.insert(format!("d-clip-{id}"), format!("d-clip-{new}"));
                    }
                }
            }
            let html_id_map = if has_groups { &grouped_html_ids } else { &html_id_map };
            for (root, fragment) in item.attached_dormant {
                let parent = fragment.parent.and_then(|parent| uuid_map.get(&parent).copied())
                    .ok_or_else(|| Error("A copied recovered child is missing its document parent.".into()))?;
                let (new_root, fragment) = remap_recovered_clipboard_fragment(
                    root, fragment, Some(parent), preserve_document_ids, uuid_map, html_id_map, &mut used_html_ids,
                )?;
                ensure(new_dormant.insert(new_root, fragment).is_none(),
                    "The clipboard repeats a recovered child.")?;
            }
            let has_markup = item.markup.is_some();
            let is_virtual_group = has_groups
                && !has_markup
                && element.is_none()
                && bundle.logical_groups.contains_key(&item.source_id);
            if is_virtual_group {
                if !hidden_by_group.contains(&new_root_id) {
                    pasted_root_ids.push(new_root_id);
                }
                continue;
            }
            let snippet = match item.markup {
                Some(raw_html) => {
                    let mut remapped = remap_copied_html(&raw_html, uuid_map, html_id_map);
                    if remapped.contains(crate::DOCUMENT_COMPONENT_ATTR)
                        && let Ok(parsed) = crate::SharedPageCode::new(crate::PageCode {
                            html: remapped.clone(),
                            css: String::new(),
                            js: String::new(),
                        })
                        .layer_index()
                    {
                        let dom = dom_query::Document::from(remapped.as_str());
                        for &layer_id in parsed.document_order() {
                            let comp = dom
                                .select(&format!(r#"[data-d="{layer_id}"]"#))
                                .nodes()
                                .first()
                                .and_then(|n| n.attr(crate::DOCUMENT_COMPONENT_ATTR))
                                .map(|s| s.to_string());
                            if let Some(comp) = comp
                                && Uuid::parse_str(&comp)
                                    .ok()
                                    .is_none_or(|def_id| !self.linked.contains_key(&def_id))
                            {
                                if let Ok(cleaned) = crate::code_index::patch_layer_attributes(
                                    &remapped,
                                    layer_id,
                                    &[
                                        (crate::DOCUMENT_COMPONENT_ATTR, None),
                                        (crate::DOCUMENT_COMPONENT_OVERRIDE_ATTR, None),
                                    ],
                                ) {
                                    remapped = cleaned;
                                }
                                if let Ok(sub) = parsed.editor_subtree(&[layer_id]) {
                                    for child_id in sub {
                                        if let Ok(cleaned) = crate::code_index::patch_layer_attributes(
                                            &remapped,
                                            child_id,
                                            &[(crate::DOCUMENT_COMPONENT_SLOT_ATTR, None)],
                                        ) {
                                            remapped = cleaned;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    remapped
                }
                None => {
                    let draft = element.as_ref().ok_or_else(|| Error("The copied layer has no artwork.".into()))?;
                    let parent_layout = match target_parent_id {
                        Some(id) if target_layout.document_source().is_some() =>
                            crate::document_layers::editor_document_layer(self, target_layout, id)?.layout,
                        Some(id) => find_element(&target_layout.elements(), id)
                            .ok_or_else(|| Error("This paste destination no longer exists.".into()))?
                            .layout.clone(),
                        None => ElementLayout::Free,
                    };
                    let render = render_with_pictures.as_ref().unwrap_or(self);
                    let (fragment, css) = crate::web_codegen::document_insert_fragment(
                        render, render.page(target_page_id)?, &next_code,
                        std::slice::from_ref(draft), &parent_layout,
                    )?;
                    append_css_block(&mut next_code.css, &css);
                    fragment.trim().to_owned()
                }
            };
            let group_parent_key=grouped_parent_keys.get(&item.source_id).copied();
            let after_source = if force_page_root {
                None
            } else if has_groups {
                group_parent_key.and_then(|key|grouped_after.get(&key).copied())
            } else if same_layout && target_parent_id.is_none() {
                Some(item.source_id)
            } else {
                None
            };
            if pure_markup && let Some(parent) = target_parent_id {
                let found = crate::focused_page_html(&next_code.html, &[parent]);
                ensure(found.len() == 1, "The paste destination no longer exists in this document.")?;
            }
            if force_page_root && target_parent_id.is_none() {
                insert_at_end_of_page_root(&mut next_code.html, &snippet);
            } else {
                insert_pasted_html_snippet(&mut next_code.html, &snippet, after_source, target_parent_id);
            }
            crate::document_mask::install_copied_modifier_rules(&mut next_code,&snippet);
            if let Some(key)=group_parent_key {
                ensure(after_source.is_some_and(|anchor|
                    copy_group_parent_anchors(&next_code.html,&[anchor,new_root_id]).is_ok_and(|parents|
                        parents.get(&anchor)==parents.get(&new_root_id))),
                    "A copied group fragment lost its original author container.")?;
                grouped_after.insert(key,new_root_id);
            }
            if pure_markup || !has_markup {
                let index = crate::LayerIndex::parse(&next_code.html)?;
                let pasted = index.get(new_root_id)
                    .ok_or_else(|| Error("The browser cannot insert this copied layer at the destination.".into()))?;
                ensure(target_parent_id.is_none() || pasted.parent == target_parent_id,
                    "The browser moved this copied artwork out of the selected parent.")?;
            }

            let reuse_source = pure_markup && preserve_document_ids && same_layout;
            ensure(!reuse_source || html_id_map.iter().all(|(old, new)| old == new),
                "An authored HTML ID is ambiguous. Rename it before moving this artwork.")?;
            for rule in item.instance_css.iter().filter(|_| !reuse_source) {
                let remapped = crate::document_fills::remap_fill_overlay_block(rule, uuid_map)
                    .or_else(|| crate::document_stack::remap_stack_copy_for_destination(rule,uuid_map,&next_code.html))
                    .unwrap_or_else(||remap_copied_css(rule, uuid_map, html_id_map));
                if !remapped.trim().is_empty() {
                    append_css_block(&mut next_code.css, &remapped);
                }
            }

            if !reuse_source {
                for (old, path) in &item.owned_clips {
                    if let Some(new) = uuid_map.get(old) {
                        remove_or_install_clip_on_copy(&mut next_code, *new, Some(path))?;
                    }
                }
            }

            if !same_layout || !had_code || (pure_markup && !reuse_source) {
                if !item.inherited_vars.is_empty() && (!same_layout || !had_code) {
                    let mut decls = String::new();
                    for (var_name, var_val) in &item.inherited_vars {
                        decls.push_str(&format!("  {var_name}: {var_val};\n"));
                    }
                    append_css_block(
                        &mut next_code.css,
                        &format!(
                            "[data-d=\"{new_root_id}\"], [data-desegnos-id=\"{new_root_id}\"] {{\n{decls}}}"
                        ),
                    );
                }
                for rule in &item.shared_css {
                    let trimmed = rule.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if pure_markup {
                        if same_layout && original_code.as_ref().is_some_and(|active| {
                            shared_rule_has_live_class(trimmed, active, &item.class_names)
                        }) {
                            continue;
                        }
                        let remapped = remap_copied_css(trimmed, uuid_map, html_id_map);
                        let old_keyframes = trimmed.split_once('{').map(|(head, _)| head.trim())
                            .filter(|head| head.starts_with("@keyframes ") || head.starts_with("@-webkit-keyframes "));
                        if let Some(keyframes) = old_keyframes {
                            if next_code.css.contains(&remapped) {
                                continue;
                            }
                            let conflicts = crate::page_code::scan_blocks(&next_code.css).iter().any(|rule| {
                                next_code.css[rule.header_start..rule.header_end].trim() == keyframes
                            });
                            if same_layout && conflicts { continue; }
                            ensure(!conflicts, "The destination already uses the same animation name. Rename it in Code before pasting.")?;
                            append_css_block(&mut next_code.css, &remapped);
                        } else {
                            let scoped = include_scope_root(&remapped);
                            append_css_block(&mut next_code.css, &format!(
                                r#"@scope ([data-d="{new_root_id}"], [data-desegnos-id="{new_root_id}"]) {{
{scoped}
}}"#
                            ));
                        }
                    } else if !next_code.css.contains(trimmed) {
                        append_css_block(&mut next_code.css, trimmed);
                    }
                }
            }

            if !reuse_source {
                for (old,values) in &item.rest_priority_values {
                    let id = uuid_map.get(old).copied().ok_or_else(||Error("A copied style lost its document layer.".into()))?;
                    for (property,value) in values {
                        let value=remap_css_fragment_urls(value,html_id_map);
                        let result=crate::CascadeWriter::write_scoped_property(
                            &next_code.html,&next_code.css,id,f64::from(target_layout.width),
                            crate::CascadeState::Default,property,&value,
                        );
                        ensure(result.verified,"This copied style cannot preserve its authored interactions in the destination.")?;
                        next_code.css=result.css;
                    }
                }
            }

            if offset != [0., 0.] && has_markup {
                if has_groups {
                    measured_group_offsets.push(crate::DocumentPlacement {
                        id: new_root_id, before: before_rect, after: after_rect,
                    });
                } else {
                    let placed = crate::authored_geometry::place_in_document(
                        &mut next_code, new_root_id, before_rect, after_rect,
                        f64::from(target_layout.width), pure_markup,
                    );
                    if pure_markup {
                        placed?;
                    }
                }
            }

            for (old_id, stmt_js) in item.js_listeners.iter().filter(|_| !reuse_source) {
                if let Some(new_id) = html_id_map.get(old_id)
                {
                    let remapped = if has_groups {
                        crate::authored_geometry::remap_group_listener_ids(stmt_js, html_id_map)
                            .ok_or_else(|| Error("A copied group listener could not be remapped safely. Copy nothing and edit it in Code first.".into()))?
                    } else if let Some(remapped) = crate::authored_geometry::remap_element_js_listener(
                        stmt_js, old_id, new_id,
                    ) {
                        remapped
                    } else { continue };

                    let trimmed = remapped.trim();
                    if !trimmed.is_empty() && !next_code.js.contains(trimmed) {
                        if next_code.js.trim().is_empty() {
                            next_code.js = trimmed.trim_start_matches(';').to_owned();
                        } else if let Ok(updated) =
                            crate::authored_geometry::bind_before_page_script(
                                &next_code.js,
                                &remapped,
                            )
                        {
                            next_code.js = updated;
                        } else {
                            if !next_code.js.ends_with('\n') {
                                next_code.js.push('\n');
                            }
                            next_code.js.push_str(trimmed);
                        }
                    }
                }
            }

            if !hidden_by_group.contains(&new_root_id) {
                pasted_root_ids.push(new_root_id);
            }
            if let Some(element) = element {
                pasted_elements.push(element);
            }
        }

        if next_code.html.contains("data-d-mask") {
            let index=crate::LayerIndex::parse(&next_code.html)?;
            let roots=index.editor_subtree(&pasted_root_ids)?;
            let lens=crate::CascadeLens::new(&next_code.html,&next_code.css,f64::from(target_layout.width));
            for group in roots.iter().filter(|id|index.get(**id).is_some_and(|entry|entry.mask_frame)){
                ensure(lens.get(*group,crate::CascadeState::Default,"clip-path").is_some_and(|d|d.resolved_value.contains(&format!("d-clip-{group}"))),
                    "A different mask rule in the destination would change copied artwork.")?;
                if let Some(source)=crate::mask_source(&next_code,*group){
                    crate::document_mask::verify_mask_source(&next_code,source,f64::from(target_layout.width))?;
                }
            }
        }

        if has_groups {
            let width = f64::from(target_layout.width);
            let assembled = crate::SharedPageCode::new(next_code.clone());
            measured_group_offsets.retain(|change| !new_groups.contains_key(&change.id)
                || !crate::document_hook_declares_no_box(&assembled, change.id, width));
            for change in &measured_group_offsets {
                crate::authored_geometry::place_in_document(
                    &mut next_code, change.id, change.before, change.after, width, true,
                )?;
            }
            if let Some(before) = &original_code {
                let stationary = before.layer_index()?.document_order().iter().copied().collect();
                ensure_clipboard_stationary(before, &next_code, f64::from(target_layout.width), stationary)?;
            }
            let mut metadata = original_code.as_ref().map(|code| code.private_layer_metadata().clone()).unwrap_or_default();
            metadata.extend(pasted_private_layer_metadata.clone());
            let mut validate = original_code.as_ref().map(|code| code.logical_groups().clone()).unwrap_or_default();
            validate.extend(new_groups.clone());
            let grouped = crate::SharedPageCode::new(next_code.clone()).with_editor_metadata(validate, metadata)?;
            crate::authored_geometry::verify_document_placements(
                &grouped, &measured_group_offsets, f64::from(target_layout.width),
            )?;
        }

        let insert_index = match target_parent_id {
            Some(pid) => find_element(&target_layout.elements(), pid)
                .map(|el| el.children.len())
                .unwrap_or(0),
            None => target_layout.elements().len(),
        };
        let insertion = crate::CanvasInsertion {
            page_id: target_page_id,
            size_id: Some(target_size_id),
            parent_id: target_parent_id,
            index: insert_index,
            elements: pasted_elements,
        };

        let document_only = insertion.elements.is_empty();
        let commands = if let Some(existing) = original_code.or(empty_baseline.filter(|_| document_only)) {
            let existing = existing.into_inner();
            let css_draft = (existing.css != next_code.css).then(|| crate::CodeDraft {
                expected: existing.css,
                text: next_code.css,
            });
            let js_draft = (existing.js != next_code.js).then(|| crate::CodeDraft {
                expected: existing.js,
                text: next_code.js,
            });
            vec![crate::Command::RestoreAuthoredCut {
                page_id: target_page_id,
                size_id: target_size_id,
                initialize_empty_layout: document_only && initialize_empty_layout,
                html: crate::CodeDraft {
                    expected: existing.html,
                    text: next_code.html,
                },
                css: css_draft,
                js: js_draft,
                insertions: if document_only { vec![] } else { vec![insertion] },
                pictures: bundle.pictures,
                logical_groups: new_groups,
                dormant_layers: new_dormant,
                private_layer_metadata: pasted_private_layer_metadata,
            }]
        } else if document_only {
            ensure(bundle.pictures.is_empty(), "Copy the document’s pictures into the target first.")?;
            vec![crate::Command::SetLayoutCode {
                page_id: target_page_id,
                size_id: target_size_id,
                code: next_code,
            }]
        } else {
            vec![
                crate::Command::PasteCanvas {
                    insertions: vec![insertion],
                    reference: Vec::new(),
                    requests: Vec::new(),
                    pictures: bundle.pictures,
                },
                crate::Command::SetLayoutCode {
                    page_id: target_page_id,
                    size_id: target_size_id,
                    code: next_code,
                },
            ]
        };

        Ok((commands, pasted_root_ids))
    }

    pub(crate) fn removal_layout(
        &self, page_id: Uuid, ids: &[Uuid],
    ) -> Result<Uuid> {
        match self.edit_layout_id(page_id, None, ids.iter().copied()) {
            Ok(size) => Ok(size),
            Err(legacy_error) => {
                let mut owners = self.page(page_id)?.sizes.iter().filter(|layout| {
                    layout.elements().is_empty() && layout.code()
                        .and_then(|doc| doc.layer_index().ok())
                        .is_some_and(|index| ids.iter().all(|&id| index.get(id).is_some()))
                });
                let Some(owner) = owners.next().filter(|_| owners.next().is_none()) else {
                    return Err(legacy_error);
                };
                Ok(owner.id)
            }
        }
    }

    pub(crate) fn remove_document_layers(&mut self, page: Uuid, size: Uuid, ids: &[Uuid]) -> Result<()> {
        ensure(!ids.is_empty(), "Choose a layer to remove.")?;
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        ensure(ids.iter().all(|&id| Self::document_layout_has_layer(layout, id)),
            "Choose layers in the same document layout.")?;
        let before = layout.code().cloned().expect("document layout");
        let (deleted, after) = self.plan_element_removal(layout, ids)?;
        let after = after.ok_or_else(|| Error("The selected artwork could not be removed.".into()))?;
        let mut transaction = crate::DocTransaction::begin(&before);
        if !before.dormant_layers().is_empty() {
            let mut dormant = before.dormant_layers().clone();
            for (&id, source) in &dormant {
                if source.parent.is_some_and(|parent| deleted.contains(&parent)) {
                    let archived = crate::LayerIndex::parse(&source.html)?;
                    ensure(!archived.locked_by_ancestry(id) && archived.document_order().iter()
                        .all(|&id| !archived.locked_by_ancestry(id)),
                        "Unlock the recovered artwork before removing its container.")?;
                }
            }
            dormant.retain(|_, source| source.parent.is_none_or(|parent| !deleted.contains(&parent)));
            transaction.replace_dormant_layers(dormant)?;
        }
        transaction.replace_document(after);
        if !before.logical_groups().is_empty() {
            let mut groups = before.logical_groups().clone();
            groups.retain(|group, members| {
                members.retain(|member| !deleted.contains(member));
                !deleted.contains(group) && !members.is_empty()
            });
            let mut metadata = before.private_layer_metadata().clone();
            metadata.retain(|id, _| !deleted.contains(id));
            transaction.replace_logical_groups_and_metadata(groups, metadata)?;
        }
        self.commit_layout_document(page, size, &before, transaction)?;
        self.prune_requests();
        Ok(())
    }

    fn plan_dormant_paste(
        &self, bundle: AuthoredCopyBundle, page: Uuid, size: Uuid,
        original: Option<crate::SharedPageCode>, initial: crate::PageCode, preserve_ids: bool,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        let mut ordinal = if let Some(code) = &original {
            let live = code.layer_index()?.roots().len();
            live.max(code.dormant_layers().values().map(|source| source.order).max()
                .map_or(0, |index| index.saturating_add(1)))
        } else {
            0
        };
        let mut dormant = crate::DormantLayers::new();
        let mut roots = Vec::new();
        for item in bundle.items {
            let source = item.dormant.ok_or_else(|| Error("This recovered fragment is missing.".into()))?;
            let index = crate::LayerIndex::parse(&source.html)?;
            ensure(index.roots() == [item.source_id],
                "The recovered clipboard artwork does not match its saved source.")?;
            let ids = index.document_order().iter().map(|&id| {
                (id, if preserve_ids { id } else { Uuid::new_v4() })
            }).collect::<BTreeMap<_, _>>();
            let root = ids[&item.source_id];
            let (html, css) = if preserve_ids {
                (source.html, source.css)
            } else {
                let existing = collect_all_html_ids(&source.html);
                let mut reserved = existing.clone();
                let html_ids = existing.into_iter().map(|id| {
                    let new = reserve_clipboard_html_id(&mut reserved, &id, root);
                    (id, new)
                }).collect::<BTreeMap<_, _>>();
                let html = remap_copied_html(&source.html, &ids, &html_ids);
                let css = remap_copied_css(&source.css, &ids, &html_ids);
                let css = include_scope_root(&css);
                (html, format!(r#"@scope ([data-d="{root}"]) {{
{css}
}}"#))
            };
            ensure(dormant.insert(root, crate::DormantLayerSource { html, css, order: ordinal, parent: None }).is_none(),
                "The recovered clipboard repeats a layer.")?;
            ordinal = ordinal.checked_add(1).ok_or_else(|| Error("No recovered layer position is available.".into()))?;
            roots.push(root);
        }
        let baseline = original.as_ref().map_or(initial.html.as_str(), |code| code.html.as_str());
        Ok((vec![crate::Command::RestoreAuthoredCut {
            page_id: page, size_id: size, initialize_empty_layout: original.is_none(),
            html: crate::CodeDraft { expected: baseline.into(), text: baseline.into() },
            css: None, js: None, insertions: vec![], pictures: bundle.pictures,
            logical_groups: Default::default(), dormant_layers: dormant, private_layer_metadata: Default::default(),
        }], roots))
    }

    pub(crate) fn remove_elements(&mut self, page_id: Uuid, ids: Vec<Uuid>) -> Result<()> {
        ensure(!ids.is_empty(), "Choose a layer to remove.")?;
        let size = self.removal_layout(page_id, &ids)?;
        let layout = self.page(page_id)?.size(size).expect("validated layout");
        if let Some(base) = layout.document_source() {
            let mut live = Vec::new();
            let mut dormant = base.dormant_layers().clone();
            for &id in &ids {
                if let Some(source) = dormant.remove(&id) {
                    ensure(!crate::LayerIndex::parse(&source.html)?.locked_by_ancestry(id),
                        "Unlock this layer before removing it.")?;
                } else {
                    ensure(!base.has_dormant_hook(id),
                        "Show the recovered parent before removing one of its children.")?;
                    live.push(id);
                }
            }
            if &dormant != base.dormant_layers() {
                let base = base.clone();
                let mut tx = crate::DocTransaction::begin(&base);
                tx.replace_dormant_layers(dormant)?;
                self.commit_layout_document(page_id, size, &base, tx)?;
            }
            if live.is_empty() {
                self.prune_requests();
                return Ok(());
            }
            return self.remove_document_layers(page_id, size, &live);
        }
        let (deleted, code) = self.plan_element_removal(layout, &ids)?;
        if layout.elements().is_empty()
            && let (Some(before), Some(updated)) = (layout.code().cloned(), code.clone())
        {
            let mut transaction = crate::DocTransaction::begin(&before);
            transaction.replace_document(updated);
            self.commit_compatibility_source_edit(page_id, size, &before, transaction)?;
            self.prune_requests();
            return Ok(());
        }
        let layout = self
            .page_mut(page_id)?
            .size_mut(size)
            .expect("validated layout");
        let (roots,_) = layout.legacy_parts_mut()?;
        remove_selected(roots, &deleted);
        refit_auto_groups(roots);
        if let Some(code) = code {
            layout.try_replace_file_code(Some(code.into()))?;
        }
        self.prune_requests();
        Ok(())
    }

    pub(crate) fn reorder_document_siblings(&mut self, edit: crate::DocumentSiblingOrder) -> Result<()> {
        let layout = self.page(edit.page_id)?.size(edit.size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.document_source()
            .ok_or_else(|| Error("Choose layers in a source-only layout.".into()))?.clone();
        let index = before.layer_index()?;
        let siblings = match edit.parent {
            Some(parent) => index.get(parent).ok_or_else(|| Error("This layer parent no longer exists.".into()))?
                .children.as_slice(),
            None => index.roots(),
        };
        ensure(edit.before == siblings, "Layers changed before they could be reordered.")?;
        if edit.before == edit.after { return Ok(()); }
        let members: BTreeSet<_> = edit.before.iter().copied().collect();
        let moving: BTreeSet<_> = edit.moving.iter().copied().collect();
        ensure(edit.after.len() == members.len()
            && edit.after.iter().copied().collect::<BTreeSet<_>>() == members
            && !moving.is_empty() && moving.is_subset(&members)
            && edit.before.iter().filter(|id| !moving.contains(*id)).eq(edit.after.iter().filter(|id| !moving.contains(*id))),
            "Keep untouched siblings in their existing order.")?;
        let components = crate::DocumentComponentIndex::from_code(self, &before)?;
        for id in &moving {
            ensure(!index.locked_by_ancestry(*id), "Unlock this artwork before reordering it.")?;
            ensure(components.binding(*id).is_none_or(|binding| binding.instance == *id),
                "Reorder component instances, not their shared slots.")?;
        }
        let dom_before: Vec<Uuid> = edit
            .before
            .iter()
            .copied()
            .filter(|id| !index.get(*id).is_some_and(|e| e.virtual_group))
            .collect();
        let dom_after: Vec<Uuid> = edit
            .after
            .iter()
            .copied()
            .filter(|id| !index.get(*id).is_some_and(|e| e.virtual_group))
            .collect();
        let dom = dom_query::Document::from(before.html.as_str());
        let mut actual_parent = None;
        let mut same_html_parent = true;
        for id in &dom_before {
            let selector = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
            let matched = dom.select(&selector);
            let [node] = matched.nodes() else {
                return Err(Error("A layer has an ambiguous document hook.".into()));
            };
            let parent = node.parent().ok_or_else(|| Error("This layer has no document parent.".into()))?.id;
            if actual_parent.is_some_and(|other| other != parent) {
                same_html_parent = false;
            }
            actual_parent = Some(parent);
        }
        let mut transaction = crate::DocTransaction::begin(&before);
        if same_html_parent {
            let mut slices = BTreeMap::new();
            for slice in crate::focused_page_html(&before.html, &dom_before) {
                let start = slice.element.as_ptr() as usize - before.html.as_ptr() as usize;
                slices.insert(slice.id, (start..start + slice.element.len(), slice.element));
            }
            ensure(slices.len() == dom_before.len(), "Reordering would rewrite surrounding HTML.")?;
            for (old, new) in dom_before.iter().zip(&dom_after).rev() {
                if old != new {
                    let (span, expected) = &slices[old];
                    transaction.replace_html(span.clone(), expected, slices[new].1)?;
                }
            }
        } else {
            ensure(
                edit.parent.is_none(),
                "Reorder only layers that share the same HTML parent.",
            )?;
            let original_count = crate::LayerIndex::parse(&before.html)?.document_order().len();
            let mut next_html = before.html.clone();
            let mut extracted: BTreeMap<Uuid, String> = BTreeMap::new();
            for id in dom_before.iter().rev() {
                if !moving.contains(id) {
                    continue;
                }
                let focused = crate::focused_page_html(&next_html, &[*id]);
                let [slice] = focused.as_slice() else {
                    return Err(Error("Reordering would rewrite surrounding HTML.".into()));
                };
                let start = slice.element.as_ptr() as usize - next_html.as_ptr() as usize;
                let end = start + slice.element.len();
                extracted.insert(*id, slice.element.to_owned());
                let mut rm_end = end;
                if next_html[rm_end..].starts_with("\r\n") {
                    rm_end += 2;
                } else if next_html[rm_end..].starts_with('\n') {
                    rm_end += 1;
                }
                next_html.replace_range(start..rm_end, "");
            }
            for (pos, id) in dom_after.iter().enumerate() {
                let Some(fragment) = extracted.get(id) else {
                    continue;
                };
                let next_anchor = dom_after[pos + 1..]
                    .iter()
                    .find(|other| !moving.contains(other) || extracted.get(other).is_none())
                    .copied();
                let prev_anchor = dom_after[..pos].iter().rev().copied().next();
                let insert_at = if let Some(anchor) = next_anchor
                    && let Some(slice) = crate::focused_page_html(&next_html, &[anchor]).into_iter().next()
                {
                    slice.element.as_ptr() as usize - next_html.as_ptr() as usize
                } else if let Some(anchor) = prev_anchor
                    && let Some(slice) = crate::focused_page_html(&next_html, &[anchor]).into_iter().next()
                {
                    let start = slice.element.as_ptr() as usize - next_html.as_ptr() as usize;
                    start + slice.element.len()
                } else {
                    return Err(Error("Reorder only layers that share the same HTML parent.".into()));
                };
                let mut chunk = String::with_capacity(fragment.len() + 2);
                if insert_at > 0 && !next_html[..insert_at].ends_with('\n') {
                    chunk.push('\n');
                }
                chunk.push_str(fragment);
                if !fragment.ends_with('\n') {
                    chunk.push('\n');
                }
                next_html.insert_str(insert_at, &chunk);
            }
            let parsed = crate::LayerIndex::parse(&next_html)?;
            ensure(
                parsed.roots() == dom_after.as_slice()
                    && parsed.document_order().len() == original_count,
                "Reorder only layers that share the same HTML parent.",
            )?;
            let mut next = (*before).clone();
            next.html = next_html;
            transaction.replace_document(next);
        }
        if !before.logical_groups().is_empty() {
            let pos: BTreeMap<Uuid, usize> = edit
                .after
                .iter()
                .copied()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect();
            let mut groups = before.logical_groups().clone();
            let mut changed = false;
            for members in groups.values_mut() {
                if members.len() > 1 && members.iter().all(|id| pos.contains_key(id)) {
                    let prev = members.clone();
                    members.sort_by_key(|id| pos[id]);
                    changed |= *members != prev;
                }
            }
            if changed {
                transaction.replace_logical_groups(groups)?;
            }
        }
        self.commit_layout_document(edit.page_id, edit.size_id, &before, transaction)
    }

    pub fn plan_document_artwork_transform(
        &self, page: Uuid, size: Uuid, transforms: &[(Uuid, crate::ArtworkTransform)],
    ) -> Result<crate::LayoutCodeDraft> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.document_source()
            .ok_or_else(|| Error("This artwork does not have a source-only layout.".into()))?;
        let index = before.layer_index()?;
        let layers = crate::DocumentComponentIndex::from_code(self, before)?;
        let width = f64::from(layout.width);
        let mut transaction = crate::DocTransaction::begin(before);
        transaction.edit_code(|code| {
            let mut expected = BTreeMap::new();
            for &(id, transform) in transforms {
                ensure(transform.is_valid() && index.get(id).is_some()
                    && !index.locked_by_ancestry(id)
                    && layers.binding(id).is_none_or(|binding| binding.instance == id)
                    && !expected.contains_key(&id),
                    "Transform only distinct, unlocked layers or whole component instances.")?;
                ensure(!AUTHORED_CASCADE_STATES.iter().any(|state|
                    crate::authored_geometry::read_state_declarations_for_width(
                        &before.html, &before.css, id, state, width,
                    ).contains_key("transform")),
                    "This layer has a state-specific transform. Edit it in Code to preserve that behaviour.")?;
                let author = crate::authored_geometry::raw_element_declaration(
                    &before.html, &before.css, id, width, "transform",
                );
                let raw = author.as_deref()
                    .map(|s| crate::css_ast::strip_css_important(s).trim()).unwrap_or_default();
                ensure(!matches!(raw, "inherit" | "unset" | "revert" | "revert-layer"),
                    "This layer inherits its transform; edit that rule in Code first.")?;
                let matrix = transform.css();
                let value = if raw.is_empty() || matches!(raw, "none" | "initial") {
                    matrix
                } else {
                    format!("{raw} {matrix}")
                };
                crate::page_code::patch_inspector_css(&mut code.css, id,
                    BTreeMap::from([("transform".into(), Some(value.clone()))]));
                expected.insert(id, value);
            }
            for (id, value) in expected {
                let actual = crate::authored_geometry::raw_element_declaration(
                    &code.html, &code.css, id, width, "transform",
                );
                let normalize = |raw: &str| crate::css_ast::parse_inline_style_declarations(&format!("transform:{raw}"))
                    .into_iter().find(|declaration| declaration.property == "transform")
                    .map(|declaration| declaration.value);
                let expected = normalize(&value);
                ensure(expected.is_some() && actual.as_deref().and_then(normalize) == expected,
                    "An authored rule overrides this transform. Edit that rule in Code first.")?;
            }
            Ok(())
        })?;
        let after = transaction.commit(before)?;
        Ok(crate::LayoutCodeDraft {
            page_id: page,
            size_id: size,
            html: None,
            css: Some(crate::CodeDraft { expected: before.css.clone(), text: after.css.clone() }),
            js: None,
        })
    }

    fn reparent_document_layers(
        &mut self, page: Uuid, size: Uuid,
        parent: Option<Uuid>, expected: Vec<Uuid>, sibling: Option<Uuid>,
        rects: BTreeMap<Uuid, Rect>,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.document_source()
            .ok_or_else(|| Error("These layers do not have a source-only document.".into()))?
            .clone();
        let index = before.layer_index()?;
        let destination = parent.map(|id| index.get(id)
            .ok_or_else(|| Error("This group no longer exists.".into()))).transpose()?;
        let targets = destination.map_or(index.roots(), |node| node.children.as_slice());
        let physical_targets: Vec<Uuid> = targets
            .iter()
            .copied()
            .filter(|id| index.get(*id).is_some_and(|entry| !entry.virtual_group))
            .collect();
        ensure(
            (expected == targets || expected == physical_targets)
                && sibling.is_none_or(|id| targets.contains(&id) && !rects.contains_key(&id)),
            "The destination changed before the drop.",
        )?;
        let physical_sibling = match sibling {
            Some(id) if index.get(id).is_some_and(|entry| entry.virtual_group) => {
                let members = index.editor_subtree(&[id])?;
                physical_targets
                    .iter()
                    .copied()
                    .find(|child| members.contains(child) && !rects.contains_key(child))
            }
            other => other,
        };
        let moved: Vec<_> = index
            .document_order()
            .iter()
            .copied()
            .filter(|id| rects.contains_key(id))
            .collect();
        ensure(
            !moved.is_empty()
                && moved.len() == rects.len()
                && moved.iter().all(|id| index.get(*id).is_some_and(|entry| !entry.virtual_group)),
            "Choose layers in this layout before dropping them.",
        )?;
        for rect in rects.values() { validate_element_rect(rect)?; }
        let subtree = document_subtree_ids(&index, &moved)?;
        let components = crate::DocumentComponentIndex::from_code(self, &before)?;
        ensure(moved.iter().all(|id| {
            index.get(*id).and_then(|node| node.parent).is_none_or(|pid| !subtree.contains(&pid))
                && components.binding(*id).is_none_or(|binding| binding.instance == *id)
        }) && subtree.iter().all(|id| !index.locked_by_ancestry(*id)),
            "Choose separate unlocked layers, not shared component slots.")?;
        let width = f64::from(layout.width);
        let mut in_stack = false;
        let mut in_grid = false;
        const GRID_PLACEMENT: &[&str] = &["grid-area", "grid-row", "grid-column", "grid-row-start",
            "grid-row-end", "grid-column-start", "grid-column-end"];
        if let Some(id) = parent {
            let css = |id, name| crate::resolve_element_css_property_from_shared_code_for_width(&before, id, name, width);
            let display = css(id, "display");
            let is_container = destination.is_some_and(|entry| {
                matches!(
                    entry.tag.as_str(),
                    "div"
                        | "section"
                        | "article"
                        | "aside"
                        | "header"
                        | "footer"
                        | "nav"
                        | "main"
                        | "form"
                        | "ul"
                        | "ol"
                        | "li"
                        | "figure"
                        | "figcaption"
                        | "fieldset"
                        | "details"
                )
            });
            in_stack = is_container
                && display
                    .as_ref()
                    .is_some_and(|value| matches!(value.trim(), "flex" | "inline-flex"));
            in_grid = is_container
                && display
                    .as_ref()
                    .is_some_and(|value| matches!(value.trim(), "grid" | "inline-grid"));
            let free_group = is_container
                && display
                    .as_ref()
                    .is_none_or(|value| matches!(value.trim(), "block" | "flow-root"));
            ensure(!subtree.contains(&id) && !index.locked_by_ancestry(id)
                && components.binding(id).is_none() && (in_stack || in_grid || free_group),
                "Drop into an unlocked Group, Stack or Grid outside the moving layers.")?;
            if in_stack || in_grid {
                ensure(physical_targets.iter().filter(|id| !subtree.contains(id)).all(|id|
                    css(*id, "order").is_none_or(|value| value.trim() == "0")),
                    "This container has a custom CSS order. Reorder its layers in Code.")?;
            }
            if in_grid {
                ensure(css(id, "grid-auto-flow").is_none_or(|value| value.trim() == "row")
                    && physical_targets.iter().filter(|id| !subtree.contains(id)).all(|id|
                        GRID_PLACEMENT.iter().all(|key|
                            css(*id, key).is_none_or(|value| value.trim() == "auto"))),
                    "This Grid has custom cell placement. Reorder its layers in Code.")?;
            }
        }
        let original_count = crate::LayerIndex::parse(&before.html)?.document_order().len();
        let physical_order: BTreeSet<Uuid> = index
            .document_order()
            .iter()
            .copied()
            .filter(|id| index.get(*id).is_some_and(|entry| !entry.virtual_group))
            .collect();
        let physical_subtree: BTreeSet<Uuid> = subtree
            .iter()
            .copied()
            .filter(|id| index.get(*id).is_some_and(|entry| !entry.virtual_group))
            .collect();
        let (cascade, stationary) = AuthoredCascadeSnapshot::capture(
            &before, width, physical_order,
        ).partition(&physical_subtree);
        let mut next = (*before).clone();
        for id in &moved {
            next.html = crate::code_index::reparent_authored_element(&next.html, *id, parent, physical_sibling)?
                .ok_or_else(|| Error("The destination cannot receive these layers without rewriting their markup.".into()))?;
        }
        let parsed = crate::LayerIndex::parse(&next.html)?;
        let actual = if let Some(id) = parent {
            parsed.get(id).ok_or_else(|| Error("The destination group was lost during the drop.".into()))?.children.as_slice()
        } else { parsed.roots() };
        let mut order: Vec<_> = physical_targets.iter().copied().filter(|id| !rects.contains_key(id)).collect();
        let position = physical_sibling.and_then(|id| order.iter().position(|child| *child == id)).unwrap_or(order.len());
        order.splice(position..position, moved.iter().copied());
        ensure(actual == order && parsed.document_order().len() == original_count,
            "The browser would move artwork outside the requested destination.")?;
        if let Some(id) = parent {
            let dom = dom_query::Document::from(next.html.as_str());
            let destination = dom.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
            let [destination] = destination.nodes() else {
                return Err(Error("This group has an ambiguous document hook.".into()));
            };
            for id in &moved {
                let matched = dom.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
                let [layer] = matched.nodes() else {
                    return Err(Error("A moving layer has an ambiguous document hook.".into()));
                };
                ensure(layer.parent().is_some_and(|actual| actual.id == destination.id),
                    "This group has an authored wrapper between the drop and its destination.")?;
            }
        }
        ensure(!cascade.gains_unrepresented_styles(&next),
            "Moving into this group would pick up new authored styling.")?;
        cascade.preserve_after_reparent(&mut next);
        let mut placed_rects: BTreeMap<Uuid, Rect> = BTreeMap::new();
        for &id in &moved {
            let mut target_rect = rects[&id];
            if !in_stack && !in_grid {
                if next.css.contains(&format!("desegnos-position:{id}")) {
                    next.css = crate::authored_geometry::restore_stack_placement(&next.css, id, None);
                }
                let next_shared = crate::SharedPageCode::new(next.clone());
                let next_lens = crate::CascadeLens::for_project(self, &next_shared, width);
                let own_translate = next_lens
                    .get(id, crate::CascadeState::Default, "translate")
                    .map(|d| d.resolved_value);
                let own_transform = next_lens
                    .get(id, crate::CascadeState::Default, "transform")
                    .map(|d| d.resolved_value);
                let (tx, ty) = parse_own_resting_translation(
                    own_translate.as_deref(),
                    own_transform.as_deref(),
                    target_rect.width,
                    target_rect.height,
                );
                target_rect.x -= tx;
                target_rect.y -= ty;
            }
            placed_rects.insert(id, target_rect);
            set_document_structure_rect(&mut next, id, target_rect, in_stack || in_grid);
            if in_stack || in_grid {
                let mut flow = BTreeMap::from([("order".into(), Some("0".into()))]);
                if in_stack {
                    flow.insert("flex".into(), Some("0 0 auto".into()));
                } else {
                    for key in GRID_PLACEMENT {
                        flow.insert((*key).into(), Some("auto".into()));
                    }
                }
                crate::page_code::patch_inspector_css(&mut next.css, id, flow);
            }
        }
        ensure_untagged_selector_matches(&before, &dom_query::Document::from(before.html.as_str()), &next.html)?;
        ensure(!stationary.gains_unrepresented_styles(&next),
            "This drop would change another layer through an authored selector.")?;
        stationary.preserve_after_reparent(&mut next);
        let declarations = crate::authored_geometry::declarations_by_id_for_width(&next.html, &next.css, width);
        for &id in &moved {
            let matching = declarations.get(&id).is_some_and(|styles| {
                let value = |key| styles.get(key).map(|s| crate::css_ast::strip_css_important(s).trim());
                let near = |key, expected: f64| value(key)
                    .and_then(|s| s.strip_suffix("px")).and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(|px| (px - expected).abs() < 0.001)
                    || (expected.abs() < 0.001 && value(key) == Some("0"));
                let rect = placed_rects[&id];
                let placed = if in_stack || in_grid {
                    value("position") == Some("static")
                        && value("left") == Some("auto") && value("top") == Some("auto")
                        && value("order") == Some("0")
                        && (!in_grid || GRID_PLACEMENT.iter().all(|key| value(key) == Some("auto")))
                } else {
                    value("position") == Some("absolute") && near("left", rect.x) && near("top", rect.y)
                };
                placed && near("width", rect.width) && near("height", rect.height)
            });
            ensure(matching, if in_stack || in_grid {
                "This layer's CSS prevents it from joining the container."
            } else {
                "This layer's authored positioning prevents a drop without moving its artwork."
            })?;
        }
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.replace_document(next);
        if !before.logical_groups().is_empty() {
            let moved_roots: BTreeSet<Uuid> = moved.iter().copied().collect();
            let mut intact_groups = BTreeSet::new();
            for &gid in before.logical_groups().keys() {
                let leaves: Vec<Uuid> = index
                    .logical_paint_roots(gid)
                    .into_iter()
                    .filter(|id| index.get(*id).is_some_and(|e| !e.virtual_group))
                    .collect();
                if !leaves.is_empty() && leaves.iter().all(|id| moved_roots.contains(id)) {
                    intact_groups.insert(gid);
                }
            }
            let removed: BTreeSet<Uuid> = moved_roots
                .iter()
                .copied()
                .chain(intact_groups.iter().copied())
                .collect();
            let mut groups = before.logical_groups().clone();
            let mut metadata = before.private_layer_metadata().clone();
            if prune_logical_groups_preserving(&mut groups, &mut metadata, &removed, &intact_groups) {
                transaction.replace_logical_groups_and_metadata(groups, metadata)?;
            }
        }
        self.commit_layout_document(page, size, &before, transaction)
    }

    pub(crate) fn structure_document_layers(
        &mut self, page: Uuid, size: Uuid, edit: crate::DocumentStructure,
    ) -> Result<()> {
        use crate::DocumentStructure;
        let edit = match edit {
            DocumentStructure::Reparent { parent, before, next, rects } =>
                return self.reparent_document_layers(page, size, parent, before, next, rects),
            DocumentStructure::DetachLogicalMembers { members } => {
                let layout = self.page(page)?.size(size)
                    .ok_or_else(|| Error("This layout no longer exists.".into()))?;
                let before = layout.document_source().cloned()
                    .ok_or_else(|| Error("Use document grouping only on standalone layout artwork.".into()))?;
                let index = before.layer_index()?;
                let moving: BTreeSet<Uuid> = members.into_iter().collect();
                ensure(!moving.is_empty(), "Choose layers to move out of the group.")?;
                for &id in &moving {
                    ensure(!index.locked_by_ancestry(id), "Unlock these layers before moving them.")?;
                }
                let mut groups = before.logical_groups().clone();
                let mut metadata = before.private_layer_metadata().clone();
                prune_logical_groups(&mut groups, &mut metadata, &moving, None);
                let mut transaction = crate::DocTransaction::begin(&before);
                transaction.replace_logical_groups_and_metadata(groups, metadata)?;
                return self.commit_layout_document(page, size, &before, transaction);
            }
            DocumentStructure::AttachLogicalMembers { group_id, members, index: insert_at } => {
                let layout = self.page(page)?.size(size)
                    .ok_or_else(|| Error("This layout no longer exists.".into()))?;
                let before = layout.document_source().cloned()
                    .ok_or_else(|| Error("Use document grouping only on standalone layout artwork.".into()))?;
                let idx = before.layer_index()?;
                ensure(before.logical_groups().contains_key(&group_id), "This logical group no longer exists.")?;
                ensure(!idx.locked_by_ancestry(group_id), "Unlock this group before adding layers to it.")?;
                let mut unique_members = Vec::new();
                for id in members {
                    if !unique_members.contains(&id) {
                        unique_members.push(id);
                    }
                }
                ensure(!unique_members.is_empty(), "Choose layers to add to the group.")?;
                let target_dom_parent = idx.get(group_id).and_then(|e| e.dom_parent);
                let mut ancestors = BTreeSet::from([group_id]);
                let mut cursor = idx.editor_parent(group_id);
                while let Some(parent_id) = cursor {
                    ancestors.insert(parent_id);
                    cursor = idx.editor_parent(parent_id);
                }
                for &id in &unique_members {
                    ensure(!ancestors.contains(&id), "Cannot move a group inside itself.")?;
                    ensure(!idx.locked_by_ancestry(id), "Unlock these layers before moving them.")?;
                    let entry = idx.get(id).ok_or_else(|| Error("A chosen layer no longer exists.".into()))?;
                    ensure(
                        entry.dom_parent == target_dom_parent,
                        "Move layers into the group's container before adding them to the group.",
                    )?;
                }
                let moving_set: BTreeSet<Uuid> = unique_members.iter().copied().collect();
                let mut groups = before.logical_groups().clone();
                let mut metadata = before.private_layer_metadata().clone();
                prune_logical_groups(&mut groups, &mut metadata, &moving_set, Some(group_id));
                if let Some(target_members) = groups.get_mut(&group_id) {
                    target_members.retain(|id| !moving_set.contains(id));
                    let at = insert_at.map_or(target_members.len(), |i| i.min(target_members.len()));
                    target_members.splice(at..at, unique_members);
                }
                let mut transaction = crate::DocTransaction::begin(&before);
                transaction.replace_logical_groups_and_metadata(groups, metadata)?;
                return self.commit_layout_document(page, size, &before, transaction);
            }
            other => other,
        };
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.document_source().cloned()
            .ok_or_else(|| Error("Use document grouping only on standalone layout artwork.".into()))?;
        let width = f64::from(layout.width);
        let index = before.layer_index()?;
        if let DocumentStructure::Ungroup { group_id, .. } = &edit
            && let Some(members) = index.logical_members(*group_id)
        {
            let parts = index.editor_subtree(&[*group_id])?;
            let components = crate::DocumentComponentIndex::from_code(self, &before)?;
            ensure(parts.into_iter().all(|id| !index.locked_by_ancestry(id)
                && components.binding(id).is_none_or(|binding| binding.instance == id)),
                "Unlock the entire group and edit shared components in their own definition.")?;
            let is_virtual = index.get(*group_id).is_some_and(|e| e.virtual_group);
            let mut groups = before.logical_groups().clone();
            groups.remove(group_id);
            if let Some(parent) = index.editor_parent(*group_id)
                && let Some(siblings) = groups.get_mut(&parent)
                && let Some(offset) = siblings.iter().position(|id| id == group_id)
            {
                siblings.splice(offset..=offset, members.iter().copied());
            }
            let mut transaction = crate::DocTransaction::begin(&before);
            if is_virtual {
                let mut metadata = before.private_layer_metadata().clone();
                metadata.remove(group_id);
                transaction.replace_logical_groups_and_metadata(groups, metadata)?;
                return self.commit_layout_document(page, size, &before, transaction);
            }
            let actual_dom = dom_query::Document::from(before.html.as_str());
            let editor_created = actual_dom
                .select(&format!(r#"[data-d="{group_id}"]"#))
                .nodes()
                .first()
                .is_some_and(|node| node.attr("data-d-group").as_deref() == Some("group"));
            if editor_created {
                let deleted = BTreeSet::from([*group_id]);
                let retained = index
                    .document_order()
                    .iter()
                    .copied()
                    .filter(|id| !deleted.contains(id) && !index.get(*id).is_some_and(|e| e.virtual_group))
                    .collect();
                let removed_html =
                    crate::code_index::remove_authored_elements(&before.html, &deleted, &retained)?
                        .ok_or_else(|| Error("This group no longer exists.".into()))?;
                let mut cleaned = crate::code_index::clean_removed_code(
                    &before,
                    Some(removed_html.clone()),
                    &deleted,
                )
                .unwrap_or_else(|| crate::PageCode {
                    html: removed_html,
                    ..(*before).clone()
                });
                let compared: BTreeSet<Uuid> = index
                    .document_order()
                    .iter()
                    .copied()
                    .filter(|id| *id != *group_id && !index.get(*id).is_some_and(|e| e.virtual_group))
                    .collect();
                let snapshot = AuthoredCascadeSnapshot::capture(&before, width, compared);
                ensure_untagged_selector_matches(&before, &actual_dom, &cleaned.html)?;
                ensure(
                    !snapshot.gains_unrepresented_styles(&cleaned),
                    "Ungrouping would change another layer through an authored selector.",
                )?;
                snapshot.preserve_after_reparent(&mut cleaned);
                transaction.replace_document(cleaned);
            }
            transaction.replace_logical_groups(groups)?;
            return self.commit_layout_document(page, size, &before, transaction);
        }
        if let DocumentStructure::Group {
            group_id,
            rects,
            stack: false,
        } = &edit
        {
            ensure(
                !group_id.is_nil() && rects.len() > 1 && !rects.contains_key(group_id),
                "Choose two or more layers and a new group ID.",
            )?;
            ensure(
                index.get(*group_id).is_none() && !before.has_dormant_hook(*group_id),
                "Choose two or more layers and a new group ID.",
            )?;
            let mut ids = Vec::new();
            for &id in index.document_order() {
                if let Some(rect) = rects.get(&id) {
                    validate_element_rect(rect)?;
                    ids.push(id);
                }
            }
            ensure(
                ids.len() == rects.len(),
                "A selected layer no longer exists in this layout.",
            )?;
            let common_editor_parent = index.editor_parent(ids[0]);
            let common_dom_parent = index.get(ids[0]).and_then(|layer| layer.parent);
            ensure(
                ids.iter().all(|&id| {
                    index.editor_parent(id) == common_editor_parent
                        && index.get(id).and_then(|n| n.parent) == common_dom_parent
                }),
                "Group only layers inside the same parent.",
            )?;
            let actual_dom = dom_query::Document::from(before.html.as_str());
            let mut real_parents = BTreeSet::new();
            for &id in &ids {
                for physical_id in index
                    .logical_paint_roots(id)
                    .into_iter()
                    .filter(|pid| !index.get(*pid).is_some_and(|e| e.virtual_group))
                {
                    let matched = actual_dom.select(&format!(
                        r#"[data-d="{physical_id}"],[data-desegnos-id="{physical_id}"]"#
                    ));
                    let [node] = matched.nodes() else {
                        return Err(Error(
                            "A selected layer has an ambiguous document hook.".into(),
                        ));
                    };
                    let parent = node
                        .parent()
                        .ok_or_else(|| Error("This layer has no document parent.".into()))?;
                    real_parents.insert(parent.id);
                }
            }
            ensure(
                real_parents.len() == 1,
                "Group only layers that are siblings in the actual document.",
            )?;
            let subtree = index.editor_subtree(&ids)?;
            ensure(
                subtree
                    .iter()
                    .copied()
                    .chain([*group_id])
                    .all(|id| !index.locked_by_ancestry(id)),
                "Unlock the selected artwork before grouping or ungrouping it.",
            )?;
            let components = crate::DocumentComponentIndex::from_code(self, &before)?;
            ensure(
                ids.iter()
                    .all(|&id| components.binding(id).is_none_or(|b| b.instance == id)),
                "Group whole linked components rather than their internal slots.",
            )?;
            let mut groups = before.logical_groups().clone();
            let members = if let Some(outer) = common_editor_parent
                && let Some(siblings) = groups.get_mut(&outer)
            {
                let id_set: BTreeSet<Uuid> = ids.iter().copied().collect();
                let ordered: Vec<Uuid> = siblings
                    .iter()
                    .copied()
                    .filter(|id| id_set.contains(id))
                    .collect();
                let last_pos = siblings
                    .iter()
                    .rposition(|id| id_set.contains(id))
                    .unwrap_or(siblings.len());
                let removed_before = siblings[..last_pos]
                    .iter()
                    .filter(|id| id_set.contains(id))
                    .count();
                siblings.retain(|id| !id_set.contains(id));
                let insert_pos = last_pos.saturating_sub(removed_before).min(siblings.len());
                siblings.insert(insert_pos, *group_id);
                ordered
            } else {
                ids
            };
            groups.insert(*group_id, members);
            let mut metadata = before.private_layer_metadata().clone();
            metadata.insert(
                *group_id,
                crate::PrivateLayerProperties {
                    kind: Some("group".into()),
                    visible: Some(true),
                    logical_hidden: Some(false),
                    ..Default::default()
                },
            );
            let mut transaction = crate::DocTransaction::begin(&before);
            transaction.replace_logical_groups_and_metadata(groups, metadata)?;
            return self.commit_layout_document(page, size, &before, transaction);
        }
        let committed_before=before.clone();
        let before=if let DocumentStructure::Ungroup{group_id,..}=&edit{
            if crate::is_mask_group(&before,*group_id){
                crate::SharedPageCode::new(crate::document_mask::release_shape_mask(&before,*group_id)?)
            }else{before}
        }else{before};
        let index=before.layer_index()?;
        let mut next = (*before).clone();
        let (group_id, rects, stack, ungroup, shape_mask) = match edit {
            DocumentStructure::Group { group_id, rects, stack } => (group_id, rects, stack, false,None),
            DocumentStructure::Mask { group_id, mask_id, bounds, rects, path } => (group_id,rects,false,false,Some((mask_id,bounds,path))),
            DocumentStructure::Ungroup { group_id, rects } => (group_id, rects, false,true,None),
            DocumentStructure::Reparent { .. }
            | DocumentStructure::DetachLogicalMembers { .. }
            | DocumentStructure::AttachLogicalMembers { .. } => {
                unreachable!("handled as a separate transaction")
            }
        };
        ensure(!group_id.is_nil() && !rects.is_empty() && !rects.contains_key(&group_id),
            "Choose document layers with measured bounds.")?;
        let mut ids = Vec::new();
        for &id in index.document_order() {
            if let Some(rect) = rects.get(&id) {
                validate_element_rect(rect)?;
                ids.push(id);
            }
        }
        ensure(ids.len() == rects.len(), "A selected layer no longer exists in this layout.")?;
        let original_parent = index.get(ids[0]).and_then(|layer| layer.parent);
        let actual_dom = dom_query::Document::from(before.html.as_str());
        let mut real_parents = BTreeSet::new();
        let mut real_parent_node = None;
        for &id in &ids {
            let matched = actual_dom.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
            let [node] = matched.nodes() else {
                return Err(Error("A selected layer has an ambiguous document hook.".into()));
            };
            let parent = node.parent().ok_or_else(|| Error("This layer has no document parent.".into()))?;
            real_parents.insert(parent.id);
            real_parent_node = Some(parent);
        }
        ensure(real_parents.len() == 1,
            "Group only layers that are siblings in the actual document.")?;
        let mask = document_subtree_ids(&index, &ids)?;
        ensure(mask.iter().copied().chain([group_id]).all(|id| !index.locked_by_ancestry(id)),
            "Unlock the selected artwork before grouping or ungrouping it.")?;
        let compared = index.document_order().iter().copied()
            .filter(|id| *id != group_id).collect();
        let (cascade, stationary) =
            AuthoredCascadeSnapshot::capture(&before, width, compared).partition(&mask);
        let destination_parent;

        if ungroup {
            let group = index.get(group_id)
                .ok_or_else(|| Error("This group no longer exists.".into()))?;
            let group_node = actual_dom.select(&format!(r#"[data-d="{group_id}"]"#));
            let group_kind_attr = group_node
                .nodes()
                .first()
                .and_then(|node| node.attr("data-d-group"))
                .map(|v| v.to_string());
            ensure(group_kind_attr.is_some(), "Only a group created in the editor can be ungrouped.")?;
            ensure(group.children == ids && original_parent == Some(group_id),
                "Measure every child before ungrouping this layer.")?;
            destination_parent = group.parent;
            let before_lens = crate::CascadeLens::for_project(self, &before, width);
            let group_is_in_flow_stack = group_kind_attr.as_deref() == Some("stack")
                && !before.css.contains(&format!("desegnos-position:{group_id}"))
                && !before_lens
                    .get(group_id, crate::CascadeState::Default, "position")
                    .is_some_and(|d| {
                        matches!(
                            d.resolved_value.trim().to_ascii_lowercase().as_str(),
                            "absolute" | "fixed"
                        )
                    });
            ensure(crate::code_index::unwrap_authored_group_in_code(&mut next.html, group_id),
                "This group cannot be unwrapped without rewriting its authored document.")?;
            if let Some(cleaned) = crate::code_index::clean_removed_code(
                &before, Some(next.html.clone()), &BTreeSet::from([group_id]),
            ) {
                next = cleaned;
            }
            let stripped_reset = strip_stack_child_reset_block(&mut next.css, group_id);
            if group_is_in_flow_stack {
                if !stripped_reset {
                    for &id in &ids {
                        next.css = crate::authored_geometry::restore_stack_placement(&next.css, id, None);
                    }
                }
            } else {
                cascade.preserve_after_reparent(&mut next);
                for &id in &ids {
                    set_document_structure_rect(&mut next, id, rects[&id], false);
                }
            }
        } else {
            ensure(
                (stack || ids.len() > 1) && index.get(group_id).is_none(),
                if stack {
                    "Choose one or more layers and a new Stack ID."
                } else {
                    "Choose two or more layers and a new group ID."
                },
            )?;
            ensure(ids.iter().all(|id| index.get(*id).is_some_and(|n| n.parent == original_parent)),
                "Group only layers inside the same parent.")?;
            destination_parent = Some(group_id);
            if let Some((mask_id,bounds,path))=&shape_mask{
                validate_element_rect(bounds)?;
                ensure(rects.contains_key(mask_id)&&ids.last()==Some(mask_id),"Choose the frontmost closed shape as the mask.")?;
                path.validate()?;
                ensure(path.closed&&path.nodes.len()>=3,"Choose a closed shape as the mask.")?;
                let siblings=original_parent.and_then(|id|index.get(id)).map_or(index.roots(),|p|p.children.as_slice());
                let positions=ids.iter().map(|id|siblings.iter().position(|v|v==id)).collect::<Option<Vec<_>>>()
                    .ok_or_else(||Error("Choose actual sibling layers for masking.".into()))?;
                ensure(positions.windows(2).all(|p|p[1]==p[0]+1),"Select adjacent layers in the layer order to avoid changing other artwork.")?;
                let components=crate::DocumentComponentIndex::from_code(self,&before)?;
                ensure(mask.iter().all(|id|components.binding(*id).is_none()),"Edit shared component masks in their definition.")?;
            }
            let union = Rect {
                x: rects.values().map(|r| r.x).fold(f64::INFINITY, f64::min),
                y: rects.values().map(|r| r.y).fold(f64::INFINITY, f64::min),
                width: 0.,
                height: 0.,
            };
            let bounds = Rect {
                width: rects.values().map(|r| r.x + r.width).fold(f64::NEG_INFINITY, f64::max) - union.x,
                height: rects.values().map(|r| r.y + r.height).fold(f64::NEG_INFINITY, f64::max) - union.y,
                ..union
            };
            let bounds=shape_mask.as_ref().map(|(_,bounds,_)|*bounds).unwrap_or(bounds);
            ensure(crate::code_index::wrap_authored_elements_in_code(
                &mut next.html, group_id, &ids, None, stack,
            )?, "These authored layers cannot be grouped without rewriting their markup.")?;
            let marker = format!(r#"<div data-d="{group_id}""#);
            next.html = next.html.replacen(&marker, &format!(r#"{marker} data-d-group="{}""#,
                if stack { "stack" } else { "group" }), 1);
            cascade.preserve_after_reparent(&mut next);
            let before_lens = crate::CascadeLens::for_project(self, &before, width);
            let parent_display = original_parent
                .and_then(|pid| {
                    before_lens
                        .get(pid, crate::CascadeState::Default, "display")
                        .map(|d| d.resolved_value.trim().to_ascii_lowercase())
                })
                .or_else(|| {
                    let parent = real_parent_node?;
                    if let Some(st) = parent.attr("style")
                        && let Some((_, val)) = crate::page_code::parse_declarations(&st)
                            .into_iter()
                            .rev()
                            .find(|(k, _)| k.eq_ignore_ascii_case("display"))
                    {
                        return Some(crate::css_ast::strip_css_important(&val).trim().to_ascii_lowercase());
                    }
                    let ast = before.css_ast();
                    let mut best: Option<((bool, (u32, u32, u32), usize), String)> = None;
                    for (ridx, rule) in ast.rules.iter().enumerate() {
                        if !rule.media_applies(width) {
                            continue;
                        }
                        let Some(decl) = rule
                            .declarations
                            .iter()
                            .rev()
                            .find(|d| d.property.eq_ignore_ascii_case("display"))
                        else {
                            continue;
                        };
                        for arm in &rule.selectors {
                            if !arm.states.is_empty() || arm.has_non_base_pseudo || arm.has_negated_dynamic {
                                continue;
                            }
                            let base = arm.base_selector.trim();
                            if !base.is_empty()
                                && let Ok(matcher) = dom_query::Matcher::new(base)
                                && actual_dom
                                    .select_matcher(&matcher)
                                    .nodes()
                                    .iter()
                                    .any(|n| n.id == parent.id)
                            {
                                let key = (decl.important, arm.specificity, ridx);
                                if best.as_ref().is_none_or(|(prev, _)| key >= *prev) {
                                    best = Some((
                                        key,
                                        crate::css_ast::strip_css_important(&decl.value)
                                            .trim()
                                            .to_ascii_lowercase(),
                                    ));
                                }
                            }
                        }
                    }
                    best.map(|(_, v)| v)
                })
                .unwrap_or_default();
            let all_in_flow = ids.iter().all(|&id| {
                !before.css.contains(&format!("desegnos-position:{id}"))
                    && !before_lens
                        .get(id, crate::CascadeState::Default, "position")
                        .is_some_and(|d| {
                            matches!(
                                d.resolved_value.trim().to_ascii_lowercase().as_str(),
                                "absolute" | "fixed"
                            )
                        })
            });
            let parent_is_explicit_flex_or_grid = matches!(
                parent_display.as_str(),
                "flex" | "inline-flex" | "grid" | "inline-grid"
            );
            let selected_contiguous_in_parent = if ids.len() <= 1 {
                true
            } else if let Some(pnode) = real_parent_node {
                let child_elem_ids: Vec<dom_query::NodeId> = pnode
                    .children_it(false)
                    .filter(|n| n.is_element())
                    .map(|n| n.id)
                    .collect();
                let mut selected_indices = Vec::with_capacity(ids.len());
                for &id in &ids {
                    if let Some(node) = actual_dom
                        .select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#))
                        .nodes()
                        .first()
                        && let Some(pos) = child_elem_ids.iter().position(|cid| *cid == node.id)
                    {
                        selected_indices.push(pos);
                    }
                }
                selected_indices.sort_unstable();
                selected_indices.len() == ids.len()
                    && selected_indices.windows(2).all(|w| w[1] == w[0] + 1)
            } else {
                false
            };
            let all_block_flow = ids.len() > 1
                && ids.iter().all(|&cid| {
                    let disp = before_lens
                        .get(cid, crate::CascadeState::Default, "display")
                        .map(|d| crate::css_ast::strip_css_important(&d.resolved_value).trim().to_ascii_lowercase());
                    let flt = before_lens
                        .get(cid, crate::CascadeState::Default, "float")
                        .map(|d| crate::css_ast::strip_css_important(&d.resolved_value).trim().to_ascii_lowercase());
                    let is_block_display = match disp.as_deref() {
                        Some(d) => matches!(d, "block" | "flow-root" | "flex" | "grid" | "table" | "list-item"),
                        None => actual_dom
                            .select(&format!(r#"[data-d="{cid}"],[data-desegnos-id="{cid}"]"#))
                            .nodes()
                            .first()
                            .and_then(|n| n.node_name())
                            .is_some_and(|tag| {
                                matches!(
                                    tag.to_ascii_lowercase().as_str(),
                                    "div"
                                        | "section"
                                        | "article"
                                        | "aside"
                                        | "header"
                                        | "footer"
                                        | "main"
                                        | "nav"
                                        | "p"
                                        | "h1"
                                        | "h2"
                                        | "h3"
                                        | "h4"
                                        | "h5"
                                        | "h6"
                                        | "ul"
                                        | "ol"
                                        | "li"
                                        | "dl"
                                        | "dt"
                                        | "dd"
                                        | "figure"
                                        | "figcaption"
                                        | "blockquote"
                                        | "pre"
                                        | "form"
                                        | "fieldset"
                                        | "table"
                                        | "details"
                                        | "summary"
                                        | "address"
                                        | "hr"
                                        | "hgroup"
                                        | "search"
                                )
                            }),
                    };
                    is_block_display && !flt.as_deref().is_some_and(|f| !f.is_empty() && f != "none")
                });
            let multi_block_in_flow = stack
                && all_in_flow
                && !parent_is_explicit_flex_or_grid
                && all_block_flow
                && {
                    ensure(
                        selected_contiguous_in_parent,
                        "Select contiguous in-flow siblings to wrap in a Stack without moving other layers, or edit in Code.",
                    )?;
                    true
                };
            let wrapper_in_flow = stack
                && all_in_flow
                && (parent_is_explicit_flex_or_grid || ids.len() == 1 || multi_block_in_flow);
            if !wrapper_in_flow {
                set_document_structure_rect(&mut next, group_id, bounds, false);
            }
            if stack {
                let mut stack_css: BTreeMap<String, Option<String>> = BTreeMap::from([
                    ("display".into(), Some("flex".into())),
                    ("flex-direction".into(), Some("column".into())),
                    ("align-items".into(), Some("flex-start".into())),
                    ("width".into(), Some("max-content".into())),
                    ("height".into(), Some("max-content".into())),
                ]);
                let mut child_resets: BTreeMap<String, Option<String>> = BTreeMap::new();
                let mut child_reset_important: BTreeSet<String> = BTreeSet::new();
                if wrapper_in_flow {
                    let parent_is_flex = matches!(parent_display.as_str(), "flex" | "inline-flex");
                    let parent_is_grid = matches!(parent_display.as_str(), "grid" | "inline-grid");
                    if ids.len() == 1 {
                        let child_id = ids[0];
                        let read_prop = |prop: &str| -> Option<String> {
                            before_lens
                                .get(child_id, crate::CascadeState::Default, prop)
                                .map(|d| crate::css_ast::strip_css_important(&d.raw_value).trim().to_owned())
                                .filter(|v| !v.is_empty())
                        };
                        let read_resolved = |prop: &str| -> Option<String> {
                            before_lens
                                .get(child_id, crate::CascadeState::Default, prop)
                                .map(|d| crate::css_ast::strip_css_important(&d.resolved_value).trim().to_owned())
                                .filter(|v| !v.is_empty())
                        };
                        let needs_important_reset = |prop: &str| -> bool {
                            before_lens
                                .get(child_id, crate::CascadeState::Default, prop)
                                .is_some_and(|d| {
                                    matches!(
                                        d.origin,
                                        crate::RuleOrigin::InlineStyle { .. }
                                            | crate::RuleOrigin::AuthorRule { important: true, .. }
                                    )
                                })
                        };
                        let child_dom_node = actual_dom
                            .select(&format!(r#"[data-d="{child_id}"],[data-desegnos-id="{child_id}"]"#))
                            .nodes()
                            .first()
                            .copied();
                        let child_tag = child_dom_node
                            .and_then(|n| n.node_name())
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let child_display = read_resolved("display").map(|s| s.to_ascii_lowercase());
                        let is_html_inline_tag = matches!(
                            child_tag.as_str(),
                            "span"
                                | "a"
                                | "em"
                                | "strong"
                                | "b"
                                | "i"
                                | "u"
                                | "small"
                                | "mark"
                                | "code"
                                | "label"
                                | "abbr"
                                | "cite"
                                | "q"
                                | "sub"
                                | "sup"
                                | "time"
                                | "s"
                                | "del"
                                | "ins"
                                | "kbd"
                                | "samp"
                                | "var"
                                | "bdi"
                                | "bdo"
                        );
                        let is_non_replaced_inline = !parent_is_flex
                            && !parent_is_grid
                            && (child_display.as_deref() == Some("inline")
                                || (child_display.is_none() && is_html_inline_tag));
                        ensure(
                            !is_non_replaced_inline,
                            "Convert this inline element to block or inline-block before wrapping it in a Stack, or edit it in Code.",
                        )?;

                        let is_inline_child = !parent_is_flex
                            && !parent_is_grid
                            && child_display
                                .as_deref()
                                .is_some_and(|cd| matches!(cd, "inline-block" | "inline-flex" | "inline-grid"));
                        let child_has_non_visible_overflow = ["overflow", "overflow-x", "overflow-y"]
                            .iter()
                            .any(|p| {
                                read_resolved(p).is_some_and(|v| {
                                    let l = v.to_ascii_lowercase();
                                    !l.is_empty() && l != "visible"
                                })
                            });
                        if is_inline_child {
                            let va = read_prop("vertical-align");
                            let uses_default_baseline = va
                                .as_deref()
                                .is_none_or(|v| v.eq_ignore_ascii_case("baseline"));
                            ensure(
                                !(child_display.as_deref() == Some("inline-block")
                                    && uses_default_baseline
                                    && child_has_non_visible_overflow),
                                "Set vertical-align or overflow: visible before wrapping this inline-block element in a Stack, or edit it in Code.",
                            )?;
                            stack_css.insert("display".into(), Some("inline-flex".into()));
                            if child_display.as_deref() == Some("inline-block") {
                                stack_css.insert("baseline-source".into(), Some("last".into()));
                            }
                            if let Some(va) = va {
                                stack_css.insert("vertical-align".into(), Some(va));
                            }
                        }

                        stack_css.insert("align-items".into(), Some("stretch".into()));
                        stack_css.insert("box-sizing".into(), Some("border-box".into()));
                        stack_css.insert("width".into(), Some("auto".into()));
                        stack_css.insert("height".into(), Some("auto".into()));

                        let is_border_box = read_resolved("box-sizing")
                            .is_some_and(|bs| bs.eq_ignore_ascii_case("border-box"));
                        let pad_sh = read_prop("padding");
                        let pad_4 = pad_sh
                            .as_deref()
                            .and_then(crate::authored_geometry::expand_box_four_values);
                        let side_pad = |idx: usize, longhand: &str| -> Option<String> {
                            read_prop(longhand)
                                .or_else(|| pad_4.map(|p| p[idx].to_owned()))
                                .filter(|v| !is_css_zero_len(v))
                        };
                        let border_width_from_shorthand = |raw: &str| -> Option<String> {
                            crate::authored_geometry::split_css_tokens(raw)
                                .into_iter()
                                .find(|tok| {
                                    tok.bytes().next().is_some_and(|b| b.is_ascii_digit() || b == b'.')
                                        || matches!(tok.to_ascii_lowercase().as_str(), "thin" | "medium" | "thick")
                                })
                                .map(str::to_owned)
                        };
                        let border_sh_w = read_prop("border-width")
                            .and_then(|v| {
                                crate::authored_geometry::expand_box_four_values(&v)
                                    .map(|arr| [arr[0].to_owned(), arr[1].to_owned(), arr[2].to_owned(), arr[3].to_owned()])
                            })
                            .or_else(|| {
                                read_prop("border")
                                    .and_then(|v| border_width_from_shorthand(&v))
                                    .map(|w| [w.clone(), w.clone(), w.clone(), w])
                            });
                        let has_inline_important = |prop: &str| -> bool {
                            child_dom_node
                                .and_then(|n| n.attr("style"))
                                .is_some_and(|st| {
                                    crate::css_ast::parse_inline_style_declarations(&st)
                                        .into_iter()
                                        .any(|d| d.important && crate::css_ast::css_properties_overlap(&d.property, prop))
                                })
                        };
                        let border_style_visible = |raw: &str| -> bool {
                            let l = raw.trim().to_ascii_lowercase();
                            !l.is_empty() && l != "none" && l != "hidden"
                        };
                        let border_sh_style_visible = |raw: &str| -> bool {
                            crate::authored_geometry::split_css_tokens(raw)
                                .into_iter()
                                .any(|tok| {
                                    matches!(
                                        tok.to_ascii_lowercase().as_str(),
                                        "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"
                                    )
                                })
                        };
                        let border_sh_s = read_prop("border-style")
                            .and_then(|v| {
                                crate::authored_geometry::expand_box_four_values(&v)
                                    .map(|arr| [arr[0].to_owned(), arr[1].to_owned(), arr[2].to_owned(), arr[3].to_owned()])
                            })
                            .or_else(|| {
                                read_prop("border")
                                    .filter(|v| border_sh_style_visible(v))
                                    .map(|_| ["solid".into(), "solid".into(), "solid".into(), "solid".into()])
                            });
                        let side_border_visible = |idx: usize, side: &str| -> bool {
                            if let Some(s) = read_prop(&format!("border-{side}-style")) {
                                return border_style_visible(&s);
                            }
                            if let Some(sh) = read_prop(&format!("border-{side}")) {
                                return border_sh_style_visible(&sh);
                            }
                            border_sh_s
                                .as_ref()
                                .is_some_and(|arr| border_style_visible(&arr[idx]))
                        };
                        let side_border = |idx: usize, side: &str| -> Option<String> {
                            if !side_border_visible(idx, side) {
                                return None;
                            }
                            read_prop(&format!("border-{side}-width"))
                                .or_else(|| {
                                    read_prop(&format!("border-{side}"))
                                        .and_then(|v| border_width_from_shorthand(&v))
                                })
                                .or_else(|| border_sh_w.as_ref().map(|arr| arr[idx].clone()))
                                .filter(|v| !is_css_zero_len(v))
                        };
                        let outer_dim = |val: &str, axis_h: bool| -> String {
                            if is_border_box {
                                return val.to_owned();
                            }
                            let extras: Vec<String> = if axis_h {
                                [
                                    side_pad(3, "padding-left"),
                                    side_pad(1, "padding-right"),
                                    side_border(3, "left"),
                                    side_border(1, "right"),
                                ]
                                .into_iter()
                                .flatten()
                                .collect()
                            } else {
                                [
                                    side_pad(0, "padding-top"),
                                    side_pad(2, "padding-bottom"),
                                    side_border(0, "top"),
                                    side_border(2, "bottom"),
                                ]
                                .into_iter()
                                .flatten()
                                .collect()
                            };
                            if extras.is_empty() {
                                val.to_owned()
                            } else {
                                format!("calc({val} + {})", extras.join(" + "))
                            }
                        };

                        let explicit_width = read_prop("width")
                            .filter(|w| !w.eq_ignore_ascii_case("auto"));
                        let explicit_min_w = read_prop("min-width");
                        let explicit_max_w = read_prop("max-width");
                        if let Some(w) = explicit_width {
                            ensure(
                                !has_inline_important("width"),
                                "Remove inline !important width before wrapping this layer in a Stack, or edit it in Code.",
                            )?;
                            stack_css.insert("width".into(), Some(outer_dim(&w, true)));
                            child_resets.insert("width".into(), Some("auto".into()));
                            child_resets.insert("box-sizing".into(), Some("border-box".into()));
                            if explicit_min_w.is_none() {
                                child_resets.insert("min-width".into(), Some("0".into()));
                            }
                            if needs_important_reset("width") {
                                child_reset_important.insert("width".into());
                                child_reset_important.insert("box-sizing".into());
                                if explicit_min_w.is_none() {
                                    child_reset_important.insert("min-width".into());
                                }
                            }
                        }
                        if let Some(mw) = explicit_min_w {
                            stack_css.insert("min-width".into(), Some(outer_dim(&mw, true)));
                            child_resets.insert("min-width".into(), Some("0".into()));
                            if needs_important_reset("min-width") {
                                child_reset_important.insert("min-width".into());
                            }
                        } else if parent_is_flex && child_has_non_visible_overflow {
                            stack_css.insert("min-width".into(), Some("0".into()));
                        }
                        if let Some(mw) = explicit_max_w {
                            stack_css.insert("max-width".into(), Some(outer_dim(&mw, true)));
                            child_resets.insert("max-width".into(), Some("none".into()));
                            if needs_important_reset("max-width") {
                                child_reset_important.insert("max-width".into());
                            }
                        }

                        let explicit_height = read_prop("height")
                            .filter(|h| !h.eq_ignore_ascii_case("auto"));
                        let explicit_min_h = read_prop("min-height");
                        let explicit_max_h = read_prop("max-height");
                        let transfers_vertical = explicit_height.is_some()
                            || explicit_min_h.is_some()
                            || explicit_max_h.is_some();
                        if let Some(h) = explicit_height {
                            ensure(
                                !has_inline_important("height"),
                                "Remove inline !important height before wrapping this layer in a Stack, or edit it in Code.",
                            )?;
                            stack_css.insert("height".into(), Some(outer_dim(&h, false)));
                            child_resets.insert("height".into(), Some("auto".into()));
                            child_resets.insert("box-sizing".into(), Some("border-box".into()));
                            if explicit_min_h.is_none() {
                                child_resets.insert("min-height".into(), Some("0".into()));
                            }
                            if needs_important_reset("height") {
                                child_reset_important.insert("height".into());
                                child_reset_important.insert("box-sizing".into());
                                if explicit_min_h.is_none() {
                                    child_reset_important.insert("min-height".into());
                                }
                            }
                        }
                        if let Some(mh) = explicit_min_h {
                            stack_css.insert("min-height".into(), Some(outer_dim(&mh, false)));
                            child_resets.insert("min-height".into(), Some("0".into()));
                            if needs_important_reset("min-height") {
                                child_reset_important.insert("min-height".into());
                            }
                        } else if parent_is_flex && child_has_non_visible_overflow {
                            stack_css.insert("min-height".into(), Some("0".into()));
                        }
                        if let Some(mh) = explicit_max_h {
                            stack_css.insert("max-height".into(), Some(outer_dim(&mh, false)));
                            child_resets.insert("max-height".into(), Some("none".into()));
                            if needs_important_reset("max-height") {
                                child_reset_important.insert("max-height".into());
                            }
                        }

                        for mprop in [
                            "margin",
                            "margin-inline",
                            "margin-block",
                            "margin-inline-start",
                            "margin-inline-end",
                            "margin-block-start",
                            "margin-block-end",
                            "margin-top",
                            "margin-right",
                            "margin-bottom",
                            "margin-left",
                        ] {
                            if let Some(val) = read_prop(mprop)
                                && !is_css_zero_len(&val)
                            {
                                stack_css.insert(mprop.into(), Some(val));
                                if needs_important_reset(mprop) {
                                    child_reset_important.insert("margin".into());
                                }
                            }
                        }
                        child_resets.insert("margin".into(), Some("0".into()));

                        if let Some(ord) = read_prop("order")
                            && ord != "0"
                        {
                            stack_css.insert("order".into(), Some(ord));
                            child_resets.insert("order".into(), Some("0".into()));
                            if needs_important_reset("order") {
                                child_reset_important.insert("order".into());
                            }
                        }
                        for aprop in ["place-self", "align-self", "justify-self"] {
                            if let Some(val) = read_prop(aprop)
                                && !val.eq_ignore_ascii_case("auto")
                            {
                                stack_css.insert(aprop.into(), Some(val));
                                child_resets.insert(aprop.into(), Some("auto".into()));
                                if needs_important_reset(aprop) {
                                    child_reset_important.insert(aprop.into());
                                }
                            }
                        }
                        for gprop in [
                            "grid-area",
                            "grid-column",
                            "grid-row",
                            "grid-column-start",
                            "grid-column-end",
                            "grid-row-start",
                            "grid-row-end",
                        ] {
                            if let Some(val) = read_prop(gprop)
                                && !val.eq_ignore_ascii_case("auto")
                            {
                                stack_css.insert(gprop.into(), Some(val));
                                child_resets.insert(gprop.into(), Some("auto".into()));
                                if needs_important_reset(gprop) {
                                    child_reset_important.insert(gprop.into());
                                }
                            }
                        }
                        if read_resolved("position").is_some_and(|p| p.eq_ignore_ascii_case("relative")) {
                            stack_css.insert("position".into(), Some("relative".into()));
                            child_resets.insert("position".into(), Some("static".into()));
                            if needs_important_reset("position") {
                                child_reset_important.insert("position".into());
                            }
                            for oprop in [
                                "inset",
                                "inset-inline",
                                "inset-block",
                                "inset-inline-start",
                                "inset-inline-end",
                                "inset-block-start",
                                "inset-block-end",
                                "top",
                                "right",
                                "bottom",
                                "left",
                            ] {
                                if let Some(val) = read_prop(oprop)
                                    && !val.eq_ignore_ascii_case("auto")
                                {
                                    stack_css.insert(oprop.into(), Some(val));
                                    child_resets.insert(oprop.into(), Some("auto".into()));
                                    if needs_important_reset(oprop) {
                                        child_reset_important.insert(oprop.into());
                                    }
                                }
                            }
                            if let Some(val) = read_prop("z-index")
                                && !val.eq_ignore_ascii_case("auto")
                            {
                                stack_css.insert("z-index".into(), Some(val));
                            }
                        }
                        if parent_is_flex {
                            let fg = read_prop("flex-grow");
                            let fs = read_prop("flex-shrink");
                            let fb = read_prop("flex-basis");
                            let flex_sh = read_prop("flex");
                            if let Some(fval) = flex_sh {
                                stack_css.insert("flex".into(), Some(fval));
                            } else if fg.is_some() || fs.is_some() || fb.is_some() {
                                stack_css.insert("flex-grow".into(), Some(fg.unwrap_or_else(|| "0".into())));
                                stack_css.insert("flex-shrink".into(), Some(fs.unwrap_or_else(|| "1".into())));
                                stack_css.insert("flex-basis".into(), Some(fb.unwrap_or_else(|| "auto".into())));
                            } else {
                                stack_css.insert("flex".into(), Some("0 1 auto".into()));
                            }
                            if needs_important_reset("flex")
                                || needs_important_reset("flex-grow")
                                || needs_important_reset("flex-shrink")
                                || needs_important_reset("flex-basis")
                            {
                                child_reset_important.insert("flex".into());
                            }
                        }
                        if parent_is_flex || parent_is_grid || transfers_vertical {
                            child_resets.insert("flex".into(), Some("1 1 auto".into()));
                        }
                        for prop in child_resets.keys() {
                            ensure(
                                !has_inline_important(prop),
                                "Remove inline !important layout styles before wrapping this layer in a Stack, or edit it in Code.",
                            )?;
                        }
                        let mut needed_vars: BTreeSet<String> = BTreeSet::new();
                        let collect_var_names = |val: &str, dest: &mut BTreeSet<String>| {
                            let bytes = val.as_bytes();
                            let mut idx = 0usize;
                            while idx + 2 < bytes.len() {
                                if &bytes[idx..idx + 2] == b"--" {
                                    let s = idx;
                                    idx += 2;
                                    while idx < bytes.len()
                                        && (bytes[idx].is_ascii_alphanumeric()
                                            || matches!(bytes[idx], b'-' | b'_'))
                                    {
                                        idx += 1;
                                    }
                                    if idx > s + 2 {
                                        dest.insert(val[s..idx].to_owned());
                                    }
                                } else {
                                    idx += 1;
                                }
                            }
                        };
                        for val in stack_css.values().flatten() {
                            collect_var_names(val, &mut needed_vars);
                        }
                        let mut child_state_vars: BTreeSet<String> = BTreeSet::new();
                        let mut child_own_decls: BTreeMap<String, String> = BTreeMap::new();
                        if !needed_vars.is_empty() {
                            let child_decls = before_lens.declarations(child_id, crate::CascadeState::Default);
                            loop {
                                let prev = needed_vars.len();
                                let cur_vars: Vec<String> = needed_vars.iter().cloned().collect();
                                for v in cur_vars {
                                    if let Some(d) = child_decls.get(&v) {
                                        collect_var_names(&d.raw_value, &mut needed_vars);
                                    }
                                }
                                if needed_vars.len() == prev {
                                    break;
                                }
                            }
                            if let Some(cnode) = child_dom_node {
                                let ast = before.combined_css_ast();
                                let mut best_rest: BTreeMap<
                                    String,
                                    (crate::authored_geometry::CascadePriority, String),
                                > = BTreeMap::new();
                                for (ridx, rule) in ast.rules.iter().enumerate() {
                                    if !rule.media_applies(width) {
                                        continue;
                                    }
                                    let mut best_rest_spec: Option<(u32, u32, u32)> = None;
                                    let mut matches_state_arm = false;
                                    for arm in &rule.selectors {
                                        let base = arm.base_selector.trim();
                                        if base.is_empty() {
                                            continue;
                                        }
                                        let hits_child = dom_query::Matcher::new(base).is_ok_and(|m| {
                                            actual_dom
                                                .select_matcher(&m)
                                                .nodes()
                                                .iter()
                                                .any(|n| n.id == cnode.id)
                                        });
                                        if !hits_child {
                                            continue;
                                        }
                                        if !arm.states.is_empty() || arm.has_non_base_pseudo {
                                            matches_state_arm = true;
                                        } else if best_rest_spec.is_none_or(|s| arm.specificity > s) {
                                            best_rest_spec = Some(arm.specificity);
                                        }
                                    }
                                    if matches_state_arm {
                                        for d in &rule.declarations {
                                            if needed_vars.contains(&d.property) {
                                                child_state_vars.insert(d.property.clone());
                                            }
                                        }
                                    }
                                    if let Some(spec) = best_rest_spec {
                                        for (didx, d) in rule.declarations.iter().enumerate() {
                                            if needed_vars.contains(&d.property) {
                                                let layer_prio = match (d.important, rule.layer_rank) {
                                                    (false, None) => i64::MAX,
                                                    (false, Some(rank)) => rank as i64,
                                                    (true, None) => i64::MIN,
                                                    (true, Some(rank)) => -(rank as i64),
                                                };
                                                let prio: crate::authored_geometry::CascadePriority = (
                                                    d.important,
                                                    false,
                                                    layer_prio,
                                                    spec,
                                                    0usize,
                                                    (ridx, didx),
                                                );
                                                let val = crate::css_ast::strip_css_important(&d.value)
                                                    .trim()
                                                    .to_owned();
                                                match best_rest.get(&d.property) {
                                                    Some((existing, _)) if *existing > prio => {}
                                                    _ => {
                                                        best_rest.insert(d.property.clone(), (prio, val));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(st) = cnode.attr("style") {
                                    let inline_order = ast.rules.len();
                                    for (didx, d) in crate::css_ast::parse_inline_style_declarations(&st)
                                        .into_iter()
                                        .enumerate()
                                    {
                                        if needed_vars.contains(&d.property) {
                                            let layer_prio = if d.important { i64::MIN } else { i64::MAX };
                                            let prio: crate::authored_geometry::CascadePriority = (
                                                d.important,
                                                true,
                                                layer_prio,
                                                (0, 0, 0),
                                                0usize,
                                                (inline_order, didx),
                                            );
                                            let val = crate::css_ast::strip_css_important(&d.value)
                                                .trim()
                                                .to_owned();
                                            match best_rest.get(&d.property) {
                                                Some((existing, _)) if *existing > prio => {}
                                                _ => {
                                                    best_rest.insert(d.property, (prio, val));
                                                }
                                            }
                                        }
                                    }
                                }
                                for (k, (_, v)) in best_rest {
                                    child_own_decls.insert(k, v);
                                }
                            }
                            if !child_state_vars.is_empty() {
                                let mut state_props: Vec<String> = Vec::new();
                                for (k, v) in &stack_css {
                                    if let Some(val) = v {
                                        let mut refs = BTreeSet::new();
                                        collect_var_names(val, &mut refs);
                                        if refs.iter().any(|r| child_state_vars.contains(r)) {
                                            state_props.push(k.clone());
                                        }
                                    }
                                }
                                let can_keep_on_child = !parent_is_flex
                                    && !parent_is_grid
                                    && state_props.iter().all(|p| {
                                        matches!(p.as_str(), "width" | "height")
                                            && read_resolved(p).is_some_and(|rv| {
                                                let l = rv.to_ascii_lowercase();
                                                !l.contains('%') && l != "auto"
                                            })
                                    });
                                ensure(
                                    can_keep_on_child,
                                    "This layer's layout depends on interactive state CSS variables and cannot be wrapped in a Stack without changing its behaviour. Edit it in Code.",
                                )?;
                                for p in &state_props {
                                    if p == "width" {
                                        stack_css.insert("width".into(), Some("max-content".into()));
                                        child_resets.remove("width");
                                        child_resets.remove("min-width");
                                        child_reset_important.remove("width");
                                        child_reset_important.remove("min-width");
                                    } else if p == "height" {
                                        stack_css.insert("height".into(), Some("max-content".into()));
                                        child_resets.remove("height");
                                        child_resets.remove("min-height");
                                        child_reset_important.remove("height");
                                        child_reset_important.remove("min-height");
                                    }
                                }
                                let mut remaining_vars = BTreeSet::new();
                                for val in stack_css.values().flatten() {
                                    collect_var_names(val, &mut remaining_vars);
                                }
                                child_own_decls.retain(|k, _| remaining_vars.contains(k));
                            }
                            for (vname, vval) in child_own_decls {
                                stack_css.entry(vname).or_insert(Some(vval));
                            }
                        }
                    } else if multi_block_in_flow {
                        for &cid in &ids {
                            let has_vertical_margin = [
                                "margin",
                                "margin-top",
                                "margin-bottom",
                                "margin-block",
                                "margin-block-start",
                                "margin-block-end",
                            ]
                            .iter()
                            .any(|p| {
                                before_lens
                                    .get(cid, crate::CascadeState::Default, p)
                                    .is_some_and(|d| {
                                        let v = crate::css_ast::strip_css_important(&d.resolved_value)
                                            .trim();
                                        !v.is_empty()
                                            && !v.split_whitespace().all(|tok| {
                                                let t = tok.trim();
                                                t == "0"
                                                    || t.strip_suffix("px")
                                                        .and_then(|n| n.parse::<f64>().ok())
                                                        .is_some_and(|n| n.abs() <= 1e-6)
                                                    || t.strip_suffix("rem")
                                                        .and_then(|n| n.parse::<f64>().ok())
                                                        .is_some_and(|n| n.abs() <= 1e-6)
                                                    || t.strip_suffix("em")
                                                        .and_then(|n| n.parse::<f64>().ok())
                                                        .is_some_and(|n| n.abs() <= 1e-6)
                                                    || t.strip_suffix('%')
                                                        .and_then(|n| n.parse::<f64>().ok())
                                                        .is_some_and(|n| n.abs() <= 1e-6)
                                            })
                                    })
                            });
                            let has_pct_height = ["height", "min-height", "max-height"]
                                .iter()
                                .any(|p| {
                                    before_lens
                                        .get(cid, crate::CascadeState::Default, p)
                                        .is_some_and(|d| d.resolved_value.contains('%'))
                                });
                            ensure(
                                !has_vertical_margin && !has_pct_height,
                                "These block siblings use vertical margins or percentage heights that depend on normal block flow; wrapping them in a Stack would shift nearby layers. Edit them in Code.",
                            )?;
                        }
                        stack_css.insert("align-items".into(), Some("stretch".into()));
                        stack_css.insert("box-sizing".into(), Some("border-box".into()));
                        stack_css.insert("width".into(), Some("auto".into()));
                        stack_css.insert("height".into(), Some("auto".into()));
                    } else {
                        ensure(
                            selected_contiguous_in_parent,
                            "Select contiguous siblings to wrap in a Stack without moving other layers, or edit in Code.",
                        )?;
                        ensure(
                            !parent_is_grid,
                            "Wrapping multiple grid items in one Stack changes grid track placement for other siblings. Wrap one item at a time or edit in Code.",
                        )?;
                        let read_parent_prop = |prop: &str| -> Option<String> {
                            if let Some(pid) = original_parent
                                && let Some(d) =
                                    before_lens.get(pid, crate::CascadeState::Default, prop)
                            {
                                let clean = crate::css_ast::strip_css_important(&d.resolved_value)
                                    .trim()
                                    .to_owned();
                                if !clean.is_empty() {
                                    return Some(clean);
                                }
                            }
                            let pnode = real_parent_node?;
                            if let Some(st) = pnode.attr("style")
                                && let Some(d) = crate::css_ast::parse_inline_style_declarations(&st)
                                    .into_iter()
                                    .rev()
                                    .find(|d| d.property.eq_ignore_ascii_case(prop))
                            {
                                let clean = crate::css_ast::strip_css_important(&d.value)
                                    .trim()
                                    .to_owned();
                                if !clean.is_empty() {
                                    return Some(clean);
                                }
                            }
                            let ast = before.combined_css_ast();
                            let mut best: Option<(crate::authored_geometry::CascadePriority, String)> =
                                None;
                            for (ridx, rule) in ast.rules.iter().enumerate() {
                                if !rule.media_applies(width) {
                                    continue;
                                }
                                let mut best_spec: Option<(u32, u32, u32)> = None;
                                for arm in &rule.selectors {
                                    if !arm.states.is_empty() || arm.has_non_base_pseudo {
                                        continue;
                                    }
                                    let base = arm.base_selector.trim();
                                    if !base.is_empty()
                                        && dom_query::Matcher::new(base).is_ok_and(|m| {
                                            actual_dom
                                                .select_matcher(&m)
                                                .nodes()
                                                .iter()
                                                .any(|n| n.id == pnode.id)
                                        })
                                        && best_spec.is_none_or(|s| arm.specificity > s)
                                    {
                                        best_spec = Some(arm.specificity);
                                    }
                                }
                                if let Some(spec) = best_spec {
                                    for (didx, d) in rule.declarations.iter().enumerate() {
                                        if d.property.eq_ignore_ascii_case(prop) {
                                            let layer_prio = match (d.important, rule.layer_rank) {
                                                (false, None) => i64::MAX,
                                                (false, Some(rank)) => rank as i64,
                                                (true, None) => i64::MIN,
                                                (true, Some(rank)) => -(rank as i64),
                                            };
                                            let prio: crate::authored_geometry::CascadePriority = (
                                                d.important,
                                                false,
                                                layer_prio,
                                                spec,
                                                0usize,
                                                (ridx, didx),
                                            );
                                            let val = crate::css_ast::strip_css_important(&d.value)
                                                .trim()
                                                .to_owned();
                                            if best.as_ref().is_none_or(|(prev, _)| prio >= *prev) {
                                                best = Some((prio, val));
                                            }
                                        }
                                    }
                                }
                            }
                            best.map(|(_, v)| v)
                        };
                        let parent_wrap = read_parent_prop("flex-wrap")
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let parent_justify = read_parent_prop("justify-content")
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let parent_dir = read_parent_prop("flex-direction")
                            .map(|s| s.to_ascii_lowercase())
                            .filter(|s| {
                                matches!(
                                    s.as_str(),
                                    "row" | "row-reverse" | "column" | "column-reverse"
                                )
                            })
                            .unwrap_or_else(|| "row".into());
                        let is_row = parent_dir.starts_with("row");
                        let parent_align = read_parent_prop("align-items")
                            .unwrap_or_else(|| "stretch".into());
                        ensure(
                            !matches!(parent_wrap.as_str(), "wrap" | "wrap-reverse")
                                && !parent_justify.contains("space-between")
                                && !parent_justify.contains("space-around")
                                && !parent_justify.contains("space-evenly")
                                && !parent_align.to_ascii_lowercase().contains("baseline"),
                            "Wrapping multiple items inside a wrapping, baseline, or space-distributed flex container moves other siblings. Wrap one item at a time or edit in Code.",
                        )?;
                        for &cid in &ids {
                            let non_default_order = before_lens
                                .get(cid, crate::CascadeState::Default, "order")
                                .is_some_and(|d| d.resolved_value.trim() != "0");
                            let has_flex_grow = before_lens
                                .get(cid, crate::CascadeState::Default, "flex-grow")
                                .is_some_and(|d| {
                                    d.resolved_value
                                        .trim()
                                        .parse::<f64>()
                                        .is_ok_and(|n| n > 0.0)
                                })
                                || before_lens
                                    .get(cid, crate::CascadeState::Default, "flex")
                                    .is_some_and(|d| {
                                        let first = d
                                            .resolved_value
                                            .split_whitespace()
                                            .next()
                                            .unwrap_or_default();
                                        first.parse::<f64>().is_ok_and(|n| n > 0.0)
                                    });
                            let has_auto_margin = [
                                "margin",
                                "margin-left",
                                "margin-right",
                                "margin-top",
                                "margin-bottom",
                                "margin-inline",
                                "margin-inline-start",
                                "margin-inline-end",
                                "margin-block",
                                "margin-block-start",
                                "margin-block-end",
                            ]
                            .iter()
                            .any(|p| {
                                before_lens
                                    .get(cid, crate::CascadeState::Default, p)
                                    .is_some_and(|d| {
                                        d.resolved_value
                                            .to_ascii_lowercase()
                                            .split_whitespace()
                                            .any(|t| t == "auto")
                                    })
                            });
                            let has_pct_size = [
                                "width",
                                "height",
                                "min-width",
                                "max-width",
                                "min-height",
                                "max-height",
                                "flex-basis",
                                "flex",
                            ]
                            .iter()
                            .any(|p| {
                                before_lens
                                    .get(cid, crate::CascadeState::Default, p)
                                    .is_some_and(|d| d.resolved_value.contains('%'))
                            });
                            let has_baseline_self = before_lens
                                .get(cid, crate::CascadeState::Default, "align-self")
                                .is_some_and(|d| d.resolved_value.to_ascii_lowercase().contains("baseline"));
                            let main_prop = if is_row { "width" } else { "height" };
                            let measured_main = if is_row { rects[&cid].width } else { rects[&cid].height };
                            let authored_main_px = before_lens
                                .get(cid, crate::CascadeState::Default, "flex-basis")
                                .or_else(|| before_lens.get(cid, crate::CascadeState::Default, main_prop))
                                .and_then(|d| {
                                    let clean = crate::css_ast::strip_css_important(&d.resolved_value).trim();
                                    clean.strip_suffix("px").and_then(|n| n.trim().parse::<f64>().ok())
                                });
                            let shrunk_below_authored = authored_main_px
                                .is_some_and(|px| px.is_finite() && px > measured_main + 0.5);
                            ensure(
                                !non_default_order
                                    && !has_flex_grow
                                    && !has_auto_margin
                                    && !has_pct_size
                                    && !has_baseline_self
                                    && !shrunk_below_authored,
                                "These flex items shrink, use percentage sizes, or have individual order/margins that cannot share one Stack wrapper without resizing or moving siblings. Edit them in Code.",
                            )?;
                        }
                        stack_css.insert("flex-direction".into(), Some(parent_dir));
                        stack_css.insert("align-items".into(), Some(parent_align));
                        stack_css.insert("align-self".into(), Some("stretch".into()));
                        let main_gap = if is_row {
                            read_parent_prop("column-gap").or_else(|| read_parent_prop("gap"))
                        } else {
                            read_parent_prop("row-gap").or_else(|| read_parent_prop("gap"))
                        };
                        if let Some(g) = main_gap {
                            stack_css.insert("gap".into(), Some(g));
                        }
                        if is_row {
                            stack_css.insert("width".into(), Some("max-content".into()));
                            stack_css.insert("height".into(), Some("auto".into()));
                        } else {
                            stack_css.insert("width".into(), Some("auto".into()));
                            stack_css.insert("height".into(), Some("max-content".into()));
                        }
                        stack_css.insert("flex".into(), Some("0 1 auto".into()));
                    }
                }
                crate::page_code::patch_inspector_css(&mut next.css, group_id, stack_css);
                for &id in &ids {
                    if wrapper_in_flow && ids.len() == 1 {
                        next.css = crate::authored_geometry::restore_stack_placement(&next.css, id, None);
                        if !child_resets.is_empty() {
                            write_stack_child_reset_block(
                                &mut next.css,
                                group_id,
                                id,
                                &child_resets,
                                &child_reset_important,
                            );
                        }
                    } else if wrapper_in_flow {
                        next.css = crate::authored_geometry::restore_stack_placement(&next.css, id, None);
                    } else {
                        let rect = rects[&id];
                        set_document_structure_rect(
                            &mut next,
                            id,
                            Rect {
                                x: rect.x - bounds.x,
                                y: rect.y - bounds.y,
                                ..rect
                            },
                            stack,
                        );
                        if !child_resets.is_empty() && ids.len() == 1 {
                            crate::page_code::patch_inspector_css(&mut next.css, id, child_resets.clone());
                        }
                    }
                }
            } else {
                for &id in &ids {
                    let rect = rects[&id];
                    set_document_structure_rect(
                        &mut next,
                        id,
                        Rect {
                            x: rect.x - bounds.x,
                            y: rect.y - bounds.y,
                            ..rect
                        },
                        false,
                    );
                }
            }
        }
        let result = crate::LayerIndex::parse(&next.html)?;
        ensure(ids.iter().all(|id| result.get(*id).is_some_and(|layer| layer.parent == destination_parent)),
            "The browser would move these layers outside their intended parent.")?;
        ensure_untagged_selector_matches(&before, &actual_dom, &next.html)?;
        ensure(!stationary.gains_unrepresented_styles(&next),
            "Grouping would change another layer through an authored selector. Group these layers in Code to choose which rule should apply.")?;
        stationary.preserve_after_reparent(&mut next);
        if let Some((mask_id,bounds,path))=shape_mask{
            next=crate::document_mask::mark_shape_mask(&next,group_id,mask_id,&path)?;
            let lens=crate::CascadeLens::new(&next.html,&next.css,width);
            crate::document_mask::verify_mask_source(&next,mask_id,width)?;
            ensure(lens.get(group_id,crate::CascadeState::Default,"clip-path").is_some_and(|d|d.resolved_value.contains(&format!("d-clip-{group_id}"))),
                "A stronger rule prevents the shape mask.")?;
            let declarations=crate::authored_geometry::declarations_by_id_for_width(&next.html,&next.css,width);
            for (id,rect) in &rects{
                let expected=Rect{x:rect.x-bounds.x,y:rect.y-bounds.y,..*rect};
                let styles=declarations.get(id).ok_or_else(||Error("Masked layer placement could not be verified.".into()))?;
                let near=|key:&str,expected:f64|styles.get(key).is_some_and(|v|crate::css_ast::strip_css_important(v).trim().trim_end_matches("px").parse::<f64>().is_ok_and(|x|(x-expected).abs()<0.001));
                ensure(near("left",expected.x)&&near("top",expected.y)&&near("width",expected.width)&&near("height",expected.height),"Authored positioning prevents a mask without moving the artwork.")?;
            }
        }
        let mut transaction = crate::DocTransaction::begin(&committed_before);
        transaction.replace_document(next);
        self.commit_layout_document(page, size, &committed_before, transaction)
    }

    pub(crate) fn group_elements(&mut self, page_id: Uuid, ids: Vec<Uuid>) -> Result<()> {
        self.wrap_elements(page_id, ids, false)
    }

    pub(crate) fn stack_elements(&mut self, page_id: Uuid, ids: Vec<Uuid>) -> Result<()> {
        if ids.len() == 1 {
            let size = self.edit_layout_id(page_id, None, [ids[0]])?;
            let resolved = self.resolve_layout_elements(page_id, size)?;
            if let Some(element) = find_element(&resolved, ids[0])
                && element.kind == ElementKind::Box
            {
                if matches!(element.layout, ElementLayout::Stack { .. }) {
                    return Ok(());
                }
                let mut style = element.style.clone();
                if !element.children.is_empty() {
                    style.sizing.width = SizingMode::Fit;
                    style.sizing.height = SizingMode::Fit;
                }
                return self.update_elements(
                    page_id,
                    vec![ElementPatch {
                        id: ids[0],
                        layout: Some(default_stack()),
                        style: Some(style),
                        ..Default::default()
                    }],
                );
            }
        }
        self.wrap_elements(page_id, ids, true)
    }

    fn wrap_elements(&mut self, page_id: Uuid, ids: Vec<Uuid>, stack: bool) -> Result<()> {
        ensure(
            ids.len() >= if stack { 1 } else { 2 },
            if stack {
                "Choose layers to wrap."
            } else {
                "Choose at least two layers to group."
            },
        )?;
        let group_name = next_default_name(
            self,
            if stack {
                &ElementKind::Box
            } else {
                &ElementKind::Group
            },
        );
        let mut unique = BTreeSet::new();
        for id in &ids {
            ensure(unique.insert(*id), "A layer was grouped twice.")?;
        }
        let size_id = self.edit_layout_id(page_id, None, unique.iter().copied())?;
        let layout_width = f64::from(
            self.page(page_id)?
                .size(size_id)
                .ok_or_else(|| Error("This layout no longer exists.".into()))?
                .width,
        );
        let mut parent: Option<Vec<usize>> = None;
        let mut positions = Vec::with_capacity(unique.len());
        let roots = self.edit_roots_mut(page_id, Some(size_id), unique.iter().copied())?;
        for id in &unique {
            let path = path_to_element(roots, *id)
                .ok_or_else(|| Error("These layers no longer exist.".into()))?;
            let (index, parent_path) = path.split_last().expect("an element path");
            match &parent {
                None => parent = Some(parent_path.to_vec()),
                Some(expected) if expected != parent_path => {
                    return Err(Error(
                        "Select layers with the same parent before grouping.".into(),
                    ));
                }
                Some(_) => {}
            }
            positions.push(*index);
        }
        positions.sort_unstable();
        let parent = parent.expect("selected layers have a parent");
        let top = *positions.last().expect("selected layers");
        let children = container_mut(roots, &parent);
        let union = positions
            .iter()
            .fold(None::<Rect>, |union, index| {
                let rect = children[*index].rect;
                Some(match union {
                    None => rect,
                    Some(union) => union_rect(&union, &rect),
                })
            })
            .expect("selected layers have a union");
        let mut grouped = Vec::with_capacity(positions.len());
        for index in &positions {
            grouped.push(children[*index].clone());
        }
        for index in positions.iter().rev() {
            children.remove(*index);
        }
        let mut group = group_element(union, grouped);
        group.name = Some(group_name);
        if stack {
            group.kind = ElementKind::Box;
            group.layout = default_stack();
            group.style.sizing.width = SizingMode::Fit;
            group.style.sizing.height = SizingMode::Fit;
        }
        let mut child_rebasings = Vec::with_capacity(group.children.len());
        for child in &mut group.children {
            let before = child.rect;
            child.rect.x -= union.x;
            child.rect.y -= union.y;
            child_rebasings.push((child.id, before, child.rect));
        }
        let mut wrapped_subtree_ids = BTreeSet::new();
        collect_ids(&group.children, &mut wrapped_subtree_ids);
        let group_id = group.id;
        let group_sidebar_style = stack.then(|| crate::web_codegen::sidebar_style(&group));
        let at = (top + 1 - group.children.len()).min(children.len());
        children.insert(at, group);
        let next_sibling_id = children.get(at + 1).map(|el| el.id);

        if let Some(layout) = self.page_mut(page_id)?.size_mut(size_id)
            && let Some(code) = layout.legacy_code_mut().filter(|c| !c.html.trim().is_empty())
        {
            let child_ids: Vec<Uuid> = child_rebasings.iter().map(|(id, _, _)| *id).collect();
            let before = AuthoredCascadeSnapshot::capture(code, layout_width, wrapped_subtree_ids);
            if crate::code_index::wrap_authored_elements_in_code(
                &mut code.html,
                group_id,
                &child_ids,
                next_sibling_id,
                stack,
            )? {
                before.preserve_after_reparent(code);

                let mut container_decls: BTreeMap<String, Option<String>> = BTreeMap::new();
                container_decls.insert("position".into(), Some("absolute".into()));
                container_decls.insert("left".into(), Some(format!("{}px", union.x)));
                container_decls.insert("top".into(), Some(format!("{}px", union.y)));
                if let Some(stack_style) = group_sidebar_style {
                    for (prop, val) in stack_style {
                        container_decls.insert(prop, Some(val));
                    }
                } else {
                    container_decls.insert("width".into(), Some(format!("{}px", union.width)));
                    container_decls.insert("height".into(), Some(format!("{}px", union.height)));
                }
                crate::page_code::patch_inspector_css(&mut code.css, group_id, container_decls);

                for (child_id, before_rect, after_rect) in child_rebasings {
                    if stack {
                        if crate::authored_geometry::is_element_absolutely_positioned(
                            &code.html,
                            &code.css,
                            child_id,
                            layout_width,
                        ) {
                            let mut flow_patch = BTreeMap::new();
                            flow_patch.insert("position".into(), Some("static !important".into()));
                            flow_patch.insert("left".into(), Some("auto !important".into()));
                            flow_patch.insert("top".into(), Some("auto !important".into()));
                            crate::page_code::patch_inspector_css(
                                &mut code.css,
                                child_id,
                                flow_patch,
                            );
                        }
                    } else {
                        rebase_authored_child_position(
                            code,
                            child_id,
                            before_rect,
                            after_rect,
                            layout_width,
                        )?;
                    }
                }
            }
            let (folded, count) =
                crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
            if count > 0 {
                code.css = folded;
            }
        }
        Ok(())
    }

    pub(crate) fn ungroup_elements(&mut self, page_id: Uuid, id: Uuid) -> Result<()> {
        let size_id = self.edit_layout_id(page_id, None, [id])?;
        let layout_width = f64::from(
            self.page(page_id)?
                .size(size_id)
                .ok_or_else(|| Error("This layout no longer exists.".into()))?
                .width,
        );
        let roots = self.edit_roots_mut(page_id, Some(size_id), [id])?;
        let path = path_to_element(roots, id)
            .ok_or_else(|| Error("This group no longer exists.".into()))?;
        let (index, parent_path) = path.split_last().expect("an element path");
        let children = container_mut(roots, parent_path);
        ensure(
            matches!(children[*index].kind, ElementKind::Group),
            "Only a group can be ungrouped.",
        )?;
        let group = children.remove(*index);
        let origin = (group.rect.x, group.rect.y);
        let group_rotation = group.rotation;
        let mut inner = group.children;
        let mut child_rebasings = Vec::with_capacity(inner.len());
        for child in &mut inner {
            let before = child.rect;
            child.rect.x += origin.0;
            child.rect.y += origin.1;
            child.rotation += group_rotation;
            child_rebasings.push((child.id, before, child.rect, child.rotation));
        }
        let mut subtree_ids = BTreeSet::new();
        collect_ids(&inner, &mut subtree_ids);
        children.splice(*index..*index, inner);

        if let Some(layout) = self.page_mut(page_id)?.size_mut(size_id)
            && let Some(code) = layout.legacy_code_mut().filter(|c| !c.html.trim().is_empty())
        {
            let before = AuthoredCascadeSnapshot::capture(code, layout_width, subtree_ids);
            if crate::code_index::unwrap_authored_group_in_code(&mut code.html, id) {
                let removed = BTreeSet::from([id]);
                if let Some(cleaned) =
                    crate::code_index::clean_removed_code(code, Some(code.html.clone()), &removed)
                {
                    *code = cleaned.into();
                }
                before.preserve_after_reparent(code);
                for (child_id, before_rect, after_rect, after_rotation) in child_rebasings {
                    rebase_authored_child_position(
                        code,
                        child_id,
                        before_rect,
                        after_rect,
                        layout_width,
                    )?;
                    if group_rotation.abs() > 1e-4 {
                        let mut rot_patch = BTreeMap::new();
                        if after_rotation.abs() <= 1e-4 {
                            rot_patch.insert("rotate".into(), None);
                        } else {
                            rot_patch.insert("rotate".into(), Some(format!("{after_rotation}deg")));
                        }
                        crate::page_code::patch_inspector_css(&mut code.css, child_id, rot_patch);
                    }
                }
            }
            let (folded, count) =
                crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
            if count > 0 {
                code.css = folded;
            }
        }
        Ok(())
    }

    pub(crate) fn convert_document_layer(
        &mut self, page: Uuid, size: Uuid, id: Uuid, kind: ElementKind, image: Option<Uuid>,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.document_source().ok_or_else(|| Error("This layout has no document.".into()))?.clone();
        let index = before.layer_index()?;
        let isolated_kind=index.get(id).is_some_and(|entry| entry.isolated_kind);
        let private_kind=before.private_layer_metadata().get(&id).is_some_and(|properties| properties.kind.is_some());
        ensure(!index.locked_by_ancestry(id), "Unlock the layer before converting it.")?;
        ensure(crate::DocumentComponentIndex::from_code(self, &before)?.binding(id).is_none(),
            "Convert the shared definition rather than one instance.")?;
        let layer = crate::document_layers::editor_document_layer(self, layout, id)?;
        ensure(layer.children.is_empty() && layer.layout.is_free() && layer.url.is_none(),
            "This layer cannot be converted directly.")?;
        let (tag, picture) = match kind {
            ElementKind::Button if image.is_none()
                && matches!(layer.kind, ElementKind::Box | ElementKind::Text | ElementKind::Button) => ("button", None),
            ElementKind::Image if matches!(layer.kind, ElementKind::Box | ElementKind::Image)
                && image.is_some_and(|id| self.has_picture(id)) => {
                let id = image.expect("validated picture");
                ("img", Some(crate::export::picture_export_path_for_mime(id, self.picture_mime(id).as_deref())))
            }
            _ => return Err(Error("This layer cannot be converted to that kind.".into())),
        };
        let editor_kind = crate::web_codegen::layer_kind_token(&kind);
        let mut transaction = crate::DocTransaction::begin(&before);
        transaction.edit_code(|code| {
            crate::code_index::convert_layout_layer_in_code(code, id, &kind, picture.as_deref(), &layer.label())?;
            if !private_kind {
                code.html = crate::code_index::patch_layer_attributes(&code.html, id, &[
                    (if isolated_kind {crate::layer_index::ISOLATED_EDITOR_KIND} else {"data-d-kind"}, Some(editor_kind)),
                ])?;
            }
            let checked = crate::SharedPageCode::new(code.clone()).layer_index()?;
            ensure(checked.get(id).is_some_and(|entry| entry.tag == tag),
                "The layer's authored markup could not be converted.")
        })?;
        if private_kind {
            let mut metadata=before.private_layer_metadata().clone();
            metadata.get_mut(&id).expect("private kind").kind=Some(editor_kind.into());
            transaction.replace_private_layer_metadata(metadata)?;
        }
        self.commit_layout_document(page, size, &before, transaction)
    }

    pub(crate) fn update_document_semantics(
        &mut self, page: Uuid, size: Uuid, id: Uuid, tag: Option<Option<String>>,
        alt: Option<Option<String>>, link_new_tab: Option<bool>,
    ) -> Result<()> {
        let layout = self.page(page)?.size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let before = layout.code().ok_or_else(|| Error("This layout has no source.".into()))?.clone();
        let index = before.layer_index()?;
        ensure(!index.locked_by_ancestry(id), "Unlock this layer before changing it.")?;
        let mut element = crate::document_layers::editor_document_layer(self, layout, id)?;
        let tag = tag.map(|tag| tag.map(|tag| tag.trim().to_ascii_lowercase()).filter(|tag| !tag.is_empty()));
        if let Some(tag) = &tag { element.meta.html_tag = tag.clone(); }
        if let Some(alt) = &alt { element.meta.alt_text = alt.clone(); }
        if let Some(new_tab) = link_new_tab { element.meta.link_new_tab = new_tab; }
        element.meta.validate()?;
        let mut edit = crate::DocTransaction::begin(&before);
        edit.edit_code(|code| crate::code_index::sync_element_semantics_in_code(
            code, &element, tag.as_ref(), alt.as_ref(), link_new_tab,
        ))?;
        self.commit_layout_document(page, size, &before, edit)
    }

    pub(crate) fn update_element_context(
        &mut self,
        element_id: Uuid,
        context: Vec<RequestAttachment>,
    ) -> Result<()> {
        ensure(
            context.len() <= MAX_ELEMENT_CONTEXT,
            "A layer supports at most 32 context attachments.",
        )?;
        for attachment in &context {
            attachment.validate()?;
        }
        if let Some(element) = self.element_mut(element_id) {
            element.meta.context = context;
        } else {
            let mut matches = self.pages.iter().flat_map(|page| &page.sizes)
                .filter(|size| Self::document_layout_has_layer(size, element_id));
            let size = matches.next().filter(|_| matches.next().is_none())
                .ok_or_else(|| Error("Choose a layer in one document layout.".into()))?.id;
            self.document_layer_notes.entry(size).or_default().entry(element_id).or_default().context = context;
        }
        Ok(())
    }
}

fn document_subtree_ids(index: &crate::LayerIndex, roots: &[Uuid]) -> Result<BTreeSet<Uuid>> {
    let mut seen = BTreeSet::new();
    let mut visit = roots.to_vec();
    while let Some(id) = visit.pop() {
        if seen.insert(id) {
            let node = index.get(id).ok_or_else(|| Error("This document layer no longer exists.".into()))?;
            visit.extend_from_slice(&node.children);
        }
    }
    Ok(seen)
}

fn prune_logical_groups(
    groups: &mut crate::LogicalGroups,
    metadata: &mut crate::PrivateLayerMetadata,
    removed: &BTreeSet<Uuid>,
    keep_group: Option<Uuid>,
) -> bool {
    let preserved: BTreeSet<Uuid> = keep_group.into_iter().collect();
    prune_logical_groups_preserving(groups, metadata, removed, &preserved)
}

fn prune_logical_groups_preserving(
    groups: &mut crate::LogicalGroups,
    metadata: &mut crate::PrivateLayerMetadata,
    removed: &BTreeSet<Uuid>,
    preserved: &BTreeSet<Uuid>,
) -> bool {
    let mut changed = false;
    for (&gid, members) in groups.iter_mut() {
        if preserved.contains(&gid) {
            continue;
        }
        let len_before = members.len();
        members.retain(|id| !removed.contains(id));
        if members.len() != len_before {
            changed = true;
        }
    }
    loop {
        let Some((gid, survivor)) = groups
            .iter()
            .find(|&(&gid, members)| !preserved.contains(&gid) && members.len() <= 1)
            .map(|(&gid, members)| (gid, members.first().copied()))
        else {
            break;
        };
        groups.remove(&gid);
        metadata.remove(&gid);
        changed = true;
        for members in groups.values_mut() {
            if let Some(pos) = members.iter().position(|&id| id == gid) {
                if let Some(s) = survivor {
                    if members.contains(&s) {
                        members.remove(pos);
                    } else {
                        members[pos] = s;
                    }
                } else {
                    members.remove(pos);
                }
            }
        }
    }
    changed
}

fn is_css_zero_len(val: &str) -> bool {
    let t = val.trim();
    t == "0"
        || t.strip_suffix("px")
            .or_else(|| t.strip_suffix("em"))
            .or_else(|| t.strip_suffix("rem"))
            .or_else(|| t.strip_suffix('%'))
            .is_some_and(|n| n.trim().parse::<f64>().is_ok_and(|x| x == 0.0))
}

fn write_stack_child_reset_block(
    css: &mut String,
    group_id: Uuid,
    child_id: Uuid,
    resets: &BTreeMap<String, Option<String>>,
    important: &BTreeSet<String>,
) {
    strip_stack_child_reset_block(css, group_id);
    let mut decls = Vec::new();
    for (prop, val) in resets {
        let Some(val) = val else {
            continue;
        };
        if important.contains(prop) {
            decls.push(format!("{prop}: {val} !important;"));
        } else {
            decls.push(format!("{prop}: {val};"));
        }
    }
    if decls.is_empty() {
        return;
    }
    if !css.is_empty() && !css.ends_with('\n') {
        css.push('\n');
    }
    let sel = if important.is_empty() {
        format!(r#"[data-d="{child_id}"]"#)
    } else {
        format!(
            r#"[data-d="{child_id}"]{}"#,
            crate::css_ast::HIGH_SPECIFICITY_SELECTOR_SUFFIX
        )
    };
    css.push_str(&format!(
        "/* desegnos-stack-child-reset:{group_id} */\n{sel} {{ {} }}\n/* end desegnos-stack-child-reset:{group_id} */\n",
        decls.join(" ")
    ));
}

fn strip_stack_child_reset_block(css: &mut String, group_id: Uuid) -> bool {
    let start_marker = format!("/* desegnos-stack-child-reset:{group_id} */");
    let end_marker = format!("/* end desegnos-stack-child-reset:{group_id} */");
    let Some(start) = css.find(&start_marker) else {
        return false;
    };
    let Some(end_rel) = css[start..].find(&end_marker) else {
        return false;
    };
    let mut end = start + end_rel + end_marker.len();
    if css[end..].starts_with('\n') {
        end += 1;
    }
    let start = if start > 0 && css.as_bytes()[start - 1] == b'\n' && end == css.len() {
        start - 1
    } else {
        start
    };
    css.replace_range(start..end, "");
    true
}

fn parse_transform_functions(raw: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'(' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name = raw[name_start..i].trim().to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            i += 1;
            continue;
        }
        let mut depth = 1usize;
        let arg_start = i + 1;
        i += 1;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'(' {
                depth += 1;
            } else if bytes[i] == b')' {
                depth -= 1;
            }
            i += 1;
        }
        if depth != 0 {
            break;
        }
        let args = raw[arg_start..i - 1].trim().to_owned();
        let full = raw[name_start..i].trim().to_owned();
        if !name.is_empty() {
            out.push((name, args, full));
        }
    }
    out
}

fn rewrite_rest_transform_rotation(
    raw_transform: &str,
    resolved_transform: &str,
    target_deg: f64,
    keep_in_transform: bool,
) -> Result<Option<String>> {
    let resolved = crate::css_ast::strip_css_important(resolved_transform).trim();
    if resolved.is_empty() || resolved.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let raw = crate::css_ast::strip_css_important(raw_transform).trim();
    let source = if raw.to_ascii_lowercase().starts_with("var(") && parse_transform_functions(raw).len() == 1 {
        resolved
    } else {
        raw
    };
    let funcs = parse_transform_functions(source);
    if funcs.is_empty() {
        return Ok(None);
    }
    let has_rot_fn = funcs
        .iter()
        .any(|(name, _, _)| matches!(name.as_str(), "rotate" | "rotatez"));
    if has_rot_fn {
        let mut out = Vec::new();
        let mut replaced = false;
        for (name, _, full) in funcs {
            if matches!(name.as_str(), "rotate" | "rotatez") {
                if !replaced {
                    replaced = true;
                    if target_deg.abs() > 1e-6 {
                        out.push(format!("rotate({target_deg}deg)"));
                    }
                }
            } else {
                out.push(full);
            }
        }
        return Ok(Some(if out.is_empty() {
            "none".into()
        } else {
            out.join(" ")
        }));
    }
    if funcs.iter().any(|(name, _, _)| {
        matches!(
            name.as_str(),
            "rotate3d" | "rotatex" | "rotatey" | "matrix3d" | "perspective"
        )
    }) {
        return Err(Error(
            "This layer uses a 3D CSS transform. Edit its rotation in Code.".into(),
        ));
    }
    if let Some((_, args, _)) = funcs.iter().find(|(name, _, _)| name == "matrix") {
        let nums: Vec<f64> = args
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .collect();
        if nums.len() == 6 && nums.iter().all(|v| v.is_finite()) {
            let [a, b, c, d, tx, ty] = [nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]];
            if (a * c + b * d).abs() > 1e-3 {
                return Err(Error(
                    "This layer uses a skewed CSS matrix transform. Edit its rotation in Code."
                        .into(),
                ));
            }
            let sx = a.hypot(b);
            let det = a * d - b * c;
            let sy = if sx > 1e-6 { det / sx } else { d.hypot(c) };
            let mut parts = Vec::new();
            if tx.abs() > 1e-4 || ty.abs() > 1e-4 {
                parts.push(format!("translate({tx}px, {ty}px)"));
            }
            if target_deg.abs() > 1e-6 {
                parts.push(format!("rotate({target_deg}deg)"));
            }
            if (sx - 1.0).abs() > 1e-4 || (sy - 1.0).abs() > 1e-4 {
                parts.push(format!("scale({sx}, {sy})"));
            }
            return Ok(Some(if parts.is_empty() {
                "none".into()
            } else {
                parts.join(" ")
            }));
        }
    }
    if keep_in_transform {
        let mut out: Vec<String> = funcs.into_iter().map(|(_, _, full)| full).collect();
        if target_deg.abs() > 1e-6 {
            out.push(format!("rotate({target_deg}deg)"));
        }
        return Ok(Some(if out.is_empty() {
            "none".into()
        } else {
            out.join(" ")
        }));
    }
    Ok(None)
}

fn parse_css_tx_len(tok: &str, basis_px: f64) -> Option<f64> {
    let t = tok.trim();
    if t == "0" {
        return Some(0.0);
    }
    if let Some(p) = t.strip_suffix("px") {
        return p.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    }
    if let Some(p) = t.strip_suffix('%') {
        return p
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * basis_px / 100.0);
    }
    if let Some(p) = t.strip_suffix("rem").or_else(|| t.strip_suffix("em")) {
        return p
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * 16.0);
    }
    None
}

fn parse_own_resting_translation(
    translate_prop: Option<&str>,
    transform_prop: Option<&str>,
    width_px: f64,
    height_px: f64,
) -> (f64, f64) {
    let mut tx = 0.0_f64;
    let mut ty = 0.0_f64;
    if let Some(raw) = translate_prop {
        let clean = crate::css_ast::strip_css_important(raw).trim();
        if !clean.is_empty() && !clean.eq_ignore_ascii_case("none") {
            let parts: Vec<&str> = clean.split_whitespace().collect();
            if let Some(x) = parts.first().and_then(|t| parse_css_tx_len(t, width_px)) {
                tx += x;
            }
            if let Some(y) = parts.get(1).and_then(|t| parse_css_tx_len(t, height_px)) {
                ty += y;
            }
        }
    }
    if let Some(raw) = transform_prop {
        let clean = crate::css_ast::strip_css_important(raw).trim();
        if !clean.is_empty() && !clean.eq_ignore_ascii_case("none") {
            for (name, args, _) in parse_transform_functions(clean) {
                match name.as_str() {
                    "translate" | "translate3d" => {
                        let parts: Vec<&str> = args.split(',').collect();
                        if let Some(x) = parts.first().and_then(|t| parse_css_tx_len(t, width_px)) {
                            tx += x;
                        }
                        if let Some(y) = parts.get(1).and_then(|t| parse_css_tx_len(t, height_px)) {
                            ty += y;
                        }
                    }
                    "translatex" => {
                        if let Some(x) = parse_css_tx_len(&args, width_px) {
                            tx += x;
                        }
                    }
                    "translatey" => {
                        if let Some(y) = parse_css_tx_len(&args, height_px) {
                            ty += y;
                        }
                    }
                    "matrix" => {
                        let nums: Vec<f64> = args
                            .split(',')
                            .filter_map(|s| s.trim().parse::<f64>().ok())
                            .collect();
                        if nums.len() == 6 && nums.iter().all(|v| v.is_finite()) {
                            tx += nums[4];
                            ty += nums[5];
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (tx, ty)
}

fn set_document_structure_rect(code: &mut crate::PageCode, id: Uuid, rect: Rect, flow: bool) {
    if flow {
        code.css = crate::authored_geometry::restore_stack_placement(&code.css, id, None);
    }
    let position = if flow { "static" } else { "absolute" };
    let coordinate = |value| if flow { "auto".to_owned() } else { format!("{value}px") };
    crate::page_code::patch_inspector_css(&mut code.css, id, BTreeMap::from([
        ("position".into(), Some(position.into())),
        ("box-sizing".into(), Some("border-box".into())),
        ("left".into(), Some(coordinate(rect.x))),
        ("top".into(), Some(coordinate(rect.y))),
        ("right".into(), Some("auto".into())),
        ("bottom".into(), Some("auto".into())),
        ("width".into(), Some(format!("{}px", rect.width))),
        ("height".into(), Some(format!("{}px", rect.height))),
        ("margin".into(), Some("0".into())),
        ("flex-shrink".into(), Some("0".into())),
    ]));
}

type CssDeclarations = BTreeMap<String, String>;

const AUTHORED_CASCADE_STATES: [&str; 6] = [
    "hover", "focus", "focus-visible", "active", "disabled", "checked",
];

fn authored_state_name(state: crate::css_ast::InteractionState) -> &'static str {
    use crate::css_ast::InteractionState::*;
    match state {
        Hover => "hover",
        Focus => "focus",
        FocusVisible => "focus-visible",
        Active => "active",
        Disabled => "disabled",
        Checked => "checked",
    }
}

fn ensure_untagged_selector_matches(
    source: &crate::SharedPageCode,
    before: &dom_query::Document,
    after_html: &str,
) -> Result<()> {
    let rules = source.combined_css_ast();
    let selectors: BTreeSet<_> = rules.rules.iter().flat_map(|rule| &rule.selectors)
        .map(|arm| arm.base_selector.as_str())
        .filter(|selector| {
            selector.bytes().any(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'+' | b'~'))
                || [":nth-",":has(",":first-",":last-",":only-",":empty"].iter()
                    .any(|pattern| selector.contains(pattern))
        }).collect();
    if selectors.is_empty() { return Ok(()); }
    let after = dom_query::Document::from(after_html);
    let fingerprint = |node: &dom_query::Node<'_>| {
        let mut attributes = node.attrs().iter().map(|attribute| (
            attribute.name.local.to_string(), attribute.value.to_string(),
        )).collect::<Vec<_>>();
        attributes.sort_unstable();
        (node.node_name().map(|name| name.to_string()), attributes)
    };
    for selector in selectors {
        let old = before.try_select(selector);
        let updated = after.try_select(selector);
        let matches = |nodes: &[dom_query::Node<'_>]| {
            let mut untagged = nodes.iter().filter(|node|
                !node.has_attr("data-d") && !node.has_attr("data-desegnos-id"))
                .map(fingerprint).collect::<Vec<_>>();
            untagged.sort_unstable();
            untagged
        };
        ensure(matches(old.as_ref().map_or(&[], |selection| selection.nodes()))
            == matches(updated.as_ref().map_or(&[], |selection| selection.nodes())),
            "This edit would change a selector match for untagged authored content. Edit the grouping in Code to keep the intended styling.")?;
    }
    Ok(())
}

struct AuthoredCascadeSnapshot {
    width: f64,
    base: BTreeMap<Uuid, CssDeclarations>,
    base_priorities: BTreeMap<Uuid, BTreeMap<String, crate::authored_geometry::CascadePriority>>,
    states: crate::authored_geometry::RankedLayerStates,
}

impl AuthoredCascadeSnapshot {
    fn capture(code: &crate::SharedPageCode, width: f64, ids: BTreeSet<Uuid>) -> Self {
        if ids.is_empty() {
            return Self {
                width, base: BTreeMap::new(), base_priorities: BTreeMap::new(),
                states: BTreeMap::new(),
            };
        }
        let (mut base, mut base_priorities) = crate::authored_geometry::layer_base_declarations_and_priorities(
            code, width,
        );
        base.retain(|id, _| ids.contains(id));
        base_priorities.retain(|id, _| ids.contains(id));
        for &id in &ids {
            base.entry(id).or_default();
        }
        let states = crate::authored_geometry::ranked_layer_states_for_width(code, &ids, width);
        Self { width, base, base_priorities, states }
    }

    fn partition(self, moved: &BTreeSet<Uuid>) -> (Self, Self) {
        let (moved_base, still_base) = self.base.into_iter().partition(|(id, _)| moved.contains(id));
        let (moved_ranks, still_ranks) = self.base_priorities.into_iter().partition(|(id, _)| moved.contains(id));
        let (moved_states, still_states) = self.states.into_iter().partition(|((id, _), _)| moved.contains(id));
        (
            Self { width: self.width, base: moved_base, base_priorities: moved_ranks, states: moved_states },
            Self { width: self.width, base: still_base, base_priorities: still_ranks, states: still_states },
        )
    }

    fn gains_unrepresented_styles(&self, code: &crate::PageCode) -> bool {
        let after = crate::authored_geometry::declarations_by_id_for_width(
            &code.html, &code.css, self.width,
        );
        let gained = |before: Option<&CssDeclarations>, after: &CssDeclarations| {
            after.keys().any(|property| before.is_none_or(|before| !before.contains_key(property)))
        };
        let ids = self.base.keys().copied().collect();
        let after_states = crate::authored_geometry::read_layer_states_for_width(
            &code.html, &code.css, &ids, self.width,
        );
        self.base.iter().any(|(id, base)| {
            after.get(id).is_some_and(|after| gained(Some(base), after))
        }) || after_states.iter().any(|(key, after)| {
            let before = self.states.get(key);
            after.keys().any(|property| before.is_none_or(|before| !before.contains_key(property)))
        })
    }

    fn preserve_after_reparent(self, code: &mut crate::PageCode) {
        let after_base = crate::authored_geometry::declarations_by_id_for_width(
            &code.html, &code.css, self.width,
        );
        fn changed(
            before: CssDeclarations, after: Option<&CssDeclarations>,
        ) -> impl Iterator<Item = (String, String)> + '_ {
            before.into_iter().filter(move |(prop, val)| {
                after.and_then(|map| map.get(prop)) != Some(val)
            })
        }
        let ids = self.base.keys().copied().collect();
        let after_states = crate::authored_geometry::read_layer_states_for_width(
            &code.html, &code.css, &ids, self.width,
        );
        let mut forced_base = BTreeMap::new();
        for (id, declarations) in self.base {
            let changes: BTreeMap<_, _> = changed(declarations, after_base.get(&id))
                .map(|(prop, value)| {
                    (prop, Some(crate::css_ast::strip_css_important(&value).trim().to_owned()))
                })
                .collect();
            if !changes.is_empty() {
                forced_base.insert(id, changes.keys().cloned().collect::<Vec<_>>());
            }
            crate::page_code::patch_inspector_css(&mut code.css, id, changes);
        }
        for ((id, state), declarations) in self.states {
            let mut regular = BTreeMap::new();
            let mut escalated = BTreeMap::new();
            for (property, (state_rank, value)) in declarations {
                let overlaps = |base: &str| {
                    base == property
                        || base.strip_prefix(&property).is_some_and(|suffix| suffix.starts_with('-'))
                        || property.strip_prefix(base).is_some_and(|suffix| suffix.starts_with('-'))
                };
                let forced = forced_base.get(&id).is_some_and(|properties| properties.iter().any(|prop| overlaps(prop)));
                let visible_before = self.base_priorities.get(&id).is_none_or(|priorities| {
                    priorities.iter().all(|(base, rank)| !overlaps(base) || state_rank >= *rank)
                });
                if forced && visible_before {
                    escalated.insert(property, Some(format!("{value}!important")));
                } else if after_states.get(&(id, state)).and_then(|after| after.get(&property)) != Some(&value)
                {
                    regular.insert(property, Some(value));
                }
            }
            let state = authored_state_name(state);
            if !regular.is_empty() {
                code.css = crate::page_code::patch_managed_css(
                    &code.css, &format!("{id}:{state}"), None, &regular,
                );
            }
            if !escalated.is_empty() {
                code.css = crate::page_code::patch_managed_css(
                    &code.css, &format!("{id}:{state}{}", crate::css_ast::HIGH_SPECIFICITY_SELECTOR_SUFFIX),
                    None, &escalated,
                );
            }
        }
    }
}

fn rebase_authored_child_position(
    code: &mut crate::PageCode,
    child_id: Uuid,
    before_rect: Rect,
    after_rect: Rect,
    layout_width: f64,
) -> Result<()> {
    if let Some(updated_css) = crate::web_codegen::set_reparented_position(
        &code.html,
        &code.css,
        child_id,
        after_rect.x,
        after_rect.y,
    ) {
        code.css = updated_css;
    } else {
        crate::authored_geometry::place_for_width(
            code,
            child_id,
            before_rect,
            after_rect,
            layout_width,
        )?;
    }
    for (prop, target_val) in [("left", after_rect.x), ("top", after_rect.y)] {
        let resolved = crate::authored_geometry::resolve_element_css_property_for_width(
            &code.html,
            &code.css,
            child_id,
            prop,
            layout_width,
        );
        if let Some(raw) = resolved.as_deref()
            && !raw.contains("--desegnos-unit")
            && let Some(px_str) = crate::css_ast::strip_css_important(raw).trim().strip_suffix("px")
            && let Ok(current_px) = px_str.trim().parse::<f64>()
            && (current_px - target_val).abs() > 0.5
        {
            let formatted = if target_val == 0.0 {
                "0px".to_owned()
            } else {
                format!("{target_val}px")
            };
            let (updated, _, _) = crate::css_ast::apply_base_css_override(
                &code.html,
                &code.css,
                child_id,
                prop,
                layout_width,
                &formatted,
            );
            code.css = updated;
        }
    }
    Ok(())
}

fn inspector_changes(old: BTreeMap<String, String>, new: BTreeMap<String, String>) -> BTreeMap<String, Option<String>> {
    old.keys().chain(new.keys()).filter(|name| old.get(*name) != new.get(*name))
        .map(|name| (name.clone(), new.get(name).cloned())).collect()
}

fn inspector_style_diff(before: &Element, after: &Element) -> BTreeMap<String, Option<String>> {
    let raw = inspector_changes(
        crate::web_codegen::sidebar_style(before),
        crate::web_codegen::sidebar_style(after),
    );
    let bs = &before.style;
    let as_ = &after.style;
    let mut allowed: BTreeSet<&'static str> = BTreeSet::new();

    let fill_changed = bs.fill != as_.fill || bs.references.fill != as_.references.fill;
    let text_color_changed = bs.text_style.color != as_.text_style.color
        || bs.references.text_colour != as_.references.text_colour;
    if fill_changed {
        allowed.extend(["background-color", "background-image"]);
    }
    if text_color_changed {
        allowed.extend([
            "color",
            "-webkit-text-fill-color",
            "background-clip",
            "-webkit-background-clip",
        ]);
    }
    if bs.references.text != as_.references.text {
        allowed.extend([
            "font-family",
            "font-size",
            "font-weight",
            "font-style",
            "line-height",
            "letter-spacing",
        ]);
    }
    if bs.text_style.font_family != as_.text_style.font_family {
        allowed.insert("font-family");
    }
    if bs.text_style.size != as_.text_style.size {
        allowed.insert("font-size");
    }
    if bs.text_style.weight != as_.text_style.weight {
        allowed.insert("font-weight");
    }
    if bs.text_style.italic != as_.text_style.italic {
        allowed.insert("font-style");
    }
    if bs.text_style.line_height != as_.text_style.line_height {
        allowed.insert("line-height");
    }
    if bs.text_style.letter_spacing != as_.text_style.letter_spacing {
        allowed.insert("letter-spacing");
    }
    if bs.text_style.align != as_.text_style.align {
        allowed.insert("text-align");
    }
    if bs.text_style.decoration != as_.text_style.decoration {
        allowed.insert("text-decoration");
    }
    if bs.opacity != as_.opacity {
        allowed.insert("opacity");
    }
    if bs.blend_mode != as_.blend_mode {
        allowed.insert("mix-blend-mode");
    }
    if bs.overflow != as_.overflow {
        allowed.insert("overflow");
    }
    if bs.radius != as_.radius || bs.corner_radii != as_.corner_radii {
        allowed.insert("border-radius");
    }
    if bs.stroke != as_.stroke || bs.references.stroke != as_.references.stroke {
        allowed.extend([
            "border",
            "border-top",
            "border-right",
            "border-bottom",
            "border-left",
            "border-color",
        ]);
    }
    if bs.shadow != as_.shadow || bs.shadows != as_.shadows {
        allowed.insert("box-shadow");
    }
    if bs.layer_blur != as_.layer_blur
        || bs.color_filter != as_.color_filter
        || bs.references.tint != as_.references.tint
    {
        allowed.insert("filter");
    }
    if bs.backdrop_blur != as_.backdrop_blur {
        allowed.extend(["backdrop-filter", "-webkit-backdrop-filter"]);
    }
    if bs.padding != as_.padding {
        allowed.extend([
            "padding",
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
        ]);
    }
    if bs.sizing.min_width != as_.sizing.min_width {
        allowed.insert("min-width");
    }
    if bs.sizing.min_height != as_.sizing.min_height {
        allowed.insert("min-height");
    }
    if bs.sizing.max_width != as_.sizing.max_width {
        allowed.insert("max-width");
    }
    if bs.sizing.max_height != as_.sizing.max_height {
        allowed.insert("max-height");
    }
    if before.layout != after.layout
        || bs.sizing.width != as_.sizing.width
        || bs.sizing.height != as_.sizing.height
    {
        allowed.extend([
            "display",
            "gap",
            "flex-direction",
            "align-items",
            "justify-content",
            "flex-wrap",
            "grid-template-columns",
            "padding",
        ]);
    }
    if before.visible != after.visible {
        allowed.extend(["visibility", "display", "--desegnos-initial-display"]);
    }

    let mut out: BTreeMap<String, Option<String>> = raw
        .iter()
        .filter(|(k, _)| allowed.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    if fill_changed {
        let before_grad = bs.fill.as_deref().is_some_and(|f| {
            crate::elements::CssGradient::parse(f).is_some()
                && !crate::elements::is_css_dot_pattern(f)
        });
        let after_grad_val = as_
            .fill
            .as_deref()
            .filter(|f| {
                as_.references.fill.is_none()
                    && crate::elements::CssGradient::parse(f).is_some()
                    && !crate::elements::is_css_dot_pattern(f)
            })
            .map(str::to_owned)
            .or_else(|| {
                raw.get("background")
                    .and_then(Option::as_ref)
                    .filter(|v| crate::elements::CssGradient::parse(v).is_some())
                    .cloned()
            });
        if let Some(grad) = after_grad_val {
            out.insert("background-image".into(), Some(grad));
            out.insert("background-color".into(), Some("transparent".into()));
        } else if before_grad {
            out.insert("background-image".into(), Some("none".into()));
            if as_.fill.is_none() && as_.references.fill.is_none() {
                out.insert("background-color".into(), None);
            }
        }
    }
    out
}

struct AuthoredContent {
    editor_kind: Option<String>,
    text: Option<String>,
    address: Option<Option<String>>,
    image_src: Option<Option<String>>,
    input_type: Option<InputType>,
    select: Option<(Vec<String>, String)>,
}

pub(crate) fn project_editor_locks(layout: &mut crate::PageSize) -> Result<()> {
    let Some(code) = layout.code().filter(|code| code.html.contains("data-d-locked"))
    else {
        return Ok(());
    };
    let index = code.layer_index()?;
    fn sync(es: &mut [Element], index: &crate::LayerIndex) {
        for e in es {
            if let Some(locked) = index.get(e.id).and_then(|entry| entry.editor_locked) {
                e.locked = locked;
            }
            sync(&mut e.children, index);
        }
    }
    if let Some(roots)=layout.legacy_model_mut() {
        sync(roots,&index);
    }
    Ok(())
}

impl AuthoredContent {
    fn for_patch(element: &Element, patch: &ElementPatch, image_path: Option<String>) -> Self {
        let mut text = patch.text.as_ref().filter(|value| *value != &element.text).cloned();
        let select = match &element.kind {
            ElementKind::Select { options } if patch.options.as_ref().is_some_and(|value| value != options) || text.is_some() => {
                Some((patch.options.as_ref().unwrap_or(options).clone(), text.take().unwrap_or_else(|| element.text.clone())))
            }
            _ => None,
        };
        Self {
            editor_kind: None,
            text,
            address: patch.url.as_ref().filter(|value| *value != &element.url).cloned(),
            image_src: patch.image.is_some_and(|value| value != element.image).then_some(image_path),
            input_type: patch.input_type.filter(|value| match &element.kind {
                ElementKind::Input { input_type } => value != input_type,
                _ => true,
            }),
            select,
        }
    }

    fn with_document_role(mut self, code: &crate::SharedPageCode, id: Uuid) -> Self {
        self.editor_kind = code.private_layer_metadata().get(&id).and_then(|props| props.kind.clone());
        self
    }

    fn changed(&self) -> bool {
        self.text.is_some() || self.address.is_some() || self.image_src.is_some()
            || self.input_type.is_some() || self.select.is_some()
    }

    fn apply(&self, code: &mut crate::PageCode, id: Uuid) -> Result<()> {
        if !self.changed() {
            return Ok(());
        }
        crate::code_index::sync_authored_content(code, id, crate::code_index::AuthoredContentEdit {
            editor_kind: self.editor_kind.as_deref(),
            text: self.text.as_deref(),
            address: self.address.as_ref().map(|value| value.as_deref()),
            image_src: self.image_src.as_ref().map(|value| value.as_deref()),
            input_type: self.input_type,
            select: self.select.as_ref().map(|(options, value)| (options.as_slice(), value.as_str())),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementPatch {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_before: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_style_containers: Option<crate::BrowserLayerContainers>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<ElementStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub image: Option<Option<Uuid>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub url: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<ElementLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio_locked: Option<bool>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub name: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub linked_name: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_type: Option<InputType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<crate::elements::VectorPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture_data_uri: Option<String>,
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub image_source: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_id: Option<Uuid>,
}

impl ElementPatch {
    pub(crate) fn apply(self, element: &mut Element) -> Result<()> {
        if let Some(rect) = self.rect {
            validate_element_rect(&rect)?;
            element.rect = rect;
        }
        if let Some(rotation) = self.rotation {
            ensure(
                rotation.is_finite() && rotation.abs() <= 360_000.0,
                "An element rotation must be finite.",
            )?;
            element.rotation = rotation;
        }
        if let Some(style) = self.style {
            style.validate_changed(&element.style)?;
            element.style = style;
        }
        if let Some(text) = self.text {
            ensure(
                text.chars().count() <= MAX_PROMPT_CHARS && !text.contains('\0'),
                "Element text is limited to 16,384 characters.",
            )?;
            element.text = text;
        }
        if let Some(image) = self.image {
            ensure(
                matches!(element.kind, ElementKind::Image | ElementKind::Box),
                "Only an image element uses a picture.",
            )?;
            element.image = image;
        }
        if let Some(url) = self.url {
            if let Some(url) = &url {
                validate_element_url(url)?;
            }
            element.url = url;
        }
        if let Some(layout) = self.layout {
            ensure(
                element.kind.holds_children(),
                "Only a box lays out its children.",
            )?;
            layout.validate()?;
            element.layout = layout;
        }
        if let Some(visible) = self.visible {
            element.visible = visible;
        }
        if let Some(locked) = self.locked {
            element.locked = locked;
        }
        if let Some(aspect_ratio_locked) = self.aspect_ratio_locked {
            element.meta.aspect_ratio_locked = aspect_ratio_locked;
        }
        if let Some(name) = self.name {
            if let Some(name) = &name {
                validate_text(name, "Layer name", MAX_ELEMENT_NAME_CHARS, false)?;
            }
            element.name = name;
        }
        if let Some(image_source) = self.image_source {
            element.meta.image_source = image_source;
        }
        ensure(
            self.linked_name.is_none(),
            "Only a linked layer names its linked element.",
        )?;
        if let Some(input_type) = self.input_type {
            match &mut element.kind {
                ElementKind::Input { input_type: value } => *value = input_type,
                _ => return Err(Error("Only an input has an input type.".into())),
            }
        }
        if let Some(options) = self.options {
            match &mut element.kind {
                ElementKind::Select { options: value } => *value = options,
                _ => return Err(Error("Only a select has options.".into())),
            }
        }
        if let Some(language) = self.language {
            match &mut element.kind {
                ElementKind::Code {
                    language: value, ..
                } => {
                    validate_text(&language, "Code language", 40, false)?;
                    *value = language;
                }
                _ => return Err(Error("Only a code block has a language.".into())),
            }
        }
        if let Some(source) = self.source {
            match &mut element.kind {
                ElementKind::Code { source: value, .. } => {
                    ensure(
                        source.chars().count() <= MAX_ELEMENT_CODE_CHARS && !source.contains('\0'),
                        "A code block is limited to 200,000 characters.",
                    )?;
                    *value = source;
                }
                _ => return Err(Error("Only a code block has source.".into())),
            }
        }
        if let Some(path) = self.path {
            path.validate()?;
            match &mut element.kind {
                ElementKind::Path { path: value } => *value = path,
                ElementKind::Line => {
                    element.kind = ElementKind::Path { path };
                }
                _ => return Err(Error("Only a vector shape has a path.".into())),
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementMove {
    pub id: Uuid,
    pub to_page_id: Uuid,
    pub to_parent_id: Option<Uuid>,
    pub index: usize,
    pub rect: Rect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_id: Option<Uuid>,
}

fn double_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn union_rect(first: &Rect, second: &Rect) -> Rect {
    let x = first.x.min(second.x);
    let y = first.y.min(second.y);
    Rect {
        x,
        y,
        width: (first.x + first.width).max(second.x + second.width) - x,
        height: (first.y + first.height).max(second.y + second.height) - y,
    }
}

pub(crate) fn used_default_names(project: &Project) -> BTreeMap<String, u32> {
    fn record(name: &str, used: &mut BTreeMap<String, u32>) {
        let name = name.trim();
        let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            let (base, number) = name.split_at(name.len() - digits);
            if let Some(base) = base.strip_suffix(' ')
                && let Ok(number) = number.parse::<u32>()
                && number <= u32::MAX - crate::limits::MAX_ELEMENTS as u32
            {
                used.entry(base.to_string())
                    .and_modify(|seen| *seen = (*seen).max(number))
                    .or_insert(number);
            }
        }
    }
    fn walk(elements: &[Element], used: &mut BTreeMap<String, u32>) {
        for element in elements {
            if let Some(name) = &element.name {
                record(name, used);
            }
            walk(&element.children, used);
        }
    }
    let mut used = BTreeMap::new();
    for page in &project.pages {
        for size in &page.sizes {
            if let Some(code) = size.document_source() {
                if let Ok(index) = code.layer_index() {
                    for &id in index.document_order() {
                        if let Some(name) = index.get(id).and_then(|layer| layer.name.as_deref()) {
                            record(name, &mut used);
                        }
                    }
                }
            } else {
                walk(&size.elements(), &mut used);
            }
        }
    }
    for definition in project.linked.values() {
        walk(&definition.master.children, &mut used);
    }
    used
}

pub(crate) fn assign_default_names(elements: &mut [Element], used: &mut BTreeMap<String, u32>) {
    for element in elements {
        if element
            .name
            .as_deref()
            .is_none_or(|name| name.trim().is_empty())
        {
            let base = default_layer_name_base(&element.kind);
            let next = used.get(base).copied().unwrap_or(0) + 1;
            used.insert(base.to_string(), next);
            element.name = Some(format!("{base} {next}"));
        }
        assign_default_names(&mut element.children, used);
    }
}

fn next_default_name(project: &Project, kind: &ElementKind) -> String {
    let used = used_default_names(project);
    let base = default_layer_name_base(kind);
    let next = used.get(base).copied().unwrap_or(0) + 1;
    format!("{base} {next}")
}

pub fn empty_element(kind: ElementKind, rect: Rect) -> Element {
    let is_open_path = matches!(&kind, ElementKind::Path { path } if !path.closed);
    let fill = match &kind {
        ElementKind::Box | ElementKind::Ellipse => Some("#d9d9d9".to_owned()),
        ElementKind::Path { path } if path.closed => Some("#d9d9d9".to_owned()),
        _ => None,
    };
    let stroke = if is_open_path {
        ElementStroke {
            color: Some("#111111".to_owned()),
            width: 2.0,
            style: Default::default(),
            sides: Default::default(),
        }
    } else {
        ElementStroke {
            color: None,
            width: 0.0,
            style: Default::default(),
            sides: Default::default(),
        }
    };
    Element {
        id: Uuid::new_v4(),
        kind,
        name: None,
        link: None,
        rect,
        rotation: 0.0,
        visible: true,
        locked: false,
        style: ElementStyle {
            artwork_transform: None,
            flip_x: false,
            flip_y: false,
            sizing: ElementSizing::default(),
            padding: None,
            references: StyleReferences::default(),
            fill,
            stroke,
            radius: 0.0,
            corner_radii: None,
            opacity: 1.0,
            color_filter: None,
            shadow: ElementShadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: 0.0,
                inset: false,
                color: None,
                color_style: None,
            },
            shadows: Vec::new(),
            layer_blur: 0.0,
            backdrop_blur: 0.0,
            blend_mode: Default::default(),
            overflow: Default::default(),
            clip_path: None,
            text_style: ElementTextStyle::default(),
        },
        text: String::new(),
        image: None,
        url: None,
        layout: ElementLayout::Free,
        children: vec![],
        meta: ElementMeta::default(),
    }
}

fn group_element(rect: Rect, children: Vec<Element>) -> Element {
    Element {
        children,
        ..empty_element(ElementKind::Group, rect)
    }
}

fn path_to_element(elements: &[Element], id: Uuid) -> Option<Vec<usize>> {
    for (index, element) in elements.iter().enumerate() {
        if element.id == id {
            return Some(vec![index]);
        }
        if let Some(mut path) = path_to_element(&element.children, id) {
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

fn container_mut<'a>(elements: &'a mut Vec<Element>, path: &[usize]) -> &'a mut Vec<Element> {
    match path.split_first() {
        None => elements,
        Some((index, rest)) => container_mut(&mut elements[*index].children, rest),
    }
}

fn remove_selected(elements: &mut Vec<Element>, ids: &BTreeSet<Uuid>) {
    elements.retain(|element| !ids.contains(&element.id));
    for element in elements.iter_mut() {
        remove_selected(&mut element.children, ids);
    }
}

fn refit_auto_groups(elements: &mut [Element]) -> bool {
    let mut changed = false;
    for element in elements.iter_mut() {
        if refit_auto_groups(&mut element.children) {
            changed = true;
        }
        if element.kind != ElementKind::Group || element.children.is_empty() {
            continue;
        }
        let Some(union) = element.children.iter().fold(None::<Rect>, |acc, child| {
            Some(match acc {
                None => child.rect,
                Some(u) => union_rect(&u, &child.rect),
            })
        }) else {
            continue;
        };
        let dx = union.x;
        let dy = union.y;
        let nw = union.width.max(1.);
        let nh = union.height.max(1.);
        let old_w = element.rect.width;
        let old_h = element.rect.height;
        let local_dcx = dx + (nw - old_w) * 0.5;
        let local_dcy = dy + (nh - old_h) * 0.5;
        let (world_dcx, world_dcy) = if element.rotation.abs() >= 1e-4 {
            let (sin, cos) = element.rotation.to_radians().sin_cos();
            (
                local_dcx * cos - local_dcy * sin,
                local_dcx * sin + local_dcy * cos,
            )
        } else {
            (local_dcx, local_dcy)
        };
        let old_cx = element.rect.x + old_w * 0.5;
        let old_cy = element.rect.y + old_h * 0.5;
        let next = Rect {
            x: old_cx + world_dcx - nw * 0.5,
            y: old_cy + world_dcy - nh * 0.5,
            width: nw,
            height: nh,
        };
        if (next.x - element.rect.x).abs() > 1e-4
            || (next.y - element.rect.y).abs() > 1e-4
            || (next.width - element.rect.width).abs() > 1e-4
            || (next.height - element.rect.height).abs() > 1e-4
        {
            element.rect = next;
            if dx.abs() > 1e-4 || dy.abs() > 1e-4 {
                for child in &mut element.children {
                    child.rect.x -= dx;
                    child.rect.y -= dy;
                }
            }
            changed = true;
        }
    }
    changed
}

pub fn element_subtree(element: &Element) -> serde_json::Value {
    serde_json::json!({
        "id": element.id,
        "kind": element.kind,
        "name": element.name,
        "link": element.link,
        "rect": element.rect,
        "rotation": element.rotation,
        "visible": element.visible,
        "locked": element.locked,
        "style": element.style,
        "text": element.text,
        "image": element.image,
        "url": element.url,
        "layout": element.layout,
        "children": element.children.iter().map(element_subtree).collect::<Vec<_>>(),
    })
}

pub fn element_outline(elements: &[Element]) -> Vec<serde_json::Value> {
    fn walk(elements: &[Element], depth: usize) -> Vec<serde_json::Value> {
        let mut rows = Vec::new();
        for element in elements {
            rows.push(serde_json::json!({
                "id": element.id,
                "kind": element.kind.label(),
                "label": element.label(),
                "rect": element.rect,
                "depth": depth,
            }));
            if depth < 32 {
                rows.extend(walk(&element.children, depth + 1));
            }
        }
        rows
    }
    walk(elements, 0)
}

fn default_stack() -> ElementLayout {
    ElementLayout::Stack {
        direction: StackDirection::Column,
        gap: 0.0,
        padding: 0.0,
        align: StackAlign::Start,
        justify: StackJustify::Start,
        wrap: false,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthoredCopyItem {
    source_page: Uuid,
    source_size: Uuid,
    source_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    element: Option<Element>,
    #[serde(default)]
    subtree_ids: BTreeSet<Uuid>,
    #[serde(default)]
    class_names: BTreeSet<String>,
    #[serde(default)]
    owned_clips: BTreeMap<Uuid, crate::VectorPath>,
    markup: Option<String>,
    html_ids: Vec<String>,
    instance_css: Vec<String>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    rest_priority_values: BTreeMap<Uuid,BTreeMap<String,String>>,
    shared_css: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    inherited_vars: BTreeMap<String, String>,
    #[serde(default)]
    js_listeners: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dormant: Option<crate::DormantLayerSource>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    attached_dormant: crate::DormantLayers,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_layer_metadata: crate::PrivateLayerMetadata,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthoredCopyBundle {
    items: Vec<AuthoredCopyItem>,
    pictures: BTreeMap<Uuid, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    logical_groups: crate::LogicalGroups,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    group_parent_anchors:BTreeMap<Uuid,Uuid>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    group_parent_deltas:BTreeMap<Uuid,[f64;4]>,
}

fn group_clipboard_delta(bases:&BTreeMap<Uuid,[f64;4]>,id:Uuid,world:[f64;2])->Result<[f64;2]>{
    if bases.is_empty(){return Ok(world);}
    let &[a,b,c,d]=bases.get(&id).ok_or_else(||Error("Wait for the canvas to measure every group member before pasting.".into()))?;
    ensure([a,b,c,d].iter().all(|value|value.is_finite())&&(a*d-b*c).abs()>1e-9,
        "A group member has no usable browser geometry.")?;
    let result=[a*world[0]+c*world[1],b*world[0]+d*world[1]];
    ensure(result.iter().all(|value|value.is_finite()),"A group move needs valid browser geometry.")?;
    Ok(result)
}

fn copy_group_parent_anchors(html:&str,roots:&[Uuid])->Result<BTreeMap<Uuid,Uuid>> {
    let doc=dom_query::Document::from(html);
    let mut parents=Vec::with_capacity(roots.len());
    for &id in roots {
        let found=doc.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
        let [node]=found.nodes() else{return Err(Error("A copied group source container no longer exists.".into()));};
        parents.push((id,node.parent().map(|parent|parent.id)));
    }
    Ok(parents.iter().map(|(id,parent)|(*id,parents.iter().rev()
        .find(|(_,other)|other==parent).expect("own parent exists").0)).collect())
}

fn remove_or_install_clip_on_copy(
    code: &mut crate::PageCode, id: Uuid, path: Option<&crate::VectorPath>,
) -> Result<()> {
    let was_locked = crate::LayerIndex::parse(&code.html)?.get(id)
        .is_some_and(|layer| layer.editor_locked == Some(true));
    if was_locked {
        code.html = crate::code_index::with_editor_lock(&code.html, id, false)?;
    }
    *code = crate::set_document_clip(code, id, path)?;
    if was_locked {
        code.html = crate::code_index::with_editor_lock(&code.html, id, true)?;
    }
    Ok(())
}

fn shared_rule_has_live_class(
    captured: &str, code: &crate::PageCode, class_names: &BTreeSet<String>,
) -> bool {
    fn contains_rule(source: &str, class: &str) -> bool {
        crate::page_code::scan_blocks(source).iter().any(|rule| {
            let header = source[rule.header_start..rule.header_end].trim_start();
            if is_nesting_at_rule(header) {
                contains_rule(&source[rule.body_start..rule.body_end], class)
            } else {
                !header.starts_with('@') && css_selector_has_token(header, '.', class)
            }
        })
    }
    let inline = crate::code_index::find_inline_style_blocks(&code.html);
    class_names.iter().any(|class| {
        contains_rule(captured, class) && (contains_rule(&code.css, class)
            || inline.iter().any(|&(_, start, end, _)| contains_rule(&code.html[start..end], class)))
    })
}

fn collect_dom_hooks(
    node: dom_query::Node<'_>,
    ids: &mut BTreeSet<String>,
    classes: &mut BTreeSet<String>,
) {
    let mut visit = |n: dom_query::Node<'_>| {
        if let Some(id) = n.attr("id") {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                ids.insert(trimmed.to_owned());
            }
        }
        if let Some(class) = n.attr("class") {
            for token in class.split_whitespace() {
                if !token.is_empty() && !token.starts_with("desegnos-") {
                    classes.insert(token.to_owned());
                }
            }
        }
    };
    visit(node);
    for desc in node.descendants_it() {
        if desc.is_element() {
            visit(desc);
        }
    }
}

fn css_selector_has_token(selector: &str, prefix: char, token: &str) -> bool {
    let needle = format!("{prefix}{token}");
    let mut start = 0;
    while let Some(rel) = selector[start..].find(&needle) {
        let idx = start + rel;
        let after = selector[idx + needle.len()..].chars().next();
        if after.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
            return true;
        }
        start = idx + needle.len();
    }
    false
}

fn is_nesting_at_rule(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    for prefix in ["@media", "@layer", "@supports", "@container", "@scope"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.is_empty()
                || rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '(')
            {
                return true;
            }
        }
    }
    false
}

fn extract_scoped_css_for_copy(
    css: &str,
    subtree_ids: &BTreeSet<Uuid>,
    html_ids: &BTreeSet<String>,
    classes: &BTreeSet<String>,
    instance_out: &mut Vec<String>,
    shared_out: &mut Vec<String>,
) {
    let uuid_strings: Vec<String> = subtree_ids.iter().map(Uuid::to_string).collect();
    fn walk(
        css: &str,
        uuid_strings: &[String],
        html_ids: &BTreeSet<String>,
        classes: &BTreeSet<String>,
        instance_out: &mut Vec<String>,
        shared_out: &mut Vec<String>,
    ) {
        let placement = crate::authored_geometry::marked_document_placement_rules(css);
        for block in crate::page_code::scan_blocks(css) {
            let header = css[block.header_start..block.header_end].trim();
            if let Some((id, rule)) = placement.get(&block.header_start) {
                if uuid_strings.contains(&id.to_string()) {
                    instance_out.push(rule.trim().to_owned());
                }
                continue;
            }
            if header.is_empty() {
                continue;
            }
            if is_nesting_at_rule(header) {
                let is_self_copy_scope = header.to_ascii_lowercase().starts_with("@scope")
                    && uuid_strings.iter().any(|u| header.contains(u.as_str()));
                if is_self_copy_scope {
                    walk(
                        &css[block.body_start..block.body_end],
                        uuid_strings,
                        html_ids,
                        classes,
                        instance_out,
                        shared_out,
                    );
                    continue;
                }
                let mut sub_instance = Vec::new();
                let mut sub_shared = Vec::new();
                walk(
                    &css[block.body_start..block.body_end],
                    uuid_strings,
                    html_ids,
                    classes,
                    &mut sub_instance,
                    &mut sub_shared,
                );
                if !sub_instance.is_empty() {
                    instance_out.push(format!("{header} {{\n{}\n}}", sub_instance.join("\n")));
                }
                if !sub_shared.is_empty() {
                    shared_out.push(format!("{header} {{\n{}\n}}", sub_shared.join("\n")));
                }
                continue;
            }
            if header.starts_with('@') {
                continue;
            }
            let arms = split_top_level_selectors(header);
            let mut instance_arms = Vec::new();
            let mut shared_arms = Vec::new();
            for arm in arms {
                let arm_trimmed = arm.trim();
                if arm_trimmed.is_empty() || arm_trimmed.starts_with(":scope:is(") {
                    continue;
                }
                let has_uuid = uuid_strings.iter().any(|u| arm_trimmed.contains(u.as_str()));
                let has_html_id = html_ids
                    .iter()
                    .any(|id| css_selector_has_token(arm_trimmed, '#', id));
                let has_class = classes
                    .iter()
                    .any(|cls| css_selector_has_token(arm_trimmed, '.', cls));
                if has_uuid || has_html_id {
                    instance_arms.push(arm_trimmed);
                } else if has_class {
                    shared_arms.push(arm_trimmed);
                }
            }
            let body = &css[block.body_start..block.body_end];
            if !instance_arms.is_empty() {
                instance_out.push(format!("{} {{{body}}}", instance_arms.join(", ")));
            }
            if !shared_arms.is_empty() {
                shared_out.push(format!("{} {{{body}}}", shared_arms.join(", ")));
            }
        }
    }

    let before_instance = instance_out.len();
    let before_shared = shared_out.len();
    let mut remaining=std::borrow::Cow::Borrowed(css);
    if remaining.contains("/* desegnos-ignore-stack:") || remaining.contains("/* desegnos-negative-stack-gap:") {
        let (next,receipts)=crate::document_stack::take_stack_copy_receipts(&remaining,subtree_ids);
        instance_out.extend(receipts);remaining=std::borrow::Cow::Owned(next);
    }
    if remaining.contains("/* desegnos-aspect-ratio:"){
        let (next,receipts)=crate::document_ratio::take_ratio_copy_receipts(&remaining,subtree_ids);
        instance_out.extend(receipts);remaining=std::borrow::Cow::Owned(next);
    }
    if remaining.contains("/* desegnos-typography:"){
        let (next,receipts)=crate::document_typography::take_copy_receipts(&remaining,subtree_ids);
        instance_out.extend(receipts);remaining=std::borrow::Cow::Owned(next);
    }
    walk(
        &remaining,
        &uuid_strings,
        html_ids,
        classes,
        instance_out,
        shared_out,
    );

    let extracted: String = instance_out[before_instance..]
        .iter()
        .chain(shared_out[before_shared..].iter())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if !extracted.is_empty() {
        for block in crate::page_code::scan_blocks(css) {
            let header = css[block.header_start..block.header_end].trim();
            let rest = header
                .strip_prefix("@keyframes")
                .or_else(|| header.strip_prefix("@-webkit-keyframes"));
            if let Some(rest) = rest {
                let name = rest.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                if !name.is_empty() && extracted.contains(name) {
                    shared_out.push(css[block.header_start..block.block_end].trim().to_owned());
                }
            }
        }
    }
}

fn collect_all_html_ids(html: &str) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    let doc = dom_query::Document::from(html);
    for node in doc.select("[id]").nodes() {
        if let Some(id) = node.attr("id") {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                ids.insert(trimmed.to_owned());
            }
        }
    }
    ids
}

fn ensure_clipboard_stationary(
    before: &crate::SharedPageCode, after: &crate::PageCode, width: f64, ids: BTreeSet<Uuid>,
) -> Result<()> {
    ensure_untagged_selector_matches(before, &dom_query::Document::from(before.html.as_str()), &after.html)?;
    let old = before.cached_declarations_for_width(width);
    let fresh = crate::authored_geometry::declarations_by_id_for_width(&after.html, &after.css, width);
    ensure(ids.iter().all(|id| old.get(id) == fresh.get(id)),
        "Pasting or cutting this group would restyle existing artwork through an authored selector.")?;
    ensure(crate::authored_geometry::read_layer_states_for_width(&before.html, &before.css, &ids, width)
        == crate::authored_geometry::read_layer_states_for_width(&after.html, &after.css, &ids, width),
        "Pasting or cutting this group would change an existing interaction rule.")?;
    Ok(())
}

fn ensure_recovery_stationary(
    before: &crate::SharedPageCode, after: &crate::PageCode, width: f64, ids: BTreeSet<Uuid>,
) -> Result<()> {
    ensure_untagged_selector_matches(before, &dom_query::Document::from(before.html.as_str()), &after.html)?;
    let after = crate::SharedPageCode::new(after.clone());
    let old = crate::authored_geometry::direct_layer_declarations(before, width);
    let new = crate::authored_geometry::direct_layer_declarations(&after, width);
    ensure(ids.iter().all(|id| old.get(id) == new.get(id)),
        "Showing recovered artwork would change the styling of another layer.")?;
    ensure(crate::authored_geometry::read_layer_states_for_width(&before.html, &before.css, &ids, width)
        == crate::authored_geometry::read_layer_states_for_width(&after.html, &after.css, &ids, width),
        "Showing recovered artwork would change an existing interaction rule.")?;
    Ok(())
}

fn remap_recovered_clipboard_fragment(
    root: Uuid, source: crate::DormantLayerSource, parent: Option<Uuid>, preserve: bool,
    document_ids: &BTreeMap<Uuid, Uuid>, document_html_ids: &BTreeMap<String, String>,
    used_html_ids: &mut BTreeSet<String>,
) -> Result<(Uuid, crate::DormantLayerSource)> {
    let index = crate::LayerIndex::parse(&source.html)?;
    ensure(index.roots() == [root], "The recovered clipboard child has an invalid root.")?;
    let mut ids = document_ids.clone();
    for &id in index.document_order() {
        ensure(ids.insert(id, if preserve { id } else { Uuid::new_v4() }).is_none(),
            "The clipboard uses an ID in both live and recovered artwork.")?;
    }
    let new_root = ids[&root];
    let mut html_ids = document_html_ids.clone();
    for name in collect_all_html_ids(&source.html) {
        let mapped = if preserve { name.clone() }
            else { reserve_clipboard_html_id(used_html_ids, &name, new_root) };
        ensure(html_ids.insert(name, mapped).is_none(),
            "The recovered child shares an HTML ID with live clipboard artwork.")?;
    }
    let html = remap_copied_html(&source.html, &ids, &html_ids);
    let css = remap_copied_css(&source.css, &ids, &html_ids);
    let css = if preserve { css } else {
        let scoped = include_scope_root(&css);
        format!("@scope ([data-d=\"{new_root}\"]) {{\n{scoped}\n}}")
    };
    Ok((new_root, crate::DormantLayerSource { html, css, order: source.order, parent }))
}

fn reserve_clipboard_html_id(used: &mut BTreeSet<String>, existing: &str, root: Uuid) -> String {
    if used.insert(existing.to_owned()) {
        return existing.to_owned();
    }
    let suffix = root.simple().to_string();
    let prefix = format!("{existing}-{}", &suffix[..6]);
    if used.insert(prefix.clone()) {
        return prefix;
    }
    for n in 2usize.. {
        let candidate = format!("{prefix}-{n}");
        if used.insert(candidate.clone()) { return candidate; }
    }
    unreachable!("a finite set cannot use every HTML ID")
}

fn renew_copied_element_ids(element: &mut Element, uuid_map: &mut BTreeMap<Uuid, Uuid>) {
    let old = element.id;
    let new_id = Uuid::new_v4();
    element.id = new_id;
    element.link = None;
    uuid_map.insert(old, new_id);
    for child in &mut element.children {
        renew_copied_element_ids(child, uuid_map);
    }
}

fn remap_copied_html(
    markup: &str,
    uuid_map: &BTreeMap<Uuid, Uuid>,
    html_id_map: &BTreeMap<String, String>,
) -> String {
    let wrapped = format!(r#"<div id="__desegnos_copy_wrap__">{markup}</div>"#);
    let doc = dom_query::Document::from(wrapped.as_str());
    let wrap = doc.select("#__desegnos_copy_wrap__");
    if let Some(root) = wrap.nodes().first().copied() {
        let nodes: Vec<_> = root.descendants_it().collect();
        for node in nodes {
            if !node.is_element() {
                continue;
            }
            for attr in ["data-d", "data-desegnos-id"] {
                if let Some(val) = node.attr(attr)
                    && let Ok(old) = Uuid::parse_str(val.trim())
                    && let Some(new_id) = uuid_map.get(&old)
                {
                    node.set_attr(attr, &new_id.to_string());
                }
            }
            if let Some(id) = node.attr("id")
                && let Some(new_id) = html_id_map.get(id.trim())
            {
                node.set_attr("id", new_id);
            }
            if let Some(class) = node.attr("class") {
                let mut changed = false;
                let updated: Vec<String> = class
                    .split_whitespace()
                    .map(|tok| {
                        if let Some(rest) = tok.strip_prefix("d-")
                            && let Ok(old) = Uuid::parse_str(rest)
                            && let Some(new_id) = uuid_map.get(&old)
                        {
                            changed = true;
                            format!("d-{new_id}")
                        } else {
                            tok.to_owned()
                        }
                    })
                    .collect();
                if changed {
                    node.set_attr("class", &updated.join(" "));
                }
            }
            for attr in [
                "for",
                "aria-labelledby",
                "aria-describedby",
                "aria-controls",
                "aria-owns",
            ] {
                if let Some(val) = node.attr(attr) {
                    let mut changed = false;
                    let updated: Vec<String> = val
                        .split_whitespace()
                        .map(|tok| {
                            if let Some(new_id) = html_id_map.get(tok) {
                                changed = true;
                                new_id.clone()
                            } else {
                                tok.to_owned()
                            }
                        })
                        .collect();
                    if changed {
                        node.set_attr(attr, &updated.join(" "));
                    }
                }
            }
            node.update(|raw| {
                let Some(element) = raw.as_element_mut() else { return };
                for attr in &mut element.attrs {
                    let name = attr.name.local.as_ref();
                    if matches!(name, "href" | "usemap")
                        && let Some(id) = attr.value.strip_prefix('#')
                        && let Some(new) = html_id_map.get(id)
                    {
                        attr.value = format!("#{new}").as_str().into();
                    } else if matches!(name, "clip-path" | "mask" | "filter" | "fill" | "stroke"
                        | "marker" | "marker-start" | "marker-mid" | "marker-end" | "style")
                    {
                        let next = remap_css_fragment_urls(attr.value.as_ref(), html_id_map);
                        if next != attr.value.as_ref() {
                            attr.value = next.as_str().into();
                        }
                    }
                }
            });
        }
    }
    wrap.inner_html().to_string()
}

fn split_top_level_selectors(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut quote: Option<u8> = None;
    let bytes = header.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b'[' => bracket += 1,
                b']' => bracket = bracket.saturating_sub(1),
                b',' if paren == 0 && bracket == 0 => {
                    parts.push(&header[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    parts.push(&header[start..]);
    parts
}

fn replace_css_id_token(css: &str, old_id: &str, new_id: &str) -> String {
    let needle = format!("#{old_id}");
    let replacement = format!("#{new_id}");
    let mut out = String::with_capacity(css.len());
    let mut cursor = 0;
    while let Some(rel) = css[cursor..].find(&needle) {
        let idx = cursor + rel;
        let after = css[idx + needle.len()..].chars().next();
        if after.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_') {
            out.push_str(&css[cursor..idx]);
            out.push_str(&replacement);
            cursor = idx + needle.len();
        } else {
            out.push_str(&css[cursor..idx + needle.len()]);
            cursor = idx + needle.len();
        }
    }
    out.push_str(&css[cursor..]);
    out
}

fn remap_css_fragment_urls(css: &str, ids: &BTreeMap<String, String>) -> String {
    let bytes = css.as_bytes();
    let mut out = String::new();
    let mut cursor = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") {
            let Some(end) = css[i + 2..].find("*/") else { break };
            i += 4 + end;
            continue;
        }
        if matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                let b = bytes[i];
                i += 1;
                if b == quote { break; }
                if b == b'\\' && i < bytes.len() { i += 1; }
            }
            continue;
        }
        if !bytes[i..].get(..4).is_some_and(|word| word.eq_ignore_ascii_case(b"url("))
            || (i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || matches!(bytes[i - 1], b'-' | b'_')))
        {
            i += 1;
            continue;
        }
        let start = i + 4;
        let Some(end_off) = css[start..].find(')') else { break };
        let end = start + end_off;
        let raw = css[start..end].trim();
        let unquoted = raw.strip_prefix('"').and_then(|v| v.strip_suffix('"'))
            .or_else(|| raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(raw);
        if let Some(id) = unquoted.strip_prefix('#') && let Some(new) = ids.get(id) {
            let at = unquoted.as_ptr() as usize - css.as_ptr() as usize;
            out.push_str(&css[cursor..at]);
            out.push('#');
            out.push_str(new);
            cursor = at + unquoted.len();
        }
        i = end + 1;
    }
    out.push_str(&css[cursor..]);
    out
}

fn remap_copied_css(
    css: &str,
    uuid_map: &BTreeMap<Uuid, Uuid>,
    html_id_map: &BTreeMap<String, String>,
) -> String {
    if let Some(remapped)=crate::document_stack::remap_stack_copy_receipt(css,uuid_map) {
        return remapped;
    }
    if let Some(remapped)=crate::document_ratio::remap_ratio_copy_receipt(css,uuid_map){
        return remapped;
    }
    if let Some(remapped)=crate::document_typography::remap_copy_receipt(css,uuid_map){return remapped;}
    let mut out = String::with_capacity(css.len());
    let mut cursor = 0;
    let managed = crate::authored_geometry::marked_document_placement_rules(css);
    for block in crate::page_code::scan_blocks(css) {
        let source = &css[block.header_start..block.header_end];
        let mut header = source.to_owned();
        let trimmed_source = source.trim_start();
        if !trimmed_source.starts_with('@')
            || trimmed_source.to_ascii_lowercase().starts_with("@scope")
        {
            for (old, new_id) in uuid_map {
                header = header.replace(&old.to_string(), &new_id.to_string());
                header = header.replace(&old.simple().to_string(), &new_id.simple().to_string());
            }
            for (old_id, new_id) in html_id_map {
                header = replace_css_id_token(&header, old_id, new_id);
            }
        }
        let body = &css[block.body_start..block.body_end];
        let body = if is_nesting_at_rule(source.trim()) {
            remap_copied_css(body, uuid_map, html_id_map)
        } else {
            remap_css_fragment_urls(body, html_id_map)
        };
        let prefix = &css[cursor..block.header_start];
        if let Some((old, _)) = managed.get(&block.header_start)
            && let Some(new) = uuid_map.get(old)
        {
            out.push_str(&prefix.replacen(
                &format!("/* desegnos-position:{old} */"),
                &format!("/* desegnos-position:{new} */"),
                1,
            ));
        } else {
            out.push_str(prefix);
        }
        out.push_str(&header);
        out.push_str(&css[block.header_end..block.body_start]);
        out.push_str(&body);
        cursor = block.body_end;
    }
    out.push_str(&css[cursor..]);
    out
}

pub(crate) fn html_node_is_direct_child_of_page_root(html: &str, id: Uuid) -> bool {
    let doc = dom_query::Document::from(html);
    let page_root = doc
        .select("main.desegnos-page")
        .nodes()
        .first()
        .copied()
        .or_else(|| {
            let mains = doc.select("main");
            if mains.length() == 1
                && let Some(&m) = mains.nodes().first()
                && crate::layer_index::layer_hook(&m).ok().flatten().is_none()
            {
                Some(m)
            } else {
                None
            }
        })
        .or_else(|| doc.select("body").nodes().first().copied());
    let selector = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
    let matched = doc.select(&selector);
    let [node] = matched.nodes() else {
        return false;
    };
    match page_root {
        Some(root) => node.parent().is_some_and(|p| p.id == root.id),
        None => node
            .parent()
            .is_none_or(|p| !p.is_element() || matches!(p.node_name().as_deref(), Some("html" | "body"))),
    }
}

fn insert_at_end_of_page_root(html: &mut String, snippet: &str) {
    let doc = dom_query::Document::from(html.as_str());
    let has_page_main = !doc.select("main.desegnos-page").is_empty() || {
        let mains = doc.select("main");
        mains.length() == 1
            && mains
                .nodes()
                .first()
                .is_some_and(|m| crate::layer_index::layer_hook(m).ok().flatten().is_none())
    };
    let lower = html.to_ascii_lowercase();
    if has_page_main
        && let Some(at) = lower.rfind("</main>")
    {
        html.insert_str(at, snippet);
        return;
    }
    if let Some(body_close) = lower.rfind("</body>") {
        let mut insert_at = body_close;
        for marker in ["<svg data-desegnos-tint-defs", "<svg data-d-vector-clip"] {
            if let Some(pos) = lower[..insert_at].find(marker)
                && !lower[pos..insert_at].contains("data-d=")
                && !lower[pos..insert_at].contains("data-desegnos-id=")
            {
                insert_at = insert_at.min(pos);
            }
        }
        html.insert_str(insert_at, snippet);
        return;
    }
    if let Some(at) = lower.rfind("</html>") {
        html.insert_str(at, snippet);
        return;
    }
    html.push_str(snippet);
}

fn insert_root_document_html(
    html: &mut String,
    snippet: &str,
    siblings: &[Uuid],
    index: usize,
) -> Result<()> {
    if let Some(&sibling) = siblings.get(index) {
        if html_node_is_direct_child_of_page_root(html, sibling) {
            let slices = crate::focused_page_html(html, &[sibling]);
            let [slice] = slices.as_slice() else {
                return Err(Error("This sibling no longer exists.".into()));
            };
            let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
            html.insert_str(start, snippet);
            return Ok(());
        }
        if let Some(&direct_after) = siblings[index..]
            .iter()
            .find(|&&cand| html_node_is_direct_child_of_page_root(html, cand))
        {
            let slices = crate::focused_page_html(html, &[direct_after]);
            if let [slice] = slices.as_slice() {
                let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
                html.insert_str(start, snippet);
                return Ok(());
            }
        }
        insert_at_end_of_page_root(html, snippet);
        return Ok(());
    }
    if let Some(&last) = siblings.last()
        && html_node_is_direct_child_of_page_root(html, last)
    {
        insert_pasted_html_snippet(html, snippet, Some(last), None);
        return Ok(());
    }
    insert_at_end_of_page_root(html, snippet);
    Ok(())
}

fn insert_pasted_html_snippet(
    html: &mut String,
    snippet: &str,
    after_source_id: Option<Uuid>,
    target_parent_id: Option<Uuid>,
) {
    if let Some(source_id) = after_source_id {
        let focused = crate::code_index::focused_page_html(html, &[source_id]);
        if let Some(slice) = focused.first() {
            let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
            let insert_at = start + slice.element.len();
            html.insert_str(insert_at, snippet);
            return;
        }
    }
    if let Some(parent_id) = target_parent_id {
        let focused = crate::code_index::focused_page_html(html, &[parent_id]);
        if let Some(slice) = focused.first() {
            let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
            if let Some(close) = crate::code_index::find_element_closing_tag_from(
                html,
                &parent_id.to_string(),
                start,
            ) && close >= start + slice.opening_tag.len()
                && close < start + slice.element.len()
            {
                html.insert_str(close, snippet);
                return;
            }
        }
    }
    let lower = html.to_ascii_lowercase();
    for marker in ["</main>", "</body>", "</html>"] {
        if let Some(at) = lower.rfind(marker) {
            html.insert_str(at, snippet);
            return;
        }
    }
    html.push_str(snippet);
}

fn collect_var_references(text: &str, out: &mut Vec<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 6 < bytes.len() {
        if bytes[i..].len() >= 4 && bytes[i..i + 4].eq_ignore_ascii_case(b"var(") {
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j + 2 < bytes.len() && bytes[j] == b'-' && bytes[j + 1] == b'-' {
                let start = j;
                while j < bytes.len()
                    && !matches!(bytes[j], b',' | b')' | b' ' | b'\t' | b'\r' | b'\n')
                {
                    j += 1;
                }
                if j > start + 2 {
                    out.push(text[start..j].to_owned());
                }
            }
            i += 4;
        } else {
            i += 1;
        }
    }
}

fn css_declares_custom_property(text: &str, var_name: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = var_name.as_bytes();
    let mut offset = 0;
    while let Some(pos) = text[offset..].find(var_name) {
        let abs = offset + pos;
        let prev_ok = abs == 0
            || matches!(
                bytes[abs - 1],
                b'{' | b';' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''
            );
        let mut after = abs + needle.len();
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        if prev_ok && after < bytes.len() && bytes[after] == b':' {
            return true;
        }
        offset = abs + needle.len();
    }
    false
}

fn collect_inherited_vars_for_copy(
    code: &crate::SharedPageCode,
    width: f64,
    root_id: Uuid,
    markup: Option<&str>,
    instance_css: &[String],
    shared_css: &[String],
    rest_priority_values: &BTreeMap<Uuid, BTreeMap<String, String>>,
) -> BTreeMap<String, String> {
    let mut queue = Vec::new();
    for src in markup
        .into_iter()
        .chain(instance_css.iter().map(String::as_str))
        .chain(shared_css.iter().map(String::as_str))
        .chain(
            rest_priority_values
                .values()
                .flat_map(|props| props.values().map(String::as_str)),
        )
    {
        collect_var_references(src, &mut queue);
    }
    if queue.is_empty() {
        return BTreeMap::new();
    }
    let (_, _, all_vars) = crate::authored_geometry::layer_base_declarations_priorities_and_vars(code, width);
    let Some(root_vars) = all_vars.get(&root_id) else {
        return BTreeMap::new();
    };
    let mut seen = BTreeSet::new();
    let mut out = BTreeMap::new();
    while let Some(var_name) = queue.pop() {
        if !seen.insert(var_name.clone())
            || var_name.starts_with("--colour-")
            || var_name.starts_with("--desegnos-")
        {
            continue;
        }
        let declared_locally = markup
            .into_iter()
            .chain(instance_css.iter().map(String::as_str))
            .chain(shared_css.iter().map(String::as_str))
            .any(|src| css_declares_custom_property(src, &var_name));
        if declared_locally {
            continue;
        }
        if let Some(raw_val) = root_vars.get(&var_name) {
            let cleaned = crate::css_ast::strip_css_important(raw_val).trim();
            if !cleaned.is_empty() {
                collect_var_references(cleaned, &mut queue);
                out.insert(var_name, cleaned.to_owned());
            }
        }
    }
    out
}

fn split_first_compound_selector(arm: &str) -> (&str, &str) {
    let bytes = arm.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'+' | b'~' if paren == 0 && bracket == 0 => {
                return (&arm[..i], &arm[i..]);
            }
            _ => {}
        }
        i += 1;
    }
    (arm, "")
}

fn include_scope_root(css: &str) -> String {
    let mut out = String::new();
    let mut cursor = 0;
    for rule in crate::page_code::scan_blocks(css) {
        let source = &css[rule.header_start..rule.header_end];
        let body = &css[rule.body_start..rule.body_end];
        out.push_str(&css[cursor..rule.header_start]);
        out.push_str(source);
        if !source.trim_start().starts_with('@') {
            for arm in split_top_level_selectors(source) {
                let arm = arm.trim();
                if arm.is_empty() || arm.starts_with(":scope") {
                    continue;
                }
                let (first_compound, rest) = split_first_compound_selector(arm);
                if rest.is_empty() {
                    let (subject, pseudo) = arm.find("::")
                        .map(|at| arm.split_at(at))
                        .unwrap_or((arm, ""));
                    out.push_str(&format!(", :scope:is({subject}){pseudo}"));
                } else if !first_compound.is_empty() {
                    out.push_str(&format!(", :scope:is({first_compound}){rest}"));
                }
            }
        }
        out.push_str(&css[rule.header_end..rule.body_start]);
        if is_nesting_at_rule(source.trim()) {
            out.push_str(&include_scope_root(body));
        } else {
            out.push_str(body);
        }
        cursor = rule.body_end;
    }
    out.push_str(&css[cursor..]);
    out
}

fn append_css_block(css: &mut String, block: &str) {
    crate::document_stack::ensure_stack_copy_layer(css,block);
    crate::document_ratio::ensure_ratio_copy_layer(css,block);
    crate::document_typography::ensure_copy_layer(css,block);
    if !css.is_empty() && !css.ends_with('\n') {
        css.push('\n');
    }
    css.push_str(block);
    if !css.ends_with('\n') {
        css.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::{ElementPadding, validate_colour};

    #[test]
    fn copied_stack_subtree_keeps_reversible_detached_child_ownership() {
        let parent=Uuid::from_u128(1);let child=Uuid::from_u128(2);
        let new_parent=Uuid::from_u128(3);let new_child=Uuid::from_u128(4);
        let css=".stack{display:flex}.card{width:120px;height:60px}".to_owned();
        let mut code=crate::PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{child}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        crate::CascadeWriter::ignore_stack(&mut code,child,parent,1440.,
            crate::StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true},None).unwrap();
        let mut instance=Vec::new();let mut shared=Vec::new();
        extract_scoped_css_for_copy(&code.css,&[parent,child].into_iter().collect(),
            &BTreeSet::new(),&["stack".into(),"card".into()].into_iter().collect(),&mut instance,&mut shared);
        assert_eq!(instance.len(),1);
        let remapped=remap_copied_css(&instance[0],&BTreeMap::from([(parent,new_parent),(child,new_child)]),&BTreeMap::new());
        assert_eq!(crate::stack_modifier_parent(&remapped,new_child),Some(new_parent));
        let mut dest=crate::PageCode{html:code.html.replace(&parent.to_string(),&new_parent.to_string()).replace(&child.to_string(),&new_child.to_string()),css:css.clone(),js:String::new()};
        append_css_block(&mut dest.css,&remapped);
        assert_eq!(crate::CascadeLens::new(&dest.html,&dest.css,1440.).get(new_child,crate::CascadeState::Default,"position").unwrap().resolved_value,"absolute");
        crate::CascadeWriter::remove_ignore_stack(&mut dest,new_child).unwrap();
        assert_eq!(dest.css,css);
        assert_eq!(crate::stack_modifier_parent(&code.css,child),Some(parent));
        let mut child_only=Vec::new();
        extract_scoped_css_for_copy(&code.css,&[child].into_iter().collect(),&BTreeSet::new(),
            &["card".into()].into_iter().collect(),&mut child_only,&mut Vec::new());
        let copy_html=code.html.replace("</div></main>",&format!(r#"<div data-d="{new_child}" class="card"></div></div></main>"#));
        let mapped=crate::document_stack::remap_stack_copy_for_destination(&child_only[0],
            &BTreeMap::from([(child,new_child)]),&copy_html).unwrap();
        assert_eq!(crate::stack_modifier_parent(&mapped,new_child),Some(parent));
        let root_html=format!(r#"<main><div data-d="{new_child}" class="card"></div></main>"#);
        let moved=crate::document_stack::remap_stack_copy_for_destination(&child_only[0],
            &BTreeMap::from([(child,new_child)]),&root_html).unwrap();
        assert!(crate::stack_modifier_parent(&moved,new_child).is_none());
        assert!(!moved.contains(&parent.to_string()));
        assert_eq!(crate::CascadeLens::new(&root_html,&moved,1440.).get(new_child,crate::CascadeState::Default,"position").unwrap().resolved_value,"absolute");
    }

    #[test]
    fn alignment_hover_only_changes_the_preview_and_rejects_the_wrong_layout() {
        let mut project = Project::new(
            "Text alignment".into(),
            crate::Viewport { width: 800, height: 600 },
            crate::Appearance::Light,
        ).unwrap();
        let element = empty_element(ElementKind::Text, Rect {
            x: 25., y: 40., width: 150., height: 60.,
        });
        let id = element.id;
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        project.pages[0].sizes[0].legacy_elements_mut().push(element.clone());
        project.validate().unwrap();
        let targets = [(page, size, id)];
        let style = &element.style.text_style;
        assert!(project.preview_text_alignment(&targets, style.align, style.vertical_align).unwrap().is_none());
        assert!(project.preview_text_alignment(
            &[(page, Uuid::new_v4(), id)], crate::TextAlign::Right, crate::VerticalAlign::Bottom,
        ).is_err());
        let preview = project.preview_text_alignment(
            &targets, crate::TextAlign::Right, crate::VerticalAlign::Bottom,
        ).unwrap().unwrap();
        assert_eq!(project.element(id).unwrap().1, &element);
        assert_eq!(preview.revision, project.revision);
        let updated = &preview.element(id).unwrap().1.style.text_style;
        assert_eq!((updated.align, updated.vertical_align), (crate::TextAlign::Right, crate::VerticalAlign::Bottom));
        assert_eq!(preview.element(id).unwrap().1.rect, element.rect);
    }

    #[test]
    fn deleting_a_layer_removes_its_authored_subtree_and_undo_restores_both() {
        let mut project = Project::new(
            "Authored delete".into(),
            crate::Viewport {
                width: 800,
                height: 600,
            },
            crate::Appearance::Light,
        )
        .unwrap();
        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 120.,
            height: 40.,
        };
        let mut parent = empty_element(ElementKind::Box, rect);
        let child = empty_element(ElementKind::Text, rect);
        let separate = empty_element(ElementKind::Box, rect);
        let sibling = empty_element(ElementKind::Button, rect);
        let (parent_id, child_id, separate_id, sibling_id) =
            (parent.id, child.id, separate.id, sibling.id);
        parent.children.extend([child, separate]);
        let page = &mut project.pages[0];
        let page_id = page.id;
        let size = &mut page.sizes[0];
        let before_delete = "<!doctype html><html><head><!-- keep formatting --></head>\n<body>";
        let after_delete =
            format!("<button data-d='{sibling_id}'>Keep &amp; edit</button>\n</body></html>");
        let code = crate::PageCode {
            html: format!(
                "{before_delete}<section data-d='{parent_id}'><div><span data-desegnos-id='{child_id}'>Delete me</span></div></section><input data-desegnos-id='{separate_id}'>{after_delete}"
            ),
            css: "button { color: olive; }".into(),
            js: "window.keepThisScript = true;".into(),
        };
        size.replace_file_code(Some((code.clone()).into()));
        size.legacy_elements_mut().extend([parent, sibling]);
        let selected = vec![(page_id, parent_id), (page_id, child_id)];
        let edit = crate::Command::DeleteItems {
            elements: selected,
            reference_ids: vec![],
            pointer_ids: vec![],
            request_ids: vec![],
            page_ids: vec![],
            size_ids: vec![],
            linked_ids: vec![],
        };
        let legacy_deleted = project.apply(project.revision, edit.clone()).unwrap();
        let legacy_code = legacy_deleted.page(page_id).unwrap().base_size().code().unwrap();
        assert_eq!(legacy_code.html, format!("{before_delete}{after_delete}"));
        assert_eq!(legacy_code.css, code.css);
        assert_eq!(legacy_code.js, code.js);
        let mut session = crate::Session::new(project).unwrap();
        session.execute(session.project().revision, edit).unwrap();
        let deleted = session.project().page(page_id).unwrap().base_size();
        let after_code = deleted.code().cloned().unwrap();
        assert!(deleted.elements().is_empty());
        assert_eq!(deleted.document_source().unwrap().layer_index().unwrap().roots(), &[sibling_id]);
        let expected = format!("{before_delete}{after_delete}");
        assert_eq!(after_code.html, expected.replace("'>Keep", "' data-d-kind=\"button\">Keep"));
        assert_eq!(after_code.css, code.css);
        assert_eq!(after_code.js, code.js);
        let bundle = crate::direct_export_bundle(session.project(), &[]).unwrap();
        let html = String::from_utf8_lossy(&bundle.files["index.html"]);
        let exported = dom_query::Document::from(html.as_ref());
        assert_eq!(exported.select("[data-d], [data-desegnos-id]").length(), 1);
        assert_eq!(exported.select("button").text().as_ref(), "Keep & edit");
        session.undo().unwrap();
        assert_eq!(
            session
                .project()
                .page(page_id)
                .unwrap()
                .base_size()
                .code().map(|source| source.as_ref()),
            Some(&code)
        );
        assert_eq!(
            session.project().element_subtree_ids(parent_id),
            [parent_id, child_id, separate_id].into()
        );
        assert!(
            !session.can_undo(),
            "Layer and browser source share one undo step"
        );
        session.redo().unwrap();
        assert_eq!(
            session
                .project()
                .page(page_id)
                .unwrap()
                .base_size()
                .code(),
            Some(&after_code)
        );
        assert!(session.project().element(parent_id).is_none());
    }

    #[test]
    fn sizing_defaults_and_limits_are_validated() {
        let sizing: ElementSizing =
            serde_json::from_str(r#"{"width":"fill","height":"fit","minWidth":30,"maxWidth":80}"#)
                .unwrap();
        assert_eq!(sizing.constrain(10.0, 50.0), (30.0, 50.0));
        assert_eq!(sizing.constrain(100.0, 50.0), (80.0, 50.0));
        assert!(sizing.validate().is_ok());
        assert!(
            ElementSizing {
                min_width: Some(100.0),
                max_width: Some(50.0),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            ElementSizing {
                min_height: Some(f64::NAN),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        let mut legacy = serde_json::to_value(
            empty_element(
                ElementKind::Box,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 40.0,
                },
            )
            .style,
        )
        .unwrap();
        legacy.as_object_mut().unwrap().remove("sizing");
        legacy.as_object_mut().unwrap().remove("references");
        let style: ElementStyle = serde_json::from_value(legacy).unwrap();
        assert_eq!(style.sizing.width, SizingMode::Fixed);
    }

    #[test]
    fn per_side_padding_is_optional_serialized_and_validated() {
        let mut style = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 40.0,
            },
        )
        .style;
        assert!(style.padding.is_none());
        let value = serde_json::to_value(&style).unwrap();
        assert!(
            value.get("padding").is_none(),
            "an all-sides layout padding stays compact"
        );
        style.padding = Some(ElementPadding {
            top: 8.0,
            right: 16.0,
            bottom: 8.0,
            left: 16.0,
        });
        assert!(style.validate().is_ok());
        let value = serde_json::to_value(&style).unwrap();
        assert_eq!(value["padding"]["top"], 8.0);
        assert_eq!(value["padding"]["left"], 16.0);
        style.padding = Some(ElementPadding {
            top: -1.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        });
        assert!(style.validate().is_err());
        style.padding = Some(ElementPadding {
            top: 4097.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        });
        assert!(style.validate().is_err());
        style.padding = Some(ElementPadding {
            top: f64::NAN,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        });
        assert!(style.validate().is_err());
    }

    #[test]
    fn inserted_layers_get_numbered_default_names_per_kind() {
        let project = Project::new(
            "Names".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let page = project.pages[0].id;
        let insert = |project: &Project, elements: Vec<Element>| {
            project
                .apply(
                    project.revision,
                    crate::commands::Command::InsertElements {
                        page_id: page,
                        parent_id: None,
                        index: 0,
                        elements,
                        picture_data_uri: None,
                        size_id: None,
                    },
                )
                .unwrap()
        };
        let mut text = empty_element(
            ElementKind::Text,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 24.0,
            },
        );
        text.text = "Hello".into();
        let project = insert(
            &project,
            vec![
                empty_element(
                    ElementKind::Box,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 100.0,
                        height: 80.0,
                    },
                ),
                text,
            ],
        );
        let names: Vec<_> = project.pages[0]
            .base_size()
            .elements()
            .iter()
            .map(|element| element.name.clone().unwrap())
            .collect();
        assert_eq!(names, vec!["Rectangle 1".to_string(), "Text 1".to_string()]);
        assert_eq!(project.pages[0].base_size().elements()[1].label(), "Hello");
        let project = insert(
            &project,
            vec![empty_element(
                ElementKind::Box,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
            )],
        );
        assert_eq!(
            project.pages[0].base_size().elements()[0].name.as_deref(),
            Some("Rectangle 2")
        );
    }

    #[test]
    fn shared_style_edits_resolve_in_layout_and_delete_preserves_values() {
        let mut project = Project::new(
            "Styles".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let colour = crate::model::ColourStyle {
            id: Uuid::new_v4(),
            name: "Ink".into(),
            value: "#123456".into(),
        };
        project = project
            .apply(
                project.revision,
                crate::commands::Command::AddColourStyle {
                    style: colour.clone(),
                },
            )
            .unwrap();
        let size = project.pages[0].base_size_id();
        let mut element = empty_element(
            ElementKind::Text,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 40.0,
            },
        );
        element.style.references.text_colour = Some(colour.id);
        element.style.references.fill = Some(colour.id);
        project.pages[0].sizes[0].legacy_elements_mut().push(element);
        project.validate().unwrap();
        let resolved = resolve_layout_elements(&project, &project.pages[0], size);
        assert_eq!(resolved[0].style.text_style.color, "#123456");
        assert_eq!(resolved[0].style.fill.as_deref(), Some("#123456"));
        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateColourStyle {
                    style: crate::model::ColourStyle {
                        value: "#abcdef".into(),
                        ..colour.clone()
                    },
                },
            )
            .unwrap();
        assert_eq!(
            resolve_layout_elements(&project, &project.pages[0], size)[0]
                .style
                .text_style
                .color,
            "#abcdef"
        );
        project = project
            .apply(
                project.revision,
                crate::commands::Command::RemoveColourStyle { id: colour.id },
            )
            .unwrap();
        let resolved = resolve_layout_elements(&project, &project.pages[0], size);
        assert_eq!(resolved[0].style.text_style.color, "#abcdef");
        assert_eq!(resolved[0].style.references.text_colour, None);
        assert!(
            project
                .apply(
                    project.revision,
                    crate::commands::Command::AddColourStyle {
                        style: crate::model::ColourStyle {
                            value: "red".into(),
                            ..colour
                        }
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn an_embed_accepts_a_project_page_path_but_video_and_audio_stay_web_only() {
        let project = Project::new(
            "Frames".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let page_path = project.pages[0].path.clone();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 240.0,
        };
        let mut embed = empty_element(ElementKind::Embed, rect);
        embed.url = Some(page_path.clone());
        embed.validate(&project).unwrap();
        embed.url = Some("https://example.com/map".into());
        embed.validate(&project).unwrap();
        embed.url = Some("javascript:alert(1)".into());
        assert!(embed.validate(&project).is_err());
        for kind in [ElementKind::Video, ElementKind::Audio] {
            let mut media = empty_element(kind, rect);
            media.url = Some(page_path.clone());
            assert!(media.validate(&project).is_err());
            media.url = Some("https://example.com/media".into());
            media.validate(&project).unwrap();
        }
    }

    #[test]
    fn colours_accept_hex_and_transparent() {
        assert!(validate_colour("#abc", "Fill").is_ok());
        assert!(validate_colour("#aabbcc", "Fill").is_ok());
        assert!(validate_colour("#aabbccdd", "Fill").is_ok());
        assert!(validate_colour("transparent", "Fill").is_ok());
        assert!(validate_colour("red", "Fill").is_err());
    }

    #[test]
    fn authored_copy_and_paste_works_on_complex_cards_multi_select_and_cross_page() {
        let mut project = Project::new(
            "Authored Copy".into(),
            crate::model::Viewport {
                width: 1200,
                height: 800,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let page1 = project.pages[0].id;
        let size1 = project.pages[0].sizes[0].id;

        let mut mobile = project.pages[0].sizes[0].clone();
        mobile.id = Uuid::new_v4();
        mobile.width = 390;
        mobile.x += 1400.;
        let mobile_id = mobile.id;
        project.pages[0].sizes.push(mobile);

        let mut page2_obj = project.pages[0].clone();
        page2_obj.id = Uuid::new_v4();
        page2_obj.name = "Second".into();
        page2_obj.path = "/second".into();
        page2_obj.sizes.truncate(1);
        page2_obj.sizes[0].id = Uuid::new_v4();
        page2_obj.sizes[0].legacy_elements_mut().clear();
        page2_obj.sizes[0].replace_file_code(None);
        let page2 = page2_obj.id;
        let size2 = page2_obj.sizes[0].id;
        project.pages.push(page2_obj);

        let card_id = Uuid::new_v4();
        let heading_id = Uuid::new_v4();
        let icon_btn_id = Uuid::new_v4();
        let nav_link_id = Uuid::new_v4();
        let rect = Rect {
            x: 20.,
            y: 20.,
            width: 300.,
            height: 200.,
        };
        let mut card = empty_element(ElementKind::Box, rect);
        card.id = card_id;
        let mut heading = empty_element(ElementKind::Text, rect);
        heading.id = heading_id;
        let mut icon_btn = empty_element(ElementKind::Button, rect);
        icon_btn.id = icon_btn_id;
        card.children = vec![heading, icon_btn];
        let mut nav_link = empty_element(ElementKind::Text, rect);
        nav_link.id = nav_link_id;

        project.pages[0].sizes[0].replace_legacy_elements(vec![card, nav_link].into());
        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                concat!(
                    "<!doctype html><html><head><style>.inline-accent {{ border: 1px solid #ccc; }}</style></head>",
                    "<body><main>",
                    "<form><input type=\"email\"></form>",
                    "<article data-d=\"{card_id}\" id=\"hero-card\" class=\"card inline-accent\">",
                    "<h2 data-d=\"{heading_id}\" class=\"card-title\">Hello</h2>",
                    "<button data-d=\"{icon_btn_id}\" id=\"cta-btn\" class=\"btn-icon\"><svg viewBox=\"0 0 16 16\"><path d=\"M0 0h16v16H0z\"/></svg>Go</button>",
                    "</article>",
                    "<a data-d=\"{nav_link_id}\" class=\"nav-link\" href=\"#hero-card\">Top</a>",
                    "</main><script>console.log('hi');</script></body></html>"
                ),
                card_id = card_id,
                heading_id = heading_id,
                icon_btn_id = icon_btn_id,
                nav_link_id = nav_link_id
            ),
            css: format!(
                concat!(
                    "@keyframes pulse {{ from {{ opacity: 0.5; }} to {{ opacity: 1; }} }}\n",
                    "/* desegnos-properties */\n",
                    "[data-d=\"{card_id}\"] {{ padding: 24px; }}\n",
                    "#hero-card {{ background: #fff; }}\n",
                    "#cta-btn:hover {{ animation: pulse 1s infinite; }}\n",
                    ".card {{ border-radius: 12px; }}\n",
                    ".nav-link {{ text-decoration: none; }}\n",
                    "@media (max-width: 600px) {{ .card {{ padding: 12px; }} }}\n"
                ),
                card_id = card_id
            ),
            js: String::new(),
        }).into()));

        let bundle = project
            .capture_authored_copy(&[(page1, size1, card_id), (page1, size1, nav_link_id)])
            .unwrap()
            .expect("authored copy bundle");

        let (cmds, pasted_ids) = project
            .plan_authored_paste(&bundle, page1, size1, None, 16.)
            .unwrap();
        assert_eq!(cmds.len(), 1);
        assert_eq!(pasted_ids.len(), 2);
        let new_card_id = pasted_ids[0];
        let new_nav_id = pasted_ids[1];
        assert_ne!(new_card_id, card_id);
        assert_ne!(new_nav_id, nav_link_id);
        for cmd in cmds {
            project = project.apply(project.revision, cmd).unwrap();
        }
        let layout1 = project.page(page1).unwrap().size(size1).unwrap();
        assert_eq!(layout1.elements().len(), 4);
        let code1 = layout1.code().unwrap();
        assert!(code1.html.contains(&format!("data-d=\"{new_card_id}\"")));
        assert!(code1.html.contains(&format!("data-d=\"{new_nav_id}\"")));
        assert!(code1.css.contains(&format!("[data-d=\"{new_card_id}\"]")));
        let suffix = &new_card_id.simple().to_string()[..6];
        assert!(code1.html.contains(&format!("id=\"hero-card-{suffix}\"")));
        assert!(code1.css.contains(&format!("#hero-card-{suffix}")));
        assert!(code1.css.contains(&format!("#cta-btn-{suffix}:hover")));

        let (cmds2, pasted2) = project
            .plan_authored_paste(&bundle, page2, size2, None, 0.)
            .unwrap();
        assert_eq!(cmds2.len(), 2);
        assert_eq!(pasted2.len(), 2);
        for cmd in cmds2 {
            project = project.apply(project.revision, cmd).unwrap();
        }
        let layout2 = project.page(page2).unwrap().size(size2).unwrap();
        assert_eq!(layout2.elements().len(), 2);
        let code2 = layout2.code().unwrap();
        assert!(code2.html.contains(&format!("data-d=\"{}\"", pasted2[0])));
        assert!(code2.css.contains(".card { border-radius: 12px; }"));
        assert!(code2.css.contains(".inline-accent"));
        assert!(code2.css.contains("@media (max-width: 600px)"));
        assert!(code2.css.contains("@keyframes pulse"));

        let (cmds3, pasted3) = project
            .plan_authored_paste(&bundle, page1, mobile_id, None, 0.)
            .unwrap();
        assert_eq!(pasted3.len(), 2);
        for cmd in cmds3 {
            project = project.apply(project.revision, cmd).unwrap();
        }
        let mobile_layout = project.page(page1).unwrap().size(mobile_id).unwrap();
        assert_eq!(mobile_layout.elements().len(), 2);
        assert!(mobile_layout.code().unwrap().html.contains(&format!("data-d=\"{}\"", pasted3[0])));
    }

    #[test]
    fn authored_copy_paste_remaps_button_click_listener_and_keeps_original() {
        let mut project = Project::new(
            "ButtonCopy".into(),
            crate::Viewport { width: 1440, height: 900 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].base_size_id();
        let mut btn = empty_element(
            ElementKind::Button,
            Rect { x: 20.0, y: 20.0, width: 140.0, height: 44.0 },
        );
        btn.rect = Rect { x: 220., y: 180., width: 160., height: 100. };
        let btn_id = btn.id;
        project.pages[0].sizes[0].replace_legacy_elements(vec![btn].into());
        project.pages[0].sizes[0].replace_file_code(Some((crate::PageCode {
            html: format!(
                r#"<!doctype html><html><body><main><button data-d="{btn_id}" id="authored-button"><span>Ship it</span></button></main></body></html>"#
            ),
            css: "#authored-button{background:#e51ba9;border:0}".into(),
            js: r##"document.querySelector("#authored-button")?.addEventListener("click",()=>document.title="clicked")"##.into(),
        }).into()));

        let bundle = project
            .capture_authored_copy(&[(page_id, size_id, btn_id)])
            .unwrap()
            .expect("authored button bundle");

        let (cmds, pasted_ids) = project
            .plan_authored_paste(&bundle, page_id, size_id, None, 24.)
            .unwrap();
        assert_eq!(pasted_ids.len(), 1);
        let copy_id = pasted_ids[0];
        for cmd in cmds {
            project = project.apply(project.revision, cmd).unwrap();
        }

        let code = project.page(page_id).unwrap().size(size_id).unwrap().code().unwrap();
        let suffix = &copy_id.simple().to_string()[..6];
        let copied_dom_id = format!("authored-button-{suffix}");
        assert!(code.html.contains(&format!(r#"id="{copied_dom_id}""#)), "{}", code.html);
        assert!(
            code.js.contains(&format!(r##"querySelector("#{copied_dom_id}")"##)),
            "copied button click handler should be bound: {}",
            code.js
        );
        assert!(
            code.js.contains(r##"querySelector("#authored-button")"##),
            "original button click handler should remain intact: {}",
            code.js
        );
    }

    #[test]
    fn des204_text_box_refits_to_text_unless_resized_manually() {
        let mut project = Project::new(
            "Auto-fit text".into(),
            crate::Viewport { width: 1200, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let mut text = empty_element(
            ElementKind::Text,
            Rect { x: 40., y: 40., width: 40., height: 24. },
        );
        text.text = "Hi".into();
        let text_id = text.id;
        project = project
            .apply(
                project.revision,
                crate::commands::Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![text],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();

        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: text_id,
                        text: Some("A significantly longer headline\nwith a second line".into()),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let fitted = project.element(text_id).unwrap().1.rect;
        assert!(fitted.width > 120., "expected width to grow to fit text, got {}", fitted.width);
        assert!(fitted.height > 30., "expected height to grow for 2 lines, got {}", fitted.height);

        let mut fixed_w_style = project.element(text_id).unwrap().1.style.clone();
        fixed_w_style.sizing.fix_text_dimensions(true, false);
        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: text_id,
                        rect: Some(Rect { width: 180., ..fitted }),
                        style: Some(fixed_w_style),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: text_id,
                        text: Some("Short".into()),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let after_fixed_w = project.element(text_id).unwrap().1.rect;
        assert_eq!(after_fixed_w.width, 180., "manually resized width must stay fixed");
        assert!(after_fixed_w.height < fitted.height, "unresized height must shrink to fit 1 line");

        let mut fixed_both = project.element(text_id).unwrap().1.style.clone();
        fixed_both.sizing.fix_text_dimensions(true, true);
        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: text_id,
                        rect: Some(Rect { width: 180., height: 90., ..after_fixed_w }),
                        style: Some(fixed_both),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        project = project
            .apply(
                project.revision,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: text_id,
                        text: Some("Line 1\nLine 2\nLine 3\nLine 4\nLine 5".into()),
                        size_id: Some(size_id),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let after_fixed_both = project.element(text_id).unwrap().1.rect;
        assert_eq!(after_fixed_both.width, 180.);
        assert_eq!(after_fixed_both.height, 90.);
    }

    #[test]
    fn auto_fit_group_refits_on_child_delete_and_edit_while_fixed_box_stays_authored() {
        let mut session = crate::Session::new(
            Project::new(
                "Group Refit".into(),
                crate::Viewport { width: 1200, height: 800 },
                crate::Appearance::Light,
            )
            .unwrap(),
        )
        .unwrap();
        let page_id = session.project().pages[0].id;
        let size_id = session.project().pages[0].sizes[0].id;
        let a = empty_element(
            ElementKind::Box,
            Rect { x: 100., y: 100., width: 80., height: 60. },
        );
        let b = empty_element(
            ElementKind::Box,
            Rect { x: 140., y: 120., width: 60., height: 50. },
        );
        let outer = empty_element(
            ElementKind::Box,
            Rect { x: 400., y: 300., width: 100., height: 80. },
        );
        let (a_id, b_id, outer_id) = (a.id, b.id, outer.id);
        let mut fixed_box = empty_element(
            ElementKind::Box,
            Rect { x: 50., y: 500., width: 300., height: 200. },
        );
        let fixed_child = empty_element(
            ElementKind::Box,
            Rect { x: 200., y: 120., width: 80., height: 60. },
        );
        let (fixed_box_id, fixed_child_id) = (fixed_box.id, fixed_child.id);
        fixed_box.children.push(fixed_child);

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::InsertElements {
                    page_id,
                    size_id: Some(size_id),
                    parent_id: None,
                    index: 0,
                    elements: vec![a, b, outer, fixed_box],
                    picture_data_uri: None,
                },
            )
            .unwrap();
        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::GroupElements {
                    page_id,
                    ids: vec![a_id, b_id, outer_id],
                },
            )
            .unwrap();
        let group_id = session
            .project()
            .pages[0]
            .sizes[0]
            .elements()
            .iter()
            .find(|el| el.kind == ElementKind::Group)
            .expect("group created")
            .id;
        let initial_group = session.project().element(group_id).unwrap().1.rect;
        assert_eq!(
            initial_group,
            Rect { x: 100., y: 100., width: 400., height: 280. }
        );

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::RemoveElements {
                    page_id,
                    ids: vec![outer_id],
                },
            )
            .unwrap();
        let after_delete = session.project().element(group_id).unwrap().1.rect;
        assert_eq!(
            after_delete,
            Rect { x: 100., y: 100., width: 100., height: 70. }
        );

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: b_id,
                        size_id: Some(size_id),
                        rect: Some(Rect { x: 160., y: 120., width: 90., height: 80. }),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let after_grow = session.project().element(group_id).unwrap().1.rect;
        assert_eq!(
            after_grow,
            Rect { x: 100., y: 100., width: 250., height: 200. }
        );

        session.undo().unwrap();
        assert_eq!(
            session.project().element(group_id).unwrap().1.rect,
            after_delete
        );
        session.undo().unwrap();
        assert_eq!(
            session.project().element(group_id).unwrap().1.rect,
            initial_group
        );

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::RemoveElements {
                    page_id,
                    ids: vec![fixed_child_id],
                },
            )
            .unwrap();
        assert_eq!(
            session.project().element(fixed_box_id).unwrap().1.rect,
            Rect { x: 50., y: 500., width: 300., height: 200. }
        );
    }

    #[test]
    fn rotated_auto_fit_group_preserves_surviving_child_world_positions_on_delete() {
        let mut session = crate::Session::new(
            Project::new(
                "Rotated Group".into(),
                crate::Viewport { width: 1200, height: 800 },
                crate::Appearance::Light,
            )
            .unwrap(),
        )
        .unwrap();
        let page_id = session.project().pages[0].id;
        let size_id = session.project().pages[0].sizes[0].id;
        let c1 = empty_element(ElementKind::Box, Rect { x: 280., y: 230., width: 180., height: 100. });
        let c2 = empty_element(ElementKind::Box, Rect { x: 460., y: 230., width: 180., height: 100. });
        let c3 = empty_element(ElementKind::Box, Rect { x: 640., y: 230., width: 180., height: 100. });
        let (id1, id2, id3) = (c1.id, c2.id, c3.id);

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::InsertElements {
                    page_id,
                    size_id: Some(size_id),
                    parent_id: None,
                    index: 0,
                    elements: vec![c1, c2, c3],
                    picture_data_uri: None,
                },
            )
            .unwrap();
        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::GroupElements {
                    page_id,
                    ids: vec![id1, id2, id3],
                },
            )
            .unwrap();
        let group_id = session
            .project()
            .pages[0]
            .sizes[0]
            .elements()
            .iter()
            .find(|el| el.kind == ElementKind::Group)
            .unwrap()
            .id;
        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id: group_id,
                        size_id: Some(size_id),
                        rotation: Some(35.0),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();

        let child_world_center = |proj: &Project, child_id: Uuid| -> (f64, f64) {
            let g = proj.element(group_id).unwrap().1;
            let ch = g.children.iter().find(|c| c.id == child_id).unwrap();
            let gcx = g.rect.x + g.rect.width * 0.5;
            let gcy = g.rect.y + g.rect.height * 0.5;
            let lx = ch.rect.x + ch.rect.width * 0.5 - g.rect.width * 0.5;
            let ly = ch.rect.y + ch.rect.height * 0.5 - g.rect.height * 0.5;
            let (sin, cos) = g.rotation.to_radians().sin_cos();
            (gcx + lx * cos - ly * sin, gcy + lx * sin + ly * cos)
        };
        let before1 = child_world_center(session.project(), id1);
        let before2 = child_world_center(session.project(), id2);

        let rev = session.project().revision;
        session
            .execute(
                rev,
                crate::commands::Command::RemoveElements {
                    page_id,
                    ids: vec![id3],
                },
            )
            .unwrap();
        let g_after = session.project().element(group_id).unwrap().1;
        assert!((g_after.rect.width - 360.0).abs() < 1e-6);
        assert!((g_after.rect.height - 100.0).abs() < 1e-6);
        let after1 = child_world_center(session.project(), id1);
        let after2 = child_world_center(session.project(), id2);
        assert!((after1.0 - before1.0).abs() < 1e-6 && (after1.1 - before1.1).abs() < 1e-6);
        assert!((after2.0 - before2.0).abs() < 1e-6 && (after2.1 - before2.1).abs() < 1e-6);
    }

    #[test]
    fn des394_link_physical_document_header_with_hidden_mobile_drawer_and_rotated_chevron() {
        let mut project = Project::new(
            "HeaderComponent".into(),
            crate::Viewport { width: 1440, height: 900 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let header_id = Uuid::from_u128(0x3940_0001);
        let brand_id = Uuid::from_u128(0x3940_0002);
        let chevron_id = Uuid::from_u128(0x3940_0003);
        let hidden_drawer_id = Uuid::from_u128(0x3940_0004);

        project.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: format!(
                    r#"<main class="desegnos-page"><header data-d="{header_id}"><a data-d="{brand_id}" href="/">Acme</a><svg data-d="{chevron_id}" viewBox="0 0 16 16"><path d="M4 6l4 4 4-4"/></svg><div data-d="{hidden_drawer_id}" class="mobile-drawer">Menu</div></header></main>"#
                ),
                css: ".mobile-drawer { display: none; } svg { transform: rotate(90deg); }".into(),
                js: String::new(),
            }
            .into(),
        ));

        // Only header_id and brand_id have measured identity quads; chevron_id is rotated and hidden_drawer_id is display:none (missing from rects)
        let mut rects = BTreeMap::new();
        rects.insert(
            header_id,
            Rect { x: 0.0, y: 0.0, width: 1440.0, height: 72.0 },
        );
        rects.insert(
            brand_id,
            Rect { x: 24.0, y: 20.0, width: 80.0, height: 32.0 },
        );

        project
            .link_document_layer(page_id, size_id, header_id, &rects)
            .expect("physical <header> with hidden drawer and rotated chevron must link cleanly");
        assert_eq!(project.linked.len(), 1);
        let code = project.pages[0].sizes[0].document_source().unwrap();
        assert!(code.html.contains(crate::DOCUMENT_COMPONENT_ATTR));
        assert!(code.html.contains(&format!(r#"{}="{hidden_drawer_id}""#, crate::DOCUMENT_COMPONENT_SLOT_ATTR)));
    }

    #[test]
    fn des401_multi_section_webpage_root_insert_and_cross_section_alt_drag_copy_and_duplicate_placement() {
        let mut project = Project::new(
            "DesegnosWebsite".into(),
            crate::Viewport { width: 1440, height: 5400 },
            crate::Appearance::Dark,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let rect1_id = Uuid::from_u128(0x4010_0001);
        let bells_title_id = Uuid::from_u128(0x4010_0002);

        let html = format!(
            concat!(
                "<!doctype html><html><body><div class=\"desegnos-viewport\">",
                "<main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\">",
                "<section id=\"section-manual\" class=\"story-page-manual\">",
                "<div class=\"sidebar-group\">",
                "<div class=\"rectangle-1-2\" data-d=\"{rect1_id}\" data-desegnos-layer=\"\" data-d-kind=\"box\" data-d-name=\"Rectangle 1\"></div>",
                "</div>",
                "</section>",
                "<section id=\"section-infinite\" class=\"story-page-infinite\">",
                "<div class=\"scene-hero-echo-mini\" aria-hidden=\"true\"><img class=\"echo-logo\" src=\"assets/logo.svg\" alt=\"\"><div class=\"echo-tagline\">CREATIVITY UNBOUND</div></div>",
                "<div class=\"canvas-zoom-frame\" aria-hidden=\"true\"></div>",
                "</section>",
                "<section id=\"section-bells\" class=\"story-page-bells\">",
                "<div class=\"scene-hero-echo\" aria-hidden=\"true\"><img class=\"echo-logo\" src=\"assets/logo.svg\" alt=\"\"></div>",
                "<div class=\"callout-bells\"><div class=\"callout-bells-title\" data-d=\"{bells_title_id}\" data-d-kind=\"text\">And other bells and whistles</div></div>",
                "</section>",
                "</main></div>",
                "<svg data-desegnos-tint-defs=\"\" aria-hidden=\"true\" width=\"0\" height=\"0\"></svg>",
                "<svg data-d-vector-clip=\"abc\" aria-hidden=\"true\" width=\"0\" height=\"0\"></svg>",
                "</body></html>"
            ),
            page_id = page_id,
            rect1_id = rect1_id,
            bells_title_id = bells_title_id,
        );
        // Include duplicate marked desegnos-position blocks for rect1_id matching live desegnos-website.desegnos
        let css = format!(
            concat!(
                ".desegnos-page {{ position: relative; width: 1440px; min-height: 5400px; display: flex; flex-direction: column; --desegnos-unit: 1px; }}\n",
                ".story-page-manual, .story-page-infinite, .story-page-bells {{ position: relative; width: 1440px; height: 900px; overflow: hidden; isolation: isolate; }}\n",
                ".sidebar-group {{ position: absolute; left: 0; top: 0; width: 1440px; height: 900px; z-index: 6; }}\n",
                ".callout-bells {{ position: absolute; left: 572px; top: 704px; }}\n",
                ".rectangle-1-2 {{ position: absolute; left: calc(1160 * var(--desegnos-unit)); top: calc(85 * var(--desegnos-unit)); width: calc(280 * var(--desegnos-unit)); height: calc(436 * var(--desegnos-unit)); background-color: #2c2c2c; }}\n",
                "/* desegnos-position:{rect1_id} */\n",
                "[data-d=\"{rect1_id}\"],[data-desegnos-id=\"{rect1_id}\"]{{translate:0px 491px!important;box-sizing:border-box!important;height:234px!important;min-height:0!important;max-height:none!important;}}\n",
                "/* end desegnos-position */\n",
                "/* desegnos-position:{rect1_id} */\n",
                "[data-d=\"{rect1_id}\"],[data-desegnos-id=\"{rect1_id}\"]{{translate:0px 491px!important;box-sizing:border-box!important;height:234px!important;min-height:0!important;max-height:none!important;}}\n",
                "/* end desegnos-position */\n"
            ),
            rect1_id = rect1_id,
        );
        project.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: html.clone(),
                css: css.clone(),
                js: String::new(),
            }
            .into(),
        ));

        let mut session = crate::Session::new(project).unwrap();

        // 1. Root shape insertion (`parent_id: None`) must land directly inside <main class="desegnos-page">,
        //    never inside `.callout-bells` or `#section-bells` where siblings.last() lives.
        let new_rect = empty_element(
            ElementKind::Box,
            Rect { x: 240.0, y: 3100.0, width: 300.0, height: 180.0 },
        );
        let new_rect_id = new_rect.id;
        let root_count = session
            .project()
            .pages[0]
            .sizes[0]
            .document_source()
            .unwrap()
            .layer_index()
            .unwrap()
            .roots()
            .len();
        session
            .execute(
                session.project().revision,
                crate::Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: root_count,
                    elements: vec![new_rect],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let after_insert = session.project().pages[0].sizes[0].document_source().unwrap();
        assert!(
            html_node_is_direct_child_of_page_root(&after_insert.html, new_rect_id),
            "newly drawn root rectangle must be a direct child of <main class=\"desegnos-page\">, got:\n{}",
            after_insert.html
        );
        session.undo().unwrap();
        assert_eq!(
            session.project().pages[0].sizes[0].document_source().unwrap().html,
            html
        );
        session.redo().unwrap();
        session.undo().unwrap();

        // 2. Cross-section Alt+drag copy to page root with duplicate desegnos-position blocks
        //    must succeed, re-home copy directly under <main class="desegnos-page">, and consolidate placement.
        let plan = session
            .project()
            .prepare_document_drag_copy_to_page_root(page_id, size_id, None, &[rect1_id])
            .expect("prepare_document_drag_copy_to_page_root must succeed");
        let copy_id = plan.roots()[0];
        let before_rect = Rect { x: 0.0, y: 0.0, width: 280.0, height: 234.0 };
        // Dragging down +1500px from #section-manual (containing origin y=2700) -> root delta y = 1500 + 2700 = 4200
        let after_rect = Rect { x: 0.0, y: 4200.0, width: 280.0, height: 234.0 };
        let dup_cmd = plan
            .command(
                session.project(),
                vec![crate::DocumentPlacement {
                    id: copy_id,
                    before: before_rect,
                    after: after_rect,
                }],
            )
            .expect("duplicate desegnos-position blocks must consolidate instead of refusing")
            .expect("non-zero movement must emit DuplicateDocumentLayers");
        session.execute(session.project().revision, dup_cmd).unwrap();
        let after_dup = session.project().pages[0].sizes[0].document_source().unwrap();
        assert!(
            html_node_is_direct_child_of_page_root(&after_dup.html, copy_id),
            "re-homed Alt+drag copy must escape #section-manual overflow:hidden into <main class=\"desegnos-page\">"
        );
        let marker = format!("/* desegnos-position:{copy_id} */");
        assert_eq!(
            after_dup.css.matches(&marker).count(),
            1,
            "duplicate placement blocks on copy must be consolidated into 1 block"
        );
        assert!(
            after_dup.css.contains("4691px") && after_dup.css.contains("height:234px"),
            "copy placement must preserve resting 491px + 4200px = 4691px translate and 234px resized height:\n{}",
            after_dup.css
        );
        session.undo().unwrap();
        assert_eq!(
            session.project().pages[0].sizes[0].document_source().unwrap().html,
            html
        );

        // 3. Unhooked HTML stamping stamps all bottom-section artwork & sections, skips internal 0x0 <svg> defs,
        //    and resolves body paths accurately.
        let seed = crate::deterministic_code_draft_hook_seed(session.project().id, page_id, size_id, &html);
        let stamped = crate::ensure_generated_data_d_hooks(&html, None, seed);
        assert!(
            !stamped.assigned_ids.is_empty(),
            "unhooked bottom-section elements must receive deterministic data-d hooks"
        );
        let doc = dom_query::Document::from(stamped.html.as_str());
        assert!(
            doc.select("svg[data-desegnos-tint-defs][data-d], svg[data-d-vector-clip][data-d]").is_empty(),
            "internal 0x0 SVG tint/clip defs must never receive data-d hooks"
        );
        // Body path [0 (div.desegnos-viewport), 0 (main.desegnos-page), 2 (section#section-bells), 0 (div.scene-hero-echo), 0 (img.echo-logo)]
        let resolved_logo = crate::resolve_hooked_id_at_body_path(&stamped.html, &[0, 0, 2, 0, 0])
            .expect("body path to unhooked bottom-section echo-logo must resolve to a stamped data-d UUID");
        let logo_node = doc.select(&format!(r#"[data-d="{resolved_logo}"]"#));
        assert_eq!(logo_node.length(), 1);

        // 4. ensure_project_document_data_d_hooks stamps all unhooked elements (including single-child <section><img></section>)
        //    and every stamped element appears in editor_layout_elements (Layers tree)!
        let mut unhooked_proj = session.project().clone();
        unhooked_proj.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: format!(
                    r#"<!doctype html><html><body><div class="desegnos-viewport"><main class="desegnos-page"><section class="single-img-sec"><img class="solo-banner" src="assets/banner.png" alt="Banner"></section>{}</main></div></body></html>"#,
                    "<section class=\"footer-sec\"><div class=\"echo-wrap\"><div class=\"echo-title\">Unbound</div></div></section>"
                ),
                css: String::new(),
                js: String::new(),
            }
            .into(),
        ));
        let hydrated = crate::ensure_project_document_data_d_hooks(&unhooked_proj)
            .expect("unhooked project layouts must be automatically stamped with data-d");
        assert!(
            crate::ensure_project_document_data_d_hooks(&hydrated).is_none(),
            "already-stamped project must be idempotent (return None)"
        );
        let layers = crate::editor_layout_elements(&hydrated, &hydrated.pages[0], size_id);
        fn count_tree(nodes: &[Element]) -> usize {
            nodes.iter().map(|n| 1 + count_tree(&n.children)).sum()
        }
        // <section.single-img-sec> + <img.solo-banner> + <section.footer-sec> + <div.echo-wrap> + <div.echo-title> = 5 layers!
        assert_eq!(
            count_tree(&layers),
            5,
            "all 5 elements (including single-child <section><img></section>) must have data-d and appear in Layers: {layers:#?}"
        );
    }

    #[test]
    fn des401_structural_page_roots_exclude_main_hook_across_short_and_canonical_forms_while_preserving_semantic_ancestors_and_locks() {
        for (label, make_html) in [
            (
                "short-form main.desegnos-page",
                (|pid: Uuid| format!("<main class=\"desegnos-page\" data-desegnos-id=\"{pid}\"></main>"))
                    as fn(Uuid) -> String,
            ),
            (
                "body > main.desegnos-page",
                (|pid: Uuid| {
                    format!("<!doctype html><html><body><main class=\"desegnos-page\" data-desegnos-id=\"{pid}\"></main></body></html>")
                }) as fn(Uuid) -> String,
            ),
            (
                "canonical viewport > main.desegnos-page",
                (|pid: Uuid| {
                    format!("<!doctype html><html><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\" data-desegnos-id=\"{pid}\"></main></div></body></html>")
                }) as fn(Uuid) -> String,
            ),
        ] {
            let mut project = Project::new(
                format!("DES-401 {label}"),
                crate::Viewport { width: 1400, height: 900 },
                crate::Appearance::Light,
            )
            .unwrap();
            let page_id = project.home_page_id;
            let size_id = project.pages[0].base_size_id();
            project.pages[0].sizes[0].replace_file_code(Some(
                crate::PageCode {
                    html: make_html(page_id),
                    css: ".desegnos-page { position: relative; width: 1400px; min-height: 900px; --desegnos-unit: 1px; }\n".into(),
                    js: String::new(),
                }
                .into(),
            ));

            let code0 = project.pages[0].sizes[0].document_source().unwrap();
            let idx0 = code0.layer_index().unwrap();
            assert!(
                idx0.roots().is_empty() && idx0.document_order().is_empty(),
                "{label}: structural main.desegnos-page must never be indexed in LayerIndex"
            );
            let pindex0 = crate::index_page_code(code0, crate::OutputType::Webpage);
            assert!(
                pindex0.roots.is_empty() && pindex0.elements.is_empty(),
                "{label}: structural main.desegnos-page must never be indexed in PageCodeIndex"
            );

            // First and subsequent root insertions across heading, box, text, ellipse, button, and parametric shape.
            let mut heading = empty_element(
                ElementKind::Text,
                Rect { x: 40.0, y: 40.0, width: 160.0, height: 80.0 },
            );
            heading.text = "Heading".into();
            heading.meta.html_tag = Some("h1".into());
            let box_outer = empty_element(
                ElementKind::Box,
                Rect { x: 40.0, y: 140.0, width: 320.0, height: 240.0 },
            );
            let outer_id = box_outer.id;
            let mut body_text = empty_element(
                ElementKind::Text,
                Rect { x: 40.0, y: 400.0, width: 160.0, height: 80.0 },
            );
            body_text.text = "Copy".into();
            let ellipse = empty_element(
                ElementKind::Ellipse,
                Rect { x: 240.0, y: 40.0, width: 160.0, height: 80.0 },
            );
            let mut button = empty_element(
                ElementKind::Button,
                Rect { x: 440.0, y: 40.0, width: 160.0, height: 80.0 },
            );
            button.text = "Launch".into();

            let mut expected_roots = Vec::new();
            for (idx, elem) in [heading, box_outer, body_text, ellipse, button]
                .into_iter()
                .enumerate()
            {
                let eid = elem.id;
                expected_roots.push(eid);
                project = project
                    .apply(
                        project.revision,
                        crate::Command::InsertElements {
                            page_id,
                            parent_id: None,
                            index: idx,
                            elements: vec![elem],
                            picture_data_uri: None,
                            size_id: Some(size_id),
                        },
                    )
                    .unwrap_or_else(|e| panic!("{label}: root insert #{idx} failed: {e}"));
                let after = project.pages[0].sizes[0].document_source().unwrap();
                let after_idx = after.layer_index().unwrap();
                assert_eq!(after_idx.get(eid).unwrap().parent, None);
                assert!(
                    html_node_is_direct_child_of_page_root(&after.html, eid),
                    "{label}: root insert #{idx} must land directly inside main.desegnos-page:\n{}",
                    after.html
                );
            }

            // Parametric shape insertion also lands directly inside main.desegnos-page with parent == None.
            let tri_id = Uuid::new_v4();
            let cur_code = project.pages[0].sizes[0].document_source().unwrap().as_ref().clone();
            let with_tri = crate::insert_document_parametric_shape(
                &cur_code,
                tri_id,
                Rect { x: 640.0, y: 40.0, width: 120.0, height: 120.0 },
                crate::ParametricShape {
                    kind: crate::ParametricKind::Polygon,
                    size: [120.0, 120.0],
                    count: 3,
                    inner_ratio: 0.5,
                    rotation: 0.0,
                    corner_radius: 0.0,
                },
                "#38bdf8",
            )
            .unwrap();
            expected_roots.push(tri_id);
            project = project
                .apply(
                    project.revision,
                    crate::Command::SetLayoutCode {
                        page_id,
                        size_id,
                        code: with_tri,
                    },
                )
                .unwrap();
            let after_tri = project.pages[0].sizes[0].document_source().unwrap();
            assert_eq!(after_tri.layer_index().unwrap().roots(), expected_roots.as_slice());
            assert!(html_node_is_direct_child_of_page_root(&after_tri.html, tri_id));

            // Direct and nested child insertions preserve parent hierarchy and lock ancestry refusal.
            let inner_box = empty_element(
                ElementKind::Box,
                Rect { x: 16.0, y: 16.0, width: 200.0, height: 120.0 },
            );
            let inner_id = inner_box.id;
            project = project
                .apply(
                    project.revision,
                    crate::Command::InsertElements {
                        page_id,
                        parent_id: Some(outer_id),
                        index: 0,
                        elements: vec![inner_box],
                        picture_data_uri: None,
                        size_id: Some(size_id),
                    },
                )
                .expect("direct child insert into outer box must succeed");
            let nested_leaf = empty_element(
                ElementKind::Box,
                Rect { x: 12.0, y: 12.0, width: 80.0, height: 40.0 },
            );
            let nested_leaf_id = nested_leaf.id;
            project = project
                .apply(
                    project.revision,
                    crate::Command::InsertElements {
                        page_id,
                        parent_id: Some(inner_id),
                        index: 0,
                        elements: vec![nested_leaf],
                        picture_data_uri: None,
                        size_id: Some(size_id),
                    },
                )
                .expect("nested child insert into inner box must succeed");
            let tree_idx = project.pages[0].sizes[0].document_source().unwrap().layer_index().unwrap();
            assert_eq!(tree_idx.get(inner_id).unwrap().parent, Some(outer_id));
            assert_eq!(tree_idx.get(nested_leaf_id).unwrap().parent, Some(inner_id));

            // Lock outer_id: inserting into outer_id OR nested inner_id must refuse atomically without mutation.
            project = project
                .apply(
                    project.revision,
                    crate::Command::UpdateElements {
                        page_id,
                        patches: vec![crate::ElementPatch {
                            id: outer_id,
                            size_id: Some(size_id),
                            locked: Some(true),
                            ..Default::default()
                        }],
                    },
                )
                .unwrap();
            let rev_locked = project.revision;
            for blocked_parent in [outer_id, inner_id] {
                let err = project
                    .apply(
                        project.revision,
                        crate::Command::InsertElements {
                            page_id,
                            parent_id: Some(blocked_parent),
                            index: 0,
                            elements: vec![empty_element(
                                ElementKind::Box,
                                Rect { x: 8.0, y: 8.0, width: 40.0, height: 40.0 },
                            )],
                            picture_data_uri: None,
                            size_id: Some(size_id),
                        },
                    )
                    .expect_err("inserting into locked box or descendant of locked box must fail closed");
                assert!(
                    err.to_string().contains("Choose an unlocked box"),
                    "unexpected error for locked parent {blocked_parent}: {err}"
                );
                assert_eq!(project.revision, rev_locked);
            }
        }

        // Author-created semantic <main class="content-area" data-d="..."> without .desegnos-page MUST still index as a normal layer.
        let semantic_main_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let semantic_html = format!(
            "<!doctype html><html><body><div class=\"desegnos-viewport\"><main class=\"desegnos-page\"><main class=\"content-area\" data-d=\"{semantic_main_id}\" data-d-locked=\"true\"><div data-d=\"{child_id}\">Locked inner</div></main></main></div></body></html>"
        );
        let sem_idx = crate::layer_index::LayerIndex::parse(&semantic_html).unwrap();
        assert_eq!(sem_idx.roots(), &[semantic_main_id]);
        assert_eq!(sem_idx.get(child_id).unwrap().parent, Some(semantic_main_id));
        assert!(sem_idx.locked_by_ancestry(child_id));
    }
}
