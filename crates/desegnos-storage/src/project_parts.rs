use crate::ensure;
use desegnos_core::{
    Appearance, CanvasTemplate, Decision, DesignException, Error, ExportRecord,
    GenerationMode, GridSettings, LEGACY_LAYOUT_SCHEMA_VERSION, LinkedDefinition, NamedView,
    LayoutFileMetadata, OutputType, Page, PageCode, PendingRequest, PictureData, Project, ProjectStyles,
    Result,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const SETTINGS: &str = "settings";
pub const REFERENCE: &str = "reference";
const RULER_GUIDES: &str = "ruler-guides";
const DOCUMENT_LAYER_NOTES: &str = "document-layer-notes";
const LAYOUT_DOCUMENTS: &str = "layout-documents";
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
pub(crate) struct PageWithoutCode<'a> {
    id: Uuid,
    name: &'a str,
    path: &'a str,
    included: bool,
    output: &'a OutputType,
    sizes: Vec<LayoutFileMetadata<'a>>,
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
        sizes: sizes.iter().map(|size| size.file_metadata()).collect(),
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
        if let Some(code) = &size.code() {
            add(size.id, code);
        }
    }
}

/// Keep source ownership and non-rendered memberships together, rather than
/// writing independently optional metadata parts for each layout.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IndexedLayoutDocuments {
    layouts: BTreeSet<Uuid>,
    logical_groups: BTreeMap<Uuid, desegnos_core::LogicalGroups>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    dormant_layers: BTreeMap<Uuid, desegnos_core::DormantLayers>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    private_layer_metadata: BTreeMap<Uuid, desegnos_core::PrivateLayerMetadata>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredLayoutDocuments {
    LayoutIds(BTreeSet<Uuid>),
    WithGroups(IndexedLayoutDocuments),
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
        document_layer_notes,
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

    if !document_layer_notes.is_empty() {
        parts.insert(DOCUMENT_LAYER_NOTES.to_owned(), canonical_part(document_layer_notes)?);
    }

    // Keep this index independent of the code paths and of the boundary cache:
    // losing all three paths for one layout must not turn it into a native layout.
    let documents: BTreeSet<_> = project.pages.iter().flat_map(|page| &page.sizes)
        .filter(|size| size.code().is_some()).map(|size| size.id).collect();
    if !documents.is_empty() {
        let logical_groups: BTreeMap<_, _> = project.pages.iter().flat_map(|page| &page.sizes)
            .filter_map(|size| {
                let groups = size.code()?.logical_groups();
                (!groups.is_empty()).then(|| (size.id, groups.clone()))
            }).collect();
        let dormant_layers: BTreeMap<_, _> = project.pages.iter().flat_map(|page| &page.sizes)
            .filter_map(|size| {
                let layers = size.code()?.dormant_layers();
                (!layers.is_empty()).then(|| (size.id, layers.clone()))
            }).collect();
        let private_layer_metadata: BTreeMap<_, _> = project.pages.iter().flat_map(|page| &page.sizes)
            .filter_map(|size| {
                let labels = size.code()?.private_layer_metadata();
                (!labels.is_empty()).then(|| (size.id,labels.clone()))
            }).collect();
        let part = if logical_groups.is_empty() && dormant_layers.is_empty() && private_layer_metadata.is_empty() {
            canonical_part(&documents)?
        } else {
            canonical_part(&IndexedLayoutDocuments { layouts: documents, logical_groups, dormant_layers, private_layer_metadata })?
        };
        parts.insert(LAYOUT_DOCUMENTS.to_owned(), part);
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

#[derive(Default)]
struct StoredDocumentParts {
    html: Option<String>,
    css: Option<String>,
    js: Option<String>,
}

impl StoredDocumentParts {
    fn insert(&mut self, file: &str, text: String, part: &str) -> Result<()> {
        let target = match file {
            "index.html" => &mut self.html,
            "styles.css" => &mut self.css,
            "script.js" => &mut self.js,
            _ => unreachable!("parse_code_part checks file names"),
        };
        ensure(target.is_none(), &format!("The stored document file {part} appears twice."))?;
        *target = Some(text);
        Ok(())
    }

    fn into_code(self, layout: Uuid, legacy: bool) -> Result<PageCode> {
        let value = |text: Option<String>, name: fn(Uuid) -> String| match text {
            Some(text) => Ok(text),
            None if legacy => Ok(String::new()),
            None => Err(Error(format!(
                "The saved layout is missing {}. The original has not been changed.",
                name(layout),
            ))),
        };
        Ok(PageCode {
            html: value(self.html, code_html_part)?,
            css: value(self.css, code_css_part)?,
            js: value(self.js, code_js_part)?,
        })
    }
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
    ensure(!legacy || desegnos_core::LEGACY_LAYOUT_FIXTURES,
        "This project uses an older layout format. Open it in an earlier version of Desegnos.")?;
    ensure(
        legacy || source_schema == desegnos_core::SCHEMA_VERSION,
        "This project uses an unsupported schema version. The original has not been changed.",
    )?;

    let mut pages = Vec::new();
    let mut pictures = BTreeMap::new();
    let mut code_parts = BTreeMap::<Uuid, StoredDocumentParts>::new();
    for (name, part) in parts {
        if let Some(index) = boundary_index(name) {
            pages.push((index, name.as_str(), part));
        } else if let Some((id, file)) = parse_code_part(name) {
            let PartData::Code(bytes) = part else {
                return Err(Error(format!("The code part {name} does not hold code.")));
            };
            let text = String::from_utf8(bytes.clone())
                .map_err(|err| Error(format!("The code part {name} is not valid UTF-8: {err}")))?;
            code_parts.entry(id).or_default().insert(file, text, name)?;
        } else if let Some(id) = picture_id(name) {
            let PartData::Picture(picture) = part else {
                return Err(Error(format!("The picture part {name} holds JSON.")));
            };
            pictures.insert(id, picture.clone());
        }
    }
    let mut layout_groups = BTreeMap::new();
    let mut layout_dormant = BTreeMap::new();
    let mut layout_labels = BTreeMap::new();
    if !legacy && let Some(part) = parts.get(LAYOUT_DOCUMENTS) {
        let documents = match serde_json::from_value(parse(LAYOUT_DOCUMENTS, part)?).map_err(json)? {
            StoredLayoutDocuments::LayoutIds(ids) => ids,
            StoredLayoutDocuments::WithGroups(IndexedLayoutDocuments { layouts, logical_groups, dormant_layers, private_layer_metadata }) => {
                ensure(logical_groups.keys().all(|id| layouts.contains(id))
                    && dormant_layers.keys().all(|id| layouts.contains(id))
                    && private_layer_metadata.keys().all(|id| layouts.contains(id)),
                    "Stored editor layers do not belong to a saved layout document.")?;
                layout_groups = logical_groups;
                layout_dormant = dormant_layers;
                layout_labels = private_layer_metadata;
                layouts
            }
        };
        if let Some(id) = documents.iter().find(|id| !code_parts.contains_key(id)) {
            return Err(Error(format!(
                "The saved layout {id} is missing all its document files. The original has not been changed."
            )));
        }
        ensure(
            code_parts.keys().all(|id| documents.contains(id)),
            "A stored code part does not match the saved layout document index.",
        )?;
    }
    pages.sort_by_key(|(index, _, _)| *index);
    for (expected, (index, _, _)) in pages.iter().enumerate() {
        ensure(
            *index == expected,
            "The saved project is missing a boundary.",
        )?;
    }
    let mut take_code = |id| code_parts.remove(&id)
        .map(|document| document.into_code(id, legacy)).transpose();
    root.insert("reference".into(), list(read(parts, REFERENCE)?)?);
    root.insert("pointers".into(), list(read(parts, POINTERS)?)?);
    if let Some(guides) = parts.get(RULER_GUIDES) {
        root.insert("rulerGuides".into(), parse(RULER_GUIDES, guides)?);
    }
    if let Some(notes) = parts.get(DOCUMENT_LAYER_NOTES) {
        root.insert("documentLayerNotes".into(), parse(DOCUMENT_LAYER_NOTES, notes)?);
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
                if let Some(code) = take_code(page_id)? {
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
                if let Some(code) = take_code(size.id)? {
                    let code = desegnos_core::SharedPageCode::new(code);
                    let code = match layout_labels.remove(&size.id) {
                        Some(labels) => code.with_private_layer_metadata(labels)?,
                        None => code,
                    };
                    let code = match layout_groups.remove(&size.id) {
                        Some(groups) => code.with_logical_groups(groups)?,
                        None => code,
                    };
                    size.try_replace_file_code(Some(match layout_dormant.remove(&size.id) {
                        Some(layers) => code.with_dormant_layers(layers)?,
                        None => code,
                    }))?;
                } else if !desegnos_core::LEGACY_LAYOUT_FIXTURES {
                    return Err(Error(format!(
                        "The saved layout {} has no document source. Open it in an earlier version of Desegnos.",
                        size.label,
                    )));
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
    fn incomplete_current_layout_code_must_not_look_like_a_blank_valid_document() {
        let mut project = sample_project();
        let layout = &mut project.pages[0].sizes[0];
        let id = layout.id;
        layout.replace_file_code(Some(PageCode {
            html: "<main>Keep exact artwork</main>".into(),
            css: "main{color:teal}".into(),
            js: String::new(),
        }.into()));
        let parts = split_project(&project).unwrap();
        assert_eq!(join_project(&parts).unwrap(), project);
        for lost in [code_html_part(id), code_css_part(id), code_js_part(id)] {
            let mut partial = parts.clone();
            partial.remove(&lost).unwrap();
            let error = join_project(&partial).unwrap_err().to_string();
            assert!(error.contains(&lost), "{error}");
        }
        let mut unindexed = parts.clone();
        unindexed.remove(LAYOUT_DOCUMENTS).unwrap();
        assert_eq!(join_project(&unindexed).unwrap(), project);
        let mut missing = parts;
        for path in [code_html_part(id), code_css_part(id), code_js_part(id)] {
            missing.remove(&path).unwrap();
        }
        let error = join_project(&missing).unwrap_err().to_string();
        assert!(error.contains("missing all its document files") && error.contains(&id.to_string()), "{error}");
    }

    #[test]
    fn layout_wire_keeps_legacy_roots_separate_from_canonical_source_and_private_layer_metadata() {
        let mut project=sample_project();
        let legacy=desegnos_core::empty_element(desegnos_core::ElementKind::Box,
            desegnos_core::Rect{x:3.,y:7.,width:42.,height:23.});
        let old=&mut project.pages[0].sizes[0];
        old.replace_file_code(None);
        old.replace_legacy_elements(vec![legacy].into());

        let mut canonical=old.clone();
        canonical.id=Uuid::new_v4();
        canonical.x=900.;
        canonical.replace_legacy_elements(Default::default());
        let id=Uuid::new_v4();
        let code=desegnos_core::SharedPageCode::new(PageCode {
            html:format!(r#"<main><b data-d="{id}" data-d-name="Public HTML">Label</b></main>"#),
            css:"[data-d-name]+b { color:purple }".into(),
            js:String::new(),
        }).with_private_layer_metadata(BTreeMap::from([(id,desegnos_core::PrivateLayerProperties { label:Some("Private editor label".into()),locked:Some(false), ..Default::default() })])).unwrap();
        canonical.replace_file_code(Some(code));
        project.pages[0].sizes.push(canonical);

        let inline=serde_json::to_value(&project).unwrap();
        let json=&inline["pages"][0]["sizes"];
        assert!(json[0]["elements"].is_array());
        assert!(json[0].get("code").is_none());
        assert!(json[1].get("elements").is_none());
        assert!(json[1]["code"]["privateLayerMetadata"].is_object());
        assert_eq!(serde_json::from_value::<Project>(inline).unwrap(),project);

        let mut parts=split_project(&project).unwrap();
        let name=boundary_part(0,project.pages[0].id);
        let json=&parse(&name,&parts[&name]).unwrap()["sizes"];
        assert!(json[0]["elements"].is_array());
        assert!(json[1].get("elements").is_none());
        assert!(json[1].get("code").is_none());
        assert_eq!(join_project(&parts).unwrap(),project);

        let mut directory=parse(LAYOUT_DOCUMENTS,&parts[LAYOUT_DOCUMENTS]).unwrap();
        directory["privateLayerMetadata"][project.pages[0].sizes[1].id.to_string()]
            [Uuid::new_v4().to_string()]=serde_json::json!({"label":"Missing hook"});
        parts.insert(LAYOUT_DOCUMENTS.into(),canonical_part(&directory).unwrap());
        assert!(join_project(&parts).unwrap_err().0.contains("live document layer"));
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
        project.pages[0].sizes[0].legacy_elements_mut().push(img);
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
