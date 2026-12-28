#[path = "../../../tests/support/legacy_layout.rs"]
mod legacy_layout;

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
fn equal_breakpoints_cannot_hide_an_original_layout_but_keep_both_editable() {
    let mut project = project();
    let page = &mut project.pages[0];
    page.name = "Front page".into();
    page.sizes[0].label = "Desktop".into();
    let page_id = page.id;
    let width = page.sizes[0].width;
    let original = page.sizes[0].id;
    let duplicate = Uuid::new_v4();
    page.sizes[0].replace_file_code(Some((desegnos_core::PageCode {
        html: "<!doctype html><main>Original desktop</main>".into(),
        css: String::new(),
        js: String::new(),
    }).into()));
    let mut copy = page.sizes[0].clone();
    copy.id = duplicate;
    copy.label = "Desktop copy".into();
    copy.x += f64::from(width) + 160.0;
    copy.code_mut().unwrap().html = "<!doctype html><main>Copied desktop</main>".into();
    page.sizes.push(copy);
    project.validate().unwrap();

    let error = plan_export(&project, &[], Uuid::new_v4()).unwrap_err().to_string();
    for detail in ["Front page", "\"Desktop\"", "\"Desktop copy\"", &format!("{width} px"), "Properties"] {
        assert!(error.contains(detail), "{error}");
    }
    for (id, visible) in [(original, "Original desktop"), (duplicate, "Copied desktop")] {
        let document = desegnos_core::CanvasDocument::for_editor_layout(&project, page_id, id).unwrap();
        assert!(document.html.contains(visible));
    }

    project.pages[0].sizes[1].width -= 1;
    let bundle = direct_export_bundle(&project, &[]).unwrap();
    let shell = String::from_utf8_lossy(&bundle.files["index.html"]);
    for id in [original, duplicate] {
        assert!(shell.contains(&format!("desegnos-layout-{}.html", id.simple())));
    }
}

#[test]
fn export_packet_lists_hidden_hooks_per_layout_including_nested_elements() {
    let (mut project, _) = webpage_project();
    let mut parent = empty_element(ElementKind::Group, rect(0.0, 0.0, 300.0, 200.0));
    let mut child = empty_element(ElementKind::Text, rect(0.0, 0.0, 100.0, 20.0));
    child.visible = false;
    let child_id = child.id;
    parent.children.push(child);
    project.pages[0].sizes[0].legacy_elements_mut().push(parent);

    let mut phone_parent = empty_element(ElementKind::Group, rect(0.0, 0.0, 280.0, 160.0));
    phone_parent.visible = false;
    let phone_parent_id = phone_parent.id;
    let mut phone_child = empty_element(ElementKind::Text, rect(0.0, 0.0, 80.0, 24.0));
    phone_child.visible = false;
    let phone_child_id = phone_child.id;
    phone_parent.children.push(phone_child);
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        elements: vec![phone_parent].into(),
        code: None,
        id: Uuid::new_v4(),
        label: "Phone".into(),
        width: 390,
        height: 844,
        kind: BoundaryKind::Screen,
        x: 1000.0,
        y: 0.0,
    }.into());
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
                size: desegnos_core::StoredPageSize {
                    elements: Default::default(),
                    code: None,
                    id: Uuid::new_v4(),
                    label: "Desktop".into(),
                    width: 800,
                    height: 600,
                    kind: BoundaryKind::Page,
                    x: 0.0,
                    y,
                }.into(),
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
    let clear = apply(&changed, Command::SetPageBackground {
        page_id: project.home_page_id,
        background: "transparent".into(),
        style_id: None,
    });
    assert_eq!(clear.pages[0].background, "transparent");
    assert!(clear.validate().is_ok());
    let bundle = direct_export_bundle(&clear, &[project.home_page_id]).unwrap();
    assert!(std::str::from_utf8(&bundle.files["index.css"]).unwrap().contains("background:transparent"));
    assert!(project.apply(project.revision, command("red")).is_err());
    assert!(
        project
            .apply(project.revision, command("#ffffff;display:none"))
            .is_err()
    );
}

#[test]
fn a_background_edit_repairs_the_generated_rule_in_code_canvas_and_export() {
    let mut project = project();
    let page = project.home_page_id;
    let layout = project.pages[0].base_size_id();
    project.pages[0].background = "#162534".into();
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    let code = project.pages[0].sizes[0].code_mut().unwrap();
    code.css.push_str("\n/* custom art */\n.card{background:#162534;}\n@media print{.desegnos-page{background:#eee;}}\n");
    let before = code.clone();
    // Older editors could save new page metadata while the CSS stayed stale.
    project.pages[0].background = "#356489".into();
    let mut compiler = desegnos_core::EditorCanvasCompiler::default();
    assert!(compiler.compile_layout(project.clone(), page, layout).unwrap().css.contains("background:#162534;"));
    let mut session = Session::new(project).unwrap();
    let revision = session.project().revision;
    session.execute(revision, Command::SetPageBackground { page_id: page, background: "#356489".into(), style_id: None }).unwrap();
    let changed = session.project();
    let changed_code = changed.pages[0].sizes[0].code().unwrap();
    let expected = before.css.replacen("background:#162534;", "background:#356489;", 1);
    assert_eq!(changed_code.css, expected);
    assert_eq!(changed_code.html, before.html);
    assert_eq!(changed_code.js, before.js);
    assert_eq!(compiler.compile_layout(changed.clone(), page, layout).unwrap().css, expected);
    assert_eq!(direct_export_bundle(changed, &[page]).unwrap().files["index.css"], expected.as_bytes());
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap(), &before);
    session.redo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, expected);
}

#[test]
fn resizing_and_switching_boundary_kind_update_only_the_chosen_generated_layout() {
    let mut project = project();
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let mut phone = project.pages[0].sizes[0].clone();
    phone.id = Uuid::new_v4();
    phone.label = "Phone".into();
    phone.width = 390;
    phone.x = 900.;
    let phone_id = phone.id;
    project.pages[0].sizes.push(phone);
    project.pages[0].sizes[0].legacy_elements_mut().push(element(
        Uuid::new_v4(), ElementKind::Box, rect(20., 560., 120., 160.),
    ));
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    let desk_code = project.pages[0].sizes[0].code_mut().unwrap();
    let custom = "\n@media print{.desegnos-page {height:300px;overflow:hidden;}}\n";
    desk_code.css.push_str(custom);
    let before = desk_code.clone();
    let phone_before = project.pages[0].sizes[1].clone();
    let mut session = Session::new(project).unwrap();
    let edit = |kind, width, height| Command::UpdatePageSize {
        page_id: page, size_id: desktop, label: None, width, height,
        kind: Some(kind), moves: vec![], reference: vec![],
    };
    session.execute(session.project().revision, edit(BoundaryKind::Screen, Some(1200), Some(500))).unwrap();
    session.end_history_step();
    let active = session.project();
    let code = active.pages[0].sizes[0].code().unwrap();
    assert!(code.css.contains("max-width:1200px;"));
    assert!(code.css.contains("--desegnos-unit:calc(100cqw / 1200);"));
    assert!(code.css.contains("height:calc(500 * var(--desegnos-unit));"));
    assert!(code.css.contains("overflow:auto;"));
    assert!(code.css.ends_with(custom));
    assert_eq!(code.html, before.html);
    assert_eq!(code.js, before.js);
    assert_eq!(active.pages[0].size(phone_id).unwrap(), &phone_before);
    let live = desegnos_core::CanvasDocument::for_editor_layout(active, page, desktop).unwrap();
    assert_eq!(live.css, code.css);
    let export = direct_export_bundle(active, &[page]).unwrap();
    assert!(export.files.values().any(|bytes| bytes.as_slice() == code.css.as_bytes()));
    session.execute(session.project().revision, edit(BoundaryKind::Page, None, None)).unwrap();
    let code = session.project().pages[0].sizes[0].code().unwrap();
    assert!(code.css.contains("height:calc(720 * var(--desegnos-unit));"));
    assert!(code.css.contains("overflow:visible;"));
    assert_eq!(session.project().pages[0].size(phone_id).unwrap(), &phone_before);
    session.undo().unwrap();
    assert!(session.project().pages[0].sizes[0].code().unwrap().css.contains("overflow:auto;"));
}

#[test]
fn page_mode_updates_generated_scheme_in_canvas_and_export_but_keeps_author_rules() {
    let mut project = project();
    let page = project.home_page_id;
    let layout = project.pages[0].base_size_id();
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    let saved = project.pages[0].sizes[0].code_mut().unwrap();
    let comment = r#"<!--<meta name="color-scheme" content="light">-->"#;
    saved.html = saved.html.replacen("<head>", &format!("<head>{comment}"), 1);
    let custom = "\n@media print{:root{color-scheme:light;}.desegnos-page{color:orange;}}\n";
    saved.css.push_str(custom);
    let before = saved.clone();
    let next = apply(&project, Command::SetPageAppearance {
        page_id: page, appearance: Some(Appearance::Dark),
    });
    let code = next.pages[0].sizes[0].code().unwrap();
    assert!(code.html.contains(comment));
    assert!(code.html.contains(r#"<meta name="color-scheme" content="dark">"#));
    assert!(code.css.contains(":root{color-scheme:dark;"));
    assert!(code.css.contains("color:#ffffff;"));
    assert!(code.css.ends_with(custom));
    assert_eq!(code.js, before.js);
    let live = desegnos_core::CanvasDocument::for_editor_layout(&next, page, layout).unwrap();
    assert_eq!(live.css, code.css);
    assert!(live.html.contains(r#"<meta name="color-scheme" content="dark">"#));
    let export = direct_export_bundle(&next, &[page]).unwrap();
    assert_eq!(export.files["index.css"], live.css.as_bytes());
    assert!(std::str::from_utf8(&export.files["index.html"]).unwrap().contains(r#"<meta name="color-scheme" content="dark">"#));
    let auto = apply(&next, Command::SetPageAppearance { page_id: page, appearance: None });
    assert_eq!(auto.pages[0].sizes[0].code().unwrap(), &before);
}

#[test]
fn materialized_shared_styles_refresh_in_canvas_and_export_without_rewriting_author_code() {
    use desegnos_core::{CanvasDocument, ColourStyle, EditorCanvasCompiler, TextStyle};

    let mut project = project();
    let page = project.home_page_id;
    let layout = project.pages[0].base_size_id();
    let mut colour = ColourStyle {
        id: Uuid::new_v4(), name: "Accent".into(), value: "#112233".into(),
    };
    let mut text = TextStyle {
        id: Uuid::new_v4(), name: "Display".into(), font_family: "system-ui".into(),
        size: 20., weight: 400, line_height: 1.2, letter_spacing: 0., italic: false,
    };
    project.styles.colours.push(colour.clone());
    project.styles.text.push(text.clone());
    let mut layer = element(Uuid::new_v4(), ElementKind::Text, rect(1., 2., 180., 90.));
    layer.text = "Shared style".into();
    layer.style.references.fill = Some(colour.id);
    layer.style.references.text = Some(text.id);
    project.pages[0].sizes[0].legacy_elements_mut().push(layer);
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    let saved = project.pages[0].sizes[0].code_mut().unwrap();
    let custom = format!(
        "\n:root {{--untouched: blue;}}\n@media print{{:root {{--colour-{}:orange;}}}}\n",
        colour.id
    );
    saved.css.push_str(&custom);
    let authored = saved.clone();

    let mut compiler = EditorCanvasCompiler::default();
    let before = compiler.compile_layout(project.clone(), page, layout).unwrap();
    assert!(before.css.contains(&custom));
    assert!(before.css.contains(&format!("--colour-{}:#112233;",colour.id)));
    assert_eq!(project.pages[0].base_size().code().unwrap(),&authored);
    assert_eq!(direct_export_bundle(&project, &[page]).unwrap().files["index.css"], before.css.as_bytes());

    colour.value = "#334455".into();
    text.font_family = "Desegnos nonexistent font 987654".into();
    text.size = 35.;
    text.weight = 700;
    text.italic = true;
    let colour_id = colour.id;
    let text_id = text.id;
    let changed = apply(&project, Command::UpdateColourStyle { style: colour });
    let changed = apply(&changed, Command::UpdateTextStyle { style: text });
    let live = compiler.compile_layout(changed.clone(), page, layout).unwrap();
    assert_eq!(live, CanvasDocument::for_editor_layout(&changed, page, layout).unwrap());
    assert_eq!(changed.pages[0].base_size().code().unwrap(), &authored);
    assert!(live.css.contains(&format!("--colour-{colour_id}:#334455;")));
    assert!(live.css.contains(&format!("--text-{text_id}-font-size:35px;")));
    assert!(live.css.contains(&format!(r#"--text-{text_id}-font-family:"Desegnos Archivo",sans-serif;"#)));
    assert!(live.css.contains(r#"@font-face{font-family:"Desegnos Archivo";src:url("assets/fonts/archivo.ttf");font-weight:700;font-style:italic;"#));
    assert!(live.assets.contains_key("assets/fonts/archivo.ttf"));
    assert!(live.css.contains(&custom));
    assert_eq!(direct_export_bundle(&changed, &[page]).unwrap().files["index.css"], live.css.as_bytes());
}

#[test]
fn newly_assigned_shared_color_has_a_css_default_for_both_inspector_and_model_slots() {
    use desegnos_core::{CanvasDocument, ColourStyle, ElementPatch, PageCode};

    for materialized in [true, false] {
        let mut project = project();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let mut layer = element(Uuid::new_v4(), ElementKind::Box, rect(10., 12., 100., 80.));
        layer.style.fill = Some("#eeeeee".into());
        let mut style = layer.style.clone();
        let id = layer.id;
        let new = ColourStyle { id: Uuid::new_v4(), name: "New".into(), value: "#583042".into() };
        let custom = ColourStyle { id: Uuid::new_v4(), name: "Custom".into(), value: "#135792".into() };
        let unused = ColourStyle { id: Uuid::new_v4(), name: "Unused".into(), value: "#2468ac".into() };
        let (new_id, custom_id, unused_id) = (new.id, custom.id, unused.id);
        let custom_css = format!(concat!(
            "\n:root{{--colour-{}:orange;}}\n.card{{color:var(--colour-{});}}",
            "\n.card::before{{content:'var(--colour-{})';}}\n/* var(--colour-{}) */\n",
        ), custom.id, custom.id, unused.id, unused.id);
        if materialized {
            project.pages[0].sizes[0].legacy_elements_mut().push(layer.clone());
            legacy_layout::seed_hybrid_sources(&mut project).unwrap();
            project.pages[0].sizes[0].code_mut().unwrap().css.push_str(&custom_css);
        } else {
            project.pages[0].sizes[0].replace_file_code(Some((PageCode {
                html: "<!doctype html><html><head></head><body><p class='card'>Keep</p></body></html>".into(),
                css: custom_css.clone(), js: String::new(),
            }).into()));
        }
        for shared in [new, custom, unused] {
            project = apply(&project, Command::AddColourStyle { style: shared });
        }
        style.references.fill = Some(new_id);
        let edited = if materialized {
            apply(&project, Command::UpdateElements {
                page_id: page, patches: vec![ElementPatch {
                    id, size_id: Some(size), style: Some(style), ..Default::default()
                }],
            })
        } else {
            layer.style = style;
            apply(&project, Command::InsertElements {
                page_id: page, size_id: Some(size), parent_id: None, index: 0,
                elements: vec![layer], picture_data_uri: None,
            })
        };
        let output = CanvasDocument::for_editor_layout(&edited, page, size).unwrap();
        assert!(output.css.contains(&format!("var(--colour-{new_id})")));
        assert!(output.css.contains(&format!("--colour-{new_id}:#583042;")));
        assert!(output.css.contains(&custom_css));
        assert_eq!(output.css.matches(&format!("--colour-{custom_id}:")).count(), 2);
        assert!(output.css.contains(&format!("--colour-{custom_id}:#135792;")));
        // The editing canvas has the project palette available before the
        // next inline-format selection is written. Website output emits
        // only used colour defaults; neither writes them into PageCode.
        assert!(output.css.contains(&format!("--colour-{unused_id}:#2468ac;")));
        let saved = edited.pages[0].base_size().code().unwrap();
        assert!(!saved.css.contains(&format!("--colour-{new_id}:")));
        assert!(!saved.css.contains(&format!("--colour-{unused_id}:")));
        let bundle=direct_export_bundle(&edited,&[page]).unwrap();
        let site=String::from_utf8_lossy(&bundle.files["index.css"]);
        assert!(site.contains(&format!("var(--colour-{new_id})")));
        assert!(site.contains("@layer desegnos-project-colour-defaults"));
        assert!(site.contains(&format!("--colour-{new_id}:#583042;")));
        assert!(site.contains(&custom_css));
        assert_eq!(site.matches(&format!("--colour-{custom_id}:")).count(),2);
        assert!(!site.contains(&format!("--colour-{unused_id}:")));
    }
}

#[test]
fn pinned_colour_swatch_links_native_and_authored_properties_including_font_tint_shadow_and_undo() {
    use desegnos_core::{
        CanvasDocument, ColorFilter, ColorFilterKind, ColourStyle, ElementPatch,
    };

    let mut project = project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();

    let swatch_a = ColourStyle {
        id: Uuid::new_v4(),
        name: "Brand A".into(),
        value: "#2266cc".into(),
    };
    let swatch_b = ColourStyle {
        id: Uuid::new_v4(),
        name: "Brand B (same hex)".into(),
        value: "#2266cc".into(),
    };
    let (id_a, id_b) = (swatch_a.id, swatch_b.id);

    // 1. Authored element (materialized into code) linked to swatch_a for fill, stroke,
    //    font colour, tint, and shadow.
    let mut authored_el = element(Uuid::new_v4(), ElementKind::Text, rect(10., 10., 220., 80.));
    authored_el.text = "Linked authored".into();
    let authored_id = authored_el.id;

    // 2. Native element linked to swatch_a for fill, stroke, text colour, tint, shadow.
    let mut native_el = element(Uuid::new_v4(), ElementKind::Text, rect(10., 110., 220., 80.));
    native_el.text = "Linked native".into();
    let native_id = native_el.id;

    // 3. Independent literal element with the same original hex (#2266cc) — must NOT change.
    let mut literal_el = element(Uuid::new_v4(), ElementKind::Text, rect(10., 210., 220., 80.));
    literal_el.text = "Literal hex".into();
    literal_el.style.fill = Some("#2266cc".into());
    literal_el.style.text_style.color = "#2266cc".into();
    literal_el.style.color_filter = Some(ColorFilter {
        kind: ColorFilterKind::tint_from_hex("#2266cc").unwrap(),
        strength: 0.5,
    });
    let literal_id = literal_el.id;

    // 4. Element linked to swatch_b (different pinned swatch with the same original hex) — must NOT change.
    let mut other_swatch_el = element(Uuid::new_v4(), ElementKind::Text, rect(10., 310., 220., 80.));
    other_swatch_el.text = "Other swatch".into();
    let other_id = other_swatch_el.id;

    project.pages[0].sizes[0].legacy_elements_mut().push(authored_el);
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();

    let mut session = Session::new(project).unwrap();
    // Add the remaining elements as native model layers via the real command entry point.
    let rev = session.project().revision;
    session
        .execute(
            rev,
            Command::InsertElements {
                page_id: page,
                parent_id: None,
                index: 1,
                elements: vec![native_el, literal_el, other_swatch_el],
                picture_data_uri: None,
                size_id: Some(size),
            },
        )
        .unwrap();
    let rev = session.project().revision;
    session
        .execute(rev, Command::AddColourStyle { style: swatch_a.clone() })
        .unwrap();
    let rev = session.project().revision;
    session
        .execute(rev, Command::AddColourStyle { style: swatch_b.clone() })
        .unwrap();

    // Link authored_el and native_el to swatch_a; link other_swatch_el to swatch_b;
    // link page background to swatch_a.
    let link_all = |mut style: desegnos_core::ElementStyle, style_id: Uuid, hex: &str| {
        style.fill = Some(hex.into());
        style.references.fill = Some(style_id);
        style.stroke.color = Some(hex.into());
        style.stroke.width = 2.0;
        style.references.stroke = Some(style_id);
        style.text_style.color = hex.into();
        style.references.text_colour = Some(style_id);
        style.color_filter = Some(ColorFilter {
            kind: ColorFilterKind::tint_from_hex(hex).unwrap(),
            strength: 0.75,
        });
        style.references.tint = Some(style_id);
        style.shadow.color = Some(hex.into());
        style.shadow.blur = 8.0;
        style.shadow.color_style = Some(style_id);
        style
    };

    let patches: Vec<ElementPatch> = [
        (authored_id, id_a),
        (native_id, id_a),
        (other_id, id_b),
    ]
    .into_iter()
    .map(|(el_id, sid)| {
        let base = session.project().element(el_id).unwrap().1.style.clone();
        ElementPatch {
            id: el_id,
            size_id: Some(size),
            style: Some(link_all(base, sid, "#2266cc")),
            ..Default::default()
        }
    })
    .collect();

    let rev = session.project().revision;
    session
        .execute(rev, Command::UpdateElements { page_id: page, patches })
        .unwrap();
    let rev = session.project().revision;
    session
        .execute(
            rev,
            Command::SetPageBackground {
                page_id: page,
                background: "#2266cc".into(),
                style_id: Some(id_a),
            },
        )
        .unwrap();

    // Save/reopen round-trip: links must survive JSON serialization and validation.
    let saved = serde_json::to_string(session.project()).unwrap();
    let reopened: desegnos_core::Project = serde_json::from_str(&saved).unwrap();
    reopened.validate().unwrap();
    assert_eq!(reopened.element(authored_id).unwrap().1.style.references.tint, Some(id_a));
    assert_eq!(reopened.element(authored_id).unwrap().1.style.shadow.color_style, Some(id_a));
    assert_eq!(reopened.styles.page_backgrounds.get(&page), Some(&id_a));

    // Edit swatch_a to #ee5511.
    let mut updated_a = swatch_a.clone();
    updated_a.value = "#ee5511".into();
    let rev = session.project().revision;
    session
        .execute(rev, Command::UpdateColourStyle { style: updated_a })
        .unwrap();

    let after = session.project();
    assert_eq!(after.pages[0].background, "#ee5511");

    let resolved = desegnos_core::resolve_layout_elements(after, &after.pages[0], size);
    let find_resolved = |id: Uuid| resolved.iter().find(|e| e.id == id).unwrap();

    for linked_id in [authored_id, native_id] {
        let el = find_resolved(linked_id);
        assert_eq!(el.style.fill.as_deref(), Some("#ee5511"));
        assert_eq!(el.style.stroke.color.as_deref(), Some("#ee5511"));
        assert_eq!(el.style.text_style.color, "#ee5511");
        assert_eq!(
            el.style.color_filter.and_then(|f| f.kind.tint_hex()).as_deref(),
            Some("#ee5511")
        );
        assert_eq!(el.style.shadow.color.as_deref(), Some("#ee5511"));
    }

    // Independent literal hex and other equal-hex pinned swatch must NOT change.
    let literal_after = find_resolved(literal_id);
    assert_eq!(literal_after.style.fill.as_deref(), Some("#2266cc"));
    assert_eq!(literal_after.style.text_style.color, "#2266cc");
    assert_eq!(
        literal_after.style.color_filter.and_then(|f| f.kind.tint_hex()).as_deref(),
        Some("#2266cc")
    );
    let other_after = find_resolved(other_id);
    assert_eq!(other_after.style.fill.as_deref(), Some("#2266cc"));
    assert_eq!(other_after.style.text_style.color, "#2266cc");
    assert_eq!(
        other_after.style.color_filter.and_then(|f| f.kind.tint_hex()).as_deref(),
        Some("#2266cc")
    );
    assert_eq!(other_after.style.shadow.color.as_deref(), Some("#2266cc"));

    // Canvas and Export both reflect the updated swatch (including SVG tint defs and --colour-A).
    let canvas_doc = CanvasDocument::for_editor_layout(after, page, size).unwrap();
    assert!(canvas_doc.css.contains(&format!("--colour-{id_a}:#ee5511;")));
    assert!(canvas_doc.css.contains(&format!("--colour-{id_b}:#2266cc;")));
    assert!(canvas_doc.html.contains("desegnos-tint-ee5511ff-"));
    assert!(canvas_doc.css.contains("url(#desegnos-tint-ee5511ff-"));
    let bundle = direct_export_bundle(after, &[page]).unwrap();
    let export_css = std::str::from_utf8(&bundle.files["index.css"]).unwrap();
    let export_html = std::str::from_utf8(&bundle.files["index.html"]).unwrap();
    assert!(export_css.contains(&format!("--colour-{id_a}:#ee5511;")));
    assert!(export_html.contains("desegnos-tint-ee5511ff-"));

    // One Undo of the swatch edit restores ALL linked uses (native, authored, tint, background).
    session.undo().unwrap();
    let undone = session.project();
    assert_eq!(undone.pages[0].background, "#2266cc");
    let resolved_undone = desegnos_core::resolve_layout_elements(undone, &undone.pages[0], size);
    for linked_id in [authored_id, native_id] {
        let el = resolved_undone.iter().find(|e| e.id == linked_id).unwrap();
        assert_eq!(el.style.fill.as_deref(), Some("#2266cc"));
        assert_eq!(el.style.text_style.color, "#2266cc");
        assert_eq!(
            el.style.color_filter.and_then(|f| f.kind.tint_hex()).as_deref(),
            Some("#2266cc")
        );
        assert_eq!(el.style.shadow.color.as_deref(), Some("#2266cc"));
    }
    let undone_canvas = CanvasDocument::for_editor_layout(undone, page, size).unwrap();
    assert!(undone_canvas.css.contains(&format!("--colour-{id_a}:#2266cc;")));
    assert!(undone_canvas.html.contains("desegnos-tint-2266ccff-"));
    assert!(!undone_canvas.html.contains("desegnos-tint-ee5511ff-"));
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
            size: desegnos_core::StoredPageSize {
                elements: Default::default(),
                code: None,
                id: Uuid::new_v4(),
                label: "Desktop".into(),
                width: 640,
                height: 480,
                kind: BoundaryKind::Page,
                x: 2000.0,
                y: 0.0,
            }.into(),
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
    assert!(!page.base_size().elements().is_empty());
    let boxed = page
        .base_size()
        .elements()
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
    assert_eq!(again.pages[0].base_size().elements()[0].id, page.base_size().elements()[0].id);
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
                native_artwork: BTreeMap::new(),
                pages: imported.pages,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: BTreeMap::new(), document_source: false,
            },
        )
        .unwrap();
    assert_eq!(session.history().position, before + 1);
    assert_eq!(session.project().pages.len(), 2);
    session.undo().unwrap();
    assert_eq!(session.project().pages.len(), 1);
}

#[test]
fn ordinary_import_writes_only_new_source_layouts_when_existing_artwork_is_legacy() {
    let original=project();
    let mut desktop=import_website_capture();
    desktop.width=1440.;
    let mut phone=desktop.clone();
    phone.width=390.;
    phone.nodes[0].rect.width=390.;
    phone.nodes[0].children[0].text=Some("Phone headline".into());
    let image_url = "https://example.test/phone.svg";
    let mut image = node("img", rect(40., 105., 110., 90.), styles(""), vec![]);
    image.src = Some(image_url.into());
    phone.nodes[0].children.push(image);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="110" height="90"><rect width="110" height="90" fill="red"/></svg>"#;
    let (picture, uri) = Project::prepare_picture_bytes("image/svg+xml", svg, 1440).unwrap();
    let pictures = BTreeMap::from([(picture, uri)]);
    let picture_ids = BTreeMap::from([(image_url.into(), picture)]);
    let captures = [desktop, phone];
    let legacy = import_website(&captures, &picture_ids, &original).unwrap();
    let comparison = original.apply(original.revision, Command::ImportWebsite {
        pages: legacy.pages,
        native_artwork: BTreeMap::new(),
        reference: legacy.reference,
        pointers: legacy.pointers,
        pictures: pictures.clone(),
        document_source: true,
    }).unwrap();
    let (imported, artwork) = desegnos_core::import_website_document(&captures, &picture_ids, &original).unwrap();
    assert_eq!(artwork.len(), 2);
    assert!(imported.pages.iter().flat_map(|page| &page.sizes).all(|layout| layout.document_source().is_some()));
    let imported_page=imported.pages[0].id;
    let mut session=Session::new(original.clone()).unwrap();
    session.execute(session.project().revision,Command::ImportWebsite {
        native_artwork: artwork,
        pages:imported.pages,reference:imported.reference,pointers:imported.pointers,
        pictures,document_source:true,
    }).unwrap();
    let next=session.project();
    assert_eq!(next.pages[0],original.pages[0]);
    let imported=next.page(imported_page).unwrap();
    assert_eq!(imported.sizes.len(),2);
    for layout in &imported.sizes {
        let render = |project| desegnos_core::CanvasDocument::for_editor_layout(project, imported_page, layout.id).unwrap();
        assert_eq!(render(next), render(&comparison));
    }
    let desktop=imported.sizes.iter().find(|layout| layout.width==1440).unwrap();
    let phone=imported.sizes.iter().find(|layout| layout.width==390).unwrap();
    let desktop_code=desktop.document_source().unwrap();
    let phone_code=phone.document_source().unwrap();
    assert!(!desktop_code.html.contains("Phone headline"));
    assert!(phone_code.html.contains("Phone headline"));
    let phone_asset = format!("assets/{}.svg", picture.simple());
    assert!(!desktop_code.html.contains(&phone_asset));
    assert!(phone_code.html.contains(&phone_asset));
    assert_eq!(next.picture_bytes(picture).unwrap().1, svg);
    assert!(desktop_code.html.contains("Hello imported site"));
    let desktop_ids: BTreeSet<_>=desktop_code.layer_index().unwrap().document_order().iter().copied().collect();
    let phone_ids: BTreeSet<_>=phone_code.layer_index().unwrap().document_order().iter().copied().collect();
    assert!(!desktop_ids.is_empty() && !phone_ids.is_empty() && desktop_ids.is_disjoint(&phone_ids));
    assert!(next.pointers.iter().all(|pointer| !pointer.is_broken(next)));
    session.undo().unwrap();
    assert_eq!(session.project().pages,original.pages);
    assert_eq!(session.project().pointers,original.pointers);
    assert_eq!(session.project().reference,original.reference);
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
            native_artwork: BTreeMap::new(),
            pages: imported.pages,
            reference: imported.reference,
            pointers: imported.pointers,
            pictures: BTreeMap::new(), document_source: false,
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
        let text = find(&size.elements()).expect("the captured paragraph survives");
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
    let to_about = link(&imported.pages[0].base_size().elements()).expect("the home page keeps its link");
    let to_home = link(&imported.pages[1].base_size().elements()).expect("the about page keeps its link");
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
    let to_p002 = link(&imported.pages[0].base_size().elements()).expect("the home link is kept");
    let to_main = link(&imported.pages[2].base_size().elements()).expect("the page link is kept");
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
    let link = link(&imported.pages[0].base_size().elements()).expect("the home link is kept");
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
    let social = link(&imported.pages[0].base_size().elements()).expect("the social link is kept");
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
    all(&imported.pages[0].base_size().elements(), (0.0, 0.0), &mut placed);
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
                native_artwork: BTreeMap::new(),
                pages: imported.pages,
                reference: imported.reference,
                pointers: imported.pointers,
                pictures: BTreeMap::new(), document_source: false,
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
        if boundary {
            assert!(js.contains(&format!(
                "if (!document.querySelector('body[data-desegnos-page=\"{page}\"], main[data-desegnos-id=\"{page}\"]')) return;"
            )));
        } else {
            assert!(js.contains("if (!document.querySelector('[data-desegnos-id="));
        }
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
        project.pages[0].sizes[0].legacy_elements_mut().push(sibling);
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
    page.sizes[0].replace_file_code(Some((desegnos_core::PageCode {
        html: "<main>Authored card</main>".into(),
        css: "main { display: grid; }".into(),
        js: "document.body.classList.add('card');".into(),
    }).into()));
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

#[test]
fn multi_format_project_exports_web_slide_and_social_with_tokens_and_master_chrome() {
    let mut project = Project::new(
        "Multi-format Brand".into(),
        Viewport {
            width: 1280,
            height: 800,
        },
        Appearance::Light,
    )
    .unwrap();
    let home_id = project.home_page_id;
    let home_size_id = project.pages[0].base_size_id();
    project.styles.colours.push(desegnos_core::ColourStyle {
        id: Uuid::new_v4(),
        name: "Brand Primary".into(),
        value: "#2563eb".into(),
    });
    project.styles.tokens.spacing.push(desegnos_core::TokenEntry {
        id: Uuid::new_v4(),
        name: "Space MD".into(),
        value: "24px".into(),
    });
    project.styles.tokens.dark_colours.push(desegnos_core::ColourStyle {
        id: Uuid::new_v4(),
        name: "Brand Primary".into(),
        value: "#93c5fd".into(),
    });
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: "<main class=\"hero\">Brand Site</main>".into(),
            css: ".hero { color: var(--token-brand-primary); padding: var(--token-space-md); }"
                .into(),
            js: String::new(),
        }
        .into(),
    ));

    // Add a Master Slide and adapt Home into a Slide and a 1080x1080 Social Image.
    let master_id = Uuid::new_v4();
    let master_size_id = Uuid::new_v4();
    let mut footer = element(
        Uuid::new_v4(),
        ElementKind::Text,
        rect(40.0, 1020.0, 300.0, 32.0),
    );
    footer.text = "Desegnos Master Footer".into();
    let master_page = desegnos_core::Page {
        id: master_id,
        name: "Master".into(),
        path: "/master".into(),
        output: OutputType::Slide,
        included: true,
        background: "#ffffff".into(),
        appearance: None,
        sizes: vec![desegnos_core::StoredPageSize {
            id: master_size_id,
            label: "Slide 16:9".into(),
            width: 1920,
            height: 1080,
            x: 1500.0,
            y: 0.0,
            kind: desegnos_core::BoundaryKind::Screen,
            elements: vec![footer].into(),
            code: None,
        }.into()]
        .into(),
    };
    project.pages.push(master_page);
    project.styles.slide_deck.master_page_id = Some(master_id);
    project.styles.slide_deck.show_slide_numbers = true;

    let slide_id = Uuid::new_v4();
    let slide_page = desegnos_core::Page {
        id: slide_id,
        name: "Launch Slide".into(),
        path: "/launch-slide".into(),
        output: OutputType::Slide,
        included: true,
        background: "#ffffff".into(),
        appearance: None,
        sizes: vec![desegnos_core::StoredPageSize {
            id: Uuid::new_v4(),
            label: "Slide 16:9".into(),
            width: 1920,
            height: 1080,
            x: 3600.0,
            y: 0.0,
            kind: desegnos_core::BoundaryKind::Screen,
            elements: Default::default(),
            code: None,
        }.into()]
        .into(),
    };
    project = apply(
        &project,
        Command::AdaptBoundaryToOutput {
            source_page_id: home_id,
            source_size_id: home_size_id,
            page: slide_page,
            selected_element_ids: vec![],
        },
    );

    let social_id = Uuid::new_v4();
    let social_page = desegnos_core::Page {
        id: social_id,
        name: "Launch Social".into(),
        path: "/launch-social".into(),
        output: OutputType::Image,
        included: true,
        background: "#ffffff".into(),
        appearance: None,
        sizes: vec![desegnos_core::StoredPageSize {
            id: Uuid::new_v4(),
            label: "Social 1080×1080".into(),
            width: 1080,
            height: 1080,
            x: 5700.0,
            y: 0.0,
            kind: desegnos_core::BoundaryKind::Screen,
            elements: Default::default(),
            code: None,
        }.into()]
        .into(),
    };
    project = apply(
        &project,
        Command::AdaptBoundaryToOutput {
            source_page_id: home_id,
            source_size_id: home_size_id,
            page: social_page,
            selected_element_ids: vec![],
        },
    );

    // Live CEF CanvasDocuments for all three formats receive live :root tokens + dark overrides.
    for id in [home_id, slide_id, social_id] {
        let doc = desegnos_core::CanvasDocument::for_page(&project, id).unwrap();
        assert!(doc.css.contains("--token-brand-primary:#2563eb;"), "missing colour token for {id}");
        assert!(doc.css.contains("--token-space-md:24px;"), "missing spacing token for {id}");
        assert!(
            doc.css.contains("@media (prefers-color-scheme: dark)")
                && doc.css.contains("--token-brand-primary:#93c5fd;"),
            "missing dark token for {id}"
        );
    }

    // Export bundle produces website + slides.pdf + 1080x1080 social PNG.
    let bundle = direct_export_bundle(&project, &[]).unwrap();
    let css = std::str::from_utf8(bundle.files.get("index.css").expect("web css")).unwrap();
    assert!(css.contains("--token-brand-primary:#2563eb;"));
    assert!(css.contains("--token-space-md:24px;"));

    let pdf = bundle.files.get("slides.pdf").expect("slides pdf");
    assert!(pdf.starts_with(b"%PDF-1."));
    assert!(pdf.windows(b"/Type /Page".len()).count() >= 2);

    let social_png = bundle
        .files
        .iter()
        .find(|(name, _)| name.ends_with(".png"))
        .map(|(_, bytes)| bytes)
        .expect("social png");
    assert!(social_png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let width = u32::from_be_bytes(social_png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(social_png[20..24].try_into().unwrap());
    assert_eq!((width, height), (1080, 1080));

    // Mixed export accepts a browser-rendered companion Social SVG alongside the PNG.
    let plan = plan_export(&project, &[home_id, master_id, slide_id, social_id], Uuid::new_v4())
        .unwrap();
    let social_plan = plan
        .pages
        .iter()
        .find(|p| p.page_id == social_id)
        .expect("social plan");
    let social_svg_name = social_plan.companion_file.as_ref().expect("social svg plan");
    let rendered = BTreeMap::from([
        (social_plan.file.clone(), social_png.clone()),
        (
            social_svg_name.clone(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1080\" height=\"1080\"></svg>"
                .to_vec(),
        ),
    ]);
    let mixed =
        desegnos_core::direct_export_bundle_with_rendered(&project, &plan, rendered).unwrap();
    assert!(
        mixed.files.contains_key(social_svg_name),
        "mixed export omitted companion Social SVG {social_svg_name}"
    );
}

#[test]
fn selected_layer_cross_output_adaptation_copies_only_selected_subtree() {
    let mut project = Project::new(
        "Selection Adapt".into(),
        Viewport {
            width: 1280,
            height: 800,
        },
        Appearance::Light,
    )
    .unwrap();
    let home_id = project.home_page_id;
    let home_size_id = project.pages[0].base_size_id();
    let mut button = element(
        Uuid::new_v4(),
        ElementKind::Button,
        rect(40.0, 40.0, 200.0, 48.0),
    );
    button.text = "Selected CTA".into();
    let button_id = button.id;
    let mut footer = element(
        Uuid::new_v4(),
        ElementKind::Text,
        rect(40.0, 720.0, 400.0, 32.0),
    );
    footer.text = "Unrelated Footer".into();
    let footer_id = footer.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![button, footer].into());
    let mut code = desegnos_core::generate_layout_code(&project, home_id, home_size_id).unwrap();
    code.html = code.html.replace(
        "</body>",
        "<footer class=\"custom-footer\">Unrelated custom HTML footer</footer></body>",
    );
    project.pages[0].sizes[0].replace_file_code(Some(code.into()));

    let slide_id = Uuid::new_v4();
    let slide_page = desegnos_core::Page {
        id: slide_id,
        name: "CTA Slide".into(),
        path: "/cta-slide".into(),
        output: OutputType::Slide,
        included: true,
        background: "#ffffff".into(),
        appearance: None,
        sizes: vec![desegnos_core::StoredPageSize {
            id: Uuid::new_v4(),
            label: "Slide 16:9".into(),
            width: 1920,
            height: 1080,
            x: 1500.0,
            y: 0.0,
            kind: desegnos_core::BoundaryKind::Screen,
            elements: Default::default(),
            code: None,
        }.into()]
        .into(),
    };
    let adapted = apply(
        &project,
        Command::AdaptBoundaryToOutput {
            source_page_id: home_id,
            source_size_id: home_size_id,
            page: slide_page,
            selected_element_ids: vec![button_id],
        },
    );
    let slide = adapted.page(slide_id).unwrap();
    assert_eq!(slide.sizes[0].elements().len(), 1);
    assert_eq!(slide.sizes[0].elements()[0].text, "Selected CTA");
    let slide_html = &slide.sizes[0].code().unwrap().html;
    assert!(slide_html.contains("Selected CTA"));
    assert!(!slide_html.contains("Unrelated Footer"));
    assert!(
        !slide_html.contains("Unrelated custom HTML footer"),
        "unhooked custom HTML footer leaked into adapted slide:\n{slide_html}"
    );
    // Source remains untouched.
    assert_eq!(adapted.pages[0].sizes[0].elements().len(), 2);
    assert!(
        adapted.pages[0].sizes[0]
            .elements()
            .iter()
            .any(|el| el.id == footer_id)
    );
}

#[test]
fn code_backed_linked_card_slot_override_updates_live_canvas_document() {
    let mut project = Project::new(
        "Code-backed Linked Card".into(),
        Viewport {
            width: 1280,
            height: 800,
        },
        Appearance::Light,
    )
    .unwrap();
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    let def_id = Uuid::new_v4();
    let mut card = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 0.0, 320.0, 180.0));
    let mut slot = element(Uuid::new_v4(), ElementKind::Text, rect(16.0, 16.0, 280.0, 32.0));
    slot.name = Some("Headline".into());
    slot.text = "Master text".into();
    let slot_id = slot.id;
    card.children = vec![slot];
    project.linked.insert(
        def_id,
        desegnos_core::LinkedDefinition {
            id: def_id,
            name: "Card".into(),
            master: card,
        },
    );

    let mut instance = element(Uuid::new_v4(), ElementKind::Box, rect(40.0, 40.0, 320.0, 180.0));
    instance.link = Some(def_id);
    let instance_id = instance.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![instance].into());

    // Set initial slot override, then materialize layout code (same path as Code -> Format).
    let mut initial = desegnos_core::ComponentOverrides::default();
    initial.children.insert(
        slot_id,
        desegnos_core::SlotOverride {
            text: Some("Instance override".into()),
            ..Default::default()
        },
    );
    project = apply(
        &project,
        Command::SetComponentOverrides {
            page_id,
            size_id,
            element_id: instance_id,
            overrides: initial,
            picture_data_uri: None,
            slot_id: None,
        },
    );
    let materialized = desegnos_core::generate_layout_code(&project, page_id, size_id).unwrap();
    project = apply(
        &project,
        Command::SetLayoutCode {
            page_id,
            size_id,
            code: materialized,
        },
    );
    let before = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
    assert!(before.html.contains("Instance override"));

    // Update the slot override after materialization; live CanvasDocument must reflect new text.
    let mut updated = desegnos_core::ComponentOverrides::default();
    updated.children.insert(
        slot_id,
        desegnos_core::SlotOverride {
            text: Some("Updated slot text.".into()),
            ..Default::default()
        },
    );
    project = apply(
        &project,
        Command::SetComponentOverrides {
            page_id,
            size_id,
            element_id: instance_id,
            overrides: updated,
            picture_data_uri: None,
            slot_id: None,
        },
    );
    let after = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
    assert!(
        after.html.contains("Updated slot text."),
        "CanvasDocument HTML did not refresh slot override:\n{}",
        after.html
    );
    assert!(!after.html.contains("Instance override"));

    // Mutate master fill and add a new child after Code -> Format; both must appear live.
    let master = &mut project.linked.get_mut(&def_id).unwrap().master;
    master.style.fill = Some("#123456".into());
    let mut badge = element(Uuid::new_v4(), ElementKind::Text, rect(16.0, 64.0, 200.0, 28.0));
    badge.text = "New master badge".into();
    master.children.push(badge);

    let after_master = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
    assert!(
        after_master.html.contains("New master badge"),
        "CanvasDocument HTML missing newly added master child:\n{}",
        after_master.html
    );
    assert!(
        after_master.css.contains("#123456"),
        "CanvasDocument CSS missing updated master fill:\n{}",
        after_master.css
    );

    // Adding a URL to an unlinked button on a materialized page must emit an <a href="..."> link.
    let mut unlinked_btn = element(
        Uuid::new_v4(),
        ElementKind::Button,
        rect(40.0, 260.0, 180.0, 44.0),
    );
    unlinked_btn.text = "Visit Docs".into();
    let btn_id = unlinked_btn.id;
    let mut els = project.pages[0].sizes[0].elements().to_vec();
    els.push(unlinked_btn);
    project.pages[0].sizes[0].replace_legacy_elements(els.into());
    project.pages[0].sizes[0].replace_file_code(None);
    let rematerialized = desegnos_core::generate_layout_code(&project, page_id, size_id).unwrap();
    assert!(rematerialized.html.contains("<button"));
    project = apply(
        &project,
        Command::SetLayoutCode {
            page_id,
            size_id,
            code: rematerialized,
        },
    );
    project = apply(
        &project,
        Command::UpdateElements {
            page_id,
            patches: vec![desegnos_core::ElementPatch {
                id: btn_id,
                url: Some(Some("https://example.com/docs".into())),
                ..Default::default()
            }],
        },
    );
    let with_link = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
    assert!(
        with_link.html.contains("<a ")
            && with_link.html.contains("href=\"https://example.com/docs\""),
        "Unlinked button with URL did not render as <a href=...:\n{}",
        with_link.html
    );
}

#[test]
fn vector_gradient_alpha_stops_non_square_angles_and_unclipped_rotated_exports() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();

    // 1. Transparent stop gradient must emit valid stop-opacity="0" and transparent bottom PNG pixels.
    let mut fade = element(
        Uuid::new_v4(),
        ElementKind::Box,
        rect(20.0, 20.0, 120.0, 100.0),
    );
    fade.style.fill = Some("linear-gradient(180deg, #0d99ff 0%, transparent 100%)".into());
    let fade_id = fade.id;

    // 2. Non-square 400x100 gradient at 135deg must use userSpaceOnUse CSS gradient-line geometry.
    let mut wide = element(
        Uuid::new_v4(),
        ElementKind::Box,
        rect(20.0, 150.0, 400.0, 100.0),
    );
    wide.style.fill = Some("linear-gradient(135deg, #ff0000 0%, #0000ff 100%)".into());
    let wide_id = wide.id;

    // 3. Tall 100x400 gradient at 135deg.
    let mut tall = element(
        Uuid::new_v4(),
        ElementKind::Box,
        rect(460.0, 20.0, 100.0, 400.0),
    );
    tall.style.fill = Some("linear-gradient(135deg, #ff0000 0%, #0000ff 100%)".into());
    let tall_id = tall.id;

    // 4. Rotated 15deg button with offset drop shadow and blur exported at 1x and 2x without clipping.
    let mut rotated = element(
        Uuid::new_v4(),
        ElementKind::Box,
        rect(100.0, 300.0, 200.0, 80.0),
    );
    rotated.rotation = 15.0;
    rotated.style.fill = Some("#1f2937".into());
    rotated.style.layer_blur = 6.0;
    rotated.style.shadow = desegnos_core::ElementShadow {
        x: 0.0,
        y: 12.0,
        blur: 24.0,
        spread: 0.0,
        inset: false,
        color: Some("#00000059".into()),
        color_style: None,
    };
    let rotated_id = rotated.id;

    project.pages[0].sizes[0].replace_legacy_elements(vec![fade, wide, tall, rotated].into());

    let fade_svg = desegnos_core::element_svg(&project, page_id, size_id, fade_id).unwrap();
    assert!(!fade_svg.contains("rgba("), "SVG stop-color must never emit rgba(): {fade_svg}");
    assert!(fade_svg.contains("stop-color=\"#0d99ff\""), "{fade_svg}");
    assert!(
        fade_svg.contains("stop-color=\"#0d99ff\" stop-opacity=\"0\""),
        "transparent stop must preserve adjacent hue with stop-opacity=\"0\": {fade_svg}"
    );
    let fade_png = desegnos_core::element_png(&project, page_id, size_id, fade_id, 1).unwrap();
    let fade_img = image::load_from_memory(&fade_png).unwrap().to_rgba8();
    let top_px = fade_img.get_pixel(60, 0).0;
    let mid_px = fade_img.get_pixel(60, 50).0;
    let bot_px = fade_img.get_pixel(60, 99).0;
    assert!(top_px[2] > 240 && top_px[3] > 240, "expected solid blue at top: {top_px:?}");
    // Premultiplied fade to transparent keeps straight #0d99ff hue at ~50% alpha (no dark gray shift).
    assert!(
        mid_px[2] > 240 && (i16::from(mid_px[1]) - 153).abs() <= 4 && (i16::from(mid_px[3]) - 127).abs() <= 6,
        "expected un-darkened #0d99ff at ~50% alpha in midpoint, got {mid_px:?}"
    );
    assert!(bot_px[3] < 10, "expected transparent bottom row: {bot_px:?}");

    let wide_svg = desegnos_core::element_svg(&project, page_id, size_id, wide_id).unwrap();
    assert!(wide_svg.contains("gradientUnits=\"userSpaceOnUse\""), "{wide_svg}");
    assert!(
        wide_svg.contains("x1=\"75.000\" y1=\"-75.000\" x2=\"325.000\" y2=\"175.000\""),
        "400x100 135deg gradient line must hit exact CSS endpoints (75,-75)->(325,175): {wide_svg}"
    );
    let wide_png = desegnos_core::element_png(&project, page_id, size_id, wide_id, 1).unwrap();
    let wide_img = image::load_from_memory(&wide_png).unwrap().to_rgba8();
    let tl = wide_img.get_pixel(0, 0).0;
    let br = wide_img.get_pixel(399, 99).0;
    // Along true 135deg gradient, pixels along x + y = 100 share the same projection ratio (100/500 = 20% blue).
    let diag_a = wide_img.get_pixel(100, 0).0;
    let diag_b = wide_img.get_pixel(0, 99).0;
    assert!(tl[0] > 245 && tl[2] < 10, "wide top-left should be red: {tl:?}");
    assert!(br[2] > 245 && br[0] < 10, "wide bottom-right should be blue: {br:?}");
    assert!((i16::from(diag_a[2]) - i16::from(diag_b[2])).abs() <= 6, "45/135deg diagonal iso-line mismatch: {diag_a:?} vs {diag_b:?}");

    let tall_svg = desegnos_core::element_svg(&project, page_id, size_id, tall_id).unwrap();
    assert!(
        tall_svg.contains("x1=\"-75.000\" y1=\"75.000\" x2=\"175.000\" y2=\"325.000\""),
        "100x400 135deg gradient line must hit (-75,75)->(175,325): {tall_svg}"
    );

    let rot_svg1 = desegnos_core::element_svg_scaled(&project, page_id, size_id, rotated_id, 1).unwrap();
    let rot_png1 = desegnos_core::element_png(&project, page_id, size_id, rotated_id, 1).unwrap();
    let rot_png2 = desegnos_core::element_png(&project, page_id, size_id, rotated_id, 2).unwrap();
    let img1 = image::load_from_memory(&rot_png1).unwrap().to_rgba8();
    let img2 = image::load_from_memory(&rot_png2).unwrap().to_rgba8();
    assert!(img1.width() > 214 && img1.height() > 140, "expected padded rotated+shadow width/height, got {}x{} ({rot_svg1})", img1.width(), img1.height());
    assert_eq!((img2.width(), img2.height()), (img1.width() * 2, img1.height() * 2));
    for x in 0..img1.width() {
        assert_eq!(img1.get_pixel(x, 0).0[3], 0, "top edge pixel at x={x} must not clip");
        assert_eq!(img1.get_pixel(x, img1.height() - 1).0[3], 0, "bottom edge pixel at x={x} must not clip");
    }
    for y in 0..img1.height() {
        assert_eq!(img1.get_pixel(0, y).0[3], 0, "left edge pixel at y={y} must not clip");
        assert_eq!(img1.get_pixel(img1.width() - 1, y).0[3], 0, "right edge pixel at y={y} must not clip");
    }
}

#[test]
fn unsupported_conic_and_layered_gradients_do_not_clobber_fill_and_survive_unrelated_edits() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();
    let mut conic = element(Uuid::new_v4(), ElementKind::Box, rect(20.0, 20.0, 120.0, 80.0));
    let mut layered = element(Uuid::new_v4(), ElementKind::Box, rect(180.0, 20.0, 120.0, 80.0));
    conic.style.fill = None;
    layered.style.fill = None;
    let (conic_id, layered_id) = (conic.id, layered.id);
    project.pages[0].sizes[0].replace_legacy_elements(vec![conic, layered].into());
    let original_css = format!(
        ".conic-box {{ background: conic-gradient(#ff0000, #0000ff); opacity: 1; }}\n\
         .layered-box {{ background-image: linear-gradient(90deg, #ff0000, #00ff00), radial-gradient(circle, #0000ff, transparent); opacity: 1; }}\n"
    );
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                "<div class=\"conic-box\" data-d=\"{conic_id}\"></div>\
                 <div class=\"layered-box\" data-d=\"{layered_id}\"></div>"
            ),
            css: original_css,
            js: String::new(),
        }
        .into(),
    ));

    let mut session = desegnos_core::Session::new(project).unwrap();
    let code = session.project().pages[0].sizes[0].code().unwrap();
    let synced_conic = desegnos_core::resolve_element_style_from_shared_code_for_width(
        code,
        conic_id,
        &session.project().element(conic_id).unwrap().1.style,
        1280.0,
    );
    assert_eq!(synced_conic.fill, None, "conic-gradient must not clobber style.fill with #ff0000");

    // Re-applying source must preserve the inspector's unsupported fill state
    // without writing a second ElementStyle model after document conversion.
    let reloaded_code = (**code).clone();
    session
        .execute(
            session.project().revision,
            Command::SetLayoutCode {
                page_id,
                size_id,
                code: reloaded_code,
            },
        )
        .unwrap();
    let read_style = |project: &desegnos_core::Project, id| {
        if project.pages[0].sizes[0].document_source().is_some() {
            desegnos_core::document_layer_projection(project, page_id, size_id, id).unwrap().style
        } else {
            project.element(id).unwrap().1.style.clone()
        }
    };
    assert_eq!(
        read_style(session.project(),conic_id).fill,
        None,
        "Source editing must not overwrite conic-gradient with #ff0000"
    );
    assert_eq!(
        read_style(session.project(),layered_id).fill,
        None,
        "Source editing must not overwrite layered gradient with #ff0000"
    );

    let mut next_style = read_style(session.project(),conic_id);
    next_style.opacity = 0.65;
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id,
                patches: vec![desegnos_core::ElementPatch {
                    id: conic_id,
                    style: Some(next_style),
                    ..Default::default()
                }],
            },
        )
        .unwrap();

    let updated_css = &session.project().pages[0].sizes[0].code().unwrap().css;
    assert!(
        updated_css.contains("conic-gradient(#ff0000, #0000ff)"),
        "unrelated opacity edit must preserve conic-gradient: {updated_css}"
    );
    assert!(
        updated_css.contains("linear-gradient(90deg, #ff0000, #00ff00), radial-gradient(circle, #0000ff, transparent)"),
        "unrelated edit must preserve layered gradient: {updated_css}"
    );
    let after_edit = read_style(session.project(),conic_id);
    assert_eq!(after_edit.fill, None);
    assert!((after_edit.opacity - 0.65).abs() < 1e-4);
}

#[test]
fn corner_keyword_gradients_match_chromium_on_wide_tall_and_square_boxes() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();

    let mut wide = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 0.0, 400.0, 100.0));
    wide.style.fill = Some("linear-gradient(to bottom right, red, blue)".into());
    let mut tall = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 120.0, 100.0, 400.0));
    tall.style.fill = Some("linear-gradient(to bottom right, red, #0000ff80)".into());
    let mut square = element(Uuid::new_v4(), ElementKind::Box, rect(120.0, 120.0, 200.0, 200.0));
    square.style.fill = Some("linear-gradient(to bottom right, red, blue)".into());
    let (wide_id, tall_id, sq_id) = (wide.id, tall.id, square.id);
    project.pages[0].sizes[0].replace_legacy_elements(vec![wide, tall, square].into());

    // Wide 400x100 `to bottom right` must match Chromium: (90,40) ~ RGB(174,0,80), (310,60) ~ RGB(79,0,176).
    let wide_png = desegnos_core::element_png(&project, page_id, size_id, wide_id, 1).unwrap();
    let wide_img = image::load_from_memory(&wide_png).unwrap().to_rgba8();
    let p_left = wide_img.get_pixel(90, 40).0;
    let p_right = wide_img.get_pixel(310, 60).0;
    assert!(
        (i16::from(p_left[0]) - 174).abs() <= 4 && (i16::from(p_left[2]) - 80).abs() <= 4,
        "wide corner gradient at (90,40) expected ~RGB(174,0,80), got {p_left:?}"
    );
    assert!(
        (i16::from(p_right[0]) - 79).abs() <= 4 && (i16::from(p_right[2]) - 176).abs() <= 4,
        "wide corner gradient at (310,60) expected ~RGB(79,0,176), got {p_right:?}"
    );

    // Tall 100x400 with partial-alpha end stop: SVG must emit stop-opacity and (40, 90) reflects transposed aspect ratio.
    let tall_svg = desegnos_core::element_svg(&project, page_id, size_id, tall_id).unwrap();
    assert!(!tall_svg.contains("rgba("), "{tall_svg}");
    assert!(tall_svg.contains("stop-opacity=\"0.502\""), "{tall_svg}");
    let tall_png = desegnos_core::element_png(&project, page_id, size_id, tall_id, 1).unwrap();
    let tall_img = image::load_from_memory(&tall_png).unwrap().to_rgba8();
    assert!(tall_img.get_pixel(99, 399).0[3] < 140, "expected partial alpha at bottom-right");

    // Square 200x200 `to bottom right` coincides with 135deg diagonal.
    let sq_png = desegnos_core::element_png(&project, page_id, size_id, sq_id, 1).unwrap();
    let sq_img = image::load_from_memory(&sq_png).unwrap().to_rgba8();
    let mid = sq_img.get_pixel(100, 100).0;
    assert!((i16::from(mid[0]) - i16::from(mid[2])).abs() <= 4, "center of square should be balanced purple: {mid:?}");
}

#[test]
fn unequal_alpha_gradient_stops_match_css_premultiplied_interpolation() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();

    let mut unequal = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 0.0, 400.0, 100.0));
    unequal.style.fill = Some("linear-gradient(to bottom right, red, rgba(0,0,255,.5))".into());

    let mut equal = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 120.0, 400.0, 100.0));
    equal.style.fill =
        Some("linear-gradient(to bottom right, rgba(255,0,0,.5), rgba(0,0,255,.5))".into());

    let mut via_transparent =
        element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 240.0, 200.0, 40.0));
    via_transparent.style.fill =
        Some("linear-gradient(90deg, #ff0000 0%, transparent 50%, #0000ff 100%)".into());

    let (unequal_id, equal_id, via_id) = (unequal.id, equal.id, via_transparent.id);
    project.pages[0].sizes[0].replace_legacy_elements(vec![unequal, equal, via_transparent].into());

    let composite_over = |px: [u8; 4], bg: [u8; 3]| -> [u8; 3] {
        let a = f64::from(px[3]) / 255.0;
        [
            (f64::from(px[0]) * a + f64::from(bg[0]) * (1.0 - a)).round() as u8,
            (f64::from(px[1]) * a + f64::from(bg[1]) * (1.0 - a)).round() as u8,
            (f64::from(px[2]) * a + f64::from(bg[2]) * (1.0 - a)).round() as u8,
        ]
    };

    // Unequal alpha: 400x100 `to bottom right, red, rgba(0,0,255,.5)` over #224466 at (199,49)
    // must match Chromium CSS RGB (137, 17, 89), not unpremultiplied (105, 17, 121).
    let unequal_svg = desegnos_core::element_svg(&project, page_id, size_id, unequal_id).unwrap();
    assert!(!unequal_svg.contains("rgba("), "{unequal_svg}");
    assert!(
        unequal_svg.matches("<stop ").count() > 2,
        "unequal-alpha gradient must subdivide stops to match CSS premultiplied interpolation: {unequal_svg}"
    );
    let unequal_png =
        desegnos_core::element_png(&project, page_id, size_id, unequal_id, 1).unwrap();
    let unequal_img = image::load_from_memory(&unequal_png).unwrap().to_rgba8();
    let comp = composite_over(unequal_img.get_pixel(199, 49).0, [0x22, 0x44, 0x66]);
    assert!(
        (i16::from(comp[0]) - 137).abs() <= 2
            && (i16::from(comp[1]) - 17).abs() <= 2
            && (i16::from(comp[2]) - 89).abs() <= 2,
        "unequal-alpha midpoint over #224466 expected ~RGB(137,17,89), got {comp:?}"
    );

    // Equal partial alpha control: no subdivision needed (exact with 2 stops).
    let equal_svg = desegnos_core::element_svg(&project, page_id, size_id, equal_id).unwrap();
    assert_eq!(
        equal_svg.matches("<stop ").count(),
        2,
        "equal-alpha gradient should not emit extra stops: {equal_svg}"
    );

    // Transparent midpoint between two colors: both halves stay pure hue (no black darkening).
    let via_png = desegnos_core::element_png(&project, page_id, size_id, via_id, 1).unwrap();
    let via_img = image::load_from_memory(&via_png).unwrap().to_rgba8();
    let q1 = via_img.get_pixel(50, 20).0;
    let q3 = via_img.get_pixel(150, 20).0;
    assert!(
        q1[0] > 245 && q1[1] < 5 && q1[2] < 5 && (i16::from(q1[3]) - 127).abs() <= 6,
        "left half of red->transparent->blue should stay pure red at ~50% alpha: {q1:?}"
    );
    assert!(
        q3[2] > 245 && q3[0] < 5 && q3[1] < 5 && (i16::from(q3[3]) - 127).abs() <= 6,
        "right half of red->transparent->blue should stay pure blue at ~50% alpha: {q3:?}"
    );
}

#[test]
fn elliptical_radial_gradient_with_unequal_alpha_matches_css_ellipse_farthest_corner() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();

    let mut box_el = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 0.0, 400.0, 120.0));
    box_el.style.fill = Some("radial-gradient(red, rgba(0,0,255,.5))".into());
    let id = box_el.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![box_el].into());

    let svg = desegnos_core::element_svg(&project, page_id, size_id, id).unwrap();
    assert!(svg.contains("<radialGradient "), "{svg}");
    assert!(svg.contains("gradientTransform=\"translate(200.000 60.000) scale("), "{svg}");

    let png = desegnos_core::element_png(&project, page_id, size_id, id, 1).unwrap();
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    let over_white = |px: [u8; 4]| -> [u8; 3] {
        let a = f64::from(px[3]) / 255.0;
        [
            (f64::from(px[0]) * a + 255.0 * (1.0 - a)).round() as u8,
            (f64::from(px[1]) * a + 255.0 * (1.0 - a)).round() as u8,
            (f64::from(px[2]) * a + 255.0 * (1.0 - a)).round() as u8,
        ]
    };
    for (x, y) in [(200u32, 60u32), (200, 0), (0, 60), (0, 0), (100, 30), (350, 90)] {
        let dx = (f64::from(x) + 0.5 - 200.0) / (200.0 * std::f64::consts::SQRT_2);
        let dy = (f64::from(y) + 0.5 - 60.0) / (60.0 * std::f64::consts::SQRT_2);
        let t = dx.hypot(dy).min(1.0);
        let a = 1.0 - 0.5 * t;
        let exp_r = (((1.0 - t) + (1.0 - a)) * 255.0).round() as i16;
        let exp_g = ((1.0 - a) * 255.0).round() as i16;
        let exp_b = ((0.5 * t + (1.0 - a)) * 255.0).round() as i16;
        let actual = over_white(img.get_pixel(x, y).0);
        assert!(
            (i16::from(actual[0]) - exp_r).abs() <= 2
                && (i16::from(actual[1]) - exp_g).abs() <= 2
                && (i16::from(actual[2]) - exp_b).abs() <= 2,
            "radial gradient mismatch at ({x},{y}): expected [{exp_r},{exp_g},{exp_b}], got {actual:?}"
        );
    }
}

#[test]
fn standalone_selection_export_preserves_authored_clip_rotation_and_drop_shadow() {
    let mut project = project();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();

    let mut box_el = element(Uuid::new_v4(), ElementKind::Box, rect(40.0, 40.0, 120.0, 120.0));
    box_el.style.fill = Some("#ff00ff".into());
    let id = box_el.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![box_el].into());
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!("<!doctype html><html><body><div data-d=\"{id}\" class=\"badge\"></div></body></html>"),
            css: format!(
                "[data-d=\"{id}\"]{{width:120px;height:120px;background:#ff00ff;clip-path:circle(45% at 50% 50%);transform:rotate(18deg);filter:drop-shadow(0px 6px 10px rgba(0,0,0,0.4));}}"
            ),
            js: String::new(),
        }
        .into(),
    ));

    let svg = desegnos_core::element_svg_scaled(&project, page_id, size_id, id, 1).unwrap();
    assert!(svg.contains("<clipPath "), "standalone SVG must include authored circle clipPath: {svg}");
    assert!(svg.contains("rotate(18"), "standalone SVG must include authored 18deg rotation: {svg}");
    assert!(svg.contains("<filter "), "standalone SVG must include authored drop-shadow filter: {svg}");

    for scale in [1u8, 2, 3] {
        let png = desegnos_core::element_png(&project, page_id, size_id, id, scale).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let corner = img.get_pixel(2 * u32::from(scale), 2 * u32::from(scale)).0;
        assert_eq!(
            corner[3], 0,
            "corner outside authored circle clip at {scale}x must be transparent, got {corner:?}"
        );
        let center = img.get_pixel(img.width() / 2, img.height() / 2).0;
        assert!(
            center[0] > 245 && center[1] < 10 && center[2] > 245 && center[3] > 245,
            "center inside authored circle clip at {scale}x must be opaque magenta, got {center:?}"
        );
    }
}

#[test]
fn viewport_entrances_compile_only_interactive_owning_layouts_and_restore_source() {
    use desegnos_core::{AppearOnScroll,EntrancePreset,EntranceEasing,PageCode,SharedPageCode,CanvasDocument};
    let mut project=project();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let ids=(29201..29207).map(Uuid::from_u128).collect::<Vec<_>>();
    let peer=Uuid::from_u128(29208);
    let mut html=String::from("<!doctype html><html><head><meta charset=\"utf-8\"></head><body><main><div style=\"height:660px\">Scroll below</div>");
    for (i,id) in ids.iter().enumerate(){
        html.push_str(&format!("<section data-d=\"{id}\" data-d-name=\"Entrance {i}\" class=\"entrance\" id=\"entrance-{i}\"><a href=\"#peer\">Entrance {i}</a></section>"));
    }
    let [outer,inner,dynamic,animated,conflict]=[29210,29211,29212,29213,29214].map(Uuid::from_u128);
    html.push_str(&format!("<section id=\"outer\" class=\"entrance\" data-d=\"{outer}\">Parent<div id=\"inner\" data-d=\"{inner}\">Child</div></section><button id=\"reveal-dynamic\">Reveal dynamic</button><section id=\"dynamic\" hidden class=\"entrance\" data-d=\"{dynamic}\">Dynamic</section><section class=\"entrance\" id=\"animated\" data-d=\"{animated}\">Authored animation</section><button id=\"make-conflict\">Change authored filter</button><section class=\"entrance\" id=\"conflict\" data-d=\"{conflict}\">Conflict</section><div data-d=\"{peer}\" id=\"peer\">Peer visible</div></main></body></html>"));
    let source=SharedPageCode::new(PageCode{
        html,css:"html,body{margin:0}main{padding:0 25px 600px}.entrance{display:block;width:220px;height:100px;margin:0 0 580px;background:#2ea6c2;opacity:.6;translate:10px 5px;scale:.9;transform:rotate(3deg);filter:brightness(1.15);transition:background-color .2s}.entrance:hover{background-color:#e36e31}#peer{height:100px;background:#e5ae43}#inner{width:80px;height:40px;background:#f5b134}#animated{animation:authorPulse 2s linear infinite}@keyframes authorPulse{from{opacity:.3}to{opacity:.7}}[hidden]{display:none!important}".into(),
        js:"window.desegnosAuthorProbe=1;document.querySelector('#reveal-dynamic').onclick=()=>document.querySelector('#dynamic').toggleAttribute('hidden');document.querySelector('#make-conflict').onclick=()=>document.querySelector('#conflict').style.setProperty('filter','grayscale(.5)','important');".into(),
    });
    project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
    let mut phone=project.pages[0].sizes[0].clone();
    phone.id=Uuid::from_u128(29209);phone.width=390;phone.label="Phone".into();phone.x=1400.;
    let phone_id=phone.id;
    project.pages[0].sizes.push(phone);
    let mut session=Session::new(project).unwrap();
    let edit=|size_id,id,settings|Command::SetAppearOnScroll{page_id:page,size_id,ids:vec![id],settings};
    let presets=[EntrancePreset::FadeIn,EntrancePreset::FadeUp,EntrancePreset::FadeDown,
        EntrancePreset::SlideLeft,EntrancePreset::SlideRight,EntrancePreset::ScaleIn];
    for (i,&id) in ids.iter().enumerate(){
        let settings=AppearOnScroll{preset:presets[i],duration:0.7,delay:0.15,offset:if i==5{20.}else{48.},easing:EntranceEasing::Linear,replay:i==1,..Default::default()};
        session.execute(session.project().revision,edit(size,id,Some(settings))).unwrap();
        let code=session.project().pages[0].size(size).unwrap().code().unwrap();
        assert_eq!(desegnos_core::read_appear_on_scroll(code,id).unwrap(),Some(settings));
        assert_eq!(code.css,source.css);assert_eq!(code.js,source.js);
    }
    for (id,preset) in [(outer,EntrancePreset::FadeIn),(inner,EntrancePreset::FadeUp),
        (dynamic,EntrancePreset::FadeIn),(animated,EntrancePreset::FadeUp),(conflict,EntrancePreset::FadeUp)]{
        session.execute(session.project().revision,edit(size,id,Some(AppearOnScroll{
            preset,duration:0.7,delay:0.15,easing:EntranceEasing::Linear,..Default::default()
        }))).unwrap();
    }
    let desktop_source=session.project().pages[0].size(size).unwrap().code().unwrap().clone();
    let unchanged_phone=session.project().pages[0].size(phone_id).unwrap().code().unwrap().clone();
    assert_eq!(unchanged_phone,source);
    let plan=plan_export(session.project(),&[page],Uuid::new_v4()).unwrap();
    assert_eq!(plan.request_count,0);
    let bundle=desegnos_core::direct_export_bundle_from_plan(session.project(),&plan).unwrap();
    let files=&bundle.files;
    let runtime=files.iter().filter(|(p,_)|p.ends_with(".desegnos-appear.js")).collect::<Vec<_>>();
    assert_eq!(runtime.len(),1);assert!(runtime[0].0.contains(&size.simple().to_string()));
    assert!(!runtime[0].0.contains(&phone_id.simple().to_string()));
    let canvas=CanvasDocument::for_editor_layout(session.project(),page,size).unwrap();
    assert!(!canvas.html.contains("desegnos-appear.js")&&!canvas.css.contains("desegnos-built-in-scroll-entrances"));
    let before=session.project().clone();
    let pos=session.history().position;
    let invalid=AppearOnScroll{duration:-1.,..Default::default()};
    assert!(session.execute(before.revision,edit(size,ids[0],Some(invalid))).is_err());
    assert_eq!(session.project(),&before);assert_eq!(session.history().position,pos);
    session.execute(session.project().revision,edit(size,ids[0],None)).unwrap();
    let after=session.project().pages[0].size(size).unwrap().code().unwrap();
    assert_eq!(desegnos_core::read_appear_on_scroll(after,ids[0]).unwrap(),None);
    assert_eq!(after.css,source.css);assert_eq!(after.js,source.js);
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].size(size).unwrap().code().unwrap(),&desktop_source);
    assert_eq!(session.project().pages[0].size(phone_id).unwrap().code().unwrap(),&unchanged_phone);
    // Optional private browser fixture, not an output from ordinary tests.
    if let Some(folder)=std::env::var_os("DES292_EXPORT_DIR"){
        let folder=std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        for (path,bytes) in files{
            let path=folder.join(path);std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path,bytes).unwrap();
        }
    }
}

#[test]
fn scroll_entrance_refuses_known_uncomposable_authored_styles_without_history() {
    use desegnos_core::{AppearOnScroll,EntrancePreset,PageCode};
    for css in ["#target{filter:blur(2px)!important}","#target:hover{filter:blur(2px)!important}",
        "#target{display:contents}","#target .child{position:fixed}"]{
        let mut project=project();let page=project.home_page_id;let size=project.pages[0].base_size_id();
        let id=Uuid::new_v4();let child=Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(PageCode{
            html:format!("<section id='target' data-d='{id}'><div class='child' data-d='{child}'>Child</div></section>"),
            css:css.into(),js:String::new(),
        }.into()));
        let mut session=Session::new(project).unwrap();
        let before=session.project().clone();
        let pos=session.history().position;
        let result=session.execute(before.revision,Command::SetAppearOnScroll{page_id:page,size_id:size,ids:vec![id],settings:Some(AppearOnScroll{preset:EntrancePreset::FadeUp,..Default::default()})});
        assert!(result.is_err(),"accepted {css}");
        assert_eq!(session.project(),&before);assert_eq!(session.history().position,pos);
    }
}

#[test]
fn scroll_entrance_lock_preflight_is_atomic_for_root_physical_and_logical_ancestry() {
    use desegnos_core::{AppearOnScroll,ElementPatch,EntrancePreset,PageCode,SharedPageCode};
    let mut project=project();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let [root,parent,child,group,member,plain,peer]=
        [29231,29232,29233,29234,29235,29236,29237].map(Uuid::from_u128);
    let source=SharedPageCode::new(PageCode{
        html:format!("<main><div data-d='{root}'>Root</div><div data-d='{parent}'><div data-d='{child}'>Child</div></div><div data-d='{group}' data-d-kind='group'></div><div data-d='{member}'>Member</div><div data-d='{plain}'>Plain</div><div data-d='{peer}'>Peer</div></main>"),
        css:"main{display:block}main div{width:100px;min-height:30px}".into(),
        js:"window.untouched=true;".into(),
    }).with_logical_groups(BTreeMap::from([(group,vec![member,plain])])).unwrap();
    project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
    // Duplicate physical IDs on a different independent artboard must never
    // inherit locks or source updates from this selection.
    let mut other=project.pages[0].sizes[0].clone();
    other.id=Uuid::from_u128(29238);other.width=390;other.label="Phone".into();other.x=1300.;
    let other_id=other.id;
    project.pages[0].sizes.push(other);
    let mut session=Session::new(project).unwrap();
    let settings=AppearOnScroll{preset:EntrancePreset::FadeUp,..Default::default()};
    let changed=AppearOnScroll{duration:1.7,preset:EntrancePreset::SlideRight,..settings};
    let change=|layout,ids,settings|Command::SetAppearOnScroll{page_id:page,size_id:layout,ids,settings};
    let lock=|ids:Vec<Uuid>,locked|Command::UpdateElements{page_id:page,patches:ids.into_iter().map(|id|
        ElementPatch{id,size_id:Some(size),locked:Some(locked),..Default::default()}).collect()};
    let document=|s:&Session,layout|s.project().pages[0].size(layout).unwrap().code().unwrap().clone();
    session.execute(session.project().revision,change(size,vec![root,child,member],Some(settings))).unwrap();
    // These operations can be captured by an open field/remove callback
    // before the user subsequently locks the target.
    let stale=change(size,vec![root,child,member],Some(changed));
    session.execute(session.project().revision,lock(vec![root,parent,group],true)).unwrap();
    let locked=document(&session,size);
    let index=locked.layer_index().unwrap();
    for id in [root,parent,child,group,member,plain]{assert!(index.locked_by_ancestry(id));}
    assert!(!index.locked_by_ancestry(peer));
    let mut attempts=vec![stale,change(size,vec![plain],Some(settings))];
    for id in [root,child,member,plain] {
        // Update and remove even existing metadata; a mixed selection with
        // an unlocked first target must not partially change that peer.
        attempts.push(change(size,vec![id],Some(changed)));
        attempts.push(change(size,vec![id],None));
        attempts.push(change(size,vec![peer,id],Some(settings)));
        attempts.push(change(size,vec![peer,id],None));
    }
    for command in attempts {
        let before=session.project().clone();
        let pos=session.history().position;
        let error=session.execute(before.revision,command).unwrap_err();
        assert!(error.0.contains("Unlock"),"{error}");
        assert_eq!(session.project(),&before,"lock refusal is atomic");
        assert_eq!(session.history().position,pos,"refusal creates no Undo step");
        assert_eq!(document(&session,other_id),source,"other layout remains untouched");
    }
    // A same-ID layer in another layout is still editable, as is a distinct
    // unlocked peer in this artboard.
    session.execute(session.project().revision,change(other_id,vec![root],Some(changed))).unwrap();
    assert_eq!(document(&session,size),locked);
    session.undo().unwrap();
    assert_eq!(document(&session,other_id),source);
    session.execute(session.project().revision,change(size,vec![peer],Some(settings))).unwrap();
    assert_eq!(desegnos_core::read_appear_on_scroll(&document(&session,size),peer).unwrap(),Some(settings));
    session.undo().unwrap();
    assert_eq!(document(&session,size),locked);
    // Unlock recovers the actual (not a newly created) values; one mixed
    // removal and one Undo/Redo preserve both logical ancestry and source.
    session.execute(session.project().revision,lock(vec![root,parent,group],false)).unwrap();
    let before_remove=document(&session,size);
    session.execute(session.project().revision,change(size,vec![root,child,member],None)).unwrap();
    let removed=document(&session,size);
    for id in [root,child,member] {
        assert_eq!(desegnos_core::read_appear_on_scroll(&removed,id).unwrap(),None);
    }
    assert_eq!(removed.css,source.css);
    assert_eq!(removed.js,source.js);
    assert_eq!(removed.logical_groups(),source.logical_groups());
    session.undo().unwrap();assert_eq!(document(&session,size),before_remove);
    session.redo().unwrap();assert_eq!(document(&session,size),removed);
    assert_eq!(document(&session,other_id),source);
}

#[test]
fn colour_modes_preserve_canonical_pins_authored_cascade_and_history() {
    use desegnos_core::{Appearance,CanvasDocument,ColourStyle,PageCode};
    let mut project=project();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let [pin,ink,layer,peer,phone_id]=[29501,29502,29503,29504,29505].map(Uuid::from_u128);
    project.styles.colours.extend([
        ColourStyle{id:pin,name:"Surface".into(),value:"#f52263".into()},
        ColourStyle{id:ink,name:"Ink".into(),value:"#112233".into()},
    ]);
    let tint_id=format!("desegnos-tint-pin-{}-{:016x}",pin.simple(),0.5f64.to_bits());
    let html=format!(r#"<!doctype html><html><head><style>@layer authored-head{{#head-override{{--colour-{pin}:#aa4488}}}}</style></head><body><main>
<div id="head-override" style="background:var(--colour-{pin})">Authored head</div>
<div data-d="{layer}" id="surface">Pinned <span id="inline" style="color:var(--colour-{ink})">Ink</span></div>
<div id="alias"></div><div id="local"></div><div id="gradient"></div>
<div data-theme="dark" id="explicit-dark"><div id="dark-child"></div></div>
<div data-theme="light" id="explicit-light"><div id="light-child"></div></div>
<svg id="vector" width="100" height="80"><rect id="path" x="5" y="5" width="90" height="60" fill="var(--colour-{pin})" stroke="var(--colour-{ink})" stroke-width="4"/></svg>
<svg width="0" height="0" data-desegnos-tint-defs><defs><filter data-desegnos-pinned-tint id="{tint_id}" x="0%" y="0%" width="100%" height="100%" color-interpolation-filters="sRGB"><feColorMatrix type="matrix" values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 1 0"/></filter></defs></svg>
<div id="tint" data-d="{peer}"></div>
</main></body></html>"#);
    let css=format!(r#"html,body{{margin:0;background:#fff}}main{{padding:20px;display:grid;grid-template-columns:repeat(3,120px);gap:10px}}
#surface,#alias,#local,#gradient,#dark-child,#light-child,#tint{{width:100px;height:80px}}
#surface,#dark-child,#light-child{{background:var(--colour-{pin})}}
#alias{{background:var(--token-surface)}}
#gradient{{background:linear-gradient(var(--colour-{pin}),var(--colour-{ink}))}}
@layer authored{{#local{{--colour-{pin}:#37c346}}}}
#local{{background:var(--colour-{pin})}}
@media (prefers-color-scheme:dark){{:root{{--colour-{ink}:#e0a319}}}}
#tint{{background:#204060;filter:url(#{tint_id})}}
"#);
    let source=desegnos_core::SharedPageCode::new(PageCode{html,css,js:"window.author=true;".into()});
    project.pages[0].sizes[0].replace_file_code(Some(source.clone()));
    project.pages[0].appearance=Some(Appearance::Light);
    let mut phone=project.pages[0].sizes[0].clone();
    phone.id=phone_id;phone.label="Phone".into();phone.width=390;phone.x=1300.;
    project.pages[0].sizes.push(phone);
    let mut session=Session::new(project).unwrap();
    let dark=|id,value:Option<&str>|Command::SetColourStyleDark{id,value:value.map(str::to_owned)};
    let code=|s:&Session,id|s.project().pages[0].size(id).unwrap().code().unwrap().clone();
    let before=session.project().clone();
    let write_snapshot=|p:&Project,name:&str|{
        if let Some(folder)=std::env::var_os("DES295_EXPORT_DIR"){
            let folder=std::path::PathBuf::from(folder).join(name);
            let bundle=direct_export_bundle(p,&[]).unwrap();
            for (path,bytes) in bundle.files{let f=folder.join(path);std::fs::create_dir_all(f.parent().unwrap()).unwrap();std::fs::write(f,bytes).unwrap();}
        }
    };
    write_snapshot(session.project(),"initial");
    session.execute(session.project().revision,dark(pin,Some("#286bd980"))).unwrap();
    assert_eq!(session.project().styles.colour_value(pin,false),Some("#f52263"));
    assert_eq!(session.project().styles.colour_value(pin,true),Some("#286bd980"));
    assert_eq!(code(&session,size),source);assert_eq!(code(&session,phone_id),source);
    session.undo().unwrap();assert_eq!(session.project().styles,before.styles);
    session.redo().unwrap();
    session.execute(session.project().revision,dark(ink,Some("#fafafa"))).unwrap();
    let bundle=direct_export_bundle(session.project(),&[]).unwrap();
    let canvas_light=CanvasDocument::for_editor_layout(session.project(),page,size).unwrap();
    let mut dark_project=session.project().clone();
    dark_project.pages[0].appearance=Some(Appearance::Dark);
    let canvas_dark=CanvasDocument::for_editor_layout(&dark_project,page,size).unwrap();
    for canvas in [&canvas_light,&canvas_dark]{
        assert!(canvas.css.contains("@layer desegnos-project-colour-defaults"));
        assert!(canvas.css.contains("#local{"));
        assert!(canvas.html.contains("feFlood")||canvas.html.contains("feflood"),"{}",canvas.html);
        assert!(canvas.html.contains(&format!("--colour-{pin}")));
        let dom=dom_query::Document::from(canvas.html.as_str());
        let filter=dom.select("filter[data-desegnos-pinned-tint]");
        assert_eq!(filter.nodes()[0].children_it(false).count(),4,"filter primitives must be siblings");
    }
    assert!(canvas_light.css.contains(&format!(":root{{--colour-{pin}:#f52263;")));
    assert!(canvas_dark.css.contains(&format!(":root{{--colour-{pin}:#286bd980;")));
    if let Some(folder)=std::env::var_os("DES295_EXPORT_DIR"){
        let folder=std::path::PathBuf::from(folder);std::fs::create_dir_all(&folder).unwrap();
        for (path,bytes) in bundle.files{let p=folder.join(path);std::fs::create_dir_all(p.parent().unwrap()).unwrap();std::fs::write(p,bytes).unwrap();}
        for (name,canvas) in [("editor-light",canvas_light),("editor-dark",canvas_dark)]{
            let p=folder.join(name);std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("index.html"),canvas.html).unwrap();
            std::fs::write(p.join("index.css"),canvas.css).unwrap();
        }
        std::fs::write(folder.join("pins.json"),serde_json::json!({"surface":pin,"ink":ink}).to_string()).unwrap();
    }
    let before=session.project().clone();let pos=session.history().position;
    assert!(session.execute(before.revision,Command::RemoveColourStyle{id:pin}).is_err());
    assert_eq!(session.project(),&before);assert_eq!(session.history().position,pos);
    session.execute(before.revision,Command::UpdateColourStyle{style:ColourStyle{id:pin,name:"Brand surface".into(),value:"#f52263".into()}}).unwrap();
    assert_eq!(session.project().styles.dark_colour_style(pin).unwrap().name,"Brand surface");
    for layout in [size,phone_id]{
        let code=code(&session,layout);
        assert!(code.css.contains("var(--token-brand-surface)"));
        assert!(code.css.contains(&format!("var(--colour-{pin})")));
        assert!(!code.css.contains("var(--token-surface)"));
    }
    session.undo().unwrap();assert_eq!(session.project().styles,before.styles);assert_eq!(code(&session,size),source);
    session.execute(session.project().revision,dark(pin,None)).unwrap();
    assert_eq!(session.project().styles.colour_value(pin,true),Some("#f52263"));
    assert_eq!(code(&session,size),source);
    write_snapshot(session.project(),"removed");
    session.undo().unwrap();
    assert_eq!(session.project().styles.colour_value(pin,true),Some("#286bd980"));
    write_snapshot(session.project(),"removal-undone");
}

#[test]
fn colour_modes_ordinary_default_and_contextual_deletion_guard() {
    use desegnos_core::{CanvasDocument,ColourStyle,PageCode,CascadeLens};
    let pin=Uuid::from_u128(29510); let layer=Uuid::from_u128(29511);
    for (context, dark, reject) in [
        ("",true,false),
        ("#peer{--colour-PIN:#aa4488}",true,true),
        ("#peer{--colour-PIN:#aa4488}",false,true),
        ("",false,false),
    ] {
        let mut p=project(); let page=p.home_page_id;let size=p.pages[0].base_size_id();
        p.pages[0].appearance=Some(Appearance::Dark);p.pages[0].output=OutputType::Image;
        p.styles.colours.push(ColourStyle{id:pin,name:"Ink".into(),value:"#de684b".into()});
        let css=format!("#box{{border:20px solid var(--colour-{pin});background:var(--colour-{pin})}}#peer{{background:var(--colour-{pin})}}{}",context.replace("PIN",&pin.to_string()));
        let source=desegnos_core::SharedPageCode::new(PageCode{
            html:format!("<html><body><div data-d='{layer}' id='box'></div><div id='peer'></div></body></html>"),css,js:String::new()});
        p.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let original=CanvasDocument::for_editor_layout(&p,page,size).unwrap();
        assert!(original.css.contains(&format!("--colour-{pin}:#de684b;")));
        let base=empty_element(ElementKind::Box,rect(0.,0.,100.,100.)).style;
        let stroke=CascadeLens::from_shared(&source,800.).element_style(layer,&base);
        assert_eq!(stroke.references.stroke,Some(pin));
        assert_eq!(stroke.stroke.width,20.);
        let mut s=Session::new(p).unwrap();
        if dark{
            s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
            s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:None}).unwrap();
            let removed=CanvasDocument::for_editor_layout(s.project(),page,size).unwrap();
            assert!(removed.css.contains(&format!("--colour-{pin}:#de684b;")));
            s.undo().unwrap();
        }
        let before=s.project().clone();let pos=s.history().position;
        let r=s.execute(before.revision,Command::RemoveColourStyle{id:pin});
        assert_eq!(r.is_err(),reject);
        if reject{
            assert_eq!(s.project(),&before);assert_eq!(s.history().position,pos);
        }else{
            let code=s.project().pages[0].base_size().code().unwrap();
            assert!(code.css.contains(if dark{"#2356c2"}else{"#de684b"}));
            assert!(!code.css.contains(&format!("var(--colour-{pin})")));
            s.undo().unwrap();assert_eq!(s.project().styles,before.styles);
        }
    }
    let mut p=project();p.pages[0].output=OutputType::Image;p.pages[0].appearance=Some(Appearance::Light);
    p.styles.colours.push(ColourStyle{id:pin,name:"Ink".into(),value:"#de684b".into()});
    p.pages[0].sizes[0].replace_file_code(Some(PageCode{
        html:format!("<html><body><div data-theme='dark'><div data-d='{layer}' style='background:var(--colour-{pin})'></div></div></body></html>"),
        css:String::new(),js:String::new()}.into()));
    let mut s=Session::new(p).unwrap();
    s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
    let before=s.project().clone();let pos=s.history().position;
    assert!(s.execute(before.revision,Command::RemoveColourStyle{id:pin}).is_err());
    assert_eq!(s.project(),&before);assert_eq!(s.history().position,pos);
}


#[test]
fn colour_modes_boundary_and_script_context_guard() {
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29530);
    for script in [false,true]{
        let mut p=project();
        let page=p.home_page_id;
        p.pages[0].output=OutputType::Image;
        p.pages[0].appearance=Some(Appearance::Dark);
        p.styles.colours.push(ColourStyle{id:pin,name:"Paper".into(),value:"#de684b".into()});
        if !script{p.styles.page_backgrounds.insert(page,pin);}
        p.pages[0].sizes[0].replace_file_code(Some(PageCode{
            html:"<html><body><div></div></body></html>".into(),
            css:if script{String::new()}else{format!(":root{{--colour-{pin}:#aa4488;}}")},
            js:if script{format!("document.body.style.background='var(--colour-{pin})';")}else{String::new()},
        }.into()));
        let mut s=Session::new(p).unwrap();
        s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
        let before=s.project().clone();let pos=s.history().position;
        assert!(s.execute(before.revision,Command::RemoveColourStyle{id:pin}).is_err());
        assert_eq!(s.project(),&before);assert_eq!(s.history().position,pos);
    }
}

#[test]
fn colour_modes_inline_runtime_palette_and_inert_markup() {
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29540);
    for (mode,has_script,themed) in [
        ("inline",true,false),("external",true,false),("dynamic",true,false),
        ("inline-dark",true,true),("inert",false,false),
        ("url-src",true,false),("url-base64",true,false),("url-href",true,false),
    ]{
        let mut p=project();p.styles.colours.push(ColourStyle{id:pin,name:"Runtime".into(),value:"#39ae72".into()});
        if themed{p.styles.tokens.dark_colours.push(ColourStyle{id:pin,name:"Runtime".into(),value:"#2356c2".into()});}
        let read=format!("getComputedStyle(document.documentElement).getPropertyValue(\"--colour-{pin}\").trim()");
        let handler=format!("this.style.backgroundColor={read}");
        let (attrs,js,extra)=match mode{
            "inline"|"inline-dark"=>(format!(" onclick='{handler}'"),String::new(),String::new()),
            "dynamic"=>(format!(" onClick='const key=\"--colour-\"+\"{pin}\";this.style.backgroundColor=getComputedStyle(document.documentElement).getPropertyValue(key).trim()'"),String::new(),String::new()),
            "external"=>(String::new(),format!("document.getElementById('target').onclick=function(){{{handler}}}"),String::new()),
            "url-src"|"url-base64"=>{
                use base64::Engine;
                let code=format!("document.getElementById('target').onclick=function(){{{handler}}}");
                let data=if mode=="url-base64"{format!("data:application/javascript;base64,{}",base64::engine::general_purpose::STANDARD.encode(code))}
                    else{format!("data:text/javascript,{}",code.bytes().map(|b|format!("%{b:02X}")).collect::<String>())};
                (String::new(),String::new(),format!("<script src=\"{data}\"></script>"))
            }
            "url-href"=>(format!(" href=\"javascript:document.getElementById('target').style.backgroundColor={};void(0)\"",read.replace('"',"&quot;")),String::new(),String::new()),
            _=>(String::new(),String::new(),format!("<!-- <script>{handler}</script> --><p>onclick='{handler}'</p>")),
        };
        let tag=if mode=="url-href"{"a"}else{"button"};
        let html=format!("<!doctype html><html><body><{tag} id='target'{attrs}>Runtime colour</{tag}>{extra}</body></html>");
        p.pages[0].sizes[0].replace_file_code(Some(PageCode{
            html,js,css:"html,body{margin:0}#target{position:absolute;display:block;left:60px;top:60px;width:220px;height:100px;background:#aa4488}".into()
        }.into()));
        let bundle=direct_export_bundle(&p,&[]).unwrap();
        let css=String::from_utf8_lossy(&bundle.files["index.css"]);
        assert_eq!(css.contains(&format!("--colour-{pin}:#39ae72;")),has_script, "{mode}");
        if let Some(folder)=std::env::var_os("DES295_RUNTIME_EXPORT_DIR"){
            let folder=std::path::PathBuf::from(folder).join(mode);
            for (path,bytes) in bundle.files{let f=folder.join(path);std::fs::create_dir_all(f.parent().unwrap()).unwrap();std::fs::write(f,bytes).unwrap();}
        }
    }
}

#[test]
fn colour_modes_script_detach_proof_distinguishes_inert_and_active_contexts() {
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29541);
    let literal=format!("var(--colour-{pin})");
    for (script,attr,reject) in [
        (format!("// {literal}\nconst literal='{literal}'; window.keep='{literal}';"),String::new(),false),
        (format!("document.body.style.background='{literal}';"),String::new(),true),
        (format!("const literal='{literal}';document.body['style'].background=literal;"),String::new(),true),
        (format!("document.body.setAttribute('style','background:{literal}');"),String::new(),true),
        (String::new(),format!(" onclick=\"this.style.background='{literal}'\""),true),
        (format!("const token='--colour-{pin}';getComputedStyle(document.body).getPropertyValue(token);"),String::new(),true),
        (format!("const token='--colour-'+'{pin}';getComputedStyle(document.body).getPropertyValue(token);"),String::new(),true),
        (String::new(),String::new(),false),
    ]{
        let mut p=project();
        p.styles.colours.push(ColourStyle{id:pin,name:"Runtime".into(),value:"#39ae72".into()});
        let source=desegnos_core::SharedPageCode::new(PageCode{
            html:format!("<html><body><div style='color:{literal}'{attr}>Keep</div></body></html>"),
            css:String::new(),js:script.clone(),
        });
        p.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let mut s=Session::new(p).unwrap();let before=s.project().clone();let pos=s.history().position;
        let result=s.execute(before.revision,Command::RemoveColourStyle{id:pin});
        assert_eq!(result.is_err(),reject,"{script} {attr}");
        if reject{assert_eq!(s.project(),&before);assert_eq!(s.history().position,pos);}
        else{
            let code=s.project().pages[0].base_size().code().unwrap();
            assert_eq!(code.js,script);assert!(code.html.contains("color:#39ae72"));
            s.undo().unwrap();assert_eq!(s.project().pages[0].base_size().code(),Some(&source));
        }
    }
}

#[test]
fn colour_modes_unused_website_pin_exact_inert_source_and_history(){
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29571);
    let other=Uuid::from_u128(29572);
    let key=format!("--colour-{pin}");
    let alias="--token-surface";
    let pin_tint=format!("desegnos-tint-pin-{}",pin.simple());
    let mut p=project();let page=p.home_page_id;let size=p.pages[0].base_size_id();
    p.styles.colours.extend([
        ColourStyle{id:pin,name:"Surface".into(),value:"#de684b".into()},
        ColourStyle{id:other,name:"Other".into(),value:"#123456".into()},
    ]);
    let source=desegnos_core::SharedPageCode::new(PageCode{
        html:format!("<!doctype html><html><head><style>/* var({key}) */ p::after{{content:\"var({key})\"}}</style></head><body><p title='var({key})' data-note='var({alias})'>Visible var({key}) {pin_tint}</p><script type='application/json'>{{\"literal\":\"var({key})\"}}</script><script>const literal='var({key})';</script><button onclick=\"this.style.opacity='0.5'\">Other control</button><div style='color:var(--colour-{other})'>keep</div></body></html>"),
        css:format!("/* var({key}) var({alias}) {pin_tint} */ body{{margin:0}} p{{content:\"var({key})\"}}"),
        js:format!("window.fixtureText='var({key})'; window.fixtureAlias='var({alias})'; setTimeout(()=>{{document.body.dataset.ready='yes';}},0);"),
    });
    p.pages[0].sizes[0].replace_file_code(Some(source.clone()));
    let mut s=Session::new(p).unwrap();
    s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
    let before=s.project().clone();let history=s.history().position;
    let old=direct_export_bundle(&before,&[page]).unwrap();
    s.execute(before.revision,Command::RemoveColourStyle{id:pin}).unwrap();
    assert!(s.project().styles.colours.iter().all(|x|x.id!=pin));
    assert!(s.project().styles.dark_colour_style(pin).is_none());
    assert_eq!(s.project().styles.colour_value(other,false),Some("#123456"));
    assert_eq!(s.project().pages[0].size(size).unwrap().code(),Some(&source));
    assert_eq!(s.history().position,history+1);
    let removed=s.project().clone();let after=direct_export_bundle(&removed,&[page]).unwrap();
    assert_eq!(old.files["index.html"],after.files["index.html"],"inert HTML/script remains exact in output");
    let css=String::from_utf8_lossy(&after.files["index.css"]);
    assert!(!css.contains(&format!("{key}:#de684b"))&&!css.contains(&format!("{key}:#2356c2")));
    assert!(css.contains(&source.css));
    s.undo().unwrap();assert_eq!(s.project().styles,before.styles);
    assert_eq!(s.project().pages[0].size(size).unwrap().code(),Some(&source));
    s.redo().unwrap();assert_eq!(s.project().styles,removed.styles);
    assert_eq!(s.project().pages[0].size(size).unwrap().code(),Some(&source));
    if let Some(folder)=std::env::var_os("DES295_INERT_WEBSITE_DIR"){
        let folder=std::path::PathBuf::from(folder);
        for (tag,bundle) in [("before",old),("after",after)]{
            for (name,bytes) in bundle.files{let f=folder.join(tag).join(name);std::fs::create_dir_all(f.parent().unwrap()).unwrap();std::fs::write(f,bytes).unwrap();}
        }
    }
}

#[test]
fn colour_modes_website_delete_rejects_real_presentation_and_script_dependencies(){
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29581);
    let key=format!("--colour-{pin}");let alias="--token-surface";let v=format!("var({key})");
    for (label,html,css,js) in [
        ("plain-css", "<p>Keep</p>".to_owned(),format!("p{{color:{v}}}"),String::new()),
        ("hidden-future-state","<p>Keep</p>".to_owned(),format!(".future:hover{{color:{v}}}"),String::new()),
        ("nested-responsive","<p>Keep</p>".to_owned(),format!("@media(max-width:400px){{p{{color:{v}}}}}"),String::new()),
        ("starting-style","<p>Keep</p>".to_owned(),format!("@starting-style{{p{{color:{v}}}}}"),String::new()),
        ("alias-css","<p>Keep</p>".to_owned(),format!(":root{{--shared:{v}}}p{{color:var(--shared)}}"),String::new()),
        ("named-alias","<p>Keep</p>".to_owned(),format!("p{{color:var({alias})}}"),String::new()),
        ("inline",format!("<p style='color:{v}'>Keep</p>"),String::new(),String::new()),
        ("svg",format!("<svg><rect width='40' height='40' fill='{v}'/></svg>"),String::new(),String::new()),
        ("inactive-tint",format!("<p data-d-inactive-tint='{v}|0'>Keep</p>"),String::new(),String::new()),
        ("script-read","<p>Keep</p>".into(),String::new(),format!("getComputedStyle(document.body).getPropertyValue('{key}');")),
        ("concatenated-read","<p>Keep</p>".into(),String::new(),format!("const key='--colour-'+'{pin}';getComputedStyle(document.body).getPropertyValue(key);")),
        ("constructed-write","<p>Keep</p>".into(),String::new(),format!("const key='--colour-'+'{pin}';document.body.style.backgroundColor='var('+key+')';")),
        ("stored-variable-read","<p>Keep</p>".into(),String::new(),format!("const sample='{v}';document.body.style.backgroundColor=sample;")),
        ("stored-global-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';document.body.style.backgroundColor=window.sample;")),
        ("global-reference-escape","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';const w=window;document.body.style.backgroundColor=w.sample;")),
        ("default-view-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';document.body.style.color=document.defaultView.sample;")),
        ("alternate-global-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';document.body.style.color=top.sample;")),
        ("reflective-global-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';document.body.style.color=Reflect.get(document.defaultView,'sample');")),
        ("timer-code-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';setTimeout('document.body.style.color=sample',0);")),
        ("aliased-timer-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';const delay=setTimeout;delay('document.body.style.color=sample',0);")),
        ("computed-eval-read","<p>Keep</p>".into(),String::new(),format!("const sample='{v}';globalThis['e'+'val']('document.body.style.color=sample');")),
        ("constructor-eval-read","<p>Keep</p>".into(),String::new(),format!("const sample='{v}';(()=>{{}}).constructor('document.body.style.color=sample')();")),
        ("module-storage-export","<p>Keep</p>".into(),String::new(),format!("export const sample='{v}';")),
        ("unknown-import","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';import('./runtime.js');")),
        ("dynamic-global-read","<p>Keep</p>".into(),String::new(),format!("window.sample='{v}';const key='sample';document.body.style.backgroundColor=window[key];")),
        ("template-used","<p>Keep</p>".into(),String::new(),format!("const token='--colour-'+'{pin}';document.body.style.backgroundColor=`var(${{token}})`;")),
        ("handler",format!("<button onclick=\"this.style.color='{v}'\">Keep</button>"),String::new(),String::new()),
        ("dynamic-handler",format!("<button onclick=\"const key='--colour-'+'{pin}';this.style.color=getComputedStyle(document.body).getPropertyValue(key)\">Keep</button>"),String::new(),String::new()),
    ]{
        let mut p=project();
        p.styles.colours.push(ColourStyle{id:pin,name:"Surface".into(),value:"#de684b".into()});
        let source=desegnos_core::SharedPageCode::new(PageCode{html,css,js});
        p.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let mut s=Session::new(p).unwrap();
        s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
        let before=s.project().clone();let pos=s.history().position;
        assert!(s.execute(before.revision,Command::RemoveColourStyle{id:pin}).is_err(),"{label} is genuinely used");
        assert_eq!(s.project(),&before,"{label} source/workspace preserved");
        assert_eq!(s.history().position,pos,"{label} no partial history");
    }
}

#[test]
fn colour_modes_executable_url_inventory_and_detach_proof(){
    use base64::Engine;
    use desegnos_core::{ColourStyle,PageCode};
    let pin=Uuid::from_u128(29583);
    let key=format!("--colour-{pin}");
    let script=format!("document.getElementById('target').style.backgroundColor=getComputedStyle(document.documentElement).getPropertyValue('{key}');");
    let url_data=|s:&str|s.bytes().map(|b|format!("%{b:02X}")).collect::<String>();
    let entity=|s:&str|s.replace('&',"&amp;").replace('"',"&quot;").replace('<',"&lt;").replace('>',"&gt;");
    let script_b64=base64::engine::general_purpose::STANDARD.encode(&script);
    let inert_data=url_data("const note='hello';");
    let srcdoc=entity(&format!("<script>{script}</script>"));
    for (label,html,js,refuse,materialize) in [
        ("percent",format!("<script src='data:text/javascript,{}'></script>",url_data(&script)),String::new(),true,true),
        ("base64",format!("<script src='data:application/javascript;charset=UTF-8;base64,{script_b64}'></script>"),String::new(),true,true),
        ("svg-src",format!("<svg><script xlink:href='data:text/javascript,{}'></script></svg>",url_data(&script)),String::new(),true,true),
        ("canonical-javascript-url",format!("<a href=\" &#x09;JaVa&#10;ScRiPt:{};void(0)\">Apply</a>",url_data(&script)),String::new(),true,true),
        ("form-url",format!("<form action=\"javascript:{};void(0)\"><button>Apply</button></form>",url_data(&script)),String::new(),true,true),
        ("svg-link",format!("<svg><a xlink:href=\"javascript:{};void(0)\"><text>Apply</text></a></svg>",url_data(&script)),String::new(),true,true),
        ("external-src","<script src='relative-runtime.js'></script>".into(),String::new(),true,true),
        ("external-module","<script type='module' src='https://example.invalid/runtime.js'></script>".into(),String::new(),true,true),
        ("unknown-encoding","<script src='data:text/javascript;charset=windows-1252,unknown'></script>".into(),String::new(),true,true),
        ("srcdoc",format!("<iframe srcdoc=\"{srcdoc}\"></iframe>"),String::new(),true,true),
        ("srcdoc-sandboxed",format!("<iframe sandbox srcdoc=\"{srcdoc}\"></iframe>"),String::new(),false,false),
        ("external-frame","<iframe src='/unknown.html'></iframe>".into(),String::new(),true,true),
        ("external-object","<object data='/unknown.svg'></object>".into(),String::new(),true,true),
        ("dynamic-loader","<p>Keep</p>".into(),"const s=document.createElement('script');s.src='/runtime.js';document.body.appendChild(s);".into(),true,true),
        ("dynamic-module","<p>Keep</p>".into(),"import('./runtime.js');".into(),true,true),
        ("computed-evaluator","<p>Keep</p>".into(),"const key='e'+'val';globalThis[key](document.body.dataset.code);".into(),true,true),
        ("dynamic-markup","<p>Keep</p>".into(),"document.body.innerHTML=atob(document.body.dataset.html);".into(),true,true),
        ("unknown-url","<p>Keep</p>".into(),"document.querySelector('a').href=document.body.dataset.url;".into(),true,true),
        ("global-navigation","<p>Keep</p>".into(),"location=document.body.dataset.url;".into(),true,true),
        ("unrelated-cssom-event","<button onclick=\"this.style.color=getComputedStyle(document.documentElement).getPropertyValue('--colour-other').trim()\">Keep</button>".into(),String::new(),false,true),
        ("inert-data-script",format!("<script src='data:text/javascript,{inert_data}'></script>"),String::new(),false,true),
        ("inert-js-link","<a href='javascript:void(0)'>Nothing</a>".into(),String::new(),false,true),
        ("inert-json-uri",format!("<script type='application/json' src='data:text/javascript,{}'></script>",url_data(&script)),String::new(),false,false),
        ("inert-media-uri",format!("<img src='data:image/svg+xml,{}' alt='Keep'><a href='https://example.invalid/{}'>Keep</a>",url_data(&script),url_data(&key)),String::new(),false,false),
        ("inert-text",format!("<p data-note=\"javascript:{}\">Example</p><!-- <script src='/unknown.js'></script> -->",url_data(&script)),String::new(),false,false),
        ("known-unrelated-event","<button onclick=\"this.style.opacity='0.5'\">Keep</button>".into(),String::new(),false,true),
        ("inert-scoped-frame","<iframe srcdoc='&lt;p&gt;Local note&lt;/p&gt;'></iframe>".into(),String::new(),false,false),
    ]{
        let mut p=project();p.styles.colours.push(ColourStyle{id:pin,name:"Runtime".into(),value:"#39ae72".into()});
        let source=desegnos_core::SharedPageCode::new(PageCode{html:format!("<html><body><div id='target'>Keep</div>{html}</body></html>"),css:"#target{background:#aa4488}".into(),js});
        p.pages[0].sizes[0].replace_file_code(Some(source.clone()));
        let bundle=direct_export_bundle(&p,&[]).unwrap();
        let css=String::from_utf8_lossy(&bundle.files["index.css"]);
        assert_eq!(css.contains(&format!("{key}:#39ae72;")),materialize,"{label}, ordinary palette materialization");
        let mut s=Session::new(p).unwrap();
        s.execute(s.project().revision,Command::SetColourStyleDark{id:pin,value:Some("#2356c2".into())}).unwrap();
        let before=s.project().clone();let pos=s.history().position;
        let result=s.execute(before.revision,Command::RemoveColourStyle{id:pin});
        assert_eq!(result.is_err(),refuse,"{label}: {result:?}");
        if refuse{
            assert_eq!(s.project(),&before,"{label}, refusal exact document");
            assert_eq!(s.history().position,pos,"{label}, refusal exact history");
        }else{
            assert_eq!(s.project().pages[0].base_size().code(),Some(&source),"{label}, inert source exact");
            assert!(s.project().styles.dark_colour_style(pin).is_none());
            s.undo().unwrap();assert_eq!(s.project().styles,before.styles);
            assert_eq!(s.project().pages[0].base_size().code(),Some(&source));
        }
    }
}

#[test]
fn slide_transitions_persist_multi_edit_prune_lock_and_keep_non_slide_projects_clean() {
    use desegnos_core::{
        OutputType, Page, RequestLayerLock, SlideTransition, SlideTransitionKind,
    };
    use std::sync::Arc;

    let web_project = project();
    assert!(web_project.styles.slide_deck.is_empty());
    let serialized_web = serde_json::to_string(&web_project).unwrap();
    assert!(
        !serialized_web.contains("slideDeck") && !serialized_web.contains("transitions"),
        "non-Slide project must not emit slideDeck/transitions fields: {serialized_web}"
    );

    let mut deck = project();
    let s1 = deck.pages[0].id;
    deck = deck
        .apply(
            deck.revision,
            Command::SetPageOutput {
                page_id: s1,
                output: OutputType::Slide,
            },
        )
        .unwrap();
    for (idx, (name, path, output, x)) in [
        ("Slide 2", "/slide-2", OutputType::Slide, 1500.0),
        ("Slide 3", "/slide-3", OutputType::Slide, 3000.0),
        ("Web Companion", "/companion", OutputType::Webpage, 4500.0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut size = deck.pages[0].sizes[0].clone();
        size.id = Uuid::from_u128(29460 + idx as u128);
        size.x = x;
        let page = Page {
            id: Uuid::from_u128(29450 + idx as u128),
            name: name.into(),
            path: path.into(),
            included: true,
            output,
            sizes: vec![size].into(),
            background: "#ffffff".into(),
            appearance: None,
        };
        deck = deck
            .apply(
                deck.revision,
                Command::CreateBoundary {
                    page,
                    after_page_id: None,
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
    }
    let s2 = deck.pages[1].id;
    let s3 = deck.pages[2].id;
    let web_page = deck.pages[3].id;

    let mut session = Session::new(deck).unwrap();

    // Invalid durations & non-Slide page targets must fail atomically with 0 mutation/history.
    for bad_cmd in [
        Command::SetSlideTransitions {
            page_ids: vec![],
            transition: Some(SlideTransition::default()),
        },
        Command::SetSlideTransitions {
            page_ids: vec![s1, web_page],
            transition: Some(SlideTransition::default()),
        },
        Command::SetSlideTransitions {
            page_ids: vec![s1],
            transition: Some(SlideTransition {
                kind: SlideTransitionKind::Fade,
                duration: 0.05,
            }),
        },
        Command::SetSlideTransitions {
            page_ids: vec![s1],
            transition: Some(SlideTransition {
                kind: SlideTransitionKind::PushHorizontal,
                duration: 3.1,
            }),
        },
        Command::SetSlideTransitions {
            page_ids: vec![s1],
            transition: Some(SlideTransition {
                kind: SlideTransitionKind::PushVertical,
                duration: f64::NAN,
            }),
        },
    ] {
        let before = session.project().clone();
        let pos = session.history().position;
        assert!(session.execute(before.revision, bad_cmd).is_err());
        assert_eq!(session.project(), &before);
        assert_eq!(session.history().position, pos);
    }

    let t1 = SlideTransition {
        kind: SlideTransitionKind::Fade,
        duration: 0.4,
    };
    let t2 = SlideTransition {
        kind: SlideTransitionKind::PushHorizontal,
        duration: 0.8,
    };
    session
        .execute(
            session.project().revision,
            Command::SetSlideTransitions {
                page_ids: vec![s1],
                transition: Some(t1),
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetSlideTransitions {
                page_ids: vec![s2],
                transition: Some(t2),
            },
        )
        .unwrap();

    // Multi-slide batch apply + single-step Undo restoring distinct prior transitions.
    let batch = SlideTransition {
        kind: SlideTransitionKind::PushVertical,
        duration: 0.65,
    };
    session
        .execute(
            session.project().revision,
            Command::SetSlideTransitions {
                page_ids: vec![s1, s2, s3],
                transition: Some(batch),
            },
        )
        .unwrap();
    for id in [s1, s2, s3] {
        assert_eq!(session.project().styles.slide_deck.transitions.get(&id), Some(&batch));
    }
    assert!(!session.project().styles.slide_deck.transitions.contains_key(&web_page));
    session.undo().unwrap();
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s1), Some(&t1));
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s2), Some(&t2));
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s3), None);

    // DuplicateSlide copies transition onto new slide; Undo removes both slide and transition.
    let s2_size = session.project().page(s2).unwrap().base_size_id();
    let mut dup_size = session.project().page(s2).unwrap().base_size().clone();
    dup_size.id = Uuid::from_u128(29471);
    dup_size.x = 2250.0;
    let dup_id = Uuid::from_u128(29470);
    let dup_page = Page {
        id: dup_id,
        name: "Slide 2 Copy".into(),
        path: "/slide-2-copy".into(),
        included: true,
        output: OutputType::Slide,
        sizes: vec![dup_size].into(),
        background: "#ffffff".into(),
        appearance: None,
    };
    session
        .execute(
            session.project().revision,
            Command::DuplicateSlide {
                source_page_id: s2,
                source_size_id: s2_size,
                page: dup_page,
                moves: vec![],
                reference: vec![],
            },
        )
        .unwrap();
    assert_eq!(session.project().styles.slide_deck.transitions.get(&dup_id), Some(&t2));
    session.undo().unwrap();
    assert!(!session.project().styles.slide_deck.transitions.contains_key(&dup_id));

    // DeletePage prunes orphaned transition key; Undo restores slide and transition.
    session
        .execute(
            session.project().revision,
            Command::DeletePage { page_id: s2 },
        )
        .unwrap();
    assert!(!session.project().styles.slide_deck.transitions.contains_key(&s2));
    session.undo().unwrap();
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s2), Some(&t2));

    // DeleteItems(page_ids) also prunes orphaned transition key; Undo restores it.
    session
        .execute(
            session.project().revision,
            Command::DeleteItems {
                elements: vec![],
                reference_ids: vec![],
                pointer_ids: vec![],
                request_ids: vec![],
                page_ids: vec![s2],
                size_ids: vec![],
                linked_ids: vec![],
            },
        )
        .unwrap();
    assert!(!session.project().styles.slide_deck.transitions.contains_key(&s2));
    session.undo().unwrap();
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s2), Some(&t2));

    // SetPageOutput away from Slide prunes transition key; Undo restores it.
    session
        .execute(
            session.project().revision,
            Command::SetPageOutput {
                page_id: s1,
                output: OutputType::Webpage,
            },
        )
        .unwrap();
    assert!(!session.project().styles.slide_deck.transitions.contains_key(&s1));
    session.undo().unwrap();
    assert_eq!(session.project().styles.slide_deck.transitions.get(&s1), Some(&t1));

    // RequestLayerLock refuses SetSlideTransitions atomically.
    let s1_size = session.project().page(s1).unwrap().base_size_id();
    let lock = Arc::new(RequestLayerLock::new(s1, s1_size));
    lock.lock_page(s1);
    session.protect_request_layers(&lock);
    let locked_before = session.project().clone();
    let locked_pos = session.history().position;
    let err = session
        .execute(
            locked_before.revision,
            Command::SetSlideTransitions {
                page_ids: vec![s1, s2],
                transition: Some(batch),
            },
        )
        .unwrap_err();
    assert!(err.0.contains("AI is editing") || err.0.contains("request"), "{err}");
    assert_eq!(session.project(), &locked_before);
    assert_eq!(session.history().position, locked_pos);
    session.clear_request_layer_protection();

    // Slide ordering and boundary SVG/PNG exports remain unaffected.
    assert_eq!(
        desegnos_core::slide_order(session.project())
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        vec![s1, s2, s3]
    );
    let svg = desegnos_core::boundary_svg(
        session.project(),
        session.project().page(s1).unwrap(),
        s1_size,
    )
    .unwrap();
    assert!(svg.contains("<svg"), "{svg}");
}

#[test]
fn scroll_to_section_compiles_per_layout_preserves_raw_source_and_honors_locks_and_ownership() {
    use desegnos_core::{
        AppearOnScroll, CanvasDocument, ElementPatch, EntrancePreset, PageCode, PlayAction,
        Pointer, PointerKind, PointerSource, PointerTarget, RequestLayerLock,
        ScrollToSectionSettings, SharedPageCode,
    };
    use std::sync::Arc;

    let mut project = project();
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let [
        btn_trigger,
        link_trigger,
        wrapped_trigger,
        parent_box,
        child_trigger,
        group_id,
        group_member,
        sec_pricing,
        sec_faq,
        sec_hidden_attr,
        sec_display_none,
        sec_contents,
    ] = [
        29901, 29902, 29903, 29904, 29905, 29906, 29907, 29908, 29909, 29910, 29911, 29912,
    ]
    .map(Uuid::from_u128);

    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"></head><body><main>\
        <button type=\"button\" data-d=\"{btn_trigger}\" data-d-name=\"See Pricing\">See Pricing</button>\
        <a href=\"https://example.com/fallback\" data-d=\"{link_trigger}\" data-d-name=\"Jump FAQ\">Jump FAQ</a>\
        <div data-d=\"{wrapped_trigger}\" data-d-name=\"Wrapped CTA\"><a href=\"#old\">Wrapped</a></div>\
        <div data-d=\"{parent_box}\"><button type=\"button\" data-d=\"{child_trigger}\">Child CTA</button></div>\
        <div data-d=\"{group_id}\" data-d-kind=\"group\"></div>\
        <button type=\"button\" data-d=\"{group_member}\">Member CTA</button>\
        <div style=\"height:900px\">Spacer</div>\
        <section id=\"pricing\" data-d=\"{sec_pricing}\" data-d-name=\"Pricing\"><h2>Pricing</h2><button>Buy</button></section>\
        <section id=\"faq\" data-d=\"{sec_faq}\" data-d-name=\"FAQ\"><h2>FAQ</h2></section>\
        <section hidden data-d=\"{sec_hidden_attr}\" data-d-name=\"Hidden Attr\">Hidden</section>\
        <section class=\"is-none\" data-d=\"{sec_display_none}\" data-d-name=\"Display None\">None</section>\
        <section class=\"is-contents\" data-d=\"{sec_contents}\" data-d-name=\"Contents\">Contents</section>\
        </main></body></html>"
    );
    let css = "html,body{margin:0;scroll-behavior:smooth}section{min-height:420px;scroll-margin-top:64px}.is-none{display:none}.is-contents{display:contents}".to_owned();
    let js = "window.__author_untouched = 1;".to_owned();

    let source = SharedPageCode::new(PageCode { html, css, js })
        .with_logical_groups(BTreeMap::from([(group_id, vec![group_member])]))
        .unwrap();
    project.pages[0].sizes[0].replace_file_code(Some(source.clone()));

    let mut phone_size = project.pages[0].sizes[0].clone();
    phone_size.id = Uuid::from_u128(29999);
    phone_size.label = "Phone".into();
    phone_size.width = 390;
    phone_size.x = 1600.0;
    let phone = phone_size.id;
    project.pages[0].sizes.push(phone_size);

    let eligible = desegnos_core::scroll_eligible_targets(&source, btn_trigger, 1440.0);
    let eligible_ids: Vec<Uuid> = eligible.iter().map(|(id, _)| *id).collect();
    assert!(eligible_ids.contains(&sec_pricing));
    assert!(eligible_ids.contains(&sec_faq));
    for excluded in [
        btn_trigger,
        group_id,
        sec_hidden_attr,
        sec_display_none,
        sec_contents,
    ] {
        assert!(
            !eligible_ids.contains(&excluded),
            "excluded layer {excluded} must not appear in scroll_eligible_targets"
        );
    }

    let mut session = Session::new(project).unwrap();

    // 1. Behaviour-owned ScrollToSection (`owned: true`): creating & removing deletes the pointer cleanly,
    //    leaves raw PageCode byte-identical, and scopes strictly to Desktop `(page, desktop)`.
    let owned_ptr_id = Uuid::from_u128(29950);
    session
        .execute(
            session.project().revision,
            Command::AddPointer {
                pointer: Pointer {
                    id: owned_ptr_id,
                    from: PointerSource::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: btn_trigger,
                    },
                    to: PointerTarget::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: sec_pricing,
                    },
                    comment: String::new(),
                    kind: PointerKind::Change,
                    wiring: None,
                    play: Some(PlayAction::ScrollToSection {
                        settings: ScrollToSectionSettings {
                            owned: true,
                            previous_kind: PointerKind::Change,
                        },
                    }),
                    play_comment: String::new(),
                },
            },
        )
        .unwrap();
    assert_eq!(
        session.project().page(page).unwrap().size(desktop).unwrap().document_source().unwrap(),
        &source,
        "ScrollToSection must never inject attributes or scripts into authored PageCode"
    );

    // Canvas Edit document must NOT load scroll runtime; Site/Preview/Play bundle MUST load it only on Desktop.
    let edit_doc = CanvasDocument::for_editor_layout(session.project(), page, desktop).unwrap();
    assert!(!edit_doc.html.contains("desegnos-scroll.js"));
    let plan = plan_export(session.project(), &[page], Uuid::new_v4()).unwrap();
    assert_eq!(plan.request_count, 0, "built-in ScrollToSection must require zero AI requests");
    let export_bundle = desegnos_core::direct_export_bundle_from_plan(session.project(), &plan).unwrap();
    let scroll_files: Vec<_> = export_bundle
        .files
        .keys()
        .filter(|k| k.ends_with(".desegnos-scroll.js"))
        .collect();
    assert_eq!(scroll_files.len(), 1, "{scroll_files:?}");
    assert!(scroll_files[0].contains(&desktop.simple().to_string()));
    assert!(!scroll_files[0].contains(&phone.simple().to_string()));

    // Composes with AppearOnScroll on both trigger and target.
    session
        .execute(
            session.project().revision,
            Command::SetAppearOnScroll {
                page_id: page,
                size_id: desktop,
                ids: vec![btn_trigger, sec_pricing],
                settings: Some(AppearOnScroll {
                    preset: EntrancePreset::FadeUp,
                    ..Default::default()
                }),
            },
        )
        .unwrap();
    session.undo().unwrap();

    // Conflicting click action on the same trigger is refused atomically with 0 mutation.
    let before_conflict = session.project().clone();
    let pos_conflict = session.history().position;
    let conflict_err = session
        .execute(
            before_conflict.revision,
            Command::AddPointer {
                pointer: Pointer {
                    id: Uuid::new_v4(),
                    from: PointerSource::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: btn_trigger,
                    },
                    to: PointerTarget::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: sec_faq,
                    },
                    comment: String::new(),
                    kind: PointerKind::Change,
                    wiring: None,
                    play: Some(PlayAction::Toggle { element: sec_faq }),
                    play_comment: String::new(),
                },
            },
        )
        .unwrap_err();
    assert!(conflict_err.0.contains("Remove") || conflict_err.0.contains("click"), "{conflict_err}");
    assert_eq!(session.project(), &before_conflict);
    assert_eq!(session.history().position, pos_conflict);

    // Removing Behaviour-owned ScrollToSection deletes the pointer; 1 Undo/Redo restores/removes it.
    session
        .execute(
            session.project().revision,
            Command::SetPointerScrollToSection {
                pointer_id: owned_ptr_id,
                to: None,
                settings: None,
            },
        )
        .unwrap();
    assert!(session.project().pointers.is_empty());
    session.undo().unwrap();
    assert_eq!(session.project().pointers.len(), 1);

    // 2. Canvas-drawn Pointer upgraded to ScrollToSection (`owned: false`): removing restores `previous_kind`.
    let wire_id = Uuid::from_u128(29951);
    session
        .execute(
            session.project().revision,
            Command::AddPointer {
                pointer: Pointer {
                    id: wire_id,
                    from: PointerSource::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: link_trigger,
                    },
                    to: PointerTarget::Element {
                        page_id: page,
                        size_id: Some(desktop),
                        element_id: sec_faq,
                    },
                    comment: "Ask".into(),
                    kind: PointerKind::Reference,
                    wiring: None,
                    play: None,
                    play_comment: String::new(),
                },
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetPointerScrollToSection {
                pointer_id: wire_id,
                to: Some(PointerTarget::Element {
                    page_id: page,
                    size_id: Some(desktop),
                    element_id: sec_faq,
                }),
                settings: Some(ScrollToSectionSettings {
                    owned: false,
                    previous_kind: PointerKind::Reference,
                }),
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetPointerScrollToSection {
                pointer_id: wire_id,
                to: None,
                settings: None,
            },
        )
        .unwrap();
    let restored_wire = session.project().pointers.iter().find(|p| p.id == wire_id).unwrap();
    assert_eq!(restored_wire.play, None);
    assert_eq!(restored_wire.kind, PointerKind::Reference);
    // Re-enable on `link_trigger` for subsequent lock & delete tests.
    session.undo().unwrap();

    // 3. Lock preflight (`locked_by_ancestry`: direct root, physical parent, logical group) and RequestLayerLock:
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: [btn_trigger, parent_box, group_id]
                    .into_iter()
                    .map(|id| ElementPatch {
                        id,
                        size_id: Some(desktop),
                        locked: Some(true),
                        ..Default::default()
                    })
                    .collect(),
            },
        )
        .unwrap();
    for locked_attempt in [
        // Retarget existing locked trigger
        Command::SetPointerScrollToSection {
            pointer_id: owned_ptr_id,
            to: Some(PointerTarget::Element {
                page_id: page,
                size_id: Some(desktop),
                element_id: sec_faq,
            }),
            settings: Some(ScrollToSectionSettings {
                owned: true,
                previous_kind: PointerKind::Change,
            }),
        },
        // Remove existing locked trigger
        Command::SetPointerScrollToSection {
            pointer_id: owned_ptr_id,
            to: None,
            settings: None,
        },
        // Add on physical child of locked parent
        Command::AddPointer {
            pointer: Pointer {
                id: Uuid::new_v4(),
                from: PointerSource::Element {
                    page_id: page,
                    size_id: Some(desktop),
                    element_id: child_trigger,
                },
                to: PointerTarget::Element {
                    page_id: page,
                    size_id: Some(desktop),
                    element_id: sec_pricing,
                },
                comment: String::new(),
                kind: PointerKind::Change,
                wiring: None,
                play: Some(PlayAction::ScrollToSection {
                    settings: ScrollToSectionSettings {
                        owned: true,
                        previous_kind: PointerKind::Change,
                    },
                }),
                play_comment: String::new(),
            },
        },
        // Add on logical group member of locked group
        Command::AddPointer {
            pointer: Pointer {
                id: Uuid::new_v4(),
                from: PointerSource::Element {
                    page_id: page,
                    size_id: Some(desktop),
                    element_id: group_member,
                },
                to: PointerTarget::Element {
                    page_id: page,
                    size_id: Some(desktop),
                    element_id: sec_pricing,
                },
                comment: String::new(),
                kind: PointerKind::Change,
                wiring: None,
                play: Some(PlayAction::ScrollToSection {
                    settings: ScrollToSectionSettings {
                        owned: true,
                        previous_kind: PointerKind::Change,
                    },
                }),
                play_comment: String::new(),
            },
        },
    ] {
        let before = session.project().clone();
        let pos = session.history().position;
        let err = session.execute(before.revision, locked_attempt).unwrap_err();
        assert!(err.0.contains("Unlock"), "{err}");
        assert_eq!(session.project(), &before);
        assert_eq!(session.history().position, pos);
    }

    // Same-ID unlocked Phone layout remains independently editable while Desktop is locked!
    let phone_ptr_id = Uuid::from_u128(29952);
    session
        .execute(
            session.project().revision,
            Command::AddPointer {
                pointer: Pointer {
                    id: phone_ptr_id,
                    from: PointerSource::Element {
                        page_id: page,
                        size_id: Some(phone),
                        element_id: btn_trigger,
                    },
                    to: PointerTarget::Element {
                        page_id: page,
                        size_id: Some(phone),
                        element_id: sec_faq,
                    },
                    comment: String::new(),
                    kind: PointerKind::Change,
                    wiring: None,
                    play: Some(PlayAction::ScrollToSection {
                        settings: ScrollToSectionSettings {
                            owned: true,
                            previous_kind: PointerKind::Change,
                        },
                    }),
                    play_comment: String::new(),
                },
            },
        )
        .unwrap();
    session.undo().unwrap();

    // Unlock Desktop layers and verify RequestLayerLock refusal.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: [btn_trigger, parent_box, group_id]
                    .into_iter()
                    .map(|id| ElementPatch {
                        id,
                        size_id: Some(desktop),
                        locked: Some(false),
                        ..Default::default()
                    })
                    .collect(),
            },
        )
        .unwrap();
    let req_lock = Arc::new(RequestLayerLock::new(page, desktop));
    req_lock.add(session.project(), &[btn_trigger]);
    session.protect_request_layers(&req_lock);
    let before_req = session.project().clone();
    let pos_req = session.history().position;
    assert!(
        session
            .execute(
                before_req.revision,
                Command::SetPointerScrollToSection {
                    pointer_id: owned_ptr_id,
                    to: None,
                    settings: None,
                },
            )
            .is_err()
    );
    assert_eq!(session.project(), &before_req);
    assert_eq!(session.history().position, pos_req);
    session.clear_request_layer_protection();

    // 4. Deleting target section (`sec_faq`) marks `wire_id` broken on Desktop while still emitting
    //    `link_trigger` in `desegnos-scroll.js` so `<a href>` prevents broken navigation as a safe no-op.
    session
        .execute(
            session.project().revision,
            Command::RemoveDocumentLayers {
                page_id: page,
                size_id: desktop,
                ids: vec![sec_faq],
            },
        )
        .unwrap();
    let broken_ptr = session.project().pointers.iter().find(|p| p.id == wire_id).unwrap();
    assert!(broken_ptr.is_broken(session.project()));
    let broken_bundle = direct_export_bundle(session.project(), &[page]).unwrap();
    let (_, scroll_bytes) = broken_bundle
        .files
        .iter()
        .find(|(name, _)| name.ends_with(".desegnos-scroll.js"))
        .expect("scroll runtime still emitted");
    let scroll_js = String::from_utf8_lossy(scroll_bytes);
    assert!(
        scroll_js.contains(&link_trigger.to_string()),
        "deleted-target <a href> trigger must remain guarded by preventDefault in runtime: {scroll_js}"
    );
}

#[test]
fn des335_authored_page_background_materializes_without_overriding_author_html_or_body_or_transparency() {
    use desegnos_core::{Appearance, CanvasDocument, ColourStyle, Command, PageCode, Session};

    // 1. Multi-layout authored Website without `.desegnos-page` (Codex V1 rejection fixture).
    let mut site = project();
    let page = site.home_page_id;
    let desktop = site.pages[0].base_size_id();
    let mut phone = site.pages[0].sizes[0].clone();
    phone.id = Uuid::new_v4();
    phone.label = "Phone".into();
    phone.width = 390;
    phone.x = 1600.0;
    let phone_id = phone.id;
    site.pages[0].sizes.push(phone);

    let card_id = Uuid::new_v4();
    let authored = PageCode {
        html: format!(
            "<!doctype html><html><head><title>Preview Parity</title></head><body><main><div data-d=\"{card_id}\" class=\"card\">Card</div></main></body></html>"
        ),
        css: "body { margin: 0; }\n.card { width: 240px; height: 140px; background: #f2e9cf; opacity: 0.54; }\n".into(),
        js: String::new(),
    };
    site.pages[0].sizes[0].replace_file_code(Some(authored.clone().into()));
    site.pages[0].sizes[1].replace_file_code(Some(authored.clone().into()));

    let mut session = Session::new(site).unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetPageBackground {
                page_id: page,
                background: "#000000".into(),
                style_id: None,
            },
        )
        .unwrap();

    // Authored source stays untouched while compiled CanvasDocument and exported layout CSS
    // materialize the lowest-priority `@layer desegnos-page-background` with `#000000` and `color-scheme:dark`.
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, authored.css);
    let canvas_doc = CanvasDocument::for_editor_layout(session.project(), page, desktop).unwrap();
    assert!(canvas_doc.css.starts_with(&authored.css));
    assert!(
        canvas_doc
            .css
            .contains("@layer desegnos-page-background{:where(:root){color-scheme:dark;}:where(body){background-color:#000000;}}"),
        "CanvasDocument must materialize black page background: {}",
        canvas_doc.css
    );

    let bundle = direct_export_bundle(session.project(), &[page]).unwrap();
    let shell_html = String::from_utf8_lossy(&bundle.files["index.html"]);
    assert!(shell_html.contains("<meta name=\"color-scheme\" content=\"dark\">"));
    for layout_id in [desktop, phone_id] {
        let css_name = format!("index.desegnos-layout-{:032x}.css", layout_id.as_u128());
        let layout_css = String::from_utf8_lossy(&bundle.files[&css_name]);
        assert!(
            layout_css.contains(
                "@layer desegnos-page-background{:where(:root){color-scheme:dark;}:where(body){background-color:#000000;}}"
            ),
            "Responsive exported layout {css_name} must materialize black page background: {layout_css}"
        );
    }

    // 2. Pinned dual-mode (Light + Dark) project colour swatch on page background.
    let pin = Uuid::new_v4();
    session
        .execute(
            session.project().revision,
            Command::AddColourStyle {
                style: ColourStyle {
                    id: pin,
                    name: "Surface".into(),
                    value: "#eef2ff".into(),
                },
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetColourStyleDark {
                id: pin,
                value: Some("#0f172a".into()),
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetPageBackground {
                page_id: page,
                background: "#eef2ff".into(),
                style_id: Some(pin),
            },
        )
        .unwrap();
    let pinned_bundle = direct_export_bundle(session.project(), &[page]).unwrap();
    let pinned_css = String::from_utf8_lossy(
        &pinned_bundle.files[&format!("index.desegnos-layout-{:032x}.css", desktop.as_u128())],
    );
    assert!(pinned_css.contains(&format!("background-color:var(--colour-{pin}, #eef2ff);")));
    assert!(pinned_css.contains(&format!("--colour-{pin}:#eef2ff;")));
    assert!(pinned_css.contains(&format!("--colour-{pin}:#0f172a;")));

    // 3. Transparent page background in Dark appearance emits matching `color-scheme:dark`
    //    and NO `background-color`, preserving genuine alpha=0 transparency.
    session
        .execute(
            session.project().revision,
            Command::SetPageAppearance {
                page_id: page,
                appearance: Some(Appearance::Dark),
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetPageBackground {
                page_id: page,
                background: "transparent".into(),
                style_id: None,
            },
        )
        .unwrap();
    let trans_bundle = direct_export_bundle(session.project(), &[page]).unwrap();
    let trans_css = String::from_utf8_lossy(
        &trans_bundle.files[&format!("index.desegnos-layout-{:032x}.css", desktop.as_u128())],
    );
    assert!(trans_css.contains(":where(:root){color-scheme:dark;}"));
    assert!(
        !trans_css.contains("background-color:"),
        "transparent page must not inject any background-color: {trans_css}"
    );

    // 4. Author `html { background: #1e3a8a }` without `body` background targets `:where(:root)`
    //    so `body` remains transparent; inline `<head><style>@layer theme;...</style>` registers
    //    `@layer desegnos-page-background;` before the inline `<style>` in CSP-safe external CSS.
    let mut single = project();
    let sp = single.home_page_id;
    single.pages[0].background = "#000000".into();
    single.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: format!(
                "<!doctype html><html><head><style>@layer theme; @layer theme {{ html {{ background: #1e3a8a; }} }}</style></head><body><div data-d=\"{card_id}\">Hi</div></body></html>"
            ),
            css: "[data-d] { color: #ffffff; }".into(),
            js: String::new(),
        }
        .into(),
    ));
    let single_bundle = direct_export_bundle(&single, &[sp]).unwrap();
    let single_css = String::from_utf8_lossy(&single_bundle.files["index.css"]);
    let single_html = String::from_utf8_lossy(&single_bundle.files["index.html"]);
    assert!(
        single_css.contains(":where(:root){background-color:#000000;}"),
        "root-styled page must bind fallback to :where(:root) so body stays transparent: {single_css}"
    );
    assert!(
        single_bundle.files.contains_key("desegnos-page-background.css"),
        "inline <head><style> must get preceding CSP-safe layer registration link"
    );
    let link_pos = single_html.find("href=\"desegnos-page-background.css\"").unwrap();
    let style_pos = single_html.find("<style>").unwrap();
    assert!(link_pos < style_pos, "layer registration must precede inline <style>: {single_html}");
}

#[test]
fn des335_v3_shift_left_default_white_responsive_root_body_and_framed_color_scheme() {
    use desegnos_core::{Appearance, CanvasDocument, OutputType, PageCode};

    // 1. Default white `#ffffff` Light authored Social image MUST materialize opaque `#ffffff`
    //    (never silently skipped and rendered transparent in CEF OSR).
    let mut social = project();
    let sp = social.home_page_id;
    social.pages[0].output = OutputType::Image;
    social.pages[0].background = "#ffffff".into();
    social.pages[0].appearance = Some(Appearance::Light);
    social.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: "<main><div style=\"width:120px;height:100px;background:#f2e9cf;opacity:.54\"></div></main>".into(),
            css: "main{position:relative;width:100%;height:360px}".into(),
            js: String::new(),
        }
        .into(),
    ));
    let social_doc = CanvasDocument::for_page(&social, sp).unwrap();
    assert!(
        social_doc.css.contains(
            "@layer desegnos-page-background{:where(:root){color-scheme:light;}:where(body){background-color:#ffffff;}}"
        ),
        "default white Social document must materialize #ffffff background: {}",
        social_doc.css
    );

    // 2. Unconditional author `html{background:#203050}` + conditional `@media(max-width:600px){body{background:#225533}}`
    //    on metadata `#000000` must bind fallback to `:where(:root)`, NEVER `:where(body)`, so inactive media
    //    cannot cause `#000000` to cover `#203050` at desktop widths.
    let mut responsive_root = project();
    let rp = responsive_root.home_page_id;
    responsive_root.pages[0].background = "#000000".into();
    responsive_root.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head></head><body><main><div>Box</div></main></body></html>".into(),
            css: "main{position:relative;width:100%;height:360px}html{background:#203050}@media(max-width:600px){body{background:#225533}}".into(),
            js: String::new(),
        }
        .into(),
    ));
    let root_bundle = direct_export_bundle(&responsive_root, &[rp]).unwrap();
    let root_css = String::from_utf8_lossy(&root_bundle.files["index.css"]);
    assert!(
        root_css.contains(":where(:root){background-color:#000000;}"),
        "conditional body rule must not pull fallback onto body when html has unconditional bg: {root_css}"
    );
    assert!(
        !root_css.contains(":where(body){background-color:#000000;}"),
        "must not emit :where(body) fallback that masks active html bg: {root_css}"
    );

    // 3. Both `html` and `body` conditional (`@media(min-width:800px){html{background:#203050}}` and
    //    `@media(max-width:600px){body{margin:24px;background:#225533}}`) emits `:where(:root)` default
    //    and resets `:where(:root)` to `transparent` under the body's `@media` so body propagates to margins.
    let mut hybrid = project();
    let hp = hybrid.home_page_id;
    hybrid.pages[0].background = "#000000".into();
    hybrid.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head></head><body><main><div>Box</div></main></body></html>".into(),
            css: "@media(min-width:800px){html{background:#203050}}@media(max-width:600px){body{margin:24px;background:#225533}}".into(),
            js: String::new(),
        }
        .into(),
    ));
    let hybrid_bundle = direct_export_bundle(&hybrid, &[hp]).unwrap();
    let hybrid_css = String::from_utf8_lossy(&hybrid_bundle.files["index.css"]);
    assert!(
        hybrid_css.contains(":where(:root){background-color:#000000;}")
            && hybrid_css.contains(":where(:root){background-color:transparent;}:where(body){background-color:#000000;}"),
        "hybrid conditional html+body must yield media-scoped propagation handoff: {hybrid_css}"
    );

    // 4. Framed multi-layout site synchronizes per-child effective `color-scheme` onto each
    //    `#desegnos-layout-{index}` iframe in both directions (CSS, meta, inline layer, and @media).
    let mut framed = project();
    let fp = framed.home_page_id;
    let mut phone = framed.pages[0].sizes[0].clone();
    phone.id = Uuid::new_v4();
    phone.label = "Phone".into();
    phone.width = 390;
    phone.x = 1600.0;
    framed.pages[0].sizes.push(phone);

    // Case 4a: Dark transparent page with explicit light CSS on Desktop and explicit meta light on Phone.
    framed.pages[0].appearance = Some(Appearance::Dark);
    framed.pages[0].background = "transparent".into();
    framed.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head></head><body><main></main></body></html>".into(),
            css: "html{color-scheme:light}".into(),
            js: String::new(),
        }
        .into(),
    ));
    framed.pages[0].sizes[1].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head><meta name=\"color-scheme\" content=\"light\"></head><body><main></main></body></html>".into(),
            css: "main{height:360px}".into(),
            js: String::new(),
        }
        .into(),
    ));
    let dark_shell = direct_export_bundle(&framed, &[fp]).unwrap();
    let dark_shell_css = String::from_utf8_lossy(&dark_shell.files["index.css"]);
    assert!(
        dark_shell_css.contains("#desegnos-layout-0{color-scheme:light}"),
        "dark shell must match desktop child light CSS scheme: {dark_shell_css}"
    );
    assert!(
        dark_shell_css.contains("#desegnos-layout-1{color-scheme:light}"),
        "dark shell must match phone child light meta scheme: {dark_shell_css}"
    );

    // Case 4b: Light white `#ffffff` page with explicit dark CSS (and inline <head><style>@layer) on Desktop
    //          plus conditional `@media (max-width: 500px)` dark scheme on Phone.
    framed.pages[0].appearance = Some(Appearance::Light);
    framed.pages[0].background = "#ffffff".into();
    framed.pages[0].sizes[0].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head><style>@layer theme{html{color-scheme:dark}}</style></head><body><main></main></body></html>".into(),
            css: "main{height:360px}".into(),
            js: String::new(),
        }
        .into(),
    ));
    framed.pages[0].sizes[1].replace_file_code(Some(
        PageCode {
            html: "<!doctype html><html><head></head><body><main></main></body></html>".into(),
            css: "@media (max-width: 500px){html{color-scheme:dark}}".into(),
            js: String::new(),
        }
        .into(),
    ));
    let light_shell = direct_export_bundle(&framed, &[fp]).unwrap();
    let light_shell_css = String::from_utf8_lossy(&light_shell.files["index.css"]);
    assert!(
        light_shell_css.contains("#desegnos-layout-0{color-scheme:dark}"),
        "light shell must match desktop child layered dark scheme: {light_shell_css}"
    );
    assert!(
        light_shell_css.contains("#desegnos-layout-1{color-scheme:dark}")
            && light_shell_css.contains("@media"),
        "light shell must mirror phone conditional dark scheme: {light_shell_css}"
    );
    let desktop_css_name = format!(
        "index.desegnos-layout-{:032x}.css",
        framed.pages[0].sizes[0].id.as_u128()
    );
    let desktop_css = String::from_utf8_lossy(&light_shell.files[&desktop_css_name]);
    assert!(
        desktop_css.contains(":where(body){background-color:#ffffff;}"),
        "light white page with explicit dark scheme must still materialize #ffffff background: {desktop_css}"
    );
}

#[test]
fn des335_v4_dark_transparent_where_root_and_overlapping_media_cascade_priority() {
    use desegnos_core::{Appearance, PageCode};

    let make_site = |appearance: Appearance, css: &str| {
        let mut site = project();
        let fp = site.home_page_id;
        let mut phone = site.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        phone.x = 1600.0;
        site.pages[0].sizes.push(phone);
        site.pages[0].appearance = Some(appearance);
        site.pages[0].background = "transparent".into();
        for sz in &mut site.pages[0].sizes {
            sz.replace_file_code(Some(
                PageCode {
                    html: "<!doctype html><html><head></head><body><main></main></body></html>".into(),
                    css: css.into(),
                    js: String::new(),
                }
                .into(),
            ));
        }
        let bundle = direct_export_bundle(&site, &[fp]).unwrap();
        String::from_utf8_lossy(&bundle.files["index.css"]).into_owned()
    };

    // 1. Dark + transparent authored page with NO explicit author scheme emits `:where(:root){color-scheme:dark;}`
    //    in child CSS and must NOT emit `#desegnos-layout-0{color-scheme:light}` in shell CSS!
    let dark_default_shell = make_site(Appearance::Dark, "main{position:relative;width:100%;height:360px}");
    assert!(
        !dark_default_shell.contains("#desegnos-layout-0{color-scheme:light}"),
        "dark transparent shell must recognize :where(:root) dark fallback and not emit light: {dark_default_shell}"
    );

    // 2. Overlapping @media rules with `!important` priority:
    //    `@media(min-width:600px){html{color-scheme:light!important}}` MUST appear AFTER
    //    `@media(min-width:900px){html{color-scheme:dark}}` in shell.css so light wins at 1440px.
    let imp_shell = make_site(
        Appearance::Light,
        "main{height:360px}@media(min-width:600px){html{color-scheme:light!important}}@media(min-width:900px){html{color-scheme:dark}}",
    );
    let pos_dark = imp_shell.find("{#desegnos-layout-0{color-scheme:dark}}")
        .unwrap_or_else(|| panic!("900px dark rule missing: {imp_shell}"));
    let pos_light = imp_shell.find("{#desegnos-layout-0{color-scheme:light}}")
        .unwrap_or_else(|| panic!("600px light rule missing: {imp_shell}"));
    assert!(pos_dark < pos_light, "!important light rule must be emitted after normal dark rule: {imp_shell}");

    // 3. Overlapping @media rules with specificity (`:root` (0,1,0) vs `html` (0,0,1)):
    let spec_shell = make_site(
        Appearance::Light,
        "main{height:360px}@media(min-width:600px){:root{color-scheme:light}}@media(min-width:900px){html{color-scheme:dark}}",
    );
    let pos_dark = spec_shell.find("{#desegnos-layout-0{color-scheme:dark}}")
        .unwrap_or_else(|| panic!("dark rule missing: {spec_shell}"));
    let pos_light = spec_shell.find("{#desegnos-layout-0{color-scheme:light}}")
        .unwrap_or_else(|| panic!("light rule missing: {spec_shell}"));
    assert!(pos_dark < pos_light, ":root higher specificity must emit after html: {spec_shell}");

    // 4. Overlapping @media rules with `@layer a, b;` (normal: b > a; !important: a > b):
    let layer_shell = make_site(
        Appearance::Light,
        "@layer a,b;main{height:360px}@media(min-width:600px){@layer b{html{color-scheme:light}}}@media(min-width:900px){@layer a{html{color-scheme:dark}}}",
    );
    let pos_dark = layer_shell.find("{#desegnos-layout-0{color-scheme:dark}}")
        .unwrap_or_else(|| panic!("dark rule missing: {layer_shell}"));
    let pos_light = layer_shell.find("{#desegnos-layout-0{color-scheme:light}}")
        .unwrap_or_else(|| panic!("light rule missing: {layer_shell}"));
    assert!(pos_dark < pos_light, "@layer b must emit after @layer a: {layer_shell}");

    let layer_imp_shell = make_site(
        Appearance::Light,
        "@layer a,b;main{height:360px}@media(min-width:600px){@layer a{html{color-scheme:light!important}}}@media(min-width:900px){@layer b{html{color-scheme:dark!important}}}",
    );
    let pos_dark = layer_imp_shell.find("{#desegnos-layout-0{color-scheme:dark}}")
        .unwrap_or_else(|| panic!("dark rule missing: {layer_imp_shell}"));
    let pos_light = layer_imp_shell.find("{#desegnos-layout-0{color-scheme:light}}")
        .unwrap_or_else(|| panic!("light rule missing: {layer_imp_shell}"));
    assert!(pos_dark < pos_light, "@layer a !important must emit after @layer b !important: {layer_imp_shell}");

    // 5. `:root` custom property indirection `color-scheme: var(--scheme)`:
    let var_shell = make_site(
        Appearance::Light,
        ":root{--scheme:dark;color-scheme:var(--scheme)}main{height:360px}",
    );
    assert!(
        var_shell.contains("#desegnos-layout-0{color-scheme:dark}"),
        ":root var(--scheme) must resolve to dark in shell.css: {var_shell}"
    );
}
