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
    project.pages[0].sizes[0].elements.push(layer);
    project.pages[0].sizes[0].code = Some((PageCode { html: html.clone(), css: css.into(), js: js.into() }).into());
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
        let code = project.pages[0].sizes[0].code.as_ref().unwrap();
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
    assert_eq!(session.project().pages[0].sizes[0].code.as_ref().unwrap().css, css);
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
    project.pages[0].sizes[0].elements.extend([first, second, untouched]);
    project = project.apply(project.revision, Command::LinkElements { ids: vec![a,b], source_id: None }).unwrap();
    desegnos_core::migrate_project_to_code(&mut project).unwrap();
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
    project.pages[0].sizes[0].elements.push(layer);
    desegnos_core::migrate_project_to_code(&mut project).unwrap();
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
    project.pages[0].sizes[0].elements.push(omitted);
    let html = "<!doctype html><html><head></head><body><p id='existing'>Author’s content</p></body></html>";
    project.pages[0].sizes[0].code = Some((PageCode {
        html: html.into(), css: "#existing{color:#123456}".into(), js: String::new(),
    }).into());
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
    project.pages[0].sizes[0].elements.push(artwork.clone());
    let html = format!("<!doctype html><html><head></head><body><button data-d=\"{id}\" id='ship'><span>Ship it</span></button><p id='keep'>Keep me</p></body></html>");
    let css = "#ship{background:#e51ba9}#keep{color:navy}".to_owned();
    let js = "document.querySelector('#ship')?.addEventListener('click',()=>document.title='clicked');".to_owned();
    project.pages[0].sizes[0].code = Some((PageCode { html: html.clone(), css: css.clone(), js: js.clone() }).into());
    let paste = project.capture_authored_cut(page, size, &[id]).unwrap().unwrap();
    let mut session = Session::new(project).unwrap();
    let execute = |session: &mut Session, command| session.execute(session.project().revision, command).unwrap();
    execute(&mut session, Command::RemoveElements { page_id: page, ids: vec![id] });
    assert!(session.project().element(id).is_none());
    assert!(!CanvasDocument::for_editor_layout(session.project(), page, size).unwrap().html.contains("Ship it"));
    let after_cut = session.project().pages[0].sizes[0].code.as_deref().unwrap().clone();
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
    assert_eq!(restored.elements[0], artwork);
    let code = restored.code.as_ref().unwrap();
    assert_eq!((&code.html, &code.css), (&html, &css));
    assert_eq!(code.js, format!("{js}\n// Newer JS survives paste"));
    let live = CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
    assert!(live.html.contains("<span>Ship it</span>"));
    assert!(live.patch_script(page).contains("document.title='clicked'"));
    session.undo().unwrap();
    assert!(session.project().element(id).is_none());
    session.redo().unwrap();
    assert_eq!(session.project().element(id).unwrap().1, &artwork);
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
    project.pages[0].sizes[0].elements.extend([group, another, kept]);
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
    project.pages[0].sizes[0].code = Some((original.clone()).into());
    let phone_code = PageCode { html: "<!doctype html><div id='hero'>Phone</div>".into(), css: "#hero{color:gold}".into(), js: String::new() };
    project.pages[0].sizes.push(PageSize {
        id:phone, label:"Phone".into(), width:390, height:640, x:940., y:0.,
        kind:BoundaryKind::Page, code:Some((phone_code.clone()).into()), elements:Default::default(),
    });
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::DeleteItems {
        elements: vec![(page, group_id), (page, another_id)],
        reference_ids: vec![], pointer_ids: vec![], request_ids: vec![],
        page_ids: vec![], size_ids: vec![], linked_ids: vec![],
    }).unwrap();
    let check = |project: &Project| {
        let page_model = project.page(page).unwrap();
        let size = page_model.size(desktop).unwrap();
        assert_eq!(page_model.size(phone).unwrap().code.as_deref(), Some(&phone_code));
        assert_eq!(size.elements.iter().map(|e| e.id).collect::<Vec<_>>(), [kept_id]);
        let code = size.code.as_ref().unwrap();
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
    assert_eq!(restored.code.as_deref(), Some(&original));
    assert_eq!(restored.elements[0].children[0].id, child_id);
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
    project.pages[0].sizes[0].elements.push(parent);
    project.pages[0].sizes[0].code = Some((PageCode {
        html: format!("<!doctype html><html><body><section id='card' data-d=\"{parent_id}\"><h2>Authored headline</h2></section></body></html>"),
        css: "#card{position:relative}".into(),
        js: String::new(),
    }).into());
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
        size: PageSize {
            id: copy_id, label: "Duplicate".into(), width: 550, height: 650,
            x: 980., y: 0., kind: BoundaryKind::Page, code: None, elements: Default::default(),
        },
        moves: vec![], reference: vec![],
    }).unwrap();
    let copy = &project.pages[0].size(copy_id).unwrap().elements[0].children[0];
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
    layout.elements.push(layer);
    layout.code = Some((PageCode {
        html: format!("<!doctype html><img data-d=\"{layer_id}\" src=\"desegnos-asset:{id}\">"),
        css: String::new(), js: String::new(),
    }).into());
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
    layout.elements.push(image);
    layout.code = Some((PageCode { html: original.clone(), css: "img{width:100%}".into(), js: "void 0".into() }).into());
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
    let stored = changed.pages[0].size(size).unwrap().code.as_ref().unwrap();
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
    assert_eq!(session.project().pages[0].size(size).unwrap().code.as_ref().unwrap().html, original);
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
    layout.elements.push(button);
    layout.code = Some((code.clone()).into());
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
    let code = stored.code.as_ref().unwrap();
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
    let css = &again.pages[0].sizes[0].code.as_ref().unwrap().css;
    assert_eq!(css.matches("desegnos-position:").count(), 1);
    assert!(css.contains("translate:140px 65px!important"));

    session.undo().unwrap();
    let (_, stored, button) = session.project().element_with_size(id).unwrap();
    assert_eq!(button.rect, before);
    assert_eq!(stored.code.as_deref(), Some(&original_code));
}

#[test]
fn projected_model_layer_moves_between_authored_layouts_but_custom_markup_cannot_disappear() {
    use desegnos_core::{BoundaryKind, ElementMove, PageSize};
    let (mut project, button_id, _) = audited_button();
    let page = project.pages[0].id;
    let desktop = project.pages[0].base_size_id();
    let phone = uuid::Uuid::new_v4();
    project.pages[0].sizes.push(PageSize {
        id: phone, label: "Phone".into(), width: 390, height: 650, x: 1000., y: 0.,
        kind: BoundaryKind::Page,
        code: Some((PageCode { html: "<!doctype html><html><body><main>Phone content</main></body></html>".into(), ..Default::default() }).into()),
        elements: Default::default(),
    });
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
    assert_eq!(project.element_with_size(purple).unwrap().1.id, phone);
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
    let code = unsafe_project.pages[0].sizes[0].code.as_mut().unwrap();
    code.js.push_str("\nwindow.originalButton = document.querySelector(\"button\");");
    assert!(unsafe_project.capture_authored_button(page, layout, id).is_err());
    assert_eq!(unsafe_project.pages[0].sizes[0].elements, stored.elements);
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
    let code = saved.pages[0].sizes[0].code.as_ref().unwrap();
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
    layout.elements.push(omitted);
    let project = project.apply(project.revision, Command::MoveElements {
        moves: vec![ElementMove {
            id, to_page_id: page, to_parent_id: None, index: 0, size_id: Some(size), rect,
        }],
    }).unwrap();
    assert_eq!(project.pages[0].sizes[0].elements[0].id, id);
    assert_eq!(project.pages[0].sizes[0].code.as_deref(), Some(&authored_code));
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
    layout.elements.extend([back.clone(), front.clone()]);
    layout.code = Some((code.clone()).into());
    let command = Command::MoveElements { moves: vec![ElementMove {
        id: back.id, to_page_id: page, to_parent_id: None, index: 1, rect, size_id: Some(size),
    }] };
    let mut session = Session::new(project.clone()).unwrap();
    session.execute(project.revision, command.clone()).unwrap();
    let live = session.project();
    let layout = live.page(page).unwrap().size(size).unwrap();
    assert_eq!(&layout.elements[..], &[front.clone(), back.clone()]);
    let expected = PageCode { html: format!("{head}{b}{middle}{a}{foot}"), ..code.clone() };
    assert_eq!(layout.code.as_deref(), Some(&expected));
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
    assert_eq!(session.project().pages[0].sizes[0].code.as_deref(), Some(&expected));

    let independent = project.pages[0].sizes[0].code.as_mut().unwrap();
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
    let code = layout.code.as_mut().unwrap();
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
        let js = &project.pages[0].sizes[0].code.as_ref().unwrap().js;
        assert!(js.contains(&original_js));
        assert!(js.contains(&format!("querySelector(\"#authored-button-{}\")", copy_id.simple())));
    }
    let saved = project.pages[0].sizes[0].code.as_ref().unwrap();
    assert_eq!(saved.js.matches("event.currentTarget.classList.toggle('is-open')").count(), 3);
    let mut invalid = project.clone();
    invalid.pages[0].sizes[0].code.as_mut().unwrap().js = r#"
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
    initial.pages[0].sizes[0].code.as_mut().unwrap().js = js.into();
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
        let model = session.project().element(copy_id).unwrap().1;
        assert_eq!(model.rect, Rect { x: 236., y: 196., width: 160., height: 100. });
        let code = session.project().pages[0].sizes[0].code.as_ref().unwrap();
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
fn canvas_position_rule_is_co_editable_and_syncs_both_ways_with_code() {
    use desegnos_core::{CodeDraft, ElementMove, LayoutCodeDraft};
    let (project, id, original_code) = audited_button();
    let page = project.pages[0].id;
    let size = project.pages[0].base_size_id();
    let mut session = Session::new(project).unwrap();
    let initial_rect = session.project().element(id).unwrap().1.rect;

    // 1. Canvas -> Code: drag creates a placement rule.
    let dragged = Rect { x: 320., y: 230., ..initial_rect };
    session.execute(session.project().revision, Command::MoveElements {
        moves: vec![ElementMove {
            id, to_page_id: page, to_parent_id: None, index: 0, size_id: Some(size), rect: dragged,
        }],
    }).unwrap();
    let after_drag_css = session.project().pages[0].sizes[0].code.as_ref().unwrap().css.clone();
    assert!(after_drag_css.contains("translate:100px 50px!important;"));

    // 2. Code -> Canvas: reformat (like malva), edit translate/width/height, and add an extra property.
    let edited_css = format!(
        "{}\n/* desegnos-position:{id} 100 50 - - */\n[data-d=\"{id}\"],\n[data-desegnos-id=\"{id}\"] {{\n  translate: 140px 80px !important;\n  width: 240px !important;\n  height: 120px !important;\n  z-index: 4;\n}}\n/* end desegnos-position */\n",
        original_code.css
    );
    session.execute(session.project().revision, Command::ApplyCodeDrafts {
        layouts: vec![LayoutCodeDraft {
            page_id: page,
            size_id: size,
            html: None,
            css: Some(CodeDraft { expected: after_drag_css.clone(), text: edited_css.clone() }),
            js: None,
        }],
    }).unwrap();
    let synced_rect = session.project().element(id).unwrap().1.rect;
    assert_eq!(synced_rect, Rect { x: 360., y: 260., width: 240., height: 120. });

    // 3. Canvas -> Code again: dragging on top of the Code-edited rule succeeds and keeps extra declarations.
    let moved_again = Rect { x: 380., y: 245., width: 240., height: 120. };
    session.execute(session.project().revision, Command::UpdateElements {
        page_id: page,
        patches: vec![ElementPatch {
            id, size_id: Some(size), rect: Some(moved_again), ..Default::default()
        }],
    }).unwrap();
    let css_after_second_drag = &session.project().pages[0].sizes[0].code.as_ref().unwrap().css;
    assert_eq!(css_after_second_drag.matches("desegnos-position:").count(), 1);
    assert!(css_after_second_drag.contains("translate:160px 65px!important;"), "{css_after_second_drag}");
    assert!(css_after_second_drag.contains("width:240px!important;"), "{css_after_second_drag}");
    assert!(css_after_second_drag.contains("height:120px!important;"), "{css_after_second_drag}");
    assert!(css_after_second_drag.contains("z-index:4;"), "{css_after_second_drag}");

    // 4. Undo reverts both the drag and the Code edit atomically.
    session.undo().unwrap();
    assert_eq!(session.project().element(id).unwrap().1.rect, synced_rect);
    assert_eq!(session.project().pages[0].sizes[0].code.as_ref().unwrap().css, edited_css);
    session.undo().unwrap();
    assert_eq!(session.project().element(id).unwrap().1.rect, dragged);
    assert_eq!(session.project().pages[0].sizes[0].code.as_ref().unwrap().css, after_drag_css);
    session.redo().unwrap();
    assert_eq!(session.project().element(id).unwrap().1.rect, synced_rect);

    // 5. Removing the placement rule in Code syncs position back to the un-translated origin.
    let mut removed_rule_code = session.project().pages[0].sizes[0].code.as_deref().unwrap().clone();
    removed_rule_code.css = original_code.css.clone();
    session.execute(session.project().revision, Command::SetLayoutCode {
        page_id: page, size_id: size, code: removed_rule_code,
    }).unwrap();
    let reset_rect = session.project().element(id).unwrap().1.rect;
    assert_eq!((reset_rect.x, reset_rect.y), (initial_rect.x, initial_rect.y));

    // 6. Deleting a layer with a formatted placement rule cleans up both the rule and its markers.
    session.undo().unwrap();
    session.execute(session.project().revision, Command::RemoveElements {
        page_id: page, ids: vec![id],
    }).unwrap();
    let after_delete_css = &session.project().pages[0].sizes[0].code.as_ref().unwrap().css;
    assert!(!after_delete_css.contains("desegnos-position"), "{after_delete_css}");
    assert!(!after_delete_css.contains(&id.to_string()), "{after_delete_css}");
}
