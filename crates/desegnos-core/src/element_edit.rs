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
                find_element(&size.elements, id).map(|element| (page, size, element))
            })
        })
    }

    pub fn element_mut(&mut self, id: Uuid) -> Option<&mut Element> {
        let (page, size) = self.stored_layout_owner(id)?;
        find_element_mut(&mut self.page_mut(page).ok()?.size_mut(size)?.elements, id)
    }

    fn stored_layout_owner(&self, id: Uuid) -> Option<(Uuid, Uuid)> {
        self.element_with_size(id)
            .map(|(page, size, _)| (page.id, size.id))
    }

    pub(crate) fn layout_owner(&self, id: Uuid) -> Option<(Uuid, Uuid)> {
        self.stored_layout_owner(id)
            .or_else(|| self.stored_layout_owner(link_location(self, id)?.instance))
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
                .is_some_and(|size| find_element(&size.elements, id).is_some())
            {
                continue;
            }
            let (owner_page, owner_size) = self
                .layout_owner(id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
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
        Ok(&mut self
            .page_mut(page_id)?
            .size_mut(size)
            .expect("validated layout")
            .elements)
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
        let html = self.visible_insertion_html(page_id, size_id, parent_id, index, &elements)?;
        self.insert_elements(page_id, parent_id, index, elements, picture_data_uri, Some(size_id))?;
        if let Some(html) = html {
            self.page_mut(page_id)?.size_mut(size_id).expect("validated layout")
                .code.as_mut().expect("authored above").html = html;
            let current_code = self
                .page(page_id)?
                .size(size_id)
                .expect("validated layout")
                .code
                .as_ref()
                .expect("authored above")
                .clone();
            let (materialized, count) = crate::web_codegen::materialize_model_slots(
                self,
                page_id,
                size_id,
                &current_code,
            );
            if count > 0 {
                self.page_mut(page_id)?
                    .size_mut(size_id)
                    .expect("validated layout")
                    .code = Some(materialized.into());
            }
        }
        Ok(())
    }

    fn visible_insertion_html(
        &self, page_id: Uuid, size_id: Uuid, parent_id: Option<Uuid>, index: usize,
        elements: &[Element],
    ) -> Result<Option<String>> {
        let layout = self.page(page_id)?.size(size_id).expect("validated layout");
        layout.code.as_ref().filter(|code| !code.html.trim().is_empty())
            .map(|code| {
                let mut parents = Vec::new();
                let siblings = if let Some(parent_id) = parent_id {
                    let mut nodes = layout.elements.as_slice();
                    for index in path_to_element(nodes, parent_id).ok_or_else(|| Error("This box no longer exists.".into()))? {
                        let parent = &nodes[index];
                        parents.push(parent.id);
                        nodes = &parent.children;
                    }
                    parents.reverse();
                    nodes
                } else {
                    layout.elements.as_slice()
                };
                crate::code_index::insert_model_slots(
                    &code.html,
                    &parents,
                    &siblings.iter().skip(index).map(|element| element.id).collect::<Vec<_>>(),
                    &elements.iter().map(|element| element.id).collect::<Vec<_>>(),
                )
            }).transpose().map(Option::flatten)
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
        for (mut patch, size) in patches.into_iter().zip(targets) {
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
                        .and_then(|layout| find_element(&layout.elements, id))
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
                    && let Some(after) = find_element(&layout.elements, id).map(|element| element.rect)
                    && let Some(code) = layout.code.as_mut().filter(|code| !code.html.trim().is_empty())
                {
                    crate::authored_geometry::place(code, id, before, after)?;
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
                        let Some(code) = layout.code.as_mut().filter(|code| !code.html.trim().is_empty()) else { continue; };
                        let mut instances = Vec::new();
                        collect_link_instances(&layout.elements, location.definition, &mut instances);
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
            let target = find_element_mut(&mut layout.elements, patch.id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            let id = patch.id;
            let before = target.rect;
            let content = AuthoredContent::for_patch(target, &patch, image_path);
            let authored_style = if (patch.style.is_some() || patch.layout.is_some()
                || patch.rotation.is_some() || patch.visible.is_some())
                && let Some(code) = layout.code.as_ref().filter(|code| !code.html.trim().is_empty())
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
            let layout_width = layout.width as f64;
            patch.apply(target)?;
            if target.kind == ElementKind::Text
                && !has_explicit_rect
                && (old_text.as_deref() != Some(target.text.as_str())
                    || old_text_style.as_ref() != Some(&target.style.text_style))
            {
                let available_width = (layout_width - target.rect.x).max(0.0);
                crate::text_layout::refit_text_element_rect(target, available_width);
            }
            if let Some(code) = layout.code.as_mut().filter(|code| !code.html.trim().is_empty()) {
                crate::authored_geometry::place(code, id, before, target.rect)?;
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
        Ok((!touched_linked && !added_picture).then_some(single_size).flatten())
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

    fn detach_instance(&mut self, instance: Uuid) -> Result<()> {
        let mut concrete = self
            .element(instance)
            .map(|(_, element)| resolve_element(self, element))
            .ok_or_else(|| Error("This linked layer no longer exists.".into()))?;
        concrete.link = None;
        let element = self
            .element_mut(instance)
            .ok_or_else(|| Error("This linked layer no longer exists.".into()))?;
        *element = concrete;
        Ok(())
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

    pub(crate) fn unlink_elements(&mut self, ids: Vec<Uuid>) -> Result<()> {
        ensure(!ids.is_empty(), "Select a linked layer to unlink.")?;
        let link_index = (ids.len() > 1 && !self.linked.is_empty())
            .then(|| link_location_index(self));
        let mut instances: Vec<Uuid> = Vec::new();
        for id in &ids {
            let location = match &link_index {
                Some(index) => index.get(id).cloned(),
                None => link_location(self, *id),
            };
            if let Some(location) = location
                && !instances.contains(&location.instance)
            {
                instances.push(location.instance);
            }
        }
        ensure(!instances.is_empty(), "These layers are not linked.")?;
        for instance in instances {
            self.detach_instance(instance)?;
        }
        Ok(())
    }

    pub(crate) fn delete_linked_definition(&mut self, id: Uuid) -> Result<()> {
        ensure(
            self.linked.contains_key(&id),
            "This linked element no longer exists.",
        )?;
        let mut instances = Vec::new();
        for page in &self.pages {
            for size in &page.sizes {
                collect_link_instances(&size.elements, id, &mut instances);
            }
        }
        for instance in instances {
            self.detach_instance(instance)?;
        }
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
                    .any(|size| tree_has_link(&size.elements, id))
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
            let definition = match existing {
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
                    resolve_elements(self, &layout.elements)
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
            let mut path = path_to_element(&layout.elements, movement.id).expect("stored layer");
            path.pop();
            let parent = path.iter().fold(None::<&Element>, |parent, &index| {
                let children = parent.map_or(layout.elements.as_slice(), |p| &p.children);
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
            let path = parent.map(|id| path_to_element(&layout.elements, id).expect("stored parent"));
            let siblings = container_mut(&mut layout.elements, path.as_deref().unwrap_or_default());
            let before: Vec<_> = siblings.iter().map(|element| element.id).collect();
            let mut after: Vec<_> = before.iter().copied().filter(|id| !picked.contains(id)).collect();
            for movement in moves {
                after.insert(movement.index.min(after.len()), movement.id);
            }
            if before == after {
                continue;
            }
            if let Some(code) = layout.code.as_mut().filter(|c| !c.html.trim().is_empty())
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
                    let parent_element = self
                        .element(parent)
                        .map(|(_, element)| element)
                        .ok_or_else(|| Error("The destination box no longer exists.".into()))?;
                    ensure(
                        parent_element.kind.holds_children() && parent_element.link.is_none(),
                        "Only an unlinked box or group can receive a moved layer.",
                    )?;
                    ensure(
                        parent != element.id && find_element(&element.children, parent).is_none(),
                        "A layer cannot be moved into itself.",
                    )?;
                }
                let old = self.page(source.0)?.size(source.1).expect("validated layout");
                let path = path_to_element(&old.elements, movement.id).expect("selected stored layer");
                let (&index, parent_path) = path.split_last().expect("nonempty element path");
                let mut parents = Vec::new();
                let mut nodes = &old.elements[..];
                for &step in parent_path {
                    parents.push(nodes[step].id);
                    nodes = &nodes[step].children;
                }
                let old_parent = parents.last().copied();
                let structural = crosses_layout || old_parent != movement.to_parent_id
                    || index != movement.index.min(nodes.len().saturating_sub(1));
                let mut project_insert = structural;
                let mut reparent_authored = false;
                if structural && let Some(code) = old.code.as_ref().filter(|code| !code.html.trim().is_empty()) {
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
                stored.push((movement, source, size, structural, project_insert, reparent_authored, parent_changed));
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
        for (movement, source, size, structural, project_insert, reparent_authored, parent_changed) in stored {
            let layout = self.page_mut(source.0)?.size_mut(source.1).expect("validated layout");
            let mut element = remove_element(&mut layout.elements, movement.id)
                .ok_or_else(|| Error("This layer no longer exists.".into()))?;
            if let Some(code) = layout.code.as_mut().filter(|code| !code.html.trim().is_empty()) {
                if structural && !reparent_authored {
                    let mut removed = BTreeSet::new();
                    collect_ids(std::slice::from_ref(&element), &mut removed);
                    let mut retained = BTreeSet::new();
                    collect_ids(&layout.elements, &mut retained);
                    let html = crate::code_index::remove_authored_elements(&code.html, &removed, &retained)?;
                    if let Some(cleaned) = crate::code_index::clean_removed_code(code, html, &removed) {
                        *code = cleaned.into();
                    }
                } else if !structural {
                    crate::authored_geometry::place(code, element.id, element.rect, movement.rect)?;
                }
            }
            element.rect = movement.rect;
            let destination = (movement.to_page_id, size);
            if source != destination {
                let mut ids = BTreeSet::new();
                collect_ids(std::slice::from_ref(&element), &mut ids);
                moved_to.extend(ids.into_iter().map(|id| (id, destination)));
            }
            lifted.push((movement, size, element, project_insert, reparent_authored, parent_changed));
        }
        for (movement, size, element, project_insert, reparent_authored, parent_changed) in lifted {
            let moved_id = element.id;
            let elements = vec![element];
            let html = if project_insert {
                self.visible_insertion_html(movement.to_page_id, size, movement.to_parent_id, movement.index, &elements)?
            } else {
                None
            };
            self.insert_original_elements(movement.to_page_id, movement.to_parent_id, movement.index, elements, Some(size))?;
            if reparent_authored {
                let layout = self.page_mut(movement.to_page_id)?.size_mut(size).expect("validated layout");
                let next_sibling = {
                    let path = movement
                        .to_parent_id
                        .and_then(|pid| path_to_element(&layout.elements, pid));
                    let siblings = container_mut(&mut layout.elements, path.as_deref().unwrap_or_default());
                    siblings
                        .iter()
                        .position(|el| el.id == moved_id)
                        .and_then(|pos| siblings.get(pos + 1))
                        .map(|el| el.id)
                };
                if let Some(code) = layout.code.as_mut().filter(|c| !c.html.trim().is_empty())
                    && let Some(reparented) = crate::code_index::reparent_authored_element(
                        &code.html,
                        moved_id,
                        movement.to_parent_id,
                        next_sibling,
                    )?
                {
                    code.html = reparented;
                    if parent_changed {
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
                                f64::from(layout.width),
                            );
                            ensure(
                                !is_abs,
                                "This layer is positioned by a shared or custom CSS selector. Reparent it in Code so its position stays intact.",
                            )?;
                        }
                    }
                }
            } else if let Some(html) = html {
                self.page_mut(movement.to_page_id)?.size_mut(size).expect("validated layout")
                    .code.as_mut().expect("authored layout").html = html;
                let current_code = self
                    .page(movement.to_page_id)?
                    .size(size)
                    .expect("validated layout")
                    .code
                    .as_ref()
                    .expect("authored layout")
                    .clone();
                let (materialized, count) = crate::web_codegen::materialize_model_slots(
                    self,
                    movement.to_page_id,
                    size,
                    &current_code,
                );
                if count > 0 {
                    self.page_mut(movement.to_page_id)?
                        .size_mut(size)
                        .expect("validated layout")
                        .code = Some(materialized.into());
                }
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

    fn plan_element_removal(
        &self, layout: &crate::PageSize, ids: &[Uuid],
    ) -> Result<(BTreeSet<Uuid>, Option<crate::PageCode>)> {
        let mut deleted = BTreeSet::new();
        for &id in ids {
            let element = find_element(&layout.elements, id)
                .ok_or_else(|| Error("Choose the entire linked element to remove it.".into()))?;
            if layout.code.is_some() && !deleted.contains(&id) {
                collect_resolved_ids(self, std::slice::from_ref(element), &mut deleted);
            } else {
                deleted.insert(id);
            }
        }
        let code = if let Some(code) = &layout.code {
            let mut retained = BTreeSet::new();
            collect_resolved_ids(self, &layout.elements, &mut retained);
            retained.retain(|id| !deleted.contains(id));
            let html = crate::code_index::remove_authored_elements(&code.html, &deleted, &retained)?;
            crate::code_index::clean_removed_code(code, html, &deleted)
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
        let Some(code) = &layout.code else { return Ok(None) };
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
        collect(&layout.elements, None, page_id, size_id, &deleted, &mut insertions, &mut ids);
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
            page_id, size_id, html: crate::CodeDraft { expected: expected.html, text: code.html.clone() },
            css: cut_draft(&code.css, expected.css),
            js: cut_draft(&code.js, expected.js),
            insertions, pictures,
        }))
    }

    /// Capture one or more authored (or mixed) layer subtrees for copy/duplicate
    /// across the same layout, other pages, or other breakpoints.
    pub fn capture_authored_copy(
        &self,
        targets: &[(Uuid, Uuid, Uuid)],
    ) -> Result<Option<serde_json::Value>> {
        if targets.is_empty() {
            return Ok(None);
        }
        let mut items = Vec::new();
        let mut picture_ids = BTreeSet::new();
        let mut any_authored = false;

        for &(page_id, size_id, root_id) in targets {
            let layout = self
                .page(page_id)?
                .size(size_id)
                .ok_or_else(|| Error("This layout no longer exists.".into()))?;
            let Some(element) = find_element(&layout.elements, root_id) else {
                continue;
            };
            crate::project_assets::collect_element_pictures(
                std::slice::from_ref(element),
                &mut picture_ids,
            );
            let subtree_ids = self.element_subtree_ids(root_id);
            let mut markup = None;
            let mut html_ids = Vec::new();
            let mut instance_css = Vec::new();
            let mut shared_css = Vec::new();
            let mut js_listeners = Vec::new();

            if let Some(code) = layout
                .code
                .as_ref()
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
                    markup = Some(node.html().to_string());
                    let mut id_set = BTreeSet::new();
                    let mut class_set = BTreeSet::new();
                    collect_dom_hooks(node, &mut id_set, &mut class_set);
                    html_ids = id_set.iter().cloned().collect();
                    js_listeners = crate::authored_geometry::capture_element_js_listeners(
                        &code.js,
                        &html_ids,
                    );

                    let mut css_sources = vec![code.css.as_str()];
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
                            &class_set,
                            &mut instance_css,
                            &mut shared_css,
                        );
                    }
                }
            }

            items.push(AuthoredCopyItem {
                source_page: page_id,
                source_size: size_id,
                source_id: root_id,
                element: element.clone(),
                markup,
                html_ids,
                instance_css,
                shared_css,
                js_listeners,
            });
        }

        if !any_authored || items.is_empty() {
            return Ok(None);
        }

        let pictures: BTreeMap<Uuid, String> = picture_ids
            .into_iter()
            .filter_map(|id| self.picture_uri(id).map(|uri| (id, uri.to_string())))
            .collect();
        ensure(
            pictures.len() <= crate::limits::MAX_IMPORTED_PICTURES
                && pictures.values().map(String::len).sum::<usize>()
                    <= crate::limits::MAX_IMPORTED_PICTURE_TOTAL,
            "Copy fewer pictures at a time.",
        )?;

        let bundle = AuthoredCopyBundle { items, pictures };
        serde_json::to_value(bundle)
            .map(Some)
            .map_err(|e| Error(format!("Could not serialize copied artwork: {e}")))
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
        let bundle: AuthoredCopyBundle = serde_json::from_value(bundle.clone())
            .map_err(|_| Error("The copied artwork could not be read. Copy it again.".into()))?;
        ensure(!bundle.items.is_empty(), "There is no copied artwork to paste.")?;

        let target_layout = self
            .page(target_page_id)?
            .size(target_size_id)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let had_code = target_layout.code.is_some();
        let original_code = target_layout.code.clone();
        let mut next_code = original_code.as_deref().cloned().unwrap_or_else(|| {
            crate::generate_layout_code(self, target_page_id, target_size_id).unwrap_or_else(|_| {
                crate::PageCode {
                    html: "<!doctype html><html><body><main></main></body></html>\n".into(),
                    css: String::new(),
                    js: String::new(),
                }
            })
        });

        let mut used_html_ids = collect_all_html_ids(&next_code.html);
        let mut pasted_elements = Vec::with_capacity(bundle.items.len());
        let mut pasted_root_ids = Vec::with_capacity(bundle.items.len());

        for item in bundle.items {
            let same_layout =
                item.source_page == target_page_id && item.source_size == target_size_id;
            let mut element = item.element;
            let mut uuid_map = BTreeMap::new();
            renew_copied_element_ids(&mut element, &mut uuid_map);
            let new_root_id = element.id;
            let before_rect = element.rect;
            element.rect.x += offset;
            element.rect.y += offset;

            let mut html_id_map = BTreeMap::new();
            let suffix = new_root_id.simple().to_string();
            let short = &suffix[..6];
            for old_id in &item.html_ids {
                let mut candidate = format!("{old_id}-{short}");
                let mut n = 2usize;
                while used_html_ids.contains(&candidate) {
                    candidate = format!("{old_id}-{short}-{n}");
                    n += 1;
                }
                used_html_ids.insert(candidate.clone());
                html_id_map.insert(old_id.clone(), candidate);
            }

            let has_markup = item.markup.is_some();
            let snippet = match item.markup {
                Some(raw_html) => remap_copied_html(&raw_html, &uuid_map, &html_id_map),
                None => format!(r#"<template data-desegnos-model="{new_root_id}"></template>"#),
            };
            insert_pasted_html_snippet(
                &mut next_code.html,
                &snippet,
                same_layout.then_some(item.source_id),
                target_parent_id,
            );

            for rule in &item.instance_css {
                let remapped = remap_copied_css(rule, &uuid_map, &html_id_map);
                if !remapped.trim().is_empty() {
                    append_css_block(&mut next_code.css, &remapped);
                }
            }

            if !same_layout || !had_code {
                for rule in &item.shared_css {
                    let trimmed = rule.trim();
                    if !trimmed.is_empty() && !next_code.css.contains(trimmed) {
                        append_css_block(&mut next_code.css, trimmed);
                    }
                }
            }

            if offset != 0.0 && has_markup {
                let _ = crate::authored_geometry::place(
                    &mut next_code,
                    new_root_id,
                    before_rect,
                    element.rect,
                );
            }

            for (old_id, stmt_js) in &item.js_listeners {
                if let Some(new_id) = html_id_map.get(old_id)
                    && let Some(remapped) = crate::authored_geometry::remap_element_js_listener(
                        stmt_js, old_id, new_id,
                    )
                {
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

            pasted_root_ids.push(new_root_id);
            pasted_elements.push(element);
        }

        let insert_index = match target_parent_id {
            Some(pid) => find_element(&target_layout.elements, pid)
                .map(|el| el.children.len())
                .unwrap_or(0),
            None => target_layout.elements.len(),
        };
        let insertion = crate::CanvasInsertion {
            page_id: target_page_id,
            size_id: Some(target_size_id),
            parent_id: target_parent_id,
            index: insert_index,
            elements: pasted_elements,
        };

        let commands = if let Some(existing) = original_code {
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
                html: crate::CodeDraft {
                    expected: existing.html,
                    text: next_code.html,
                },
                css: css_draft,
                js: js_draft,
                insertions: vec![insertion],
                pictures: bundle.pictures,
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

    pub(crate) fn remove_elements(&mut self, page_id: Uuid, ids: Vec<Uuid>) -> Result<()> {
        ensure(!ids.is_empty(), "Choose a layer to remove.")?;
        let size = self.edit_layout_id(page_id, None, ids.iter().copied())?;
        let layout = self.page(page_id)?.size(size).expect("validated layout");
        let (deleted, code) = self.plan_element_removal(layout, &ids)?;
        let layout = self
            .page_mut(page_id)?
            .size_mut(size)
            .expect("validated layout");
        remove_selected(&mut layout.elements, &deleted);
        if let Some(code) = code {
            layout.code = Some(code.into());
        }
        self.prune_requests();
        Ok(())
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
        let mut parent: Option<Vec<usize>> = None;
        let mut positions = Vec::with_capacity(unique.len());
        let roots = self.edit_roots_mut(page_id, None, unique.iter().copied())?;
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
        for child in &mut group.children {
            child.rect.x -= union.x;
            child.rect.y -= union.y;
        }
        let at = top + 1 - group.children.len();
        children.insert(at.min(children.len()), group);
        Ok(())
    }

    pub(crate) fn ungroup_elements(&mut self, page_id: Uuid, id: Uuid) -> Result<()> {
        let roots = self.edit_roots_mut(page_id, None, [id])?;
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
        let mut inner = group.children;
        for child in &mut inner {
            child.rect.x += origin.0;
            child.rect.y += origin.1;
            child.rotation += group.rotation;
        }
        children.splice(*index..*index, inner);
        Ok(())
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
        let element = self
            .element_mut(element_id)
            .ok_or_else(|| Error("This layer no longer exists.".into()))?;
        element.meta.context = context;
        Ok(())
    }
}

fn inspector_changes(old: BTreeMap<String, String>, new: BTreeMap<String, String>) -> BTreeMap<String, Option<String>> {
    old.keys().chain(new.keys()).filter(|name| old.get(*name) != new.get(*name))
        .map(|name| (name.clone(), new.get(name).cloned())).collect()
}

struct AuthoredContent {
    text: Option<String>,
    address: Option<Option<String>>,
    image_src: Option<Option<String>>,
    input_type: Option<InputType>,
    select: Option<(Vec<String>, String)>,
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

    fn changed(&self) -> bool {
        self.text.is_some() || self.address.is_some() || self.image_src.is_some()
            || self.input_type.is_some() || self.select.is_some()
    }

    fn apply(&self, code: &mut crate::PageCode, id: Uuid) -> Result<()> {
        if !self.changed() {
            return Ok(());
        }
        crate::code_index::sync_authored_content(code, id, crate::code_index::AuthoredContentEdit {
            text: self.text.as_deref(),
            address: self.address.as_ref().map(|value| value.as_deref()),
            image_src: self.image_src.as_ref().map(|value| value.as_deref()),
            input_type: self.input_type,
            select: self.select.as_ref().map(|(options, value)| (options.as_slice(), value.as_str())),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElementPatch {
    pub id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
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
    fn walk(elements: &[Element], used: &mut BTreeMap<String, u32>) {
        for element in elements {
            if let Some(name) = &element.name {
                let name = name.trim();
                let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
                if digits > 0 {
                    let (base, number) = name.split_at(name.len() - digits);
                    if let Some(base) = base.strip_suffix(' ')
                        && let Ok(number) = number.parse::<u32>()
                    {
                        used.entry(base.to_string())
                            .and_modify(|seen| *seen = (*seen).max(number))
                            .or_insert(number);
                    }
                }
            }
            walk(&element.children, used);
        }
    }
    let mut used = BTreeMap::new();
    for page in &project.pages {
        for size in &page.sizes {
            walk(&size.elements, &mut used);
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
    element: Element,
    markup: Option<String>,
    html_ids: Vec<String>,
    instance_css: Vec<String>,
    shared_css: Vec<String>,
    #[serde(default)]
    js_listeners: Vec<(String, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthoredCopyBundle {
    items: Vec<AuthoredCopyItem>,
    pictures: BTreeMap<Uuid, String>,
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
        for block in crate::page_code::scan_blocks(css) {
            let header = css[block.header_start..block.header_end].trim();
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
            let has_uuid = uuid_strings.iter().any(|u| header.contains(u.as_str()));
            let has_html_id = html_ids
                .iter()
                .any(|id| css_selector_has_token(header, '#', id));
            let has_class = classes
                .iter()
                .any(|cls| css_selector_has_token(header, '.', cls));
            if !has_uuid && !has_html_id && !has_class {
                continue;
            }
            let raw_rule = css[block.header_start..block.block_end].trim().to_owned();
            if has_uuid || has_html_id {
                instance_out.push(raw_rule);
            } else {
                shared_out.push(raw_rule);
            }
        }
    }

    let before_instance = instance_out.len();
    let before_shared = shared_out.len();
    walk(
        css,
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
            if let Some(href) = node.attr("href")
                && let Some(frag) = href.strip_prefix('#')
                && let Some(new_id) = html_id_map.get(frag)
            {
                node.set_attr("href", &format!("#{new_id}"));
            }
        }
    }
    let mut out = wrap.inner_html().to_string();
    for (old, new_id) in uuid_map {
        out = out.replace(&old.to_string(), &new_id.to_string());
    }
    out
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

fn remap_copied_css(
    css: &str,
    uuid_map: &BTreeMap<Uuid, Uuid>,
    html_id_map: &BTreeMap<String, String>,
) -> String {
    let mut out = css.to_owned();
    for (old, new_id) in uuid_map {
        out = out.replace(&old.to_string(), &new_id.to_string());
    }
    let mut ids: Vec<(&String, &String)> = html_id_map.iter().collect();
    ids.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    for (old_id, new_id) in ids {
        out = replace_css_id_token(&out, old_id, new_id);
    }
    out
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
            html.insert_str(insert_at, &format!("\n{snippet}"));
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
                html.insert_str(close, &format!("\n{snippet}\n"));
                return;
            }
        }
    }
    let lower = html.to_ascii_lowercase();
    for marker in ["</main>", "</body>", "</html>"] {
        if let Some(at) = lower.rfind(marker) {
            html.insert_str(at, &format!("\n{snippet}\n"));
            return;
        }
    }
    if !html.ends_with('\n') && !html.is_empty() {
        html.push('\n');
    }
    html.push_str(snippet);
    html.push('\n');
}

fn append_css_block(css: &mut String, block: &str) {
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
        project.pages[0].sizes[0].elements.push(element.clone());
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
        size.code = Some((code.clone()).into());
        size.elements.extend([parent, sibling]);
        let selected = vec![(page_id, parent_id), (page_id, child_id)];
        let mut session = crate::Session::new(project).unwrap();
        session
            .execute(
                session.project().revision,
                crate::Command::DeleteItems {
                    elements: selected,
                    reference_ids: vec![],
                    pointer_ids: vec![],
                    request_ids: vec![],
                    page_ids: vec![],
                    size_ids: vec![],
                    linked_ids: vec![],
                },
            )
            .unwrap();
        let deleted = session.project().page(page_id).unwrap().base_size();
        let after_code = deleted.code.clone().unwrap();
        assert_eq!(
            deleted
                .elements
                .iter()
                .map(|element| element.id)
                .collect::<Vec<_>>(),
            [sibling_id]
        );
        assert_eq!(after_code.html, format!("{before_delete}{after_delete}"));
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
                .code
                .as_deref(),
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
                .code
                .as_ref(),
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
            .elements
            .iter()
            .map(|element| element.name.clone().unwrap())
            .collect();
        assert_eq!(names, vec!["Rectangle 1".to_string(), "Text 1".to_string()]);
        assert_eq!(project.pages[0].base_size().elements[1].label(), "Hello");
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
            project.pages[0].base_size().elements[0].name.as_deref(),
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
        project.pages[0].sizes[0].elements.push(element);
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
        page2_obj.sizes[0].elements.clear();
        page2_obj.sizes[0].code = None;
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

        project.pages[0].sizes[0].elements = vec![card, nav_link].into();
        project.pages[0].sizes[0].code = Some((crate::PageCode {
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
        }).into());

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
        assert_eq!(layout1.elements.len(), 4);
        let code1 = layout1.code.as_ref().unwrap();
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
        assert_eq!(layout2.elements.len(), 2);
        let code2 = layout2.code.as_ref().unwrap();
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
        assert_eq!(mobile_layout.elements.len(), 2);
        assert!(mobile_layout.code.as_ref().unwrap().html.contains(&format!("data-d=\"{}\"", pasted3[0])));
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
        project.pages[0].sizes[0].elements = vec![btn].into();
        project.pages[0].sizes[0].code = Some((crate::PageCode {
            html: format!(
                r#"<!doctype html><html><body><main><button data-d="{btn_id}" id="authored-button"><span>Ship it</span></button></main></body></html>"#
            ),
            css: "#authored-button{background:#e51ba9;border:0}".into(),
            js: r##"document.querySelector("#authored-button")?.addEventListener("click",()=>document.title="clicked")"##.into(),
        }).into());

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

        let code = project.page(page_id).unwrap().size(size_id).unwrap().code.as_ref().unwrap();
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
}
