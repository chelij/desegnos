//! An exact document edit is prepared off to the side and published only against its input revision.
use crate::{Error, PageCode, Rect, Result, SharedPageCode, page_code::patch_managed_css};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Placement measured in the selected layout's coordinates, not a model rect.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocumentPlacement {
    pub id: Uuid,
    pub before: Rect,
    pub after: Rect,
}
use std::{collections::BTreeMap, ops::Range};

pub(crate) enum SourceFile {
    Html,
    Css,
    Js,
}

#[derive(Debug, Clone)]
pub struct DocTransaction {
    base: SharedPageCode,
    draft: SharedPageCode,
    error: Option<Error>,
}

// A historical slot can remain while unrelated source is edited, but new
// Code-drawer text cannot create another mutable compatibility dependency.
fn keeps_existing_model_slots(before: &str, after: &str) -> bool {
    use crate::code_index::MODEL_SLOT;
    let count = |html: &str| {
        let mut slots = BTreeMap::new();
        if crate::code_index::contains_model_slot_marker(html) {
            let document = dom_query::Document::from(html);
            for node in document.select("template[data-desegnos-model]").nodes() {
                let key = (
                    node.attr("data-d").map(|value| value.to_string()),
                    node.attr("data-desegnos-id").map(|value| value.to_string()),
                    node.attr(MODEL_SLOT).map(|value| value.to_string()),
                );
                *slots.entry(key).or_insert(0_usize) += 1;
            }
        }
        slots
    };
    let existing = count(before);
    count(after).into_iter().all(|(slot, count)| existing.get(&slot).is_some_and(|max| count <= *max))
}

impl DocTransaction {
    pub fn begin(base: &SharedPageCode) -> Self {
        Self {
            base: base.clone(),
            draft: base.clone(),
            error: None,
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.draft != self.base
    }

    pub(crate) fn replace_document(&mut self, document: PageCode) {
        if self.error.is_none() && *self.draft != document {
            // Source replacement must not discard non-rendered ownership.
            *self.draft = document;
        }
    }

    /// Replace an already scoped layout snapshot, including its non-rendered
    /// ownership. Unlike a Code-drawer file edit, a snapshot owns that metadata.
    pub(crate) fn replace_snapshot(&mut self, document: SharedPageCode) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let result = (|| {
            crate::validation::ensure(!document.has_model_slots(),
                "This layout takes document edits only. The replacement cannot use legacy artwork.")?;
            document.layer_index()?;
            document.validate_dormant_layers()
        })();
        match result {
            Ok(()) => { self.draft = document; Ok(()) }
            Err(error) => { self.error = Some(error.clone()); Err(error) }
        }
    }

    pub(crate) fn replace_logical_groups(&mut self, groups: crate::LogicalGroups) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match self.draft.clone().with_logical_groups(groups) {
            Ok(document) => { self.draft = document; Ok(()) }
            Err(error) => { self.error = Some(error.clone()); Err(error) }
        }
    }

    pub(crate) fn replace_private_layer_metadata(&mut self, labels: crate::PrivateLayerMetadata) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match self.draft.clone().with_private_layer_metadata(labels) {
            Ok(document) => { self.draft = document; Ok(()) }
            Err(error) => { self.error = Some(error.clone()); Err(error) }
        }
    }

    pub(crate) fn draft_html(&self) -> &str {
        &self.draft.html
    }

    pub(crate) fn replace_logical_groups_and_metadata(
        &mut self,
        groups: crate::LogicalGroups,
        labels: crate::PrivateLayerMetadata,
    ) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match self.draft.clone().with_editor_metadata(groups, labels) {
            Ok(document) => { self.draft = document; Ok(()) }
            Err(error) => { self.error = Some(error.clone()); Err(error) }
        }
    }

    /// Preflight all removed physical layers (including nested descendants)
    /// against pre-edit `locked_by_ancestry`, then reconcile unlocked
    /// logical/virtual groups and private metadata when HTML removes members.
    pub(crate) fn reconcile_logical_groups_for_code_edit(&mut self) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.draft.html == self.base.html {
            return Ok(());
        }
        let result = (|| -> Result<Option<(crate::LogicalGroups, crate::PrivateLayerMetadata)>> {
            let before_index = self.base.layer_index()?;
            let physical = crate::LayerIndex::parse(&self.draft.html)?;
            for &id in before_index.document_order() {
                if before_index.get(id).is_some_and(|e| !e.virtual_group)
                    && physical.get(id).is_none()
                    && before_index.locked_by_ancestry(id)
                {
                    return Err(Error("Unlock the layer before removing it in Code.".into()));
                }
            }
            if self.draft.logical_groups().is_empty() {
                return Ok(None);
            }
            let mut groups = self.draft.logical_groups().clone();
            let mut metadata = self.draft.private_layer_metadata().clone();
            loop {
                let mut changed = false;
                let group_ids: Vec<Uuid> = groups.keys().copied().collect();
                for group in group_ids {
                    let was_virtual = before_index.get(group).is_some_and(|e| e.virtual_group);
                    if !was_virtual && physical.get(group).is_none() {
                        groups.remove(&group);
                        metadata.remove(&group);
                        changed = true;
                        continue;
                    }
                    let existing_groups: std::collections::BTreeSet<Uuid> =
                        groups.keys().copied().collect();
                    if let Some(members) = groups.get_mut(&group) {
                        let before_len = members.len();
                        members.retain(|m| physical.get(*m).is_some() || existing_groups.contains(m));
                        if members.len() != before_len {
                            changed = true;
                        }
                        if members.is_empty() {
                            groups.remove(&group);
                            if was_virtual {
                                metadata.remove(&group);
                            }
                            changed = true;
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            metadata.retain(|id, _| physical.get(*id).is_some() || groups.contains_key(id));
            if groups != *self.draft.logical_groups()
                || metadata != *self.draft.private_layer_metadata()
            {
                Ok(Some((groups, metadata)))
            } else {
                Ok(None)
            }
        })();
        match result {
            Ok(Some((groups, metadata))) => {
                self.replace_logical_groups_and_metadata(groups, metadata)
            }
            Ok(None) => Ok(()),
            Err(error) => {
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn replace_dormant_layers(&mut self, layers: crate::DormantLayers) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        match self.draft.clone().with_dormant_layers(layers) {
            Ok(document) => { self.draft = document; Ok(()) }
            Err(error) => { self.error = Some(error.clone()); Err(error) }
        }
    }

    pub(crate) fn apply_file_draft(
        &mut self,
        layout_name: &str,
        file: SourceFile,
        edit: crate::CodeDraft,
    ) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let (label, current) = match file {
            SourceFile::Html => ("HTML", &self.draft.html),
            SourceFile::Css => ("CSS", &self.draft.css),
            SourceFile::Js => ("JS", &self.draft.js),
        };
        if *current == edit.text {
            return Ok(());
        }
        if *current != edit.expected {
            let error = Error(format!(
                "{layout_name} ({label}) changed since you started editing. Your draft is still in Code. Copy it before reloading the current source.",
            ));
            self.error = Some(error.clone());
            return Err(error);
        }
        if matches!(file, SourceFile::Html)
            && crate::code_index::contains_model_slot_marker(&edit.text)
            && !keeps_existing_model_slots(current, &edit.text)
        {
            let error = Error(format!(
                "{layout_name} (HTML) cannot add a legacy model placeholder. Insert HTML or SVG instead. Your draft is still in Code."
            ));
            self.error = Some(error.clone());
            return Err(error);
        }
        match file {
            SourceFile::Html => self.draft.html = edit.text,
            SourceFile::Css => self.draft.css = edit.text,
            SourceFile::Js => self.draft.js = edit.text,
        }
        Ok(())
    }

    /// Replace precisely the intended bytes, with UTF-8 boundary and stale-input checks.
    /// A failed change poisons this transaction: prior steps must not publish on their own.
    pub fn replace_html(
        &mut self,
        bytes: Range<usize>,
        expected: &str,
        replacement: &str,
    ) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if self.draft.html.get(bytes.clone()) != Some(expected) {
            let error = Error("The HTML changed before this document edit.".into());
            self.error = Some(error.clone());
            return Err(error);
        }
        if expected != replacement {
            self.draft.html.replace_range(bytes, replacement);
        }
        Ok(())
    }

    pub fn patch_css(
        &mut self,
        selector: &str,
        breakpoint: Option<u32>,
        declarations: &BTreeMap<String, Option<String>>,
    ) {
        let css = patch_managed_css(&self.draft.css, selector, breakpoint, declarations);
        if css != self.draft.css {
            self.draft.css = css;
        }
    }

    pub(crate) fn edit_code(&mut self, edit: impl FnOnce(&mut PageCode) -> Result<()>) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let result = edit(&mut self.draft);
        if let Err(error) = &result {
            self.error = Some(error.clone());
        }
        result
    }

    /// Set lock metadata without serializing the surrounding document.
    pub fn set_layer_lock(&mut self, id: Uuid, locked: bool) -> Result<()> {
        let is_virtual = self
            .draft
            .layer_index()
            .ok()
            .is_some_and(|idx| idx.get(id).is_some_and(|e| e.virtual_group));
        if is_virtual || self.draft.private_layer_metadata().get(&id).is_some_and(|properties| properties.locked.is_some()) {
            let mut metadata = self.draft.private_layer_metadata().clone();
            let entry = metadata.entry(id).or_default();
            if is_virtual && entry.kind.is_none() {
                entry.kind = Some("group".into());
            }
            entry.locked = Some(locked);
            return self.replace_private_layer_metadata(metadata);
        }
        self.edit_code(|code| {
            code.html = crate::code_index::with_editor_lock(&code.html, id, locked)?;
            Ok(())
        })
    }

    pub(crate) fn place(
        &mut self, id: Uuid, before: Rect, after: Rect, width: f64,
    ) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        if before == after {
            return Ok(());
        }
        // Slots and native layers still go through the legacy writer until
        // their editor metadata and paint are represented in the document.
        let result = crate::authored_geometry::place_for_width(&mut self.draft, id, before, after, width);
        if let Err(error) = &result {
            self.error = Some(error.clone());
        }
        result
    }

    pub(crate) fn place_document_layers(
        &mut self, placements: Vec<DocumentPlacement>, width: f64,
    ) -> Result<()> {
        let result = self.apply_document_placements(placements, width);
        if let Err(error) = &result {
            self.error = Some(error.clone());
        }
        result
    }

    fn apply_document_placements(
        &mut self, placements: Vec<DocumentPlacement>, width: f64,
    ) -> Result<()> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let index = self.draft.layer_index()?;
        let mut seen = std::collections::BTreeSet::new();
        for change in &placements {
            crate::validation::ensure(seen.insert(change.id), "Choose each layer only once.")?;
            crate::elements::validate_element_rect(&change.before)?;
            crate::elements::validate_element_rect(&change.after)?;
            crate::validation::ensure(index.get(change.id).is_some(),
                "This layer no longer exists in the selected layout.")?;
            crate::validation::ensure(index.logical_members(change.id).is_none()
                || !crate::document_hook_declares_no_box(&self.draft, change.id, width),
                "Move the group’s artwork, not its boxless group marker.")?;
            crate::validation::ensure(!index.locked_by_ancestry(change.id),
                "Unlock the layer before moving or resizing it.")?;
        }
        for change in &placements {
            crate::authored_geometry::place_in_document(
                &mut self.draft, change.id, change.before, change.after, width, true,
            )?;
            if (change.before.width!=change.after.width||change.before.height!=change.after.height)
                && self.draft.html.contains("data-d-parametric-shape"){
                let next=crate::document_vector::refresh_parametric_shape(&self.draft,change.id,change.after)?;
                if *self.draft!=next{*self.draft=next;}
            }
            if (change.before.width!=change.after.width||change.before.height!=change.after.height)
                && (self.draft.html.contains("data-d-stroke-start")||self.draft.html.contains("data-d-stroke-end")||self.draft.html.contains("data-d-stroke-align")){
                let next=crate::document_vector::refresh_vector_markers(&self.draft,change.id,change.after)?;
                if *self.draft!=next{*self.draft=next;}
            }
        }
        crate::authored_geometry::verify_document_placements(&self.draft, &placements, width)
    }

    pub fn commit(mut self, current: &SharedPageCode) -> Result<SharedPageCode> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if !self.base.same_snapshot(current) {
            return Err(Error(
                "The layout changed before this document edit was committed.".into(),
            ));
        }
        if self.draft == self.base {
            return Ok(current.clone());
        }
        self.draft.reuse_layer_index_from(current);
        if !self.draft.logical_groups().is_empty() {
            self.draft.layer_index()?;
        }
        if self.base.html != self.draft.html {
            if self.draft.css.contains("/* desegnos-ignore-stack:")||self.draft.css.contains("/* desegnos-negative-stack-gap:") {
                let reconciled=crate::document_stack::reconcile_stack_modifiers(&self.draft.html,&self.draft.css)?;
                if reconciled!=self.draft.css {self.draft.css=reconciled;}
            }
            if self.draft.css.contains("/* desegnos-aspect-ratio:"){
                let reconciled=crate::document_ratio::reconcile_ratio_modifiers(&self.draft.html,&self.draft.css)?;
                if reconciled!=self.draft.css{self.draft.css=reconciled;}
            }
            if self.draft.css.contains("/* desegnos-typography:"){
                let reconciled=crate::document_typography::reconcile(&self.draft.html,&self.draft.css)?;
                if reconciled!=self.draft.css{self.draft.css=reconciled;}
            }
            self.draft.validate_dormant_layers()?;
            return self.draft.prune_private_layer_metadata();
        }
        Ok(self.draft)
    }
}
