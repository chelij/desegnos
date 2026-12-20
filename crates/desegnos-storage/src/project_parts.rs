use crate::ensure;
use desegnos_core::{
    Appearance, BoundaryKind, CanvasTemplate, Decision, DesignException, Error, ExportRecord,
    GenerationMode, GridSettings, LEGACY_LAYOUT_SCHEMA_VERSION, LinkedDefinition, NamedView,
    OutputType, Page, PageCode, PageSize, PendingRequest, PictureData, Project, ProjectStyles,
    Result, RootElements,
};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const SETTINGS: &str = "settings";
pub const REFERENCE: &str = "reference";
const RULER_GUIDES: &str = "ruler-guides";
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
    Picture(PictureData),
}

impl PartData {
    pub fn json(&self) -> Option<&[u8]> {
        match self {
            Self::Json(bytes) => Some(bytes),
            Self::Code(_) | Self::Picture(_) => None,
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

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PageSizeWithoutCode<'a> {
    id: Uuid,
    label: &'a str,
    width: u32,
    height: u32,
    kind: &'a BoundaryKind,
    x: f64,
    y: f64,
    #[serde(skip_serializing_if = "RootElements::is_empty")]
    elements: &'a RootElements,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageWithoutCode<'a> {
    id: Uuid,
    name: &'a str,
    path: &'a str,
    included: bool,
    output: &'a OutputType,
    sizes: Vec<PageSizeWithoutCode<'a>>,
    background: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    appearance: Option<&'a Appearance>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectSettings<'a> {
    styles: &'a ProjectStyles,
    schema_version: u32,
    template: &'a CanvasTemplate,
    id: Uuid,
    name: &'a str,
    revision: u64,
    appearance: &'a Appearance,
    show_grid: bool,
    grid_settings: &'a GridSettings,
    generation_mode: &'a GenerationMode,
    home_page_id: Uuid,
    linked: &'a BTreeMap<Uuid, LinkedDefinition>,
    requests: &'a [PendingRequest],
    views: &'a [NamedView],
    decisions: &'a [Decision],
    exceptions: &'a [DesignException],
    applied_job_ids: &'a [Uuid],
    #[serde(skip_serializing_if = "Option::is_none")]
    last_export: Option<&'a ExportRecord>,
}

fn canonical_part<T: serde::Serialize>(value: &T) -> Result<PartData> {
    Ok(PartData::Json(canonical_json_owned(
        serde_json::to_value(value).map_err(json)?,
    )))
}

pub(crate) fn page_without_code(page: &Page) -> PageWithoutCode<'_> {
    let Page {
        id,
        name,
        path,
        included,
        output,
        sizes,
        background,
        appearance,
    } = page;
    PageWithoutCode {
        id: *id,
        name,
        path,
        included: *included,
        output,
        sizes: sizes
            .iter()
            .map(|size| {
                let PageSize {
                    id,
                    label,
                    width,
                    height,
                    kind,
                    x,
                    y,
                    elements,
                    code: _,
                } = size;
                PageSizeWithoutCode {
                    id: *id,
                    label,
                    width: *width,
                    height: *height,
                    kind,
                    x: *x,
                    y: *y,
                    elements,
                }
            })
            .collect(),
        background,
        appearance: appearance.as_ref(),
    }
}

pub fn split_project(project: &Project) -> Result<BTreeMap<String, PartData>> {
    project.validate()?;
    let mut parts = BTreeMap::new();
    for (index, page) in project.pages.iter().enumerate() {
        parts.insert(
            boundary_part(index, page.id),
            canonical_part(&page_without_code(page))?,
        );
    }

    add_code_parts(project, &mut parts);
    split_header(project, &mut parts)?;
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
    for size in project.pages.iter().flat_map(|page| &page.sizes) {
        if let Some(code) = &size.code {
            add(size.id, code);
        }
    }
}

pub(crate) fn split_project_header(project: &Project) -> Result<BTreeMap<String, PartData>> {
    let mut parts = BTreeMap::new();
    split_header(project, &mut parts)?;
    Ok(parts)
}

fn split_header(
    project: &Project,
    parts: &mut BTreeMap<String, PartData>,
) -> Result<()> {
    let Project {
        styles,
        schema_version,
        template,
        id,
        name,
        revision,
        appearance,
        show_grid,
        grid_settings,
        ruler_guides,
        generation_mode,
        home_page_id,
        pages: _,
        brief,
        imported_identity,
        pictures,
        reference,
        pointers,
        linked,
        requests,
        views,
        decisions,
        exceptions,
        applied_job_ids,
        latest_generation,
        last_export,
    } = project;

    parts.insert(REFERENCE.to_owned(), canonical_part(reference)?);
    parts.insert(POINTERS.to_owned(), canonical_part(pointers)?);
    parts.insert(BRIEF.to_owned(), canonical_part(brief)?);
    parts.insert(IDENTITY.to_owned(), canonical_part(imported_identity)?);
    parts.insert(DOSSIER.to_owned(), canonical_part(latest_generation)?);

    // Optional editor metadata: old readers can still open the artwork, and
    // projects with no guides keep their existing canonical settings bytes.
    if !ruler_guides.is_empty() {
        parts.insert(RULER_GUIDES.to_owned(), canonical_part(ruler_guides)?);
    }

    let settings = ProjectSettings {
        styles,
        schema_version: *schema_version,
        template,
        id: *id,
        name,
        revision: *revision,
        appearance,
        show_grid: *show_grid,
        grid_settings,
        generation_mode,
        home_page_id: *home_page_id,
        linked,
        requests,
        views,
        decisions,
        exceptions,
        applied_job_ids,
        last_export: last_export.as_ref(),
    };
    parts.insert(SETTINGS.to_owned(), canonical_part(&settings)?);

    for (id, picture) in pictures {
        picture.validate()?;
        parts.insert(picture_part(*id), PartData::Picture(picture.clone()));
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

    let source_schema = root
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| Error("The saved project has no valid schema version.".into()))?;
    let legacy = source_schema == LEGACY_LAYOUT_SCHEMA_VERSION;
    ensure(
        legacy || source_schema == desegnos_core::SCHEMA_VERSION,
        "This project uses an unsupported schema version. The original has not been changed.",
    )?;

    let mut pages = Vec::new();
    let mut pictures = BTreeMap::new();
    let mut code_parts = BTreeMap::<Uuid, PageCode>::new();
    for (name, part) in parts {
        if let Some(index) = boundary_index(name) {
            pages.push((index, name.as_str(), part));
        } else if let Some((id, file)) = parse_code_part(name) {
            let PartData::Code(bytes) = part else {
                return Err(Error(format!("The code part {name} does not hold code.")));
            };
            let text = String::from_utf8(bytes.clone())
                .map_err(|err| Error(format!("The code part {name} is not valid UTF-8: {err}")))?;
            let entry = code_parts.entry(id).or_default();
            match file {
                "index.html" => entry.html = text,
                "styles.css" => entry.css = text,
                "script.js" => entry.js = text,
                _ => unreachable!("parse_code_part checks file names"),
            }
        } else if let Some(id) = picture_id(name) {
            let PartData::Picture(picture) = part else {
                return Err(Error(format!("The picture part {name} holds JSON.")));
            };
            pictures.insert(id, picture.clone());
        }
    }
    pages.sort_by_key(|(index, _, _)| *index);
    for (expected, (index, _, _)) in pages.iter().enumerate() {
        ensure(
            *index == expected,
            "The saved project is missing a boundary.",
        )?;
    }
    let mut take_code = |id| code_parts.remove(&id);
    root.insert("reference".into(), list(read(parts, REFERENCE)?)?);
    root.insert("pointers".into(), list(read(parts, POINTERS)?)?);
    if let Some(guides) = parts.get(RULER_GUIDES) {
        root.insert("rulerGuides".into(), parse(RULER_GUIDES, guides)?);
    }
    root.insert("brief".into(), read(parts, BRIEF)?);
    let identity = read(parts, IDENTITY)?;
    if !identity.is_null() {
        root.insert("importedIdentity".into(), identity);
    }
    root.insert("latestGeneration".into(), read(parts, DOSSIER)?);

    let mut project = if legacy {
        let raw_pages: Vec<Value> = pages
            .into_iter()
            .map(|(_, name, part)| {
                let mut raw = parse(name, part)?;
                let fields = raw
                    .as_object_mut()
                    .ok_or_else(|| Error(format!("The saved boundary {name} is not an object.")))?;
                let page_id: Uuid =
                    serde_json::from_value(fields.get("id").cloned().unwrap_or(Value::Null))
                        .map_err(json)?;
                if let Some(code) = take_code(page_id) {
                    if let Some(existing) = fields.get("code") {
                        // The previous typed Page decode checked inline shape before
                        // reattaching external text. Do not mask malformed inline JSON.
                        let _: Option<PageCode> =
                            serde_json::from_value(existing.clone()).map_err(json)?;
                    }
                    fields.insert("code".into(), serde_json::to_value(code).map_err(json)?);
                }
                Ok(raw)
            })
            .collect::<Result<_>>()?;
        ensure(
            code_parts.is_empty(),
            "A stored code part does not belong to a project boundary.",
        )?;
        root.insert("pages".into(), Value::Array(raw_pages));
        if !pictures.is_empty() {
            // Very old data put pictures in settings; real blob parts override
            // that map exactly as before. Only v14 pays this temporary copy, and
            // the output can still reuse the original Arc allocations.
            root.insert(
                "pictures".into(),
                serde_json::to_value(&pictures).map_err(json)?,
            );
        }
        desegnos_core::migrate_v14_json(Value::Object(root))?
    } else {
        let mut typed = Vec::with_capacity(pages.len());
        for (_, name, part) in pages {
            let mut page = read_v15_boundary(name, part)?;
            for size in &mut page.sizes {
                if let Some(code) = take_code(size.id) {
                    size.code = Some(code.into());
                }
            }
            typed.push(page);
        }
        ensure(
            code_parts.is_empty(),
            "A stored code part does not belong to a project boundary.",
        )?;
        root.insert("pages".into(), Value::Array(vec![]));
        if !pictures.is_empty() {
            root.remove("pictures");
        }
        let mut header = Value::Object(root);
        desegnos_core::normalize_v15_header(&mut header)?;
        let mut project: Project = serde_json::from_value(header).map_err(json)?;
        project.pages = typed.into();
        project
    };
    if !pictures.is_empty() {
        for picture in pictures.values() {
            picture.validate()?;
        }
        project.pictures = pictures;
    }
    if !legacy {
        project.validate()?;
    }
    Ok((project, source_schema))
}

fn read_v15_boundary(name: &str, part: &PartData) -> Result<Page> {
    let bytes = part
        .json()
        .ok_or_else(|| Error(format!("The {name} part does not hold JSON.")))?;
    if !desegnos_core::boundary_needs_reserved_field_scan(bytes)
        && let Ok(page) = serde_json::from_slice::<Page>(bytes)
    {
        return Ok(page);
    }
    let mut raw = parse(name, part)?;
    desegnos_core::normalize_v15_boundary(&mut raw)?;
    serde_json::from_value(raw).map_err(json)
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
        PartData::Picture(_) => Err(Error(format!("The {name} part holds a picture."))),
    }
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
        let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();
        let picture = PictureData::from_bytes("image/gif", gif).unwrap();
        let uri = picture.data_uri();
        project.pictures.insert(id, picture.clone());
        let mut parts = split_project(&project).unwrap();
        let joined = join_project(&parts).unwrap();
        assert_eq!(joined, project);
        assert!(joined.pictures[&id].ptr_eq(&picture));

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

        assert!(PictureData::from_data_uri("not a data URI").is_err());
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

    #[test]
    fn empty_png_picture_is_rejected_on_load_and_save_while_missing_parts_keep_precedence() {
        let mut project = sample_project();
        let empty_png = PictureData::from_raw_parts("image/png", Vec::new());
        let id = empty_png.content_id();

        let mut img = desegnos_core::empty_element(
            desegnos_core::ElementKind::Image,
            desegnos_core::Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
        );
        img.image = Some(id);
        project.pages[0].sizes[0].elements.push(img);
        project.pictures.insert(id, empty_png.clone());

        // Save (split_project) must reject an empty image/png blob.
        assert!(
            split_project(&project).is_err(),
            "split_project must reject invalid empty image/png picture"
        );

        // Build a valid parts map, then swap in the invalid empty image/png blob.
        let mut valid_project = sample_project();
        let valid_gif = PictureData::from_bytes(
            "image/gif",
            b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec(),
        )
        .unwrap();
        let valid_id = valid_gif.content_id();
        valid_project.pictures.insert(valid_id, valid_gif);
        let mut parts = split_project(&valid_project).unwrap();
        parts.insert(picture_part(id), PartData::Picture(empty_png));

        // Load (join_project) must reject the invalid empty image/png blob.
        assert!(
            join_project(&parts).is_err(),
            "join_project must reject invalid empty image/png picture"
        );

        // When a required part is also missing, the missing-part error must take precedence.
        parts.remove(REFERENCE);
        let err = join_project(&parts).unwrap_err().to_string();
        assert!(
            err.contains(REFERENCE) && err.contains("missing"),
            "missing-part error should take precedence over invalid picture content, got: {err}"
        );
    }
}
