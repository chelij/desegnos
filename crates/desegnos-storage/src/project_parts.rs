use crate::ensure;
use base64::{Engine, engine::general_purpose::STANDARD};
use desegnos_core::{Error, LEGACY_LAYOUT_SCHEMA_VERSION, Page, PageCode, Project, Result};
use serde_json::{Map, Value};
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};
use uuid::Uuid;

pub const SETTINGS: &str = "settings";
pub const REFERENCE: &str = "reference";
pub const POINTERS: &str = "pointers";
pub const BRIEF: &str = "brief";
pub const IDENTITY: &str = "identity";
pub const DOSSIER: &str = "dossier";

const BOUNDARY: &str = "boundary";
const PICTURE: &str = "picture";
const CODE: &str = "code";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartData {
    Json(Vec<u8>),
    Code(Vec<u8>),
    Picture { uri: Arc<str> },
}

impl PartData {
    pub fn json(&self) -> Option<&[u8]> {
        match self {
            Self::Json(bytes) => Some(bytes),
            Self::Code(_) | Self::Picture { .. } => None,
        }
    }
}

pub fn boundary_part(index: usize, id: Uuid) -> String {
    format!("{BOUNDARY}/{index:04}/{id}")
}

pub fn picture_part(id: Uuid) -> String {
    format!("{PICTURE}/{id}")
}

pub fn code_html_part(id: Uuid) -> String {
    format!("{CODE}/{id}/index.html")
}

pub fn code_css_part(id: Uuid) -> String {
    format!("{CODE}/{id}/styles.css")
}

pub fn code_js_part(id: Uuid) -> String {
    format!("{CODE}/{id}/script.js")
}

fn parse_code_part(name: &str) -> Option<(Uuid, &str)> {
    let rest = name.strip_prefix(CODE)?.strip_prefix('/')?;
    let (id_str, file) = rest.split_once('/')?;
    let id = Uuid::parse_str(id_str).ok()?;
    match file {
        "index.html" | "styles.css" | "script.js" => Some((id, file)),
        _ => None,
    }
}

fn boundary_index(name: &str) -> Option<usize> {
    let rest = name.strip_prefix(BOUNDARY)?.strip_prefix('/')?;
    let (index, _) = rest.split_once('/')?;
    index.parse().ok()
}

fn picture_id(name: &str) -> Option<Uuid> {
    Uuid::parse_str(name.strip_prefix(PICTURE)?.strip_prefix('/')?).ok()
}

pub fn canonical_json(value: &Value) -> Vec<u8> {
    canonical_json_owned(value.clone())
}

pub fn canonical_json_owned(mut value: Value) -> Vec<u8> {
    value.sort_all_objects();
    serde_json::to_vec(&value).expect("serializing a JSON value is infallible")
}

pub fn split_project(project: &Project) -> Result<BTreeMap<String, PartData>> {
    project.validate()?;
    let value = serde_json::to_value(project).map_err(json)?;
    let mut root = match value {
        Value::Object(map) => map,
        _ => return Err(Error("The project did not serialize as an object.".into())),
    };
    let mut parts = BTreeMap::new();

    let pages = root.remove("pages").unwrap_or_else(|| Value::Array(vec![]));
    let pages = match pages {
        Value::Array(pages) => pages,
        _ => return Err(Error("The project boundaries are not a list.".into())),
    };
    for (index, mut page) in pages.into_iter().enumerate() {
        let id = page
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| Error("A boundary in the project has no valid id.".into()))?;
        if let Value::Object(map) = &mut page {
            map.remove("code");
            if let Some(Value::Array(sizes)) = map.get_mut("sizes") {
                for size in sizes {
                    if let Value::Object(size) = size {
                        size.remove("code");
                    }
                }
            }
        }
        parts.insert(
            boundary_part(index, id),
            PartData::Json(canonical_json_owned(page)),
        );
    }

    add_code_parts(project, &mut parts);
    split_header(project, root, &mut parts)?;
    Ok(parts)
}

pub(crate) fn add_code_parts(project: &Project, parts: &mut BTreeMap<String, PartData>) {
    let mut add = |id, code: &PageCode| {
        parts.insert(
            code_html_part(id),
            PartData::Code(code.html.as_bytes().to_vec()),
        );
        parts.insert(
            code_css_part(id),
            PartData::Code(code.css.as_bytes().to_vec()),
        );
        parts.insert(
            code_js_part(id),
            PartData::Code(code.js.as_bytes().to_vec()),
        );
    };
    for page in &project.pages {
        if project.schema_version == LEGACY_LAYOUT_SCHEMA_VERSION {
            if let Some(code) = &page.code {
                add(page.id, code);
            }
        } else {
            for size in &page.sizes {
                if let Some(code) = &size.code {
                    add(size.id, code);
                }
            }
        }
    }
}

pub(crate) fn boundary_without_code(page: &Page) -> Cow<'_, Page> {
    if page.code.is_none() && page.sizes.iter().all(|size| size.code.is_none()) {
        return Cow::Borrowed(page);
    }
    let mut boundary = page.clone();
    boundary.code = None;
    for size in &mut boundary.sizes {
        size.code = None;
    }
    Cow::Owned(boundary)
}

pub(crate) fn split_project_header(project: &Project) -> Result<BTreeMap<String, PartData>> {
    let mut header = project.clone();
    header.pages.clear();
    header.pictures.clear();
    let Value::Object(mut root) = serde_json::to_value(&header).map_err(json)? else {
        return Err(Error("The project did not serialize as an object.".into()));
    };
    root.remove("pages");
    let mut parts = BTreeMap::new();
    split_header(project, root, &mut parts)?;
    Ok(parts)
}

fn split_header(
    project: &Project,
    mut root: Map<String, Value>,
    parts: &mut BTreeMap<String, PartData>,
) -> Result<()> {
    for (key, name, empty) in [
        ("reference", REFERENCE, Value::Array(vec![])),
        ("pointers", POINTERS, Value::Array(vec![])),
        ("brief", BRIEF, Value::Null),
        ("importedIdentity", IDENTITY, Value::Null),
        ("latestGeneration", DOSSIER, Value::Null),
    ] {
        let part = root.remove(key).unwrap_or(empty);
        parts.insert(name.to_owned(), PartData::Json(canonical_json_owned(part)));
    }

    root.remove("pictures");
    parts.insert(
        SETTINGS.to_owned(),
        PartData::Json(canonical_json_owned(Value::Object(root))),
    );
    for (id, uri) in &project.pictures {
        ensure_picture_uri(uri)?;
        parts.insert(picture_part(*id), PartData::Picture { uri: uri.clone() });
    }
    Ok(())
}

pub fn join_project(parts: &BTreeMap<String, PartData>) -> Result<Project> {
    join_project_with_schema(parts).map(|(project, _)| project)
}

pub(crate) fn join_project_with_schema(
    parts: &BTreeMap<String, PartData>,
) -> Result<(Project, u32)> {
    let mut root = match read(parts, SETTINGS)? {
        Value::Object(map) => map,
        _ => return Err(Error("The project settings part is not an object.".into())),
    };

    let mut pages: Vec<(usize, Page)> = Vec::new();
    let mut pictures = BTreeMap::new();
    let mut code_parts: BTreeMap<Uuid, (Option<String>, Option<String>, Option<String>)> =
        BTreeMap::new();
    for (name, part) in parts {
        if let Some(index) = boundary_index(name) {
            let page = match part {
                PartData::Json(bytes) => match serde_json::from_slice::<Page>(bytes) {
                    Ok(page) => page,
                    Err(_) => serde_json::from_value(parse(name, part)?).map_err(json)?,
                },
                PartData::Code(_) | PartData::Picture { .. } => {
                    return Err(Error(format!("The {name} part does not hold JSON.")));
                }
            };
            pages.push((index, page));
        } else if let Some((id, file)) = parse_code_part(name) {
            let PartData::Code(bytes) = part else {
                return Err(Error(format!("The code part {name} does not hold code.")));
            };
            let text = String::from_utf8(bytes.clone())
                .map_err(|error| Error(format!("The code part {name} is not valid UTF-8: {error}")))?;
            let entry = code_parts.entry(id).or_default();
            match file {
                "index.html" => entry.0 = Some(text),
                "styles.css" => entry.1 = Some(text),
                "script.js" => entry.2 = Some(text),
                _ => {}
            }
        } else if let Some(id) = picture_id(name) {
            let PartData::Picture { uri } = part else {
                return Err(Error(format!("The picture part {name} holds JSON.")));
            };
            ensure_picture_uri(uri)?;
            pictures.insert(id, Arc::clone(uri));
        }
    }
    pages.sort_by_key(|(index, _)| *index);
    for (expected, (index, _)) in pages.iter().enumerate() {
        ensure(
            *index == expected,
            "The saved project is missing a boundary.".to_string(),
        )?;
    }
    let legacy = root.get("schemaVersion").and_then(Value::as_u64)
        == Some(u64::from(LEGACY_LAYOUT_SCHEMA_VERSION));
    let mut take_code = |id| {
        code_parts.remove(&id).map(|(html, css, js)| PageCode {
            html: html.unwrap_or_default(),
            css: css.unwrap_or_default(),
            js: js.unwrap_or_default(),
        })
    };
    for (_, page) in &mut pages {
        if legacy {
            if let Some(code) = take_code(page.id) {
                page.code = Some(code);
            }
        } else {
            for size in &mut page.sizes {
                if let Some(code) = take_code(size.id) {
                    size.code = Some(code);
                }
            }
        }
    }
    ensure(
        code_parts.is_empty(),
        "A stored code part does not belong to a project boundary.",
    )?;
    root.insert("pages".into(), Value::Array(vec![]));
    root.insert("reference".into(), list(read(parts, REFERENCE)?)?);
    root.insert("pointers".into(), list(read(parts, POINTERS)?)?);
    root.insert("brief".into(), read(parts, BRIEF)?);
    let identity = read(parts, IDENTITY)?;
    if !identity.is_null() {
        root.insert("importedIdentity".into(), identity);
    }
    root.insert("latestGeneration".into(), read(parts, DOSSIER)?);
    if !pictures.is_empty() {
        root.remove("pictures");
    }

    let mut project: Project = serde_json::from_value(Value::Object(root)).map_err(json)?;
    project.pages = pages.into_iter().map(|(_, page)| page).collect();
    if !pictures.is_empty() {
        project.pictures = pictures;
    }
    let source_schema = project.schema_version;
    if source_schema == LEGACY_LAYOUT_SCHEMA_VERSION {
        project = desegnos_core::migrate_v14_layouts(&project)?;
    } else {
        project.validate()?;
    }
    Ok((project, source_schema))
}

fn list(value: Value) -> Result<Value> {
    match value {
        Value::Null => Ok(Value::Array(vec![])),
        Value::Array(items) => Ok(Value::Array(items)),
        _ => Err(Error("A stored project list is not a list.".into())),
    }
}

fn read(parts: &BTreeMap<String, PartData>, name: &str) -> Result<Value> {
    let part = parts
        .get(name)
        .ok_or_else(|| Error(format!("The saved project is missing its {name} part.")))?;
    parse(name, part)
}

fn parse(name: &str, part: &PartData) -> Result<Value> {
    match part {
        PartData::Json(bytes) => {
            serde_json::from_slice(bytes).map_err(|error| Error(format!("{name}: {error}")))
        }
        PartData::Code(_) => Err(Error(format!("The {name} part holds code."))),
        PartData::Picture { .. } => Err(Error(format!("The {name} part holds a picture."))),
    }
}

fn ensure_picture_uri(uri: &str) -> Result<()> {
    let (mime, encoded) = desegnos_core::limits::split_image_data_uri(uri)?;
    ensure(
        mime.starts_with("image/") && !encoded.is_empty(),
        "A project picture is not an embedded image.",
    )
}

pub(crate) fn decode_picture(uri: &Arc<str>) -> Result<(String, Vec<u8>)> {
    let rest = uri
        .strip_prefix("data:")
        .ok_or_else(|| Error("A project picture is not a data URI.".into()))?;
    let (mime, encoded) = rest
        .split_once(";base64,")
        .ok_or_else(|| Error("A project picture is not embedded base64.".into()))?;
    ensure(
        mime.starts_with("image/"),
        "A project picture has no image media type.".to_string(),
    )?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| Error("A project picture holds invalid base64.".into()))?;
    ensure(!bytes.is_empty(), "A project picture is empty.".to_string())?;
    Ok((mime.to_owned(), bytes))
}

fn json(error: serde_json::Error) -> Error {
    Error(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, Viewport};

    fn sample_project() -> Project {
        Project::new(
            "Untitled".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap()
    }

    #[test]
    fn join_reuses_picture_storage_and_preserves_legacy_header_pictures() {
        let mut project = sample_project();
        let id = Uuid::from_u128(1);
        let uri: Arc<str> = Arc::from("data:image/gif;base64,R0lGODlhAQABAAAAOw==");
        project.pictures.insert(id, uri.clone());
        let mut parts = split_project(&project).unwrap();
        let joined = join_project(&parts).unwrap();
        assert_eq!(joined, project);
        assert!(Arc::ptr_eq(&joined.pictures[&id], &uri));

        let mut header = read(&parts, SETTINGS).unwrap();
        header["pictures"] = serde_json::json!({ "not a UUID": "ignored legacy data" });
        parts.insert(
            SETTINGS.into(),
            PartData::Json(canonical_json_owned(header.clone())),
        );
        assert_eq!(join_project(&parts).unwrap(), project);

        parts.remove(&picture_part(id));
        assert!(join_project(&parts).is_err());
        header["pictures"] = serde_json::json!({ id.to_string(): uri });
        parts.insert(
            SETTINGS.into(),
            PartData::Json(canonical_json_owned(header)),
        );
        assert_eq!(join_project(&parts).unwrap(), project);

        parts.insert(
            picture_part(id),
            PartData::Picture {
                uri: Arc::from("not a data URI"),
            },
        );
        assert!(
            join_project(&parts)
                .unwrap_err()
                .to_string()
                .contains("base64 data URI")
        );
    }

    #[test]
    fn join_keeps_legacy_duplicate_field_parsing_and_rejects_corrupt_pages() {
        let project = sample_project();
        let mut parts = split_project(&project).unwrap();
        let name = boundary_part(0, project.pages[0].id);
        let mut bytes = br#"{"name":"shadowed field","#.to_vec();
        bytes.extend_from_slice(&parts[&name].json().unwrap()[1..]);
        parts.insert(name.clone(), PartData::Json(bytes));
        assert_eq!(join_project(&parts).unwrap(), project);

        parts.insert(name.clone(), PartData::Json(b"{".to_vec()));
        assert!(
            join_project(&parts)
                .unwrap_err()
                .to_string()
                .contains(&name)
        );
        parts.insert(name, PartData::Json(b"{}".to_vec()));
        assert!(
            join_project(&parts)
                .unwrap_err()
                .to_string()
                .contains("missing field")
        );
    }

    #[test]
    fn canonical_json_sorts_every_object_and_preserves_the_rest_byte_for_byte() {
        let input: Value = serde_json::from_str(
            r#"{
                "z": {"b": 2, "a": {"y": [{"d": 4, "c": 3}], "x": 1e100}},
                "a": ["é", {"q": -0.0, "p": 9007199254740993}, "\u0007\n\"\\/"],
                "m": {"nested": {"b": true, "a": null}}
            }"#,
        )
        .unwrap();
        let expected = r#"{"a":["é",{"p":9007199254740993,"q":-0.0},"\u0007\n\"\\/"],"m":{"nested":{"a":null,"b":true}},"z":{"a":{"x":1e+100,"y":[{"c":3,"d":4}]},"b":2}}"#.as_bytes();
        assert_eq!(canonical_json_owned(input.clone()), expected);
        assert_eq!(canonical_json(&input), expected);
    }
}
