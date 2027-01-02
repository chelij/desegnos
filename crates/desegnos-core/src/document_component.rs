use crate::elements::ComponentOverrides;
use crate::{Element, Error, Project, Result, SharedPageCode};
use dom_query::Document;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const DOCUMENT_COMPONENT_ATTR: &str = "data-d-component";
pub const DOCUMENT_COMPONENT_OVERRIDE_ATTR: &str = "data-d-component-overrides";
pub const DOCUMENT_COMPONENT_SLOT_ATTR: &str = "data-slot";

#[derive(Clone, Debug, PartialEq)]
pub struct DocumentComponentInstance {
    pub id: Uuid,
    pub definition: Uuid,
    pub overrides: ComponentOverrides,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentComponentBinding {
    pub instance: Uuid,
    pub slot: Option<Uuid>,
    pub path: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentComponentIndex {
    instances: BTreeMap<Uuid, DocumentComponentInstance>,
    bindings: BTreeMap<Uuid, DocumentComponentBinding>,
}

impl DocumentComponentIndex {
    pub fn for_layout(project: &Project, page_id: Uuid, size_id: Uuid) -> Result<Self> {
        let layout = project
            .page(page_id)?
            .size(size_id)
            .ok_or_else(|| Error("The selected document layout no longer exists.".into()))?;
        layout.code().map_or_else(
            || Ok(Self::default()),
            |code| Self::from_code(project, code),
        )
    }

    pub fn from_code(project: &Project, code: &SharedPageCode) -> Result<Self> {
        if !code.html.contains(DOCUMENT_COMPONENT_ATTR) {
            return Ok(Self::default());
        }
        let layers = code.layer_index()?;
        code.with_dom(|doc| {
        let mut index = Self::default();
        let mut slot_paths = BTreeMap::<Uuid, BTreeMap<Uuid, Vec<usize>>>::new();
        let roots = doc.select(&format!("body [{DOCUMENT_COMPONENT_ATTR}]"));
        if roots.nodes().iter().any(|root|
            root.ancestors_it(None).any(|ancestor| ancestor.has_attr(DOCUMENT_COMPONENT_ATTR))
        ) {
            return Err(Error("Nested document component roots are not supported.".into()));
        }
        for root in roots.nodes() {
            let id = crate::layer_index::layer_hook(root)?
                .filter(|id| layers.get(*id).is_some())
                .ok_or_else(|| Error("A document component needs a visible layer hook.".into()))?;
            let definition = root
                .attr(DOCUMENT_COMPONENT_ATTR)
                .and_then(|raw| Uuid::parse_str(&raw).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| {
                    Error(format!(
                        "Component layer {id} has an invalid definition ID."
                    ))
                })?;
            let master = &project
                .linked
                .get(&definition)
                .ok_or_else(|| {
                    Error(format!(
                        "Component layer {id} refers to a missing definition."
                    ))
                })?
                .master;
            let paths = slot_paths
                .entry(definition)
                .or_insert_with(|| master_slots(master));
            let overrides = match root.attr(DOCUMENT_COMPONENT_OVERRIDE_ATTR) {
                Some(raw) => serde_json::from_str::<ComponentOverrides>(&raw)
                    .map_err(|_| Error(format!("Component layer {id} has invalid overrides.")))?,
                None => ComponentOverrides::default(),
            };
            overrides.validate()?;
            if let Some(slot) = overrides
                .children
                .keys()
                .find(|slot| !paths.contains_key(slot))
            {
                return Err(Error(format!(
                    "Component layer {id} has an override for missing slot {slot}."
                )));
            }
            if overrides
                .image
                .into_iter()
                .chain(overrides.children.values().filter_map(|slot| slot.image))
                .any(|picture| !project.pictures.contains_key(&picture))
            {
                return Err(Error(format!(
                    "Component layer {id} has an override for a missing picture."
                )));
            }
            index.instances.insert(
                id,
                DocumentComponentInstance {
                    id,
                    definition,
                    overrides,
                },
            );
            index.bindings.insert(
                id,
                DocumentComponentBinding {
                    instance: id,
                    slot: None,
                    path: Vec::new(),
                },
            );

            let mut used_slots = BTreeSet::new();
            for child in root.descendants_it() {
                let Some(layer_id) = crate::layer_index::layer_hook(&child)? else {
                    continue;
                };
                if layers.get(layer_id).is_none() {
                    continue;
                }
                if child.has_attr(DOCUMENT_COMPONENT_OVERRIDE_ATTR) {
                    return Err(Error(
                        "Component overrides belong on the instance root.".into(),
                    ));
                }
                let slot = child
                    .attr(DOCUMENT_COMPONENT_SLOT_ATTR)
                    .and_then(|raw| Uuid::parse_str(&raw).ok())
                    .ok_or_else(|| {
                        Error(format!(
                            "Component layer {layer_id} is missing a stable slot."
                        ))
                    })?;
                let path = paths.get(&slot).ok_or_else(|| {
                    Error(format!(
                        "Component layer {layer_id} refers to missing slot {slot}."
                    ))
                })?;
                if !used_slots.insert(slot) {
                    return Err(Error(format!("Component layer {id} repeats slot {slot}.")));
                }
                index.bindings.insert(
                    layer_id,
                    DocumentComponentBinding {
                        instance: id,
                        slot: Some(slot),
                        path: path.clone(),
                    },
                );
            }
        }
        Ok(index)
        })
    }

    pub fn instance(&self, id: Uuid) -> Option<&DocumentComponentInstance> {
        self.instances.get(&id)
    }

    pub fn instances(&self) -> impl Iterator<Item = &DocumentComponentInstance> {
        self.instances.values()
    }

    pub(crate) fn subjects(&self, instance: Uuid) -> impl Iterator<Item = (Uuid, &DocumentComponentBinding)> {
        self.bindings.iter().filter(move |(_, binding)| binding.instance == instance)
            .map(|(&id, binding)| (id, binding))
    }

    pub fn binding(&self, layer: Uuid) -> Option<&DocumentComponentBinding> {
        self.bindings.get(&layer)
    }
}

pub(crate) fn bind_components_in_fragment(
    project: &Project, elements: &[Element], html: &mut String,
) -> Result<()> {
    fn attach_slots(html: &mut String, instance: Uuid, node: &Element, path: &mut Vec<usize>) -> Result<()> {
        for (at, child) in node.children.iter().enumerate() {
            path.push(at);
            let runtime = crate::elements::nested_element_id(instance, path);
            *html = crate::code_index::patch_layer_attributes(html, runtime, &[
                (DOCUMENT_COMPONENT_SLOT_ATTR, Some(&child.id.to_string())),
            ])?;
            attach_slots(html, instance, child, path)?;
            path.pop();
        }
        Ok(())
    }
    for element in elements {
        if let Some(definition_id) = element.link {
            let definition = project.linked.get(&definition_id)
                .ok_or_else(|| Error("The shared component definition no longer exists.".into()))?;
            *html = attach_document_component_root(html, element.id, definition_id, &element.meta.component_overrides)?;
            attach_slots(html, element.id, &definition.master, &mut Vec::new())?;
        } else {
            bind_components_in_fragment(project, &element.children, html)?;
        }
    }
    Ok(())
}

fn master_slots(master: &Element) -> BTreeMap<Uuid, Vec<usize>> {
    fn visit(node: &Element, path: &mut Vec<usize>, slots: &mut BTreeMap<Uuid, Vec<usize>>) {
        for (position, child) in node.children.iter().enumerate() {
            path.push(position);
            slots.insert(child.id, path.clone());
            visit(child, path, slots);
            path.pop();
        }
    }
    let mut slots = BTreeMap::new();
    visit(master, &mut Vec::new(), &mut slots);
    slots
}

pub fn attach_document_component_root(
    source: &str,
    id: Uuid,
    definition: Uuid,
    overrides: &ComponentOverrides,
) -> Result<String> {
    if definition.is_nil() {
        return Err(Error("A document component needs a definition ID.".into()));
    }
    overrides.validate()?;
    let code = SharedPageCode::new(crate::PageCode {
        html: source.to_owned(),
        ..Default::default()
    });
    if code.layer_index()?.get(id).is_none() {
        return Err(Error(
            "A document component needs a visible layer hook.".into(),
        ));
    }
    let doc = Document::from(source);
    let target = doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    let [node] = target.nodes() else {
        return Err(Error(
            "A document component needs one unambiguous root.".into(),
        ));
    };
    if node.has_attr(DOCUMENT_COMPONENT_ATTR) || node.has_attr(DOCUMENT_COMPONENT_OVERRIDE_ATTR) {
        return Err(Error(
            "This document layer already contains component metadata.".into(),
        ));
    }
    let slices = crate::focused_page_html(source, &[id]);
    let [slice] = slices.as_slice() else {
        return Err(Error(
            "This component's opening tag is not editable in source.".into(),
        ));
    };
    let definition = definition.to_string();
    let data = (!overrides.is_empty())
        .then(|| serde_json::to_string(overrides))
        .transpose()
        .map_err(|_| Error("The component overrides could not be encoded.".into()))?;
    let start = slice.opening_tag.as_ptr() as usize - source.as_ptr() as usize;
    let mut result = source.to_owned();
    crate::code_index::patch_opening_tag_attrs(
        &mut result,
        start,
        slice.opening_tag.len(),
        &[
            (DOCUMENT_COMPONENT_ATTR, Some(&definition)),
            (DOCUMENT_COMPONENT_OVERRIDE_ATTR, data.as_deref()),
        ],
    )?;
    node.set_attr(DOCUMENT_COMPONENT_ATTR, &definition);
    if let Some(data) = data {
        node.set_attr(DOCUMENT_COMPONENT_OVERRIDE_ATTR, &data);
    }
    let changed = Document::from(result.as_str());
    if changed.quirks_mode.get() != doc.quirks_mode.get() || changed.html() != doc.html() {
        return Err(Error(
            "This component's opening tag is not editable in source.".into(),
        ));
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentComponentSourceChange<'a> {
    Text {
        before: &'a str,
        after: &'a str,
    },
    TextColor {
        before: Option<&'a str>,
        after: &'a str,
    },
    FillColor {
        before: Option<&'a str>,
        after: &'a str,
    },
}

pub fn draft_document_component_change(
    project: &Project,
    definition: Uuid,
    slot: Option<Uuid>,
    change: DocumentComponentSourceChange<'_>,
) -> Result<Vec<crate::LayoutCodeDraft>> {
    let definition_record = project
        .linked
        .get(&definition)
        .ok_or_else(|| Error("This component definition no longer exists.".into()))?;
    let source = if let Some(slot) = slot {
        crate::elements::find_element(&definition_record.master.children, slot)
            .ok_or_else(|| Error("This component slot no longer exists.".into()))?
    } else {
        &definition_record.master
    };

    let style = match change {
        DocumentComponentSourceChange::Text { before, after } => {
            crate::validation::ensure(
                source.text == before,
                "The component's master text changed.",
            )?;
            crate::validation::ensure(
                !after.contains('\0') && after.chars().count() <= crate::limits::MAX_PROMPT_CHARS,
                "The component label is too long.",
            )?;
            None
        }
        DocumentComponentSourceChange::TextColor { before, after } => {
            Some(("color", before, after))
        }
        DocumentComponentSourceChange::FillColor { before, after } => {
            crate::validation::ensure(
                matches!(
                    source.kind,
                    crate::ElementKind::Box
                        | crate::ElementKind::Group
                        | crate::ElementKind::Button
                        | crate::ElementKind::Link
                ),
                "This component uses a paint type that requires a dedicated edit.",
            )?;
            Some(("background-color", before, after))
        }
    };
    if let Some((_, _, value)) = style {
        crate::validation::ensure(
            css_solid_color(value).is_some() || document_color_token(value),
            "Share a solid CSS colour or a pinned colour token through this edit.",
        )?;
    }

    let mut result = Vec::new();
    for page in &project.pages {
        for layout in &page.sizes {
            let Some(before) = layout.code() else {
                continue;
            };
            let layers = before.layer_index()?;
            let index = DocumentComponentIndex::from_code(project, before)?;
            let mut changed = (**before).clone();
            for (id, bound) in &index.bindings {
                let Some(instance) = index
                    .instance(bound.instance)
                    .filter(|root| root.definition == definition)
                else {
                    continue;
                };
                if bound.slot != slot || has_local_override(instance, slot, change) {
                    continue;
                }
                if layers.locked_by_ancestry(*id) {
                    return Err(Error(
                        "Unlock every linked copy before editing this shared component.".into(),
                    ));
                }
                if let Some((property, previous, next)) = style {
                    patch_shared_color(
                        project,
                        &mut changed,
                        *id,
                        property,
                        previous,
                        next,
                        f64::from(layout.width),
                    )?;
                    continue;
                }
                let DocumentComponentSourceChange::Text { before, after } = change else {
                    unreachable!()
                };
                patch_shared_text(&mut changed, *id, before, after)?;
            }
            if changed != **before {
                let file = |current: &str, text: String| {
                    (current != text).then(|| crate::CodeDraft {
                        expected: current.to_owned(),
                        text,
                    })
                };
                result.push(crate::LayoutCodeDraft {
                    page_id: page.id,
                    size_id: layout.id,
                    html: file(&before.html, changed.html.clone()),
                    css: file(&before.css, changed.css.clone()),
                    js: file(&before.js, changed.js.clone()),
                });
            }
        }
    }
    Ok(result)
}

fn has_local_override(
    instance: &DocumentComponentInstance,
    slot: Option<Uuid>,
    change: DocumentComponentSourceChange<'_>,
) -> bool {
    let overrides = &instance.overrides;
    if let Some(slot) = slot {
        let Some(local) = overrides.children.get(&slot) else {
            return false;
        };
        return match change {
            DocumentComponentSourceChange::Text { .. } => local.text.is_some(),
            DocumentComponentSourceChange::TextColor { .. } => local.text_color.is_some(),
            DocumentComponentSourceChange::FillColor { .. } => local.fill.is_some(),
        };
    }
    match change {
        DocumentComponentSourceChange::Text { .. } => overrides.text.is_some(),
        DocumentComponentSourceChange::TextColor { .. } => overrides.text_color.is_some(),
        DocumentComponentSourceChange::FillColor { .. } => overrides.fill.is_some(),
    }
}

fn patch_shared_text(code: &mut crate::PageCode, id: Uuid, old: &str, next: &str) -> Result<()> {
    use crate::code_index::{
        AuthoredContentEdit, AuthoredTextStatus::Editable, authored_editable_text,
        sync_authored_content,
    };
    let current = authored_editable_text(&code.html, id, true);
    if current == Editable(next.trim().into()) {
        return Ok(());
    }
    if current != Editable(old.trim().into()) {
        return Err(Error(format!(
            "Component layer {id} has local authored text or complex markup; its source is unchanged."
        )));
    }
    sync_authored_content(
        code,
        id,
        AuthoredContentEdit {
            text: Some(next),
            ..Default::default()
        },
    )
}

fn css_solid_color(value: &str) -> Option<lightningcss::values::color::CssColor> {
    use lightningcss::{traits::Parse, values::color::CssColor};
    CssColor::parse_string(value.trim()).ok()
}

fn document_color_token(value: &str) -> bool {
    value
        .trim()
        .strip_prefix("var(--colour-")
        .and_then(|value| value.strip_suffix(')'))
        .is_some_and(|id| Uuid::parse_str(id).is_ok())
}

fn color_matches(lhs: Option<&str>, rhs: Option<&str>) -> bool {
    match (lhs, rhs) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.trim() == b.trim()
                || css_solid_color(a)
                    .zip(css_solid_color(b))
                    .is_some_and(|(a, b)| a == b)
                || crate::elements::CssGradient::parse(a)
                    .zip(crate::elements::CssGradient::parse(b))
                    .is_some_and(|(a, b)| a == b)
        }
        _ => false,
    }
}

fn patch_shared_color(
    project: &Project,
    code: &mut crate::PageCode,
    id: Uuid,
    property: &str,
    previous: Option<&str>,
    next: &str,
    width: f64,
) -> Result<()> {
    let previous_is_gradient = previous.is_some_and(|p| p.to_ascii_lowercase().contains("gradient("));
    let next_is_gradient = next.to_ascii_lowercase().contains("gradient(");
    let read_effective = |code: &crate::PageCode, want_gradient: bool| -> Option<(String, String)> {
        let shared = SharedPageCode::new(code.clone());
        let lens = crate::CascadeLens::for_project(project, &shared, width);
        let decl = if property == "background-color" && want_gradient {
            lens.get(id, crate::CascadeState::Default, "background-image")
                .or_else(|| lens.get(id, crate::CascadeState::Default, "background"))
        } else {
            lens.get(id, crate::CascadeState::Default, property)
                .or_else(|| {
                    (property == "background-color")
                        .then(|| lens.get(id, crate::CascadeState::Default, "background"))
                        .flatten()
                })
        };
        decl.map(|d| (d.raw_value, d.resolved_value))
    };
    let matches_decl = |found: Option<&(String, String)>, expected: Option<&str>| -> bool {
        let expects_var = expected.is_some_and(|e| e.to_ascii_lowercase().contains("var("));
        match found {
            None => color_matches(None, expected),
            Some((raw, resolved)) => {
                if expects_var {
                    color_matches(Some(raw.as_str()), expected)
                } else {
                    color_matches(Some(raw.as_str()), expected)
                        || color_matches(Some(resolved.as_str()), expected)
                }
            }
        }
    };
    let value = read_effective(code, previous_is_gradient);
    if previous_is_gradient == next_is_gradient && matches_decl(value.as_ref(), Some(next)) {
        return Ok(());
    }
    if !matches_decl(value.as_ref(), previous) {
        return Err(Error(format!(
            "Component layer {id} has local authored {property}; its source is unchanged."
        )));
    }
    let mut decls = BTreeMap::new();
    if property == "background-color" && next_is_gradient {
        decls.insert("background-image".to_owned(), Some(next.trim().to_owned()));
        decls.insert("background-color".to_owned(), Some("transparent".to_owned()));
    } else {
        decls.insert(property.to_owned(), Some(next.trim().to_owned()));
        if property == "background-color" && previous_is_gradient {
            decls.insert("background-image".to_owned(), Some("none".to_owned()));
        }
    }
    let mut candidate = code.clone();
    crate::CascadeWriter::apply_inspector_declarations(&mut candidate, id, width, decls)
        .map_err(|_| {
            Error(format!(
                "An authored rule still owns {property} for component layer {id}; its source is unchanged."
            ))
        })?;
    if matches_decl(read_effective(&candidate, next_is_gradient).as_ref(), Some(next)) {
        *code = candidate;
        Ok(())
    } else {
        Err(Error(format!(
            "An authored rule still owns {property} for component layer {id}; its source is unchanged."
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Appearance, ElementKind, LinkedDefinition, PageCode, Rect, SlotOverride, Viewport,
        empty_element,
    };

    fn fixture() -> (Project, Uuid, [Uuid; 2]) {
        let mut project = Project::new(
            "Document components".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 100.,
            height: 50.,
        };
        let mut master = empty_element(ElementKind::Group, rect);
        master.children = vec![
            empty_element(ElementKind::Box, rect),
            empty_element(ElementKind::Box, rect),
        ];
        let slots = [master.children[0].id, master.children[1].id];
        let id = Uuid::new_v4();
        project.linked.insert(
            id,
            LinkedDefinition {
                id,
                name: "CTA".into(),
                master,
            },
        );
        (project, id, slots)
    }

    fn code(html: String) -> SharedPageCode {
        PageCode {
            html,
            ..PageCode::default()
        }
        .into()
    }

    #[test]
    fn ownership_is_layout_local_and_slots_survive_master_reorder() {
        let (mut project, definition, [before, after]) = fixture();
        let [instance, first_layer, next_layer, phone_instance] = [(); 4].map(|_| Uuid::new_v4());
        let desktop_source = format!(
            "<!doctype html><body><main data-d='{instance}'><span data-d='{first_layer}' data-slot='{before}'></span><span data-d='{next_layer}' data-slot='{after}'></span></main></body>"
        );
        let desktop_override = ComponentOverrides {
            text: Some("Desktop \"quoted\" & choice".into()),
            children: [(
                after,
                SlotOverride {
                    visible: Some(false),
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        let desktop = attach_document_component_root(
            &desktop_source,
            instance,
            definition,
            &desktop_override,
        )
        .unwrap();
        let phone = format!(
            "<!doctype html><body><main data-d='{phone_instance}' data-d-component='{definition}'></main></body>"
        );
        let mut mobile_size = project.pages[0].sizes[0].clone();
        mobile_size.id = Uuid::new_v4();
        mobile_size.width = 390;
        mobile_size.x = 1700.;
        mobile_size.replace_file_code(Some(code(phone)));
        let (page, desk, mobile) = (
            project.pages[0].id,
            project.pages[0].sizes[0].id,
            mobile_size.id,
        );
        project.pages[0].sizes[0].replace_file_code(Some(code(desktop)));
        project.pages[0].sizes.push(mobile_size);

        let desktop = DocumentComponentIndex::for_layout(&project, page, desk).unwrap();
        assert_eq!(
            desktop.instance(instance).unwrap().overrides,
            desktop_override
        );
        assert_eq!(desktop.binding(instance).unwrap().path, Vec::<usize>::new());
        assert_eq!(desktop.binding(first_layer).unwrap().path, vec![0]);
        assert_eq!(desktop.binding(first_layer).unwrap().slot, Some(before));
        assert!(desktop.instance(phone_instance).is_none());
        let phone = DocumentComponentIndex::for_layout(&project, page, mobile).unwrap();
        assert!(phone.instance(phone_instance).unwrap().overrides.is_empty());
        assert!(phone.binding(first_layer).is_none());

        project
            .linked
            .get_mut(&definition)
            .unwrap()
            .master
            .children
            .swap(0, 1);
        let after_reorder = DocumentComponentIndex::for_layout(&project, page, desk).unwrap();
        assert_eq!(after_reorder.binding(first_layer).unwrap().path, vec![1]);
        assert_eq!(after_reorder.binding(next_layer).unwrap().path, vec![0]);
        assert_eq!(
            after_reorder.instance(instance).unwrap().overrides,
            desktop_override
        );
    }

    #[test]
    fn rejects_stale_or_ambiguous_data_and_never_guesses_edits_from_plain_slots() {
        let (project, definition, [slot, _]) = fixture();
        let [root, child, unknown] = [(); 3].map(|_| Uuid::new_v4());
        let inspect = |source| DocumentComponentIndex::from_code(&project, &code(source));
        let stale_root =
            format!("<body><div data-d='{root}' data-d-component='{unknown}'></div></body>");
        assert!(
            inspect(stale_root)
                .unwrap_err()
                .0
                .contains("missing definition")
        );
        let stale_child = format!(
            "<body><div data-d='{root}' data-d-component='{definition}'><p data-d='{child}' data-slot='{unknown}'></p></div></body>"
        );
        assert!(inspect(stale_child).unwrap_err().0.contains("missing slot"));
        let duplicate_slot = format!(
            "<body><div data-d='{root}' data-d-component='{definition}'><p data-d='{child}' data-slot='{slot}'></p><p data-d='{unknown}' data-slot='{slot}'></p></div></body>"
        );
        assert!(
            inspect(duplicate_slot)
                .unwrap_err()
                .0
                .contains("repeats slot")
        );
        let nested = format!(
            "<body><div data-d='{root}' data-d-component='{definition}'><p data-d='{child}' data-d-component='{definition}'></p></div></body>"
        );
        assert!(inspect(nested).unwrap_err().0.contains("Nested"));
        let malformed = format!(
            "<body><div data-d='{root}' data-d-component='{definition}' data-d-component-overrides='invalid-json'></div></body>"
        );
        assert!(
            inspect(malformed)
                .unwrap_err()
                .0
                .contains("invalid overrides")
        );
        let unrelated = format!("<body><p data-d='{child}' data-slot='{slot}'></p></body>");
        assert!(inspect(unrelated).unwrap().binding(child).is_none());
    }

    #[test]
    fn attachment_changes_only_the_real_opening_tag_and_stays_unapplied_on_failure() {
        let (project, definition, _) = fixture();
        let id = Uuid::new_v4();
        let script = format!("<script>const mock = `<div data-d='{id}'>`;</script>");
        let source = format!(
            "<!DOCTYPE html><body>{script}<!-- keep --><div class='x' data-d='{id}'>é</div></body>"
        );
        let bound =
            attach_document_component_root(&source, id, definition, &ComponentOverrides::default())
                .unwrap();
        let expected = format!(
            "<!DOCTYPE html><body>{script}<!-- keep --><div class='x' data-d='{id}' data-d-component=\"{definition}\">é</div></body>"
        );
        assert_eq!(bound, expected);
        assert!(
            attach_document_component_root(&bound, id, definition, &ComponentOverrides::default())
                .is_err()
        );
        let index = DocumentComponentIndex::from_code(&project, &code(bound)).unwrap();
        assert_eq!(index.instance(id).unwrap().definition, definition);
    }

    #[test]
    fn shared_source_drafts_only_change_inheriting_subjects_and_keep_local_authored_values() {
        let (mut project, definition, _) = fixture();
        project.linked.get_mut(&definition).unwrap().master.text = "Original".into();
        let [plain, detached_value] = [(); 2].map(|_| Uuid::new_v4());
        let html = format!(
            r#"<body><button data-d='{plain}' class='card' onclick="dataset.pressed='yes'"><em>Original</em></button>
<button data-d='{detached_value}' class='card' style='color:orange; left:64px'>Local copy</button></body>"#
        );
        let html = attach_document_component_root(
            &html,
            plain,
            definition,
            &ComponentOverrides::default(),
        )
        .unwrap();
        let html = attach_document_component_root(
            &html,
            detached_value,
            definition,
            &ComponentOverrides {
                text: Some("Local copy".into()),
                text_color: Some("#ffa500".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let css = ".card { position: absolute; width: 150px; color: #135279 }";
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: html.clone(),
                css: css.into(),
                js: "const unrelated = 12;".into(),
            }
            .into(),
        ));
        let text = draft_document_component_change(
            &project,
            definition,
            None,
            DocumentComponentSourceChange::Text {
                before: "Original",
                after: "Next & safe",
            },
        )
        .unwrap();
        assert_eq!(text.len(), 1);
        let html_draft = text[0].html.as_ref().unwrap();
        assert_eq!(html_draft.expected, html);
        assert_eq!(
            html_draft.text,
            html.replacen(">Original<", ">Next &amp; safe<", 1)
        );
        assert!(text[0].css.is_none() && text[0].js.is_none());

        let color = draft_document_component_change(
            &project,
            definition,
            None,
            DocumentComponentSourceChange::TextColor {
                before: Some("#135279"),
                after: "#c23e86",
            },
        )
        .unwrap();
        let css_draft = color[0].css.as_ref().unwrap();
        assert_eq!(css_draft.expected, css);
        assert!(css_draft.text.starts_with(css));
        assert!(css_draft.text.contains(&format!("[data-d=\"{plain}\"]")));
        assert!(!css_draft.text.contains(&detached_value.to_string()));
        assert!(color[0].html.is_none() && color[0].js.is_none());

        let authored = html.replacen("class='card'", "class='card' style='color:#317558'", 1);
        project.pages[0].sizes[0].code_mut().unwrap().html = authored.clone();
        assert!(
            draft_document_component_change(
                &project,
                definition,
                None,
                DocumentComponentSourceChange::TextColor {
                    before: Some("#135279"),
                    after: "#c23e86"
                }
            )
            .is_err()
        );
        assert_eq!(
            project.pages[0].sizes[0].code().unwrap().html,
            authored
        );
    }
}
