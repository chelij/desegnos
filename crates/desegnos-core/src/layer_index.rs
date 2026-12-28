//! Document-order edit metadata, never a second source of layout geometry or paint.
use crate::{Error, Result};
use dom_query::{Document, NodeRef};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Use this only when a historical author already uses the old name
/// attribute for CSS or scripting. Retaining its spelling would repaint it.
pub(crate) const ISOLATED_EDITOR_LABEL: &str = "data-desegnos-editor-label";
pub(crate) const ISOLATED_EDITOR_LOCK: &str = "data-desegnos-editor-lock";
pub(crate) const ISOLATED_EDITOR_KIND: &str = "data-desegnos-editor-kind";
pub(crate) const ISOLATED_EDITOR_VISIBLE: &str = "data-desegnos-editor-visible";
pub(crate) const LOGICAL_GROUP_HIDDEN: &str = "data-desegnos-logical-hidden";
pub(crate) const NATIVE_SWAP_PAINT: &str = "data-desegnos-native-swap-paint";

/// Editor-only membership for legacy groups whose real DOM roots remain
/// independent within a common tagged ancestor. No paint or geometry is stored here.
pub type LogicalGroups = BTreeMap<Uuid, Vec<Uuid>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerIndexEntry {
    pub id: Uuid,
    pub parent: Option<Uuid>,
    /// Immediate tagged DOM parent. Unlike editor/nearest tagged ancestry,
    /// an untagged intervening element is not treated as this layer's parent.
    pub dom_parent: Option<Uuid>,
    pub children: Vec<Uuid>,
    pub tag: String,
    /// True when this layer is a pure metadata-only logical group with no DOM hook.
    pub virtual_group: bool,
    pub(crate) legacy_runtime_hook: bool,
    pub(crate) input_type: Option<String>,
    pub owned_textarea: bool,
    pub(crate) owned_media: Option<String>,
    pub(crate) option_count: Option<usize>,
    pub(crate) options: Vec<String>,
    pub name: Option<String>,
    pub(crate) isolated_name: bool,
    pub html_hidden: bool,
    pub(crate) hide_logical_members: bool,
    /// Provenance for a checked native Play paint transfer across layouts.
    pub native_swap_paint: bool,
    /// Optional pivot modifier is active even when its CSS value is center.
    pub transform_pivot_enabled: bool,
    /// A physical clipping wrapper owns fixed geometry, not a fit-to-child union.
    pub mask_frame: bool,
    /// A bundled icon is one real SVG layer, not a synthetic Pen path.
    pub ui_icon:bool,
    pub compound_vector:bool,
    pub parametric_shape:Option<String>,
    pub(crate) stroke_box_align: bool,
    pub editor_kind: Option<String>,
    pub(crate) isolated_kind: bool,
    pub code_language: Option<String>,
    pub text: String,
    pub url: Option<String>,
    pub(crate) embed_page: Option<Uuid>,
    pub(crate) embed_file: Option<String>,
    /// A plain authored remote iframe, without inline source or managed routing.
    pub direct_remote_embed: bool,
    /// Inline author content with no competing URL or sandbox permissions.
    pub(crate) inline_sandboxed_embed: bool,
    pub image_source: Option<String>,
    pub(crate) alt_text: Option<String>,
    pub(crate) link_new_tab: bool,
    /// None denotes a legacy layer whose lock state has not been authored.
    pub editor_locked: Option<bool>,
    pub(crate) isolated_lock: bool,
    pub aspect_ratio_locked: bool,
}

impl LayerIndexEntry {
    /// Text shown by Properties belongs to the unique owned control, never
    /// to a surrounding label, caption, or option list.
    pub fn property_control_text(&self, kind: &crate::ElementKind) -> Option<&str> {
        use crate::ElementKind;
        match kind {
            ElementKind::Input { .. } if self.input_type.as_deref().is_some_and(|kind|
                !matches!(kind,"checkbox"|"radio"|"hidden"|"submit"|"reset"|"button"|"image")) => Some(&self.text),
            ElementKind::Textarea if self.owned_textarea => Some(&self.text),
            ElementKind::Select { .. } if self.option_count.is_some() => Some(&self.text),
            _ => None,
        }
    }

    /// Inline text edits target the rendered layer itself. A control owned
    /// by a wrapper is changed through Properties, never by replacing its
    /// visible label; a select likewise edits its choice, not option text.
    pub fn control_text_is_property_only(&self, kind: &crate::ElementKind) -> bool {
        use crate::ElementKind;
        match kind {
            ElementKind::Input { .. } => self.tag != "input",
            ElementKind::Textarea => self.tag != "textarea",
            ElementKind::Select { .. } => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerIndex {
    by_id: BTreeMap<Uuid, LayerIndexEntry>,
    roots: Vec<Uuid>,
    order: Vec<Uuid>,
    iframe_sources: BTreeSet<String>,
    embedded_pages: BTreeSet<Uuid>,
    logical_groups: LogicalGroups,
    editor_parents: BTreeMap<Uuid, Uuid>,
}

/// Non-rendering editor properties for legacy hooks whose HTML attributes
/// are part of the author's CSS or script contract. None leaves that property
/// DOM-derived; an empty label is an explicit editor-side clear.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrivateLayerProperties {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    // Logical memberships are editor-only. This mask lets an explicit
    // group visibility edit preserve legacy author-observed DOM attributes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_hidden: Option<bool>,
    /// Editor-only per-element proportional resize lock (never emitted to exported DOM/CSS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_ratio_locked: Option<bool>,
}

impl PrivateLayerProperties {
    pub fn is_empty(&self) -> bool {
        self.label.is_none()
            && self.locked.is_none()
            && self.kind.is_none()
            && self.visible.is_none()
            && self.logical_hidden.is_none()
            && self.aspect_ratio_locked.is_none()
    }
}

pub type PrivateLayerMetadata = BTreeMap<Uuid, PrivateLayerProperties>;

impl LayerIndex {
    pub(crate) fn parse(html: &str) -> Result<Self> {
        Self::parse_with_editor(html, &LogicalGroups::new(), &PrivateLayerMetadata::new())
    }

    pub(crate) fn parse_with_editor(
        html: &str, groups: &LogicalGroups, metadata: &PrivateLayerMetadata,
    ) -> Result<Self> {
        let document = Document::from(html);
        let mut index = Self::default();
        let mut owned_frames = BTreeMap::new();
        for frame in document.select("body iframe").nodes() {
            if frame.ancestors_it(None).any(|ancestor| is_inert(&ancestor)) {
                continue;
            }
            let owns_layer = |node: &NodeRef<'_>| is_layer_node(node)
                && (node.has_attr("data-d") || node.has_attr("data-desegnos-id"));
            let owner = if owns_layer(frame) { Some(frame.id) } else {
                frame.ancestors_it(None).find(owns_layer).map(|layer|layer.id)
            };
            if let Some(owner) = owner {
                owned_frames.entry(owner).and_modify(|slot| *slot=None).or_insert(Some(*frame));
            }
            if let Some(page) = frame.attr("data-desegnos-embed-page").and_then(|raw| Uuid::parse_str(&raw).ok()) {
                index.embedded_pages.insert(page);
                continue;
            }
            for source in [frame.attr("src"), frame.attr("data-desegnos-embed-src")].into_iter().flatten() {
                let route = source.trim().split(['#', '?']).next().unwrap_or_default();
                if !route.is_empty() && !route.starts_with("//") && !route.contains(':') {
                    index.iframe_sources.insert(route.to_owned());
                }
            }
        }
        for node in document
            .select("body [data-d], body [data-desegnos-id]")
            .nodes()
        {
            if !is_layer_node(node) || node.ancestors_it(None).any(|n| is_inert(&n)) {
                continue;
            }
            let Some(id) = layer_hook(node)? else {
                continue;
            };
            let dom_parent = node.parent().filter(is_layer_node)
                .map(|parent| layer_hook(&parent)).transpose()?.flatten();
            let parent = node
                .ancestors_it(None)
                .filter(is_layer_node)
                .find_map(|ancestor| layer_hook(&ancestor).transpose())
                .transpose()?;
            if !groups.is_empty() {
                if groups.contains_key(&id) && node.children_it(false).any(|child|
                    child.is_element() || child.is_text() && !child.text().trim().is_empty())
                {
                    return Err(Error(format!("Logical group {id} cannot have authored content inside its hook.")));
                }
            }
            let tag = node.node_name().map_or_else(String::new, |tag| tag.to_string());
            let private = metadata.get(&id);
            let editor_kind = private.and_then(|props| props.kind.clone()).or_else(||
                node.attr(ISOLATED_EDITOR_KIND).or_else(|| node.attr("data-d-kind")).map(|value| value.to_string()))
                .or_else(|| node.attr("data-d-group").map(|kind| if kind.as_ref() == "stack" {
                    "stack".to_owned()
                } else { "group".to_owned() }));
            let image = owned_semantic_node(*node, "img");
            let anchor = owned_semantic_node(*node, "a");
            let input = (matches!(tag.as_str(), "input" | "label")
                    || matches!(editor_kind.as_deref(), Some("input" | "checkbox" | "radio")))
                .then(|| unique_owned_semantic_node(*node, "input")).flatten();
            let select = (tag == "select" || editor_kind.as_deref() == Some("select"))
                .then(|| unique_owned_semantic_node(*node, "select")).flatten();
            let textarea = (tag == "textarea" || editor_kind.as_deref() == Some("textarea"))
                .then(|| unique_owned_semantic_node(*node, "textarea")).flatten();
            let media_kind = if matches!(tag.as_str(),"audio"|"video") { Some(tag.as_str()) }
                else { editor_kind.as_deref().filter(|kind|matches!(*kind,"audio"|"video")) };
            let media = media_kind.and_then(|kind|unique_owned_semantic_node(*node,kind));
            // Old wrapper hooks may not have an editor kind yet. Migration
            // can query the owned frame's capabilities, but ordinary layers
            // must not acquire a link from an iframe they merely contain.
            let frame = owned_frames.get(&node.id).copied().flatten();
            let expose_frame_url = tag == "iframe" || editor_kind.as_deref() == Some("embed");
            let snippet = (tag == "pre" || editor_kind.as_deref() == Some("code"))
                .then(|| owned_semantic_node(*node, "code")).flatten();
            let code_language = snippet.and_then(|code| code.attr("data-language")).map(|value| value.to_string());
            let options = select.map(|select| select.descendants_it()
                .filter(|child| child.node_name().as_deref() == Some("option")).collect::<Vec<_>>());
            let text = if let Some(snippet) = snippet.filter(|_| code_language.is_some()) {
                snippet.text().to_string()
            } else if let Some(textarea) = textarea {
                textarea.text().to_string()
            } else if let Some(options) = &options {
                let chosen = options.iter().rev().find(|option| option.has_attr("selected"))
                    .or_else(|| select
                        .filter(|select| !select.has_attr("multiple") && select.attr("size")
                            .and_then(|size| size.parse::<u32>().ok()).unwrap_or(1) <= 1)
                        .and_then(|_| options.iter().find(|option| !option_disabled(option))));
                chosen.map(|option| option.text().to_string()).unwrap_or_default()
            } else if tag == "input" || editor_kind.as_deref() == Some("input") {
                input.and_then(|input| input.attr("placeholder")).map(|text| text.to_string()).unwrap_or_default()
            } else {
                editor_text(node)
            };
            let entry = LayerIndexEntry {
                id,
                parent,
                dom_parent,
                children: Vec::new(),
                tag,
                virtual_group: false,
                legacy_runtime_hook: node.has_attr("data-desegnos-id"),
                input_type: input.map(|input| input.attr("type")
                    .map_or_else(|| "text".into(), |value| value.to_ascii_lowercase())),
                owned_textarea: textarea.is_some(),
                owned_media: media.filter(|media| media.id == node.id || (
                    media.has_attr("src") && !media.descendants_it()
                        .any(|child|child.node_name().as_deref()==Some("source"))
                )).and_then(|node|node.node_name()).map(|tag|tag.to_string()),
                option_count: options.as_ref().map(Vec::len),
                options: options.unwrap_or_default().iter().map(|option| option.text().to_string()).collect(),
                name: match private.and_then(|props| props.label.as_ref()) {
                    Some(label) => (!label.is_empty()).then(|| label.clone()),
                    None => if node.has_attr(ISOLATED_EDITOR_LABEL) {
                        node.attr(ISOLATED_EDITOR_LABEL).filter(|label| !label.trim().is_empty())
                    } else { node.attr("data-d-name").or_else(|| node.attr("aria-label")) }
                        .map(|label| label.to_string()),
                },
                isolated_name: node.has_attr(ISOLATED_EDITOR_LABEL),
                html_hidden: private.and_then(|props| props.visible).map_or_else(||
                    match node.attr(ISOLATED_EDITOR_VISIBLE).as_deref() {
                        Some("true") => false,
                        Some("false") => true,
                        _ => node.has_attr("hidden") || node.attr("data-d-visible").as_deref() == Some("false"),
                    }, |visible| !visible),
                hide_logical_members: private.and_then(|props| props.logical_hidden)
                    .unwrap_or_else(|| node.attr(LOGICAL_GROUP_HIDDEN).as_deref() == Some("true")),
                native_swap_paint: node.attr(NATIVE_SWAP_PAINT).as_deref() == Some("box"),
                transform_pivot_enabled: node.attr(crate::document_pivot::PIVOT_ATTR).as_deref() == Some("true"),
                mask_frame: node.has_attr("data-d-mask"),
                compound_vector:node.has_attr("data-d-compound"),
                ui_icon: node.node_name().as_deref()==Some("svg")&&node.attr("data-d-icon").is_some_and(|value|value.starts_with("lucide:")),
                parametric_shape:crate::document_vector::parametric_from_owner(*node).and_then(|shape|serde_json::to_string(&shape).ok()),
                stroke_box_align: node.has_attr("data-d-stroke-box-align"),
                editor_kind,
                isolated_kind:node.has_attr(ISOLATED_EDITOR_KIND),
                code_language,
                text,
                url: node.attr("href").or_else(|| anchor.and_then(|a| a.attr("href")))
                    .or_else(|| media.and_then(|media|media.attr("src")))
                    .or_else(|| frame.filter(|frame|expose_frame_url && !frame.has_attr("srcdoc"))
                        .and_then(|frame|frame.attr("src")))
                    .or_else(|| node.attr("src").filter(|_| {
                        matches!(node.node_name().as_deref(), Some("video" | "audio"))
                            || node.node_name().as_deref()==Some("iframe")&&!node.has_attr("srcdoc")
                    })).map(|value| value.to_string()),
                embed_page: node.attr("data-desegnos-embed-page")
                    .filter(|_| node.node_name().as_deref() == Some("iframe")
                        && node.attr("sandbox").as_deref() == Some("allow-scripts")
                        && node.has_attr("data-desegnos-embed-src")
                        && !node.has_attr("srcdoc") && !node.has_attr("src"))
                    .and_then(|raw| Uuid::parse_str(&raw).ok()),
                embed_file: node.attr("data-desegnos-embed-src").map(|value| value.to_string()),
                direct_remote_embed: frame.is_some_and(|frame|
                    !frame.has_attr("srcdoc") && !frame.has_attr("data-desegnos-embed-src")
                    && !frame.has_attr("data-desegnos-embed-page") && frame.attr("src")
                        .is_some_and(|src| crate::limits::validate_http_url(&src).is_ok())),
                inline_sandboxed_embed: frame.is_some_and(|frame|
                    frame.has_attr("srcdoc") && frame.attr("src").is_none_or(|src|
                        src.trim().is_empty() || crate::limits::validate_http_url(&src).is_ok())
                    && !frame.has_attr("data-desegnos-embed-src") && !frame.has_attr("data-desegnos-embed-page")
                    // Existing script/form srcdoc stays an opaque-origin
                    // sandbox with precisely its original permissions.
                    // Neither migration nor the URL inspector grants new
                    // permissions or substitutes an external frame address.
                    && frame.attr("sandbox").is_some_and(|permissions|
                        permissions.split_ascii_whitespace().all(|permission|
                            permission.eq_ignore_ascii_case("allow-scripts")
                                || permission.eq_ignore_ascii_case("allow-forms")))),
                image_source: image.and_then(|img| img.attr("src")).map(|value| value.to_string()),
                alt_text: image.and_then(|img| img.attr("alt")).map(|value| value.to_string()),
                link_new_tab: anchor.and_then(|a| a.attr("target")).as_deref() == Some("_blank"),
                editor_locked: private.and_then(|props| props.locked).or_else(||
                    node.attr(ISOLATED_EDITOR_LOCK).or_else(|| node.attr("data-d-locked")).and_then(|value| match value.as_ref() {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => None,
                    })),
                isolated_lock: node.has_attr(ISOLATED_EDITOR_LOCK),
                aspect_ratio_locked: private
                    .and_then(|props| props.aspect_ratio_locked)
                    .unwrap_or(false),
            };
            if index.by_id.insert(id, entry).is_some() {
                return Err(Error(format!(
                    "Layer {id} has more than one document hook."
                )));
            }
            index.order.push(id);
            if let Some(parent) = parent {
                let parent = index.by_id.get_mut(&parent).ok_or_else(|| {
                    Error(format!("Layer {id} appears before its document parent."))
                })?;
                parent.children.push(id);
            } else {
                index.roots.push(id);
            }
        }
        // Validate membership edges and detect cycles before resolving virtual groups.
        let mut virtual_groups = Vec::new();
        for (&group, members) in groups {
            if let Some(owner) = index.get(group) {
                if owner.tag != "div" || owner.editor_kind.as_deref() != Some("group")
                    || !owner.children.is_empty() || !owner.text.trim().is_empty()
                    || owner.url.is_some() || members.is_empty() || members.len() > crate::limits::MAX_ELEMENTS
                {
                    return Err(Error(format!("Logical group {group} needs an empty Group hook and valid members.")));
                }
            } else {
                if members.is_empty() || members.len() > crate::limits::MAX_ELEMENTS {
                    return Err(Error(format!("Logical group {group} needs valid members.")));
                }
                virtual_groups.push(group);
            }
            for &member in members {
                if member == group {
                    return Err(Error("Logical group ancestry is cyclic or too deep.".into()));
                }
                if index.get(member).is_none() && !groups.contains_key(&member) {
                    return Err(Error(format!("Logical group {group} refers to missing layer {member}.")));
                }
                if index.editor_parents.insert(member, group).is_some() {
                    return Err(Error(format!("Logical group {group} needs distinct paint roots under the same tagged ancestor.")));
                }
            }
        }
        // Logical edges connect independent physical paint roots sharing a
        // tagged ancestor; untagged author wrappers must stay in place.
        // Validate each logical chain before any projection follows it; a multi-group
        // cycle would otherwise have no root and silently lose all its art.
        for &member in index.editor_parents.keys() {
            let mut current = member;
            let mut seen = BTreeSet::new();
            while let Some(&parent) = index.editor_parents.get(&current) {
                if !seen.insert(current) || seen.len() > crate::limits::MAX_ELEMENT_DEPTH {
                    return Err(Error("Logical group ancestry is cyclic or too deep.".into()));
                }
                current = parent;
            }
        }
        // Synthesize pure-metadata virtual logical groups bottom-up so nested
        // virtual groups inherit their members' shared DOM ancestor without
        // inserting any DOM node or CSS rule into authored markup.
        let mut remaining_virtual = virtual_groups;
        while !remaining_virtual.is_empty() {
            let mut progressed = false;
            let mut next_round = Vec::new();
            for group in remaining_virtual {
                let members = &groups[&group];
                if !members.iter().all(|member| index.by_id.contains_key(member)) {
                    next_round.push(group);
                    continue;
                }
                let first = &index.by_id[&members[0]];
                let common_parent = first.parent;
                let first_dom_parent = first.dom_parent;
                if !members.iter().all(|member| index.by_id[member].parent == common_parent) {
                    return Err(Error(format!("Logical group {group} needs distinct paint roots under the same tagged ancestor.")));
                }
                let common_dom_parent = if members.iter().all(|member| index.by_id[member].dom_parent == first_dom_parent) {
                    first_dom_parent
                } else {
                    common_parent
                };
                let private = metadata.get(&group);
                let entry = LayerIndexEntry {
                    id: group,
                    parent: common_parent,
                    dom_parent: common_dom_parent,
                    children: Vec::new(),
                    tag: String::new(),
                    virtual_group: true,
                    legacy_runtime_hook: false,
                    input_type: None,
                    owned_textarea: false,
                    owned_media: None,
                    option_count: None,
                    options: Vec::new(),
                    name: private.and_then(|props| props.label.as_ref())
                        .filter(|label| !label.is_empty()).cloned(),
                    isolated_name: false,
                    html_hidden: private.and_then(|props| props.visible).is_some_and(|v| !v),
                    hide_logical_members: private.and_then(|props| props.logical_hidden).unwrap_or(false),
                    native_swap_paint: false,
                    transform_pivot_enabled: false,
                    mask_frame: false,
                    ui_icon: false,
                    compound_vector: false,
                    parametric_shape: None,
                    stroke_box_align: false,
                    editor_kind: Some(private.and_then(|props| props.kind.clone()).unwrap_or_else(|| "group".into())),
                    isolated_kind: false,
                    code_language: None,
                    text: String::new(),
                    url: None,
                    embed_page: None,
                    embed_file: None,
                    direct_remote_embed: false,
                    inline_sandboxed_embed: false,
                    image_source: None,
                    alt_text: None,
                    link_new_tab: false,
                    editor_locked: private.and_then(|props| props.locked),
                    isolated_lock: false,
                    aspect_ratio_locked: private
                        .and_then(|props| props.aspect_ratio_locked)
                        .unwrap_or(false),
                };
                index.by_id.insert(group, entry);
                let member_set: BTreeSet<Uuid> = members.iter().copied().collect();
                let order_pos = index.order.iter().rposition(|id| member_set.contains(id))
                    .map_or(index.order.len(), |pos| pos + 1);
                index.order.insert(order_pos, group);
                if let Some(parent_id) = common_parent {
                    if let Some(parent_entry) = index.by_id.get_mut(&parent_id) {
                        let child_pos = parent_entry.children.iter().rposition(|id| member_set.contains(id))
                            .map_or(parent_entry.children.len(), |pos| pos + 1);
                        parent_entry.children.insert(child_pos, group);
                    }
                } else {
                    let root_pos = index.roots.iter().rposition(|id| member_set.contains(id))
                        .map_or(index.roots.len(), |pos| pos + 1);
                    index.roots.insert(root_pos, group);
                }
                progressed = true;
            }
            if !progressed {
                return Err(Error("Logical group ancestry is cyclic or too deep.".into()));
            }
            remaining_virtual = next_round;
        }
        // Verify DOM-hooked groups also match their members' tagged ancestor.
        for (&group, members) in groups {
            let owner = &index.by_id[&group];
            if !owner.virtual_group {
                let owner_parent = owner.parent;
                for &member in members {
                    let Some(entry) = index.get(member) else {
                        return Err(Error(format!("Logical group {group} refers to missing layer {member}.")));
                    };
                    if owner_parent != entry.parent {
                        return Err(Error(format!("Logical group {group} needs distinct paint roots under the same tagged ancestor.")));
                    }
                }
            }
        }
        index.logical_groups = groups.clone();
        Ok(index)
    }

    /// Editor ancestry for logical groups. The public entry parent and children
    /// remain physical DOM ancestry for transforms, CSS and fragment extraction.
    pub fn editor_parent(&self, id: Uuid) -> Option<Uuid> {
        self.editor_parents.get(&id).copied().or_else(|| self.get(id)?.parent)
    }

    pub fn logical_members(&self, group: Uuid) -> Option<&[Uuid]> {
        self.logical_groups.get(&group).map(Vec::as_slice)
    }

    /// Includes the anchor and all nested logical members, but not actual
    /// DOM descendants of physical children. Each is a separate paint root.
    pub fn logical_paint_roots(&self, root: Uuid) -> Vec<Uuid> {
        let mut roots = Vec::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            roots.push(id);
            if let Some(members) = self.logical_members(id) {
                pending.extend(members.iter().rev().copied());
            }
        }
        roots
    }

    pub fn editor_subtree(&self, roots: &[Uuid]) -> Result<BTreeSet<Uuid>> {
        let mut seen = BTreeSet::new();
        let mut stack = roots.to_vec();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                let entry = self.get(id).ok_or_else(|| Error("This document layer no longer exists.".into()))?;
                stack.extend_from_slice(self.logical_members(id).unwrap_or(&entry.children));
            }
        }
        Ok(seen)
    }

    /// Old hidden anchors did not hide physical siblings. An explicit
    /// visibility edit enables that behavior without rewriting child state.
    pub fn hides_logical_members(&self, id: Uuid) -> bool {
        self.logical_members(id).is_some() && self.get(id)
            .is_some_and(|entry| entry.html_hidden && entry.hide_logical_members)
    }

    pub fn get(&self, id: Uuid) -> Option<&LayerIndexEntry> {
        self.by_id.get(&id)
    }

    pub fn locked_by_ancestry(&self, id: Uuid) -> bool {
        let mut current = self.get(id);
        while let Some(layer) = current {
            if layer.editor_locked == Some(true) { return true; }
            current = self.editor_parent(layer.id).and_then(|parent| self.get(parent));
        }
        false
    }

    pub fn roots(&self) -> &[Uuid] {
        &self.roots
    }

    pub fn document_order(&self) -> &[Uuid] {
        &self.order
    }

    /// Untagged authored iframes are dependencies too; they aren't editor layers.
    pub fn embeds_page(&self, page: &crate::Page) -> bool {
        let file = crate::page_file(page);
        self.embedded_pages.contains(&page.id) || self.iframe_sources.iter().any(|source| {
            source == &page.path || source.trim_start_matches("./").trim_start_matches('/') == file
        })
    }
}

pub(crate) fn option_disabled(option: &NodeRef<'_>) -> bool {
    option.has_attr("disabled") || option.parent().is_some_and(|parent|
        parent.node_name().as_deref() == Some("optgroup") && parent.has_attr("disabled"))
}

pub(crate) fn owned_semantic_node<'a>(node: NodeRef<'a>, tag: &str) -> Option<NodeRef<'a>> {
    if node.node_name().as_deref() == Some(tag) { return Some(node); }
    node.children_it(false)
        .filter(|child| child.is_element() && !is_inert(child)
            && !child.has_attr("data-d") && !child.has_attr("data-desegnos-id"))
        .find_map(|child| owned_semantic_node(child, tag))
}

pub(crate) fn unique_owned_semantic_node<'a>(node: NodeRef<'a>, tag: &str) -> Option<NodeRef<'a>> {
    if node.node_name().as_deref() == Some(tag) { return Some(node); }
    let mut candidates = node.descendants_it().filter(|descendant| {
        descendant.node_name().as_deref() == Some(tag)
            && !is_inert(descendant)
            && !descendant.ancestors_it(None).take_while(|ancestor| ancestor.id != node.id)
                .any(|ancestor| ancestor.has_attr("data-d") || ancestor.has_attr("data-desegnos-id"))
            && !descendant.has_attr("data-d") && !descendant.has_attr("data-desegnos-id")
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

// Do not treat text in a child layer, script, or SVG defs as the
// parent layer's own editable string.
fn editor_text(node: &NodeRef<'_>) -> String {
    fn visit(node: &NodeRef<'_>, result: &mut String) {
        for child in node.children_it(false) {
            if child.is_text() {
                result.push_str(&child.text());
            } else if !is_inert(&child) && !child.has_attr("data-d")
                && !child.has_attr("data-desegnos-id") {
                visit(&child, result);
            }
        }
    }
    let mut result = String::new();
    visit(node, &mut result);
    result
}

fn is_inert(node: &NodeRef<'_>) -> bool {
    matches!(
        node.node_name().as_deref(),
        Some("template" | "script" | "style" | "noscript" | "defs")
    )
}

fn is_layer_node(node: &NodeRef<'_>) -> bool {
    if is_inert(node) {
        return false;
    }
    // The generated page viewport carries the page ID, not an artwork layer ID.
    !((node.node_name().as_deref() == Some("main")
        && node.has_class("desegnos-page")
        && node
            .parent()
            .is_some_and(|parent| parent.has_class("desegnos-viewport")))
        || matches!(node.node_name().as_deref(), Some("html" | "body" | "head")))
}

pub(crate) fn layer_hook(node: &NodeRef<'_>) -> Result<Option<Uuid>> {
    let parse = |attr: &str| {
        node.attr(attr)
            .map(|raw| {
                Uuid::parse_str(&raw).map_err(|_| Error(format!("Invalid {attr} layer ID: {raw}")))
            })
            .transpose()
    };
    let current = parse("data-d")?;
    let legacy = parse("data-desegnos-id")?;
    if let (Some(current), Some(legacy)) = (current, legacy)
        && current != legacy
    {
        return Err(Error(format!(
            "A document layer has conflicting hook IDs: {current} and {legacy}."
        )));
    }
    Ok(current.or(legacy))
}

#[cfg(test)]
mod tests {
    use super::{LayerIndex, Uuid};

    #[test]
    fn grid_fallback_does_not_confuse_nearest_tagged_ancestor_with_dom_parent() {
        let group = Uuid::from_u128(1);
        let direct = Uuid::from_u128(2);
        let nested = Uuid::from_u128(3);
        let html = format!(r#"<main><div data-d="{group}">
            <div data-d="{direct}"></div><section><div data-d="{nested}"></div></section>
            </div></main>"#);
        let idx = LayerIndex::parse(&html).unwrap();
        assert_eq!(idx.get(direct).unwrap().dom_parent, Some(group));
        assert_eq!(idx.get(nested).unwrap().parent, Some(group));
        assert_eq!(idx.get(nested).unwrap().dom_parent, None);
    }
}
