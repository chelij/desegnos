use desegnos_core::{
    Appearance, BoundaryKind, Command, Element, ElementKind, ExportRecord, ExportReply,
    ExportedPage, ExportedPointer, InputType, OutputType, PageSize, Pointer, PointerSource,
    PointerTarget, Project, Rect, ReferenceKind, Session, Viewport, WebCapture, WebNode, WebScript,
    WebStyles, direct_export_bundle, empty_element, import_website, parse_comment_reply,
    parse_export_reply, plan_export, preview_page_ids, validate_export_reply,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn project() -> Project {
    Project::new(
        "Export".into(),
        Viewport {
            width: 800,
            height: 600,
        },
        Appearance::Light,
    )
    .unwrap()
}

fn apply(project: &Project, command: Command) -> Project {
    project.apply(project.revision, command).unwrap()
}

fn element(id: Uuid, kind: ElementKind, rect: Rect) -> Element {
    let mut element = empty_element(kind, rect);
    element.id = id;
    element
}


fn webpage_project() -> (Project, Uuid) {
    let project = project();
    let page = project.home_page_id;
    let element_id = Uuid::new_v4();
    let project = apply(
        &project,
        Command::InsertElements {
            page_id: page,
            parent_id: None,
            index: 0,
            elements: vec![element(
                element_id,
                ElementKind::Text,
                rect(0.0, 0.0, 200.0, 40.0),
            )],
            picture_data_uri: None,
            size_id: None,
        },
    );
    let pointer_id = Uuid::new_v4();
    let project = apply(
        &project,
        Command::AddPointer {
            pointer: Pointer {
                id: pointer_id,
                kind: desegnos_core::PointerKind::Change,
                from: PointerSource::Element {
                    page_id: page,
                    element_id,
                    size_id: None,
                },
                to: PointerTarget::Boundary {
                    page_id: page,
                    size_id: None,
                },
                comment: "Opens this boundary".into(),
                wiring: None,
                play: None,
                play_comment: String::new(),
            },
        },
    );
    (project, pointer_id)
}

fn reply(plan: &desegnos_core::ExportPlan, implemented_pointer: Uuid) -> ExportReply {
    ExportReply {
        job_id: plan.job_id,
        requirements_sha256: plan.sha256.clone(),
        summary: "Built the page".into(),
        pages: Vec::new(),
        shared: desegnos_core::ExportReplyShared {
            css: String::new(),
            js: format!(
                "/* desegnos-pointer:{implemented_pointer} */\nconsole.log('ready');\n/* /desegnos-pointer:{implemented_pointer} */"
            ),
        },
        pointers: plan
            .pointers
            .iter()
            .map(|pointer| desegnos_core::ExportReplyPointer {
                pointer_id: pointer.id,
                implemented: pointer.id == implemented_pointer,
            })
            .collect(),
    }
}

#[test]
fn excluded_boundaries_can_be_previewed_without_joining_the_full_export() {
    let mut project = project();
    let excluded = project.pages[0].id;
    project.pages[0].included = false;
    assert!(plan_export(&project, &[], Uuid::new_v4()).is_err());
    let preview = plan_export(&project, &[excluded], Uuid::new_v4()).unwrap();
    assert_eq!(preview.pages[0].page_id, excluded);
    assert!(!project.pages[0].included);
}

#[test]
fn export_packet_lists_hidden_hooks_per_layout_including_nested_elements() {
    let (mut project, _) = webpage_project();
    let mut parent = empty_element(ElementKind::Group, rect(0.0, 0.0, 300.0, 200.0));
    let mut child = empty_element(ElementKind::Text, rect(0.0, 0.0, 100.0, 20.0));
    child.visible = false;
    let child_id = child.id;
    parent.children.push(child);
    project.pages[0].sizes[0].elements.push(parent);

    let mut phone_parent = empty_element(ElementKind::Group, rect(0.0, 0.0, 280.0, 160.0));
    phone_parent.visible = false;
    let phone_parent_id = phone_parent.id;
    let mut phone_child = empty_element(ElementKind::Text, rect(0.0, 0.0, 80.0, 24.0));
    phone_child.visible = false;
    let phone_child_id = phone_child.id;
    phone_parent.children.push(phone_child);
    project.pages[0].sizes.push(PageSize {
        elements: vec![phone_parent].into(),
        code: None,
        id: Uuid::new_v4(),
        label: "Phone".into(),
        width: 390,
        height: 844,
        kind: BoundaryKind::Screen,
        x: 1000.0,
        y: 0.0,
    });
    project.validate().unwrap();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    let design = plan
        .markdown
        .split("## Design\n```json\n")
        .nth(1)
        .unwrap()
        .split("\n```\n")
        .next()
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(design).unwrap();
    let sizes = parsed["pages"][0]["sizes"].as_array().unwrap();
    assert_eq!(
        sizes[0]["initiallyHiddenIds"],
        serde_json::json!([child_id])
    );
    assert_eq!(
        sizes[1]["initiallyHiddenIds"],
        serde_json::json!([phone_parent_id, phone_child_id])
    );
    assert!(
        plan.markdown
            .contains("never by guessing visible text, punctuation or separators")
    );
    assert!(plan.markdown.contains("move or reflow following siblings"));
}

#[test]
fn the_frozen_packet_keeps_its_design_compact_so_a_large_page_stays_sendable() {
    let (project, _) = webpage_project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    let design = plan
        .markdown
        .split("## Design\n```json\n")
        .nth(1)
        .and_then(|section| section.split("\n```\n").next())
        .expect("the packet carries its design as one JSON block");
    assert!(!design.trim().contains('\n'), "the design is compact JSON");
    let parsed: serde_json::Value = serde_json::from_str(design).unwrap();
    assert_eq!(parsed["pages"].as_array().unwrap().len(), 1);
    assert!(
        !parsed["pages"][0]["sizes"][0]["elements"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn preview_exports_every_included_boundary_and_keeps_the_chosen_page() {
    let project = project();
    let home = project.home_page_id;
    let add = |project: &Project, name: &str, path: &str, y: f64| {
        apply(
            project,
            Command::AddCanvasPage {
                name: name.into(),
                path: path.into(),
                size: PageSize {
                    elements: Default::default(),
                    code: None,
                    id: Uuid::new_v4(),
                    label: "Desktop".into(),
                    width: 800,
                    height: 600,
                    kind: BoundaryKind::Page,
                    x: 0.0,
                    y,
                },
                moves: vec![],
                reference: vec![],
            },
        )
    };
    let mut project = add(&project, "About", "/about", 1000.0);
    project = add(&project, "Hidden", "/hidden", 2000.0);
    let about = project
        .pages
        .iter()
        .find(|page| page.path == "/about")
        .unwrap()
        .id;
    let hidden = project
        .pages
        .iter()
        .find(|page| page.path == "/hidden")
        .unwrap()
        .id;
    project
        .pages
        .iter_mut()
        .find(|page| page.id == hidden)
        .unwrap()
        .included = false;
    assert_eq!(preview_page_ids(&project, about), vec![home, about]);
    assert_eq!(
        preview_page_ids(&project, hidden),
        vec![home, about, hidden]
    );
    let bundle = direct_export_bundle(&project, &preview_page_ids(&project, hidden)).unwrap();
    assert_eq!(bundle.page_count(), 3);
    for file in ["index.html", "about.html", "hidden.html"] {
        assert!(bundle.files.contains_key(file), "{file} is written");
    }
}

#[test]
fn boundary_background_updates_validate_hex_and_leave_editor_theme_alone() {
    let project = project();
    let command = |background: &str| Command::UpdatePage {
        page_id: project.pages[0].id,
        name: "Home".into(),
        path: "/".into(),
        background: background.into(),
        included: true,
    };
    let changed = apply(&project, command("#123"));
    assert_eq!(changed.pages[0].background, "#112233");
    assert_eq!(changed.appearance, project.appearance);
    assert!(project.apply(project.revision, command("red")).is_err());
    assert!(
        project
            .apply(project.revision, command("#ffffff;display:none"))
            .is_err()
    );
}

#[test]
fn export_reply_is_checked_against_the_frozen_plan() {
    let (project, pointer_id) = webpage_project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    assert_eq!(plan.pages.len(), 1);
    assert_eq!(plan.pointers.len(), 1);
    let valid = reply(&plan, pointer_id);
    validate_export_reply(&plan, &valid).unwrap();

    let text = format!("```json\n{}\n```", serde_json::to_string(&valid).unwrap());
    let parsed = parse_export_reply(&plan, &text).unwrap();
    assert_eq!(parsed.job_id, plan.job_id);

    let mut wrong_job = valid.clone();
    wrong_job.job_id = Uuid::new_v4();
    assert!(parse_export_reply(&plan, &serde_json::to_string(&wrong_job).unwrap()).is_err());

    let mut extra_page = valid.clone();
    extra_page.pages.push(desegnos_core::ExportReplyPage {
        page_id: Uuid::new_v4(),
        color_scheme: "dark".into(),
    });
    assert!(parse_export_reply(&plan, &serde_json::to_string(&extra_page).unwrap()).is_err());

    let mut css_reply = valid.clone();
    css_reply.shared.css = "body { color: red; }".into();
    assert!(validate_export_reply(&plan, &css_reply).is_err());

    let mut unmarked = valid.clone();
    unmarked.shared.js = "console.log('unowned');".into();
    assert!(validate_export_reply(&plan, &unmarked).is_err());

    let mut bad_js = valid.clone();
    bad_js.shared.js =
        format!("/* desegnos-pointer:{pointer_id} */const = ;/* /desegnos-pointer:{pointer_id} */");
    assert!(validate_export_reply(&plan, &bad_js).is_err());

    let mut missing_pointer = valid.clone();
    missing_pointer.pointers.clear();
    assert!(parse_export_reply(&plan, &serde_json::to_string(&missing_pointer).unwrap()).is_err());

    let mut extra_pointer = valid.clone();
    extra_pointer
        .pointers
        .push(desegnos_core::ExportReplyPointer {
            pointer_id: Uuid::new_v4(),
            implemented: true,
        });
    assert!(parse_export_reply(&plan, &serde_json::to_string(&extra_pointer).unwrap()).is_err());
}

#[test]
fn a_raw_newline_inside_an_export_reply_string_is_repaired() {
    let (project, pointer_id) = webpage_project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    let valid = reply(&plan, pointer_id);
    let text = serde_json::to_string(&valid)
        .unwrap()
        .replace("Built the page", "Built\nthe page");
    let parsed = parse_export_reply(&plan, &text).unwrap();
    assert_eq!(parsed.summary, "Built\nthe page");
}

#[test]
fn a_raw_newline_inside_a_comment_reply_string_is_repaired() {
    let (project, _) = webpage_project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    let text = format!(
        "{{\"jobId\":\"{}\",\"requirementsSha256\":\"{}\",\"comment\":\"Opens\nthe boundary\"}}",
        plan.job_id, plan.sha256
    );
    let comment = parse_comment_reply(&plan, &text).unwrap();
    assert_eq!(comment, "Opens\nthe boundary");
}


#[test]
fn preview_behaviour_cache_wires_pointers_and_is_reused_without_ai() {
    let (mut project, pointer_id) = webpage_project();
    let source = project.pointers[0].from.clone();
    project.pointers[0].to = match source {
        PointerSource::Element {
            page_id,
            element_id,
            size_id,
        } => PointerTarget::Element {
            page_id,
            element_id,
            size_id,
        },
        PointerSource::Boundary { page_id, size_id } => {
            PointerTarget::Boundary { page_id, size_id }
        }
    };
    let plan = plan_export(&project, &[project.home_page_id], Uuid::new_v4()).unwrap();
    let bundle =
        desegnos_core::ai_export_bundle(&project, &plan, &reply(&plan, pointer_id)).unwrap();
    let mut session = Session::new(project).unwrap();
    let record = ExportRecord {
        id: Uuid::new_v4(),
        project_id: session.project().id,
        version: 0,
        destination: String::new(),
        exported_at: "2026-11-09T00:00:00Z".into(),
        pages: Vec::new(),
        pointers: bundle.pointers.clone(),
        behaviours: bundle.behaviours.clone(),
    };
    record.validate().unwrap();
    let history = session.history().position;
    session.record_behaviours(record.clone()).unwrap();
    assert!(
        session
            .project()
            .last_export
            .as_ref()
            .unwrap()
            .destination
            .is_empty()
    );
    let unrelated = BTreeMap::from([(pointer_id, "f".repeat(64))]);
    assert_eq!(
        session
            .project()
            .pointer_states_with_fingerprints(&unrelated)[0]
            .state,
        desegnos_core::PointerState::Wired
    );
    assert_eq!(session.history().position, history);
    assert_eq!(
        session.project().pointer_states()[0].state,
        desegnos_core::PointerState::Wired
    );
    assert!(session.project().pointers[0].wiring.is_some());
    assert_eq!(
        session.project().last_export.as_ref().unwrap().behaviours,
        bundle.behaviours
    );
    assert_eq!(
        plan_export(session.project(), &[], Uuid::new_v4())
            .unwrap()
            .request_count,
        0
    );
    let revision = session.project().revision;
    session.record_behaviours(record.clone()).unwrap();
    assert_eq!(
        session.project().revision,
        revision,
        "repeated acceptance is a no-op"
    );

    let mut exported = record.clone();
    exported.destination = "/tmp/desegnos-real-export".into();
    exported.version = 4;
    exported.pages = bundle.pages.clone();
    let mut missing_folder = exported.clone();
    missing_folder.destination.clear();
    assert!(
        missing_folder.validate().is_err(),
        "real exports still require an absolute folder"
    );
    session.record_export(exported).unwrap();
    assert_eq!(
        session
            .project()
            .pointer_states_with_fingerprints(&unrelated)[0]
            .state,
        desegnos_core::PointerState::CodeChanged
    );
    session.record_behaviours(record).unwrap();
    let last = session.project().last_export.as_ref().unwrap();
    assert_eq!(last.destination, "/tmp/desegnos-real-export");
    assert_eq!(last.version, 4);
}

#[test]
fn recording_an_export_does_not_add_an_undo_step_and_survives_undo() {
    let (project, pointer_id) = webpage_project();
    let page = project.home_page_id;
    let mut session = Session::new(project).unwrap();
    let record = ExportRecord {
        id: Uuid::new_v4(),
        project_id: session.project().id,
        version: 4,
        destination: "/tmp/desegnos-export".into(),
        behaviours: BTreeMap::new(),
        exported_at: "2026-10-27T00:00:00Z".into(),
        pages: vec![ExportedPage {
            page_id: page,
            path: "/".into(),
            output: OutputType::Webpage,
        }],
        pointers: BTreeMap::from([(
            pointer_id,
            ExportedPointer {
                fingerprint: "c".repeat(64),
                comment: "Opens this boundary".into(),
            },
        )]),
    };
    let before = session.history().position;
    session.record_export(record).unwrap();
    assert_eq!(
        session.history().position,
        before,
        "no history step was added"
    );
    assert!(!session.can_undo());
    assert_eq!(session.project().last_export.as_ref().unwrap().version, 4);
    let wired = session
        .project()
        .pointers
        .iter()
        .find(|pointer| pointer.id == pointer_id)
        .unwrap();
    assert_eq!(wired.wiring.as_ref().unwrap().fingerprint, "c".repeat(64));

    let revision = session.project().revision;
    session
        .execute(
            revision,
            Command::RenameProject {
                name: "Renamed".into(),
            },
        )
        .unwrap();
    assert_eq!(session.history().position, before + 1);
    session.undo().unwrap();
    assert_eq!(session.project().name, "Export");
    assert_eq!(session.project().last_export.as_ref().unwrap().version, 4);
    assert!(session.project().pointers[0].wiring.is_some());
}


fn direct_project() -> Project {
    let project = project();
    let home = project.home_page_id;
    let project = apply(
        &project,
        Command::SetPageOutput {
            page_id: home,
            output: OutputType::Slide,
        },
    );
    let project = apply(
        &project,
        Command::InsertElements {
            page_id: home,
            parent_id: None,
            index: 0,
            elements: vec![element(
                Uuid::new_v4(),
                ElementKind::Text,
                rect(80.0, 80.0, 400.0, 60.0),
            )],
            picture_data_uri: None,
            size_id: None,
        },
    );
    let project = apply(
        &project,
        Command::AddCanvasPage {
            name: "Image".into(),
            path: "/hero".into(),
            size: PageSize {
                elements: Default::default(),
                code: None,
                id: Uuid::new_v4(),
                label: "Desktop".into(),
                width: 640,
                height: 480,
                kind: BoundaryKind::Page,
                x: 2000.0,
                y: 0.0,
            },
            moves: vec![],
            reference: vec![],
        },
    );
    let hero = project
        .pages
        .iter()
        .find(|page| page.path == "/hero")
        .unwrap()
        .id;
    let project = apply(
        &project,
        Command::SetPageOutput {
            page_id: hero,
            output: OutputType::Image,
        },
    );
    apply(
        &project,
        Command::InsertElements {
            page_id: hero,
            parent_id: None,
            index: 0,
            elements: vec![
                element(
                    Uuid::new_v4(),
                    ElementKind::Box,
                    rect(40.0, 40.0, 240.0, 160.0),
                ),
                element(
                    Uuid::new_v4(),
                    ElementKind::Text,
                    rect(60.0, 60.0, 200.0, 40.0),
                ),
            ],
            picture_data_uri: None,
            size_id: None,
        },
    )
}

#[test]
fn slides_render_a_valid_pdf_and_images_render_png_and_svg() {
    let project = direct_project();
    let bundle = direct_export_bundle(&project, &[]).unwrap();
    assert_eq!(bundle.page_count(), 2);

    let pdf = bundle.files.get("slides.pdf").expect("a slide deck");
    assert!(pdf.starts_with(b"%PDF-1."));
    assert!(pdf.windows(6).any(|window| window == b"%%EOF\n"));
    assert!(
        pdf.windows(b"/Type /Page".len())
            .any(|window| window == b"/Type /Page")
    );

    let png = bundle.files.get("image.png").expect("a PNG image");
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(&png[12..16], b"IHDR");
    assert!(png.ends_with(b"IEND\xaeB`\x82"));

    let svg = bundle.files.get("image.svg").expect("a vector image");
    let svg = std::str::from_utf8(svg).unwrap();
    assert!(svg.contains("<svg"));
    assert!(svg.contains("width=\"640\""));
    assert!(svg.contains("height=\"480\""));
}

#[test]
fn image_export_names_use_page_names_and_remain_unique() {
    let mut project = direct_project();
    for page in &mut project.pages {
        page.output = OutputType::Image;
        page.name = "My Hero".into();
    }
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    assert_eq!(
        plan.pages
            .iter()
            .map(|page| page.file.as_str())
            .collect::<Vec<_>>(),
        vec!["my-hero.png", "my-hero-2.png"]
    );
    let bundle = direct_export_bundle(&project, &[]).unwrap();
    for name in [
        "my-hero.png",
        "my-hero-2.png",
        "my-hero.svg",
        "my-hero-2.svg",
    ] {
        assert!(bundle.files.contains_key(name), "missing {name}");
    }
    project.pages[0].output = OutputType::Webpage;
    project.pages[1].output = OutputType::Webpage;
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    assert_eq!(
        plan.pages
            .iter()
            .map(|page| page.file.as_str())
            .collect::<Vec<_>>(),
        vec!["index.html", "hero.html"]
    );
}


fn styles(background: &str) -> WebStyles {
    WebStyles {
        background: background.into(),
        color: "#111111".into(),
        font_size: 20.0,
        ..WebStyles::default()
    }
}

fn node(tag: &str, rect: Rect, styles: WebStyles, children: Vec<WebNode>) -> WebNode {
    WebNode {
        tag: tag.into(),
        rect,
        text: None,
        src: None,
        poster: None,
        href: None,
        input_type: None,
        placeholder: None,
        value: None,
        alt: None,
        options: vec![],
        attributes: Default::default(),
        styles,
        children,
    }
}

#[test]
fn website_captures_become_boundaries_elements_script_notes_and_pointers() {
    let project = project();
    let mut heading = node("h1", rect(40.0, 40.0, 400.0, 48.0), styles(""), vec![]);
    heading.text = Some("Hello imported site".into());
    let mut menu = node(
        "button",
        rect(40.0, 120.0, 160.0, 40.0),
        styles("#eeeeee"),
        vec![],
    );
    menu.text = Some("Menu".into());
    menu.attributes.class_name = "menu-toggle".into();
    let mut disabled = node("input", rect(40.0, 200.0, 200.0, 40.0), styles(""), vec![]);
    disabled.input_type = Some("text".into());
    disabled.placeholder = Some("Email".into());
    let container = node(
        "div",
        rect(0.0, 0.0, 800.0, 600.0),
        styles("#ffffff"),
        vec![heading, menu, disabled],
    );
    let capture = WebCapture {
        url: "https://example.test/".into(),
        site: "Example".into(),
        route: "/".into(),
        title: "Example site".into(),
        width: 1440.0,
        height: 900.0,
        nodes: vec![container],
        scripts: vec![WebScript {
            src: Some("app.js".into()),
            text: None,
        }],
    };

    let imported = import_website(&[capture], &BTreeMap::new(), &project).unwrap();
    assert_eq!(imported.pages.len(), 1);
    let page = &imported.pages[0];
    assert_eq!(page.path, "/example");
    assert_eq!(page.output, OutputType::Webpage);
    assert_eq!(page.sizes.len(), 1);
    assert_eq!(page.sizes[0].width, 1440);
    assert!(!page.base_size().elements.is_empty());
    let boxed = page
        .base_size()
        .elements
        .iter()
        .find(|element| element.kind == ElementKind::Box)
        .expect("the visible container stays a box");
    assert!(
        boxed
            .children
            .iter()
            .any(|element| element.kind == ElementKind::Text
                && element.text == "Hello imported site")
    );
    let button = boxed
        .children
        .iter()
        .find(|element| element.kind == ElementKind::Button && element.text == "Menu")
        .expect("a button becomes a button element");
    assert!(boxed.children.iter().any(|element| {
        matches!(
            element.kind,
            ElementKind::Input {
                input_type: InputType::Text
            }
        ) && element.text == "Email"
    }));

    assert_eq!(imported.reference.len(), 1);
    assert!(matches!(
        &imported.reference[0].kind,
        ReferenceKind::Note { text } if text == "Script: app.js"
    ));
    assert_eq!(imported.pointers.len(), 1);
    assert_eq!(imported.pointers[0].comment, "Toggles the navigation menu.");
    assert!(matches!(
        imported.pointers[0].from,
        PointerSource::Element { element_id, .. } if element_id == button.id
    ));
    assert!(matches!(
        imported.pointers[0].to,
        PointerTarget::Boundary { .. }
    ));

    let again = import_website(&[import_website_capture()], &BTreeMap::new(), &project).unwrap();
    assert_eq!(again.pages[0].path, "/example");
    assert_eq!(again.pages[0].id, page.id);
    assert_eq!(again.pages[0].base_size().elements[0].id, page.base_size().elements[0].id);
}

fn import_website_capture() -> WebCapture {
    WebCapture {
        url: "https://example.test/".into(),
        site: "Example".into(),
        route: "/".into(),
        title: "Example site".into(),
        width: 1440.0,
        height: 900.0,
        nodes: vec![node(
            "div",
            rect(0.0, 0.0, 800.0, 600.0),
            styles("#ffffff"),
            vec![{
                let mut heading = node("h1", rect(40.0, 40.0, 400.0, 48.0), styles(""), vec![]);
                heading.text = Some("Hello imported site".into());
                heading
            }],
        )],
        scripts: vec![],
    }
}


#[test]
fn importing_a_website_command_is_one_undo_step() {
    let project = project();
    let capture = import_website_capture();
    let imported = import_website(&[capture], &BTreeMap::new(), &project).unwrap();
    let mut session = Session::new(project).unwrap();
    let before = session.history().position;
    session
        .execute(
            session.project().revision,
            Command::ImportWebsite {
                pages: imported.pages,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: BTreeMap::new(),
            },
        )
        .unwrap();
    assert_eq!(session.history().position, before + 1);
    assert_eq!(session.project().pages.len(), 2);
    session.undo().unwrap();
    assert_eq!(session.project().pages.len(), 1);
}

#[test]
fn phone_and_desktop_captures_have_independent_geometry_and_artwork() {
    let project = project();
    let capture = |width: f64| {
        let (x, label) = if width <= 390. { (18., "Mobile") } else { (156., "Desktop") };
        let mut text = node(
            "p",
            rect(x, 20.0, width - x - 35.0, 40.0),
            styles(""),
            vec![],
        );
        text.text = Some(format!("{label} paragraph"));
        WebCapture {
            url: "https://example.test/".into(),
            site: "Example".into(),
            route: "/".into(),
            title: "Example site".into(),
            width,
            height: 900.0,
            nodes: vec![node(
                "body",
                rect(0.0, 0.0, width, 900.0),
                styles("#ffffff"),
                vec![text],
            )],
            scripts: vec![],
        }
    };
    let imported = import_website(
        &[capture(1440.0), capture(390.0)],
        &BTreeMap::new(),
        &project,
    )
    .unwrap();
    let page_id = imported.pages[0].id;
    let project = apply(
        &project,
        Command::ImportWebsite {
            pages: imported.pages,
            reference: imported.reference,
            pointers: imported.pointers,
            pictures: BTreeMap::new(),
        },
    );
    let page = project.page(page_id).unwrap();
    assert_eq!(page.sizes.len(), 2, "the phone capture adds its own layout");
    let paragraph = |size: &PageSize| -> (Uuid, f64) {
        fn find(elements: &[Element]) -> Option<&Element> {
            elements.iter().find_map(|element| {
                if element.kind == ElementKind::Text && element.text.ends_with("paragraph") {
                    Some(element)
                } else {
                    find(&element.children)
                }
            })
        }
        let text = find(&size.elements).expect("the captured paragraph survives");
        assert!(matches!(text.layout, desegnos_core::ElementLayout::Free));
        (text.id, text.rect.x)
    };
    let desktop = page.base_size();
    let mobile = page.sizes.iter().find(|size| size.width == 390).unwrap();
    let (desktop_element, desk_x) = paragraph(desktop);
    let (mobile_element, phone_x) = paragraph(mobile);
    assert_ne!(desktop_element, mobile_element, "both captures own their IDs");
    assert_eq!((desk_x, phone_x), (156., 18.), "capture placement is artboard-local");
    let mobile_id = mobile.id;
    let before = serde_json::to_vec(mobile).unwrap();
    let desktop_id = desktop.id;
    let changed = apply(
        &project,
        Command::UpdateElements {
            page_id,
            patches: vec![desegnos_core::ElementPatch {
                id: desktop_element,
                size_id: Some(desktop_id),
                text: Some("Edited desktop".into()),
                ..Default::default()
            }],
        },
    );
    let mobile = changed.page(page_id).unwrap().size(mobile_id).unwrap();
    assert_eq!(serde_json::to_vec(mobile).unwrap(), before);
    let mobile_render =
        desegnos_core::CanvasDocument::for_editor_layout(&changed, page_id, mobile_id).unwrap();
    assert!(mobile_render.html.contains("Mobile paragraph"));
    assert!(!mobile_render.html.contains("Edited desktop"));
    let desktop_render =
        desegnos_core::CanvasDocument::for_editor_layout(&changed, page_id, desktop_id).unwrap();
    assert!(desktop_render.html.contains("Edited desktop"));
    assert!(!desktop_render.html.contains("Mobile paragraph"));
}

#[test]
fn links_to_page_files_point_at_the_imported_pages() {
    let project = project();
    let page = |url: &str, route: &str, href: &str| {
        let mut link = node("a", rect(20.0, 20.0, 120.0, 30.0), styles(""), vec![]);
        link.text = Some("Go".into());
        link.href = Some(href.into());
        WebCapture {
            url: url.into(),
            site: "Site".into(),
            route: route.into(),
            title: route.into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![node(
                "body",
                rect(0.0, 0.0, 1440.0, 900.0),
                styles("#ffffff"),
                vec![link],
            )],
            scripts: vec![],
        }
    };
    let home = page(
        "http://127.0.0.1:9/t/",
        "/",
        "http://127.0.0.1:9/t/about.html",
    );
    let about = page(
        "http://127.0.0.1:9/t/about",
        "/about",
        "http://127.0.0.1:9/t/index.html",
    );
    let imported = import_website(&[home, about], &BTreeMap::new(), &project).unwrap();
    fn link(elements: &[desegnos_core::Element]) -> Option<&desegnos_core::Element> {
        elements.iter().find_map(|element| {
            (element.kind == ElementKind::Link)
                .then_some(element)
                .or_else(|| link(&element.children))
        })
    }
    let to_about = link(&imported.pages[0].base_size().elements).expect("the home page keeps its link");
    let to_home = link(&imported.pages[1].base_size().elements).expect("the about page keeps its link");
    assert_eq!(
        to_about.url.as_deref(),
        Some(imported.pages[1].path.as_str())
    );
    assert_eq!(
        to_home.url.as_deref(),
        Some(imported.pages[0].path.as_str())
    );
}

#[test]
fn old_site_links_on_the_original_domain_find_the_imported_pages() {
    let project = project();
    let capture = |url: &str, route: &str, href: Option<&str>| {
        let mut link = node("a", rect(20.0, 20.0, 120.0, 30.0), styles(""), vec![]);
        link.text = Some("Go".into());
        link.href = href.map(str::to_owned);
        WebCapture {
            url: url.into(),
            site: "Site".into(),
            route: route.into(),
            title: route.into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![node(
                "body",
                rect(0.0, 0.0, 1440.0, 900.0),
                styles("#ffffff"),
                vec![link],
            )],
            scripts: vec![],
        }
    };
    let home = capture(
        "http://127.0.0.1:9/token/",
        "/",
        Some("http://www.oldsite.example/pages/P002.HTM"),
    );
    let main = capture("http://127.0.0.1:9/token/main.htm", "/main.htm", None);
    let p002 = capture(
        "http://127.0.0.1:9/token/pages/p002",
        "/pages/p002",
        Some("../MAIN.HTM"),
    );
    let imported = import_website(&[home, main, p002], &BTreeMap::new(), &project).unwrap();
    fn link(elements: &[desegnos_core::Element]) -> Option<&desegnos_core::Element> {
        elements.iter().find_map(|element| {
            (element.kind == ElementKind::Link)
                .then_some(element)
                .or_else(|| link(&element.children))
        })
    }
    let to_p002 = link(&imported.pages[0].base_size().elements).expect("the home link is kept");
    let to_main = link(&imported.pages[2].base_size().elements).expect("the page link is kept");
    assert_eq!(
        to_p002.url.as_deref(),
        Some(imported.pages[2].path.as_str())
    );
    assert_eq!(
        to_main.url.as_deref(),
        Some(imported.pages[1].path.as_str())
    );
}

#[test]
fn public_import_links_keep_pointing_at_the_original_site() {
    let project = project();
    let capture = |url: &str, route: &str, href: &str| {
        let mut link = node("a", rect(20.0, 20.0, 120.0, 30.0), styles(""), vec![]);
        link.text = Some("Go".into());
        link.href = Some(href.into());
        WebCapture {
            url: url.into(),
            site: "Site".into(),
            route: route.into(),
            title: route.into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![node(
                "body",
                rect(0.0, 0.0, 1440.0, 900.0),
                styles("#ffffff"),
                vec![link],
            )],
            scripts: vec![],
        }
    };
    let href = "https://www.oldsite.example/pages/P002.HTM";
    let home = capture("https://oldsite.example/pages/p001", "/pages/p001", href);
    let p002 = capture(
        "https://oldsite.example/pages/p002",
        "/pages/p002",
        "https://oldsite.example/",
    );
    let imported = import_website(&[home, p002], &BTreeMap::new(), &project).unwrap();
    fn link(elements: &[desegnos_core::Element]) -> Option<&desegnos_core::Element> {
        elements.iter().find_map(|element| {
            (element.kind == ElementKind::Link)
                .then_some(element)
                .or_else(|| link(&element.children))
        })
    }
    let link = link(&imported.pages[0].base_size().elements).expect("the home link is kept");
    assert_eq!(link.url.as_deref(), Some(href));
}

#[test]
fn a_matching_path_on_another_domain_stays_external() {
    let project = project();
    let capture = |url: &str, route: &str, href: Option<&str>| {
        let mut link = node("a", rect(20.0, 20.0, 120.0, 30.0), styles(""), vec![]);
        link.text = Some("Go".into());
        link.href = href.map(str::to_owned);
        WebCapture {
            url: url.into(),
            site: "Site".into(),
            route: route.into(),
            title: route.into(),
            width: 1440.0,
            height: 900.0,
            nodes: vec![node(
                "body",
                rect(0.0, 0.0, 1440.0, 900.0),
                styles("#ffffff"),
                vec![link],
            )],
            scripts: vec![],
        }
    };
    let home = capture(
        "http://127.0.0.1:9/token/",
        "/",
        Some("https://social.example/about"),
    );
    let about = capture("http://127.0.0.1:9/token/about", "/about", None);
    let imported = import_website(&[home, about], &BTreeMap::new(), &project).unwrap();
    fn link(elements: &[desegnos_core::Element]) -> Option<&desegnos_core::Element> {
        elements.iter().find_map(|element| {
            (element.kind == ElementKind::Link)
                .then_some(element)
                .or_else(|| link(&element.children))
        })
    }
    let social = link(&imported.pages[0].base_size().elements).expect("the social link is kept");
    assert_eq!(social.url.as_deref(), Some("https://social.example/about"));
}

#[test]
fn table_cells_keep_their_background_and_place_their_content() {
    let project = project();
    let mut link = node("a", rect(18.0, 60.0, 40.0, 16.0), styles(""), vec![]);
    link.text = Some("Home".into());
    let nav = node(
        "td",
        rect(10.0, 50.0, 160.0, 200.0),
        styles("#ccccff"),
        vec![link],
    );
    let mut words = node("p", rect(180.0, 60.0, 500.0, 40.0), styles(""), vec![]);
    words.text = Some("Article text".into());
    let body = node(
        "td",
        rect(170.0, 50.0, 600.0, 200.0),
        styles(""),
        vec![words],
    );
    let row = node(
        "tr",
        rect(10.0, 50.0, 760.0, 200.0),
        styles(""),
        vec![nav, body],
    );
    let table = node(
        "table",
        rect(10.0, 50.0, 760.0, 200.0),
        styles("#ffffff"),
        vec![row],
    );
    let capture = WebCapture {
        url: "http://127.0.0.1:9/token/".into(),
        site: "Old".into(),
        route: "/".into(),
        title: "Old".into(),
        width: 1440.0,
        height: 900.0,
        nodes: vec![node(
            "body",
            rect(0.0, 0.0, 1440.0, 900.0),
            styles(""),
            vec![table],
        )],
        scripts: vec![],
    };
    let imported = import_website(&[capture], &BTreeMap::new(), &project).unwrap();
    fn all(
        elements: &[desegnos_core::Element],
        origin: (f64, f64),
        out: &mut Vec<(desegnos_core::Element, f64, f64)>,
    ) {
        for element in elements {
            let at = (origin.0 + element.rect.x, origin.1 + element.rect.y);
            out.push((element.clone(), at.0, at.1));
            all(&element.children, at, out);
        }
    }
    let mut placed = Vec::new();
    all(&imported.pages[0].base_size().elements, (0.0, 0.0), &mut placed);
    assert!(
        placed
            .iter()
            .any(|(element, ..)| element.style.fill.as_deref() == Some("#ccccff")),
        "the nav cell keeps its background"
    );
    let text = placed
        .iter()
        .find(|(element, ..)| element.text == "Article text")
        .unwrap();
    assert_eq!(
        (text.1, text.2),
        (180.0, 60.0),
        "the second cell's text keeps its page position"
    );
    assert_eq!(
        text.0.style.sizing.width,
        desegnos_core::SizingMode::Fit,
        "a single line hugs its text"
    );
}

fn sitemap_capture(route: &str, links: &[&str]) -> WebCapture {
    let mut capture = import_website_capture();
    capture.url = format!("https://example.test{route}");
    capture.route = route.into();
    capture.title = route.into();
    capture.nodes = links
        .iter()
        .map(|target| {
            let mut link = node("a", rect(20.0, 20.0, 120.0, 30.0), styles(""), vec![]);
            link.text = Some("Go".into());
            link.href = Some(format!("https://example.test{target}"));
            link
        })
        .collect();
    capture
}

#[test]
fn website_import_sitemap_uses_breadth_first_rows_and_keeps_sizes_together() {
    let project = project();
    let home = sitemap_capture("/", &["/z", "/a"]);
    let mut phone = home.clone();
    phone.width = 390.0;
    phone.height = 1800.0;
    let mut tall = sitemap_capture("/z", &["/a", "/deep"]);
    tall.height = 2400.0;
    tall.scripts.push(WebScript {
        src: Some("app.js".into()),
        text: None,
    });
    let captures = vec![
        home,
        phone,
        sitemap_capture("/a", &["/deep"]),
        tall,
        sitemap_capture("/deep", &["/"]),
        sitemap_capture("/unreachable", &["/a"]),
    ];
    let imported = import_website(&captures, &BTreeMap::new(), &project).unwrap();
    let page = |name: &str| {
        imported
            .pages
            .iter()
            .find(|page| page.name == name)
            .unwrap()
    };
    let home = page("/");
    assert_eq!(home.sizes.len(), 2);
    assert_eq!(home.sizes[0].y, home.sizes[1].y);
    assert!(home.sizes[0].x + f64::from(home.sizes[0].width) < home.sizes[1].x);
    assert!(home.sizes[1].y + f64::from(home.sizes[1].height) < page("/a").sizes[0].y);
    assert_eq!(page("/a").sizes[0].y, page("/z").sizes[0].y);
    assert!(
        page("/z").sizes[0].x < page("/a").sizes[0].x,
        "link order beats URL order"
    );
    assert!(page("/z").sizes[0].y + 2400.0 < page("/deep").sizes[0].y);
    assert!(page("/deep").sizes[0].y + 900.0 < page("/unreachable").sizes[0].y);
    assert_eq!(
        imported.reference.len(),
        1,
        "a single root section needs no labels"
    );
    assert!(
        imported.reference[0].rect.y + imported.reference[0].rect.height < page("/deep").sizes[0].y
    );
    let again = import_website(&captures, &BTreeMap::new(), &project).unwrap();
    assert_eq!(imported.pages, again.pages);
    assert_eq!(imported.reference, again.reference);
}

#[test]
fn website_import_sitemap_groups_sections_and_labels_each_row_group() {
    let project = project();
    let captures = vec![
        sitemap_capture(
            "/",
            &["/products/z", "/blog/z", "/products/a", "/about", "/blog/a"],
        ),
        sitemap_capture("/products/z", &[]),
        sitemap_capture("/blog/z", &[]),
        sitemap_capture("/products/a", &[]),
        sitemap_capture("/about", &[]),
        sitemap_capture("/blog/a", &[]),
    ];
    let imported = import_website(&captures, &BTreeMap::new(), &project).unwrap();
    let mut row: Vec<_> = imported
        .pages
        .iter()
        .filter(|page| page.name != "/")
        .collect();
    row.sort_by(|a, b| a.sizes[0].x.total_cmp(&b.sizes[0].x));
    assert_eq!(
        row.iter()
            .map(|page| page.name.as_str())
            .collect::<Vec<_>>(),
        ["/about", "/blog/z", "/blog/a", "/products/z", "/products/a"]
    );
    let gap = |a: usize, b: usize| row[b].sizes[0].x - row[a].sizes[0].x - 1440.0;
    assert!(gap(0, 1) > gap(1, 2));
    assert!(gap(2, 3) > gap(3, 4));
    assert_eq!(imported.reference.len(), 4);
    for (name, text) in [
        ("/", "Top level"),
        ("/about", "Top level"),
        ("/blog/z", "Blog"),
        ("/products/z", "Products"),
    ] {
        let size = &imported
            .pages
            .iter()
            .find(|page| page.name == name)
            .unwrap()
            .sizes[0];
        assert!(imported.reference.iter().any(|note| note.rect.x == size.x
            && note.rect.y + note.rect.height < size.y
            && matches!(&note.kind, ReferenceKind::Note { text: label } if label == text)));
    }
    let single = import_website(
        &[
            sitemap_capture("/blog/a", &["/blog/b"]),
            sitemap_capture("/blog/b", &[]),
        ],
        &BTreeMap::new(),
        &project,
    )
    .unwrap();
    assert!(single.reference.is_empty());
    assert!(
        single.pages[0].sizes[0].y < single.pages[1].sizes[0].y,
        "without home, use the first page"
    );
}

#[test]
fn website_import_sitemap_clears_existing_boundaries_and_references() {
    let mut project = project();
    project.pages[0].sizes[0].x = 4000.0;
    project.pages[0].sizes[0].y = -300.0;
    project.reference.push(desegnos_core::ReferenceItem {
        id: Uuid::new_v4(),
        rect: rect(8000.0, -500.0, 1200.0, 10000.0),
        kind: ReferenceKind::Note {
            text: "Existing".into(),
        },
    });
    let captures = vec![
        sitemap_capture("/", &["/blog/post"]),
        sitemap_capture("/blog/post", &[]),
    ];
    let imported = import_website(&captures, &BTreeMap::new(), &project).unwrap();
    let boundaries: Vec<_> = imported
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .map(|size| {
            rect(
                size.x,
                size.y,
                f64::from(size.width),
                f64::from(size.height),
            )
        })
        .collect();
    let added: Vec<_> = boundaries
        .into_iter()
        .chain(imported.reference.iter().map(|note| note.rect))
        .collect();
    for (index, item) in added.iter().enumerate() {
        assert!(item.x > 9200.0);
        for other in &added[index + 1..] {
            assert!(
                item.x + item.width <= other.x
                    || other.x + other.width <= item.x
                    || item.y + item.height <= other.y
                    || other.y + other.height <= item.y
            );
        }
    }
    let mut session = Session::new(project).unwrap();
    session
        .execute(
            session.project().revision,
            Command::ImportWebsite {
                pages: imported.pages,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: BTreeMap::new(),
            },
        )
        .unwrap();
}

#[test]
fn website_import_sitemap_wraps_a_long_level_into_lines() {
    let project = project();
    let children: Vec<String> = (0..13).map(|index| format!("/p{index:02}")).collect();
    let links: Vec<&str> = children.iter().map(String::as_str).collect();
    let mut captures = vec![sitemap_capture("/", &links)];
    captures.extend(children.iter().map(|route| sitemap_capture(route, &[])));
    let imported = import_website(&captures, &BTreeMap::new(), &project).unwrap();
    let level: Vec<_> = imported
        .pages
        .iter()
        .filter(|page| page.name != "/")
        .collect();
    let lines: BTreeSet<i64> = level
        .iter()
        .map(|page| page.sizes[0].y.round() as i64)
        .collect();
    assert_eq!(
        lines.len(),
        3,
        "13 pages at one level wrap into three lines of up to six"
    );
    let first = imported
        .pages
        .iter()
        .find(|page| page.name == "/p00")
        .unwrap();
    let seventh = imported
        .pages
        .iter()
        .find(|page| page.name == "/p06")
        .unwrap();
    assert_eq!(
        first.sizes[0].x, seventh.sizes[0].x,
        "each line starts at the same left edge"
    );
}

#[test]
fn behaviour_is_requested_once_and_wrapped_in_export_javascript() {
    for boundary in [false, true] {
        let (mut project, id) = webpage_project();
        let page = project.home_page_id;
        let pointer = &mut project.pointers[0];
        pointer.comment = "Follow the mouse".into();
        pointer.to = if boundary {
            pointer.from = PointerSource::Boundary {
                page_id: page,
                size_id: None,
            };
            PointerTarget::Boundary {
                page_id: page,
                size_id: None,
            }
        } else {
            let PointerSource::Element { element_id, .. } = pointer.from else {
                unreachable!()
            };
            PointerTarget::Element {
                page_id: page,
                element_id,
                size_id: None,
            }
        };
        assert!(pointer.is_behaviour());
        project.validate().unwrap();
        let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
        assert_eq!(plan.pointers.len(), 1);
        assert_eq!(plan.pointers[0].id, id);
        let bundle = desegnos_core::ai_export_bundle(&project, &plan, &reply(&plan, id)).unwrap();
        let js = String::from_utf8(bundle.files["behaviours.js"].clone()).unwrap();
        assert_eq!(
            js.matches(&format!("/* desegnos-pointer:{id} */")).count(),
            1
        );
        assert!(js.contains("if (!document.querySelector('[data-desegnos-id="));
        assert!(js.contains("console.log('ready')"));
        project.last_export = Some(ExportRecord {
            id: Uuid::new_v4(),
            project_id: project.id,
            version: 1,
            destination: "/tmp/behaviour-export-test".into(),
            exported_at: "now".into(),
            pages: bundle.pages,
            pointers: bundle.pointers,
            behaviours: bundle.behaviours,
        });
        assert!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .pointers
                .is_empty()
        );
        assert_eq!(
            project.pointer_states()[0].state,
            desegnos_core::PointerState::Wired
        );
        let sibling = empty_element(ElementKind::Text, rect(0.0, 50.0, 100.0, 20.0));
        project.pages[0].sizes[0].elements.push(sibling);
        assert_eq!(
            plan_export(&project, &[], Uuid::new_v4())
                .unwrap()
                .pointers
                .len(),
            1
        );
    }
}

#[test]
fn export_fills_missing_echoes_summary_and_arrays_and_drops_extras() {
    let project = project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    let parsed =
        parse_export_reply(&plan, r#"{"shared":{"js":"", "extra":true}, "extra":42}"#).unwrap();
    assert_eq!(parsed.job_id, plan.job_id);
    assert_eq!(parsed.requirements_sha256, plan.sha256);
    assert!(parsed.summary.is_empty());
    assert!(parsed.pages.is_empty());
    assert!(parsed.pointers.is_empty());
    assert!(parsed.shared.css.is_empty());
}

#[test]
fn export_and_comment_reject_wrong_supplied_echoes() {
    let project = project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    for (key, value) in [
        ("requirementsSha256", serde_json::json!("wrong")),
        ("jobId", serde_json::json!(Uuid::new_v4())),
        ("requirementsSha256", serde_json::Value::Null),
    ] {
        let mut reply = serde_json::json!({"shared":{"css":"","js":""},"comment":"Go home"});
        reply[key] = value;
        assert!(parse_export_reply(&plan, &reply.to_string()).is_err());
        assert!(parse_comment_reply(&plan, &reply.to_string()).is_err());
    }
}

#[test]
fn comment_fills_missing_echoes_and_drops_extras() {
    let project = project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    assert_eq!(
        parse_comment_reply(&plan, r#"{"comment":"Go home", "extra":true}"#).unwrap(),
        "Go home"
    );
    assert!(parse_comment_reply(&plan, "{}").is_err());
}

#[test]
fn export_does_not_invent_required_enum_or_boolean_values() {
    let project = project();
    let plan = plan_export(&project, &[], Uuid::new_v4()).unwrap();
    for reply in [
        serde_json::json!({"pages":[{"pageId":plan.pages[0].page_id}]}),
        serde_json::json!({"pointers":[{"pointerId":Uuid::new_v4()}]}),
    ] {
        assert!(parse_export_reply(&plan, &reply.to_string()).is_err());
    }
}

#[test]
fn browser_image_artifact_keeps_authored_css_out_of_legacy_svg() {
    let mut project = project();
    let page = &mut project.pages[0];
    page.output = OutputType::Image;
    page.sizes[0].code = Some(desegnos_core::PageCode {
        html: "<main>Authored card</main>".into(),
        css: "main { display: grid; }".into(),
        js: "document.body.classList.add('card');".into(),
    });
    let id = page.id;
    let plan = plan_export(&project, &[id], Uuid::new_v4()).unwrap();
    let png = plan.pages[0].file.clone();
    let svg = plan.pages[0].companion_file.as_ref().unwrap();
    let rendered = BTreeMap::from([(png.clone(), b"fixture browser PNG".to_vec())]);
    let bundle =
        desegnos_core::direct_export_bundle_with_rendered(&project, &plan, rendered).unwrap();
    assert_eq!(bundle.files[&png], b"fixture browser PNG");
    assert!(!bundle.files.contains_key(svg));

    let document = desegnos_core::CanvasDocument::for_page(&project, id).unwrap();
    assert!(document.html.contains("Authored card"));
    assert!(document.css.contains("display: grid"));
    let script = desegnos_core::CanvasDocument::page_script(id);
    assert!(document.html.contains(&script));
    assert_eq!(
        document.file("index.html", &script),
        Some(b"document.body.classList.add('card');".as_slice()),
    );

    let unrelated = BTreeMap::from([("unplanned.png".to_owned(), Vec::new())]);
    assert!(
        desegnos_core::direct_export_bundle_with_rendered(&project, &plan, unrelated).is_err()
    );
}
