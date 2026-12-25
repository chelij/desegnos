//! Materialize historical artwork before exposing a mutable document session.

use crate::{
    Element, Error, Page, Project, Result, page_file,
    canvas_document::{CanvasDocument, export_canvas_with_style_tokens},
};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
use uuid::Uuid;

/// Read-only checked projection of a legacy layout. Runtime behaviour is kept separate from
/// authored JavaScript so a future storage cutover does not persist a second copy of it.
#[derive(Debug)]
pub struct LegacyLayoutProjection {
    pub code: crate::SharedPageCode,
    pub assets: BTreeMap<String, Arc<Vec<u8>>>,
    pub runtime_js: String,
}

impl LegacyLayoutProjection {
    /// Prepare the current rendered DOM without model placeholders, from an untouched project.
    ///
    /// This is migration preflight, not a storage operation. Callers cannot discard the old model
    /// until its editor metadata and project-level asset bindings have also been migrated.
    pub fn prepare(project: &Project, page: Uuid, size: Uuid) -> Result<Self> {
        use crate::code_index::MODEL_SLOT;
        use crate::layer_index::layer_hook;

        let owner = project.page(page)?;
        let layout = owner
            .size(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let wanted = crate::elements::resolve_layout_elements(project, owner, size);
        fn gather(nodes: &[Element], ids: &mut BTreeSet<Uuid>, locks: &mut Vec<Uuid>) {
            for node in nodes {
                ids.insert(node.id);
                if node.locked {
                    locks.push(node.id);
                }
                gather(&node.children, ids, locks);
            }
        }
        let mut ids = BTreeSet::new();
        let mut locked_ids = Vec::new();
        gather(&wanted, &mut ids, &mut locked_ids);
        let authored_js = layout.code().map_or_else(String::new, |code| code.js.clone());
        let slot_selector = format!("template[{MODEL_SLOT}]");
        if let Some(source) = layout.code() {
            let dom = dom_query::Document::from(source.html.as_str());
            let mut seen = BTreeSet::new();
            for node in dom.select(&slot_selector).nodes() {
                // An unhooked template was never expanded by the renderer.
                // Preserve it as inert authored context, including any CSS
                // or JS that observes its exact marker. Missing old layers
                // are independently captured in the dormant source archive.
                if !node.has_attr("data-d") && !node.has_attr("data-desegnos-id") {continue;}
                let id=layer_hook(node)?.ok_or_else(|| Error("A model slot has no valid layer ID.".into()))?;
                if !node.has_attr("data-d") || !ids.contains(&id) || !seen.insert(id) {
                    return Err(Error(format!("Model slot {id} cannot be expanded exactly.")));
                }
            }
        }
        let mut working = project.clone();
        // Use the actual browser painting path with tints, crop/masks and effective link markup,
        // but do not bake slide master/deck overlays into editable source.
        // Generated default rules belong to the render pass. Baking them into
        // authored CSS makes a later project token edit look like an authored
        // override and freezes pinned colours.
        let (_, files) = export_canvas_with_style_tokens(&mut working, page, Some(size), true, false)?;
        let path = page_file(owner).to_lowercase();
        let CanvasDocument { html, css, js: runtime_js, assets } = CanvasDocument::from_files(&path, files)?;
        // Rendering links separate CSS/script assets into authored markup.
        // When compilation only added those generated tags/wrappers, retain
        // the original editor source instead of serializing render scaffolding
        // into it. Exact byte comparison prevents dropping actual author
        // changes or generated mixed-model fragments.
        let html = if let Some(source) = layout.code()
            && !source.html.trim().is_empty() && !source.has_model_slots()
            && {
                let css_file = format!("{}.css", path.trim_end_matches(".html"));
                let script = CanvasDocument::page_script(page);
                [None, Some(script.as_str())].into_iter().any(|script|
                    [false, true].into_iter().any(|behaviours|
                        crate::export::link_page_code(source.html.clone(), &css_file, script, behaviours) == html))
            }
        {
            source.html.clone()
        } else { html };
        let code = crate::SharedPageCode::new(crate::PageCode { html, css, js: authored_js });
        if code.has_model_slots() {
            return Err(Error("The document still contains unexpanded model slots.".into()));
        }
        fn check_pinned_tints(elements: &[Element], code: &crate::SharedPageCode, width: f64) -> Result<()> {
            for element in elements {
                if let Some(filter) = crate::web_codegen::pinned_tint_id(&element.style) {
                    let effective_filter = crate::resolve_element_css_property_from_shared_code_for_width(
                        code, element.id, "filter", width,
                    );
                    if effective_filter.is_none_or(|rule| !rule.contains(&filter)) {
                        return Err(Error(format!(
                            "Layer {} has an authored filter which cannot keep its pinned tint during document conversion.",
                            element.id
                        )));
                    }
                }
                check_pinned_tints(&element.children, code, width)?;
            }
            Ok(())
        }
        let index = code.layer_index()?;
        let mut dormant = crate::DormantLayers::new();
        let mut reserved = (*code).clone();
        let mut captured = BTreeSet::new();
        fn standalone(nodes: &[Element]) -> bool {
            nodes.iter().all(|node| node.link.is_none() && standalone(&node.children))
        }
        fn missing_roots<'a>(
            nodes: &'a [Element], index: &crate::LayerIndex, parent: Option<&'a Element>,
            roots: &mut Vec<(usize, Option<&'a Element>, &'a Element)>,
        ) {
            for (order, node) in nodes.iter().enumerate() {
                if index.get(node.id).is_some() {
                    if node.link.is_none() {
                        missing_roots(&node.children, index, Some(node), roots);
                    }
                } else {
                    roots.push((order, parent, node));
                }
            }
        }
        let mut candidates = Vec::new();
        missing_roots(&wanted, &index, None, &mut candidates);
        for (order, parent, root) in candidates {
            let mut subtree = BTreeSet::new();
            gather(std::slice::from_ref(root), &mut subtree, &mut Vec::new());
            let authored_children = subtree.iter().any(|&id| index.get(id).is_some());
            let original = crate::elements::find_element(&layout.elements(), root.id);
            if authored_children || original.is_none_or(|node| !standalone(std::slice::from_ref(node))) {
                continue;
            }
            let parent_layout = parent.map_or(&crate::ElementLayout::Free, |node| &node.layout);
            let (html, css) = crate::web_codegen::document_insert_fragment(
                project, owner, &reserved, std::slice::from_ref(root), parent_layout,
            )?;
            let snapshot = crate::SharedPageCode::new(crate::PageCode { html, css, js: String::new() });
            let parsed = snapshot.layer_index()?;
            if parsed.document_order().iter().copied().collect::<BTreeSet<_>>() != subtree {
                continue;
            }
            check_pinned_tints(std::slice::from_ref(root), &snapshot, f64::from(layout.width))?;
            captured.extend(subtree);
            let crate::PageCode { html, css, .. } = snapshot.into_inner();
            reserved.css.push_str(&css);
            dormant.insert(root.id, crate::DormantLayerSource {
                html, css, order, parent: parent.map(|node| node.id),
            });
        }
        let mut live = wanted.clone();
        omit_archived(&mut live, &dormant);
        check_pinned_tints(&live, &code, f64::from(layout.width))?;
        if let Some(missing) = ids.into_iter().find(|&id| index.get(id).is_none() && !captured.contains(&id)) {
            fn label(nodes: &[Element], id: Uuid) -> Option<String> {
                for node in nodes {
                    if node.id == id { return Some(node.label()); }
                    if let Some(name) = label(&node.children, id) { return Some(name); }
                }
                None
            }
            let name = label(&wanted, missing).unwrap_or_else(|| missing.to_string());
            return Err(Error(format!(
                "{} / {}: layer “{}” has no corresponding editable document layer. The original was not changed.",
                owner.name, layout.label, name,
            )));
        }
        // Preserve explicit editor locks when preparing legacy artwork. A flag
        // already authored in the document takes precedence over the mirror.
        let authored_index = layout.code().and_then(|source| source.layer_index().ok());
        let mut document = crate::DocTransaction::begin(&code);
        let mut metadata = crate::PrivateLayerMetadata::new();
        for id in locked_ids {
            if index.get(id).is_some_and(|entry| entry.editor_locked.is_none()) {
                if authored_index.as_ref().is_some_and(|source| source.get(id).is_some()) {
                    // Preserve the authored attribute bytes during projection.
                    // Later annotation can choose a DOM marker only after
                    // checking the authored stylesheet and scripts.
                    metadata.insert(id,crate::PrivateLayerProperties { locked:Some(true), ..Default::default() });
                } else {
                    document.set_layer_lock(id, true)?;
                }
            }
        }
        document.replace_private_layer_metadata(metadata)?;
        let code = document.commit(&code)?.with_dormant_layers(dormant)?;
        Ok(Self { code, assets, runtime_js })
    }
}

fn omit_archived(nodes: &mut Vec<Element>, dormant: &crate::DormantLayers) {
    nodes.retain_mut(|node| {
        if dormant.contains_key(&node.id) { return false; }
        omit_archived(&mut node.children, dormant);
        true
    });
}

impl Project {
    /// True when this nonempty project already has one artwork source per
    /// layout. A canonical layout can be empty, but still has a document.
    pub fn has_only_document_layouts(&self) -> bool {
        !self.pages.is_empty() && self.pages.iter().flat_map(|page| &page.sizes)
            .all(|layout| layout.document_source().is_some())
    }
    /// An edit is atomic across every layout. Once a layout has been converted,
    /// commands and generated snapshots must never reinstall its model mirror.
    pub(crate) fn validate_document_artwork_transition(&self, next: &Self, document_only: bool) -> Result<()> {
        use crate::validation::ensure;
        const MESSAGE: &str = "This edit would reintroduce model-based artwork into a document layout.";
        if self.pages.ptr_eq(&next.pages) { return Ok(()); }
        for page in &next.pages {
            let previous = self.page(page.id).ok();
            if previous.is_some_and(|old| old.sizes.ptr_eq(&page.sizes)) { continue; }
            for layout in &page.sizes {
                let before = previous.and_then(|old| old.size(layout.id)).and_then(crate::PageSize::document_source);
                let after = layout.document_source();
                ensure(!(document_only || before.is_some()) || after.is_some(), MESSAGE)?;
                if let Some(code) = after
                    && before.is_none_or(|original| !original.same_snapshot(code))
                {
                    code.layer_index().map_err(|error|
                        Error(format!("{} / {}: {error}", page.name, layout.label)))?;
                }
            }
        }
        Ok(())
    }

}

/// Prepare a canonical project in memory; no database writes are made here.
pub fn prepare_document_projects(project: &Project) -> Result<Project> {
    let eligible = super::document_open::automatically_convertible_legacy_layouts(project);
    prepare_entire_document_project(project, &eligible)
}

pub(super) fn prepare_entire_document_project(
    project: &Project, eligible: &BTreeSet<(Uuid, Uuid)>,
) -> Result<Project> {
    let scopes: Vec<_> = project.pages.iter().flat_map(|page|
        page.sizes.iter().map(|size| (page.id, size.id))).collect();
    let mut candidate = prepare_eligible_document_layouts(project, &scopes, eligible)?;
    candidate.prune_document_layer_notes();
    Ok(candidate)
}

/// Check independent candidate layouts when a project-wide migration is
/// blocked. Each accepted scope retains its real DOM/runtime and participates
/// in one working snapshot; a refused scope remains the original layout.
pub(crate) fn prepare_independent_document_layouts(
    project: &Project, eligible: &std::collections::BTreeSet<(Uuid, Uuid)>,
) -> Option<Project> {
    if eligible.is_empty() { return None; }
    let scopes: Vec<_> = project.pages.iter().flat_map(|page| page.sizes.iter()
        .filter(|layout| layout.document_source().is_none() && eligible.contains(&(page.id,layout.id)))
        .map(|layout| (page.id,layout.id))).collect();
    let mut candidate = project.clone();
    let mut converted = Vec::new();
    // The whole checked set already failed. Bisect it so one unusual legacy
    // layout doesn't keep every other artboard mutable. Bound the total
    // attempted layout-work, including a file with many unsafe siblings.
    let mut attempts = 32usize;
    let mut work = scopes.len().saturating_mul(6);
    let mut pending = std::collections::VecDeque::new();
    let middle = scopes.len()/2;
    if middle == 0 { return None; }
    pending.extend([&scopes[..middle],&scopes[middle..]]);
    while let Some(batch) = pending.pop_front() {
        if attempts == 0 || batch.len() > work { continue; }
        attempts -= 1;
        work -= batch.len();
        match prepare_eligible_document_layouts(&candidate,batch,eligible) {
            Ok(next) => {
                candidate = next;
                converted.extend_from_slice(batch);
            }
            Err(_) if batch.len() > 1 => {
                let middle=batch.len()/2;
                pending.extend([&batch[..middle],&batch[middle..]]);
            }
            Err(_) => {}
        }
    }
    // A later independent conversion must not change an earlier one's paint
    // dependencies, even when both layouts share an export plan.
    (!converted.is_empty() && converted.into_iter().all(|(page,size)| {
        let Ok(page)=project.page(page) else { return false; };
        page.size(size).is_some_and(|layout| verify_layout_artwork(project,&candidate,page,layout).is_ok())
    })).then_some(candidate)
}

/// Upgrade just the receiving layout of a checked structural edit. Do not
/// change neighboring artwork or copy it from a different layout.
pub(crate) fn prepare_document_layout(project: &Project, page_id: Uuid, size_id: Uuid) -> Result<Project> {
    prepare_document_layouts(project, &[(page_id,size_id)])
}

/// Materialize a scoped batch without recompiling existing artwork or writing
/// each partial import to the project. Pointer endpoints are checked together.
pub fn prepare_document_layouts(project: &Project, layouts: &[(Uuid,Uuid)]) -> Result<Project> {
    let eligible = super::document_open::automatically_convertible_legacy_layouts(project);
    prepare_eligible_document_layouts(project, layouts, &eligible)
}

pub(super) fn prepare_eligible_document_layouts(
    project: &Project,
    layouts: &[(Uuid, Uuid)],
    eligible: &BTreeSet<(Uuid, Uuid)>,
) -> Result<Project> {
    let mut candidate = project.clone();
    for &(page_id,size_id) in layouts {
        let page = project.page(page_id)?;
        let size = page.size(size_id).ok_or_else(|| Error("This layout no longer exists.".into()))?;
        crate::validation::ensure(
            size.document_source().is_some() || eligible.contains(&(page_id,size_id)),
            format!("{} / {} still uses legacy Play or artwork that cannot be converted without changing its behavior.", page.name, size.label),
        )?;
        prepare_layout_artwork(project, &mut candidate, page, size)?;
    }
    // A remote donor has no element in the target frame. Both generated
    // documents must be ready before the old model swap path can be retired.
    for pointer in &project.pointers {
        let Some(crate::PlayAction::Swap {element,with_element})=&pointer.play else {continue};
        let owner=project.layout_owner(*element);
        let donor=project.layout_owner(*with_element);
        if owner==donor || !super::native_free_swap_is_transferable(project,*element,*with_element) {
            continue;
        }
        if !owner.into_iter().chain(donor).any(|scope|layouts.contains(&scope)) {
            continue;
        }
        let marker=|scope:Option<(Uuid,Uuid)>,id| scope.and_then(|(page,size)| {
            let layout=candidate.page(page).ok()?.size(size)?;
            super::detached_play::detached_native_play(layout.document_source()?,id,layout.width,Some(project))
        }).is_some();
        crate::validation::ensure(marker(owner,*element)&&marker(donor,*with_element),
            "A Play Swap with a donor on another artboard must preserve both documents together.")?;
    }
    crate::validation::ensure(project.pointers.iter().all(|pointer|
        pointer.is_broken(project) == pointer.is_broken(&candidate)),
        "The destination cannot be prepared without changing one of its pointer endpoints.")?;
    crate::export::carry_document_pointer_behaviours(project, &mut candidate)?;
    candidate.validate()?;
    for &(page_id,size_id) in layouts {
        let page=project.page(page_id)?;
        let size=page.size(size_id).expect("validated layout");
        verify_layout_artwork(project, &candidate, page, size)?;
    }
    Ok(candidate)
}

fn prepare_layout_artwork(project: &Project, candidate: &mut Project, page: &Page, layout: &crate::PageSize) -> Result<()> {
    if let Some(code) = layout.document_source().filter(|code| !code.html.trim().is_empty()) {
        code.layer_index()?;
        return Ok(());
    }
    crate::DocumentLayerNotes::collect(
        &layout.elements(), candidate.document_layer_notes.entry(layout.id).or_default(),
    );
    let projection = LegacyLayoutProjection::prepare(project, page.id, layout.id)?;
    let view = crate::elements::resolve_layout_elements(project, page, layout.id);
    let migration_error = |error| {
        Error(format!("{} / {}: {error} The original was not changed.", page.name, layout.label))
    };
    let physical = projection.code.layer_index()?;
    let dormant = projection.code.dormant_layers().clone();
    let mut live = view;
    omit_archived(&mut live, &dormant);
    let groups = migrated_flat_groups(&live, &physical);
    let mut code = projection.code.into_inner();
    // If the author uses the original spelling as a selector or data key,
    // the editor stores its migrated display label under a separate
    // attribute; the original selector must keep seeing the same DOM.
    let authored = dom_query::Document::from(code.html.as_str());
    let observes = |attribute: &str, dataset: &str| {
        let css_observes = |css: &str| {
            css.to_ascii_lowercase().contains(attribute)
                || (css.contains('\\') && crate::css_ast::CssDocument::parse(css).rules.iter()
                    .flat_map(|rule| &rule.selectors)
                    .any(|selector| selector.full_selector.to_ascii_lowercase().contains(attribute)))
        };
        let js_observes = |js: &str| js.contains(attribute) || js.contains(dataset);
        css_observes(&code.css) || js_observes(&code.js) || js_observes(&projection.runtime_js)
            || projection.assets.iter().any(|(path, data)| path.ends_with(".js")
                && std::str::from_utf8(data).is_ok_and(js_observes))
            || authored.select("style").nodes().iter().any(|node| css_observes(&node.text()))
            || authored.select("script:not([src])").nodes().iter().any(|node| js_observes(&node.text()))
            || authored.select("*").nodes().iter().any(|node|
                node.attrs().iter().any(|attr| attr.name.local.as_ref().starts_with("on") && js_observes(&attr.value)))
    };
    let name_observed=observes("data-d-name","dName");
    let lock_observed=observes("data-d-locked","dLocked");
    let kind_observed=observes("data-d-kind","dKind");
    let group_marker_observed = !groups.is_empty()
        && observes(crate::layer_index::LOGICAL_GROUP_HIDDEN,"desegnosLogicalHidden");
    let visibility_observed=group_marker_observed || observes("data-d-visible","dVisible");
    let isolate=crate::web_codegen::IsolatedLayerMetadata {
        name:name_observed,
        private_name:name_observed && observes(crate::layer_index::ISOLATED_EDITOR_LABEL,"desegnosEditorLabel"),
        lock:lock_observed,
        private_lock:lock_observed && observes(crate::layer_index::ISOLATED_EDITOR_LOCK,"desegnosEditorLock"),
        kind:kind_observed,
        private_kind:kind_observed && observes(crate::layer_index::ISOLATED_EDITOR_KIND,"desegnosEditorKind"),
        visibility:visibility_observed,
        private_visibility:group_marker_observed
            || visibility_observed && observes(crate::layer_index::ISOLATED_EDITOR_VISIBLE,"desegnosEditorVisible"),
    };
    let private_logical_mask = !groups.is_empty() && isolate.private_visibility;
    let mut labels = crate::PrivateLayerMetadata::new();
    if isolate.private_name || isolate.private_lock || isolate.private_kind || isolate.private_visibility || private_logical_mask {
        fn retain_editor_metadata(
            nodes: &[crate::Element], isolate: crate::web_codegen::IsolatedLayerMetadata,
            groups: &crate::LogicalGroups, private_logical_mask: bool,
            metadata: &mut crate::PrivateLayerMetadata,
        ) {
            for node in nodes {
                let private_group = private_logical_mask && groups.contains_key(&node.id);
                if isolate.private_name || isolate.private_lock || isolate.private_kind || isolate.private_visibility || private_group {
                    metadata.insert(node.id, crate::PrivateLayerProperties {
                        label: isolate.private_name.then(|| node.name.clone().unwrap_or_default()),
                        locked: isolate.private_lock.then_some(node.locked),
                        kind: isolate.private_kind.then(|| crate::web_codegen::layer_kind_token(&node.kind).into()),
                        visible: (isolate.private_visibility || private_group).then_some(node.visible),
                        // Before conversion the flat anchor did not hide its
                        // physical siblings. Only a deliberate editor/Play
                        // group visibility change activates the private mask.
                        logical_hidden: private_group.then_some(false),
                    });
                }
                retain_editor_metadata(&node.children, isolate, groups, private_logical_mask, metadata);
            }
        }
        retain_editor_metadata(&live, isolate, &groups, private_logical_mask, &mut labels);
    }
    crate::web_codegen::annotate_document_layers(&live,&mut code.html,false,isolate)?;
    if layout.code().is_none() {
        let mut composite_hooks = BTreeSet::new();
        let mut remote_paint_hooks = BTreeSet::new();
        let scope = Some((page.id,layout.id));
        for pointer in &project.pointers {
            let Some(crate::PlayAction::Swap { element, with_element }) = &pointer.play else { continue };
            if !super::native_free_swap_is_transferable(project, *element, *with_element) { continue; }
            let owner = project.layout_owner(*element);
            let donor = project.layout_owner(*with_element);
            if owner != donor {
                if owner == scope { remote_paint_hooks.insert(*element); }
                if donor == scope { remote_paint_hooks.insert(*with_element); }
            } else if owner == scope && [*element,*with_element].into_iter().any(|id|
                crate::elements::find_element(layout.elements(), id).is_some_and(|layer| !layer.children.is_empty()))
            {
                composite_hooks.extend([*element, *with_element]);
            }
        }
        for id in remote_paint_hooks {
            code.html = crate::code_index::patch_layer_attributes(
                &code.html, id, &[(crate::layer_index::NATIVE_SWAP_PAINT, Some("box"))],
            )?;
        }
        for id in composite_hooks {
            code.html = crate::code_index::patch_layer_attributes(
                &code.html, id, &[("data-desegnos-play-composite", Some("native"))],
            )?;
        }
    }
    if isolate.visibility {
        validate_isolated_visibility(&live, &code, f64::from(layout.width),isolate.private_visibility).map_err(migration_error)?;
    }
    crate::document_component::bind_components_in_fragment(project, &layout.elements(), &mut code.html)?;
    let code = crate::SharedPageCode::new(code)
        .with_private_layer_metadata(labels).and_then(|code| code.with_logical_groups(groups))
        .and_then(|code| code.with_dormant_layers(dormant))
        .map_err(migration_error)?;
    let index=code.layer_index()?;
    crate::validation::ensure(code.logical_groups().keys().all(|&group|
        index.get(group).is_some_and(|entry| !entry.hide_logical_members)),
        "An existing author visibility marker conflicts with this logical group. The original was not changed.")?;
    check_migrated_ancestry(&live,index.as_ref()).map_err(migration_error)?;
    if layout.code().is_some() {
        check_migrated_editable_controls(&live, index.as_ref()).map_err(migration_error)?;
    }
    crate::DocumentComponentIndex::from_code(project, &code)?;
    let destination = candidate.page_mut(page.id)?.size_mut(layout.id).expect("same layout");
    destination.install_document_source(code).map_err(migration_error)
}

// Canvas rendering may emit internal markup and path differences. Assets,
// JavaScript and editable hooks must still be available.
fn verify_layout_artwork(project: &Project, candidate: &Project, page: &Page, size: &crate::PageSize) -> Result<()> {
    let old = CanvasDocument::for_editor_layout(project, page.id, size.id)?;
    let new = CanvasDocument::for_editor_layout(&candidate, page.id, size.id)?;
    if size.document_source().is_none() {
        guard_migration_metadata(&old, &new, page.name.as_str(), size.label.as_str())?;
    }
    let active = candidate.page(page.id)?.size(size.id).expect("same layout");
    let code = active.code().expect("all layouts have documents");
    let expected_pictures = code.referenced_picture_ids();
    let page_script = CanvasDocument::page_script(page.id);
    let referenced = |document: &CanvasDocument, path: &str| {
        document.html.contains(path) || document.css.contains(path)
    };
    let lost_asset = old.assets.iter().any(|(path, original)| {
        referenced(&old, path)
            && (!referenced(&new, path) || new.assets.get(path) != Some(original))
    });
    if old.js != new.js
        || old.assets.get(&page_script) != new.assets.get(&page_script)
        || lost_asset
        || expected_pictures.iter().any(|picture| {
            let path = crate::export::picture_export_path_for_mime(
                *picture, project.picture_mime(*picture).as_deref(),
            );
            old.assets.get(&path) != new.assets.get(&path)
        }) {
        return Err(Error("This layout cannot keep its runtime scripts or picture assets after document conversion.".into()));
    }
    Ok(())
}

// Preserve only the exact legacy flat case: an empty free Group hook and all
// its children as separate DOM siblings. SharedPageCode validates their real
// parent nodes and rejects overlaps, ancestry cycles and text-bearing
// anchors. Never create a wrapper or change the real document ancestry.
fn migrated_flat_groups(roots: &[Element], index: &crate::LayerIndex) -> crate::LogicalGroups {
    let mut groups = crate::LogicalGroups::new();
    fn visit(nodes: &[Element], index: &crate::LayerIndex, groups: &mut crate::LogicalGroups) {
        for node in nodes {
            if matches!(node.kind, crate::ElementKind::Group)
                && matches!(node.layout, crate::ElementLayout::Free)
                && !node.children.is_empty()
                && let Some(group) = index.get(node.id)
                && group.children.is_empty()
                && node.children.iter().all(|child| {
                    index.get(child.id).is_some_and(|entry| entry.parent == group.parent)
                })
            {
                groups.insert(node.id, node.children.iter().map(|child| child.id).collect());
            }
            visit(&node.children, index, groups);
        }
    }
    visit(roots, index, &mut groups);
    groups
}

// Opening the same pixels is not sufficient if the first drag loses its
// members. Accept verified editor ancestry, not just tagged DOM ancestry.
fn check_migrated_ancestry(roots: &[Element], index: &crate::LayerIndex) -> Result<()> {
    fn check(nodes: &[Element], parent: Option<&Element>, index: &crate::LayerIndex) -> Result<()> {
        for node in nodes {
            let actual = index.editor_parent(node.id);
            if actual != parent.map(|node| node.id) {
                let expected = parent.map_or_else(
                    || "at the top level".to_owned(),
                    |parent| format!("under “{}”", parent.label()),
                );
                let found = actual.and_then(|id| index.get(id)).map_or_else(
                    || "at the top level".to_owned(),
                    |entry| format!("under “{}”", entry.name.clone().unwrap_or_else(|| entry.id.to_string())),
                );
                return Err(Error(format!(
                    "“{}” is grouped {expected} in the old editor but {found} in the authored document.",
                    node.label(),
                )));
            }
            check(&node.children, Some(node), index)?;
        }
        Ok(())
    }
    // A more deeply nested hook isn't equivalent: clicking and dragging the
    // intervening layer now takes a legacy sibling along with it.
    check(roots, None, index)
}

// Keep the old marker intact for CSS/JS while rejecting migration if the
// author would still hide the target when the editor explicitly shows it.
fn validate_isolated_visibility(nodes: &[Element], code: &crate::PageCode, width: f64, private: bool) -> Result<()> {
    const ERROR: &str = "The authored use of data-d-visible cannot keep editable visibility.";
    fn check(nodes: &[Element], document: &dom_query::Document, code: &crate::PageCode, width: f64, private: bool) -> Result<()> {
        for node in nodes.iter().filter(|node| !node.visible) {
            let selector = format!("[data-d=\"{}\"],[data-desegnos-id=\"{}\"]", node.id, node.id);
            let matches = document.select(&selector);
            let [element] = matches.nodes() else { return Err(Error(ERROR.into())); };
            crate::validation::ensure(element.has_attr("hidden") || element.attr("style")
                .is_some_and(|style| crate::page_code::without_single_literal_inline_hide(&style).is_some()), ERROR)?;
            let revealed = if private { crate::code_index::with_private_editor_visibility(&code.html,node.id,true)? }
                else { crate::code_index::with_editor_visibility(&code.html, node.id, true)? };
            for (property, blocked) in [("display", "none"), ("visibility", "hidden")] {
                let value = crate::resolve_element_css_property_for_width(&revealed, &code.css, node.id, property, width);
                crate::validation::ensure(value.as_deref().is_none_or(|value| {
                    let value = value.split('!').next().unwrap_or(value).trim();
                    !value.eq_ignore_ascii_case(blocked) && !value.contains("var(")
                        && !(property == "visibility" && value.eq_ignore_ascii_case("collapse"))
                }), ERROR)?;
            }
        }
        for node in nodes { check(&node.children, document, code, width,private)?; }
        Ok(())
    }
    check(nodes, &dom_query::Document::from(code.html.as_str()), code, width,private)
}


/// Do not give an authored wrapper a control icon if it lacks an actual
/// editable control. Copy its current DOM when its semantic target survives.
fn check_migrated_editable_controls(nodes: &[Element], index: &crate::LayerIndex) -> Result<()> {
    use crate::ElementKind;
    for node in nodes {
        let layer = index.get(node.id);
        let input_type = layer.and_then(|entry| entry.input_type.as_deref());
        let editable = match &node.kind {
            ElementKind::Input { .. } => input_type.is_some_and(|kind|
                !matches!(kind, "checkbox" | "radio" | "hidden" | "submit" | "reset" | "button" | "image")),
            ElementKind::Checkbox => input_type == Some("checkbox"),
            ElementKind::Radio => input_type == Some("radio"),
            ElementKind::Textarea => layer.is_some_and(|entry| entry.owned_textarea),
            ElementKind::Select { .. } => layer.is_some_and(|entry| entry.option_count.is_some()),
            ElementKind::Code { .. } => layer.is_some_and(|entry| entry.code_language.is_some()),
            ElementKind::Audio => layer.is_some_and(|entry| entry.owned_media.as_deref() == Some("audio")),
            ElementKind::Video => layer.is_some_and(|entry| entry.owned_media.as_deref() == Some("video")),
            ElementKind::Embed => layer.is_some_and(|entry| entry.direct_remote_embed || entry.inline_sandboxed_embed || entry.embed_page.is_some()),
            _ => true,
        };
        crate::validation::ensure(
            editable,
            format!("The authored layer “{}” does not contain the expected editable control.", node.label()),
        )?;
        check_migrated_editable_controls(&node.children, index)?;
    }
    Ok(())
}

// An editor attribute added during migration is observable by author CSS/JS
// even when its owning layer is hidden. Refuse explicit dependencies instead
// of saving changed artwork. This preflight is not a proof for arbitrary JS.
fn guard_migration_metadata(old: &CanvasDocument, new: &CanvasDocument, page: &str, layout: &str) -> Result<()> {
    const METADATA: [(&str, &str); 15] = [
        ("data-desegnos-play-composite", "desegnosPlayComposite"),
        (crate::layer_index::LOGICAL_GROUP_HIDDEN,"desegnosLogicalHidden"),
        (crate::layer_index::NATIVE_SWAP_PAINT, "desegnosNativeSwapPaint"),
        ("data-desegnos-model", "desegnosModel"),
        ("data-d-visible", "dVisible"),
        (crate::layer_index::ISOLATED_EDITOR_VISIBLE, "desegnosEditorVisible"),
        ("data-d-locked", "dLocked"),
        (crate::layer_index::ISOLATED_EDITOR_LOCK,"desegnosEditorLock"),
        ("data-d-kind", "dKind"),
        (crate::layer_index::ISOLATED_EDITOR_KIND,"desegnosEditorKind"),
        ("data-d-name", "dName"),
        (crate::layer_index::ISOLATED_EDITOR_LABEL, "desegnosEditorLabel"),
        ("data-d-component", "dComponent"),
        ("data-d-component-overrides", "dComponentOverrides"),
        ("data-slot", "slot"),
    ];
    let authored_css = old.css.to_ascii_lowercase();
    let inline = dom_query::Document::from(old.html.as_str());
    let inline_css = inline.select("style").nodes().iter()
        .map(|node| node.text().to_ascii_lowercase()).collect::<Vec<_>>();
    let mut inline_js = inline.select("script:not([src])").nodes().iter()
        .map(|node| node.text().to_string()).collect::<Vec<_>>();
    for node in inline.select("*").nodes() {
        inline_js.extend(node.attrs().into_iter().filter(|attr| attr.name.local.as_ref().starts_with("on"))
            .map(|attr| attr.value.to_string()));
    }
    let escaped_selectors = authored_css.contains('\\').then(|| crate::css_ast::CssDocument::parse(&old.css));
    let with_metadata = |document: &dom_query::Document, name| {
        document.select(&format!("[{name}]")).nodes().iter().map(|node| (
            node.attr("data-d").or_else(|| node.attr("data-desegnos-id")),
            node.attr(name),
        )).collect::<Vec<_>>()
    };
    let mut annotated = None;
    for (name, dataset) in METADATA {
        let observed = |js: &str| {
            js.contains(name) || js.contains(&format!("dataset.{dataset}"))
                || js.contains(&format!(r#"dataset["{dataset}"]"#))
                || js.contains(&format!("dataset['{dataset}']"))
        };
        let normalized_uses = |css: &crate::css_ast::CssDocument| css.rules.iter()
            .flat_map(|rule| &rule.selectors)
            .any(|selector| selector.full_selector.to_ascii_lowercase().contains(name));
        let css_uses = authored_css.contains(name)
            || escaped_selectors.as_ref().is_some_and(normalized_uses)
            || inline_css.iter().any(|css| css.contains(name)
                || (css.contains('\\') && normalized_uses(&crate::css_ast::CssDocument::parse(css))));
        let js_uses = observed(&old.js) || inline_js.iter().any(|js| observed(js))
            || old.assets.iter().any(|(path, data)| path.ends_with(".js")
                && std::str::from_utf8(data).is_ok_and(observed));
        if (css_uses || js_uses) && with_metadata(&inline, name) !=
            with_metadata(annotated.get_or_insert_with(|| dom_query::Document::from(new.html.as_str())), name)
        {
            return Err(Error(format!(
                "{page} / {layout}: conversion would change the authored use of {name}. The original was not changed."
            )));
        }
    }
    Ok(())
}


impl Project {
    /// The old code editor bridge is used only for an actual compatibility
    /// layout, including temporary drafts that are checked before conversion.
    pub(crate) fn commit_compatibility_source_edit(
        &mut self, page: Uuid, size: Uuid, before: &crate::SharedPageCode,
        transaction: crate::DocTransaction,
    ) -> Result<()> {
        if self.page(page)?.size(size).and_then(|layout| layout.document_source()).is_some() {
            return self.commit_layout_document(page, size, before, transaction);
        }
        let layout = self.page_mut(page)?.size_mut(size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let current = layout.code().unwrap_or(before).clone();
        let updated = transaction.commit(&current)?;
        let html_changed = current.html != updated.html;
        if layout.elements().is_empty() && !updated.has_model_slots() {
            // Any edit that retires the last legacy slot must enter through
            // the checked source boundary, not the mutable legacy writer.
            return layout.install_document_source(updated);
        }
        layout.try_replace_file_code(Some(updated))?;
        if html_changed && !layout.elements().is_empty() {
            crate::element_edit::project_editor_locks(layout)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod writer_tests {
    use super::*;

    #[test]
    fn standalone_document_install_refuses_slots_without_losing_legacy_artwork() {
        let mut project = Project::new("Layout representation".into(),
            crate::Viewport { width: 800, height: 600 }, crate::Appearance::Light).unwrap();
        let root = crate::empty_element(crate::ElementKind::Box,
            crate::Rect { x: 10., y: 10., width: 100., height: 80. });
        let id = root.id;
        let layout = &mut project.pages[0].sizes[0];
        layout.legacy_elements_mut().push(root);
        let original = layout.clone();
        let code = crate::PageCode {
            html: format!(r#"<template data-d="{id}" data-desegnos-model="{id}"></template>"#),
            css: String::new(), js: String::new(),
        };
        assert!(layout.install_document_source(code.into()).is_err());
        assert_eq!(*layout, original);
    }

    #[test]
    fn document_writer_refuses_a_legacy_layout_before_mutating_it() {
        let mut project = Project::new("Legacy writer boundary".into(),
            crate::Viewport { width: 800, height: 600 }, crate::Appearance::Light).unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let native = crate::empty_element(crate::ElementKind::Box,
            crate::Rect { x: 10., y: 10., width: 100., height: 100. });
        let id = native.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(native);
        let code: crate::SharedPageCode = crate::PageCode {
            html: format!(r#"<main><div data-d="{id}"></div></main>"#), ..Default::default()
        }.into();
        project.pages[0].sizes[0].replace_file_code(Some(code.clone()));
        let mut edit = crate::DocTransaction::begin(&code);
        edit.edit_code(|draft| {
            draft.js = "console.log('host edit');".into();
            Ok(())
        }).unwrap();
        let original = project.clone();
        assert!(project.commit_layout_document(page, size, &code, edit.clone()).is_err());
        assert_eq!(project, original);
        project.commit_compatibility_source_edit(page, size, &code, edit).unwrap();
        assert_eq!(project.pages[0].sizes[0].elements(), original.pages[0].sizes[0].elements());
        assert_eq!(project.pages[0].sizes[0].code().unwrap().js, "console.log('host edit');");
    }
}
