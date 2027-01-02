use crate::{Error, PageCode, Rect, Result, SharedPageCode, page_code::patch_managed_css};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
    allow_locked_replacement: bool,
    allow_lock_toggle_ids: std::collections::BTreeSet<Uuid>,
}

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
            allow_locked_replacement: false,
            allow_lock_toggle_ids: std::collections::BTreeSet::new(),
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.draft != self.base
    }

    pub(crate) fn replace_document(&mut self, document: PageCode) {
        if self.error.is_none() && *self.draft != document {
            *self.draft = document;
        }
    }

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
            Ok(()) => {
                self.draft = document;
                self.allow_locked_replacement = true;
                Ok(())
            }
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

    pub fn set_layer_lock(&mut self, id: Uuid, locked: bool) -> Result<()> {
        self.allow_lock_toggle_ids.insert(id);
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
        self.verify_locked_layers_unmodified()?;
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

    pub(crate) fn draft_snapshot(&self) -> &SharedPageCode {
        &self.draft
    }

    pub(crate) fn verify_direct_locked_layers_unmodified(&self) -> Result<()> {
        let _ = self.verify_direct_locked_layers_inner()?;
        Ok(())
    }

    fn verify_locked_layers_unmodified(&self) -> Result<()> {
        let Some((remaining_locked, html_changed, css_changed)) =
            self.verify_direct_locked_layers_inner()?
        else {
            return Ok(());
        };
        if (css_changed || html_changed) && !remaining_locked.is_empty() {
            verify_locked_css_dependencies_unchanged(&self.base, &self.draft, &remaining_locked)?;
        }
        Ok(())
    }

    fn verify_direct_locked_layers_inner(&self) -> Result<Option<(Vec<Uuid>, bool, bool)>> {
        if self.allow_locked_replacement {
            return Ok(None);
        }
        let has_any_lock = self.base.html.contains("data-d-locked")
            || self.base.html.contains(crate::layer_index::ISOLATED_EDITOR_LOCK)
            || self
                .base
                .private_layer_metadata()
                .values()
                .any(|props| props.locked == Some(true));
        if !has_any_lock {
            return Ok(None);
        }
        let Ok(before_index) = self.base.layer_index() else {
            return Ok(None);
        };
        let locked_ids: Vec<Uuid> = before_index
            .document_order()
            .iter()
            .copied()
            .filter(|&id| before_index.locked_by_ancestry(id))
            .collect();
        if locked_ids.is_empty() {
            return Ok(None);
        }
        let after_index = self.draft.layer_index()?;
        let html_changed = self.base.html != self.draft.html;
        let css_changed = self.base.css != self.draft.css;
        let mut remaining_locked = Vec::new();
        for id in locked_ids {
            if self.allow_lock_toggle_ids.contains(&id) {
                continue;
            }
            let Some(after_entry) = after_index.get(id) else {
                return Err(Error("Unlock the layer before editing or removing it.".into()));
            };
            if !after_index.locked_by_ancestry(id) {
                continue;
            }
            let before_entry = before_index.get(id);
            if before_entry.and_then(|e| e.parent) != after_entry.parent {
                return Err(Error("Unlock the layer before moving or reparenting it.".into()));
            }
            if before_index.logical_members(id) != after_index.logical_members(id) {
                return Err(Error("Unlock the group before modifying its members.".into()));
            }
            if html_changed && !before_entry.is_some_and(|e| e.virtual_group) {
                let before_slice = crate::code_index::focused_page_html(&self.base.html, &[id])
                    .into_iter()
                    .next()
                    .map(|f| f.element);
                let after_slice = crate::code_index::focused_page_html(&self.draft.html, &[id])
                    .into_iter()
                    .next()
                    .map(|f| f.element);
                if before_slice != after_slice {
                    let only_allowed_descendant_toggle = !self.allow_lock_toggle_ids.is_empty()
                        && self.allow_lock_toggle_ids.iter().all(|toggled| {
                            let mut cur = before_index.editor_parent(*toggled);
                            let mut is_desc = *toggled == id;
                            while let Some(p) = cur {
                                if p == id {
                                    is_desc = true;
                                    break;
                                }
                                cur = before_index.editor_parent(p);
                            }
                            is_desc
                        });
                    if !only_allowed_descendant_toggle {
                        return Err(Error("Unlock the layer before editing it.".into()));
                    }
                }
            }
            if css_changed && crate::page_code::layer_css_rules_changed(&self.base.css, &self.draft.css, id) {
                return Err(Error("Unlock the layer before editing its styles.".into()));
            }
            remaining_locked.push(id);
        }
        Ok(Some((remaining_locked, html_changed, css_changed)))
    }
}

pub(crate) fn is_ancestor_affecting_property(prop: &str) -> bool {
    matches!(
        prop.to_ascii_lowercase().as_str(),
        "opacity"
            | "filter"
            | "backdrop-filter"
            | "-webkit-backdrop-filter"
            | "transform"
            | "transform-origin"
            | "transform-style"
            | "perspective"
            | "perspective-origin"
            | "translate"
            | "rotate"
            | "scale"
            | "clip-path"
            | "-webkit-clip-path"
            | "clip"
            | "mask"
            | "-webkit-mask"
            | "mask-image"
            | "-webkit-mask-image"
            | "mask-mode"
            | "mask-size"
            | "mask-position"
            | "mask-repeat"
            | "mask-composite"
            | "mix-blend-mode"
            | "isolation"
            | "visibility"
            | "display"
            | "overflow"
            | "overflow-x"
            | "overflow-y"
            | "zoom"
            | "content-visibility"
            | "pointer-events"
            | "user-select"
            | "all"
            | "color"
            | "font"
            | "font-family"
            | "font-size"
            | "font-style"
            | "font-weight"
            | "font-variant"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-align"
            | "text-transform"
            | "text-indent"
            | "white-space"
            | "direction"
            | "writing-mode"
            | "cursor"
            | "color-scheme"
            | "animation"
            | "animation-name"
            | "animation-duration"
            | "animation-delay"
            | "animation-timing-function"
            | "animation-iteration-count"
            | "animation-direction"
            | "animation-fill-mode"
            | "animation-play-state"
            | "animation-composition"
            | "animation-timeline"
            | "-webkit-animation"
            | "-webkit-animation-name"
            | "-webkit-animation-duration"
            | "-webkit-animation-delay"
            | "-webkit-animation-timing-function"
            | "-webkit-animation-iteration-count"
            | "-webkit-animation-direction"
            | "-webkit-animation-fill-mode"
            | "-webkit-animation-play-state"
            | "transition"
            | "transition-property"
            | "transition-duration"
            | "transition-delay"
            | "transition-timing-function"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "padding-inline"
            | "padding-inline-start"
            | "padding-inline-end"
            | "padding-block"
            | "padding-block-start"
            | "padding-block-end"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "margin-inline"
            | "margin-inline-start"
            | "margin-inline-end"
            | "margin-block"
            | "margin-block-start"
            | "margin-block-end"
            | "border"
            | "border-width"
            | "border-style"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-inline"
            | "border-inline-start"
            | "border-inline-end"
            | "border-inline-width"
            | "border-inline-start-width"
            | "border-inline-end-width"
            | "border-block"
            | "border-block-start"
            | "border-block-end"
            | "border-block-width"
            | "border-block-start-width"
            | "border-block-end-width"
            | "position"
            | "left"
            | "right"
            | "top"
            | "bottom"
            | "inset"
            | "inset-inline"
            | "inset-inline-start"
            | "inset-inline-end"
            | "inset-block"
            | "inset-block-start"
            | "inset-block-end"
            | "width"
            | "min-width"
            | "max-width"
            | "height"
            | "min-height"
            | "max-height"
            | "inline-size"
            | "min-inline-size"
            | "max-inline-size"
            | "block-size"
            | "min-block-size"
            | "max-block-size"
            | "aspect-ratio"
            | "box-sizing"
            | "flex"
            | "flex-direction"
            | "flex-wrap"
            | "flex-flow"
            | "flex-grow"
            | "flex-shrink"
            | "flex-basis"
            | "grid"
            | "grid-template"
            | "grid-template-columns"
            | "grid-template-rows"
            | "grid-template-areas"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-area"
            | "grid-column"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-row"
            | "grid-row-start"
            | "grid-row-end"
            | "gap"
            | "row-gap"
            | "column-gap"
            | "justify-content"
            | "justify-items"
            | "justify-self"
            | "align-content"
            | "align-items"
            | "align-self"
            | "place-content"
            | "place-items"
            | "place-self"
            | "order"
            | "float"
            | "clear"
            | "contain"
            | "container"
            | "container-type"
            | "container-name"
            | "columns"
            | "column-count"
            | "column-width"
            | "vertical-align"
            | "z-index"
    )
}

pub(crate) fn is_flow_layout_property(prop: &str) -> bool {
    matches!(
        prop.to_ascii_lowercase().as_str(),
        "display"
            | "position"
            | "width"
            | "min-width"
            | "max-width"
            | "height"
            | "min-height"
            | "max-height"
            | "inline-size"
            | "min-inline-size"
            | "max-inline-size"
            | "block-size"
            | "min-block-size"
            | "max-block-size"
            | "aspect-ratio"
            | "box-sizing"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "padding-inline"
            | "padding-inline-start"
            | "padding-inline-end"
            | "padding-block"
            | "padding-block-start"
            | "padding-block-end"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "margin-inline"
            | "margin-inline-start"
            | "margin-inline-end"
            | "margin-block"
            | "margin-block-start"
            | "margin-block-end"
            | "border"
            | "border-width"
            | "border-style"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-inline"
            | "border-inline-start"
            | "border-inline-end"
            | "border-inline-width"
            | "border-inline-start-width"
            | "border-inline-end-width"
            | "border-block"
            | "border-block-start"
            | "border-block-end"
            | "border-block-width"
            | "border-block-start-width"
            | "border-block-end-width"
            | "flex"
            | "flex-direction"
            | "flex-wrap"
            | "flex-flow"
            | "flex-grow"
            | "flex-shrink"
            | "flex-basis"
            | "grid"
            | "grid-template"
            | "grid-template-columns"
            | "grid-template-rows"
            | "grid-template-areas"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-area"
            | "grid-column"
            | "grid-column-start"
            | "grid-column-end"
            | "grid-row"
            | "grid-row-start"
            | "grid-row-end"
            | "gap"
            | "row-gap"
            | "column-gap"
            | "order"
            | "float"
            | "clear"
            | "align-self"
            | "justify-self"
            | "place-self"
            | "vertical-align"
            | "font"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "font-variant"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "white-space"
            | "writing-mode"
            | "direction"
            | "text-transform"
            | "text-indent"
            | "overflow"
            | "overflow-x"
            | "overflow-y"
            | "zoom"
            | "content-visibility"
            | "contain"
            | "all"
    )
}

fn node_rest_css_prop(
    dom: &dom_query::Document,
    ast: &crate::CssDocument,
    node_id: dom_query::NodeId,
    prop: &str,
) -> Option<String> {
    let mut best: Option<(crate::authored_geometry::CascadePriority, String)> = None;
    for (ridx, rule) in ast.rules.iter().enumerate() {
        let mut best_spec: Option<(u32, u32, u32)> = None;
        for arm in &rule.selectors {
            if !arm.states.is_empty() || arm.has_non_base_pseudo {
                continue;
            }
            let match_sel =
                crate::css_ast::strip_pseudo_element_for_dom_match(arm.base_selector.trim());
            if !match_sel.is_empty()
                && let Ok(matcher) = dom_query::Matcher::new(&match_sel)
                && dom
                    .select_matcher(&matcher)
                    .nodes()
                    .iter()
                    .any(|n| n.id == node_id)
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
                    let prio: crate::authored_geometry::CascadePriority =
                        (d.important, false, layer_prio, spec, 0usize, (ridx, didx));
                    let val = crate::css_ast::strip_css_important(&d.value)
                        .trim()
                        .to_ascii_lowercase();
                    if best.as_ref().is_none_or(|(prev, _)| prio >= *prev) {
                        best = Some((prio, val));
                    }
                }
            }
        }
    }
    if let Some(st) = dom.tree.get(&node_id).and_then(|n| n.attr("style")) {
        let inline_order = ast.rules.len();
        for (didx, d) in crate::css_ast::parse_inline_style_declarations(&st)
            .into_iter()
            .enumerate()
        {
            if d.property.eq_ignore_ascii_case(prop) {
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
                    .to_ascii_lowercase();
                if best.as_ref().is_none_or(|(prev, _)| prio >= *prev) {
                    best = Some((prio, val));
                }
            }
        }
    }
    best.map(|(_, v)| v)
}

fn node_is_out_of_flow(
    dom: &dom_query::Document,
    ast: &crate::CssDocument,
    node_id: dom_query::NodeId,
) -> bool {
    node_rest_css_prop(dom, ast, node_id, "position")
        .is_some_and(|p| matches!(p.as_str(), "absolute" | "fixed"))
}

fn node_has_fixed_px_box(
    dom: &dom_query::Document,
    ast: &crate::CssDocument,
    node_id: dom_query::NodeId,
) -> bool {
    let is_fixed_px = |prop: &str| {
        node_rest_css_prop(dom, ast, node_id, prop).is_some_and(|v| {
            v.strip_suffix("px")
                .and_then(|n| n.trim().parse::<f64>().ok())
                .is_some_and(|n| n.is_finite() && n >= 0.0)
        })
    };
    is_fixed_px("width") && is_fixed_px("height")
}

fn node_is_inline_level(
    dom: &dom_query::Document,
    ast: &crate::CssDocument,
    node_id: dom_query::NodeId,
) -> bool {
    if let Some(disp) = node_rest_css_prop(dom, ast, node_id, "display") {
        return disp == "inline" || disp.starts_with("inline-");
    }
    dom.tree
        .get(&node_id)
        .and_then(|n| n.node_name())
        .is_some_and(|tag| {
            matches!(
                tag.to_ascii_lowercase().as_str(),
                "a" | "abbr"
                    | "b"
                    | "bdi"
                    | "bdo"
                    | "br"
                    | "button"
                    | "cite"
                    | "code"
                    | "data"
                    | "del"
                    | "dfn"
                    | "em"
                    | "i"
                    | "img"
                    | "input"
                    | "ins"
                    | "kbd"
                    | "label"
                    | "mark"
                    | "q"
                    | "s"
                    | "samp"
                    | "select"
                    | "small"
                    | "span"
                    | "strong"
                    | "sub"
                    | "sup"
                    | "svg"
                    | "textarea"
                    | "time"
                    | "u"
                    | "var"
                    | "wbr"
            )
        })
}

fn collect_flow_sibling_sets(
    dom: &dom_query::Document,
    ast: &crate::CssDocument,
    locked_ids: &[Uuid],
    locked_dom_nodes: &std::collections::HashSet<dom_query::NodeId>,
    locked_ancestors: &std::collections::HashSet<dom_query::NodeId>,
) -> (
    std::collections::HashSet<dom_query::NodeId>,
    Vec<dom_query::NodeId>,
    std::collections::HashSet<dom_query::NodeId>,
    std::collections::HashSet<dom_query::NodeId>,
) {
    let mut sibling_roots = std::collections::HashSet::new();
    let mut sibling_roots_ordered = Vec::new();
    let mut sibling_subtrees = std::collections::HashSet::new();
    let mut text_coupled = std::collections::HashSet::new();
    let mut visited_inflow = std::collections::HashSet::new();
    for &id in locked_ids {
        let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
        for node in dom.select(&sel).nodes() {
            let mut cur_opt = Some(*node);
            while let Some(cur) = cur_opt {
                if !cur.is_element() || !visited_inflow.insert(cur.id) {
                    break;
                }
                if node_is_out_of_flow(dom, ast, cur.id) {
                    break;
                }
                let Some(parent) = cur.parent().filter(|p| p.is_element()) else {
                    break;
                };
                if parent
                    .node_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("html"))
                {
                    break;
                }
                let p_disp = node_rest_css_prop(dom, ast, parent.id, "display").unwrap_or_default();
                let is_flex_or_grid =
                    matches!(p_disp.as_str(), "flex" | "inline-flex" | "grid" | "inline-grid");
                let cur_inline = node_is_inline_level(dom, ast, cur.id);
                let children: Vec<_> = parent
                    .children()
                    .into_iter()
                    .filter(|c| c.is_element())
                    .collect();
                if let Some(cur_pos) = children.iter().position(|c| c.id == cur.id) {
                    for (idx, sib) in children.iter().enumerate() {
                        if idx == cur_pos
                            || locked_dom_nodes.contains(&sib.id)
                            || locked_ancestors.contains(&sib.id)
                        {
                            continue;
                        }
                        if node_is_out_of_flow(dom, ast, sib.id) {
                            continue;
                        }
                        let sib_float =
                            node_rest_css_prop(dom, ast, sib.id, "float").unwrap_or_default();
                        let is_floated = !sib_float.is_empty() && sib_float != "none";
                        if is_flex_or_grid || idx < cur_pos || is_floated {
                            if is_flex_or_grid || is_floated || cur_inline {
                                text_coupled.insert(sib.id);
                            }
                            if sibling_roots.insert(sib.id) {
                                sibling_roots_ordered.push(sib.id);
                                sibling_subtrees.insert(sib.id);
                                for desc in sib.descendants_it() {
                                    if desc.is_element() {
                                        sibling_subtrees.insert(desc.id);
                                    }
                                }
                            }
                        }
                    }
                }
                cur_opt = Some(parent);
            }
        }
    }
    (sibling_roots, sibling_roots_ordered, sibling_subtrees, text_coupled)
}

pub(crate) fn collect_flow_coupled_sibling_ids(
    code: &SharedPageCode,
    locked_ids: &[Uuid],
) -> std::collections::BTreeSet<Uuid> {
    let dom = dom_query::Document::from(code.html.as_str());
    let ast = code.combined_css_ast();
    let mut locked_dom_nodes = std::collections::HashSet::new();
    let mut locked_ancestors = std::collections::HashSet::new();
    for &id in locked_ids {
        let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
        for node in dom.select(&sel).nodes() {
            locked_dom_nodes.insert(node.id);
            for desc in node.descendants_it() {
                if desc.is_element() {
                    locked_dom_nodes.insert(desc.id);
                }
            }
            let mut cur = node.parent();
            while let Some(p) = cur {
                if p.is_element() {
                    locked_ancestors.insert(p.id);
                }
                cur = p.parent();
            }
        }
    }
    let (_, _, subtrees, _) =
        collect_flow_sibling_sets(&dom, &ast, locked_ids, &locked_dom_nodes, &locked_ancestors);
    let mut out = std::collections::BTreeSet::new();
    for nid in subtrees {
        if let Some(n) = dom.tree.get(&nid)
            && let Some(id) = n
                .attr("data-d")
                .or_else(|| n.attr("data-desegnos-id"))
                .and_then(|s| Uuid::parse_str(&s).ok())
        {
            out.insert(id);
        }
    }
    out
}

fn normalize_css_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn collect_keyframes_blocks(css: &str) -> BTreeMap<String, Vec<String>> {
    fn walk(src: &str, out: &mut BTreeMap<String, Vec<String>>) {
        for block in crate::page_code::scan_blocks(src) {
            let header = src[block.header_start..block.header_end].trim();
            let body = &src[block.body_start..block.body_end];
            let lower = header.to_ascii_lowercase();
            if let Some(rest) = lower
                .strip_prefix("@keyframes")
                .or_else(|| lower.strip_prefix("@-webkit-keyframes"))
                && rest.starts_with(|c: char| c.is_ascii_whitespace())
            {
                let prefix_len = header.len() - rest.len();
                let name = header[prefix_len..].trim().trim_matches(['"', '\'']).to_owned();
                if !name.is_empty() {
                    out.entry(name)
                        .or_default()
                        .push(normalize_css_whitespace(body));
                }
            } else if header.starts_with('@') {
                walk(body, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(css, &mut out);
    out
}

fn extract_animation_names(prop: &str, value: &str, dest: &mut std::collections::BTreeSet<String>) {
    let p = prop.to_ascii_lowercase();
    if !matches!(
        p.as_str(),
        "animation" | "animation-name" | "-webkit-animation" | "-webkit-animation-name"
    ) {
        return;
    }
    let clean = crate::css_ast::strip_css_important(value);
    for item in crate::css_ast::split_top_level_commas(&clean) {
        if p.ends_with("animation-name") {
            let name = item.trim().trim_matches(['"', '\'']);
            if !name.is_empty()
                && !matches!(
                    name.to_ascii_lowercase().as_str(),
                    "none" | "initial" | "inherit" | "unset" | "revert" | "revert-layer"
                )
            {
                dest.insert(name.to_owned());
            }
            continue;
        }
        for tok in crate::authored_geometry::split_css_tokens(item.trim()) {
            let t = tok.trim().trim_matches(['"', '\'']);
            if t.is_empty() || t.contains('(') {
                continue;
            }
            let lower = t.to_ascii_lowercase();
            if lower.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '+') {
                continue;
            }
            if matches!(
                lower.as_str(),
                "none"
                    | "initial"
                    | "inherit"
                    | "unset"
                    | "revert"
                    | "revert-layer"
                    | "normal"
                    | "reverse"
                    | "alternate"
                    | "alternate-reverse"
                    | "infinite"
                    | "forwards"
                    | "backwards"
                    | "both"
                    | "running"
                    | "paused"
                    | "linear"
                    | "ease"
                    | "ease-in"
                    | "ease-out"
                    | "ease-in-out"
                    | "step-start"
                    | "step-end"
                    | "auto"
            ) {
                continue;
            }
            dest.insert(t.to_owned());
        }
    }
}

fn verify_locked_css_dependencies_unchanged(
    before: &SharedPageCode,
    after: &SharedPageCode,
    locked_ids: &[Uuid],
) -> Result<()> {
    use crate::{CascadeLens, CascadeState};
    const STATES: [CascadeState; 7] = [
        CascadeState::Default,
        CascadeState::Hover,
        CascadeState::Focus,
        CascadeState::FocusVisible,
        CascadeState::Active,
        CascadeState::Disabled,
        CascadeState::Checked,
    ];
    let mut widths: Vec<f64> = vec![390.0, 768.0, 1440.0];
    let before_inline = crate::authored_geometry::inline_style_css(&before.html).unwrap_or_default();
    let after_inline = crate::authored_geometry::inline_style_css(&after.html).unwrap_or_default();
    for css in [
        before.css.as_str(),
        after.css.as_str(),
        before_inline.as_str(),
        after_inline.as_str(),
    ] {
        for tok in css.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
            if let Some(num) = tok.strip_suffix("px")
                && let Ok(px) = num.parse::<f64>()
                && (200.0..=3000.0).contains(&px)
            {
                for probe in [(px - 1.0).max(1.0), px, px + 1.0] {
                    if !widths.iter().any(|w| (*w - probe).abs() < 0.5) && widths.len() < 12 {
                        widths.push(probe);
                    }
                }
            }
        }
    }

    let mut locked_animations = std::collections::BTreeSet::<String>::new();
    for w in &widths {
        let before_lens = CascadeLens::from_shared(before, *w);
        let after_lens = CascadeLens::from_shared(after, *w);
        for &id in locked_ids {
            for state in STATES {
                let b_decls = before_lens.declarations(id, state);
                let a_decls = after_lens.declarations(id, state);
                for (prop, b_val) in &b_decls {
                    if prop.starts_with("--") {
                        continue;
                    }
                    extract_animation_names(prop, &b_val.resolved_value, &mut locked_animations);
                    match a_decls.get(prop) {
                        Some(a_val)
                            if crate::css_ast::css_values_equivalent(
                                prop,
                                &b_val.resolved_value,
                                &a_val.resolved_value,
                            ) =>
                        {
                            extract_animation_names(
                                prop,
                                &a_val.resolved_value,
                                &mut locked_animations,
                            );
                        }
                        _ => {
                            return Err(Error(
                                "Unlock the affected layer before changing CSS rules or tokens that style it."
                                    .into(),
                            ));
                        }
                    }
                }
                for (prop, a_val) in &a_decls {
                    if prop.starts_with("--") || b_decls.contains_key(prop) {
                        continue;
                    }
                    extract_animation_names(prop, &a_val.resolved_value, &mut locked_animations);
                    if !a_val.resolved_value.trim().is_empty() {
                        return Err(Error(
                            "Unlock the affected layer before changing CSS rules or tokens that style it."
                                .into(),
                        ));
                    }
                }
            }
        }
    }

    let before_ast = before.combined_css_ast();
    let after_ast = after.combined_css_ast();
    type RuleKey = (Vec<String>, Vec<String>, Option<usize>, Vec<String>);
    type DeclSet = Vec<(String, String, bool)>;
    let rule_map = |ast: &crate::CssDocument| -> BTreeMap<RuleKey, (Vec<String>, Vec<DeclSet>)> {
        let mut map: BTreeMap<RuleKey, (Vec<String>, Vec<DeclSet>)> = BTreeMap::new();
        for rule in &ast.rules {
            let key: RuleKey = (
                rule.selectors.iter().map(|s| s.full_selector.trim().to_owned()).collect(),
                rule.media_conditions.clone(),
                rule.layer_rank,
                rule.scopes.iter().map(|s| format!("{}:{:?}", s.root, s.limit)).collect(),
            );
            let bases: Vec<String> = rule
                .selectors
                .iter()
                .map(|s| s.base_selector.trim().to_owned())
                .collect();
            let decls: DeclSet = rule
                .declarations
                .iter()
                .map(|d| (d.property.clone(), d.value.trim().to_owned(), d.important))
                .collect();
            let entry = map.entry(key).or_insert_with(|| (bases, Vec::new()));
            entry.1.push(decls);
        }
        map
    };
    let b_map = rule_map(&before_ast);
    let a_map = rule_map(&after_ast);
    use std::collections::BTreeSet;
    let mut diff_entries: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    let mut all_keys: BTreeSet<&RuleKey> = BTreeSet::new();
    all_keys.extend(b_map.keys());
    all_keys.extend(a_map.keys());
    for key in all_keys {
        let b_entry = b_map.get(key);
        let a_entry = a_map.get(key);
        if b_entry.map(|(_, d)| d) == a_entry.map(|(_, d)| d) {
            continue;
        }
        let bases = b_entry
            .or(a_entry)
            .map(|(b, _)| b.clone())
            .unwrap_or_default();
        let b_decls: BTreeSet<&(String, String, bool)> = b_entry
            .into_iter()
            .flat_map(|(_, blocks)| blocks.iter().flat_map(|d| d.iter()))
            .collect();
        let a_decls: BTreeSet<&(String, String, bool)> = a_entry
            .into_iter()
            .flat_map(|(_, blocks)| blocks.iter().flat_map(|d| d.iter()))
            .collect();
        let changed_props: Vec<String> = b_decls
            .symmetric_difference(&a_decls)
            .map(|(p, _, _)| p.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !changed_props.is_empty() {
            diff_entries.push((bases, changed_props));
        }
    }
    let before_combined_css = if before_inline.is_empty() {
        before.css.clone()
    } else {
        format!("{}\n{before_inline}", before.css)
    };
    let after_combined_css = if after_inline.is_empty() {
        after.css.clone()
    } else {
        format!("{}\n{after_inline}", after.css)
    };
    let before_kf = collect_keyframes_blocks(&before_combined_css);
    let after_kf = collect_keyframes_blocks(&after_combined_css);
    let kf_changed = before_kf != after_kf;
    let html_changed = before.html != after.html;
    if diff_entries.is_empty() && !html_changed && !kf_changed {
        return Ok(());
    }

    let collect_dom_sets = |dom: &dom_query::Document| {
        let mut locked_dom_nodes = std::collections::HashSet::new();
        let mut locked_ordered = Vec::new();
        let mut locked_ancestors = std::collections::HashSet::new();
        let mut locked_ancestors_ordered = Vec::new();
        for &id in locked_ids {
            let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
            for node in dom.select(&sel).nodes() {
                if locked_dom_nodes.insert(node.id) {
                    locked_ordered.push(node.id);
                }
                for desc in node.descendants_it() {
                    if desc.is_element() && locked_dom_nodes.insert(desc.id) {
                        locked_ordered.push(desc.id);
                    }
                }
                let mut cur = node.parent();
                while let Some(p) = cur {
                    if p.is_element() && locked_ancestors.insert(p.id) {
                        locked_ancestors_ordered.push(p.id);
                    }
                    cur = p.parent();
                }
            }
        }
        (
            locked_dom_nodes,
            locked_ordered,
            locked_ancestors,
            locked_ancestors_ordered,
        )
    };
    let dom = dom_query::Document::from(before.html.as_str());
    let (locked_dom_nodes, locked_ordered_before, locked_ancestors, locked_anc_before) =
        collect_dom_sets(&dom);
    if locked_dom_nodes.is_empty() {
        return Ok(());
    }
    let after_dom = html_changed.then(|| dom_query::Document::from(after.html.as_str()));
    let after_sets = after_dom.as_ref().map(collect_dom_sets);
    let (flow_sib_roots, flow_sib_ordered, flow_sib_subtrees, flow_sib_text_coupled) =
        collect_flow_sibling_sets(
            &dom,
            &before_ast,
            locked_ids,
            &locked_dom_nodes,
            &locked_ancestors,
        );
    let after_flow_sibs = after_dom
        .as_ref()
        .zip(after_sets.as_ref())
        .map(|(a_dom, (a_locked, _, a_anc, _))| {
            collect_flow_sibling_sets(a_dom, &after_ast, locked_ids, a_locked, a_anc)
        });

    let mut locked_vars = std::collections::BTreeSet::<String>::new();
    let resolve_vars_for_dom = |doc: &dom_query::Document,
                                ast: &crate::CssDocument,
                                target_nodes: &std::collections::HashSet<dom_query::NodeId>,
                                ancestor_nodes: &std::collections::HashSet<dom_query::NodeId>|
     -> BTreeMap<String, String> {
        let mut vars = BTreeMap::new();
        for rule in &ast.rules {
            let mut relevant = false;
            for arm in &rule.selectors {
                let match_sel =
                    crate::css_ast::strip_pseudo_element_for_dom_match(arm.base_selector.trim());
                if match_sel.is_empty() {
                    continue;
                }
                if matches!(match_sel.trim(), ":root" | "html" | "body" | "*") {
                    relevant = true;
                    break;
                }
                if let Ok(matcher) = dom_query::Matcher::new(&match_sel)
                    && doc
                        .select_matcher(&matcher)
                        .nodes()
                        .iter()
                        .any(|n| target_nodes.contains(&n.id) || ancestor_nodes.contains(&n.id))
                {
                    relevant = true;
                    break;
                }
            }
            if relevant {
                for d in &rule.declarations {
                    if d.property.starts_with("--") {
                        vars.insert(
                            d.property.clone(),
                            crate::css_ast::strip_css_important(&d.value)
                                .trim()
                                .to_owned(),
                        );
                    }
                }
            }
        }
        for nid in ancestor_nodes.iter().chain(target_nodes.iter()) {
            if let Some(st) = doc.tree.get(nid).and_then(|n| n.attr("style")) {
                for d in crate::css_ast::parse_inline_style_declarations(&st) {
                    if d.property.starts_with("--") {
                        vars.insert(
                            d.property,
                            crate::css_ast::strip_css_important(&d.value)
                                .trim()
                                .to_owned(),
                        );
                    }
                }
            }
        }
        vars
    };
    let before_resolved_vars =
        resolve_vars_for_dom(&dom, &before_ast, &locked_dom_nodes, &locked_ancestors);
    let after_resolved_vars = if let (Some(a_dom), Some((a_locked, _, a_anc, _))) =
        (after_dom.as_ref(), after_sets.as_ref())
    {
        resolve_vars_for_dom(a_dom, &after_ast, a_locked, a_anc)
    } else {
        resolve_vars_for_dom(&dom, &after_ast, &locked_dom_nodes, &locked_ancestors)
    };
    let record_anim_decl = |prop: &str,
                            value: &str,
                            vars_a: &BTreeMap<String, String>,
                            vars_b: &BTreeMap<String, String>,
                            dest: &mut std::collections::BTreeSet<String>| {
        extract_animation_names(prop, value, dest);
        if crate::authored_geometry::has_css_var_function(value) {
            let resolved_a = crate::authored_geometry::resolve_css_vars(value, vars_a);
            extract_animation_names(prop, &resolved_a, dest);
            let resolved_b = crate::authored_geometry::resolve_css_vars(value, vars_b);
            extract_animation_names(prop, &resolved_b, dest);
        }
    };
    let extract_vars = |value: &str, dest: &mut std::collections::BTreeSet<String>| {
        let bytes = value.as_bytes();
        let mut i = 0;
        while i + 2 < bytes.len() {
            if &bytes[i..i + 2] == b"--" {
                let start = i;
                i += 2;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_'))
                {
                    i += 1;
                }
                if i > start + 2 {
                    dest.insert(value[start..i].to_owned());
                }
            } else {
                i += 1;
            }
        }
    };
    for &id in locked_ids {
        let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
        for node in dom.select(&sel).nodes() {
            for target in std::iter::once(*node).chain(node.descendants_it().filter(|n| n.is_element())) {
                if let Some(st) = target.attr("style") {
                    extract_vars(&st, &mut locked_vars);
                    for d in crate::css_ast::parse_inline_style_declarations(&st) {
                        record_anim_decl(
                            &d.property,
                            &d.value,
                            &before_resolved_vars,
                            &after_resolved_vars,
                            &mut locked_animations,
                        );
                    }
                }
            }
        }
    }
    for (doc_ref, anc_list) in std::iter::once((&dom, locked_anc_before.as_slice())).chain(
        after_dom
            .as_ref()
            .zip(after_sets.as_ref())
            .map(|(d, (_, _, _, a))| (d, a.as_slice())),
    ) {
        for nid in anc_list {
            if let Some(st) = doc_ref.tree.get(nid).and_then(|n| n.attr("style")) {
                for d in crate::css_ast::parse_inline_style_declarations(&st) {
                    if is_ancestor_affecting_property(&d.property) {
                        extract_vars(&d.value, &mut locked_vars);
                        record_anim_decl(
                            &d.property,
                            &d.value,
                            &before_resolved_vars,
                            &after_resolved_vars,
                            &mut locked_animations,
                        );
                    }
                }
            }
        }
    }
    for ast in [&before_ast, &after_ast] {
        for rule in &ast.rules {
            let mut touches_locked = false;
            let mut touches_ancestor = false;
            for arm in &rule.selectors {
                let match_sel = crate::css_ast::strip_pseudo_element_for_dom_match(
                    arm.base_selector.trim(),
                );
                if match_sel.is_empty() {
                    continue;
                }
                if matches!(match_sel.trim(), ":root" | "html" | "body" | "*") {
                    touches_ancestor = true;
                }
                if let Ok(matcher) = dom_query::Matcher::new(&match_sel) {
                    for n in dom.select_matcher(&matcher).nodes() {
                        if locked_dom_nodes.contains(&n.id) {
                            touches_locked = true;
                        }
                        if locked_ancestors.contains(&n.id) {
                            touches_ancestor = true;
                        }
                    }
                }
            }
            if touches_locked {
                for d in &rule.declarations {
                    extract_vars(&d.value, &mut locked_vars);
                    record_anim_decl(
                        &d.property,
                        &d.value,
                        &before_resolved_vars,
                        &after_resolved_vars,
                        &mut locked_animations,
                    );
                }
            }
            if touches_ancestor {
                for d in &rule.declarations {
                    if is_ancestor_affecting_property(&d.property) {
                        extract_vars(&d.value, &mut locked_vars);
                        record_anim_decl(
                            &d.property,
                            &d.value,
                            &before_resolved_vars,
                            &after_resolved_vars,
                            &mut locked_animations,
                        );
                    }
                }
            }
            if !flow_sib_subtrees.is_empty() {
                let mut touches_flow_sib = false;
                for arm in &rule.selectors {
                    let match_sel = crate::css_ast::strip_pseudo_element_for_dom_match(
                        arm.base_selector.trim(),
                    );
                    if !match_sel.is_empty()
                        && let Ok(matcher) = dom_query::Matcher::new(&match_sel)
                        && dom
                            .select_matcher(&matcher)
                            .nodes()
                            .iter()
                            .any(|n| flow_sib_subtrees.contains(&n.id))
                    {
                        touches_flow_sib = true;
                        break;
                    }
                }
                if touches_flow_sib {
                    for d in &rule.declarations {
                        if is_flow_layout_property(&d.property) {
                            extract_vars(&d.value, &mut locked_vars);
                        }
                    }
                }
            }
        }
    }
    for nid in &flow_sib_subtrees {
        if let Some(st) = dom.tree.get(nid).and_then(|n| n.attr("style")) {
            for d in crate::css_ast::parse_inline_style_declarations(&st) {
                if is_flow_layout_property(&d.property) {
                    extract_vars(&d.value, &mut locked_vars);
                }
            }
        }
    }
    for anim in &locked_animations {
        if before_kf.get(anim) != after_kf.get(anim) {
            return Err(Error(
                "Unlock the affected layer before changing @keyframes animations that style or move it."
                    .into(),
            ));
        }
        for body in before_kf
            .get(anim)
            .into_iter()
            .chain(after_kf.get(anim).into_iter())
            .flatten()
        {
            extract_vars(body, &mut locked_vars);
        }
    }
    loop {
        let before_len = locked_vars.len();
        for ast in [&before_ast, &after_ast] {
            for rule in &ast.rules {
                for d in &rule.declarations {
                    if d.property.starts_with("--") && locked_vars.contains(&d.property) {
                        extract_vars(&d.value, &mut locked_vars);
                    }
                }
            }
        }
        for (doc_ref, anc_list) in std::iter::once((&dom, locked_anc_before.as_slice())).chain(
            after_dom
                .as_ref()
                .zip(after_sets.as_ref())
                .map(|(d, (_, _, _, a))| (d, a.as_slice())),
        ) {
            for nid in anc_list {
                if let Some(st) = doc_ref.tree.get(nid).and_then(|n| n.attr("style")) {
                    for d in crate::css_ast::parse_inline_style_declarations(&st) {
                        if d.property.starts_with("--") && locked_vars.contains(&d.property) {
                            extract_vars(&d.value, &mut locked_vars);
                        }
                    }
                }
            }
        }
        if locked_vars.len() == before_len {
            break;
        }
    }

    if let (Some(a_dom), Some((_, locked_ordered_after, _, locked_anc_after))) =
        (after_dom.as_ref(), after_sets.as_ref())
    {
        let collect_anc_inline_deps = |doc: &dom_query::Document, anc_ids: &[dom_query::NodeId]| {
            anc_ids
                .iter()
                .map(|nid| {
                    doc.tree
                        .get(nid)
                        .and_then(|n| n.attr("style"))
                        .map(|st| {
                            crate::css_ast::parse_inline_style_declarations(&st)
                                .into_iter()
                                .filter(|d| {
                                    locked_vars.contains(&d.property)
                                        || is_ancestor_affecting_property(&d.property)
                                })
                                .map(|d| (d.property, d.value.trim().to_owned(), d.important))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        };
        if collect_anc_inline_deps(&dom, &locked_anc_before)
            != collect_anc_inline_deps(a_dom, locked_anc_after)
        {
            return Err(Error(
                "Unlock the affected layer before changing an ancestor CSS token or effect it depends on."
                    .into(),
            ));
        }
        let rule_locked_footprint = |doc: &dom_query::Document,
                                     ordered_locked: &[dom_query::NodeId],
                                     ordered_anc: &[dom_query::NodeId],
                                     matcher: &dom_query::Matcher,
                                     check_anc_deps: bool| {
            let matched: std::collections::HashSet<dom_query::NodeId> =
                doc.select_matcher(matcher).nodes().iter().map(|n| n.id).collect();
            let locked_hits: Vec<usize> = ordered_locked
                .iter()
                .enumerate()
                .filter_map(|(idx, nid)| matched.contains(nid).then_some(idx))
                .collect();
            let anc_hits: Vec<usize> = if check_anc_deps {
                ordered_anc
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, nid)| matched.contains(nid).then_some(idx))
                    .collect()
            } else {
                Vec::new()
            };
            (locked_hits, anc_hits)
        };
        for rule in &before_ast.rules {
            let affects_ancestor_dep = rule.declarations.iter().any(|d| {
                (d.property.starts_with("--") && locked_vars.contains(&d.property))
                    || is_ancestor_affecting_property(&d.property)
            });
            for arm in &rule.selectors {
                let match_sel = crate::css_ast::strip_pseudo_element_for_dom_match(
                    arm.base_selector.trim(),
                );
                if match_sel.is_empty() {
                    continue;
                }
                let Ok(matcher) = dom_query::Matcher::new(&match_sel) else {
                    continue;
                };
                if rule_locked_footprint(&dom, &locked_ordered_before, &locked_anc_before, &matcher, affects_ancestor_dep)
                    != rule_locked_footprint(a_dom, locked_ordered_after, locked_anc_after, &matcher, affects_ancestor_dep)
                {
                    return Err(Error(
                        "Unlock the affected layer before changing ancestor classes or attributes that restyle it."
                            .into(),
                    ));
                }
            }
        }
        if let Some((_, a_flow_ordered, _, a_text_coupled)) = after_flow_sibs.as_ref() {
            let sib_signature = |doc: &dom_query::Document,
                                 ast: &crate::CssDocument,
                                 list: &[dom_query::NodeId],
                                 coupled: &std::collections::HashSet<dom_query::NodeId>| {
                list.iter()
                    .map(|nid| {
                        let node = doc.tree.get(nid);
                        let hook = node
                            .and_then(|n| n.attr("data-d").or_else(|| n.attr("data-desegnos-id")))
                            .map(|v| v.to_string());
                        let tag = node.and_then(|n| n.node_name()).map(|v| {
                            let lower = v.to_ascii_lowercase();
                            if matches!(
                                lower.as_str(),
                                "div" | "section" | "article" | "aside" | "header" | "footer" | "nav" | "main"
                            ) {
                                "block-landmark".to_owned()
                            } else {
                                lower
                            }
                        });
                        let hidden = node.is_some_and(|n| n.has_attr("hidden"));
                        let inline_layout: Vec<(String, String, bool)> = node
                            .and_then(|n| n.attr("style"))
                            .map(|st| {
                                crate::css_ast::parse_inline_style_declarations(&st)
                                    .into_iter()
                                    .filter(|d| is_flow_layout_property(&d.property))
                                    .map(|d| (d.property, d.value.trim().to_owned(), d.important))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let child_tags: Vec<String> = node
                            .map(|n| {
                                n.descendants_it()
                                    .filter(|d| d.is_element())
                                    .filter_map(|d| d.node_name().map(|t| t.to_ascii_lowercase()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let text_key = if node_has_fixed_px_box(doc, ast, *nid) {
                            None
                        } else if coupled.contains(nid) {
                            node.map(|n| normalize_css_whitespace(&n.text()))
                        } else {
                            node.map(|n| format!("lines:{}", n.text().lines().count()))
                        };
                        (hook, tag, hidden, inline_layout, child_tags, text_key)
                    })
                    .collect::<Vec<_>>()
            };
            if sib_signature(&dom, &before_ast, &flow_sib_ordered, &flow_sib_text_coupled)
                != sib_signature(a_dom, &after_ast, a_flow_ordered, a_text_coupled)
            {
                return Err(Error(
                    "Unlock the nearby locked layer before hiding, removing, reordering, or editing layout-affecting content of siblings that move it."
                        .into(),
                ));
            }
            for rule in &before_ast.rules {
                let affects_sib_layout = rule
                    .declarations
                    .iter()
                    .any(|d| is_flow_layout_property(&d.property));
                if !affects_sib_layout {
                    continue;
                }
                for arm in &rule.selectors {
                    let match_sel = crate::css_ast::strip_pseudo_element_for_dom_match(
                        arm.base_selector.trim(),
                    );
                    if match_sel.is_empty() {
                        continue;
                    }
                    let Ok(matcher) = dom_query::Matcher::new(&match_sel) else {
                        continue;
                    };
                    let b_hits: Vec<usize> = {
                        let matched: std::collections::HashSet<_> =
                            dom.select_matcher(&matcher).nodes().iter().map(|n| n.id).collect();
                        flow_sib_ordered
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, nid)| matched.contains(nid).then_some(idx))
                            .collect()
                    };
                    let a_hits: Vec<usize> = {
                        let matched: std::collections::HashSet<_> =
                            a_dom.select_matcher(&matcher).nodes().iter().map(|n| n.id).collect();
                        a_flow_ordered
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, nid)| matched.contains(nid).then_some(idx))
                            .collect()
                    };
                    if b_hits != a_hits {
                        return Err(Error(
                            "Unlock the nearby locked layer before changing sibling classes or attributes that shift it."
                                .into(),
                        ));
                    }
                }
            }
        }
    }

    for (bases, props) in diff_entries {
        let changed_vars: Vec<&str> = props
            .iter()
            .filter(|p| p.starts_with("--"))
            .map(String::as_str)
            .collect();
        let has_non_var = props.iter().any(|p| !p.starts_with("--"));
        let has_ancestor_effect = props
            .iter()
            .any(|p| !p.starts_with("--") && is_ancestor_affecting_property(p));
        let has_flow_layout_effect = props
            .iter()
            .any(|p| !p.starts_with("--") && is_flow_layout_property(p));
        for base in bases {
            if base.is_empty() {
                return Err(Error(
                    "Unlock the affected layer before changing this CSS rule.".into(),
                ));
            }
            let match_sel = crate::css_ast::strip_pseudo_element_for_dom_match(&base);
            let Ok(matcher) = dom_query::Matcher::new(&match_sel) else {
                return Err(Error(
                    "Unlock the affected layer before changing this CSS rule.".into(),
                ));
            };
            let matched = dom.select_matcher(&matcher);
            let hits_locked = matched
                .nodes()
                .iter()
                .any(|n| locked_dom_nodes.contains(&n.id));
            let hits_locked_after = after_dom
                .as_ref()
                .zip(after_sets.as_ref())
                .is_some_and(|(a_dom, (a_locked, _, _, _))| {
                    a_dom
                        .select_matcher(&matcher)
                        .nodes()
                        .iter()
                        .any(|n| a_locked.contains(&n.id))
                });
            if (hits_locked || hits_locked_after) && (has_non_var || !changed_vars.is_empty()) {
                return Err(Error(
                    "Unlock the affected layer before changing CSS rules that match it.".into(),
                ));
            }
            if has_flow_layout_effect && (!flow_sib_roots.is_empty() || after_flow_sibs.is_some()) {
                let hits_sib = matched
                    .nodes()
                    .iter()
                    .any(|n| flow_sib_subtrees.contains(&n.id));
                let hits_sib_after = after_dom
                    .as_ref()
                    .zip(after_flow_sibs.as_ref())
                    .is_some_and(|(a_dom, (_, _, a_sibs, _))| {
                        a_dom
                            .select_matcher(&matcher)
                            .nodes()
                            .iter()
                            .any(|n| a_sibs.contains(&n.id))
                    });
                if hits_sib || hits_sib_after {
                    return Err(Error(
                        "Unlock the nearby locked layer before resizing or changing layout properties of siblings that move it."
                            .into(),
                    ));
                }
            }
            if !changed_vars.is_empty() || has_ancestor_effect {
                let is_root_sel = matches!(
                    match_sel.trim(),
                    ":root" | "html" | "body" | "*"
                );
                let hits_ancestor = is_root_sel
                    || matched
                        .nodes()
                        .iter()
                        .any(|n| locked_ancestors.contains(&n.id));
                let hits_ancestor_after = is_root_sel
                    || after_dom
                        .as_ref()
                        .zip(after_sets.as_ref())
                        .is_some_and(|(a_dom, (_, _, a_anc, _))| {
                            a_dom
                                .select_matcher(&matcher)
                                .nodes()
                                .iter()
                                .any(|n| a_anc.contains(&n.id))
                        });
                if (hits_ancestor || hits_ancestor_after)
                    && (has_ancestor_effect || changed_vars.iter().any(|v| locked_vars.contains(*v)))
                {
                    return Err(Error(
                        "Unlock the affected layer before changing an ancestor CSS token or effect it depends on."
                            .into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CascadeLens, CascadeState, ClipMaskPreset, PageCode, SharedPageCode};

    #[test]
    fn commit_boundary_blocks_raw_html_and_css_mutations_to_locked_descendant() {
        let parent = Uuid::new_v4();
        let child = Uuid::new_v4();
        let sibling = Uuid::new_v4();
        let base = SharedPageCode::new(PageCode {
            html: format!(
                r#"<main><div data-d="{parent}" data-d-locked="true"><p data-d="{child}">Locked</p></div><p data-d="{sibling}">Free</p></main>"#
            ),
            css: format!(r#"[data-d="{child}"] {{ color: #111111; }}"#),
            js: String::new(),
        });

        let mut html_tx = DocTransaction::begin(&base);
        html_tx.edit_code(|code| {
            code.html = code.html.replace("Locked", "Tampered");
            Ok(())
        }).unwrap();
        assert!(html_tx.commit(&base).is_err(), "commit must refuse HTML mutation to locked descendant");

        let mut css_tx = DocTransaction::begin(&base);
        let mut decls = BTreeMap::new();
        decls.insert("color".into(), Some("#ff0000".into()));
        css_tx.patch_css(&child.to_string(), None, &decls);
        assert!(css_tx.commit(&base).is_err(), "commit must refuse direct CSS mutation to locked descendant");

        let mut del_tx = DocTransaction::begin(&base);
        del_tx.edit_code(|code| {
            code.html = format!(
                r#"<main><div data-d="{parent}" data-d-locked="true"></div><p data-d="{sibling}">Free</p></main>"#
            );
            Ok(())
        }).unwrap();
        assert!(del_tx.commit(&base).is_err(), "commit must refuse deletion of locked descendant");

        let mut sibling_tx = DocTransaction::begin(&base);
        sibling_tx.edit_code(|code| {
            code.html = code.html.replace("Free", "Updated");
            Ok(())
        }).unwrap();
        let committed = sibling_tx.commit(&base).expect("unlocked sibling edit must succeed");
        assert!(committed.html.contains("Updated"));
        assert!(committed.html.contains("Locked"));

        let mut unlock_tx = DocTransaction::begin(&committed);
        unlock_tx.set_layer_lock(parent, false).unwrap();
        let unlocked = unlock_tx.commit(&committed).expect("unlocking parent must succeed");
        assert!(!unlocked.layer_index().unwrap().locked_by_ancestry(child));
    }

    #[test]
    fn core_inspector_declarations_and_clip_mask_preset_roundtrip() {
        let list_id = Uuid::new_v4();
        let pic_id = Uuid::new_v4();
        let code = SharedPageCode::new(PageCode {
            html: format!(
                r#"<main><ul data-d="{list_id}"><li>One</li></ul><picture data-d="{pic_id}"><img src="a.png" alt="A"></picture></main>"#
            ),
            css: format!(
                r#"[data-d="{list_id}"] {{ list-style: square inside; padding-inline: 24px; }}
[data-d="{pic_id}"] > img {{ clip-path: circle(50%); object-fit: contain; }}"#
            ),
            js: String::new(),
        });
        let lens = CascadeLens::from_shared(&code, 1440.0);
        let list_decls = lens.inspector_declarations(list_id, CascadeState::Default);
        assert_eq!(list_decls.get("list-style-type").map(|d| d.resolved_value.as_str()), Some("square"));
        assert_eq!(list_decls.get("list-style-position").map(|d| d.resolved_value.as_str()), Some("inside"));
        assert_eq!(list_decls.get("padding-left").map(|d| d.resolved_value.as_str()), Some("24px"));
        assert_eq!(list_decls.get("padding-right").map(|d| d.resolved_value.as_str()), Some("24px"));

        let pic_decls = lens.inspector_declarations(pic_id, CascadeState::Default);
        let clip = pic_decls.get("clip-path").expect("picture clip-path propagated");
        assert_eq!(ClipMaskPreset::from_css(&clip.resolved_value), ClipMaskPreset::Circle);
        assert_eq!(pic_decls.get("object-fit").map(|d| d.resolved_value.as_str()), Some("contain"));
        assert_eq!(ClipMaskPreset::from_css("circle(50% at center)"), ClipMaskPreset::Circle);
        assert_eq!(ClipMaskPreset::from_css("inset(0px round 16px)"), ClipMaskPreset::Rounded);
        assert_eq!(ClipMaskPreset::from_css("inset(0 round 9999px)"), ClipMaskPreset::Pill);
        assert_eq!(ClipMaskPreset::from_css("polygon(50% 0, 100% 50%, 50% 100%, 0 50%)"), ClipMaskPreset::Diamond);
        assert_eq!(ClipMaskPreset::from_css("polygon(25% 0, 75% 0, 100% 50%, 75% 100%, 25% 100%, 0 50%)"), ClipMaskPreset::Hexagon);
        for preset in ClipMaskPreset::ALL {
            assert_eq!(ClipMaskPreset::from_id(preset.id()), preset);
            if let Some(css) = preset.to_css() {
                assert_eq!(ClipMaskPreset::from_css(css), preset);
            }
        }
    }
}
