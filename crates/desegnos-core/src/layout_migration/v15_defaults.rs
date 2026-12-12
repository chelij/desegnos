//! Neutral fields emitted by the original schema-v15 writer; never reinterpret as layout data.
use crate::{Error, Result};
use serde_json::{Map, Value};

/// A typed Page decode fast path still rejects a removed Page field.
/// Element flattens ElementKind and ignores an obsolete "overrides" key,
/// so typed decoding is only safe after ruling out a present (possibly escaped) key.
pub fn boundary_needs_reserved_field_scan(bytes: &[u8]) -> bool {
    const KEY: &[u8] = b"\"overrides\"";
    if bytes.windows(2).any(|pair| pair == b"\\u") {
        return true;
    }
    bytes
        .split_inclusive(|byte| *byte == b'o')
        .scan(0usize, |offset, segment| {
            *offset += segment.len();
            Some(*offset)
        })
        .any(|offset| offset >= 2 && bytes[offset - 2..].starts_with(KEY))
}

fn remove_neutral(
    object: &mut Map<String, Value>,
    tag: &str,
    is_empty: impl FnOnce(&Value) -> bool,
) -> Result<()> {
    if let Some(value) = object.get(tag) {
        if !is_empty(value) {
            return Err(Error(format!(
                "A schema v15 project contains the obsolete {tag} field."
            )));
        }
        object.remove(tag);
    }
    Ok(())
}

fn normalize_element(element: &mut Value) -> Result<()> {
    if let Some(fields) = element.as_object_mut() {
        remove_neutral(fields, "overrides", |value| {
            value.as_object().is_some_and(Map::is_empty)
        })?;
        if let Some(children) = fields.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                normalize_element(child)?;
            }
        }
    }
    // Leave object shape/types and unrelated values to strict typed decoding.
    Ok(())
}

pub fn normalize_v15_boundary(page: &mut Value) -> Result<()> {
    if let Some(fields) = page.as_object_mut() {
        remove_neutral(fields, "elements", |value| {
            value.as_array().is_some_and(Vec::is_empty)
        })?;
        remove_neutral(fields, "code", Value::is_null)?;
        if let Some(sizes) = fields.get_mut("sizes").and_then(Value::as_array_mut) {
            for size in sizes {
                if let Some(roots) = size.get_mut("elements").and_then(Value::as_array_mut) {
                    for element in roots {
                        normalize_element(element)?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn normalize_v15_header(project: &mut Value) -> Result<()> {
    if let Some(linked) = project.get_mut("linked").and_then(Value::as_object_mut) {
        for definition in linked.values_mut() {
            if let Some(master) = definition.get_mut("master") {
                normalize_element(master)?;
            }
        }
    }
    fn has_overrides(element: &Value) -> bool {
        element
            .get("overrides")
            .and_then(Value::as_object)
            .is_some_and(|map| !map.is_empty())
            || element
                .get("children")
                .and_then(Value::as_array)
                .is_some_and(|children| children.iter().any(has_overrides))
    }
    let freeze = project
        .get("reference")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item["kind"]["kind"] == "element" && has_overrides(&item["kind"]["element"])
            })
        });
    let decode_error = |error: serde_json::Error| Error(error.to_string());
    let legacy = if freeze {
        Some((
            serde_json::from_value::<uuid::Uuid>(project["id"].clone()).map_err(decode_error)?,
            project
                .get("linked")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(decode_error)?
                .unwrap_or_default(),
            project
                .get("styles")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(decode_error)?
                .unwrap_or_default(),
        ))
    } else {
        None
    };

    if let Some(reference) = project.get_mut("reference").and_then(Value::as_array_mut) {
        for entry in reference {
            let item = entry.get("id").cloned();
            if let Some(kind) = entry.get_mut("kind")
                && kind.get("kind").and_then(Value::as_str) == Some("element")
            {
                if let Some((project, links, styles)) = &legacy
                    && has_overrides(&kind["element"])
                {
                    let item =
                        serde_json::from_value(item.unwrap_or_default()).map_err(decode_error)?;
                    super::legacy_v14::freeze_v15_reference(kind, links, styles, *project, item)?;
                    continue;
                }
                let fields = kind.as_object_mut().expect("element kind is an object");
                remove_neutral(fields, "size", |value| {
                    value.is_null()
                        || value
                            .as_str()
                            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
                })?;
                if let Some(element) = fields.get_mut("element") {
                    normalize_element(element)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fast_path_does_not_mask_plain_or_escaped_reserved_keys() {
        assert!(!boundary_needs_reserved_field_scan(
            br#"{"sizes":[{"elements":[]}]}"#
        ));
        assert!(boundary_needs_reserved_field_scan(br#"{"overrides":{}}"#));
        assert!(boundary_needs_reserved_field_scan(
            br#"{"o\u0076errides":{}}"#
        ));
        assert!(boundary_needs_reserved_field_scan(
            br#"{"children":[{"overrides":0}]}"#
        ));
    }

    #[test]
    fn only_phase2_neutral_values_are_normalized_in_known_locations() {
        let mut page = json!({
            "elements": [], "code": null, "sizes": [{"elements": [
                {"overrides": {}, "children": [{"overrides": {}}]}
            ]}],
            "other": {"overrides": {"unrecognized": "not touched"}}
        });
        normalize_v15_boundary(&mut page).unwrap();
        assert_eq!(
            page,
            json!({
                "sizes": [{"elements": [{"children":[{}]}]}],
                "other": {"overrides": {"unrecognized": "not touched"}}
            })
        );
        for mut bad in [
            json!({"elements":[{}]}),
            json!({"elements":null}),
            json!({"code":{}}),
            json!({"sizes":[{"elements":[{"overrides":{"one":{}}}]}]}),
            json!({"sizes":[{"elements":[{"overrides":null}]}]}),
            json!({"sizes":[{"elements":[{"children":[{"overrides":[]}] }]}]}),
        ] {
            assert!(normalize_v15_boundary(&mut bad).is_err());
        }
    }

    #[test]
    fn linked_and_reference_elements_are_checked_separately() {
        let mut project = json!({
            "linked":{"example":{"master":{"overrides":{}}}},
            "reference":[{"kind":{"kind":"element","element":{"children":[{"overrides":{}}]}}}]
        });
        normalize_v15_header(&mut project).unwrap();
        assert_eq!(
            project,
            json!({
                "linked":{"example":{"master":{}}},
                "reference":[{"kind":{"kind":"element","element":{"children":[{}]}}}]
            })
        );
        let mut project = json!({"linked":{"example":{"master":{"overrides":{"one":{}}}}}});
        assert!(normalize_v15_header(&mut project).is_err());
    }
}
