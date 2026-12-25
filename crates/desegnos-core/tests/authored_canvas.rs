#[path = "../../../tests/support/legacy_layout.rs"]
mod legacy_layout;

use desegnos_core::{
    Appearance, CanvasDocument, Command, ElementKind, ElementPatch, PageCode, Project, Rect,
    Session, Viewport, direct_export_bundle, empty_element,
};

fn new_project() -> Project {
    Project::new(
        "Authored canvas".into(),
        Viewport { width: 900, height: 650 },
        Appearance::Light,
    ).unwrap()
}

#[test]
fn inspector_edits_appear_on_authored_layers_without_replacing_their_code() {
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let layer = empty_element(ElementKind::Text, Rect { x: 40., y: 70., width: 160., height: 64. });
    let id = layer.id;
    let mut style = layer.style.clone();
    let html = format!("<!doctype html><body><p id='hero' data-desegnos-id='{id}'>Keep this</p></body>");
    let css = "#hero{background-image:linear-gradient(white,black);opacity:.8;}\n#hero:hover{letter-spacing:2px;}";
    let js = "document.querySelector('#hero').dataset.ready='yes';";
    project.pages[0].sizes[0].legacy_elements_mut().push(layer);
    project.pages[0].sizes[0].replace_file_code(Some((PageCode { html: html.clone(), css: css.into(), js: js.into() }).into()));
    let mut session = Session::new(project).unwrap();
    style.opacity = 0.35;
    style.fill = Some("#46217d".into());
    style.radius = 7.;
    style.sizing.min_width = Some(120.);
    style.text_style.size = 30.;
    style.text_style.color = "#ff7700".into();
    session.execute(session.project().revision, Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id: Some(size), rotation: Some(30.), style: Some(style.clone()), ..Default::default()
    }] }).unwrap();
    let check = |project: &Project, opacity: &str| {
        let code = project.pages[0].sizes[0].code().unwrap();
        assert_eq!(code.html, html);
        assert_eq!(code.js, js);
        assert!(code.css.starts_with(css));
        assert_eq!(code.css.matches("/* desegnos-properties */").count(), 1);
        let live = CanvasDocument::for_editor_layout(project, page, size).unwrap();
        let exported = direct_export_bundle(project, &[page]).unwrap();
        assert_eq!(live.css.as_bytes(), exported.files["index.css"]);
        for declaration in [opacity, "background-color: #46217d!important", "min-width: 120px!important",
            "font-size: calc(30 * var(--desegnos-unit,1px))!important", "color: #ff7700!important", "transform:matrix("] {
            assert!(live.css.contains(declaration), "Missing {declaration} in {}", live.css);
        }
    };
    check(session.project(), "opacity: 0.35!important");
    style = session.project().element(id).unwrap().1.style.clone();
    style.opacity = 1.;
    let changed = session.project().apply(session.project().revision, Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id: Some(size), style: Some(style), ..Default::default()
    }] }).unwrap();
    check(&changed, "opacity: 1!important");
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, css);
}

#[test]
fn linked_opacity_updates_each_authored_instance_of_the_shared_layer() {
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let make = |x| empty_element(ElementKind::Box, Rect { x, y: 30., width: 100., height: 64. });
    let (first, second, untouched) = (make(30.), make(160.), make(290.));
    let (a, b) = (first.id, second.id);
    let mut style = first.style.clone();
    project.pages[0].sizes[0].legacy_elements_mut().extend([first, second, untouched]);
    project = project.apply(project.revision, Command::LinkElements { ids: vec![a,b], source_id: None }).unwrap();
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    style.opacity = 0.25;
    let changed = project.apply(project.revision, Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id:a, size_id:Some(size), style:Some(style), ..Default::default()
    }] }).unwrap();
    let document = CanvasDocument::for_editor_layout(&changed, page, size).unwrap();
    assert_eq!(document.css.matches("opacity: 0.25!important;").count(), 2);
    for id in [a,b] {
        assert!(
            document.css.contains(&format!("[data-d=\"{id}\"] > :is(button, a, input, select, textarea):only-child {{\n  opacity: 0.25!important;")),
            "missing opacity rule for {id} in:\n{}",
            document.css
        );
    }
}

#[test]
fn showing_a_materialized_hidden_layer_updates_its_generated_display() {
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let mut layer = empty_element(ElementKind::Box, Rect { x: 30., y: 30., width: 100., height: 64. });
    let id = layer.id;
    layer.visible = false;
    project.pages[0].sizes[0].legacy_elements_mut().push(layer);
    legacy_layout::seed_hybrid_sources(&mut project).unwrap();
    let changed = project.apply(project.revision, Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id:Some(size), visible:Some(true), ..Default::default()
    }] }).unwrap();
    let live = CanvasDocument::for_editor_layout(&changed, page, size).unwrap();
    assert!(live.html.contains("display:var(--desegnos-initial-display)"));
    assert!(live.css.contains("--desegnos-initial-display: block!important;"));
    assert!(live.css.contains("visibility: visible!important;"));
}

#[test]
fn model_insertions_on_authored_layouts_compile_live_and_export_without_resurrecting_omitted_layers() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let omitted = empty_element(ElementKind::Box, Rect { x: 1., y: 1., width: 10., height: 10. });
    let omitted_id = omitted.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(omitted);
    let html = "<!doctype html><html><head></head><body><p id='existing'>Author’s content</p></body></html>";
    project.pages[0].sizes[0].replace_file_code(Some((PageCode {
        html: html.into(), css: "#existing{color:#123456}".into(), js: String::new(),
    }).into()));
    let mut box_layer = empty_element(ElementKind::Box, Rect { x: 80., y: 160., width: 170., height: 90. });
    box_layer.style.fill = Some("#8000ff".into());
    let box_id = box_layer.id;
    let mut project = project.apply(project.revision, Command::InsertElements {
        page_id: page, size_id: Some(size), parent_id: None, index: usize::MAX,
        elements: vec![box_layer], picture_data_uri: None,
    }).unwrap();
    let check = |project: &Project, x| {
        let output = direct_export_bundle(project, &[]).unwrap();
        let live = CanvasDocument::for_editor_layout(project, page, size).unwrap();
        let exported = std::str::from_utf8(&output.files["index.html"]).unwrap();
        for html in [live.html.as_str(), exported] {
            let doc = dom_query::Document::from(html);
            let node = doc.select(&format!("[data-d=\"{box_id}\"]"));
            assert_eq!(node.nodes().len(), 1);
            assert_eq!(node.nodes()[0].node_name().as_deref(), Some("div"));
            assert_eq!(doc.select("#existing").text().as_ref(), "Author’s content");
            assert!(!html.contains(&omitted_id.to_string()), "a deliberately omitted layer must stay omitted");
        }
        let live_doc = dom_query::Document::from(live.html.as_str());
        let box_cls = live_doc
            .select(&format!("[data-d=\"{box_id}\"],[data-desegnos-id=\"{box_id}\"]"))
            .nodes()[0]
            .attr("class")
            .unwrap()
            .split_whitespace()
            .last()
            .unwrap()
            .to_owned();
        let css = std::str::from_utf8(&output.files["index.css"]).unwrap();
        for css in [live.css.as_str(), css] {
            assert!(css.contains("#existing{color:#123456}"));
            let start = css
                .find(&format!(".{box_cls}{{"))
                .or_else(|| css.find(&format!(".{box_cls} {{")))
                .unwrap_or_else(|| panic!("missing .{box_cls} rule in:\n{css}"));
            let rule = css[start..].split_once('}').unwrap().0;
            assert!(
                rule.contains(&format!("left:calc({x} * var(--desegnos-unit))"))
                    || rule.contains(&format!("left: calc({x} * var(--desegnos-unit))")),
                "{rule}"
            );
            assert!(
                rule.contains("background:#8000ff;") || rule.contains("background: #8000ff;"),
                "{rule}"
            );
        }
    };
    check(&project, 80);
    project = project.apply(project.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: box_id, size_id: Some(size), rect: Some(Rect { x: 240., y: 160., width: 170., height: 90. }),
            ..Default::default()
        }],
    }).unwrap();
    check(&project, 240);
    project = project.apply(project.revision, Command::RemoveElements {
        page_id: page, ids: vec![box_id],
    }).unwrap();
    assert!(!CanvasDocument::for_editor_layout(&project, page, size).unwrap().html.contains(&box_id.to_string()));
}

#[test]
fn authored_cut_restores_identity_and_exact_content_without_overwriting_newer_code() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let artwork = empty_element(ElementKind::Button, Rect { x: 70., y: 24., width: 60., height: 22. });
    let id = artwork.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(artwork.clone());
    let html = format!("<!doctype html><html><head></head><body><button data-d=\"{id}\" id='ship'><span>Ship it</span></button><p id='keep'>Keep me</p></body></html>");
    let css = "#ship{background:#e51ba9}#keep{color:navy}".to_owned();
    let js = "document.querySelector('#ship')?.addEventListener('click',()=>document.title='clicked');".to_owned();
    project.pages[0].sizes[0].replace_file_code(Some((PageCode { html: html.clone(), css: css.clone(), js: js.clone() }).into()));
    let paste = project.capture_authored_cut(page, size, &[id]).unwrap().unwrap();
    let mut session = Session::new(project).unwrap();
    let execute = |session: &mut Session, command| session.execute(session.project().revision, command).unwrap();
    execute(&mut session, Command::RemoveElements { page_id: page, ids: vec![id] });
    assert!(session.project().element(id).is_none());
    assert!(!CanvasDocument::for_editor_layout(session.project(), page, size).unwrap().html.contains("Ship it"));
    let after_cut = session.project().pages[0].sizes[0].code().map(|source| source.as_ref()).unwrap().clone();
    assert_eq!(after_cut.css, "#keep{color:navy}", "the cut removes exclusively owned CSS");
    assert!(after_cut.js.is_empty(), "the cut removes the dead listener");
    let mut newer_html = after_cut.clone();
    newer_html.html = newer_html.html.replace("Keep me", "Newer markup");
    let changed = session.project().apply(session.project().revision, Command::SetLayoutCode {
        page_id: page, size_id: size, code: newer_html,
    }).unwrap();
    assert!(changed.apply(changed.revision, paste.clone()).is_err());
    let mut newer_css = after_cut.clone();
    newer_css.css = newer_css.css.replace("navy", "green");
    let changed = session.project().apply(session.project().revision, Command::SetLayoutCode {
        page_id: page, size_id: size, code: newer_css,
    }).unwrap();
    assert!(changed.apply(changed.revision, paste.clone()).unwrap_err().to_string().contains("CSS changed"));
    let mut newer_script = after_cut;
    newer_script.js.push_str("\n// Newer JS survives paste");
    execute(&mut session, Command::SetLayoutCode { page_id: page, size_id: size, code: newer_script.clone() });
    execute(&mut session, paste);
    let restored = &session.project().pages[0].sizes[0];
    assert!(restored.elements().is_empty(), "restoring the last cut artwork keeps PageCode authoritative");
    let projected = desegnos_core::document_layer_projection(session.project(), page, size, id).unwrap();
    assert_eq!(projected.id, artwork.id);
    let code = restored.code().unwrap();
    assert_eq!((&code.html, &code.css), (&html, &css));
    assert_eq!(code.js, format!("{js}\n// Newer JS survives paste"));
    let live = CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
    assert!(live.html.contains("<span>Ship it</span>"));
    assert!(live.patch_script(page).contains("document.title='clicked'"));
    session.undo().unwrap();
    assert!(session.project().element(id).is_none());
    session.redo().unwrap();
    assert_eq!(desegnos_core::document_layer_projection(session.project(), page, size, id).unwrap().id, artwork.id);
    assert!(session.project().has_only_document_layouts());
}

#[test]
fn deleting_layers_cleans_owned_authored_code_but_preserves_shared_rules_and_undo() {
    use desegnos_core::{BoundaryKind, PageSize};
    use uuid::Uuid;
    let mut project = new_project();
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let phone = Uuid::new_v4();
    let new_layer = |kind| empty_element(kind, Rect { x: 20., y: 30., width: 160., height: 100. });
    let mut group = new_layer(ElementKind::Group);
    let child = new_layer(ElementKind::Box);
    let another = new_layer(ElementKind::Box);
    let kept = new_layer(ElementKind::Box);
    let (group_id, child_id, another_id, kept_id) = (group.id, child.id, another.id, kept.id);
    group.children.push(child);
    project.pages[0].sizes[0].legacy_elements_mut().extend([group, another, kept]);
    let group_markup = format!("<section id='hero' data-d='{group_id}'><i data-desegnos-id='{child_id}' id='nested'>Delete</i><b id='untagged'>Also delete</b><b id='future'>Currently visible</b></section>");
    let another_markup = format!("<article data-d='{another_id}' class='shared'></article>");
    let kept_markup = format!("<article id='keep' data-d='{kept_id}' class='shared'></article>");
    let template = "<template><b id='future'>Mounted later</b></template>";
    let class = group_id.simple();
    let original = PageCode {
        html: format!("<!doctype html><html><head><style>#hero+article{{color:red}}.shared{{opacity:1}}</style></head><body>{group_markup}{another_markup}{kept_markup}{template}<script>document.querySelector('#nested')?.addEventListener('focus', () => void 0);</script></body></html>"),
        css: format!(r#"/* general rules must retain their text */
:not(#hero){{outline:0}}
.shared[data-name="[data-d='{group_id}']"]{{color:blue}}
[data-d^="{group_id}"]{{color:silver}}
#hero:hover::before, #keep:is(.shared, .other) {{opacity:.4}}
#future{{color:fuchsia}}
/* desegnos-properties */
[data-desegnos-id="{group_id}"], [data-d="{group_id}"] {{opacity:.6}}
@media (min-width: 300px) {{
  #nested{{animation:keep-spin 1s}}
  [data-desegnos-id = '{child_id}'] > i{{opacity:.3}}
  [data-d='{another_id}'], #untagged{{opacity:.1}}
  #keep{{animation:keep-spin 1s}}
}}
.d-{class}{{width:24px}}
@keyframes keep-spin{{to{{opacity:.9}}}}
"#),
        js: format!("document.getElementById('hero').addEventListener('click', () => void 0);\n\
            document.querySelector(\u{22}[data-desegnos-id='{child_id}']\u{22})?.addEventListener('click', () => void 0);\n\
            document.querySelector('#keep')?.addEventListener('click', () => void 0);\n\
            const unrelated = '\u{23}hero';\n\
            document.querySelector(unrelated)?.addEventListener('click', () => void 0);\n"),
    };
    project.pages[0].sizes[0].replace_file_code(Some((original.clone()).into()));
    let phone_code = PageCode { html: "<!doctype html><div id='hero'>Phone</div>".into(), css: "#hero{color:gold}".into(), js: String::new() };
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        id:phone, label:"Phone".into(), width:390, height:640, x:940., y:0.,
        kind:BoundaryKind::Page, code:Some((phone_code.clone()).into()), elements:Default::default(),
    }.into());
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::DeleteItems {
        elements: vec![(page, group_id), (page, another_id)],
        reference_ids: vec![], pointer_ids: vec![], request_ids: vec![],
        page_ids: vec![], size_ids: vec![], linked_ids: vec![],
    }).unwrap();
    let check = |project: &Project| {
        let page_model = project.page(page).unwrap();
        let size = page_model.size(desktop).unwrap();
        assert_eq!(page_model.size(phone).unwrap().code().map(|source| source.as_ref()), Some(&phone_code));
        assert_eq!(size.elements().iter().map(|e| e.id).collect::<Vec<_>>(), [kept_id]);
        let code = size.code().unwrap();
        assert_eq!(code.html, format!("<!doctype html><html><head><style>.shared{{opacity:1}}</style></head><body>{kept_markup}{template}<script></script></body></html>"));
        assert!(code.css.starts_with(&format!("/* general rules must retain their text */\n:not(#hero){{outline:0}}\n.shared[data-name=\"[data-d='{group_id}']\"]{{color:blue}}\n[data-d^=\"{group_id}\"]{{color:silver}}\n")));
        for deleted_rule in ["#hero:hover", "#nested", "#untagged", &child_id.to_string(), &another_id.to_string(),
            "desegnos-properties", &format!(".d-{class}")] {
            assert!(!code.css.contains(deleted_rule), "stale {deleted_rule} in {}", code.css);
        }
        for preserved in ["#keep:is(.shared, .other) {opacity:.4}", "#keep{animation:keep-spin 1s}", "#future{color:fuchsia}",
            "@keyframes keep-spin{to{opacity:.9}}"] {
            assert!(code.css.contains(preserved), "lost {preserved} in {}", code.css);
        }
        assert!(!code.js.contains("getElementById"));
        assert!(!code.js.contains(&child_id.to_string()));
        assert!(code.js.contains("document.querySelector('#keep')?.addEventListener"));
        assert!(code.js.ends_with("const unrelated = '#hero';\ndocument.querySelector(unrelated)?.addEventListener('click', () => void 0);\n"));
        let live = CanvasDocument::for_editor_layout(project, page, desktop).unwrap();
        assert!(!live.html.contains("Delete"));
        assert!(!live.css.contains("#nested"));
        assert!(live.css.contains("#keep:is(.shared, .other) {opacity:.4}"));
    };
    check(session.project());
    session.undo().unwrap();
    let restored = session.project().page(page).unwrap().size(desktop).unwrap();
    assert_eq!(restored.code().map(|source| source.as_ref()), Some(&original));
    assert_eq!(restored.elements()[0].children[0].id, child_id);
    session.redo().unwrap();
    check(session.project());
}

#[test]
fn a_manual_child_stays_inside_the_authored_parent_and_a_duplicate_remaps_its_slot() {
    use desegnos_core::{BoundaryKind, PageSize};
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let parent = empty_element(ElementKind::Group, Rect { x: 30., y: 40., width: 170., height: 90. });
    let parent_id = parent.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(parent);
    project.pages[0].sizes[0].replace_file_code(Some((PageCode {
        html: format!("<!doctype html><html><body><section id='card' data-d=\"{parent_id}\"><h2>Authored headline</h2></section></body></html>"),
        css: "#card{position:relative}".into(),
        js: String::new(),
    }).into()));
    let mut text = empty_element(ElementKind::Text, Rect { x: 7., y: 11., width: 50., height: 20. });
    text.text = "Manual label".into();
    let text_id = text.id;
    let project = project.apply(project.revision, Command::InsertElements {
        page_id: page, size_id: Some(size), parent_id: Some(parent_id), index: 0,
        elements: vec![text], picture_data_uri: None,
    }).unwrap();
    let copy_id = uuid::Uuid::new_v4();
    let project = project.apply(project.revision, Command::DuplicatePageSize {
        page_id: page, source_size_id: size,
        size: desegnos_core::StoredPageSize {
            id: copy_id, label: "Duplicate".into(), width: 550, height: 650,
            x: 980., y: 0., kind: BoundaryKind::Page, code: None, elements: Default::default(),
        }.into(),
        moves: vec![], reference: vec![],
    }).unwrap();
    let copy = &project.pages[0].size(copy_id).unwrap().elements()[0].children[0];
    assert_ne!(copy.id, text_id);
    for (layout, expected, other) in [(size, text_id, copy.id), (copy_id, copy.id, text_id)] {
        let doc = CanvasDocument::for_editor_layout(&project, page, layout).unwrap();
        let html = dom_query::Document::from(doc.html.as_str());
        assert_eq!(html.select("#card > h2").text().as_ref(), "Authored headline");
        let selector = format!("#card [data-d=\"{expected}\"]");
        assert_eq!(html.select(&selector).text().as_ref(), "Manual label");
        assert!(!doc.html.contains(&other.to_string()));
    }
}

#[test]
fn an_unrestorable_identity_picture_is_rejected_before_cutting() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use desegnos_core::{IdentityAsset, ImportedIdentity};
    use sha2::{Digest, Sha256};

    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let id = uuid::Uuid::new_v4();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
    project.imported_identity = Some(ImportedIdentity {
        source_name: "Synthetic brand".into(),
        source_sha256: "a".repeat(64),
        summary: "A synthetic logo fixture".into(),
        assets: vec![IdentityAsset {
            id, name: "Logo".into(), mime: "image/svg+xml".into(),
            data_uri: format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg)),
            sha256: format!("{:x}", Sha256::digest(svg)),
        }],
        photos: vec![], content: vec![], pages: vec![],
    });
    let mut layer = empty_element(ElementKind::Image, Rect { x: 0., y: 0., width: 8., height: 8. });
    layer.image = Some(id);
    let layer_id = layer.id;
    let layout = &mut project.pages[0].sizes[0];
    layout.legacy_elements_mut().push(layer);
    layout.replace_file_code(Some((PageCode {
        html: format!("<!doctype html><img data-d=\"{layer_id}\" src=\"desegnos-asset:{id}\">"),
        css: String::new(), js: String::new(),
    }).into()));
    project.validate().unwrap();
    let before = project.clone();
    let err = project.capture_authored_cut(page, size, &[layer_id]).unwrap_err();
    assert!(err.to_string().contains("nothing was cut"));
    assert_eq!(project, before);
}

#[test]
fn replacing_a_plain_authored_image_writes_the_same_asset_to_canvas_and_export() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let mut image = empty_element(ElementKind::Image, Rect { x: 10., y: 10., width: 80., height: 40. });
    let old_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
    let (old_picture, old_uri) = Project::prepare_picture_bytes("image/svg+xml", old_svg, 8).unwrap();
    project.pictures.insert(
        old_picture,
        desegnos_core::PictureData::from_data_uri(&old_uri).unwrap(),
    );
    image.image = Some(old_picture);
    let id = image.id;
    let old_src = format!("assets/{}.svg", old_picture.simple());
    let original = format!("<!doctype html><img alt='Keep this text' data-d=\"{id}\" src='{old_src}'>");
    let layout = &mut project.pages[0].sizes[0];
    layout.legacy_elements_mut().push(image);
    layout.replace_file_code(Some((PageCode { html: original.clone(), css: "img{width:100%}".into(), js: "void 0".into() }).into()));
    let mut session = Session::new(project).unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#012345"/></svg>"##;
    let picture_data_uri = format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg));
    let revision = session.project().revision;
    session.execute(revision, Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id: Some(size), picture_data_uri: Some(picture_data_uri), ..Default::default()
    }] }).unwrap();
    let changed = session.project();
    let (_, layer) = changed.element(id).unwrap();
    let asset = format!("assets/{}.svg", layer.image.unwrap().simple());
    let stored = changed.pages[0].size(size).unwrap().code().unwrap();
    assert_eq!(stored.html, original.replace(&format!("src='{old_src}'"), &format!("src=\"{asset}\"")));
    assert_eq!(stored.css, "img{width:100%}");
    assert_eq!(stored.js, "void 0");
    let live = CanvasDocument::for_editor_layout(changed, page, size).unwrap();
    assert_eq!(live.assets[&asset].as_slice(), svg);
    assert!(live.html.contains(&format!("src=\"{asset}\"")));
    let bundle = direct_export_bundle(changed, &[]).unwrap();
    assert_eq!(bundle.files[&asset].as_slice(), svg);
    assert!(String::from_utf8_lossy(&bundle.files["index.html"]).contains(&format!("src=\"{asset}\"")));
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].size(size).unwrap().code().unwrap().html, original);
}

fn audited_button() -> (Project, uuid::Uuid, PageCode) {
    let mut project = new_project();
    let button = empty_element(ElementKind::Box, Rect {
        x: 220., y: 180., width: 160., height: 100.,
    });
    let id = button.id;
    let code = PageCode {
        html: format!("<!doctype html><html><body><main><button data-d=\"{id}\" id=\"authored-button\"><span>Ship it</span></button></main></body></html>"),
        css: "html,body,main{margin:0;background:#39405a;min-height:900px}#authored-button{position:absolute;left:220px;top:180px;width:160px;height:100px;background:#e51ba9;border:0}".into(),
        js: r##"document.querySelector("#authored-button")?.addEventListener("click",()=>document.title="clicked")"##.into(),
    };
    let layout = &mut project.pages[0].sizes[0];
    layout.legacy_elements_mut().push(button);
    layout.replace_file_code(Some((code.clone()).into()));
    (project, id, code)
}

#[test]
fn moving_authored_artwork_changes_live_and_exported_position_and_undo_is_exact() {
    use desegnos_core::ElementMove;
    let (project, id, original_code) = audited_button();
    let page = project.pages[0].id;
    let layout = project.pages[0].base_size_id();
    let mut session = Session::new(project).unwrap();
    let before = session.project().element(id).unwrap().1.rect;
    let landed = Rect { x: 480., y: 304., ..before };
    session.execute(session.project().revision, Command::MoveElements {
        moves: vec![ElementMove {
            id, to_page_id: page, to_parent_id: None, index: 0, size_id: Some(layout), rect: landed,
        }],
    }).unwrap();
    let project = session.project();
    let (_, stored, button) = project.element_with_size(id).unwrap();
    assert_eq!(button.rect, landed);
    let code = stored.code().unwrap();
    assert_eq!((&code.html, &code.js), (&original_code.html, &original_code.js));
    let live = CanvasDocument::for_editor_layout(project, page, layout).unwrap();
    let output = direct_export_bundle(project, &[]).unwrap();
    for css in [live.css.as_str(), std::str::from_utf8(&output.files["index.css"]).unwrap()] {
        assert!(css.contains(&format!("[data-d=\"{id}\"]")));
        assert!(css.contains("translate:260px 124px!important"));
    }
    // Subsequent manual drags update rather than stack position rules.
    let again = project.apply(project.revision, Command::UpdateElements {
        page_id: page, patches: vec![ElementPatch {
            id, size_id: Some(layout), rect: Some(Rect { x: 360., y: 245., ..before }), ..Default::default()
        }],
    }).unwrap();
    let css = &again.pages[0].sizes[0].code().unwrap().css;
    assert_eq!(css.matches("desegnos-position:").count(), 1);
    assert!(css.contains("translate:140px 65px!important"));

    session.undo().unwrap();
    let (_, stored, button) = session.project().element_with_size(id).unwrap();
    assert_eq!(button.rect, before);
    assert_eq!(stored.code().map(|source| source.as_ref()), Some(&original_code));
}

#[test]
fn projected_model_layer_moves_between_authored_layouts_but_custom_markup_cannot_disappear() {
    use desegnos_core::{BoundaryKind, ElementMove, PageSize};
    let (mut project, button_id, _) = audited_button();
    let page = project.pages[0].id;
    let desktop = project.pages[0].base_size_id();
    let phone = uuid::Uuid::new_v4();
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        id: phone, label: "Phone".into(), width: 390, height: 650, x: 1000., y: 0.,
        kind: BoundaryKind::Page,
        code: Some((PageCode { html: "<!doctype html><html><body><main>Phone content</main></body></html>".into(), ..Default::default() }).into()),
        elements: Default::default(),
    }.into());
    let rect = Rect { x: 30., y: 45., width: 80., height: 40. };
    let mut layer = empty_element(ElementKind::Box, rect);
    layer.style.fill = Some("#8200e1".into());
    let purple = layer.id;
    let project = project.apply(project.revision, Command::InsertElements {
        page_id: page, parent_id: None, size_id: Some(desktop), index: 1,
        elements: vec![layer], picture_data_uri: None,
    }).unwrap();
    let command = |id| Command::MoveElements { moves: vec![ElementMove {
        id, to_page_id: page, to_parent_id: None, index: 0, rect, size_id: Some(phone),
    }] };
    let mut session = Session::new(project).unwrap();
    let before = session.project().clone();
    assert!(session.execute(before.revision, command(button_id)).is_err());
    assert_eq!(session.project().pages, before.pages);
    session.execute(before.revision, command(purple)).unwrap();
    let project = session.project();
    let phone_layout = project.page(page).unwrap().size(phone).unwrap();
    assert!(phone_layout.elements().is_empty());
    assert!(phone_layout.document_source().unwrap().layer_index().unwrap().get(purple).is_some());
    let desk = CanvasDocument::for_editor_layout(project, page, desktop).unwrap();
    let dest = CanvasDocument::for_editor_layout(project, page, phone).unwrap();
    assert!(!desk.html.contains(&purple.to_string()));
    assert!(desk.html.contains(&button_id.to_string()));
    assert!(dest.html.contains(&purple.to_string()));
    assert!(dest.css.contains("#8200e1"));
    session.undo().unwrap();
    assert_eq!(session.project().pages, before.pages);
}

#[test]
fn authored_button_copy_keeps_nested_markup_semantic_id_styles_and_click_handler() {
    let (project, id, original_code) = audited_button();
    let page = project.pages[0].id;
    let layout = project.pages[0].base_size_id();
    let copy_id = uuid::Uuid::new_v4();
    let original = project.element(id).unwrap().1.rect;
    let landed = Rect { x: 480., y: 304., ..original };
    let project = project.apply(project.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id, size_id: Some(layout), rect: Some(landed), ..Default::default()
        }],
    }).unwrap();
    let (_, stored, original) = project.element_with_size(id).unwrap();
    let mut unsafe_project = project.clone();
    let code = unsafe_project.pages[0].sizes[0].code_mut().unwrap();
    code.js.push_str("\nwindow.originalButton = document.querySelector(\"button\");");
    assert!(unsafe_project.capture_authored_button(page, layout, id).is_err());
    assert_eq!(unsafe_project.pages[0].sizes[0].elements(), stored.elements());
    let clone = Command::PasteAuthoredButton {
        page_id: page, size_id: layout,
        artwork: Box::new(project.capture_authored_button(page, layout, id).unwrap()),
        copy_id, offset: 16.,
    };
    let mut session = Session::new(project.clone()).unwrap();
    session.execute(project.revision, clone).unwrap();
    let saved = session.project();
    let (_, _, copy) = saved.element_with_size(copy_id).unwrap();
    assert_eq!(copy.rect, Rect { x: 496., y: 320., ..original.rect });
    assert_eq!(saved.element(id).unwrap().1, original);
    let semantic_copy = format!("authored-button-{}", copy_id.simple());
    let live = CanvasDocument::for_editor_layout(saved, page, layout).unwrap();
    let exported = direct_export_bundle(saved, &[]).unwrap();
    for html in [live.html.as_str(), std::str::from_utf8(&exported.files["index.html"]).unwrap()] {
        let doc = dom_query::Document::from(html);
        assert_eq!(doc.select("#authored-button span").text().as_ref(), "Ship it");
        assert_eq!(doc.select(&format!("#{semantic_copy}[data-d=\"{copy_id}\"] span")).text().as_ref(), "Ship it");
    }
    assert!(live.css.contains(&format!("#{semantic_copy}")));
    assert!(live.css.contains("translate:276px 140px!important"));
    assert!(live.patch_script(page).contains(&format!("querySelector(\"#{semantic_copy}\")?.addEventListener")));
    let code = saved.pages[0].sizes[0].code().unwrap();
    assert!(code.js.contains(&original_code.js));
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);
}

#[test]
fn reordering_a_deliberately_omitted_model_layer_does_not_make_it_visible() {
    use desegnos_core::ElementMove;
    let (mut project, _, authored_code) = audited_button();
    let page = project.pages[0].id;
    let layout = &mut project.pages[0].sizes[0];
    let size = layout.id;
    let rect = Rect { x: 0., y: 0., width: 80., height: 40. };
    let omitted = empty_element(ElementKind::Box, rect);
    let id = omitted.id;
    layout.legacy_elements_mut().push(omitted);
    let project = project.apply(project.revision, Command::MoveElements {
        moves: vec![ElementMove {
            id, to_page_id: page, to_parent_id: None, index: 0, size_id: Some(size), rect,
        }],
    }).unwrap();
    assert_eq!(project.pages[0].sizes[0].elements()[0].id, id);
    assert_eq!(project.pages[0].sizes[0].code().map(|source| source.as_ref()), Some(&authored_code));
    let rendered = CanvasDocument::for_editor_layout(&project, page, size).unwrap();
    assert!(!rendered.html.contains(&id.to_string()));
}

#[test]
fn arranging_authored_siblings_reorders_exact_markup_and_undo_restores_both_orders() {
    use desegnos_core::ElementMove;
    let mut project = new_project();
    let page = project.pages[0].id;
    let layout = &mut project.pages[0].sizes[0];
    let size = layout.id;
    let rect = Rect { x: 35., y: 22., width: 80., height: 40. };
    let back = empty_element(ElementKind::Button, rect);
    let front = empty_element(ElementKind::Box, rect);
    let head = "<!DoCtYpE HTML><html><head></head><body><main>";
    let foot = "</main></body></html>";
    let a = format!("<button id='buy' data-d='{}'><span>Buy café</span></button>", back.id);
    let b = format!("<div data-desegnos-id=\"{}\" id='cover'><!-- ✦ --></div>", front.id);
    let middle = "\n  <span id='keep'>Untracked</span>\n  ";
    let code = PageCode {
        html: format!("{head}{a}{middle}{b}{foot}"),
        css: "#cover{position:absolute}".into(),
        js: "document.getElementById('buy').addEventListener('click',()=>{});".into(),
    };
    layout.legacy_elements_mut().extend([back.clone(), front.clone()]);
    layout.replace_file_code(Some((code.clone()).into()));
    let command = Command::MoveElements { moves: vec![ElementMove {
        id: back.id, to_page_id: page, to_parent_id: None, index: 1, rect, size_id: Some(size),
    }] };
    let mut session = Session::new(project.clone()).unwrap();
    session.execute(project.revision, command.clone()).unwrap();
    let live = session.project();
    let layout = live.page(page).unwrap().size(size).unwrap();
    assert_eq!(&layout.elements()[..], &[front.clone(), back.clone()]);
    let expected = PageCode { html: format!("{head}{b}{middle}{a}{foot}"), ..code.clone() };
    assert_eq!(layout.code().map(|source| source.as_ref()), Some(&expected));
    let doc = CanvasDocument::for_editor_layout(live, page, size).unwrap();
    let export = direct_export_bundle(live, &[]).unwrap();
    for html in [doc.html.as_str(), std::str::from_utf8(&export.files["index.html"]).unwrap()] {
        let parsed = dom_query::Document::from(html);
        let tagged = parsed.select("#buy,#cover");
        let ids: Vec<_> = tagged.nodes().iter().filter_map(|node| node.attr("id")).collect();
        assert_eq!(ids.iter().map(|id| id.as_ref()).collect::<Vec<_>>(), ["cover", "buy"]);
    }
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);
    session.redo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().map(|source| source.as_ref()), Some(&expected));

    let independent = project.pages[0].sizes[0].code_mut().unwrap();
    independent.html = format!("{head}<section>{a}</section>{middle}<section>{b}</section>{foot}");
    let mut session = Session::new(project.clone()).unwrap();
    assert!(session.execute(project.revision, command).is_err());
    assert_eq!(session.project().pages, project.pages);
}

#[test]
fn rich_paste_can_repeat_an_independent_event_local_button_handler() {
    let (mut project, id, _) = audited_button();
    let page_id = project.pages[0].id;
    let layout = &mut project.pages[0].sizes[0];
    let size_id = layout.id;
    let code = layout.code_mut().unwrap();
    code.css.push_str(".is-open{color:#398535}");
    code.js = r#"
      document.querySelector('#authored-button')?.addEventListener(
        'click',
        event => {
          event.preventDefault();
          event.currentTarget.classList.toggle('is-open');
        },
      );
    "#.into();
    let original_js = code.js.clone();
    let artwork = Box::new(project.capture_authored_button(page_id, size_id, id).unwrap());
    for _ in 0..2 {
        let copy_id = uuid::Uuid::new_v4();
        project = project.apply(project.revision, Command::PasteAuthoredButton {
            page_id, size_id, artwork: artwork.clone(), copy_id, offset: 16.,
        }).unwrap();
        let js = &project.pages[0].sizes[0].code().unwrap().js;
        assert!(js.contains(&original_js));
        assert!(js.contains(&format!("querySelector(\"#authored-button-{}\")", copy_id.simple())));
    }
    let saved = project.pages[0].sizes[0].code().unwrap();
    assert_eq!(saved.js.matches("event.currentTarget.classList.toggle('is-open')").count(), 3);
    let mut invalid = project.clone();
    invalid.pages[0].sizes[0].code_mut().unwrap().js = r#"
      document.querySelector('#authored-button')?.addEventListener('click', () => {
         document.querySelector('#authored-button').classList.toggle('is-open');
      });
    "#.into();
    assert!(invalid.capture_authored_button(page_id, size_id, id).is_err());
}

#[test]
fn pasted_authored_snapshot_survives_source_edits_and_deletion() {
    let (mut initial, source, old) = audited_button();
    let page_id = initial.pages[0].id;
    let size_id = initial.pages[0].base_size_id();
    // The copied listener is independent even if deletion removes the source's listener.
    let js = "'use strict';\ndocument.querySelector('#authored-button').addEventListener('click', () => document.title = 'old handler');";
    initial.pages[0].sizes[0].code_mut().unwrap().js = js.into();
    let artwork = Box::new(initial.capture_authored_button(page_id, size_id, source).unwrap());
    let moved = Rect { x: 590., y: 310., width: 60., height: 32. };
    let mut changed = initial.apply(initial.revision, Command::UpdateElements {
        page_id,
        patches: vec![ElementPatch {
            id: source, size_id: Some(size_id), rect: Some(moved), ..Default::default()
        }],
    }).unwrap();
    changed = changed.apply(changed.revision, Command::SetLayoutCode {
        page_id, size_id,
        code: PageCode {
            html: old.html.replace("Ship it", "Changed source"),
            css: old.css.replace("#e51ba9", "#68349a"),
            js: js.replace("old handler", "changed handler"),
        },
    }).unwrap();
    let removed = changed.apply(changed.revision, Command::RemoveElements {
        page_id, ids: vec![source],
    }).unwrap();
    for (fixture, keep_source) in [(changed, true), (removed, false)] {
        let mut session = Session::new(fixture.clone()).unwrap();
        let copy_id = uuid::Uuid::new_v4();
        session.execute(fixture.revision, Command::PasteAuthoredButton {
            page_id, size_id, artwork: artwork.clone(), copy_id, offset: 16.,
        }).unwrap();
        if keep_source {
            // A genuinely mixed destination continues to use its existing model.
            let model = session.project().element(copy_id).unwrap().1;
            assert_eq!(model.rect, Rect { x: 236., y: 196., width: 160., height: 100. });
        } else {
            assert!(session.project().has_only_document_layouts());
            let projected = desegnos_core::document_layer_projection(session.project(), page_id, size_id, copy_id).unwrap();
            assert_eq!(projected.id, copy_id);
            let source = session.project().pages[0].sizes[0].code().unwrap();
            for (property, expected) in [
                ("left", "220px"), ("top", "180px"), ("width", "160px"), ("height", "100px"),
            ] {
                assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                    source, copy_id, property, 900.,
                ).as_deref(), Some(expected));
            }
            assert!(source.css.contains("translate:16px 16px!important"));
        }
        let code = session.project().pages[0].sizes[0].code().unwrap();
        let selector = format!("#authored-button-{}", copy_id.simple());
        let doc = dom_query::Document::from(code.html.as_str());
        assert_eq!(doc.select(&format!("main > {selector} span")).text().as_ref(), "Ship it");
        assert_eq!(doc.select("#authored-button").exists(), keep_source);
        assert!(code.css[code.css.rfind(&selector).unwrap()..].contains("#e51ba9"));
        assert!(code.js.starts_with("'use strict';"));
        let copied_handler = code.js.find("old handler").unwrap();
        if keep_source {
            assert!(copied_handler < code.js.find("changed handler").unwrap());
        } else {
            assert!(!code.js.contains("changed handler"));
        }
        let live = CanvasDocument::for_editor_layout(session.project(), page_id, size_id).unwrap();
        assert!(live.patch_script(page_id).contains("old handler"));
        session.undo().unwrap();
        assert_eq!(session.project().pages, fixture.pages);
    }
}

#[test]
fn canvas_placement_after_a_css_edit_keeps_authored_rules_and_undo() {
    use desegnos_core::{CodeDraft, DocumentPlacement, LayoutCodeDraft};
    let (mut project, id, original_code) = audited_button();
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();
    let layout = &mut project.pages[0].sizes[0];
    layout.replace_legacy_elements(Default::default());
    let mut session = Session::new(project).unwrap();

    let authored_css = format!("{}\n#authored-button {{ left: 300px; width: 240px; z-index: 4; }}\n", original_code.css);
    session.execute(session.project().revision, Command::ApplyCodeDrafts {
        layouts: vec![LayoutCodeDraft {
            page_id,
            size_id,
            html: None,
            css: Some(CodeDraft { expected: original_code.css.clone(), text: authored_css.clone() }),
            js: None,
        }],
    }).unwrap();
    let before = Rect { x: 300., y: 180., width: 240., height: 100. };
    let after = Rect { x: 335., y: 207., ..before };
    session.execute(session.project().revision, Command::PlaceDocumentLayers {
        page_id,
        size_id,
        placements: vec![DocumentPlacement { id, before, after }],
    }).unwrap();
    let edited = session.project().pages[0].sizes[0].document_source().unwrap().clone();
    assert!(edited.css.starts_with(&authored_css), "{}", edited.css);
    assert!(edited.css.contains("35px 27px"), "{}", edited.css);
    assert_eq!(edited.html, original_code.html);
    assert_eq!(edited.js, original_code.js);

    session.undo().unwrap();
    let restored = session.project().pages[0].sizes[0].document_source().unwrap();
    assert_eq!(restored.css, authored_css);
    session.redo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].document_source(), Some(&edited));
}

#[test]
fn hover_translate_comments_and_copy_do_not_block_dragging_authored_layers() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let cta = empty_element(ElementKind::Button, Rect { x: 40., y: 40., width: 160., height: 48. });
    let cta_id = cta.id;
    let heading = empty_element(ElementKind::Text, Rect { x: 40., y: 120., width: 320., height: 48. });
    let heading_id = heading.id;
    let shifted = empty_element(ElementKind::Box, Rect { x: 40., y: 200., width: 180., height: 90. });
    let shifted_id = shifted.id;

    project.pages[0].sizes[0].replace_legacy_elements(vec![cta, heading, shifted].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(
            "<!-- translate: 10px -->\n<main>\n  <button class=\"cta\" data-d=\"{cta_id}\">Ship</button>\n  <h1 id=\"heading\" data-d=\"{heading_id}\">Translate: French, Spanish</h1>\n  <div id=\"shifted\" data-d=\"{shifted_id}\">Pinned</div>\n</main>\n<script>const label = \"translate: ok\";</script>"
        ),
        css: concat!(
            "/* translate: 12px 4px */\n",
            ".cta { padding: 10px 20px; }\n",
            ".cta:hover { translate: 0 -2px; }\n",
            "#shifted { translate: 20px 10px; }\n"
        ).into(),
        js: String::new(),
    }.into()));

    // 1. Heading drags freely despite sibling :hover translate, comments, HTML copy, and <script>.
    let after_heading = project.apply(project.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: heading_id,
            size_id: Some(size),
            rect: Some(Rect { x: 140., y: 180., width: 320., height: 48. }),
            ..Default::default()
        }],
    }).expect("sibling :hover translate and copy must not block dragging heading");
    assert!(after_heading.pages[0].sizes[0].code().unwrap().css.contains(".cta:hover { translate: 0 -2px; }"));

    // 2. The CTA button itself also drags freely at rest AND preserves its :hover translate visually
    //    (using relative left/top offset instead of `translate:... !important` which would block :hover).
    let after_cta = after_heading.apply(after_heading.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: cta_id,
            size_id: Some(size),
            rect: Some(Rect { x: 100., y: 90., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).expect("CTA with only :hover translate must drag freely at rest");
    let css = &after_cta.pages[0].sizes[0].code().unwrap().css;
    assert!(css.contains(".cta:hover { translate: 0 -2px; }"));
    assert!(
        css.contains("position:relative!important;left:60px!important;top:50px!important;"),
        "moved hover-translate CTA must use relative offset so :hover translate still composes: {css}"
    );
    assert!(
        !css.contains("translate:60px 50px!important"),
        "moved hover-translate CTA must not emit translate:!important that overrides :hover: {css}"
    );
    // Second drag updates left/top cleanly without stacking.
    let after_cta_2 = after_cta.apply(after_cta.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: cta_id,
            size_id: Some(size),
            rect: Some(Rect { x: 130., y: 110., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).unwrap();
    let css2 = &after_cta_2.pages[0].sizes[0].code().unwrap().css;
    assert_eq!(css2.matches("desegnos-position:").count(), 2);
    assert!(css2.contains("position:relative!important;left:90px!important;top:70px!important;"), "{css2}");

    // 3. Only the element that actually owns a resting `translate:` rule is guarded.
    let err = after_cta.apply(after_cta.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: shifted_id,
            size_id: Some(size),
            rect: Some(Rect { x: 90., y: 240., width: 180., height: 90. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err.0.contains("CSS translate"), "unexpected error: {}", err.0);
}

#[test]
fn keyframes_translate_blocks_only_the_animated_element() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let animated = empty_element(ElementKind::Box, Rect { x: 20., y: 20., width: 120., height: 80. });
    let animated_id = animated.id;
    let static_el = empty_element(ElementKind::Text, Rect { x: 20., y: 140., width: 200., height: 40. });
    let static_id = static_el.id;

    project.pages[0].sizes[0].replace_legacy_elements(vec![animated, static_el].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(
            "<div id=\"hero\" data-d=\"{animated_id}\">Float</div><p id=\"sub\" data-d=\"{static_id}\">Subhead</p>"
        ),
        css: "@keyframes float { to { translate: 0 8px; } }\n#hero { animation: float 2s ease-in-out infinite; }\n".into(),
        js: String::new(),
    }.into()));

    // Sibling without the animation drags freely.
    project.apply(project.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: static_id,
            size_id: Some(size),
            rect: Some(Rect { x: 80., y: 180., width: 200., height: 40. }),
            ..Default::default()
        }],
    }).expect("sibling not referencing @keyframes float must drag freely");

    // Animated element referencing @keyframes float is guarded.
    let err = project.apply(project.revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: animated_id,
            size_id: Some(size),
            rect: Some(Rect { x: 60., y: 60., width: 120., height: 80. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err.0.contains("CSS translate"), "unexpected error: {}", err.0);
}

#[test]
fn responsive_media_translate_respects_active_layout_width_across_base_and_independent_layouts() {
    // 1. Base layout at 900px: `@media (max-width: 1000px)` IS active -> #shifted is protected, sibling drags freely.
    let mut base_900 = Project::new(
        "Responsive 900".into(),
        Viewport { width: 900, height: 650 },
        Appearance::Light,
    ).unwrap();
    let page_900 = base_900.pages[0].id;
    let size_900 = base_900.pages[0].sizes[0].id;
    let shifted_900 = empty_element(ElementKind::Box, Rect { x: 40., y: 200., width: 180., height: 90. });
    let shifted_900_id = shifted_900.id;
    let sibling_900 = empty_element(ElementKind::Text, Rect { x: 40., y: 60., width: 220., height: 40. });
    let sibling_900_id = sibling_900.id;
    base_900.pages[0].sizes[0].replace_legacy_elements(vec![shifted_900, sibling_900].into());
    base_900.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(
            "<div id=\"shifted\" data-d=\"{shifted_900_id}\">Pinned</div><p data-d=\"{sibling_900_id}\">Translate: ok</p>"
        ),
        css: "@media (max-width: 1000px) { #shifted { translate: 20px 10px; } }\n".into(),
        js: String::new(),
    }.into()));

    let err_900 = base_900.apply(base_900.revision, Command::UpdateElements {
        page_id: page_900,
        patches: vec![ElementPatch {
            id: shifted_900_id,
            size_id: Some(size_900),
            rect: Some(Rect { x: 90., y: 240., width: 180., height: 90. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err_900.0.contains("CSS translate"), "900px layout must protect active max-width:1000px translate: {}", err_900.0);

    // Unrelated sibling on 900px layout still drags freely.
    base_900.apply(base_900.revision, Command::UpdateElements {
        page_id: page_900,
        patches: vec![ElementPatch {
            id: sibling_900_id,
            size_id: Some(size_900),
            rect: Some(Rect { x: 100., y: 90., width: 220., height: 40. }),
            ..Default::default()
        }],
    }).expect("sibling without translate must drag freely on 900px layout");

    // 2. Desktop 1440px (media rule INACTIVE) + independent Mobile 390px (media rule ACTIVE).
    let mut multi = Project::new(
        "Responsive Multi".into(),
        Viewport { width: 1440, height: 900 },
        Appearance::Light,
    ).unwrap();
    let page = multi.pages[0].id;
    let desktop_size = multi.pages[0].sizes[0].id;
    let desktop_shifted = empty_element(ElementKind::Box, Rect { x: 40., y: 200., width: 180., height: 90. });
    let desktop_shifted_id = desktop_shifted.id;
    let media_css = "@media (max-width: 1000px) { #shifted { translate: 20px 10px; } }\n";
    multi.pages[0].sizes[0].replace_legacy_elements(vec![desktop_shifted].into());
    multi.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!("<div id=\"shifted\" data-d=\"{desktop_shifted_id}\">Desktop</div>"),
        css: media_css.into(),
        js: String::new(),
    }.into()));

    // Add independent 390px mobile layout with the same @media rule.
    let mut mobile_layout = multi.pages[0].sizes[0].clone();
    let mobile_size = uuid::Uuid::new_v4();
    mobile_layout.id = mobile_size;
    mobile_layout.label = "Mobile".into();
    mobile_layout.width = 390;
    mobile_layout.height = 844;
    mobile_layout.x = 1520.0;
    let mobile_shifted = empty_element(ElementKind::Box, Rect { x: 20., y: 120., width: 160., height: 80. });
    let mobile_shifted_id = mobile_shifted.id;
    mobile_layout.replace_legacy_elements(vec![mobile_shifted].into());
    mobile_layout.replace_file_code(Some(PageCode {
        html: format!("<div id=\"shifted\" data-d=\"{mobile_shifted_id}\">Mobile</div>"),
        css: media_css.into(),
        js: String::new(),
    }.into()));
    multi.pages[0].sizes.push(mobile_layout);
    let mut session = Session::new(multi).unwrap();

    // On 390px independent layout, max-width: 1000px is ACTIVE -> move is rejected.
    let err_mobile = session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: mobile_shifted_id,
            size_id: Some(mobile_size),
            rect: Some(Rect { x: 50., y: 150., width: 160., height: 80. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err_mobile.0.contains("CSS translate"), "390px independent layout must protect active media translate");

    // On 1440px desktop layout, max-width: 1000px is INACTIVE -> move succeeds, appears in Preview/export, and Undoes cleanly.
    let before_desktop_css = session.project().pages[0].sizes[0].code().unwrap().css.clone();
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: desktop_shifted_id,
            size_id: Some(desktop_size),
            rect: Some(Rect { x: 100., y: 260., width: 180., height: 90. }),
            ..Default::default()
        }],
    }).expect("1440px desktop layout must allow moving when max-width:1000px is inactive");

    let live = CanvasDocument::for_editor_layout(session.project(), page, desktop_size).unwrap();
    let exported = direct_export_bundle(session.project(), &[]).unwrap();
    assert!(live.css.contains("translate:60px 60px!important"), "{}", live.css);
    let exported_has_translate = exported.files.values().any(|bytes| {
        std::str::from_utf8(bytes).is_ok_and(|text| {
            let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            compact.contains("translate:60px60px!important")
        })
    });
    assert!(exported_has_translate, "exported bundle must contain desktop layout placement rule");

    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, before_desktop_css);
    assert_eq!(session.project().element(desktop_shifted_id).unwrap().1.rect.x, 40.0);
}

#[test]
fn patch_layout_css_on_native_layout_materializes_source_without_a_mirror_and_undoes_cleanly() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let mut card = empty_element(ElementKind::Box, Rect { x: 40., y: 60., width: 220., height: 120. });
    card.style.fill = Some("#112233".into());
    let card_id = card.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![card].into());
    assert!(project.pages[0].sizes[0].code().is_none());

    let mut session = Session::new(project).unwrap();
    let mut decls = std::collections::BTreeMap::new();
    decls.insert("background".into(), Some("#44aa66".into()));
    decls.insert("border-radius".into(), Some("16px".into()));

    session.execute(session.project().revision, Command::PatchLayoutCss {
        page_id: page,
        size_id: size,
        selector_id: card_id.to_string(),
        breakpoint_max_width: None,
        declarations: decls,
    }).unwrap();

    let code = session.project().pages[0].sizes[0].code().expect("code materialized");
    assert!(!code.html.trim().is_empty(), "PatchLayoutCss must materialize baseline HTML");
    assert!(code.html.contains(&card_id.to_string()), "generated HTML must reference the element");
    assert!(code.css.contains("#44aa66"), "patched CSS must contain new background");

    assert!(session.project().pages[0].sizes[0].document_source().is_some());
    let card = desegnos_core::document_layer_projection(session.project(), page, size, card_id).unwrap();
    assert_eq!(card.style.fill.as_deref(), Some("#44aa66"));
    assert_eq!(card.style.radius, 16.0);

    // One Undo restores exact prior state (size.code == None and original fill/radius).
    session.undo().unwrap();
    assert!(session.project().pages[0].sizes[0].code().is_none());
    let (_, restored) = session.project().element(card_id).unwrap();
    assert_eq!(restored.style.fill.as_deref(), Some("#112233"));
    assert_eq!(restored.style.radius, 0.0);
}

#[test]
fn duplicating_class_styled_authored_layer_isolates_selector_arms_text_and_overrides() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let mut card_a = empty_element(ElementKind::Box, Rect { x: 40., y: 60., width: 200., height: 100. });
    card_a.style.fill = Some("#223344".into());
    let id_a = card_a.id;
    let card_b = empty_element(ElementKind::Box, Rect { x: 300., y: 60., width: 200., height: 100. });
    let id_b = card_b.id;

    project.pages[0].sizes[0].replace_legacy_elements(vec![card_a, card_b].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(
            "<div class=\"hero-card\" data-d=\"{id_a}\">Ref {id_a}</div>\n<div class=\"hero-card\" data-d=\"{id_b}\">Other</div>"
        ),
        css: format!(
            ".hero-card {{ background: #223344; border-radius: 8px; }}\n[data-d=\"{id_a}\"], [data-d=\"{id_b}\"] {{ letter-spacing: 1px; }}\n"
        ),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();
    let bundle = session.project().capture_authored_copy(&[(page, size, id_a)]).unwrap().expect("authored bundle");
    let (cmds, pasted_ids) = session.project().plan_authored_paste(&bundle, page, size, None, 24.0).unwrap();
    let copy_id = pasted_ids[0];
    for cmd in cmds {
        session.execute(session.project().revision, cmd).unwrap();
    }

    let code_after_dup = session.project().pages[0].sizes[0].code().unwrap();
    // 1. Literal text node containing id_a must NOT be rewritten to copy_id.
    assert!(
        code_after_dup.html.contains(&format!("data-d=\"{copy_id}\">Ref {id_a}</div>")),
        "literal UUID text in duplicate must stay intact: {}",
        code_after_dup.html
    );
    // 2. Multi-selector rule must only copy card_a's arm (remapped to copy_id), never duplicate id_b's arm.
    assert_eq!(
        code_after_dup.css.matches(&format!("[data-d=\"{id_b}\"]")).count(),
        1,
        "duplicating card_a must not duplicate id_b selector arm: {}",
        code_after_dup.css
    );

    // 3. Restyling the duplicate via PatchLayoutCss updates only the duplicate, leaving .hero-card and card_a untouched.
    let before_recolor = session.project().pages[0].sizes[0].clone();
    let mut recolor = std::collections::BTreeMap::new();
    recolor.insert("background".into(), Some("#dd3344".into()));
    session.execute(session.project().revision, Command::PatchLayoutCss {
        page_id: page,
        size_id: size,
        selector_id: copy_id.to_string(),
        breakpoint_max_width: None,
        declarations: recolor,
    }).unwrap();

    assert!(session.project().pages[0].sizes[0].document_source().is_some());
    let orig_el = desegnos_core::document_layer_projection(session.project(), page, size, id_a).unwrap();
    let dup_el = desegnos_core::document_layer_projection(session.project(), page, size, copy_id).unwrap();
    assert_eq!(dup_el.style.fill.as_deref(), Some("#dd3344"));
    assert_eq!(orig_el.style.fill.as_deref(), Some("#223344"));
    assert!(session.project().pages[0].sizes[0].code().unwrap().css.contains(".hero-card { background: #223344;"));
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0], before_recolor);
}

#[test]
fn positioned_hover_translate_cta_composes_calc_offsets_and_rejects_uncomposable_modes() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let mut cta = empty_element(ElementKind::Box, Rect { x: 40., y: 40., width: 160., height: 48. });
    cta.name = Some("Absolute CTA".into());
    let mut sticky = empty_element(ElementKind::Box, Rect { x: 240., y: 40., width: 160., height: 48. });
    sticky.name = Some("Sticky CTA".into());
    let mut anchored = empty_element(ElementKind::Box, Rect { x: 440., y: 40., width: 160., height: 48. });
    anchored.name = Some("Right-Anchored CTA".into());
    let cta_id = cta.id;
    let sticky_id = sticky.id;
    let anchored_id = anchored.id;
    let original_css = ".cta { position: absolute; left: 40px; top: 40px; width: 160px; height: 48px; }\n\
         .cta:hover { translate: 0 -2px; }\n\
         .sticky-cta { position: sticky; top: 12px; width: 160px; height: 48px; }\n\
         .sticky-cta:hover { translate: 0 -2px; }\n\
         .right-cta { position: absolute; right: 20px; bottom: 20px; width: 160px; height: 48px; }\n\
         .right-cta:hover { translate: 0 -2px; }\n";
    project.pages[0].sizes[0].replace_legacy_elements(vec![cta, sticky, anchored].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(
            "<button class=\"cta\" data-d=\"{cta_id}\">Go</button>\n\
             <button class=\"sticky-cta\" data-d=\"{sticky_id}\">Stick</button>\n\
             <button class=\"right-cta\" data-d=\"{anchored_id}\">Corner</button>"
        ),
        css: original_css.into(),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();

    // 1. First drag of absolutely positioned CTA by (60, 50) composes via calc() without touching translate.
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: cta_id,
            size_id: Some(size),
            rect: Some(Rect { x: 100., y: 90., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).unwrap();
    let css_after_1 = session.project().pages[0].sizes[0].code().unwrap().css.clone();
    assert!(
        css_after_1.contains("left:calc((40px) + 60px)!important;top:calc((40px) + 50px)!important;"),
        "absolute hover-translate CTA must compose left/top via calc(): {css_after_1}"
    );
    assert!(
        !css_after_1.contains("translate:60px"),
        "absolute hover-translate CTA must not emit translate:!important: {css_after_1}"
    );
    assert!(css_after_1.contains(".cta:hover { translate: 0 -2px; }"));

    // 2. Repeated drag by (-20, 15) updates cleanly without stacking or reverting to translate.
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: cta_id,
            size_id: Some(size),
            rect: Some(Rect { x: 80., y: 105., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).unwrap();
    let css_after_2 = session.project().pages[0].sizes[0].code().unwrap().css.clone();
    assert!(
        css_after_2.contains("left:calc((40px) + 40px)!important;top:calc((40px) + 65px)!important;"),
        "repeated drag must update calc() delta cleanly: {css_after_2}"
    );
    assert!(!css_after_2.contains("translate:40px"));

    // 3. Undo restores drag 1, and a second Undo restores the original CSS verbatim.
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, css_after_1);
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, original_css);

    // 4. Uncomposable positioning modes (sticky, right/bottom-anchored absolute) refuse the drag
    // rather than silently emitting translate:!important and disabling hover.
    let err_sticky = session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: sticky_id,
            size_id: Some(size),
            rect: Some(Rect { x: 260., y: 60., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err_sticky.0.contains("translate"), "unexpected error: {}", err_sticky.0);

    let err_anchored = session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: anchored_id,
            size_id: Some(size),
            rect: Some(Rect { x: 420., y: 60., width: 160., height: 48. }),
            ..Default::default()
        }],
    }).unwrap_err();
    assert!(err_anchored.0.contains("translate"), "unexpected error: {}", err_anchored.0);
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().css, original_css);
}

#[test]
fn update_element_semantics_propagates_to_code_export_and_undo() {
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();

    let (pic_id, pic_uri) = Project::prepare_picture_bytes(
        "image/svg+xml",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#,
        8,
    )
    .unwrap();
    project.pictures.insert(pic_id, desegnos_core::PictureData::from_data_uri(&pic_uri).unwrap());

    let wrapper = empty_element(ElementKind::Box, Rect { x: 10., y: 10., width: 200., height: 100. });
    let mut img_el = empty_element(ElementKind::Image, Rect { x: 10., y: 120., width: 100., height: 80. });
    img_el.image = Some(pic_id);
    let mut link_el = empty_element(ElementKind::Link, Rect { x: 10., y: 220., width: 120., height: 32. });
    link_el.url = Some("https://example.com/docs".into());
    let (wrapper_id, img_id, link_id) = (wrapper.id, img_el.id, link_el.id);

    let original_html = format!(
        "<!doctype html><html><body>\
         <div class=\"hero\" data-d=\"{wrapper_id}\"><p>Hi</p></div>\
         <img data-d=\"{img_id}\" src=\"hero.png\">\
         <a data-d=\"{link_id}\" href=\"https://example.com/docs\">Docs</a>\
         </body></html>"
    );
    project.pages[0].sizes[0].replace_legacy_elements(vec![wrapper, img_el, link_el].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: original_html.clone(),
        css: format!("div[data-d=\"{wrapper_id}\"] {{ padding: 12px; }}"),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::UpdateElementSemantics {
        page_id: page,
        size_id: size,
        element_id: wrapper_id,
        html_tag: Some(Some("section".into())),
        alt_text: None,
        link_new_tab: None,
    }).unwrap();
    session.execute(session.project().revision, Command::UpdateElementSemantics {
        page_id: page,
        size_id: size,
        element_id: img_id,
        html_tag: None,
        alt_text: Some(Some("Team photo".into())),
        link_new_tab: None,
    }).unwrap();
    session.execute(session.project().revision, Command::UpdateElementSemantics {
        page_id: page,
        size_id: size,
        element_id: link_id,
        html_tag: None,
        alt_text: None,
        link_new_tab: Some(true),
    }).unwrap();

    let code = session.project().pages[0].sizes[0].code().unwrap();
    assert!(code.html.contains(&format!("<section class=\"hero\" data-d=\"{wrapper_id}\"><p>Hi</p></section>")), "{}", code.html);
    assert!(code.css.contains(&format!("section[data-d=\"{wrapper_id}\"]")), "{}", code.css);
    assert!(code.html.contains(&format!("<img data-d=\"{img_id}\" src=\"hero.png\" alt=\"Team photo\">")), "{}", code.html);
    assert!(code.html.contains("target=\"_blank\" rel=\"noopener noreferrer\""), "{}", code.html);

    let bundle = direct_export_bundle(session.project(), &[]).unwrap();
    let exported = String::from_utf8(bundle.files["index.html"].clone()).unwrap();
    assert!(exported.contains(&format!("<section class=\"hero\" data-d=\"{wrapper_id}\"><p>Hi</p></section>")), "{exported}");
    assert!(exported.contains("alt=\"Team photo\""), "{exported}");
    assert!(exported.contains("target=\"_blank\" rel=\"noopener noreferrer\""), "{exported}");

    // Clearing semantics removes attributes and restores default <div> tag.
    session.execute(session.project().revision, Command::UpdateElementSemantics {
        page_id: page,
        size_id: size,
        element_id: link_id,
        html_tag: None,
        alt_text: None,
        link_new_tab: Some(false),
    }).unwrap();
    assert!(!session.project().pages[0].sizes[0].code().unwrap().html.contains("target=\"_blank\""));
    session.undo().unwrap();
    assert!(session.project().pages[0].sizes[0].code().unwrap().html.contains("target=\"_blank\""));

    session.undo().unwrap();
    session.undo().unwrap();
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().html, original_html);
}

#[test]
fn convert_layout_layer_updates_code_html_for_button_and_image_and_undoes() {
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let (pic_id, pic_uri) = Project::prepare_picture_bytes(
        "image/svg+xml",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#,
        8,
    )
    .unwrap();
    project.pictures.insert(pic_id, desegnos_core::PictureData::from_data_uri(&pic_uri).unwrap());

    let mut ref_img = empty_element(ElementKind::Image, Rect { x: 220., y: 80., width: 80., height: 80. });
    ref_img.image = Some(pic_id);
    let box_btn = empty_element(ElementKind::Box, Rect { x: 20., y: 20., width: 120., height: 40. });
    let mut box_img = empty_element(ElementKind::Box, Rect { x: 20., y: 80., width: 160., height: 100. });
    box_img.name = Some("Hero cover".into());
    let (ref_id, btn_id, img_id) = (ref_img.id, box_btn.id, box_img.id);

    let original_html = format!(
        "<!doctype html><html><body>\
         <div class=\"cta-box\" data-d=\"{btn_id}\">Buy now</div>\
         <div class=\"pic-box\" data-d=\"{img_id}\"></div>\
         <img data-d=\"{ref_id}\" src=\"assets/{}.svg\" alt=\"Ref\">\
         </body></html>",
        pic_id.simple(),
    );
    project.pages[0].sizes[0].replace_legacy_elements(vec![box_btn, box_img, ref_img].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: original_html.clone(),
        css: format!(".cta-box {{ background: #2563eb; }} div[data-d=\"{btn_id}\"] {{ color: #fff; }}"),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::ConvertLayoutLayer {
        page_id: page,
        size_id: size,
        id: img_id,
        kind: ElementKind::Image,
        image: Some(pic_id),
    }).unwrap();
    session.execute(session.project().revision, Command::ConvertLayoutLayer {
        page_id: page,
        size_id: size,
        id: btn_id,
        kind: ElementKind::Button,
        image: None,
    }).unwrap();

    let code = session.project().pages[0].sizes[0].code().unwrap();
    assert!(code.html.contains(&format!("<button class=\"cta-box\" data-d=\"{btn_id}\" type=\"button\">Buy now</button>")), "{}", code.html);
    assert!(code.css.contains(&format!("button[data-d=\"{btn_id}\"]")), "{}", code.css);
    assert!(code.html.contains(&format!("<img class=\"pic-box\" data-d=\"{img_id}\" src=\"assets/")), "{}", code.html);
    assert!(code.html.contains("alt=\"Hero cover\""), "{}", code.html);

    session.undo().unwrap();
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().unwrap().html, original_html);
}

#[test]
fn group_stack_and_ungroup_retain_code_dom_world_positions_siblings_and_reopen() {
    let mut project = new_project();
    let page = project.home_page_id;
    let width = f64::from(project.pages[0].sizes[0].width);

    let a = empty_element(ElementKind::Box, Rect { x: 20., y: 30., width: 100., height: 40. });
    let b = empty_element(ElementKind::Box, Rect { x: 160., y: 70., width: 80., height: 50. });
    let sibling = empty_element(ElementKind::Box, Rect { x: 300., y: 30., width: 60., height: 40. });
    let (id_a, id_b, id_s) = (a.id, b.id, sibling.id);

    let original_html = format!(
        "<!doctype html><html><body><main>\n\
         <div class=\"card-a\" data-d=\"{id_a}\">A</div>\n\
         <div class=\"card-b\" data-d=\"{id_b}\">B</div>\n\
         <div class=\"sibling\" data-d=\"{id_s}\">S</div>\n\
         </main></body></html>"
    );
    let original_css = ".card-a { position: absolute; left: 20px; top: 30px; width: 100px; height: 40px; }\n\
                        .card-b { position: absolute; left: 160px; top: 70px; width: 80px; height: 50px; }\n\
                        .sibling { position: absolute; left: 300px; top: 30px; width: 60px; height: 40px; }\n";
    project.pages[0].sizes[0].replace_legacy_elements(vec![a, b, sibling].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: original_html.clone(),
        css: original_css.into(),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::GroupElements {
        page_id: page,
        ids: vec![id_a, id_b],
    }).unwrap();
    let group_id = session.project().pages[0].sizes[0].elements()[0].id;
    let grouped_code = session.project().pages[0].sizes[0].code().unwrap().clone();
    assert!(grouped_code.html.contains(&format!("<div data-d=\"{group_id}\">")), "{}", grouped_code.html);
    let g_pos = grouped_code.html.find(&format!("data-d=\"{group_id}\"")).unwrap();
    let a_pos = grouped_code.html.find(&format!("data-d=\"{id_a}\"")).unwrap();
    let b_pos = grouped_code.html.find(&format!("data-d=\"{id_b}\"")).unwrap();
    let s_pos = grouped_code.html.find(&format!("data-d=\"{id_s}\"")).unwrap();
    assert!(g_pos < a_pos && a_pos < b_pos && b_pos < s_pos, "{}", grouped_code.html);

    let g_props = desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        &grouped_code, group_id, "left", width,
    );
    assert_eq!(g_props.as_deref(), Some("20px"));
    let a_left = desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        &grouped_code, id_a, "left", width,
    );
    let b_left = desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        &grouped_code, id_b, "left", width,
    );
    let s_left = desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        &grouped_code, id_s, "left", width,
    );
    assert_eq!(a_left.as_deref(), Some("0"));
    assert_eq!(b_left.as_deref(), Some("140px"));
    assert_eq!(s_left.as_deref(), Some("300px"));

    // Ungroup retains world positions, cleans up wrapper DOM + CSS, and survives save/reopen JSON round-trip.
    session.execute(session.project().revision, Command::UngroupElements {
        page_id: page,
        id: group_id,
    }).unwrap();
    let saved_json = serde_json::to_string(session.project()).unwrap();
    let reopened: Project = serde_json::from_str(&saved_json).unwrap();
    let ungrouped_code = reopened.pages[0].sizes[0].code().unwrap();
    assert!(!ungrouped_code.html.contains(&group_id.to_string()), "{}", ungrouped_code.html);
    assert!(!ungrouped_code.css.contains(&group_id.to_string()), "{}", ungrouped_code.css);
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, id_a, "left", width
        ).as_deref(),
        Some("20px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, id_b, "left", width
        ).as_deref(),
        Some("160px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, id_s, "left", width
        ).as_deref(),
        Some("300px")
    );

    // Undo back to initial state restores exact HTML and CSS.
    session.undo().unwrap();
    session.undo().unwrap();
    let restored = session.project().pages[0].sizes[0].code().unwrap();
    assert_eq!(restored.html, original_html);
    assert_eq!(restored.css, original_css);

    // StackElements emits flex container rules and frees children from position: absolute.
    session.execute(session.project().revision, Command::StackElements {
        page_id: page,
        ids: vec![id_a, id_b],
    }).unwrap();
    let stack_id = session.project().pages[0].sizes[0].elements()[0].id;
    let stack_code = session.project().pages[0].sizes[0].code().unwrap();
    assert!(stack_code.html.contains(&format!("<div data-d=\"{stack_id}\" data-desegnos-layer=\"stack\">")), "{}", stack_code.html);
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            stack_code, stack_id, "display", width
        ).as_deref(),
        Some("flex")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            stack_code, id_a, "position", width
        ).as_deref(),
        Some("static")
    );
}

#[test]
fn group_and_ungroup_preserve_parent_combinator_styles_through_drags_undo_and_reopen() {
    let mut project = new_project();
    let desktop = project.pages[0].sizes[0].id;
    let page = project.home_page_id;
    let mobile = uuid::Uuid::new_v4();
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        elements: Default::default(),
        code: Some(PageCode {
            html: "<p>Other layout intact</p>".into(),
            css: "p { color: #222; }".into(),
            js: String::new(),
        }.into()),
        id: mobile,
        label: "Phone".into(),
        width: 390,
        height: 844,
        kind: desegnos_core::BoundaryKind::Page,
        x: 1200.0,
        y: 0.0,
    }.into());
    let desktop_width = f64::from(project.pages[0].sizes[0].width);

    let card = empty_element(ElementKind::Box, Rect { x: 20., y: 30., width: 100., height: 40. });
    let label = empty_element(ElementKind::Box, Rect { x: 160., y: 70., width: 60., height: 24. });
    let badge = empty_element(ElementKind::Box, Rect { x: 40., y: 35., width: 30., height: 20. });
    let (card_id, label_id, badge_id) = (card.id, label.id, badge.id);

    let original_html = format!(
        "<!doctype html><html><body><main>\n\
         <div class=\"card\" data-d=\"{card_id}\">Card</div>\n\
         <div class=\"label\" data-d=\"{label_id}\">Label</div>\n\
         <div class=\"badge\" data-d=\"{badge_id}\">Badge</div>\n\
         </main></body></html>"
    );
    let original_css = "main > .card { position: absolute; left: 20px; top: 30px; width: 100px; height: 40px; background: rgb(123, 45, 67); }\n\
                        .label { position: absolute; left: 160px; top: 70px; width: 60px; height: 24px; }\n\
                        .badge { position: absolute; left: 40px; top: 35px; width: 30px; height: 20px; background: #ff0; }\n";
    project.pages[0].sizes[0].replace_legacy_elements(vec![card, label, badge].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: original_html.clone(),
        css: original_css.into(),
        js: String::new(),
    }.into()));

    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::GroupElements {
        page_id: page,
        ids: vec![card_id, label_id],
    }).unwrap();
    let group_id = session.project().pages[0].sizes[0].elements()[0].id;
    let code_after_group = session.project().pages[0].sizes[0].code().unwrap();
    let card_style_in_group = desegnos_core::resolve_element_style_from_shared_code_for_width(
        code_after_group,
        card_id,
        &session.project().element(card_id).unwrap().1.style,
        desktop_width,
    );
    assert_eq!(card_style_in_group.fill.as_deref(), Some("#7b2d43"));
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            code_after_group, card_id, "width", desktop_width
        ).as_deref(),
        Some("100px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            code_after_group, card_id, "left", desktop_width
        ).as_deref(),
        Some("0")
    );

    // Two consecutive group drags.
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: group_id,
            size_id: Some(desktop),
            rect: Some(Rect { x: 50., y: 70., width: 200., height: 64. }),
            ..Default::default()
        }],
    }).unwrap();
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id: group_id,
            size_id: Some(desktop),
            rect: Some(Rect { x: 80., y: 90., width: 200., height: 64. }),
            ..Default::default()
        }],
    }).unwrap();

    // Ungroup after two drags and verify Save/Reopen preserves world position (80, 90) over `main > .card`.
    session.execute(session.project().revision, Command::UngroupElements {
        page_id: page,
        id: group_id,
    }).unwrap();
    let saved_json = serde_json::to_string(session.project()).unwrap();
    let reopened: Project = serde_json::from_str(&saved_json).unwrap();
    let ungrouped_code = reopened.pages[0].sizes[0].code().unwrap();
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, card_id, "left", desktop_width
        ).as_deref(),
        Some("80px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, card_id, "top", desktop_width
        ).as_deref(),
        Some("90px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            ungrouped_code, badge_id, "left", desktop_width
        ).as_deref(),
        Some("40px")
    );
    let other = reopened.pages[0].size(mobile).unwrap().code().unwrap();
    assert_eq!(other.html, "<p>Other layout intact</p>");
    assert_eq!(other.css, "p { color: #222; }");

    // Undo Ungroup + both drags + Group restores exact original HTML/CSS.
    for _ in 0..4 {
        session.undo().unwrap();
    }
    let restored = session.project().pages[0].sizes[0].code().unwrap();
    assert_eq!(restored.html, original_html);
    assert_eq!(restored.css, original_css);
}

#[test]
fn moving_edited_authored_subtree_preserves_lost_ancestry_styles_and_source_css() {
    use desegnos_core::{ElementMove, read_state_declarations_from_shared_code,
        resolve_element_css_property_from_shared_code_for_width};
    let mut project = new_project();
    let page = project.home_page_id;
    let layout = &mut project.pages[0].sizes[0];
    let size = layout.id;
    let width = f64::from(layout.width);
    let rect = Rect { x: 28., y: 18., width: 88., height: 44. };
    let mut source = empty_element(ElementKind::Box, rect);
    let destination = empty_element(ElementKind::Box, rect);
    let mut card = empty_element(ElementKind::Box, rect);
    let nested = empty_element(ElementKind::Text, rect);
    let sibling = empty_element(ElementKind::Box, rect);
    let (a, b, c, d, s) = (source.id, destination.id, card.id, nested.id, sibling.id);
    card.children.push(nested);
    source.children.extend([card, sibling]);
    layout.legacy_elements_mut().extend([source, destination]);

    let author_css =
        "/* preserve the original */\n.from > .card { background-color:#193451 !important }\n.from .nested { letter-spacing:3px }\n.from > .card:hover { opacity:.68 }";
    let source_code = PageCode {
        html: format!(
            "<main><section data-d='{a}' class='from'><div data-d='{c}' class='card'>\
             <strong data-d='{d}' class='nested'>Still here</strong></div>\
             <div data-d='{s}' class='card'></div></section><section data-d='{b}'></section></main>"
        ),
        css: author_css.into(),
        js: "/* unchanged */".into(),
    };
    layout.replace_file_code(Some(source_code.clone().into()));
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::MoveElements {
        moves: vec![ElementMove {
            id: c, to_page_id: page, size_id: Some(size), to_parent_id: Some(b),
            index: 0, rect,
        }],
    }).unwrap();

    let check = |project: &Project| {
        let code = project.pages[0].sizes[0].code().unwrap();
        assert!(code.css.starts_with(author_css), "{}", code.css);
        assert!(!code.css.contains("!important!important"), "{}", code.css);
        assert_eq!(code.js, source_code.js);
        assert_eq!(code.layer_index().unwrap().get(c).unwrap().parent, Some(b));
        assert_eq!(code.layer_index().unwrap().get(d).unwrap().parent, Some(c));
        assert_eq!(code.layer_index().unwrap().get(s).unwrap().parent, Some(a));
        let style = |id, property| resolve_element_css_property_from_shared_code_for_width(
            code, id, property, width,
        );
        for id in [c, s] {
            assert!(style(id, "background-color").unwrap().contains("#193451"));
        }
        assert_eq!(style(d, "letter-spacing").as_deref(), Some("3px"));
        let hover = read_state_declarations_from_shared_code(code, c, "hover", width);
        assert_eq!(hover.get("opacity").map(String::as_str), Some("0.68"));
        let dom = CanvasDocument::for_editor_layout(project, page, size).unwrap();
        assert!(dom.css.starts_with(&code.css));
    };
    check(session.project());
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].code().map(|source| source.as_ref()), Some(&source_code));
    session.redo().unwrap();
    check(session.project());
}

#[test]
fn legacy_clipboard_restores_authored_hooks_only_and_rejects_native_slots() {
    use std::collections::BTreeMap;
    use desegnos_core::{CanvasInsertion, CodeDraft};
    let mut project = new_project();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let model = empty_element(ElementKind::Button, Rect {
        x: 30., y: 40., width: 95., height: 34.,
    });
    let id = model.id;
    let before = PageCode {
        html: "<!doctype html><html><body><main><p>Unrelated</p></main></body></html>".into(),
        css: "main {background:#112233}".into(),
        js: "/* Newer JS */".into(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(before.clone().into()));
    let command = |html| Command::RestoreAuthoredCut {
        initialize_empty_layout: false,
        logical_groups: Default::default(),
        dormant_layers: Default::default(),
        private_layer_metadata: Default::default(),
        page_id: page, size_id: size,
        html: CodeDraft { expected: before.html.clone(), text: html },
        css: None, js: None,
        insertions: vec![CanvasInsertion {
            page_id: page, size_id: Some(size), parent_id: None, index: 0,
            elements: vec![model.clone()],
        }],
        pictures: BTreeMap::new(),
    };
    let mut session = Session::new(project.clone()).unwrap();
    for invalid in [
        before.html.replace("Unrelated", "Does not contain the legacy layer"),
        before.html.replace("<p>", &format!("<button data-d='{id}'>Ship</button><p>"))
            .replace("Unrelated", "This unrelated text must not be replaced"),
        before.html.replace("<p>", &format!("<template data-d='{id}' data-desegnos-model></template><p>")),
    ] {
        assert!(session.execute(session.project().revision, command(invalid)).is_err());
        assert_eq!(session.project(), &project);
    }
    let authored = before.html.replace("<p>", &format!("<button data-d='{id}'>Ship</button><p>"));
    session.execute(session.project().revision, command(authored.clone())).unwrap();
    let saved = session.project();
    assert!(saved.has_only_document_layouts());
    assert_eq!(saved.pages[0].sizes[0].code().unwrap().html, authored);
    let canvas = CanvasDocument::for_editor_layout(saved, page, size).unwrap();
    assert!(canvas.html.contains("Ship"));
    assert!(canvas.html.contains("Unrelated"));
    assert!(canvas.patch_script(page).contains("Newer JS"));
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);

    // The conversion decision belongs to the destination layout, not to the
    // whole project: an unrelated legacy phone must remain untouched.
    let mut mixed = project.clone();
    let phone: desegnos_core::PageSize = desegnos_core::StoredPageSize {
        id: uuid::Uuid::new_v4(),
        label: "Phone".into(),
        width: 390, height: 844, x: 1000., y: 0.,
        kind: desegnos_core::BoundaryKind::Page,
        elements: vec![empty_element(ElementKind::Box, Rect {
            x: 4., y: 7., width: 40., height: 50.,
        })].into(),
        code: None,
    }.into();
    mixed.pages[0].sizes.push(phone.clone());
    assert!(!mixed.has_only_document_layouts());
    let moved = mixed.apply(mixed.revision, command(authored)).unwrap();
    assert!(moved.pages[0].sizes[0].document_source().is_some());
    assert_eq!(moved.pages[0].sizes[1], phone);
}

#[test]
fn copying_and_deleting_the_only_legacy_authored_button_still_pastes_visible_source() {
    let mut project = new_project();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let mut control = empty_element(ElementKind::Box, Rect { x: 220., y: 180., width: 160., height: 100. });
    control.name = Some("Authored button".into());
    control.style.fill = Some("#25d181".into());
    let id = control.id;
    project.pages[0].sizes[0].replace_legacy_elements(vec![control].into());
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(r#"<!doctype html><html><body><main><button data-d="{id}" id="authored-button"><span>Ship it</span></button></main></body></html>"#),
        css: "html,body,main{margin:0;background:#39405a;min-height:900px}#authored-button{position:absolute;left:220px;top:180px;width:160px;height:100px;background:#e51ba9;border:0}".into(),
        js: "document.querySelector(\"#authored-button\")?.addEventListener(\"click\",()=>document.title=\"clicked\")".into(),
    }.into()));
    let mut session = Session::new(project).unwrap();
    let bundle = session.project().capture_authored_copy(&[(page, size, id)]).unwrap().unwrap();
    session.execute(session.project().revision, Command::DeleteItems {
        elements: vec![(page,id)], reference_ids: vec![], request_ids: vec![], pointer_ids: vec![],
        page_ids: vec![], size_ids: vec![], linked_ids: vec![],
    }).unwrap();
    let (commands, copied) = session.project().plan_authored_paste(&bundle, page, size, None, 20.).unwrap();
    for command in commands {
        session.execute(session.project().revision, command).unwrap();
    }
    let layout = session.project().page(page).unwrap().size(size).unwrap();
    let document = desegnos_core::CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
    assert!(document.html.contains(&copied[0].to_string()));
    assert!(document.css.contains("#e51ba9"));
    assert!(layout.code().unwrap().js.contains("addEventListener"));
}

#[test]
fn mixed_legacy_clipboard_pastes_authored_and_model_items_as_real_markup() {
    let mut legacy = new_project();
    let page = legacy.home_page_id;
    let size = legacy.pages[0].base_size_id();
    let authored = empty_element(ElementKind::Box, Rect { x: 20., y: 60., width: 100., height: 50. });
    let mut plain = empty_element(ElementKind::Ellipse, Rect { x: 220., y: 150., width: 74., height: 46. });
    plain.name = Some("Mixed native circle".into());
    plain.style.fill = Some("#9c531d".into());
    let (authored_id, plain_id) = (authored.id, plain.id);
    legacy.pages[0].sizes[0].replace_legacy_elements(vec![authored, plain].into());
    legacy.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!("<!doctype html><body><main><button data-d='{authored_id}'>Keep the label</button></main></body>"),
        css: format!("[data-d='{authored_id}']{{position:absolute;left:20px;top:60px;width:100px;height:50px}}"),
        js: String::new(),
    }.into()));
    let bundle = legacy.capture_authored_copy(&[(page, size, authored_id), (page, size, plain_id)])
        .unwrap().expect("mixed clipboard");

    for (project, source_only) in [(legacy, false), (desegnos_core::prepare_document_projects(&new_project()).unwrap(), true)] {
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let before = project.pages[0].sizes[0].clone();
        let mut session = Session::new(project).unwrap();
        let (commands, ids) = session.project()
            .plan_authored_paste_at(&bundle, page, size, None, [13., 17.]).unwrap();
        let [button, circle] = ids.as_slice() else { panic!("two copied layers"); };
        assert_ne!(*button, authored_id);
        assert_ne!(*circle, plain_id);
        assert_eq!(commands.len(), 1);
        for command in commands {
            session.execute(session.project().revision, command).unwrap();
        }
        let layout = &session.project().pages[0].sizes[0];
        let code = layout.code().unwrap();
        assert!(code.html.contains("Keep the label"));
        assert!(!code.html.contains("<template data-desegnos-model"));
        let index = code.layer_index().unwrap();
        assert!(index.get(*button).is_some());
        assert!(index.get(*circle).is_some());
        assert!(code.css.contains("#9c531d"));
        assert!(code.css.contains("233") && code.css.contains("167"), "{}", code.css);
        if source_only {
            assert!(layout.document_source().is_some() && layout.elements().is_empty());
        }
        let after = layout.clone();
        session.undo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0], before);
        session.redo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0], after);
    }
}

#[test]
fn mixed_legacy_clipboard_renders_pictures_from_the_paste_bundle() {
    let mut source = new_project();
    let page = source.home_page_id;
    let size = source.pages[0].base_size_id();
    let authored = empty_element(ElementKind::Box, Rect { x: 20., y: 60., width: 100., height: 50. });
    let image = empty_element(ElementKind::Image, Rect { x: 160., y: 60., width: 120., height: 80. });
    let (authored_id, image_id) = (authored.id, image.id);
    source.pages[0].sizes[0].legacy_elements_mut().push(authored);
    const PICTURE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    source = source.apply(source.revision, Command::InsertElements {
        page_id:page, size_id:Some(size), parent_id:None, index:1,
        elements:vec![image], picture_data_uri:Some(PICTURE.into()),
    }).unwrap();
    let picture = source.pages[0].sizes[0].elements()[1].image.unwrap();
    let bytes = source.picture_bytes(picture).unwrap();
    source.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!("<!doctype html><body><main><div data-d='{authored_id}'>Other layer</div></main></body>"),
        css:String::new(), js:String::new(),
    }.into()));
    let clipboard = source.capture_authored_copy(&[(page,size,authored_id),(page,size,image_id)])
        .unwrap().unwrap();
    let target = desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page = target.home_page_id;
    let size = target.pages[0].base_size_id();
    assert!(!target.has_picture(picture));
    let mut session = Session::new(target).unwrap();
    let (commands, ids) = session.project().plan_authored_paste(&clipboard,page,size,None,21.).unwrap();
    assert_eq!(commands.len(),1);
    assert_eq!(ids.len(),2);
    for command in commands {
        session.execute(session.project().revision,command).unwrap();
    }
    let next = session.project();
    let layout = next.pages[0].sizes[0].document_source().unwrap();
    assert!(layout.html.contains("<img"));
    assert!(!layout.html.contains("data-desegnos-model"));
    assert_eq!(desegnos_core::document_layer_projection(next,page,size,ids[1]).unwrap().image,Some(picture));
    assert_eq!(next.picture_bytes(picture),Some(bytes.clone()));
    let rendered = CanvasDocument::for_editor_layout(next,page,size).unwrap();
    assert!(rendered.assets.values().any(|asset| **asset == bytes.1));
    session.undo().unwrap();
    assert!(session.project().pages[0].sizes[0].document_source().unwrap().layer_index().unwrap().get(ids[1]).is_none());
    session.redo().unwrap();
    assert_eq!(session.project().picture_bytes(picture),Some(bytes));
}

#[test]
fn publishing_css_upgrades_only_the_verified_edited_layout_without_model_writeback() {
    use desegnos_core::{CodeDraft,LayoutCodeDraft};
    let (mut project,id,original_code)=audited_button();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let mut sibling=project.pages[0].sizes[0].clone();
    sibling.id=uuid::Uuid::new_v4();
    sibling.width=400;
    sibling.legacy_elements_mut()[0].id=uuid::Uuid::new_v4();
    sibling.replace_file_code(None);
    project.pages[0].sizes.push(sibling.clone());
    let legacy=project.pages[0].sizes[0].clone();
    let css=format!("{}\n#hero{{color:#333bb1}}\n",original_code.css);
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::PublishCodeDrafts {
        layouts:vec![LayoutCodeDraft {
            page_id:page,size_id:size,html:None,js:None,
            css:Some(CodeDraft { expected:original_code.css.clone(),text:css.clone() }),
        }],
    }).unwrap();
    let current=&session.project().pages[0].sizes[0];
    let code=current.document_source().expect("verified layout published without a model mirror");
    assert!(code.layer_index().unwrap().get(id).is_some());
    assert_eq!(code.css,css);
    assert_eq!(code.js,original_code.js);
    assert!(current.elements().is_empty());
    assert_eq!(session.project().pages[0].sizes[1],sibling);
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0],legacy);
}

#[test]
fn measured_document_style_edit_compares_only_against_same_rest_projection() {
    use desegnos_core::{BrowserContainer, BrowserLayerContainers, CascadeLens, document_layer_projection};
    let project = desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let id = uuid::Uuid::new_v4();
    let sibling = uuid::Uuid::new_v4();
    let source = PageCode {
        html: format!("<main><section><p data-d='{id}'>Alpha</p></section><section><p data-d='{sibling}'>Beta</p></section></main>"),
        css: "main{display:flex;width:1200px}section{container-type:inline-size;flex:1}p{color:#223344}@container(min-width:500px){p{opacity:.6!important;background-color:#ff0000}}".into(),
        js: String::new(),
    };
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::SetLayoutCode {
        page_id: page, size_id: size, code: source.clone(),
    }).unwrap();
    let geometry = BrowserLayerContainers {
        outer: vec![BrowserContainer { names: vec![], width: 600.0 }],
        child: None,
    };
    let project = session.project();
    let layout = project.page(page).unwrap().size(size).unwrap();
    let projected = document_layer_projection(project, page, size, id).unwrap();
    assert_eq!(projected.style.opacity, 1.);
    let mut desired = CascadeLens::from_shared(layout.code().unwrap(), f64::from(layout.width))
        .with_container_geometry(&geometry).element_style(id, &projected.style);
    assert!((desired.opacity - 0.6).abs() < 1e-6);
    assert_eq!(desired.fill.as_deref(), Some("#ff0000"));
    let unchanged = desired.clone();
    desired.opacity = 1.;
    // Both the measured display and desired style travel through the real
    // UpdateElements command (including JSON), not a helper-only CSS patch.
    let cmd = |style| Command::UpdateElements {
        page_id: page, patches: vec![ElementPatch {
            id, size_id: Some(size), style: Some(style),
            document_style_containers: Some(geometry.clone()), ..Default::default()
        }],
    };
    let no_op = session.project().apply(session.project().revision, cmd(unchanged)).unwrap();
    assert_eq!(no_op.page(page).unwrap().size(size).unwrap().code().unwrap().css, source.css);
    let wire = serde_json::to_string(&cmd(desired)).unwrap();
    session.execute(session.project().revision, serde_json::from_str(&wire).unwrap()).unwrap();
    let code = session.project().page(page).unwrap().size(size).unwrap().code().unwrap();
    assert_eq!(code.html, source.html);
    assert!(code.css.contains(&source.css));
    assert!(code.css.contains(&id.to_string()) && code.css.contains("opacity: 1!important"));
    let added = code.css.split(source.css.as_str()).nth(1).unwrap();
    assert!(!added.contains("background") && !added.contains("color:") && !added.contains(&sibling.to_string()));
    session.undo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code().unwrap().css, source.css);
}

#[test]
fn copy_keeps_default_style_at_authored_state_priority() {
    use desegnos_core::{CascadeLens,CascadeState,CascadeWriter};
    use std::collections::BTreeMap;
    let mut project=desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page=project.home_page_id;let size=project.pages[0].base_size_id();
    let id=uuid::Uuid::new_v4();let sibling=uuid::Uuid::new_v4();
    let mut code=PageCode{html:format!(r#"<button class="cta" data-d="{id}">A</button><button class="cta" data-d="{sibling}">B</button>"#),
        css:"@layer ui{.cta{opacity:1!important;&:where(:hover){opacity:.8!important}&:where(:focus){opacity:.7!important}}}".into(),js:String::new()};
    CascadeWriter::apply_inspector_declarations(&mut code,id,900.,BTreeMap::from([("opacity".into(),Some("0.25".into()))])).unwrap();
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::SetLayoutCode{page_id:page,size_id:size,code:code.clone()}).unwrap();
    let bundle=session.project().capture_authored_copy(&[(page,size,id)]).unwrap().unwrap();
    let (commands,ids)=session.project().plan_authored_paste(&bundle,page,size,None,0.).unwrap();
    for command in commands {session.execute(session.project().revision,command).unwrap();}
    let actual=session.project().pages[0].sizes[0].code().unwrap();
    let lens=CascadeLens::new(&actual.html,&actual.css,900.);
    println!("REST_COPY_ACTUAL {}",serde_json::to_string(&**actual).unwrap());
    for target in [id,ids[0]] {
        assert_eq!(lens.get(target,CascadeState::Default,"opacity").unwrap().resolved_value,"0.25");
        assert_eq!(lens.get(target,CascadeState::Hover,"opacity").unwrap().resolved_value,"0.8");
        assert_eq!(lens.get(target,CascadeState::Focus,"opacity").unwrap().resolved_value,"0.7");
    }
    assert_eq!(lens.get(sibling,CascadeState::Default,"opacity").unwrap().resolved_value,"1");
    let after=(**actual).clone();
    session.undo().unwrap();
    assert!(!session.project().pages[0].sizes[0].code().unwrap().html.contains(&ids[0].to_string()));
    session.redo().unwrap();
    assert_eq!(**session.project().pages[0].sizes[0].code().unwrap(),after);
    println!("REST_COPY_FIXTURE {}",serde_json::to_string(&after).unwrap());
    project=desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page=project.home_page_id;let size=project.pages[0].base_size_id();
    let mut target=Session::new(project).unwrap();
    let (commands,ids)=target.project().plan_authored_paste(&bundle,page,size,None,0.).unwrap();
    for command in commands {target.execute(target.project().revision,command).unwrap();}
    let copied=target.project().pages[0].sizes[0].code().unwrap();
    let lens=CascadeLens::new(&copied.html,&copied.css,900.);
    assert_eq!(lens.get(ids[0],CascadeState::Default,"opacity").unwrap().resolved_value,"0.25");
    assert_eq!(lens.get(ids[0],CascadeState::Hover,"opacity").unwrap().resolved_value,"0.8");
    assert_eq!(lens.get(ids[0],CascadeState::Focus,"opacity").unwrap().resolved_value,"0.7");
    println!("REST_CROSS_COPY_FIXTURE {}",serde_json::to_string(&**copied).unwrap());
}

#[test]
fn bundled_ui_icons_are_canonical_editable_source_with_atomic_paint_and_undo() {
    let project = desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let id=uuid::Uuid::new_v4();
    let sibling=uuid::Uuid::new_v4();
    let source=PageCode{html:format!("<main><div data-d='{sibling}'>Peer</div></main>"),css:"main{position:relative}div{color:#123456}".into(),js:"/* untouched */".into()};
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::SetLayoutCode{page_id:page,size_id:size,code:source.clone()}).unwrap();
    let code=desegnos_core::insert_document_icon(&source,id,"menu",Rect{x:110.,y:140.,width:80.,height:64.},"#ff0000").unwrap();
    assert!(code.html.contains("data-d-icon=\"lucide:menu\""));
    assert_eq!(code.html.matches("vector-effect=\"non-scaling-stroke\"").count(),3);
    assert!(code.html.contains("Copyright (c) 2026 Lucide"));
    let previous=session.project().page(page).unwrap().size(size).unwrap().code().unwrap().clone();
    let command=desegnos_core::document_vector_command(page,size,&previous,code.clone());
    session.execute(session.project().revision,command).unwrap();
    let actual=desegnos_core::document_layer_projection(session.project(),page,size,id).unwrap();
    assert!(actual.meta.document_icon);
    assert_eq!(actual.style.stroke.width,2.);
    assert_eq!(actual.style.stroke.color.as_deref(),Some("#ff0000"));
    assert_eq!(actual.style.fill,None);
    let mut style=actual.style.clone();
    style.fill=Some("#1234ab".into());
    style.stroke.color=Some("#00dd66".into());
    style.stroke.width=6.;
    session.execute(session.project().revision,Command::UpdateElements{page_id:page,patches:vec![ElementPatch{id,size_id:Some(size),style:Some(style),..Default::default()}]}).unwrap();
    let after=session.project().page(page).unwrap().size(size).unwrap().code().unwrap().clone();
    assert!(after.html.contains("fill=\"#1234ab\""));
    assert!(after.html.contains("stroke=\"#00dd66\""));
    assert!(after.html.contains("stroke-width=\"6\""));
    assert_eq!(after.css,code.css);
    assert_eq!(after.js,source.js);
    let projected=desegnos_core::document_layer_projection(session.project(),page,size,id).unwrap();
    assert_eq!(projected.style.stroke.width,6.);
    assert_eq!(projected.style.fill.as_deref(),Some("#1234ab"));
    session.undo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code().unwrap().html,code.html);
    session.redo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(size).unwrap().code().unwrap().html,after.html);
    let mut author=(*after).clone();
    author.css.push_str(&format!("[data-d='{id}'] path{{stroke:orange!important}}"));
    assert!(desegnos_core::document_icon_ownership(&author,id).unwrap().stroke);
    assert!(desegnos_core::update_document_icon_paint(&author,id,desegnos_core::DocumentPenPaintEdit::Stroke(Some("red"))).is_err());
    assert!(desegnos_core::update_document_icon_paint(&author,id,desegnos_core::DocumentPenPaintEdit::StrokeWidth(8.)).is_ok());
    assert!(desegnos_core::document_vector_path(&author,id,desegnos_core::DocumentVector::Pen).unwrap().is_none());
}

#[test]
fn parametric_shape_rounding_conversion_resize_and_history_keep_canonical_svg() {
    use desegnos_core::{ParametricShape,ParametricKind,document_parametric_shape,insert_document_parametric_shape,
        update_document_parametric_shape,convert_document_parametric_shape,DocumentVector,document_vector_path};
    let project=desegnos_core::prepare_document_projects(&new_project()).unwrap();
    let page=project.home_page_id;let size=project.pages[0].base_size_id();let id=uuid::Uuid::new_v4();let peer=uuid::Uuid::new_v4();
    let source=PageCode{html:format!("<main><p data-d='{peer}'>Untouched</p></main>"),css:"main{color:red}".into(),js:"/* peer */".into()};
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::SetLayoutCode{page_id:page,size_id:size,code:source.clone()}).unwrap();
    let rect=Rect{x:100.,y:150.,width:300.,height:200.};
    let intent=ParametricShape::new(ParametricKind::Star,rect.width,rect.height);
    let code=insert_document_parametric_shape(&source,id,rect,intent,"#d23456").unwrap();
    assert_eq!(document_parametric_shape(&code,id),Some(intent));
    assert_eq!(document_vector_path(&code,id,DocumentVector::Pen).unwrap().unwrap().nodes.len(),10);
    let current=session.project().page(page).unwrap().size(size).unwrap().code().unwrap().clone();
    session.execute(session.project().revision,desegnos_core::document_vector_command(page,size,&current,code.clone())).unwrap();
    let intent=ParametricShape{count:7,inner_ratio:0.35,corner_radius:12.,..intent};
    let rounded=update_document_parametric_shape(&code,id,intent).unwrap();
    let path=document_vector_path(&rounded,id,DocumentVector::Pen).unwrap().unwrap();
    assert_eq!(path.nodes.len(),28);assert!(path.nodes.iter().any(|p|p.out_handle.is_some()));
    assert_eq!(rounded.css,code.css);
    assert!(rounded.html.contains("fill=\"#d23456\""));assert_eq!(rounded.js,source.js);
    let current=session.project().page(page).unwrap().size(size).unwrap().code().unwrap().clone();
    session.execute(session.project().revision,desegnos_core::document_vector_command(page,size,&current,rounded.clone())).unwrap();
    let current=session.project().page(page).unwrap().size(size).unwrap().code().unwrap().clone();
    let after=Rect{x:rect.x,y:rect.y,width:420.,height:180.};
    let resized=session.project().apply(session.project().revision,Command::UpdateElements{page_id:page,patches:vec![ElementPatch{id,size_id:Some(size),rect:Some(after),document_before:Some(rect),..Default::default()}]}).unwrap();
    let resized=resized.page(page).unwrap().size(size).unwrap().code().unwrap();
    let observed=document_parametric_shape(resized,id).unwrap();
    assert_eq!(observed.size,[420.,180.]);assert_eq!(observed.corner_radius,12.);
    let converted=convert_document_parametric_shape(&rounded,id).unwrap();
    assert!(document_parametric_shape(&converted,id).is_none());
    assert_eq!(document_vector_path(&converted,id,DocumentVector::Pen).unwrap().unwrap(),path);
    assert_eq!(converted.css,rounded.css);
    session.execute(session.project().revision,desegnos_core::document_vector_command(page,size,&current,converted.clone())).unwrap();
    session.undo().unwrap();
    assert_eq!(document_parametric_shape(session.project().page(page).unwrap().size(size).unwrap().code().unwrap(),id),Some(intent));
    session.redo().unwrap();
    assert!(document_parametric_shape(session.project().page(page).unwrap().size(size).unwrap().code().unwrap(),id).is_none());
    for kind in [ParametricKind::Polygon,ParametricKind::Star] {
        for count in [3,60] {for inner_ratio in [0.05,0.95] {
            let shape=ParametricShape{kind,count,inner_ratio,corner_radius:4096.,rotation:15.,size:[120.,180.]};
            let p=shape.path().unwrap();assert!(p.closed);assert!(p.nodes.len()<=240);
            for i in 0..p.nodes.len(){let a=p.nodes[i];let b=p.nodes[(i+1)%p.nodes.len()];assert!((a.x-b.x).hypot(a.y-b.y)>1e-10);}
        }}
    }
    assert!(ParametricShape{count:2,..intent}.path().is_err());
    assert!(ParametricShape{inner_ratio:0.99,..intent}.path().is_err());
    let mut stale=rounded.clone();stale.html=stale.html.replacen("d=\"M","d=\"M0.1 0.1 L",1);assert!(document_parametric_shape(&stale,id).is_none());
}
