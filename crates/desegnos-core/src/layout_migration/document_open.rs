//! Plan a checked projection of persisted legacy layouts before opening a session.

use std::collections::BTreeSet;
use uuid::Uuid;

use crate::Project;
use super::document_projection::{
    prepare_eligible_document_layouts, prepare_entire_document_project, prepare_independent_document_layouts,
};

/// A normal Open may materialize complete supported artwork before a session
/// becomes mutable. This never touches the saved file or private recovery.
pub fn prepare_document_open(project: &Project) -> Option<Project> {
    let eligible = automatically_convertible_legacy_layouts(project);
    if eligible.is_empty() { return None; }
    let all_eligible = project.pages.iter().all(|page| page.sizes.iter().all(|layout|
        layout.document_source().is_some() || eligible.contains(&(page.id, layout.id))));
    // Try the supported set together before resorting to the bounded
    // per-layout retry. One known compatibility layout must not prevent
    // every eligible artboard in a larger file from being opened as source.
    let candidate = if all_eligible {
        prepare_entire_document_project(project, &eligible).ok()
    } else {
        prepare_eligible_document_layouts(project, &eligible.iter().copied().collect::<Vec<_>>(), &eligible).ok()
    }.or_else(|| prepare_independent_document_layouts(project, &eligible))?;
    (project.pointers == candidate.pointers
        && project.pointer_states() == candidate.pointer_states()).then_some(candidate)
}

/// Ordinary edits can eliminate the last compatibility dependency, for
/// example by deleting a Play pointer with a missing donor. Promote only
/// newly eligible scopes in the same committed edit, never a remotely
/// leased layout or an unchanged compatibility scope.
pub(crate) fn promote_unblocked_layouts(
    before: &Project, after: &Project, leased: Option<(Uuid, Uuid)>,
    retry_edited_layouts: bool,
) -> Option<Project> {
    let old = automatically_convertible_legacy_layouts(before);
    let eligible = automatically_convertible_legacy_layouts(after);
    let mut unblocked: BTreeSet<_> = eligible.difference(&old).copied()
        .filter(|scope| Some(*scope) != leased
            && before.page(scope.0).ok().and_then(|page| page.size(scope.1))
                .is_some_and(|layout| layout.document_source().is_none()))
        .collect();
    // A removed layer can also eliminate a fidelity blocker inside an
    // otherwise eligible layout. Only retry changed scopes whose original
    // projection really was rejected, not every legacy delete in isolation.
    if retry_edited_layouts {
        for scope in eligible.intersection(&old).copied().filter(|scope| {
            Some(*scope) != leased && before.page(scope.0).ok().and_then(|page| page.size(scope.1))
                .zip(after.page(scope.0).ok().and_then(|page| page.size(scope.1)))
                .is_some_and(|(prior, next)| prior != next)
        }).take(32) {
            if prepare_eligible_document_layouts(before, &[scope], &old).is_err() {
                unblocked.insert(scope);
            }
        }
    }
    if unblocked.is_empty() { return None; }
    let scopes: Vec<_> = unblocked.iter().copied().collect();
    prepare_eligible_document_layouts(after, &scopes, &unblocked).ok()
        .or_else(|| prepare_independent_document_layouts(after, &unblocked))
}

/// Enable ordinary migration for simple native, authored and mixed trees.
/// Projection must expand historical slots and keep every old editor layer
/// in live source or its explicitly recoverable archive. Unverified complex
/// Play and authored metadata dependencies retain compatibility.
pub(super) fn automatically_convertible_legacy_layouts(project: &Project) -> BTreeSet<(Uuid, Uuid)> {
    fn plain(
        node: &crate::Element, native: bool, can_embed: &dyn Fn(&str) -> bool,
        authored: Option<&crate::LayerIndex>,
    ) -> bool {
        use crate::ElementKind;
        (matches!(node.kind, ElementKind::Box | ElementKind::Text | ElementKind::Group | ElementKind::Button
            | ElementKind::Ellipse | ElementKind::Line | ElementKind::Path { .. } | ElementKind::Image | ElementKind::Link)
            || matches!(node.kind, ElementKind::Input { .. } | ElementKind::Select { .. }
                | ElementKind::Textarea | ElementKind::Checkbox | ElementKind::Radio | ElementKind::Code { .. }
                | ElementKind::Audio | ElementKind::Video)
            || matches!(node.kind, ElementKind::Embed) && {
                let native_url = || node.url.as_deref().is_some_and(|url|
                    url.starts_with("http://") || url.starts_with("https://") || can_embed(url));
                // Mixed layouts can contain native model slots or dormant
                // roots as well as real authored frames. Only a live
                // authored hook dictates the actual semantic control.
                // The normal checked projection still verifies expansion,
                // unique frame ownership, ancestry and runtime parity.
                match authored.and_then(|index| index.get(node.id)).filter(|_| !native) {
                    None => native_url(),
                    Some(entry) => entry.direct_remote_embed || entry.inline_sandboxed_embed
                        || entry.embed_page.is_some() && node.url.as_deref().is_some_and(can_embed),
                }
            })
            && node.children.iter().all(|child| plain(child, native, can_embed, authored))
    }
    fn uses_definition(node: &crate::Element, protected: &BTreeSet<Uuid>) -> bool {
        node.link.is_some_and(|id| protected.contains(&id))
            || node.children.iter().any(|child| uses_definition(child, protected))
    }

    // A definition containing an internal embed is valid only in a page
    // that can actually resolve that route. Global classification made one
    // absent/self-referential site block unrelated instances of the library.
    let protected_definitions_for_page = |can_embed: &dyn Fn(&str) -> bool| {
        let mut protected_definitions: BTreeSet<_> = project.linked.iter()
            .filter(|(_, definition)| !plain(&definition.master, true, can_embed, None))
            .map(|(&id, _)| id).collect();
        // A supported wrapper can still contain an unsupported nested instance.
        loop {
            let affected = project.linked.iter().filter(|(id, definition)|
                !protected_definitions.contains(*id) && uses_definition(&definition.master, &protected_definitions))
                .map(|(&id, _)| id).collect::<Vec<_>>();
            if affected.is_empty() { break; }
            protected_definitions.extend(affected);
        }
        protected_definitions
    };

    use crate::{PlayAction, PointerSource, PointerTarget};
    // Wiring is a saved export receipt, not runtime JS. Migration
    // checks the original pointer state separately, while projection's
    // carry_document_pointer_behaviours verifies actual cached programs
    // and their selector hooks before any layout can be adopted.
    let needs_legacy_visibility = |id| project.layout_owner(id)
        .and_then(|(page, size)| project.page(page).ok()?.size(size))
        .is_none_or(|layout| layout.document_source().is_none()
            && layout.code().is_some_and(|code| {
                if code.layer_index().is_ok_and(|index| index.get(id).is_some()) {
                    // A sibling's old slot does not block this live target.
                    return false;
                }
                if !code.has_model_slots() {
                    return true; // archive-only target, not a renderable hook
                }
                let dom = dom_query::Document::from(code.html.as_str());
                let slots = dom.select(&format!(
                    "template[{}][data-d=\"{id}\"]", crate::code_index::MODEL_SLOT,
                ));
                // Expanded slots have exact document hooks. Untagged inert
                // clipboard templates are deliberately not Play targets.
                slots.nodes().len() != 1
            }));
    let mut protected = BTreeSet::new();
    for pointer in &project.pointers {
        let targets = match &pointer.play {
            Some(PlayAction::Swap { element, with_element })
                if swap_can_use_document_runtime(project, *element, *with_element) => continue,
            Some(PlayAction::Swap { element, with_element }) => vec![*element, *with_element],
            Some(PlayAction::Show { element } | PlayAction::Hide { element } | PlayAction::Toggle { element })
                if needs_legacy_visibility(*element) => vec![*element],
            // Go To only selects the target page and its first artboard; unlike
            // authored Show it does not need to reconstruct a CSS display state.
            Some(PlayAction::GoTo { .. }) => continue,
            _ => continue,
        };
        let mut include = |page: Uuid, size: Option<Uuid>| {
            if let Ok(page) = project.page(page) {
                protected.extend(page.sizes.iter().filter(|layout| size.is_none_or(|id| id == layout.id))
                    .map(|layout| (page.id, layout.id)));
            }
        };
        match pointer.from {
            PointerSource::Boundary { page_id, size_id }
            | PointerSource::Element { page_id, size_id, .. } => include(page_id, size_id),
        }
        match pointer.to {
            PointerTarget::Boundary { page_id, size_id }
            | PointerTarget::Element { page_id, size_id, .. } => include(page_id, size_id),
            _ => {}
        }
        for target in targets {
            if let Ok(page) = project.page(target) {
                include(page.id, None);
            } else if let Some((page, size)) = project.layout_owner(target) {
                include(page, Some(size));
            } else {
                // The explicit source and destination scopes are already
                // protected. Also keep any layout that carries this unresolved
                // identifier in authored source (such as a generated DOM
                // alias), without blocking unrelated artboards.
                let identifier = target.to_string();
                for page in &project.pages {
                    for layout in &page.sizes {
                        if layout.code().is_some_and(|source|
                            source.layer_index().is_ok_and(|index| index.get(target).is_some())
                                || source.has_dormant_hook(target)
                                || source.html.contains(&identifier) || source.css.contains(&identifier)
                                || source.js.contains(&identifier))
                        {
                            include(page.id, Some(layout.id));
                        }
                    }
                }
            }
        }
    }
    let mut eligible = BTreeSet::new();
    for page in &project.pages {
        let can_embed = |url: &str| page.output.needs_ai() && project.pages.iter().any(|target|
            target.path == url && page.id != target.id && target.included && target.output.needs_ai());
        let protected_definitions = protected_definitions_for_page(&can_embed);
        for layout in &page.sizes {
            if layout.document_source().is_some() || protected.contains(&(page.id, layout.id)) {
                continue;
            }
            let native = layout.code().is_none();
            let index = layout.code().and_then(|source| source.layer_index().ok());
            if layout.elements().iter().all(|node|
                plain(node, native, &can_embed, index.as_deref()) && !uses_definition(node, &protected_definitions))
            {
                eligible.insert((page.id, layout.id));
            }
        }
    }
    eligible
}


pub(crate) fn swap_can_use_document_runtime(project: &Project, target: Uuid, donor: Uuid) -> bool {
    native_free_swap_is_transferable(project, target, donor)
        || authored_box_swap_is_transferable(project, target, donor)
}

// Preserve an existing authored Play path, not a general conversion of
// arbitrary DOM. Both endpoints already use the exact empty-box paint
// branch before migration; no subtree or document identity is copied.
fn authored_box_swap_is_transferable(project: &Project,target:Uuid,donor:Uuid) -> bool {
    if target==donor { return false; }
    let Some((page,size))=project.layout_owner(target) else { return false };
    if project.layout_owner(donor)!=Some((page,size)) { return false; }
    let Some(layout)=project.page(page).ok().and_then(|page|page.size(size)) else {return false};
    let Some(code)=layout.code().filter(|code|!code.has_model_slots()) else {return false};
    let dom=dom_query::Document::from(code.html.as_str());
    [target,donor].into_iter().all(|id| {
        let Some(model)=layout.elements().iter().find(|layer|layer.id==id) else {return false};
        if !matches!(model.kind,crate::ElementKind::Box) || !model.children.is_empty()
            || model.link.is_some() || model.url.is_some() || model.image.is_some()
            || model.meta.html_tag.is_some() || model.style.color_filter.is_some()
            || model.style.artwork_transform.is_some() || model.style.clip_path.is_some()
        {
            return false;
        }
        let nodes=dom.select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#));
        let [node]=nodes.nodes() else {return false};
        node.node_name().as_deref()==Some("div")
            && node.attr(crate::layer_index::ISOLATED_EDITOR_KIND).or_else(||node.attr("data-d-kind"))
                .as_deref()==Some("box")
            && node.children().is_empty()
    })
}

/// Native box paint is already expressible in the document. For child
/// replacement, accept only static free Box/Group trees from one artboard.
/// Across artboards, native Box/Group trees can carry checked detached paint.
pub(crate) fn native_free_swap_is_transferable(project: &Project, target: Uuid, replacement: Uuid) -> bool {
    fn static_subtree(project: &Project, node: &crate::Element, visible: bool) -> bool {
        use crate::ElementKind;
        let shape = match &node.kind {
            ElementKind::Box | ElementKind::Group => node.text.is_empty(),
            ElementKind::Ellipse | ElementKind::Line => node.text.is_empty() && node.children.is_empty(),
            ElementKind::Text | ElementKind::Button => node.children.is_empty()
                && node.meta.html_tag.is_none(),
            ElementKind::Image => node.text.is_empty() && node.children.is_empty()
                && node.image.and_then(|id| project.pictures.get(&id)).is_some_and(|asset|
                    asset.mime()=="image/jpeg" || asset.mime()=="image/png"
                        && !asset.bytes().windows(4).any(|signature|signature==b"acTL")),
            ElementKind::Path { path } => {
                let plain_fill = node.style.fill.as_deref().is_none_or(crate::limits::is_hex_colour);
                let painted_stroke = node.style.stroke.width > 0.
                    && node.style.stroke.color.as_deref().is_some_and(crate::limits::is_hex_colour);
                // These shapes emit a single inline path, with no local
                // definitions or seam overlays that the clone would inherit.
                node.text.is_empty() && node.children.is_empty() && plain_fill
                    && (!path.closed || painted_stroke)
                    && !node.style.shadow.inset && node.style.shadows.iter().all(|shadow| !shadow.inset)
            }
            _ => false,
        };
        shape && (!visible || node.visible) && node.layout.is_free()
            && node.link.is_none() && node.url.is_none()
            && (matches!(node.kind,ElementKind::Image) || node.image.is_none())
            && node.style.clip_path.is_none() && node.style.color_filter.is_none()
            && node.children.iter().all(|child| static_subtree(project, child, true))
    }
    // Find siblings through the actual native owner tree, not only its
    // roots. Free containers give their children a common containing block;
    // layout-managed/linked/hidden ancestors still require separate proof.
    fn find_native_sibling(
        nodes: &[crate::Element], id: Uuid, parent: Option<Uuid>,
    ) -> Option<(Option<Uuid>, &crate::Element)> {
        for node in nodes {
            if node.id == id { return Some((parent,node)); }
            if node.kind.holds_children() && node.layout.is_free() && node.link.is_none() && node.visible
                && let Some(found) = find_native_sibling(&node.children,id,Some(node.id))
            {
                return Some(found);
            }
        }
        None
    }
    let find = |id, require_visible: bool| {
        let (page, size) = project.layout_owner(id)?;
        let layout = project.page(page).ok()?.size(size)?;
        if layout.code().is_some() { return None; }
        let (parent, layer) = find_native_sibling(layout.elements(),id,None)?;
        (matches!(layer.kind, crate::ElementKind::Box | crate::ElementKind::Group)
            && static_subtree(project, layer, require_visible)).then_some(((page, size), parent, layer))
    };
    let Some(((owner, a_parent, a), (replacement_owner, b_parent, b))) =
        find(target, true).zip(find(replacement, false)) else { return false };
    if a.kind != b.kind || a.id == b.id || a_parent != b_parent { return false; }
    if owner != replacement_owner {
        if a_parent.is_some() || b_parent.is_some() { return false; }
        fn detached_box_tree(node: &crate::Element, depth: usize) -> bool {
            depth <= 6 && (matches!(node.kind,crate::ElementKind::Box | crate::ElementKind::Group
                    | crate::ElementKind::Ellipse | crate::ElementKind::Line | crate::ElementKind::Path { .. }
                    | crate::ElementKind::Image)
                || matches!(node.kind,crate::ElementKind::Text|crate::ElementKind::Button)
                    && super::detached_play::portable_play_font(&node.style.text_style.font_family))
                && node.children.iter().all(|child| detached_box_tree(child,depth+1))
        }
        if !detached_box_tree(a,0) || !detached_box_tree(b,0) { return false; }
    }
    // A cached program may attach behavior to child hooks. Its semantics
    // are not part of this structural native-clone proof.
    if (!a.children.is_empty() || !b.children.is_empty()) && project.last_export.as_ref()
        .is_some_and(|export| !export.behaviours.is_empty())
    {
        return false;
    }
    let mut style = a.style.clone();
    style.fill = b.style.fill.clone();
    style.radius = b.style.radius;
    style.corner_radii = b.style.corner_radii;
    style.opacity = b.style.opacity;
    style.stroke = b.style.stroke.clone();
    style.shadow = b.style.shadow.clone();
    style.shadows = b.style.shadows.clone();
    style == b.style
}
