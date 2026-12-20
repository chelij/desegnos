use desegnos_core::{
    Appearance, BoundaryKind, Command, ElementKind, PageCode, PageSize, Project, Rect, Session,
    Viewport, digest, empty_element,
};
use desegnos_storage::ProjectDatabase;
use desegnos_storage::project_db::now_millis;
use desegnos_storage::project_parts::{join_project, split_project};
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("desegnos-{label}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn project() -> Project {
    Project::new(
        "Storage".into(),
        Viewport {
            width: 800,
            height: 600,
        },
        Appearance::Light,
    )
    .unwrap()
}

#[test]
fn ruler_guides_survive_saved_and_recovery_heads_without_changing_artwork() {
    let directory = TempDir::new("ruler-guides");
    let path = directory.path("Guides.desegnos");
    let original = project();
    assert!(!split_project(&original).unwrap().contains_key("ruler-guides"));

    let guides = vec![
        desegnos_core::RulerGuide { id: Uuid::new_v4(), horizontal: true, position: 145.5 },
        desegnos_core::RulerGuide { id: Uuid::new_v4(), horizontal: false, position: -80. },
    ];
    let mut session = Session::new(original.clone()).unwrap();
    session.execute(0, Command::SetRulerGuides { guides: guides.clone() }).unwrap();
    let edited = session.project().clone();
    assert_eq!(edited.pages, original.pages);
    assert_eq!(edited.grid_settings, original.grid_settings);
    session.undo().unwrap();
    assert!(session.project().ruler_guides.is_empty());
    session.redo().unwrap();
    assert_eq!(session.project().ruler_guides, guides);
    assert!(edited.apply(edited.revision, Command::SetRulerGuides {
        guides: vec![guides[0], guides[0]],
    }).is_err());
    assert!(edited.apply(edited.revision, Command::SetRulerGuides {
        guides: vec![desegnos_core::RulerGuide { position: f64::INFINITY, ..guides[0] }],
    }).is_err());

    let db = ProjectDatabase::create(&path, &original, 0).unwrap();
    db.autosave(&edited, 10).unwrap();
    assert_eq!(db.autosave_work().unwrap().unwrap().project.ruler_guides, guides);
    assert!(db.load().unwrap().project.ruler_guides.is_empty(), "Autosave must not replace the saved head");
    db.save(&edited, &[], Some("Changed ruler guides"), 20).unwrap();
    drop(db);
    let reopened = ProjectDatabase::open(&path).unwrap();
    assert_eq!(reopened.load().unwrap().project.ruler_guides, guides);
    let cleared = edited.apply(edited.revision, Command::SetRulerGuides { guides: vec![] }).unwrap();
    reopened.save(&cleared, &[], Some("Cleared ruler guides"), 30).unwrap();
    drop(reopened);
    assert!(ProjectDatabase::open(&path).unwrap().load().unwrap().project.ruler_guides.is_empty());
}

#[test]
fn opening_v14_layouts_is_byte_exact_and_save_appends_a_v15_head() {
    let temporary = TempDir::new("layout-migration");
    let path = temporary.path("Legacy.desegnos");
    let bytes = include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite");
    fs::write(&path, bytes).unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/layout-v14-migration.json"
    ))
    .unwrap();
    let source = &fixture["project"]["pages"][0];
    let source_page: Uuid = serde_json::from_value(source["id"].clone()).unwrap();
    let source_code: PageCode = serde_json::from_value(source["code"].clone()).unwrap();
    let db = ProjectDatabase::open(&path).unwrap();
    let loaded = db.load().unwrap();
    assert_eq!(loaded.source_schema, 14);
    assert_eq!(loaded.project.schema_version, 15);
    assert_eq!(loaded.project, db.load().unwrap().project);
    assert_eq!(&fs::read(&path).unwrap(), bytes);
    let observer = rusqlite::Connection::open(&path).unwrap();
    let old_manifest = || {
        observer
            .query_row(
                "SELECT manifest FROM versions WHERE id = ?1",
                [loaded.version],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .unwrap()
    };
    let raw_v14_manifest = old_manifest();
    assert_eq!(
        loaded.source_manifest.as_deref(),
        Some(digest(&raw_v14_manifest).as_str())
    );
    assert!(db.autosave(&loaded.project, loaded.created_at + 1).is_err());
    assert_eq!(&fs::read(&path).unwrap(), bytes);
    let base = &loaded.project.pages[0].sizes[0];
    assert!(base.code.is_some());
    assert_eq!(base.code.as_deref(), Some(&source_code));
    let parts = split_project(&loaded.project).unwrap();
    let html_part = desegnos_storage::project_parts::code_html_part(base.id);
    assert_eq!(
        parts[&html_part],
        desegnos_storage::project_parts::PartData::Code(
            base.code.as_ref().unwrap().html.as_bytes().to_vec()
        )
    );
    assert!(!parts.contains_key(&desegnos_storage::project_parts::code_html_part(source_page)));
    assert_eq!(join_project(&parts).unwrap(), loaded.project);

    let saved = db
        .save(
            &loaded.project,
            &[],
            Some("Save layout upgrade"),
            loaded.created_at + 1,
        )
        .unwrap();
    assert_ne!(
        saved.id, loaded.version,
        "The first save must not amend v14."
    );
    assert_eq!(saved.parent, Some(loaded.version));
    assert_eq!(old_manifest(), raw_v14_manifest);
    assert_eq!(db.load().unwrap().source_schema, 15);
    assert_eq!(db.version_project(loaded.version).unwrap(), loaded.project);
    assert_eq!(db.load().unwrap().project, loaded.project);
}

#[test]
fn phase2_v15_database_loads_without_rewriting_its_history() {
    use desegnos_storage::project_parts::{boundary_part, code_css_part, code_html_part};
    use std::collections::BTreeMap;

    let temporary = TempDir::new("layout-phase2-compat");
    let path = temporary.path("Phase2.desegnos");
    let original = include_bytes!("../../../tests/fixtures/layout-phase2-v15.sqlite");
    fs::write(&path, original).unwrap();

    let db = ProjectDatabase::open(&path).unwrap();
    let loaded = db.load().unwrap();
    assert_eq!(loaded.source_schema, 15);
    assert!(loaded.source_manifest.is_none());
    assert_eq!(db.history().unwrap().versions.len(), 6);
    for version in db.history().unwrap().versions {
        let historical = db.version_project(version.id).unwrap();
        assert_eq!(historical.schema_version, 15);
        assert!(
            historical.pages[0]
                .sizes
                .iter()
                .all(|size| size.elements.len() == 1 && size.code.is_some())
        );
    }

    let sql = rusqlite::Connection::open(&path).unwrap();
    let raw: Vec<u8> = sql
        .query_row(
            "SELECT manifest FROM versions WHERE id = ?1",
            [loaded.version],
            |row| row.get(0),
        )
        .unwrap();
    let parts: BTreeMap<String, String> = serde_json::from_slice(&raw).unwrap();
    let blob = |name: &str| {
        sql.query_row(
            "SELECT bytes FROM blobs WHERE hash = ?1",
            [&parts[name]],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .unwrap()
    };
    let page = &loaded.project.pages[0];
    let page_part = boundary_part(0, page.id);
    let old_page: serde_json::Value = serde_json::from_slice(&blob(&page_part)).unwrap();
    assert_eq!(old_page["elements"], serde_json::json!([]));
    assert_eq!(
        old_page["sizes"][0]["elements"][0]["overrides"],
        serde_json::json!({})
    );
    for size in &page.sizes {
        let code = size.code.as_ref().unwrap();
        assert_eq!(blob(&code_html_part(size.id)), code.html.as_bytes());
        assert_eq!(blob(&code_css_part(size.id)), code.css.as_bytes());
    }
    assert_eq!(&fs::read(&path).unwrap(), original);
    let mut edited = loaded.project.clone();
    edited.name.push_str(" edited");
    edited.revision += 1;
    let saved = db
        .save(&edited, &[], None, loaded.created_at + 86_400_000)
        .unwrap();
    assert_eq!(saved.parent, Some(loaded.version));
    let read_manifest = |version| {
        sql.query_row(
            "SELECT manifest FROM versions WHERE id = ?1",
            [version],
            |row| row.get::<_, Vec<u8>>(0),
        )
        .unwrap()
    };
    assert_eq!(read_manifest(loaded.version), raw);
    let new_parts: BTreeMap<String, String> =
        serde_json::from_slice(&read_manifest(saved.id)).unwrap();
    let new_page_bytes: Vec<u8> = sql
        .query_row(
            "SELECT bytes FROM blobs WHERE hash = ?1",
            [&new_parts[&page_part]],
            |row| row.get(0),
        )
        .unwrap();
    let new_page: serde_json::Value = serde_json::from_slice(&new_page_bytes).unwrap();
    assert!(new_page.get("elements").is_none());
    assert!(
        new_page["sizes"][0]["elements"][0]
            .get("overrides")
            .is_none()
    );
    assert_eq!(db.load().unwrap().project, edited);
}

#[test]
fn v15_legacy_markers_must_be_neutral_even_with_escaped_keys() {
    use desegnos_storage::project_parts::{PartData, boundary_part};

    let mut project = project();
    let page = &mut project.pages[0];
    page.sizes[0].elements.push(empty_element(
        ElementKind::Box,
        Rect {
            x: 0.,
            y: 0.,
            width: 5.,
            height: 5.,
        },
    ));
    let name = boundary_part(0, page.id);
    let mut parts = split_project(&project).unwrap();
    let raw: serde_json::Value = serde_json::from_slice(parts[&name].json().unwrap()).unwrap();

    for field in ["elements", "code", "overrides"] {
        let mut bad = raw.clone();
        match field {
            "elements" => bad["elements"] = serde_json::json!([{}]),
            "code" => bad["code"] = serde_json::json!({"html": "<p>Old</p>"}),
            "overrides" => {
                bad["sizes"][0]["elements"][0]["overrides"] = serde_json::json!({"bad": {}});
            }
            _ => unreachable!(),
        }
        let bytes = serde_json::to_string(&bad)
            .unwrap()
            .replace(r#""overrides""#, r#""ov\u0065rrides""#);
        parts.insert(name.clone(), PartData::Json(bytes.into_bytes()));
        assert!(
            join_project(&parts)
                .unwrap_err()
                .to_string()
                .contains(field),
            "{field} must not be discarded silently"
        );
    }
}

#[test]
fn warm_autosave_tracks_the_edited_layout_root_and_exact_code() {
    let temporary = TempDir::new("layout-autosave");
    let path = temporary.path("Source.desegnos");
    fs::write(
        &path,
        include_bytes!("../../../tests/fixtures/layout-v14-migration.sqlite"),
    )
    .unwrap();
    let migrated = ProjectDatabase::open(&path)
        .unwrap()
        .load()
        .unwrap()
        .project;
    let db = ProjectDatabase::create(&temporary.path("Working.desegnos"), &migrated, 1).unwrap();
    let mut changed = migrated.clone();
    changed.revision += 1;
    changed.pages[0].sizes[1].elements[0].rect.x += 1.;
    db.autosave(&changed, 2).unwrap();
    let mut changed_again = changed.clone();
    changed_again.revision += 1;
    changed_again.pages[0].sizes[1].elements[0].rect.x += 1.;
    changed_again.pages[0].sizes[1]
        .code
        .as_mut()
        .unwrap()
        .css
        .push_str("\r\n/* 你好 */  \r\n");
    // This script is also the byte representation of the empty identity part.
    changed_again.pages[0].sizes[1].code.as_mut().unwrap().js = "null".into();
    db.autosave(&changed_again, 3).unwrap();
    let recovered = db.autosave_work().unwrap().unwrap().project;
    assert_eq!(recovered, changed_again);
    assert_eq!(recovered.pages[0].sizes[0], migrated.pages[0].sizes[0]);
    assert_eq!(recovered.pages[0].sizes[2], migrated.pages[0].sizes[2]);
    assert_eq!(db.load().unwrap().project, migrated);
}

fn apply(project: &Project, command: Command) -> Project {
    project.apply(project.revision, command).unwrap()
}

fn project_with_element() -> Project {
    let project = project();
    let page = project.home_page_id;
    let mut element = empty_element(
        ElementKind::Text,
        Rect {
            x: 20.0,
            y: 30.0,
            width: 200.0,
            height: 40.0,
        },
    );
    element.text = "Saved text".into();
    apply(
        &project,
        Command::InsertElements {
            page_id: page,
            parent_id: None,
            index: 0,
            elements: vec![element],
            picture_data_uri: None,
            size_id: None,
        },
    )
}

#[test]
fn saved_linked_picture_reopens_without_pruning_its_shared_image_bytes() {
    let directory = TempDir::new("linked-picture");
    let path = directory.path("linked.desegnos");
    let mut project = project();
    let (picture, uri) = Project::prepare_picture(
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", 100,
    ).unwrap();
    let mut master = empty_element(
        ElementKind::Image,
        Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        },
    );
    master.image = Some(picture);
    let definition_id = Uuid::new_v4();
    project.linked.insert(
        definition_id,
        desegnos_core::LinkedDefinition {
            id: definition_id,
            name: "Shared logo".into(),
            master,
        },
    );
    let mut copy = empty_element(
        ElementKind::Image,
        Rect {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 100.0,
        },
    );
    copy.link = Some(definition_id);
    project.pages[0].sizes[0].elements.push(copy);
    project.pictures.insert(
        picture,
        desegnos_core::PictureData::from_data_uri(&uri).unwrap(),
    );
    project.validate().unwrap();
    let database = ProjectDatabase::create(&path, &project, now_millis()).unwrap();
    drop(database);
    let loaded = desegnos_storage::load_project(&path).unwrap();
    let session = Session::new(loaded).unwrap();
    assert_eq!(
        session.project().picture_bytes(picture),
        project.picture_bytes(picture)
    );
    assert_eq!(session.project().linked, project.linked);
}

#[test]
fn generated_attachment_picture_survives_acceptance_save_reopen_and_export() {
    use desegnos_core::{
        AttachmentKind, GenerationCandidate, PendingRequest, RequestAttachment, RequestTarget,
    };
    use serde_json::{Value, json};
    let directory = TempDir::new("generated-attachment");
    let path = directory.path("picture.desegnos");
    let uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let mut project = project_with_element();
    project.pages[0].sizes[0].elements[0].kind = ElementKind::Box;
    let page = project.pages[0].id;
    let element = project.pages[0].sizes[0].elements[0].id;
    let request_id = Uuid::new_v4();
    project.requests.push(PendingRequest {
        boundary_retry_order: Vec::new(),
        id: request_id,
        text: "Use my attached picture".into(),
        attachments: vec![RequestAttachment {
            id: "attached1".into(),
            name: "my-picture.png".into(),
            kind: AttachmentKind::Image,
            data_uri: Some(uri.into()),
            text: None,
            url: None,
        }],
        targets: vec![RequestTarget::Element {
            page,
            size: None,
            id: element,
        }],
        area: None,
        requested_at: "2026-10-31T00:00:00Z".into(),
    });
    let snapshot = project.prepare_requirements().unwrap();
    let packet = snapshot
        .markdown
        .split("```json\n")
        .skip(1)
        .filter_map(|block| serde_json::from_str::<Value>(block.split("\n```").next()?).ok())
        .find(|block| block.get("requests").is_some())
        .unwrap();
    let picture_id: Uuid =
        serde_json::from_value(packet["requests"][0]["attachments"][0]["pictureId"].clone())
            .unwrap();
    assert!(
        !snapshot.markdown.contains(uri),
        "original image bytes stay local"
    );
    assert!(
        project.pictures.is_empty(),
        "preparation does not edit the live project"
    );
    let reply = json!({
        "jobId": snapshot.job_id, "requirementsSha256": snapshot.sha256, "summary": "Placed the attachment",
        "requests": [{"requestId": request_id, "elementId": element, "status": "implemented", "explanation": "Used the original picture",
            "operations": [{"kind":"replaceChildren", "children":[{
                "kind":"image", "rect":{"x":0,"y":0,"width":20,"height":20}, "image":picture_id
            }]}]}],
        "images":[], "pointerClassifications":[], "decisionProposals":[], "criticism":[]
    });
    let mut unknown = reply.clone();
    unknown["requests"][0]["operations"][0]["children"][0]["image"] = json!(Uuid::new_v4());
    assert!(
        GenerationCandidate::from_json(&unknown.to_string())
            .unwrap()
            .validate(&snapshot, &project)
            .is_err()
    );
    let reply = GenerationCandidate::from_json(&reply.to_string()).unwrap();
    reply.validate(&snapshot, &project).unwrap();
    assert!(project.pictures.is_empty(), "validation is read-only");
    let mut session = Session::new(project.clone()).unwrap();
    session
        .apply_generation(&snapshot, &reply, &[], &Default::default())
        .unwrap();
    let applied = session.project().clone();
    assert_eq!(applied.pictures[&picture_id].data_uri().as_ref(), uri);
    assert_eq!(
        applied.pages[0].sizes[0].elements[0].children[0].image,
        Some(picture_id)
    );
    assert!(applied.requests.is_empty());
    session.undo().unwrap();
    assert_eq!(session.project().pictures, project.pictures);
    assert_eq!(session.project().requests, project.requests);
    drop(ProjectDatabase::create(&path, &applied, now_millis()).unwrap());
    let reopened = desegnos_storage::load_project(&path).unwrap();
    assert_eq!(reopened.pictures[&picture_id].data_uri().as_ref(), uri);
    let bytes = reopened.picture_bytes(picture_id).unwrap().1;
    let bundle = desegnos_core::direct_export_bundle(&reopened, &[]).unwrap();
    assert!(
        bundle.files.values().any(|file| file == &bytes),
        "export includes the original attachment"
    );
}

#[test]
fn screen_project_keeps_sizes_content_history_and_web_export() {
    let directory = TempDir::new("legacy-screen");
    let path = directory.path("legacy.desegnos");
    let mut old = project_with_element();
    old.template = desegnos_core::CanvasTemplate::AppScreen;
    old.pages[0].name = "Screen 1".into();
    old.pages[0].output = desegnos_core::OutputType::Webpage;
    old.pages[0].sizes[0].kind = BoundaryKind::Screen;
    old.pages[0].sizes[0].width = 390;
    old.pages[0].sizes[0].height = 844;
    let json = serde_json::to_string(&old).unwrap();
    assert!(json.contains("\"output\":\"webpage\""));
    assert!(json.contains("\"kind\":\"screen\""));
    let old: Project = serde_json::from_str(&json).unwrap();
    let expected_parts = split_project(&old).unwrap();
    let database = ProjectDatabase::create(&path, &old, now_millis() - 60_000).unwrap();
    let original_version = database.load().unwrap().version;
    drop(database);

    let database = ProjectDatabase::open(&path).unwrap();
    let loaded = database.load().unwrap().project;
    assert_eq!(loaded, old);
    assert_eq!(split_project(&loaded).unwrap(), expected_parts);
    let legacy_export = desegnos_core::direct_export_bundle(&loaded, &[]).unwrap();
    assert!(legacy_export.files.contains_key("index.html"));
    let mut page = loaded.clone();
    page.pages[0].output = desegnos_core::OutputType::Webpage;
    let page_export = desegnos_core::direct_export_bundle(&page, &[]).unwrap();
    assert_eq!(legacy_export.files, page_export.files);
    assert!(
        page_export
            .files
            .values()
            .any(|bytes| String::from_utf8_lossy(bytes).contains("overflow:auto"))
    );

    let mut edited = loaded.clone();
    edited.pages[0].sizes[0].elements[0].text = "Edited in the unified Page editor".into();
    database
        .save(
            &edited,
            &[],
            Some("Edit page"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();
    drop(database);
    let database = ProjectDatabase::open(&path).unwrap();
    assert_eq!(database.load().unwrap().project, edited);
    assert_eq!(
        database
            .restore(original_version, desegnos_storage::project_db::now_millis())
            .unwrap(),
        old
    );
}

#[test]
fn a_blank_untitled_canvas_saves_and_its_first_boundary_becomes_home() {
    let blank = Project::blank("Untitled project".into(), Appearance::Light).unwrap();
    assert!(blank.pages.is_empty());
    let parts = split_project(&blank).unwrap();
    assert_eq!(join_project(&parts).unwrap(), blank);

    let directory = TempDir::new("blank");
    let path = directory.path("blank.desegnos");
    {
        let database = ProjectDatabase::create(&path, &blank, now_millis()).unwrap();
        drop(database);
    }
    let loaded = ProjectDatabase::open(&path).unwrap().load().unwrap();
    assert_eq!(loaded.project, blank, "an empty canvas keeps its file");

    let first = apply(
        &blank,
        Command::AddCanvasPage {
            name: "Home".into(),
            path: "/".into(),
            size: PageSize {
                id: Uuid::new_v4(),
                label: "Desktop".into(),
                width: 1440,
                height: 900,
                kind: BoundaryKind::Page,
                x: 0.0,
                y: 0.0,
                elements: Default::default(),
                code: None,
            },
            moves: vec![],
            reference: vec![],
        },
    );
    assert_eq!(first.home_page_id, first.pages[0].id);
    assert_eq!(first.pages[0].path, "/");
    let parts = split_project(&first).unwrap();
    assert_eq!(join_project(&parts).unwrap(), first);
}

#[test]
fn split_and_join_round_trip_and_unchanged_parts_keep_their_hash() {
    let project = project_with_element();
    let parts = split_project(&project).unwrap();
    assert!(parts.contains_key("settings"));
    assert!(parts.contains_key("reference"));
    assert!(parts.contains_key("pointers"));
    assert!(parts.contains_key("brief"));
    assert!(parts.contains_key("identity"));
    assert!(parts.contains_key("dossier"));
    assert!(
        parts.keys().any(|name| name.starts_with("boundary/")),
        "a boundary part is written"
    );
    let joined = join_project(&parts).unwrap();
    assert_eq!(joined, project);

    let again = split_project(&joined).unwrap();
    assert_eq!(parts, again, "equal content hashes equally");

    let mut renamed = project.clone();
    renamed.name = "Renamed".into();
    let renamed_parts = split_project(&renamed).unwrap();
    let boundary = parts
        .keys()
        .find(|name| name.starts_with("boundary/"))
        .unwrap();
    assert_eq!(
        digest(parts[boundary].json().unwrap()),
        digest(renamed_parts[boundary].json().unwrap())
    );
    assert_ne!(
        digest(parts["settings"].json().unwrap()),
        digest(renamed_parts["settings"].json().unwrap())
    );

    let mut edited = project.clone();
    edited.pages[0].sizes[0].elements[0].text = "Edited text".into();
    let edited_parts = split_project(&edited).unwrap();
    assert_ne!(
        digest(parts[boundary].json().unwrap()),
        digest(edited_parts[boundary].json().unwrap())
    );
    assert_eq!(
        digest(parts["settings"].json().unwrap()),
        digest(edited_parts["settings"].json().unwrap())
    );
}

fn create_database(directory: &TempDir, project: &Project) -> ProjectDatabase {
    ProjectDatabase::create(
        &directory.path("project.desegnos"),
        project,
        now_millis() - 60_000,
    )
    .unwrap()
}

#[test]
fn save_amends_recent_versions_and_restore_creates_a_new_one() {
    let directory = TempDir::new("save");
    let project = project_with_element();
    let database = create_database(&directory, &project);
    let created = database.load().unwrap();
    assert_eq!(created.project, project);
    assert_eq!(created.branch, desegnos_storage::project_db::DEFAULT_BRANCH);
    assert_eq!(database.history().unwrap().versions.len(), 1);

    let mut one = project.clone();
    one.name = "One".into();
    let saved_one = database
        .save(
            &one,
            &[],
            Some("First save"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();
    assert_ne!(saved_one.id, created.version);
    assert_eq!(database.load().unwrap().project.name, "One");

    let mut two = project.clone();
    two.name = "Two".into();
    let saved_two = database
        .save(
            &two,
            &[],
            Some("Second save"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();
    assert_eq!(
        saved_two.id, saved_one.id,
        "a save seconds later amends the previous version"
    );
    assert!(saved_two.label.contains("First save"));
    assert!(saved_two.label.contains("Second save"));
    let history = database.history().unwrap();
    assert_eq!(history.versions.len(), 2);
    assert_eq!(history.versions[0].id, saved_one.id);
    assert!(history.versions[0].head);

    let restored = database
        .restore(created.version, desegnos_storage::project_db::now_millis())
        .unwrap();
    assert_eq!(restored.name, "Storage");
    let after = database.load().unwrap();
    assert_eq!(after.project.name, "Storage");
    let history = database.history().unwrap();
    assert_eq!(history.versions.len(), 3);
    assert_eq!(history.versions[0].label, "Restored a version");
    assert_eq!(history.versions[0].parent, Some(saved_one.id));
}

#[test]
fn restore_keeps_the_branch_export_record_on_the_new_head() {
    let directory = TempDir::new("restore-export-record");
    let original = project_with_element();
    let database = create_database(&directory, &original);
    let created = database.load().unwrap();
    let mut later = original.clone();
    later.name = "Later".into();
    database
        .save(&later, &[], Some("Later"), now_millis())
        .unwrap();
    let record = desegnos_core::ExportRecord {
        id: Uuid::new_v4(),
        project_id: original.id,
        version: database.head_version().unwrap(),
        destination: directory.path("site").to_string_lossy().into_owned(),
        exported_at: "2026-01-01T00:00:00Z".into(),
        pages: vec![],
        pointers: Default::default(),
        behaviours: Default::default(),
    };
    database.record_export(&record).unwrap();
    database.restore(created.version, now_millis()).unwrap();

    drop(database);
    let reopened = ProjectDatabase::open(&directory.path("project.desegnos")).unwrap();
    assert_eq!(
        reopened.load().unwrap().project.last_export.as_ref(),
        Some(&record),
        "the restored head keeps the branch's latest export on reopen"
    );
}

#[test]
fn restoring_a_version_is_one_undo_step_in_the_session() {
    let project = project_with_element();
    let mut renamed = project.clone();
    renamed.name = "Later".into();
    let mut session = Session::new(renamed).unwrap();
    let before = session.history().position;
    session.restore(project.clone()).unwrap();
    assert_eq!(session.history().position, before + 1);
    assert_eq!(session.project().name, "Storage");
    session.undo().unwrap();
    assert_eq!(session.project().name, "Later");
    session.redo().unwrap();
    assert_eq!(session.project().name, "Storage");
}

#[test]
fn export_metadata_reopens_without_changing_history_or_revision() {
    let directory = TempDir::new("export-record");
    let original = project_with_element();
    let database = create_database(&directory, &original);
    let before = database.load().unwrap();
    let head = database.head_version().unwrap();
    let record = desegnos_core::ExportRecord {
        id: Uuid::new_v4(),
        project_id: original.id,
        version: head,
        destination: directory.path("site").to_string_lossy().into_owned(),
        exported_at: "2026-01-01T00:00:00Z".into(),
        pages: vec![],
        pointers: Default::default(),
        behaviours: Default::default(),
    };
    database.record_export(&record).unwrap();
    assert_eq!(database.head_version().unwrap(), head);
    assert_eq!(database.history().unwrap().versions.len(), 1);

    let reopened = database.load().unwrap();
    assert_eq!(reopened.version, before.version);
    assert_eq!(reopened.project.revision, before.project.revision);
    assert_eq!(reopened.project.last_export.as_ref(), Some(&record));
    let mut expected = before.project.clone();
    expected.last_export = Some(record.clone());
    assert_eq!(reopened.project, expected);

    database.create_branch("Export branch").unwrap();
    assert_eq!(
        database.load().unwrap().project.last_export.as_ref(),
        Some(&record),
        "a new alternative carries the branch's export metadata"
    );
    database.rename_branch("Export branch", "Renamed").unwrap();
    assert_eq!(
        database.load().unwrap().project.last_export.as_ref(),
        Some(&record),
        "renaming an alternative keeps its export metadata"
    );

    let mut saved = database.load().unwrap().project;
    saved.last_export = None;
    database
        .save(&saved, &[], Some("Save newer metadata"), now_millis())
        .unwrap();
    assert_eq!(
        database.load().unwrap().project.last_export,
        None,
        "an explicit save supersedes the branch's export overlay"
    );

    drop(database);
    let reopened = ProjectDatabase::open(&directory.path("project.desegnos")).unwrap();
    assert_eq!(reopened.load().unwrap().project.last_export, None);
}

#[test]
fn alternatives_keep_independent_heads() {
    let directory = TempDir::new("branches");
    let database = create_database(&directory, &project());
    let mut dark = database.load().unwrap().project;
    dark.name = "Dark".into();
    database
        .save(
            &dark,
            &[],
            Some("Main dark"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();

    let branch = database.create_branch("Dark version").unwrap();
    assert_eq!(branch, "Dark version");
    assert_eq!(database.branch().unwrap(), "Dark version");
    let mut darker = database.load().unwrap().project;
    darker.name = "Darker".into();
    database
        .save(
            &darker,
            &[],
            Some("Darker"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();

    let main = database
        .switch_branch(desegnos_storage::project_db::DEFAULT_BRANCH)
        .unwrap();
    assert_eq!(main.project.name, "Dark");
    assert_eq!(main.branch, desegnos_storage::project_db::DEFAULT_BRANCH);
    let alternative = database.switch_branch("Dark version").unwrap();
    assert_eq!(alternative.project.name, "Darker");
    let history = database.history().unwrap();
    assert_eq!(history.branch, "Dark version");
    assert!(
        history
            .branches
            .iter()
            .any(|item| item.name == "Dark version" && item.current)
    );
    assert!(
        history
            .branches
            .iter()
            .any(|item| item.name == "Main" && item.primary)
    );

    assert!(
        database.delete_branch("Main").is_err(),
        "the main branch stays"
    );
    assert!(
        database.delete_branch("Dark version").is_err(),
        "the current branch stays"
    );
    database.switch_branch("Main").unwrap();
    database.delete_branch("Dark version").unwrap();
    assert!(
        database.switch_branch("Dark version").is_err(),
        "a deleted alternative is gone"
    );
}

#[test]
fn autosave_is_detected_as_recovery_and_cleared_by_save() {
    let directory = TempDir::new("autosave");
    let project = project_with_element();
    let database = create_database(&directory, &project);
    assert!(database.autosave_work().unwrap().is_none());

    let mut changed = project.clone();
    changed.name = "Unsaved".into();
    database.autosave(&changed, now_millis()).unwrap();
    let recovery = database.autosave_work().unwrap().expect("unsaved work");
    assert_eq!(recovery.project.name, "Unsaved");
    assert_eq!(database.load().unwrap().project.name, "Storage");

    database
        .save(
            &changed,
            &[],
            Some("Saved after recovery"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();
    assert!(database.autosave_work().unwrap().is_none());
    assert_eq!(database.load().unwrap().project.name, "Unsaved");
}

#[test]
fn recovery_keeps_an_autosaved_export_record_with_the_same_id() {
    let directory = TempDir::new("recovery-export-record");
    let project = project_with_element();
    let database = create_database(&directory, &project);
    let head = database.head_version().unwrap();
    let original = desegnos_core::ExportRecord {
        id: Uuid::new_v4(),
        project_id: project.id,
        version: head,
        destination: directory.path("site").to_string_lossy().into_owned(),
        exported_at: "2026-01-01T00:00:00Z".into(),
        pages: vec![],
        pointers: Default::default(),
        behaviours: Default::default(),
    };
    database.record_export(&original).unwrap();

    let mut snapshot = project.clone();
    snapshot.name = "Recovered".into();
    let mut updated = original.clone();
    updated.destination = directory.path("later-site").to_string_lossy().into_owned();
    updated.exported_at = "2026-01-02T00:00:00Z".into();
    snapshot.last_export = Some(updated.clone());
    database.autosave(&snapshot, now_millis()).unwrap();

    let recovery = database.autosave_work().unwrap().expect("unsaved work");
    assert_eq!(
        recovery.project, snapshot,
        "recovery keeps later edits to the autosaved export record"
    );
    assert_eq!(recovery.project.last_export.as_ref(), Some(&updated));
}

#[test]
fn a_copy_has_one_version_and_no_history() {
    let directory = TempDir::new("copy");
    let project = project_with_element();
    let source = create_database(&directory, &project);
    let mut changed = project.clone();
    changed.name = "Copy source".into();
    source
        .save(
            &changed,
            &[],
            Some("Before copy"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();

    let copy_path = directory.path("copy.desegnos");
    let copy =
        ProjectDatabase::create(&copy_path, &source.load().unwrap().project, now_millis()).unwrap();
    let history = copy.history().unwrap();
    assert_eq!(history.versions.len(), 1);
    assert_eq!(history.versions[0].label, "Created the project");
    assert_eq!(copy.load().unwrap().project.name, "Copy source");
}

#[test]
fn a_second_writer_is_refused_while_the_file_is_open() {
    let directory = TempDir::new("lock");
    let path = directory.path("project.desegnos");
    let _first = ProjectDatabase::create(&path, &project(), now_millis()).unwrap();
    let error = match ProjectDatabase::open(&path) {
        Ok(_) => panic!("a second writer was allowed"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("already open"),
        "unexpected error: {error}"
    );
}

#[test]
fn an_open_saved_project_leaves_only_its_file_in_the_folder() {
    let directory = TempDir::new("one-file");
    let path = directory.path("Bakery site.desegnos");
    let project = project_with_element();
    let database = ProjectDatabase::create(&path, &project, now_millis()).unwrap();
    database
        .save(
            &project,
            &[],
            Some("Saved"),
            desegnos_storage::project_db::now_millis(),
        )
        .unwrap();

    let visible: Vec<String> = fs::read_dir(&directory.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(visible, vec!["Bakery site.desegnos"]);
}

#[test]
fn autosave_reads_without_the_writing_lock() {
    let directory = TempDir::new("recovery");
    let path = directory.path("project.desegnos");
    let project = project_with_element();
    let database = ProjectDatabase::create(&path, &project, now_millis()).unwrap();
    let mut changed = project.clone();
    changed.name = "Crash recovery".into();
    database.autosave(&changed, now_millis()).unwrap();
    drop(database);
    let recovered = desegnos_storage::read_autosave(&path).unwrap().unwrap();
    assert_eq!(recovered.project.name, "Crash recovery");
    assert_eq!(
        desegnos_storage::load_project(&path).unwrap().name,
        "Storage"
    );
}

#[test]
fn legacy_project_auto_migrates_with_backup_and_round_trips_exact_code_bytes() {
    let directory = TempDir::new("code-migration");
    let path = directory.path("legacy.desegnos");
    let legacy = project_with_element();
    assert!(legacy.pages[0].sizes[0].code.is_none());
    let db = ProjectDatabase::create(&path, &legacy, now_millis()).unwrap();
    drop(db);

    let t0 = now_millis() + 10_000;
    let (db, migrated, backup) = ProjectDatabase::open_and_migrate(&path, t0).unwrap();
    let backup = backup.expect("legacy project should write a backup file before migrating");
    assert!(backup.exists(), "backup file must exist on disk");
    assert!(
        desegnos_storage::load_project(&backup).unwrap().pages[0].sizes[0]
            .code
            .is_none(),
        "backup preserves original unmigrated project"
    );
    let page_id = migrated.home_page_id;
    let initial_code = migrated.page(page_id).unwrap().sizes[0]
        .code
        .clone()
        .unwrap();
    assert!(!initial_code.html.is_empty());
    assert!(!initial_code.css.is_empty());

    // Re-opening after migration is a no-op with no second backup.
    drop(db);
    let (db, reopened, second_backup) =
        ProjectDatabase::open_and_migrate(&path, t0 + 1_000).unwrap();
    assert!(second_backup.is_none());
    assert_eq!(
        reopened.page(page_id).unwrap().sizes[0].code,
        Some(initial_code.clone())
    );

    // Edit CSS with custom @keyframes + JS, verify autosave, crash recovery, save, and history.
    let mut edited = reopened.clone();
    let custom_css = format!(
        "{}\n@keyframes bounce {{\n  0%, 100% {{ transform: translateY(0); }}\n  50% {{ transform: translateY(-6px); }}\n}}\n",
        initial_code.css
    );
    let custom_js = "console.log('live site');\n".to_owned();
    let mut decls = std::collections::BTreeMap::new();
    decls.insert("animation".into(), Some("bounce 1.2s infinite".into()));
    let patched_css = desegnos_core::patch_managed_css(&custom_css, "arrow", None, &decls);
    let updated_code = desegnos_core::PageCode {
        html: initial_code.html.clone(),
        css: patched_css.clone(),
        js: custom_js.clone(),
    };
    edited.pages[0].sizes[0].code = Some(updated_code.clone().into());
    edited.revision += 1;

    db.autosave(&edited, t0 + 2_000).unwrap();
    let recovered = db.autosave_work().unwrap().expect("autosave recovery");
    assert_eq!(
        recovered.project.page(page_id).unwrap().sizes[0]
            .code
            .as_deref(),
        Some(&updated_code),
        "autosave recovery preserves exact HTML/CSS/JS bytes"
    );

    db.save(
        &edited,
        &[],
        Some("Added bounce animation"),
        t0 + 600_000,
    )
    .unwrap();
    let reloaded = db.load().unwrap().project;
    assert_eq!(
        reloaded.page(page_id).unwrap().sizes[0].code.as_deref(),
        Some(&updated_code),
        "saved version preserves exact HTML/CSS/JS bytes"
    );
    let history = db.history().unwrap();
    assert!(history
        .versions
        .iter()
        .any(|v| v.label == "Migrated to HTML/CSS/JS"));
    assert!(history
        .versions
        .iter()
        .any(|v| v.label == "Added bounce animation"));
}
