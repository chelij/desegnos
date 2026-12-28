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

    /// Finds a stored layer and its exact layout.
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

    /// Layer identity in an authored file is the (page, layout, hook) tuple.
    /// A repeated hook on a sibling layout is not part of this subtree.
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
        } else if let Some((page, size)) = self.layout_owner(element_id)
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

    /// Ephemeral Properties preview. The adopted source is already validated;
    /// these enum values cannot change structure, IDs, URLs or asset ownership.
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
            if let Some(sibling) = siblings.get(index) {
                let slices = crate::focused_page_html(&code.html, &[*sibling]);
                let [slice] = slices.as_slice() else { return Err(Error("This sibling no longer exists.".into())); };
                let start = slice.element.as_ptr() as usize - code.html.as_ptr() as usize;
                code.html.insert_str(start, &html);
            } else {
                insert_pasted_html_snippet(&mut code.html, &html, None, parent_id);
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
        // Validate ownership up front. A claimed size must never redirect an ID
        // belonging to a different layout, including within a batched edit.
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
                        // Sharing linked content is intentional; leave all other layers alone.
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
                // Keep the old editor's projection for now. The authored value
                // in PageCode is the source; the element is not edited separately.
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
        let index = crate::DocumentComponentIndex::from_code(self, &old_code)?;
        let binding = index.instance(id).ok_or_else(|| Error("Only a component instance has overrides.".into()))?;
        let definition = self.linked.get(&binding.definition)
            .ok_or_else(|| Error("The shared component definition no longer exists.".into()))?;
        let mut view = crate::document_layers::editor_document_layer(self, layout, id)?;
        view.meta.component_overrides = binding.overrides.clone();
        let before = crate::elements::resolved_instance(&view, definition);
        view.meta.component_overrides = overrides.clone();
        let after = crate::elements::resolved_instance(&view, definition);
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
                let mut css = inspector_changes(
                    crate::web_codegen::sidebar_style(&old), crate::web_codegen::sidebar_style(&new),
                );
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
        // A shared edit may need to retire an old instance on another
        // layout. Project every affected owner before any definition write;
        // the outer command keeps this and the edit in one Undo snapshot.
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
                current.style = crate::CascadeLens::from_shared(code, f64::from(layout.width))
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
        // Do not layer a second per-instance override over the shared change.
        // The selected instance can still have an intentional override.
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
                        // Do not insert beside a hook nested in an untagged
                        // wrapper: the archive belongs directly to its parent.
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
        let document_icon=owner.ui_icon;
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
            // Diff against the *same* resting projection used by Properties.
            // In particular, a static default of 1 must not turn a deliberate
            // browser-measured opacity .6 -> 1 into an empty CSS edit.
            let underlying=crate::document_box_stroke_base(source,id);
            let vector=document_icon||matches!(before.kind,ElementKind::Path{..}|ElementKind::Line);
            let stroke=before.style.stroke.clone();let pin=before.style.references.stroke;
            let fill=before.style.fill.clone();let fill_pin=before.style.references.fill;
            before.style = crate::CascadeLens::from_shared(underlying.as_ref().unwrap_or(source), layout_width)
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
        let mut css = inspector_changes(
            crate::web_codegen::sidebar_style(&before), crate::web_codegen::sidebar_style(&after),
        );
        // Hidden is an HTML state in a document layout, not a second CSS
        // visibility rule which could make a subsequent unhide ineffective.
        if visibility {
            css.remove("visibility");
            css.remove("display");
            css.remove("--desegnos-initial-display");
        }
        if let Some(rotation) = rotation {
            css.insert("rotate".into(), Some(format!("{rotation}deg")));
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
                    // Restore only an existing generated display token.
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
            crate::CascadeWriter::apply_inspector_declarations_with_geometry(code, id, layout_width, css, style_geometry.as_ref())?;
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

    /// Detach exactly the component instance(s) owned by the selected layout.
    /// Selecting a slot detaches its instance root once; multiple slots and the
    /// root can be selected together. Plain selected siblings remain unchanged.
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
                if let Some(binding)=index.binding(id){instances.insert(binding.instance);}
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
        // Compatibility artwork remains scoped to its own stored roots.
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
        let before = layout.code().expect("document layout").clone();
        let components = crate::DocumentComponentIndex::from_code(self, &before)?;
        let mut draft = crate::document_layers::editor_document_layer(self, layout, id)?;
        fn measure(
            element: &mut Element, origin: (f64, f64),
            rects: &BTreeMap<Uuid, Rect>, components: &crate::DocumentComponentIndex,
        ) -> Result<()> {
            ensure(!element.locked && components.binding(element.id).is_none()
                && components.instance(element.id).is_none(),
                "Link an unlocked layer that does not already belong to a component.")?;
            let rect = *rects.get(&element.id)
                .ok_or_else(|| Error("Measure every child before linking this artwork.".into()))?;
            validate_element_rect(&rect)?;
            element.rect = Rect { x: rect.x - origin.0, y: rect.y - origin.1, ..rect };
            for child in &mut element.children {
                measure(child, (rect.x, rect.y), rects, components)?;
            }
            Ok(())
        }
        measure(&mut draft, (0., 0.), rects, &components)?;
        let name = self.unique_link_name(Some(&draft.label()));
        let definition = self.insert_definition(name, &draft);
        fn bind_children(code: &mut crate::PageCode, nodes: &[Element]) -> Result<()> {
            for node in nodes {
                // The component master keeps these child slot UUIDs, while
                // existing runtime hooks remain unchanged.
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

    /// Legacy unscoped API remains valid only for uniquely-owned hooks.
    /// Never infer one responsive layout from the presence of its component.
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

    /// A pure sibling reorder keeps the original layer geometry and HTML
    /// nodes. It must not delete authored markup or turn it into model slots.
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
                        // Allow reparenting authored/materialized layers within the same
                        // layout by moving their HTML element directly in code.html.
                        reparent_authored = true;
                        project_insert = false;
                    } else if crosses_layout && all_generated && any_author {
                        project_insert = true;
                    } else if !any_slot && !crosses_layout {
                        // The author may intentionally omit a layer; a same-layout
                        // move must not unexpectedly make it render on the page.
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
            // A compatibility layout can momentarily look source-only
            // while its last model layer is lifted. Honor the recorded
            // destination, not that transient condition.
            if into_document {
                // Transfer the old snapshot's identity as real source, not a
                // mutable Element tree that would silently demote the destination.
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

    /// Exact authored rules and listeners that would be deleted with this layer.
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

    /// Capture an exact in-place paste for a cut of code-backed artwork. The
    /// caller keeps it local; the system clipboard never gets the whole page.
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
        // Pictures removed by the cut must return with the original bytes.
        // Refuse an oversized paste before discarding the only live copy.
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

    /// Capture one or more authored (or mixed) layer subtrees for copy/duplicate
    /// across the same layout, other pages, or other breakpoints.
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
                    shared_css: Vec::new(), js_listeners: Vec::new(), dormant: Some(source.clone()),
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
        // A display:contents placeholder owns no DOM subtree. Capture its
        // actual sibling fragments alongside the editor relationship.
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
                    // Capturing exact slices where possible keeps authored markup spelling.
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
                    let mut authored_css = crate::document_mask::strip_modifier_rules_for_copy(css);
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
            // Document artwork has no stored Element.image. Gather assets from
            // exactly the markup, CSS rules and listeners that travel with it.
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

    /// A delayed Cut must never discard edits made after the clipboard was captured.
    pub(crate) fn document_reference_scope(
        &self, bundle: &serde_json::Value,
    ) -> Result<((Uuid,Uuid,Uuid),BTreeSet<Uuid>,BTreeSet<Uuid>)> {
        // This is a single marked subtree, not unchecked pasted project data.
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

    /// Roots whose same-document clipboard offset needs a current measured
    /// world-to-parent basis. Boxless anchors carry membership, not geometry.
    /// The value is the exact DOM-parent partition (for hidden siblings).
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

    /// Defer selection to visible editor roots, not every physical sibling
    /// that happened to be carried in the clipboard bundle.
    pub fn authored_clipboard_selection(bundle: &serde_json::Value) -> Vec<Uuid> {
        let Ok(bundle) = serde_json::from_value::<AuthoredCopyBundle>(bundle.clone()) else {
            return vec![];
        };
        let members: BTreeSet<_> = bundle.logical_groups.values().flatten().copied().collect();
        bundle.items.into_iter().filter_map(|item|
            (!members.contains(&item.source_id)).then_some(item.source_id)
        ).collect()
    }

    /// Deferred Cut→Paste publishes the entire move or nothing. The source and
    /// destination are both part of the outer command's one undo snapshot.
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
            // Preflight only the destination. A failed projection must not
            // remove anything from the donor or rewrite unrelated layouts.
            *self = crate::canvas_document::prepare_document_layout(self,page,size)?;
        }
        let destination = self.page(page)?.size(size)
            .ok_or_else(|| Error("The paste layout no longer exists.".into()))?;
        let snapshot: AuthoredCopyBundle = serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The cut artwork could not be read. Cut it again.".into()))?;
        if !snapshot.logical_groups.is_empty() && parent.is_none()
            && snapshot.items.iter().all(|item| (item.source_page, item.source_size) == (page, size))
        {
            // A same-layout move is a geometry edit. Keeping the real nodes in
            // place avoids breaking sibling selectors and authored JS ancestry.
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
            // Within the same document the same hooks will be inserted again, so
            // preserve the author's exact stylesheet and script rather than re-emitting them.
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
                // An individually cut member must not silently lose its group.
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
        // Ownership must move with preserved hook IDs, before the final paste validates.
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
        // The planner produces one source-checked command for all document-only roots.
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

    /// Plan commands to paste a captured authored copy bundle onto any target
    /// page/breakpoint, remapping element UUIDs and HTML `#id`s and bringing
    /// along scoped CSS rules.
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

    /// Plan the paste side of a checked, atomic Cut. A document-only move keeps
    /// its layer hook UUIDs; a duplicate always allocates new ones.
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

    fn plan_authored_clipboard(
        &self,
        bundle: &serde_json::Value,
        target_page_id: Uuid,
        target_size_id: Uuid,
        target_parent_id: Option<Uuid>,
        offset: [f64; 2],
        preserve_document_ids: bool,
    ) -> Result<(Vec<crate::Command>, Vec<Uuid>)> {
        ensure(offset.iter().all(|value| value.is_finite()), "A clipboard move needs finite coordinates.")?;
        let mut bundle: AuthoredCopyBundle = serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The copied artwork could not be read. Copy it again.".into()))?;
        ensure(!bundle.items.is_empty(), "There is no copied artwork to paste.")?;
        // Skip exact pictures the destination already owns. In particular,
        // the live Alt-drag plan cannot carry independent asset insertions.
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
            // A logical group's paint roots may have different untagged
            // wrappers. In-place duplicate stays in each exact parent,
            // after that parent's last selected root. Never flatten them into
            // a different container without a checked contextual transfer.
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
        // Materialize older clipboard records directly into document markup.
        // A picture may arrive in the same transaction, so render from a
        // scratch asset view without changing the live destination.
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
            // For source-only layers a pure offset needs no approximated rectangle:
            // only the coordinate difference is used by the placement helper.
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
                Some(raw_html) => remap_copied_html(&raw_html, uuid_map, html_id_map),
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
                    // Generated indentation is not part of the copied subtree.
                    // Keep the destination's existing whitespace exactly.
                    fragment.trim().to_owned()
                }
            };
            let group_parent_key=grouped_parent_keys.get(&item.source_id).copied();
            let after_source = if has_groups {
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
            insert_pasted_html_snippet(&mut next_code.html, &snippet, after_source, target_parent_id);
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
                let remapped = crate::document_stack::remap_stack_copy_for_destination(rule,uuid_map,&next_code.html)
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
                for rule in &item.shared_css {
                    let trimmed = rule.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if pure_markup {
                        // A normal paste after deleting the final consumer may need the
                        // captured class rule back. A still-live rule for one of its classes
                        // wins; never paste stale source back on top of it.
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
                            // A class carried from a different layout must not restyle
                            // existing destination artwork that happens to share its name.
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
            // Decide against the assembled destination. A sibling or media
            // rule can make the same hook a real box in one layout and a
            // marker in another; a partial DOM cannot answer that question.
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
                // Keep the copied default and class rules local to its root
                // if both recovered fragments are restored later.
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
        for id in &dom_before {
            let selector = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
            let matched = dom.select(&selector);
            let [node] = matched.nodes() else {
                return Err(Error("A layer has an ambiguous document hook.".into()));
            };
            let parent = node.parent().ok_or_else(|| Error("This layer has no document parent.".into()))?.id;
            ensure(actual_parent.is_none_or(|other| other == parent),
                "Reorder only layers that share the same HTML parent.")?;
            actual_parent = Some(parent);
        }
        let mut slices = BTreeMap::new();
        for slice in crate::focused_page_html(&before.html, &dom_before) {
            let start = slice.element.as_ptr() as usize - before.html.as_ptr() as usize;
            slices.insert(slice.id, (start..start + slice.element.len(), slice.element));
        }
        ensure(slices.len() == dom_before.len(), "Reordering would rewrite surrounding HTML.")?;
        let mut transaction = crate::DocTransaction::begin(&before);
        // Replace fixed sibling slots in reverse byte order. Untracked DOM,
        // comments, scripts, CSS and listener selector IDs are left intact.
        for (old, new) in dom_before.iter().zip(&dom_after).rev() {
            if old != new {
                let (span, expected) = &slices[old];
                transaction.replace_html(span.clone(), expected, slices[new].1)?;
            }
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

    /// Prepare a single checked source edit for an artwork transform. The
    /// matrix is relative to the existing computed transform and CSS pivot.
    /// Keep the authored transform list (including variables) instead of
    /// replacing it with the editor's projected layer style.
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
        ensure(expected == targets && sibling.is_none_or(|id| targets.contains(&id) && !rects.contains_key(&id)),
            "The destination changed before the drop.")?;
        let moved: Vec<_> = index.document_order().iter().copied().filter(|id| rects.contains_key(id)).collect();
        ensure(!moved.is_empty() && moved.len() == rects.len(),
            "Choose layers in this layout before dropping them.")?;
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
            in_stack = display.as_ref().is_some_and(|value| matches!(value.trim(), "flex" | "inline-flex"))
                && destination.is_some_and(|entry| matches!(entry.editor_kind.as_deref(), Some("group" | "stack")));
            in_grid = display.as_ref().is_some_and(|value| matches!(value.trim(), "grid" | "inline-grid"))
                && destination.is_some_and(|entry| matches!(entry.editor_kind.as_deref(), Some("group" | "grid")));
            let free_group = css(id, "position").is_some_and(|value| matches!(value.trim(), "relative" | "absolute" | "fixed"))
                && display.as_ref().is_none_or(|value| matches!(value.trim(), "block" | "flow-root"));
            ensure(!subtree.contains(&id) && !index.locked_by_ancestry(id)
                && components.binding(id).is_none() && (in_stack || in_grid || free_group),
                "Drop into an unlocked Group, Stack or Grid outside the moving layers.")?;
            if in_stack || in_grid {
                ensure(targets.iter().filter(|id| !subtree.contains(id)).all(|id|
                    css(*id, "order").is_none_or(|value| value.trim() == "0")),
                    "This container has a custom CSS order. Reorder its layers in Code.")?;
            }
            if in_grid {
                ensure(css(id, "grid-auto-flow").is_none_or(|value| value.trim() == "row")
                    && targets.iter().filter(|id| !subtree.contains(id)).all(|id|
                        GRID_PLACEMENT.iter().all(|key|
                            css(*id, key).is_none_or(|value| value.trim() == "auto"))),
                    "This Grid has custom cell placement. Reorder its layers in Code.")?;
            }
        }
        // Align with the same lexical and cascade preservation used by Group and Ungroup.
        let original_count = index.document_order().len();
        let (cascade, stationary) = AuthoredCascadeSnapshot::capture(
            &before, width, index.document_order().iter().copied().collect(),
        ).partition(&subtree);
        let mut next = (*before).clone();
        for id in &moved {
            next.html = crate::code_index::reparent_authored_element(&next.html, *id, parent, sibling)?
                .ok_or_else(|| Error("The destination cannot receive these layers without rewriting their markup.".into()))?;
        }
        let parsed = crate::LayerIndex::parse(&next.html)?;
        let actual = if let Some(id) = parent {
            parsed.get(id).ok_or_else(|| Error("The destination group was lost during the drop.".into()))?.children.as_slice()
        } else { parsed.roots() };
        let mut order: Vec<_> = expected.into_iter().filter(|id| !rects.contains_key(id)).collect();
        let position = sibling.and_then(|id| order.iter().position(|child| *child == id)).unwrap_or(order.len());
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
        for &id in &moved {
            set_document_structure_rect(&mut next, id, rects[&id], in_stack || in_grid);
            if in_stack || in_grid {
                // Use the requested normal-flow order, never the previous
                // container's order or explicit grid cells.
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
        for id in moved {
            let matching = declarations.get(&id).is_some_and(|styles| {
                let value = |key| styles.get(key).map(|s| crate::css_ast::strip_css_important(s).trim());
                let near = |key, expected: f64| value(key)
                    .and_then(|s| s.strip_suffix("px")).and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(|px| (px - expected).abs() < 0.001)
                    || (expected.abs() < 0.001 && value(key) == Some("0"));
                let rect = rects[&id];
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
        self.commit_layout_document(page, size, &before, transaction)
    }

    pub(crate) fn structure_document_layers(
        &mut self, page: Uuid, size: Uuid, edit: crate::DocumentStructure,
    ) -> Result<()> {
        use crate::DocumentStructure;
        let edit = match edit {
            DocumentStructure::Reparent { parent, before, next, rects } =>
                return self.reparent_document_layers(page, size, parent, before, next, rects),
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
            // Ordinary Group is purely organizational (metadata-only logical
            // membership): never insert a DOM hook or CSS rule, so sibling
            // selectors (`:nth-child`, `div::before`), flex/grid auto-placement,
            // JS child indices, and painted pixels stay byte-for-byte identical.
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
            DocumentStructure::Reparent { .. } => unreachable!("handled as a separate transaction"),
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
        for &id in &ids {
            let matched = actual_dom.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
            let [node] = matched.nodes() else {
                return Err(Error("A selected layer has an ambiguous document hook.".into()));
            };
            let parent = node.parent().ok_or_else(|| Error("This layer has no document parent.".into()))?;
            real_parents.insert(parent.id);
        }
        ensure(real_parents.len() == 1,
            "Group only layers that are siblings in the actual document.")?;
        let mask = document_subtree_ids(&index, &ids)?;
        ensure(mask.iter().copied().chain([group_id]).all(|id| !index.locked_by_ancestry(id)),
            "Unlock the selected artwork before grouping or ungrouping it.")?;
        // Structural selectors can affect any tagged layer, not just the
        // branches we wrap. :has() can even change a distant sibling of the
        // parent. Take one snapshot; evaluate changed and untouched layers
        // separately without recompiling their shared author stylesheet.
        let compared = index.document_order().iter().copied()
            .filter(|id| *id != group_id).collect();
        let (cascade, stationary) =
            AuthoredCascadeSnapshot::capture(&before, width, compared).partition(&mask);
        let destination_parent;

        if ungroup {
            let group = index.get(group_id)
                .ok_or_else(|| Error("This group no longer exists.".into()))?;
            let group_node = actual_dom.select(&format!(r#"[data-d="{group_id}"]"#));
            ensure(group_node.nodes().first().is_some_and(|node| {
                node.attr("data-d-group").is_some()
            }), "Only a group created in the editor can be ungrouped.")?;
            ensure(group.children == ids && original_parent == Some(group_id),
                "Measure every child before ungrouping this layer.")?;
            destination_parent = group.parent;
            ensure(crate::code_index::unwrap_authored_group_in_code(&mut next.html, group_id),
                "This group cannot be unwrapped without rewriting its authored document.")?;
            if let Some(cleaned) = crate::code_index::clean_removed_code(
                &before, Some(next.html.clone()), &BTreeSet::from([group_id]),
            ) {
                next = cleaned;
            }
            cascade.preserve_after_reparent(&mut next);
            for &id in &ids {
                set_document_structure_rect(&mut next, id, rects[&id], false);
            }
        } else {
            ensure(ids.len() > 1 && index.get(group_id).is_none(),
                "Choose two or more layers and a new group ID.")?;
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
            // Mark only the generated wrapper; never infer a whole group from an authored div.
            let marker = format!(r#"<div data-d="{group_id}""#);
            next.html = next.html.replacen(&marker, &format!(r#"{marker} data-d-group="{}""#,
                if stack { "stack" } else { "group" }), 1);
            cascade.preserve_after_reparent(&mut next);
            set_document_structure_rect(&mut next, group_id, bounds, false);
            if stack {
                crate::page_code::patch_inspector_css(&mut next.css, group_id, BTreeMap::from([
                    ("display".into(), Some("flex".into())),
                    ("flex-direction".into(), Some("column".into())),
                    ("align-items".into(), Some("flex-start".into())),
                    ("width".into(), Some("max-content".into())),
                    ("height".into(), Some("max-content".into())),
                ]));
            }
            for &id in &ids {
                let rect = rects[&id];
                set_document_structure_rect(&mut next, id, Rect {
                    x: rect.x - bounds.x, y: rect.y - bounds.y, ..rect
                }, stack);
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

// Untagged author markup cannot receive a scoped editor override. If a
// structural selector gains or loses one of those elements, leave the
// document untouched instead of silently repainting the authored content.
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

/// Snapshot the scoped layer paint without rewriting shared authored rules.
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
                    // The inspector writer supplies its own !important suffix.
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
                    // Restoring resting declarations uses inspector !important
                    // rules. A regular restored pseudo rule would then look
                    // correct in the resolver but never paint in Chromium.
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

struct AuthoredContent {
    editor_kind: Option<String>,
    text: Option<String>,
    address: Option<Option<String>>,
    image_src: Option<Option<String>>,
    input_type: Option<InputType>,
    select: Option<(Vec<String>, String)>,
}

/// Refresh existing compatibility entries after a raw authored code edit.
/// A missing attribute is legacy data, not an instruction to unlock a layer.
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
    /// Actual border box at edit time (zero-origin in the element's parent
    /// axes). Only needed by a model-free document geometry patch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_before: Option<Rect>,
    /// Revision-scoped CEF container geometry used by the document inspector
    /// to resolve the same resting style that the user actually edited.
    /// This is an edit input, never stored in the document.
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
            style.validate()?;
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

/// Derives auto-fit `ElementKind::Group` bounds bottom-up from surviving children
/// while preserving each child's world position. Fixed-size containers (`Box`, etc.)
/// are left untouched so their authored dimensions never shrink (DES-273).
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
        // Preserve every surviving child's world position even when the group is rotated:
        // shift the group's rotation pivot (its center) by R(rotation) * local_center_delta.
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
    // Ephemeral current browser world-to-containing-block linear basis,
    // never part of the Cut source-content equality or persisted artwork.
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

/// Identify each exact DOM parent by the last selected hook inside it.
/// The receipt contains only layer IDs, not fragile parser node identifiers.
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
                if arm_trimmed.is_empty() {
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

    // Bring along any @keyframes referenced by the extracted rules.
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
                        // Preserve the actual namespace (e.g. xlink:href on SVG <use>).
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

/// Rewrite only CSS local-fragment URLs; #abc can also be a perfectly valid colour
/// and CSS strings/comments containing `url(...)` are not references.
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
        if !source.trim_start().starts_with('@') {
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

fn insert_pasted_html_snippet(
    html: &mut String,
    snippet: &str,
    after_source_id: Option<Uuid>,
    target_parent_id: Option<Uuid>,
) {
    // Do not leave synthetic whitespace text nodes on either side of a
    // pasted subtree. Removing the exact subtree must recover the original
    // surrounding HTML, including white-space-sensitive authored content.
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

/// A bare selector in @scope matches descendants but not the scope root.
/// Keep the descendant arm and explicitly opt the matching pasted root in.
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
                if arm.is_empty() {
                    continue;
                }
                // ::before/after etc. cannot go inside :is().
                let (subject, pseudo) = arm.find("::")
                    .map(|at| arm.split_at(at))
                    .unwrap_or((arm, ""));
                out.push_str(&format!(", :scope:is({subject}){pseudo}"));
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
        // Duplicating the child within its original Stack retains the
        // removable modifier; copying it elsewhere must not target that parent.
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
        // The legacy delete primitive must still preserve author source
        // bytes before the ordinary editor's checked ownership promotion.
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

        // Add a second breakpoint on page1 and a second page (with no code yet).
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

        // 1. Multi-select copy of card (with nested heading + SVG icon button) + nav link
        //    on a page containing <style>, <script>, <form>, desegnos-properties, and :hover.
        let bundle = project
            .capture_authored_copy(&[(page1, size1, card_id), (page1, size1, nav_link_id)])
            .unwrap()
            .expect("authored copy bundle");

        // 2. Duplicate onto same layout.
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
        // Remapped #cta-btn:hover rule should be present with the new ID suffix.
        let suffix = &new_card_id.simple().to_string()[..6];
        assert!(code1.html.contains(&format!("id=\"hero-card-{suffix}\"")));
        assert!(code1.css.contains(&format!("#hero-card-{suffix}")));
        assert!(code1.css.contains(&format!("#cta-btn-{suffix}:hover")));

        // 3. Paste onto another page (page2, which starts with code: None).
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
        // Cross-page paste brings along scoped class rules, inline <style> class rules, @media, and @keyframes.
        assert!(code2.css.contains(".card { border-radius: 12px; }"));
        assert!(code2.css.contains(".inline-accent"));
        assert!(code2.css.contains("@media (max-width: 600px)"));
        assert!(code2.css.contains("@keyframes pulse"));

        // 4. Paste onto another breakpoint (mobile on page1).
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

        // 1. Unresized text box grows width and height to fit longer text.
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

        // 2. Manually resize width: subsequent text edit keeps width fixed, still refits height.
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

        // 3. Manually resize both width and height: text edit leaves both unchanged.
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

        // 1. Deleting the outermost child shrinks the auto-fit group to [a, b].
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

        // 2. Moving/resizing a surviving child expands the auto-fit group to match.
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

        // 3. Undo restores each step cleanly.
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

        // 4. Fixed-size Box container does NOT shrink when its child is deleted.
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

        // Delete outermost right child c3.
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
}
