use crate::{Command, DocumentPlacement, Error, PageCode, Project, Result, SharedPageCode};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub struct DocumentDragCopyPlan {
    page: Uuid,
    size: Uuid,
    measured_revision: u64,
    source: SharedPageCode,
    copied: SharedPageCode,
    roots: Vec<Uuid>,
    motion_pairs: Vec<(Uuid, Uuid)>,
}

impl Project {
    pub fn html_layer_is_direct_child_of_page_root(html: &str, id: Uuid) -> bool {
        crate::element_edit::html_node_is_direct_child_of_page_root(html, id)
    }

    pub fn prepare_document_drag_copy(
        &self,
        page: Uuid,
        size: Uuid,
        parent: Option<Uuid>,
        source_ids: &[Uuid],
    ) -> Result<DocumentDragCopyPlan> {
        self.prepare_document_drag_copy_inner(page, size, parent, source_ids, false)
    }

    pub fn prepare_document_drag_copy_to_page_root(
        &self,
        page: Uuid,
        size: Uuid,
        parent: Option<Uuid>,
        source_ids: &[Uuid],
    ) -> Result<DocumentDragCopyPlan> {
        self.prepare_document_drag_copy_inner(page, size, parent, source_ids, true)
    }

    fn prepare_document_drag_copy_inner(
        &self,
        page: Uuid,
        size: Uuid,
        parent: Option<Uuid>,
        source_ids: &[Uuid],
        to_page_root: bool,
    ) -> Result<DocumentDragCopyPlan> {
        let layout = self
            .page(page)?
            .size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let source = layout
            .document_source()
            .ok_or_else(|| Error("Alt-drag document layers from one layout at a time.".into()))?;
        let index = source.layer_index()?;
        let components = crate::DocumentComponentIndex::for_layout(self, page, size)?;
        let ids: BTreeSet<_> = source_ids.iter().copied().collect();
        if ids.is_empty()
            || ids.len() != source_ids.len()
            || source_ids.iter().any(|&id| {
                index.get(id).is_none_or(|layer| layer.parent != parent)
                    || index.locked_by_ancestry(id)
            })
        {
            return Err(Error(
                "Alt-drag unlocked sibling layers from one layout at a time.".into(),
            ));
        }
        if index.document_order().iter().copied().any(|id| {
            if components.binding(id).is_none()
                && index
                    .get(id)
                    .is_none_or(|layer| layer.editor_locked != Some(true))
            {
                return false;
            }
            let mut ancestor = Some(id);
            while let Some(id) = ancestor {
                if ids.contains(&id) {
                    return true;
                }
                ancestor = index.editor_parent(id);
            }
            false
        }) {
            return Err(Error(
                "Use Duplicate for component instances or groups containing locked layers.".into(),
            ));
        }
        let targets: Vec<_> = source_ids.iter().map(|&id| (page, size, id)).collect();
        let bundle = self
            .capture_authored_copy_with_assets(&targets, false)?
            .ok_or_else(|| Error("This artwork has no copyable document source.".into()))?;
        let ordered_source = Self::authored_clipboard_selection(&bundle);
        if ordered_source.len() != ids.len()
            || ordered_source.iter().copied().collect::<BTreeSet<_>>() != ids
        {
            return Err(Error("Alt-drag distinct complete groups or ordinary sibling layers.".into()));
        }
        let (commands, roots) = if to_page_root {
            self.plan_authored_paste_at_page_root(&bundle, page, size)?
        } else {
            self.plan_authored_paste_at(&bundle, page, size, parent, [0., 0.])?
        };
        let [
            Command::RestoreAuthoredCut {
                html,
                css,
                js,
                insertions,
                pictures,
                logical_groups,
                private_layer_metadata,
                dormant_layers,
                ..
            },
        ] = commands.as_slice()
        else {
            return Err(Error("This artwork cannot be duplicated in place.".into()));
        };
        if !insertions.is_empty() || !pictures.is_empty() || roots.len() != source_ids.len() {
            return Err(Error("This artwork cannot be duplicated in place.".into()));
        }
        let mut memberships = source.logical_groups().clone();
        memberships.extend(logical_groups.clone());
        let mut metadata = source.private_layer_metadata().clone();
        metadata.extend(private_layer_metadata.clone());
        let mut archives = source.dormant_layers().clone();
        archives.extend(dormant_layers.clone());
        let copied = SharedPageCode::new(PageCode {
            html: html.text.clone(),
            css: css
                .as_ref()
                .map_or_else(|| source.css.clone(), |draft| draft.text.clone()),
            js: js
                .as_ref()
                .map_or_else(|| source.js.clone(), |draft| draft.text.clone()),
        }).with_editor_metadata(memberships, metadata)?
            .with_dormant_layers(archives)?;

        let document = dom_query::Document::from(copied.html.as_str());
        let actual_parent = |id: Uuid| {
            let selected =
                document.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
            match selected.nodes() {
                [node] => node.parent().map(|p| p.id),
                _ => None,
            }
        };
        let width = f64::from(layout.width);
        let before_paint = source.cached_declarations_for_width(width);
        let after_paint = copied.cached_declarations_for_width(width);
        let stable_position = |styles: Option<&BTreeMap<String, String>>| {
            let value = |name| {
                styles
                    .and_then(|styles| styles.get(name))
                    .map(|value| crate::css_ast::strip_css_important(value).trim())
            };
            let anchored = |name| value(name).is_some_and(|v| v != "auto");
            matches!(value("position"), Some("absolute" | "fixed"))
                && (anchored("left") || anchored("right"))
                && (anchored("top") || anchored("bottom"))
        };
        let error = || {
            Error(
            "Use Duplicate here. Alt-drag would change layout or styling before the copy moves.".into(),
        )
        };
        let copy_index = copied.layer_index()?;
        let mut layers = Vec::new();
        let mut motion_pairs = Vec::new();
        let mut pairs: Vec<_> = ordered_source.iter().copied().zip(roots.iter().copied()).rev().collect();
        while let Some((id, copy)) = pairs.pop() {
            layers.push((id, copy));
            let boxless_marker = if let Some(members) = index.logical_members(id) {
                let remapped = copy_index.logical_members(copy)
                    .filter(|remapped| remapped.len() == members.len()).ok_or_else(error)?;
                pairs.extend(members.iter().copied().zip(remapped.iter().copied()).rev());
                let boxless = crate::document_hook_declares_no_box(source, id, width);
                if boxless != crate::document_hook_declares_no_box(&copied, copy, width) {
                    return Err(error());
                }
                boxless
            } else {
                false
            };
            if !boxless_marker {
                motion_pairs.push((id, copy));
            }
        }
        if layers.iter().any(|&(id, copy)| {
            if index.get(id).is_some_and(|e| e.virtual_group) {
                return false;
            }
            if to_page_root && ordered_source.contains(&id) {
                return copy_index.get(copy).is_none_or(|entry| entry.parent.is_some())
                    || !crate::element_edit::html_node_is_direct_child_of_page_root(&copied.html, copy);
            }
            let from = actual_parent(id);
            from.is_none() || from != actual_parent(copy)
        }) || motion_pairs.iter().any(|&(id, _)| !stable_position(before_paint.get(&id)))
            || index.document_order().iter().any(|id| before_paint.get(id) != after_paint.get(id))
        {
            return Err(error());
        }
        while let Some((id, copy)) = layers.pop() {
            let original = index.get(id).ok_or_else(error)?;
            let duplicate = copy_index.get(copy).ok_or_else(error)?;
            let original_style = before_paint.get(&id);
            let duplicate_style = after_paint.get(&copy);
            if original.children.len() != duplicate.children.len() {
                return Err(error());
            }
            if original_style != duplicate_style {
                let (Some(original_css), Some(copied_css)) = (original_style, duplicate_style)
                else {
                    return Err(error());
                };
                if original_css.len() != copied_css.len() {
                    return Err(error());
                }
                for (property, from) in original_css {
                    let to = copied_css.get(property).ok_or_else(error)?;
                    if from == to {
                        continue;
                    }
                    let own_clip = |value: &str, id| {
                        let value = crate::css_ast::strip_css_important(value).trim();
                        value
                            .strip_prefix("url(")
                            .and_then(|url| url.strip_suffix(')'))
                            .is_some_and(|url| {
                                url.trim().trim_matches(['"', '\'']) == format!("#d-clip-{id}")
                            })
                    };
                    if property != "clip-path" || !own_clip(from, id) || !own_clip(to, copy) {
                        return Err(error());
                    }
                    let path =
                        crate::document_vector_path(source, id, crate::DocumentVector::Clip)?;
                    if path.is_none()
                        || path
                            != crate::document_vector_path(
                                &copied,
                                copy,
                                crate::DocumentVector::Clip,
                            )?
                    {
                        return Err(error());
                    }
                }
            }
            layers.extend(
                original
                    .children
                    .iter()
                    .copied()
                    .zip(duplicate.children.iter().copied()),
            );
        }
        Ok(DocumentDragCopyPlan {
            page,
            size,
            measured_revision: self.revision,
            source: source.clone(),
            copied,
            roots,
            motion_pairs,
        })
    }
}

impl Project {
    pub(crate) fn commit_document_duplicate(
        &mut self,
        page: Uuid,
        size: Uuid,
        expected: &SharedPageCode,
        candidate: SharedPageCode,
    ) -> Result<()> {
        let current = self
            .page(page)?
            .size(size)
            .and_then(crate::PageSize::document_source)
            .ok_or_else(|| Error("This layout no longer contains the copied document.".into()))?
            .clone();
        if !current.same_snapshot(expected) && &current != expected {
            return Err(Error(
                "The layout changed during the drag. Try again.".into(),
            ));
        }
        let before = current.layer_index()?;
        let after = candidate.layer_index()?;
        if candidate.has_model_slots()
            || current.private_layer_metadata().iter().any(|(id,properties)| candidate.private_layer_metadata().get(id) != Some(properties))
            || candidate.private_layer_metadata().keys().any(|&id| before.get(id).is_some() && !current.private_layer_metadata().contains_key(&id))
            || current.dormant_layers().iter().any(|(id,fragment)| candidate.dormant_layers().get(id) != Some(fragment))
            || current.logical_groups().iter().any(|(id, members)| candidate.logical_groups().get(id) != Some(members))
            || candidate.logical_groups().iter().any(|(id, members)| !current.logical_groups().contains_key(id)
                && (before.get(*id).is_some() || members.iter().any(|&member| before.get(member).is_some())))
            || after.document_order().len() <= before.document_order().len()
            || before
                .document_order()
                .iter()
                .any(|&id| match (before.get(id), after.get(id)) {
                    (Some(old), Some(new)) => old.parent != new.parent,
                    _ => true,
                })
        {
            return Err(Error(
                "Duplicating these layers would replace existing artwork.".into(),
            ));
        }
        let mut transaction = crate::DocTransaction::begin(&current);
        transaction.replace_snapshot(candidate)?;
        self.commit_layout_document(page, size, &current, transaction)
    }
}

impl DocumentDragCopyPlan {
    pub fn roots(&self) -> &[Uuid] {
        &self.roots
    }

    pub fn motion_pairs(&self) -> &[(Uuid, Uuid)] {
        &self.motion_pairs
    }

    pub fn source_is_direct_child_of_page_root(&self, id: Uuid) -> bool {
        crate::element_edit::html_node_is_direct_child_of_page_root(&self.source.html, id)
    }

    pub fn contains_copy(&self, id: Uuid) -> bool {
        self.copied
            .layer_index()
            .is_ok_and(|index| index.get(id).is_some())
            && self
                .source
                .layer_index()
                .is_ok_and(|index| index.get(id).is_none())
    }

    pub fn command(
        &self,
        project: &Project,
        placements: Vec<DocumentPlacement>,
    ) -> Result<Option<Command>> {
        let layout = project
            .page(self.page)?
            .size(self.size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let fresh = layout
            .document_source()
            .is_some_and(|code| code.same_snapshot(&self.source) || code == &self.source);
        if !fresh || project.revision != self.measured_revision {
            return Err(Error(
                "The layout changed during the drag. Try again.".into(),
            ));
        }
        if placements.len() != self.motion_pairs.len()
            || placements
                .iter()
                .map(|placement| placement.id)
                .collect::<BTreeSet<_>>()
                != self.motion_pairs.iter().map(|&(_, copy)| copy).collect()
            || placements.iter().any(|change| {
                change.before.width != change.after.width
                    || change.before.height != change.after.height
            })
        {
            return Err(Error(
                "Use measured canvas geometry to place every copy.".into(),
            ));
        }
        if placements.iter().all(|change| {
            (change.before.x - change.after.x).abs() < 1e-8
                && (change.before.y - change.after.y).abs() < 1e-8
        }) {
            return Ok(None);
        }
        let mut transaction = crate::DocTransaction::begin(&self.copied);
        transaction.place_document_layers(placements, f64::from(layout.width))?;
        let copied = transaction.commit(&self.copied)?;
        Ok(Some(Command::DuplicateDocumentLayers {
            page_id: self.page,
            size_id: self.size,
            measured_revision: self.measured_revision,
            expected: self.source.clone(),
            code: copied,
        }))
    }
}
