use desegnos_core::{Command, Element, Page, PageCode, Project, generate_layout_code};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Conflict {
    target: String,
    property: String,
    current: Option<Value>,
    proposed: Option<Value>,
}

pub(crate) struct Outcome {
    pub(crate) revision: Option<u64>,
    pub(crate) conflicts: Vec<Conflict>,
}

fn conflict(
    conflicts: &mut Vec<Conflict>,
    target: &str,
    property: &str,
    current: Option<Value>,
    proposed: Option<Value>,
) {
    conflicts.push(Conflict {
        target: target.into(),
        property: property.into(),
        current,
        proposed,
    });
}

fn label(page: &Page, layer: &Element) -> String {
    format!(
        "{} / {}",
        page.name,
        layer.name.as_deref().unwrap_or_else(|| layer.kind.label())
    )
}

fn layer_values(element: &Element) -> Value {
    let mut fields = element.clone();
    fields.children.clear();
    let mut value = json!(fields);
    let fields = value
        .as_object_mut()
        .expect("layer fields serialize as an object");
    // These fields are interdependent. An image change also changes the element kind.
    let source: serde_json::Map<_, _> = [
        "kind",
        "image",
        "link",
        "inputType",
        "options",
        "language",
        "source",
    ]
    .into_iter()
    .filter_map(|key| fields.remove(key).map(|value| (key.to_owned(), value)))
    .collect();
    fields.insert("layerTypeAndImage".into(), Value::Object(source));
    value
}

fn merge_value(
    base: Option<&Value>,
    current: Option<&Value>,
    proposed: Option<&Value>,
    target: &str,
    property: &str,
    conflicts: &mut Vec<Conflict>,
) -> Option<Value> {
    if proposed == base || current == proposed {
        return current.cloned();
    }
    if current == base {
        return proposed.cloned();
    }
    if property != "layerTypeAndImage"
        && let (
            Some(Value::Object(base)),
            Some(Value::Object(current)),
            Some(Value::Object(proposed)),
        ) = (base, current, proposed)
    {
        let mut output = current.clone();
        for key in base.keys().chain(proposed.keys()).collect::<BTreeSet<_>>() {
            let path = if property.is_empty() {
                key.clone()
            } else {
                format!("{property}.{key}")
            };
            let merged = merge_value(
                base.get(key),
                current.get(key),
                proposed.get(key),
                target,
                &path,
                conflicts,
            );
            match merged {
                Some(value) => {
                    output.insert(key.clone(), value);
                }
                None => {
                    output.remove(key);
                }
            }
        }
        return Some(Value::Object(output));
    }
    conflict(
        conflicts,
        target,
        property,
        current.cloned(),
        proposed.cloned(),
    );
    current.cloned()
}

fn layer_index<'a>(
    layers: &'a [Element],
    parent: Option<Uuid>,
    out: &mut BTreeMap<Uuid, (Option<Uuid>, &'a Element)>,
) {
    for layer in layers {
        out.insert(layer.id, (parent, layer));
        layer_index(&layer.children, Some(layer.id), out);
    }
}

fn changed_fields(before: &Value, after: &Value) -> Value {
    let before = before.as_object().expect("layer fields");
    Value::Object(
        after
            .as_object()
            .expect("layer fields")
            .iter()
            .filter(|(key, value)| before.get(*key) != Some(*value))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

fn merge_layer(
    next: &mut Project,
    base_page: &Page,
    size: Option<Uuid>,
    base: &Element,
    proposed: &Element,
    conflicts: &mut Vec<Conflict>,
) -> desegnos_core::Result<()> {
    let before = layer_values(base);
    let after = layer_values(proposed);
    if before == after {
        return Ok(());
    }
    let target = label(base_page, base);
    let Some((_, _, live)) = next.element_with_size(base.id)
        .filter(|(page, layout, _)| page.id == base_page.id && size.is_none_or(|id| id == layout.id))
    else {
        // Include just the requested fields, even if the layer itself has been deleted.
        conflict(
            conflicts,
            &target,
            "Layer was deleted",
            None,
            Some(changed_fields(&before, &after)),
        );
        return Ok(());
    };
    let current = layer_values(live);
    let mut merged = merge_value(
        Some(&before),
        Some(&current),
        Some(&after),
        &target,
        "",
        conflicts,
    )
    .expect("merging three layers retains a layer");
    if merged == current {
        return Ok(());
    }
    let fields = merged.as_object_mut().expect("merged layer fields");
    if let Some(Value::Object(source)) = fields.remove("layerTypeAndImage") {
        fields.extend(source);
    }
    let mut layer: Element =
        serde_json::from_value(merged).map_err(|error| desegnos_core::Error(error.to_string()))?;
    // Validate the fields together with the current children.
    layer.children.clone_from(&live.children);
    if let Err(error) = layer.validate(next) {
        conflict(
            conflicts,
            &target,
            &error.to_string(),
            Some(current),
            Some(changed_fields(&before, &after)),
        );
    } else {
        *next.element_mut(base.id).expect("live layer exists") = layer;
    }
    Ok(())
}

fn merge_elements(
    next: &mut Project,
    base: &Page,
    size: Option<Uuid>,
    before_roots: &[Element],
    proposed_roots: &[Element],
    conflicts: &mut Vec<Conflict>,
) -> desegnos_core::Result<()> {
    let mut original = BTreeMap::new();
    let mut requested = BTreeMap::new();
    layer_index(before_roots, None, &mut original);
    layer_index(proposed_roots, None, &mut requested);

    for (&id, &(parent, before)) in &original {
        if let Some(&(_, after)) = requested.get(&id) {
            merge_layer(next, base, size, before, after, conflicts)?;
            continue;
        }
        if parent.is_some_and(|parent| !requested.contains_key(&parent)) {
            continue; // The request removed the whole parent subtree.
        }
        let Some((page, live_size, live)) = next.element_with_size(id) else {
            continue;
        };
        let mut live_layers = BTreeMap::new();
        let live_roots = if size.is_some() { &live_size.elements } else { &page.elements };
        layer_index(live_roots, None, &mut live_layers);
        let target = label(base, before);
        if page.id != base.id
            || size.is_some_and(|size| size != live_size.id)
            || live != before
            || live_layers.get(&id).map(|entry| entry.0) != Some(parent)
        {
            conflict(conflicts, &target, "Delete layer", Some(json!(live)), None);
            continue;
        }
        let command = Command::RemoveElements {
            page_id: page.id,
            ids: vec![id],
        };
        match next.apply(next.revision, command) {
            Ok(mut updated) => {
                // Use the normal layer deletion rules, then commit the entire merge once.
                updated.revision = next.revision;
                // A staged replacement layer may still need one of these pictures.
                updated.pictures.clone_from(&next.pictures);
                *next = updated;
            }
            Err(error) => conflict(
                conflicts,
                &target,
                &error.to_string(),
                Some(json!(live)),
                None,
            ),
        }
    }

    let mut first_original_seen = false;
    let mut behind = 0;
    for layer in proposed_roots {
        if original.contains_key(&layer.id) {
            first_original_seen = true;
            continue;
        }
        let target = label(base, layer);
        if let Some((_, live)) = next.element(layer.id) {
            if live != layer {
                conflict(
                    conflicts,
                    &target,
                    "Add layer",
                    Some(json!(live)),
                    Some(json!(layer)),
                );
            }
        } else if let Err(error) = layer.validate(next) {
            conflict(
                conflicts,
                &target,
                &error.to_string(),
                None,
                Some(json!(layer)),
            );
        } else if let Some(roots) = next.pages.iter_mut().find(|page| page.id == base.id)
            .and_then(|page| match size {
                Some(size) => page.sizes.iter_mut().find(|candidate| candidate.id == size).map(|size| &mut size.elements),
                None => Some(&mut page.elements),
            })
        {
            if first_original_seen {
                roots.push(layer.clone());
            } else {
                roots.insert(behind, layer.clone());
                behind += 1;
            }
        } else {
            conflict(
                conflicts,
                &target,
                "Layout was deleted",
                None,
                Some(json!(layer)),
            );
        }
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct TextEdit {
    start: usize,
    end: usize,
    text: String,
}

fn text_edits(base: &str, after: &str) -> Vec<TextEdit> {
    let patch = diffy::DiffOptions::new()
        .set_context_len(0)
        .create_patch(base, after);
    let mut edits = Vec::new();
    for hunk in patch.hunks() {
        let old = hunk.old_range();
        let start = old.start() - usize::from(!old.is_empty());
        let inserted: Vec<_> = hunk
            .lines()
            .iter()
            .filter_map(|line| match line {
                diffy::Line::Insert(text) => Some(*text),
                _ => None,
            })
            .collect();
        if old.len() > 1 && old.len() == inserted.len() {
            edits.extend(
                inserted
                    .into_iter()
                    .enumerate()
                    .map(|(offset, line)| TextEdit {
                        start: start + offset,
                        end: start + offset + 1,
                        text: line.into(),
                    }),
            );
        } else {
            edits.push(TextEdit {
                start,
                end: start + old.len(),
                text: inserted.concat(),
            });
        }
    }
    edits
}

fn overlaps(a: &TextEdit, b: &TextEdit) -> bool {
    (a.start < b.end && b.start < a.end)
        || (a.start == a.end && b.start == b.end && a.start == b.start)
}

fn render_edits(base: &[&str], edits: &[&TextEdit], start: usize, end: usize) -> String {
    let mut result = String::new();
    let mut cursor = start;
    for edit in edits {
        for line in &base[cursor..edit.start] {
            result.push_str(line);
        }
        result.push_str(&edit.text);
        cursor = edit.end;
    }
    for line in &base[cursor..end] {
        result.push_str(line);
    }
    result
}

fn changed_span<'a>(base: &str, after: &'a str) -> (usize, usize, &'a str) {
    let prefix = base
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let suffix = base[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    (
        prefix,
        base.len() - suffix,
        &after[prefix..after.len() - suffix],
    )
}

fn merge_line(base: &str, current: &str, proposed: &str) -> Option<String> {
    // Within a shared line, merge two independently located replacements.
    let mut spans = [changed_span(base, current), changed_span(base, proposed)];
    spans.sort_by_key(|&(start, end, _)| (start, end));
    let [(start, end, text), (next_start, next_end, next_text)] = spans;
    if end > next_start || (start == end && start == next_start && next_start == next_end) {
        return None;
    }
    Some(
        [
            &base[..start],
            text,
            &base[end..next_start],
            next_text,
            &base[next_end..],
        ]
        .concat(),
    )
}

fn merge_text(
    base: &str,
    current: &str,
    proposed: &str,
    target: &str,
    filename: &str,
    conflicts: &mut Vec<Conflict>,
) -> String {
    if proposed == base || proposed == current {
        return current.into();
    }
    if current == base {
        return proposed.into();
    }
    let lines: Vec<_> = base.split_inclusive('\n').collect();
    let user = text_edits(base, current);
    let request = text_edits(base, proposed);
    let mut combined = Vec::new();
    let mut kept: Vec<_> = user.iter().collect();
    for edit in &request {
        let first = user.partition_point(|user| user.end < edit.start);
        let shared: Vec<_> = user[first..]
            .iter()
            .take_while(|user| user.start <= edit.end)
            .filter(|user| overlaps(user, edit))
            .collect();
        if shared.is_empty() {
            kept.push(edit);
        } else if shared.as_slice() != [edit] {
            if let [user] = shared.as_slice()
                && user.start == edit.start
                && user.end == edit.end
                && edit.end == edit.start + 1
                && let Some(text) = merge_line(lines[edit.start], &user.text, &edit.text)
            {
                kept.retain(|hunk| !std::ptr::eq(*hunk, *user));
                combined.push(TextEdit {
                    start: edit.start,
                    end: edit.end,
                    text,
                });
                continue;
            }
            let first = shared[0].start.min(edit.start);
            let end = shared.last().unwrap().end.max(edit.end);
            conflict(
                conflicts,
                target,
                &format!("{filename}, line {}", first + 1),
                Some(json!(render_edits(&lines, &shared, first, end))),
                Some(json!(render_edits(&lines, &[edit], first, end))),
            );
        }
    }
    kept.extend(&combined);
    kept.sort_by_key(|edit| (edit.start, edit.end));
    render_edits(&lines, &kept, 0, lines.len())
}

fn merge_code(
    next: &mut Project,
    original: &Project,
    base: &Page,
    size: Option<Uuid>,
    original_code: Option<&PageCode>,
    proposed_code: Option<&PageCode>,
    conflicts: &mut Vec<Conflict>,
) -> desegnos_core::Result<()> {
    if proposed_code == original_code {
        return Ok(());
    }
    let Some(request) = proposed_code else {
        return Ok(());
    };
    let layout_id = size.unwrap_or_else(|| base.base_size_id());
    let before = match original_code {
        Some(code) => code.clone(),
        None => generate_layout_code(original, base.id, layout_id)?,
    };
    let fields = [
        ("index.html", &before.html, &request.html),
        ("styles.css", &before.css, &request.css),
        ("script.js", &before.js, &request.js),
    ];
    let Some(page) = next.page(base.id).ok().filter(|page| page.size(layout_id).is_some()) else {
        for (file, before, request) in fields {
            if before != request {
                conflict(conflicts, &base.name, file, None, Some(json!(request)));
            }
        }
        return Ok(());
    };
    let current = match super::code_for_layout(next, page, layout_id) {
        Some(code) => code.clone(),
        None if original_code.is_none() => generate_layout_code(next, base.id, layout_id)?,
        None => {
            for (file, before, request) in fields {
                if before != request {
                    conflict(conflicts, &base.name, file, None, Some(json!(request)));
                }
            }
            return Ok(());
        }
    };
    let merged = desegnos_core::PageCode {
        html: merge_text(
            &before.html,
            &current.html,
            &request.html,
            &page.name,
            "index.html",
            conflicts,
        ),
        css: merge_text(
            &before.css,
            &current.css,
            &request.css,
            &page.name,
            "styles.css",
            conflicts,
        ),
        js: merge_text(
            &before.js,
            &current.js,
            &request.js,
            &page.name,
            "script.js",
            conflicts,
        ),
    };
    if merged != current {
        super::set_layout_code(next, base.id, layout_id, merged).map_err(desegnos_core::Error)?;
    }
    Ok(())
}

pub(crate) fn merge(
    original: &Project,
    current: &Project,
    proposed: &Project,
) -> desegnos_core::Result<(Project, Vec<Conflict>)> {
    let mut next = current.clone();
    let mut conflicts = Vec::new();
    for (id, picture) in &proposed.pictures {
        if !original.pictures.contains_key(id) {
            next.pictures.entry(*id).or_insert_with(|| picture.clone());
        }
    }
    for base in &original.pages {
        let request = proposed.page(base.id)?;
        if original.schema_version < 15 {
            if base.elements != request.elements {
                merge_elements(&mut next, base, None, &base.elements, &request.elements, &mut conflicts)?;
            }
        } else {
            for layout in &base.sizes {
                if let Some(proposed) = request.size(layout.id) && layout.elements != proposed.elements {
                    merge_elements(&mut next, base, Some(layout.id), &layout.elements, &proposed.elements, &mut conflicts)?;
                }
            }
        }
    }
    for base in &original.pages {
        let request = proposed.page(base.id)?;
        if original.schema_version < 15 {
            merge_code(&mut next, original, base, None, base.code.as_ref(), request.code.as_ref(), &mut conflicts)?;
        } else {
            for layout in &base.sizes {
                if let Some(proposed) = request.size(layout.id) {
                    merge_code(&mut next, original, base, Some(layout.id), layout.code.as_ref(), proposed.code.as_ref(), &mut conflicts)?;
                }
            }
        }
    }
    next.prune_picture_store()?;
    for (id, picture) in &current.pictures {
        next.pictures.entry(*id).or_insert_with(|| picture.clone());
    }
    Ok((next, conflicts))
}

#[cfg(test)]
mod tests {
    use super::{merge, merge_text};
    use desegnos_core::{
        Appearance, ElementKind, PageCode, Project, Rect, Viewport, empty_element,
    };
    use serde_json::json;

    fn fixture() -> Project {
        let mut project = Project::new(
            "Merge".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut layer = empty_element(
            ElementKind::Text,
            Rect {
                x: 8.,
                y: 16.,
                width: 96.,
                height: 48.,
            },
        );
        layer.name = Some("Original".into());
        layer.text = "Before".into();
        project.pages[0].sizes[0].elements.push(layer);
        project
    }

    #[test]
    fn applies_independent_fields_and_reports_the_original_proposal() {
        let base = fixture();
        let mut current = base.clone();
        let mut proposed = base.clone();
        current.pages[0].sizes[0].elements[0].rect.x = 320.;
        current.pages[0].sizes[0].elements[0].text = "My text".into();
        proposed.pages[0].sizes[0].elements[0].text = "Request text".into();
        proposed.pages[0].sizes[0].elements[0].style.text_style.color = "#ff0000".into();
        let (result, conflicts) = merge(&base, &current, &proposed).unwrap();
        result.validate().unwrap();
        let layer = &result.pages[0].sizes[0].elements[0];
        assert_eq!(layer.rect.x, 320.);
        assert_eq!(layer.text, "My text");
        assert_eq!(layer.style.text_style.color, "#ff0000");
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].property, "text");
        assert_eq!(conflicts[0].current, Some(json!("My text")));
        assert_eq!(conflicts[0].proposed, Some(json!("Request text")));
    }

    #[test]
    fn does_not_remove_edited_layers_or_resurrect_deleted_layers() {
        let mut base = fixture();
        let mut second = base.pages[0].sizes[0].elements[0].clone();
        second.id = uuid::Uuid::new_v4();
        base.pages[0].sizes[0].elements.push(second);
        let mut current = base.clone();
        current.pages[0].sizes[0].elements.remove(0);
        current.pages[0].sizes[0].elements[0].text = "Keep this edit".into();
        let mut proposed = base.clone();
        proposed.pages[0].sizes[0].elements[0].text = "Request text".into();
        proposed.pages[0].sizes[0].elements.remove(1);
        let (result, conflicts) = merge(&base, &current, &proposed).unwrap();
        assert_eq!(result, current);
        assert_eq!(conflicts.len(), 2);
        assert!(
            conflicts
                .iter()
                .any(|conflict| conflict.property == "Layer was deleted"
                    && conflict.proposed == Some(json!({"text":"Request text"})))
        );
        assert!(
            conflicts
                .iter()
                .any(|conflict| conflict.property == "Delete layer" && conflict.proposed.is_none())
        );
    }

    #[test]
    fn merges_code_lines_and_keeps_conflicting_source_out_of_the_page() {
        let mut base = fixture();
        base.pages[0].sizes[0].code = Some(PageCode {
            html: "<button>Before</button>".into(),
            css: "a {color: black}\nb {color: black}\nc {color: black}\n".into(),
            js: String::new(),
        });
        let mut current = base.clone();
        let mut proposed = base.clone();
        let current_code = current.pages[0].sizes[0].code.as_mut().unwrap();
        current_code.css = "a {color: blue}\nb {color: black}\nc {color: black}\n".into();
        current_code.js = "console.log('mine');".into();
        let proposed_code = proposed.pages[0].sizes[0].code.as_mut().unwrap();
        proposed_code.css = "a {color: red}\nb {color: green}\nc {color: black}\n".into();
        proposed_code.html = "<button>Request</button>".into();
        let (result, conflicts) = merge(&base, &current, &proposed).unwrap();
        let code = result.pages[0].sizes[0].code.as_ref().unwrap();
        assert_eq!(
            code.css,
            "a {color: blue}\nb {color: green}\nc {color: black}\n"
        );
        assert_eq!(code.html, "<button>Request</button>");
        assert_eq!(code.js, "console.log('mine');");
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].proposed, Some(json!("a {color: red}\n")));
    }

    #[test]
    fn merges_independent_changes_on_one_stylesheet_line() {
        let mut conflicts = vec![];
        let out = merge_text(
            ".café {color: black; padding: 4px;}\n",
            ".café {color: red; padding: 4px;}\n",
            ".café {color: black; padding: 8px;}\n",
            "Home",
            "styles.css",
            &mut conflicts,
        );
        assert_eq!(out, ".café {color: red; padding: 8px;}\n");
        assert!(conflicts.is_empty());
    }

    #[test]
    fn merges_insertions_at_line_boundaries_without_shifting_user_edits() {
        let mut conflicts = vec![];
        let out = merge_text(
            "one\ntwo\nthree",
            "zero\none\nnew two\nthree",
            "one\ntwo\nthree\nfour",
            "Home",
            "index.html",
            &mut conflicts,
        );
        assert_eq!(out, "zero\none\nnew two\nthree\nfour");
        assert!(conflicts.is_empty());
    }
}
