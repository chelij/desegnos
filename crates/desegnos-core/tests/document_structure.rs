use desegnos_core::{
    Appearance, BoundaryKind, Command, DocumentStructure, PageCode, PageSize, Project, Rect,
    Session, Viewport,
};
use dom_query::Document;
use std::collections::BTreeMap;
use uuid::Uuid;

fn uid(id: u128) -> Uuid {
    Uuid::from_u128(id)
}

fn fixture(code: PageCode) -> (Project, Uuid, Uuid) {
    let mut project = Project::new(
        "Document structure".into(),
        Viewport {
            width: 900,
            height: 650,
        },
        Appearance::Light,
    )
    .unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(code.into()));
    (project, page, size)
}

fn sources(project: &Project, size: Uuid) -> &desegnos_core::SharedPageCode {
    project.pages[0].size(size).unwrap().code().unwrap()
}

fn rect(x: f64, y: f64) -> Rect {
    Rect {
        x,
        y,
        width: 95.,
        height: 50.,
    }
}

#[test]
fn document_insertion_counts_existing_layer_names_without_rebuilding_model_roots() {
    let [old, extreme, inserted] = [uid(14), uid(15), uid(16)];
    let (project, page, size) = fixture(PageCode {
        html: format!("<main><div data-d='{old}' data-d-name='Rectangle 7'></div>+            <div data-d='{extreme}' data-d-name='Rectangle 4294967295'></div></main>"),
        css: String::new(), js: String::new(),
    });
    let mut session = Session::new(project).unwrap();
    let mut element = desegnos_core::empty_element(desegnos_core::ElementKind::Box, rect(20., 35.));
    element.id = inserted;
    session.execute(session.project().revision, Command::InsertElements {
        page_id: page, size_id: Some(size), parent_id: None, index: usize::MAX,
        elements: vec![element], picture_data_uri: None,
    }).unwrap();
    let index = sources(session.project(), size).layer_index().unwrap();
    assert_eq!(index.roots(), &[old, extreme, inserted]);
    assert_eq!(index.get(inserted).unwrap().name.as_deref(), Some("Rectangle 8"));
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size).layer_index().unwrap().roots(), &[old, extreme]);
}

#[test]
fn document_find_replace_is_atomic_across_layouts_and_preserves_identity() {
    let layer = uid(20);
    let other = uid(21);
    let phone = uid(22);
    let original = PageCode {
        html: format!(r#"<main><button id="cta" data-d="{layer}">Approve</button></main>"#),
        css: "#cta:hover{opacity:.8}/* Approve */".into(),
        js: "document.querySelector('#cta').onclick=()=>console.log('Approve')".into(),
    };
    let (mut project, page, size) = fixture(original.clone());
    let phone_source = PageCode {
        html: original.html.replace(&layer.to_string(), &other.to_string()),
        ..original.clone()
    };
    let mut layout = project.pages[0].sizes[0].clone();
    layout.id = phone;
    layout.width = 390;
    layout.label = "Phone".into();
    layout.x = 1400.;
    layout.replace_file_code(Some(phone_source.clone().into()));
    project.pages[0].sizes.push(layout);
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::ProjectFindReplace {
        query: "Approve".into(), replacement: "Commit".into(),
        scope: "text".into(), case_sensitive: true,
    }).unwrap();
    for (layout, before) in [(size, &original), (phone, &phone_source)] {
        let actual = sources(session.project(), layout);
        assert_eq!(actual.html, before.html.replace(">Approve<", ">Commit<"));
        assert_eq!((&actual.css, &actual.js), (&before.css, &before.js));
        assert!(session.project().page(page).unwrap().size(layout).unwrap().elements().is_empty());
    }
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
    assert_eq!(&**sources(session.project(), phone), &phone_source);
    let before = session.project().clone();
    let rejected = session.execute(session.project().revision, Command::ProjectFindReplace {
        query: layer.to_string(), replacement: uid(30).to_string(),
        scope: "all".into(), case_sensitive: true,
    }).unwrap_err();
    assert!(rejected.to_string().contains("cannot change layer identities"));
    assert_eq!(session.project(), &before);
}

#[test]
fn canonical_code_edits_cannot_reintroduce_empty_model_placeholders() {
    let layer = uid(16);
    let original = PageCode {
        html: format!(r#"<main><div data-d="{layer}">Visible layer</div></main>"#),
        css: String::new(),
        js: String::new(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();
    for attribute in ["data-desegnos-model", "DATA-DESEGNOS-MODEL", "Data-Desegnos-Model"] {
        let replaced = PageCode {
            html: format!(r#"<main><template data-d="{layer}" {attribute}></template></main>"#),
            ..original.clone()
        };
        let result = session.execute(session.project().revision, Command::SetLayoutCode {
            page_id: page, size_id: size, code: replaced,
        }).unwrap_err();
        assert!(result.to_string().contains("no legacy artwork to expand"), "{result}");
        let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
        assert!(!session.can_undo());
    }
}

#[test]
fn document_group_stack_and_ungroup_are_measured_and_undo_in_one_step() {
    let [parent, a, b, c, group] = [uid(1), uid(2), uid(3), uid(4), uid(5)];
    for stack in [false, true] {
        let original = PageCode {
            html: format!("<main data-d='{parent}' style='position:relative'>\n\
                <button data-d='{a}' class='tile'>First</button>\n\
                <!-- keep this -->\n\
                <button data-d='{b}' class='tile'>Last</button>\n\
                <button data-d='{c}' class='tile'>Other</button>\n</main>"),
            css: "/* untouched */\r\nmain > .tile { background-color:#335577; }\r\n.tile:hover { opacity:.82; }\r\nmain > .tile:nth-child(3) { color:#663344; }\r\nmain > .tile:nth-child(3):hover { color:#3300dd; }".into(),
            js: "/* unrelated JS */".into(),
        };
        let (project, page, size) = fixture(original.clone());
        let mut session = Session::new(project).unwrap();
        let group_cmd = Command::StructureDocumentLayers {
            page_id: page,
            size_id: size,
            edit: DocumentStructure::Group {
                group_id: group,
                rects: BTreeMap::from([(b, rect(155., 90.)), (a, rect(20., 75.))]),
                stack,
            },
        };
        session
            .execute(session.project().revision, group_cmd)
            .unwrap();
        let grouped = sources(session.project(), size).clone();
        let index = grouped.layer_index().unwrap();
        let value = |source, target, property| {
            desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                source, target, property, 900.,
            )
        };
        if stack {
            assert_eq!(index.get(group).unwrap().children, [a, b]);
            assert_eq!(index.get(group).unwrap().parent, Some(parent));
            assert_eq!(index.get(c).unwrap().parent, Some(parent));
            assert_eq!(index.get(parent).unwrap().children, [group, c]);
            assert_eq!(value(&grouped, group, "left").as_deref(), Some("20px"));
            assert_eq!(value(&grouped, group, "display").as_deref(), Some("flex"));
            assert_eq!(value(&grouped, b, "position").as_deref(), Some("static"));
        } else {
            assert_eq!(index.logical_members(group), Some(&[a, b][..]));
            assert_eq!(index.editor_parent(a), Some(group));
            assert_eq!(index.editor_parent(b), Some(group));
            assert_eq!(index.get(group).unwrap().parent, Some(parent));
            assert!(index.get(group).unwrap().virtual_group);
            assert_eq!(index.get(parent).unwrap().children, [a, b, group, c]);
            assert!(desegnos_core::document_hook_declares_no_box(&grouped, group, 900.));
            assert_eq!(grouped.html, original.html);
            assert_eq!(grouped.css, original.css);
            assert_eq!(value(&grouped, a, "left"), None);
            assert_eq!(value(&grouped, b, "left"), None);
        }
        assert!(grouped.html.contains("<!-- keep this -->"));
        assert!(grouped.css.contains(&original.css));
        assert_eq!(grouped.js, original.js);
        assert_eq!(
            value(&grouped, a, "background-color").as_deref(),
            Some("#335577")
        );
        assert_eq!(
            value(&grouped, c, "background-color").as_deref(),
            Some("#335577")
        );
        assert_eq!(value(&grouped, c, "color").as_deref(), Some("#663344"),
            "an untouched sibling must not lose its slot-dependent paint");
        assert_eq!(desegnos_core::read_state_declarations_from_shared_code(
            &grouped, c, "hover", 900.,
        ).get("color").map(String::as_str), Some("#3300dd"),
            "an untouched sibling must also retain its slot-dependent Hover paint");
        assert!(session.project().pages[0].sizes[0].elements().is_empty());
        session.undo().unwrap();
        let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
        session.redo().unwrap();
        assert_eq!(sources(session.project(), size), &grouped);

        session
            .execute(
                session.project().revision,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: DocumentStructure::Ungroup {
                        group_id: group,
                        rects: if stack {
                            BTreeMap::from([(a, rect(20., 75.)), (b, rect(20., 125.))])
                        } else {
                            BTreeMap::new()
                        },
                    },
                },
            )
            .unwrap();
        let ungrouped = sources(session.project(), size);
        let index = ungrouped.layer_index().unwrap();
        assert!(index.get(group).is_none());
        assert_eq!(index.get(parent).unwrap().children, [a, b, c]);
        assert!(ungrouped.css.contains(&original.css));
        assert!(ungrouped.html.contains("<!-- keep this -->"));
        if stack {
            assert_eq!(value(ungrouped, b, "left").as_deref(), Some("20px"));
        } else {
            assert_eq!(ungrouped.html, original.html);
            assert_eq!(value(ungrouped, a, "left"), None);
            assert_eq!(value(ungrouped, b, "left"), None);
            assert!(ungrouped.logical_groups().is_empty());
        }
        assert_eq!(value(ungrouped, c, "position"), None);
        assert_eq!(value(ungrouped, c, "color").as_deref(), Some("#663344"));
        session.undo().unwrap();
        assert_eq!(sources(session.project(), size), &grouped);
    }
}

#[test]
fn grouping_does_not_elevate_a_hover_that_originally_lost_to_important_rest_paint() {
    let [first, second, stationary, group] = [uid(35), uid(36), uid(37), uid(38)];
    let original = PageCode {
        html: format!("<main><div data-d='{first}'></div><div data-d='{second}'></div>+                      <div class='tile' data-d='{stationary}'></div></main>"),
        css: ".tile:nth-child(3){background:#004599!important}+              .tile:nth-child(3):hover{background:#dc4533}".into(),
        js: String::new(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::StructureDocumentLayers {
        page_id: page, size_id: size,
        edit: DocumentStructure::Group {
            group_id: group, stack: false,
            rects: BTreeMap::from([(first, rect(20., 30.)), (second, rect(150., 30.))]),
        },
    }).unwrap();
    let grouped = sources(session.project(), size);
    // Pure metadata-only Group leaves HTML and CSS byte-identical so `:nth-child(3)`
    // and its `!important` rest paint stay intact without synthesizing any override rules.
    assert_eq!(grouped.html, original.html);
    assert_eq!(grouped.css, original.css);
    assert!(!grouped.css.contains("@layer desegnos-override"));
    let hover = |source: &desegnos_core::SharedPageCode| {
        desegnos_core::read_state_declarations_from_shared_code(source, stationary, "hover", 900.)
    };
    assert_eq!(hover(grouped), hover(&original.into()));
}

#[test]
fn document_clipboard_copies_svg_ids_and_listeners_without_mutating_source() {
    let [card, icon, target] = [uid(1), uid(2), uid(3)];
    let original = PageCode {
        html: format!(r##"<main><section id="card" data-d="{card}"><svg data-d="{icon}" width="48" height="30">
         <defs><linearGradient id="abc"><stop stop-color="red"/></linearGradient><path id="shape" d="M0 0L20 0L20 20Z"/></defs>
         <use href="#shape" xlink:href="#shape" fill="url(#abc)"/></svg><span>Keep {icon} in ordinary text</span>
         </section><article data-d="{target}">Unchanged</article></main>"##),
        css: "#card { color:#abc; box-shadow:none; }\n#card svg { fill:url('#abc'); }\narticle { opacity:.73; }".into(),
        js: "document.getElementById('card').addEventListener('click', () => { window.clicked = true; });".into(),
    };
    let (project, page, size) = fixture(original.clone());
    let bundle = project
        .capture_authored_copy(&[(page, size, card)])
        .unwrap()
        .unwrap();
    assert!(project.authored_clipboard_is_document_only(&bundle));
    let (commands, new_ids) = project
        .plan_authored_paste(&bundle, page, size, None, 16.)
        .unwrap();
    let [new_card] = new_ids.as_slice() else {
        panic!("one copied subtree")
    };
    let mut session = Session::new(project).unwrap();
    for command in commands {
        session
            .execute(session.project().revision, command)
            .unwrap();
    }
    let pasted = sources(session.project(), size);
    assert!(pasted.css.starts_with(&original.css));
    assert!(pasted.js.contains(&original.js));
    assert!(pasted.html.contains("Unchanged"));
    let index = pasted.layer_index().unwrap();
    let new_icon = index.get(*new_card).unwrap().children[0];
    assert_ne!(new_icon, icon);
    let dom = Document::from(pasted.html.as_str());
    let sel = |id, descendant| format!(r#"[data-d="{id}"] {descendant}"#);
    let section = dom.select(&format!(r#"[data-d="{new_card}"]"#));
    let duplicated_id = section.nodes()[0].attr("id").unwrap().to_string();
    assert_ne!(duplicated_id, "card");
    let gradient = dom.select(&sel(new_icon, "linearGradient")).nodes()[0]
        .attr("id")
        .unwrap()
        .to_string();
    let shape = dom.select(&sel(new_icon, "defs path")).nodes()[0]
        .attr("id")
        .unwrap()
        .to_string();
    assert_ne!(gradient, "abc");
    assert_ne!(shape, "shape");
    let use_node = dom.select(&sel(new_icon, "use"));
    let attributes = use_node.nodes()[0].attrs();
    assert_eq!(
        attributes
            .iter()
            .filter(|a| a.name.local.as_ref() == "href")
            .map(|a| a.value.to_string())
            .collect::<Vec<_>>(),
        [format!("#{shape}"), format!("#{shape}")]
    );
    assert_eq!(
        use_node.nodes()[0].attr("fill").unwrap().to_string(),
        format!("url(#{gradient})")
    );
    assert!(
        pasted
            .css
            .contains(&format!("#{duplicated_id} {{ color:#abc;"))
    );
    assert!(pasted.css.contains(&format!("fill:url('#{gradient}')")));
    assert!(
        pasted
            .js
            .contains(&format!(r#"getElementById("{duplicated_id}")"#))
    );
    assert!(
        pasted
            .html
            .contains(&format!("Keep {icon} in ordinary text"))
    );
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
}

#[test]
fn document_cut_paste_is_atomic_and_keeps_identity_across_layouts() {
    let [child, parent, target] = [uid(1), uid(2), uid(3)];
    let original = PageCode {
        html: format!(r#"<main data-d="{parent}"><button id="card" data-d="{child}">Keep me</button></main>"#),
        css: "#card { color:#884411; }\nmain { background-color: white; }".into(),
        js: "document.getElementById('card').addEventListener('click', () => { window.count = 1; });".into(),
    };
    let (mut project, page, source) = fixture(original.clone());
    let destination = Uuid::new_v4();
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        id: destination,
        label: "Phone".into(),
        width: 390,
        height: 844,
        kind: BoundaryKind::Page,
        x: 1050.,
        y: 0.,
        elements: Default::default(),
        code: Some(
            PageCode {
                html: format!("<main data-d='{target}'></main>"),
                ..PageCode::default()
            }
            .into(),
        ),
    }.into());
    let bundle = project
        .capture_authored_copy(&[(page, source, child)])
        .unwrap()
        .unwrap();
    let move_to = |parent_id| Command::MoveDocumentClipboard {
        bundle: bundle.clone(),
        page_id: page,
        size_id: destination,
        parent_id,
        offset: 0.,
                offset_xy: None,
    };
    let mut session = Session::new(project.clone()).unwrap();
    assert!(
        session
            .execute(session.project().revision, move_to(Some(uid(777))))
            .is_err()
    );
    assert_eq!(session.project(), &project);
    let mut modified = project.clone();
    modified.pages[0].sizes[0].code_mut().unwrap().html =
        original.html.replace("Keep me", "Latest");
    assert!(
        modified
            .apply(modified.revision, move_to(Some(target)))
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    assert!(
        modified.pages[0].sizes[0]
            .code()
            .unwrap()
            .html
            .contains("Latest")
    );

    let revision = session.project().revision;
    session.execute(revision, move_to(Some(target))).unwrap();
    assert_eq!(session.project().revision, revision + 1);
    let moved = sources(session.project(), destination);
    assert_eq!(
        moved.layer_index().unwrap().get(child).unwrap().parent,
        Some(target)
    );
    assert!(moved.html.contains("Keep me"));
    assert!(moved.css.contains("#884411"));
    assert!(moved.js.contains("getElementById(\"card\")"));
    assert!(
        sources(session.project(), source)
            .layer_index()
            .unwrap()
            .get(child)
            .is_none()
    );
    assert!(
        sources(session.project(), source)
            .css
            .contains("main { background-color: white; }")
    );
    assert!(
        session.project().pages[0]
            .sizes
            .iter()
            .all(|layout| layout.elements().is_empty())
    );
    session.undo().unwrap();
    assert_eq!(session.project().pages, project.pages);
}

#[test]
fn document_clipboard_transfers_owned_clip_and_removes_abandoned_definition() {
    use desegnos_core::{
        DocumentVector, PathNode, VectorPath, document_vector_path, set_document_clip,
    };
    let card = uid(11);
    let path = VectorPath {
        nodes: vec![
            PathNode::corner(0., 0.),
            PathNode::corner(1., 0.),
            PathNode::corner(0., 1.),
        ],
        closed: true,
    };
    let start = set_document_clip(
        &PageCode {
            html: format!("<main><div data-d='{card}'></div></main>"),
            css: "main { background:#123456; }".into(),
            js: String::new(),
        },
        card,
        Some(&path),
    )
    .unwrap();
    let (project, page, size) = fixture(start.clone());
    let bundle = project
        .capture_authored_copy(&[(page, size, card)])
        .unwrap()
        .unwrap();
    let (cmds, ids) = project
        .plan_authored_paste(&bundle, page, size, None, 0.)
        .unwrap();
    let mut session = Session::new(project).unwrap();
    for command in cmds {
        session
            .execute(session.project().revision, command)
            .unwrap();
    }
    let duplicate = ids[0];
    let source = sources(session.project(), size);
    assert_eq!(
        document_vector_path(source, duplicate, DocumentVector::Clip).unwrap(),
        Some(path.clone())
    );
    assert_eq!(
        document_vector_path(source, card, DocumentVector::Clip).unwrap(),
        Some(path.clone())
    );
    assert_eq!(
        source.css.matches(&format!("d-clip-{duplicate}")).count(),
        1
    );

    session
        .execute(
            session.project().revision,
            Command::RemoveElements {
                page_id: page,
                ids: vec![card],
            },
        )
        .unwrap();
    let after = sources(session.project(), size);
    assert!(!after.html.contains(&format!("d-clip-{card}")));
    assert!(!after.css.contains(&format!("d-clip-{card}")));
    assert_eq!(
        document_vector_path(after, duplicate, DocumentVector::Clip).unwrap(),
        Some(path)
    );
    assert!(after.css.contains("main { background:#123456; }"));
    session.undo().unwrap();
    assert!(
        sources(session.project(), size)
            .html
            .contains(&format!("d-clip-{card}"))
    );
}

#[test]
fn same_layout_paste_recovers_deleted_class_but_not_over_live_newer_css() {
    let card = uid(21);
    let original = PageCode {
        html: format!(
            "<main><div class='card' data-d='{card}'>Original</div><aside>Unaffected</aside></main>"
        ),
        css: "/* untouched */\r\n.card { color:#ff3344; }\naside { color:#334455; }".into(),
        js: String::new(),
    };
    let (project, page, size) = fixture(original);
    let clip = project
        .capture_authored_copy(&[(page, size, card)])
        .unwrap()
        .unwrap();
    let without = project
        .apply(
            project.revision,
            Command::RemoveElements {
                page_id: page,
                ids: vec![card],
            },
        )
        .unwrap();
    let no_class = sources(&without, size);
    assert!(
        !no_class.css.contains("#ff3344"),
        "last consumer removed: {}",
        no_class.css
    );
    let paste = |project: Project| {
        let (cmds, ids) = project
            .plan_authored_paste(&clip, page, size, None, 0.)
            .unwrap();
        let mut session = Session::new(project).unwrap();
        for command in cmds {
            session
                .execute(session.project().revision, command)
                .unwrap();
        }
        (sources(session.project(), size).clone(), ids[0])
    };
    let (restored, new_id) = paste(without.clone());
    assert!(restored.css.starts_with(&no_class.css));
    assert!(
        restored
            .css
            .contains(&format!(r#"@scope ([data-d="{new_id}"]"#))
    );
    assert!(restored.css.contains("color:#ff3344"));
    assert!(restored.css.contains(":scope:is(.card)"));

    let newer = without
        .apply(
            without.revision,
            Command::SetLayoutCode {
                page_id: page,
                size_id: size,
                code: PageCode {
                    html: no_class.html.replace("<aside>", "<aside class='card'>"),
                    css: format!("{}\n.card {{ color:#116622; }}", no_class.css),
                    js: no_class.js.clone(),
                },
            },
        )
        .unwrap();
    let (after, _) = paste(newer.clone());
    assert_eq!(after.css, sources(&newer, size).css);
    assert!(after.css.contains("#116622"));
    assert!(!after.css.contains("#ff3344"));
}

#[test]
fn atomic_same_layout_cut_preserves_owned_clip_and_ancestry_paint() {
    use desegnos_core::{
        DocumentVector, PathNode, VectorPath, document_vector_path, set_document_clip,
    };
    let [source_parent, layer, target_parent] = [uid(31), uid(32), uid(33)];
    let path = VectorPath {
        nodes: vec![
            PathNode::corner(0., 0.),
            PathNode::corner(1., 0.),
            PathNode::corner(1., 1.),
        ],
        closed: true,
    };
    let original = set_document_clip(&PageCode {
        html: format!(r#"<main><section data-d='{source_parent}' class='old'>
            <article class='card' data-d='{layer}' id='same'>Still same</article></section>
            <section data-d='{target_parent}' class='new'></section></main>"#),
        css: ".old > .card {color:#aa3355} .old > .card:hover {opacity:.61}".into(),
        js: "document.getElementById('same').addEventListener('click', () => { window.count = 1; });".into(),
    }, layer, Some(&path)).unwrap();
    let (project, page, size) = fixture(original.clone());
    let clip = project
        .capture_authored_copy(&[(page, size, layer)])
        .unwrap()
        .unwrap();
    let mut session = Session::new(project).unwrap();
    session
        .execute(
            session.project().revision,
            Command::MoveDocumentClipboard {
                bundle: clip,
                page_id: page,
                size_id: size,
                parent_id: Some(target_parent),
                offset: 0.,
                offset_xy: None,
            },
        )
        .unwrap();
    let moved = sources(session.project(), size);
    assert_eq!(
        moved.layer_index().unwrap().get(layer).unwrap().parent,
        Some(target_parent)
    );
    assert_eq!(
        document_vector_path(moved, layer, DocumentVector::Clip).unwrap(),
        Some(path)
    );
    assert_eq!(moved.css.matches(&format!("d-clip-{layer}")).count(), 1);
    assert_eq!(moved.js, original.js);
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            moved, layer, "color", 900.
        )
        .as_deref(),
        Some("#aa3355")
    );
    assert_eq!(
        desegnos_core::read_state_declarations_from_shared_code(moved, layer, "hover", 900.)
            .get("opacity")
            .map(String::as_str),
        Some("0.61")
    );
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
}

#[test]
fn duplicate_of_moved_document_layer_compounds_only_its_managed_translate() {
    let layer = uid(789);
    let work = PageCode {
        html: format!("<main><div id='shape' data-d='{layer}'>Original</div></main>"),
        css: "/* keep */\r\n#shape{position:absolute;left:100px;top:90px;width:95px;height:50px}".into(),
        js: String::new(),
    };
    let (project, page, size) = fixture(work);
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::PlaceDocumentLayers {
        page_id: page, size_id: size,
        placements: vec![desegnos_core::DocumentPlacement {
            id: layer, before: rect(100., 90.), after: rect(138., 81.),
        }],
    }).unwrap();
    let original = sources(session.project(), size).clone();
    let snapshot = session.project().capture_authored_copy(&[(page, size, layer)]).unwrap().unwrap();
    let (commands, copied) = session.project().plan_authored_paste(&snapshot, page, size, None, 16.).unwrap();
    assert_eq!(commands.len(), 1);
    session.execute(session.project().revision, commands.into_iter().next().unwrap()).unwrap();
    let after = sources(session.project(), size);
    assert!(after.css.starts_with(&original.css));
    assert!(after.css.contains(&format!("desegnos-position:{}", copied[0])));
    assert_eq!(desegnos_core::resolve_element_css_property_for_width(&after.html, &after.css, copied[0], "translate", 900.)
        .as_deref(), Some("54px 7px"));
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &original);
}

#[test]
fn promoting_and_pasting_a_document_component_stays_source_only() {
    let layer = uid(875);
    let code = PageCode {
        html: format!("<main><button data-d='{layer}' aria-label='Primary'>Send</button></main>"),
        css: "main{position:relative;}button{width:95px;height:50px;background:#1275cb}".into(),
        js: "// untouched".into(),
    };
    let (project, page, size) = fixture(code.clone());
    let mut session = Session::new(project).unwrap();
    let new_layer = uid(876);
    session.execute(session.project().revision, Command::LinkDocumentLayer {
        page_id: page, size_id: size, id: layer, rects: BTreeMap::from([(layer, rect(0., 0.))]),
    }).unwrap();
    let linked = sources(session.project(), size).clone();
    assert_eq!(linked.css, code.css);
    let definition = desegnos_core::DocumentComponentIndex::for_layout(session.project(), page, size)
        .unwrap().instance(layer).unwrap().definition;
    session.execute(session.project().revision, Command::PasteLayoutLinkedInstances {
        page_id: page, size_id: size, items: vec![desegnos_core::LinkedPasteInstance {
            id: new_layer, source_id: layer, page_id: page, parent_id: None, index: 1, rect: rect(200., 60.),
        }],
    }).unwrap();
    let pasted = sources(session.project(), size);
    assert!(session.project().page(page).unwrap().size(size).unwrap().elements().is_empty());
    assert_eq!(desegnos_core::DocumentComponentIndex::for_layout(session.project(), page, size)
        .unwrap().instance(new_layer).unwrap().definition, definition);
    assert!(pasted.html.contains("Send"));
    assert_eq!(pasted.js, code.js);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &linked);
}

#[test]
fn document_boundary_creation_and_duplication_do_not_reintroduce_model_artwork() {
    let layer = uid(330);
    let markup = format!("<main><button data-d=\"{layer}\" id=\"launch\">Launch</button></main>");
    let css = format!("[data-d=\"{layer}\"] {{ color: var(--pin); }}");
    let js = format!(r#"document.querySelector('[data-d="{layer}"]').onclick = act;"#);
    let (p, page_id, size_id) = fixture(PageCode { html: markup, css, js });
    let original_code = sources(&p, size_id).clone();
    let mut session = Session::new(p).unwrap();
    let blank = |label: &str, width, height| desegnos_core::StoredPageSize {
        id: Uuid::new_v4(), label: label.into(), width, height,
        kind: BoundaryKind::Page, x: 0., y: 0., elements: Default::default(), code: None,
    }.into();

    let size: PageSize = blank("Phone", 390, 750);
    let phone = size.id;
    session.execute(session.project().revision, Command::AddPageSize {
        page_id, size, moves: vec![], reference: vec![],
    }).unwrap();
    assert!(session.project().has_only_document_layouts());
    assert!(sources(session.project(), phone).layer_index().unwrap().roots().is_empty());

    let size = blank("Duplicate", 840, 620);
    let duplicate = size.id;
    session.execute(session.project().revision, Command::DuplicatePageSize {
        page_id, source_size_id: size_id, size, moves: vec![], reference: vec![],
    }).unwrap();
    let copied = sources(session.project(), duplicate);
    let index = copied.layer_index().unwrap();
    assert_eq!(index.roots().len(), 1);
    let copied_id = index.roots()[0];
    assert_ne!(copied_id, layer);
    assert!(copied.css.contains(&format!("[data-d=\"{copied_id}\"]")));
    assert!(copied.js.contains(&format!("[data-d=\"{copied_id}\"]")));
    assert_eq!(sources(session.project(), size_id), &original_code);

    let size = blank("Desktop", 900, 650);
    session.execute(session.project().revision, Command::AddCanvasPage {
        name: "New Page".into(), path: "/new".into(), size, moves: vec![], reference: vec![],
    }).unwrap();
    assert!(session.project().has_only_document_layouts());
    session.undo().unwrap();
    assert_eq!(session.project().pages.len(), 1);
    assert!(session.project().page(page_id).unwrap().size(duplicate).is_some());
    session.undo().unwrap();
    assert!(session.project().page(page_id).unwrap().size(duplicate).is_none());
    assert_eq!(sources(session.project(), size_id), &original_code);
}

#[test]
fn duplicated_layout_remaps_owned_clip_and_placement_without_rewriting_literal_text() {
    use desegnos_core::{DocumentPlacement, DocumentVector, document_vector_path};
    let old = uid(334);
    let (project, page_id, size_id) = fixture(PageCode {
        html: format!(
            r#"<main><div data-d="{old}">Literal d-clip-{old}</div><svg data-d-vector-clip="{old}" width="0" height="0"><defs><clipPath id="d-clip-{old}" clipPathUnits="objectBoundingBox"><path d="M 0 0 L 1 0 L 0 1 Z"/></clipPath></defs></svg></main>"#,
        ),
        css: format!(
            "/* keep this literal {old} */\n[data-d=\"{old}\"] {{background:gold}}\n/* desegnos:vector-clip {old} */\n[data-d=\"{old}\"],[data-desegnos-id=\"{old}\"]{{clip-path:url('#d-clip-{old}')!important;}}"
        ),
        js: String::new(),
    });
    let base = rect(4., 8.);
    let moved = Rect { x: 19., y: 26., ..base };
    let project = project.apply(project.revision, Command::PlaceDocumentLayers {
        page_id, size_id, placements: vec![DocumentPlacement { id: old, before: base, after: moved }],
    }).unwrap();
    let previous = sources(&project, size_id).clone();
    let mut dest = project.pages[0].sizes[0].clone();
    dest.id = Uuid::new_v4();
    dest.label = "Independent copy".into();
    let dest_id = dest.id;
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::DuplicatePageSize {
        page_id, source_size_id: size_id, size: dest, moves: vec![], reference: vec![],
    }).unwrap();
    let copied = sources(session.project(), dest_id);
    let index = copied.layer_index().unwrap();
    let new = index.roots()[0];
    assert_ne!(old, new);
    let expected = document_vector_path(&previous, old, DocumentVector::Clip).unwrap().unwrap();
    assert_eq!(document_vector_path(copied, new, DocumentVector::Clip).unwrap(), Some(expected));
    assert!(copied.html.contains(&format!("Literal d-clip-{old}")));
    assert!(copied.html.contains(&format!("data-d-vector-clip=\"{new}\"")));
    assert!(copied.css.contains(&format!("url('#d-clip-{new}')")));
    assert!(copied.css.contains(&format!("/* keep this literal {old} */")));
    assert!(copied.css.contains(&format!("/* desegnos-position:{new}")));
    session.execute(session.project().revision, Command::PlaceDocumentLayers {
        page_id, size_id: dest_id, placements: vec![DocumentPlacement {
            id: new, before: moved, after: Rect { x: 36., ..moved },
        }],
    }).unwrap();
    assert_eq!(sources(session.project(), size_id), &previous);
    session.undo().unwrap();
    assert_eq!(session.project().page(page_id).unwrap().size(dest_id).unwrap().elements().len(), 0);
}

#[test]
fn reorder_document_siblings_keeps_css_listener_ids_and_untracked_dom_intact() {
    use desegnos_core::DocumentSiblingOrder;
    let [a,b,c] = [uid(335),uid(336),uid(337)];
    let html = format!(r#"<main><button id="a" data-d="{a}">A</button><!--slot--><i hidden>anchor</i><button id="b" data-d="{b}" data-d-locked="true">B</button><button id="c" data-d="{c}">C</button></main>"#);
    let (p, page_id, size_id) = fixture(PageCode {
        html: html.clone(),
        css: "#a,#b { position:absolute;rect:custom } @media (width<800px){#c{color:blue}}".into(),
        js: "document.querySelector('#a').addEventListener('click', action);".into(),
    });
    let mut session = Session::new(p).unwrap();
    let command = |before, after, moving| Command::ReorderDocumentLayers {
        orders: vec![DocumentSiblingOrder { page_id, size_id, parent: None, before, after, moving }],
    };
    let before = [a,b,c].to_vec();
    assert!(session.execute(session.project().revision,
        command(before.clone(), vec![b,a,c], vec![b])).is_err());
    assert!(session.execute(session.project().revision,
        command(vec![b,a,c], before.clone(), vec![a])).is_err());
    let snapshot = sources(session.project(), size_id).clone();
    assert_eq!(snapshot.html, html);
    session.execute(session.project().revision, command(before, vec![b,c,a], vec![a])).unwrap();
    let after = sources(session.project(), size_id);
    assert_eq!(after.layer_index().unwrap().roots(), [b,c,a]);
    assert_eq!((after.css.as_str(), after.js.as_str()), (snapshot.css.as_str(), snapshot.js.as_str()));
    assert!(after.html.contains("<!--slot--><i hidden>anchor</i>"));
    let doc = Document::from(after.html.as_str());
    assert_eq!(doc.select("button#a").nodes().len(), 1);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size_id), &snapshot);
}

#[test]
fn adapting_a_document_selection_copies_only_selected_paint_and_keeps_its_ancestry() {
    use desegnos_core::{DocumentVector, OutputType, PathNode, VectorPath, document_vector_path, set_document_clip};
    let [parent, keep, drop] = [uid(510), uid(511), uid(512)];
    let mut code = PageCode {
        html: format!(r#"<main><section class="hero" data-d="{parent}">Unrelated text<button data-d="{keep}" data-slot="cta">Selected CTA</button><aside data-d="{drop}">Unrelated panel</aside></section><footer>Unrelated footer</footer></main>"#),
        css: ".hero > button {color:blue} .hero > aside {background:#fb2}".into(),
        js: String::new(),
    };
    code = set_document_clip(&code, keep, Some(&VectorPath {
        nodes: vec![PathNode::corner(0., 0.), PathNode::corner(1., 0.), PathNode::corner(0., 1.)],
        closed: true,
    })).unwrap();
    let (project, page, size) = fixture(code);
    let before = sources(&project, size).clone();
    let mut destination = project.page(page).unwrap().clone();
    destination.id = Uuid::new_v4();
    destination.name = "CTA image".into();
    destination.path = "/cta".into();
    destination.output = OutputType::Image;
    destination.sizes[0].id = Uuid::new_v4();
    destination.sizes[0].width = 1080;
    destination.sizes[0].height = 1080;
    let adapted = |chosen| Command::AdaptBoundaryToOutput {
        source_page_id: page, source_size_id: size, page: destination.clone(),
        selected_element_ids: vec![chosen],
    };
    let mut session = Session::new(project).unwrap();
    assert!(session.execute(session.project().revision, adapted(uid(513))).is_err());
    session.execute(session.project().revision, adapted(keep)).unwrap();
    assert_eq!(sources(session.project(), size), &before);
    let converted = session.project().page(destination.id).unwrap().base_size();
    assert!(converted.elements().is_empty());
    let code = converted.code().unwrap();
    let index = code.layer_index().unwrap();
    assert_eq!(index.document_order().len(), 2);
    let heading = index.document_order()[1];
    assert_eq!(index.get(heading).unwrap().text, "Selected CTA");
    assert_eq!(index.get(heading).unwrap().parent, Some(index.roots()[0]));
    assert!(code.html.contains("class=\"hero\"") && code.html.contains("data-slot=\"cta\""));
    assert!(!code.html.contains("Unrelated"));
    assert!(code.css.contains(".hero > button {color:blue}"));
    assert!(document_vector_path(code, heading, DocumentVector::Clip).unwrap().is_some());
    session.undo().unwrap();
    assert!(session.project().page(destination.id).is_err());
    assert_eq!(sources(session.project(), size), &before);
}

#[test]
fn document_reparent_preserves_hooks_cascade_and_document_undo() {
    let [origin, target, moved, anchor, locked] =
        [uid(520), uid(521), uid(522), uid(523), uid(524)];
    let css = ".origin > .cta {color:blue} .origin > .cta:hover {opacity:.4} .origin:has(> .cta) {background-color:#2562a2} .target {position:relative} @supports(display:grid) {.other{background:conic-gradient(red,blue)}}";
    let js = "document.querySelector('#launch').addEventListener('click', action);";
    let (project, page_id, size_id) = fixture(PageCode {
        html: format!(r#"<main><section class="origin" data-d="{origin}"><button id="launch" class="cta" data-d="{moved}">Open</button><span data-d="{locked}" data-d-locked="true">Keep</span></section><div class="target" data-d="{target}"><i data-d="{anchor}">Anchor</i></div></main>"#),
        css: css.into(),
        js: js.into(),
    });
    let snapshot = sources(&project, size_id).clone();
    let mut session = Session::new(project).unwrap();
    let command = |id, parent, before, next| Command::StructureDocumentLayers {
        page_id, size_id,
        edit: DocumentStructure::Reparent {
            parent: Some(parent), before, next, rects: BTreeMap::from([
                (id, Rect { x: 19., y: 23., width: 100., height: 40. }),
            ]),
        },
    };
    for invalid in [
        command(locked, target, vec![anchor], Some(anchor)),
        command(moved, target, vec![], None),
        command(origin, moved, vec![], None),
    ] {
        assert!(session.execute(session.project().revision, invalid).is_err());
        assert_eq!(sources(session.project(), size_id), &snapshot);
    }
    session.execute(session.project().revision,
        command(moved, target, vec![anchor], Some(anchor))).unwrap();
    let after = sources(session.project(), size_id);
    let doc = Document::from(after.html.as_str());
    assert_eq!(doc.select(".target > #launch").nodes().len(), 1);
    assert_eq!(doc.select(".origin > #launch").nodes().len(), 0);
    assert_eq!(after.layer_index().unwrap().get(target).unwrap().children, [moved, anchor]);
    assert!(after.css.contains(css));
    assert!(after.css.contains("23px"));
    assert!(after.css.contains("opacity"));
    let origin_colour = desegnos_core::resolve_element_css_property_from_shared_code_for_width(
        after, origin, "background-color", 900.,
    );
    assert_eq!(origin_colour.as_deref(), Some("#2562a2"),
        "reparenting a child must not repaint its old parent");
    assert_eq!(after.js, js);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size_id), &snapshot);
}

#[test]
fn document_reparent_inserts_into_stack_flow_without_stealing_paint_or_history() {
    let [stack, a, b, moved] = [uid(720), uid(721), uid(722), uid(723)];
    let make = |extra: &str| fixture(PageCode {
        html: format!(r#"<main><button id="cta" data-d="{moved}">Open</button><section id="stack" data-d="{stack}" data-d-kind="group"><span id="a" data-d="{a}">A</span><span id="b" data-d="{b}">B</span></section></main>"#),
        css: format!("#stack{{display:flex;gap:12px;padding:10px}} #cta{{position:absolute;left:40px;top:100px;color:navy;order:2}} #cta:hover{{opacity:.4}} {extra}"),
        js: "document.querySelector('#cta').addEventListener('click', action);".into(),
    });
    let cmd = |page_id, size_id| Command::StructureDocumentLayers {
        page_id, size_id,
        edit: DocumentStructure::Reparent {
            parent: Some(stack), before: vec![a,b], next: Some(b),
            rects: BTreeMap::from([(moved, Rect { x:40., y:100., width:100.,height:40. })]),
        },
    };
    let (project,page,size)=make("");
    let before = sources(&project,size).clone();
    let mut session=Session::new(project).unwrap();
    session.execute(0,cmd(page,size)).unwrap();
    let after=sources(session.project(),size);
    assert_eq!(after.layer_index().unwrap().get(stack).unwrap().children,[a,moved,b]);
    assert_eq!(after.js,before.js);
    assert!(after.css.starts_with(&before.css));
    for (property, expected) in [("position","static"),("left","auto"),("top","auto"),
                                ("width","100px"),("height","40px"),("order","0"),("color","#000080")] {
        assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            after,moved,property,900.).as_deref(),Some(expected),"{property}");
    }
    assert_eq!(desegnos_core::read_state_declarations_from_shared_code(after,moved,"hover",900.)
        .get("opacity").map(String::as_str),Some("0.4"));
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&before);
    for unsupported in ["#a { order: 5; }", "#stack > #cta { outline: 2px solid red; }"] {
        let (project,page,size)=make(unsupported);
        let mut session=Session::new(project.clone()).unwrap();
        assert!(session.execute(0,cmd(page,size)).is_err());
        assert_eq!(session.project(),&project);
        assert!(!session.can_undo());
    }
}

#[test]
fn document_reference_to_boundary_creates_a_source_layer_and_retargets_the_request() {
    use desegnos_core::{ReferenceItem, ReferenceKind, RequestTarget};
    let (project, page_id, size_id) = fixture(PageCode {
        html: "<main></main>".into(),
        css: ".keep { color:orange }".into(),
        js: "/* unchanged */".into(),
    });
    let mut session = Session::new(project).unwrap();
    let id = uid(526);
    let rect = Rect { x: 10., y: 20., width: 80., height: 60. };
    session.execute(session.project().revision, Command::AddReferenceItem {
        item: ReferenceItem { id, rect, kind: ReferenceKind::Note { text: "Place the title here".into() } },
        picture_data_uri: None,
    }).unwrap();
    let before = session.project().clone();
    session.execute(session.project().revision, Command::ReferenceToElement {
        item_id: id, page_id, rect, size_id: Some(size_id),
    }).unwrap();
    let p = session.project();
    assert!(p.has_only_document_layouts() && p.reference.is_empty());
    let code = sources(p, size_id);
    let index = code.layer_index().unwrap();
    let &[layer] = index.roots() else { panic!("one new root layer") };
    assert_eq!(p.requests[0].text, "Place the title here");
    assert_eq!(p.requests[0].targets, vec![RequestTarget::Element { page: page_id, size: Some(size_id), id: layer }]);
    assert!(code.css.contains(".keep { color:orange }"));
    assert_eq!(code.js, "/* unchanged */");
    session.undo().unwrap();
    assert_eq!(session.project().reference, before.reference);
    assert_eq!(sources(session.project(), size_id), sources(&before, size_id));
}

#[test]
fn cross_parent_drop_refuses_new_destination_only_paint_and_inline_position_override() {
    let [source, target, layer] = [uid(530), uid(531), uid(532)];
    for (new_css, inline) in [
        (".target > .item { outline: 3px solid red }", ""),
        (".target > .item:hover { opacity: .5 }", ""),
        ("", "position:fixed !important;left:100px !important"),
    ] {
        let (project, page_id, size_id) = fixture(PageCode {
            html: format!(r#"<main><div data-d="{source}"><b class="item" style="{inline}" data-d="{layer}">Label</b></div><section class="target" data-d="{target}"></section></main>"#),
            css: format!(".target{{position:relative}}{new_css}"),
            js: String::new(),
        });
        let before = sources(&project, size_id).clone();
        let mut session = Session::new(project).unwrap();
        let error = session.execute(session.project().revision, Command::StructureDocumentLayers {
            page_id, size_id,
            edit: DocumentStructure::Reparent { parent: Some(target), before: vec![], next: None,
                rects: BTreeMap::from([(layer, Rect { x: 13., y: 19., width: 80., height: 45. })]),
            },
        }).unwrap_err();
        assert!(error.0.contains("authored styl") || error.0.contains("authored positioning"), "{error}");
        assert_eq!(sources(session.project(), size_id), &before);
    }
}

#[test]
fn document_artwork_transform_preserves_the_authored_pivot_and_raw_variables() {
    use desegnos_core::{ArtworkTransform, LayerAffine};
    let id = uid(536);
    let css = ".cta { transform: rotate(var(--turn)) scale(.75); transform-origin: 18% 72% } :root { --turn: 30deg } @media(max-width:600px){ :root { --turn: 40deg } }";
    let (project, page_id, size_id) = fixture(PageCode {
        html: format!(r#"<main><button class="cta" data-d="{id}" id="unchanged">Open</button></main>"#),
        css: css.into(),
        js: "/* keep listener source */".into(),
    });
    let before = sources(&project, size_id).clone();
    let step: ArtworkTransform = LayerAffine([1., 0., 0.25, 1., -8., 12.]).into();
    let draft = project.plan_document_artwork_transform(page_id, size_id, &[(id, step)]).unwrap();
    let mut session = Session::new(project).unwrap();
    session.execute(session.project().revision, Command::ApplyCodeDrafts { layouts: vec![draft] }).unwrap();
    let after = sources(session.project(), size_id);
    assert_eq!(after.html, before.html);
    assert_eq!(after.js, before.js);
    assert!(after.css.contains(css));
    assert!(after.css.contains("rotate(var(--turn)) scale(.75) matrix(") ||
            after.css.contains("rotate(var(--turn)) scale(0.75) matrix("));
    assert_eq!(after.css.matches("transform-origin").count(), 1);
    assert!(session.project().has_only_document_layouts());
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size_id), &before);
}

#[test]
fn grouping_retains_tagged_ancestor_and_distant_relational_selector_paint() {
    let [ancestor, first, second, other, group] = [uid(301), uid(302), uid(303), uid(304), uid(305)];
    let original = PageCode {
        html: format!("<main data-d='{ancestor}'><div data-d='{first}' class='tile'></div><div data-d='{second}' class='tile'></div></main><aside data-d='{other}'>Side</aside>"),
        css: "main {position:relative;background-color:#444444;}\nmain:has(> .tile) {background-color:#2562a2;}\nmain:has(> .tile) + aside {color:#ad3425;}".into(),
        js: String::new(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();
    let value = |source: &desegnos_core::SharedPageCode, target, property| desegnos_core::resolve_element_css_property_from_shared_code_for_width(source, target, property, 900.);
    let before = sources(session.project(), size);
    assert_eq!(value(before, ancestor, "background-color").as_deref(), Some("#2562a2"));
    assert_eq!(value(before, other, "color").as_deref(), Some("#ad3425"));
    session.execute(session.project().revision, Command::StructureDocumentLayers {
        page_id: page, size_id: size, edit: DocumentStructure::Group {
            group_id: group, rects:BTreeMap::from([(first,rect(9.,13.)),(second,rect(130.,20.))]), stack:false,
        },
    }).unwrap();
    let grouped = sources(session.project(), size);
    assert!(grouped.css.contains(&original.css));
    assert_eq!(value(grouped, ancestor, "background-color").as_deref(), Some("#2562a2"));
    assert_eq!(value(grouped, other, "color").as_deref(), Some("#ad3425"));
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
}

#[test]
fn group_and_stack_refuse_to_repaint_untagged_authored_siblings() {
    let [first, second, group] = [uid(801), uid(802), uid(803)];
    let original = PageCode {
        html: format!("<main><div data-d='{first}' class='tile'></div><div data-d='{second}' class='tile'></div><aside id='untagged'>Keep this label blue</aside></main>"),
        css: "#untagged {color:#0000ff;} main > .tile:nth-child(2) + #untagged {color:#0000ff;} main > div:first-child:not(.tile) + #untagged {color:#ff0000;}".into(),
        js: String::new(),
    };
    for stack in [false, true] {
        let (before, page_id, size_id) = fixture(original.clone());
        let mut session = Session::new(before.clone()).unwrap();
        let command = Command::StructureDocumentLayers {
            page_id, size_id, edit: DocumentStructure::Group {
                group_id: group, rects: BTreeMap::from([(first, rect(11., 19.)), (second, rect(133., 19.))]), stack,
            },
        };
        if stack {
            let error = session.execute(before.revision, command).unwrap_err().to_string();
            assert!(error.contains("untagged"), "{error}");
            assert_eq!(session.project(), &before);
            assert!(!session.can_undo());
        } else {
            // Pure metadata-only Group never touches the DOM, so untagged siblings keep their exact selectors and paint.
            session.execute(before.revision, command).unwrap();
            let grouped = sources(session.project(), size_id);
            assert_eq!(grouped.html, original.html);
            assert_eq!(grouped.css, original.css);
        }
    }
}

#[test]
fn document_reparent_auto_grid_uses_visual_order_and_rejects_explicit_cells() {
    let [grid,a,b,moved] = [uid(730),uid(731),uid(732),uid(733)];
    let make = |extra: &str| fixture(PageCode {
        html:format!(r#"<main><span id="moved" data-d="{moved}">Insert</span><section id="grid" data-d="{grid}" data-d-kind="group"><span id="a" data-d="{a}">A</span><span id="b" data-d="{b}">B</span></section></main>"#),
        css:format!("#grid{{display:grid;grid-template-columns:repeat(2,100px);gap:7px}} #moved{{position:absolute;left:20px;top:90px;order:2;grid-area:2 / 2;color:purple}} {extra}"),
        js:"document.querySelector('#moved').onclick=()=>document.title='clicked'".into(),
    });
    let command = |page_id,size_id| Command::StructureDocumentLayers {
        page_id,size_id,edit:DocumentStructure::Reparent {
            parent:Some(grid),before:vec![a,b],next:Some(b),
            rects:BTreeMap::from([(moved,Rect { x:20.,y:90.,width:70.,height:32. })]),
        },
    };
    let (project,page,size) = make("");
    let before = sources(&project,size).clone();
    let mut session = Session::new(project).unwrap();
    session.execute(0,command(page,size)).unwrap();
    let after = sources(session.project(),size);
    assert_eq!(after.layer_index().unwrap().get(grid).unwrap().children,[a,moved,b]);
    assert!(after.css.starts_with(&before.css));
    assert_eq!(after.js,before.js);
    for (key,expected) in [("grid-row-start","auto"),("grid-column-start","auto"),("order","0"),
                           ("position","static"),("width","70px"),("height","32px"),("color","#800080")] {
        assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(
            after,moved,key,900.).as_deref(),Some(expected),"{key}");
    }
    let after = after.clone();
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&before);
    session.redo().unwrap();
    assert_eq!(sources(session.project(),size),&after);
    for unsupported in ["#b{grid-column:2}", "#grid{grid-auto-flow:row dense}", "#a{order:1}", "#grid>#moved{outline:1px solid red}"] {
        let (project,page,size) = make(unsupported);
        let mut session = Session::new(project.clone()).unwrap();
        assert!(session.execute(0,command(page,size)).is_err(),"{unsupported}");
        assert_eq!(session.project(),&project);
        assert!(!session.can_undo());
    }
}

#[test]
fn css_only_document_commands_reuse_the_one_way_dom_index() {
    let id=uid(746);
    let (project,page,size)=fixture(PageCode {
        html:format!("<main data-d='{id}' data-d-name='Heading'>Source</main>"),
        css:"main{color:red}".into(),js:String::new(),
    });
    let before=sources(&project,size).layer_index().unwrap();
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::PatchLayoutCss {
        page_id:page,size_id:size,selector_id:id.to_string(),breakpoint_max_width:None,
        declarations:BTreeMap::from([("color".into(),Some("blue".into()))]),
    }).unwrap();
    let style_only=sources(session.project(),size).layer_index().unwrap();
    assert!(std::sync::Arc::ptr_eq(&before,&style_only));
    session.execute(session.project().revision,Command::SetLayoutCode {
        page_id:page,size_id:size,code:PageCode {
            html:format!("<main data-d='{id}' data-d-name='Updated'>Source</main>"),
            css:String::new(),js:String::new(),
        }
    }).unwrap();
    let changed=sources(session.project(),size).layer_index().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&style_only,&changed));
    assert_eq!(changed.get(id).unwrap().name.as_deref(),Some("Updated"));
}

#[test]
fn replacing_legacy_artwork_validates_the_first_standalone_source_before_install() {
    let mut project=Project::new("Legacy replace".into(),Viewport {width:800,height:600},Appearance::Light).unwrap();
    let page=project.home_page_id;
    let size=project.pages[0].base_size_id();
    let original=desegnos_core::empty_element(desegnos_core::ElementKind::Box,
        Rect {x:10.,y:12.,width:40.,height:60.});
    let replaced_id=original.id;
    project.pages[0].sizes[0].legacy_elements_mut().push(original);
    let before=project.pages.clone();
    let mut session=Session::new(project).unwrap();
    let command=|html| Command::ReplaceLayoutArtwork {
        page_id:page,size_id:size,elements:Default::default(),
        code:Some(PageCode {html,css:String::new(),js:String::new()}.into()),
    };
    for malformed in [
        format!("<div data-d='{replaced_id}'></div><div data-d='{replaced_id}'></div>"),
        format!("<template data-d='{replaced_id}' data-desegnos-model></template>"),
    ] {
        assert!(session.execute(session.project().revision,command(malformed)).is_err());
        assert_eq!(session.project().pages,before);
        assert!(!session.can_undo());
    }
    let new_id=uid(747);
    session.execute(session.project().revision,command(format!("<main data-d='{new_id}'>Document content</main>"))).unwrap();
    let saved=sources(session.project(),size);
    assert!(saved.layer_index().unwrap().get(new_id).is_some());
    let saved=saved.clone();
    session.undo().unwrap();
    assert_eq!(session.project().pages,before);
    session.redo().unwrap();
    assert_eq!(sources(session.project(),size),&saved);
}

#[test]
fn replacing_document_artwork_preserves_snapshot_ownership_and_rejects_model_payloads() {
    use desegnos_core::{DormantLayerSource, SharedPageCode};
    let [active, archived, new_id] = [uid(740),uid(741),uid(742)];
    let (mut project,page,size) = fixture(PageCode {
        html:format!("<main><div data-d='{active}'>Before</div></main>"),
        css:"/* before */".into(),js:String::new(),
    });
    let original=project.pages[0].sizes[0].code().cloned().unwrap().with_dormant_layers(BTreeMap::from([
        (archived,DormantLayerSource { html:format!("<div data-d='{archived}'>Hidden archive</div>"),
            css:String::new(),order:1,parent:None }),
    ])).unwrap();
    project.pages[0].sizes[0].replace_file_code(Some(original.clone()));
    let mut session=Session::new(project).unwrap();
    let command = |code| Command::ReplaceLayoutArtwork { page_id:page,size_id:size,
        elements:Default::default(),code:Some(code) };
    for invalid in [
        format!("<main><template data-d='{active}' data-desegnos-model></template></main>"),
        format!("<main><div data-d='{active}'></div><div data-d='{active}'></div></main>"),
    ] {
        let snapshot=SharedPageCode::new(PageCode { html:invalid,css:String::new(),js:String::new() });
        assert!(session.execute(session.project().revision,command(snapshot)).is_err());
        assert_eq!(sources(session.project(),size),&original);
        assert!(!session.can_undo());
    }
    let replacement=SharedPageCode::new(PageCode {
        html:format!("<main><span data-d='{new_id}'>New artwork</span></main>"),
        css:"/* after */".into(),js:"document.title='Published'".into(),
    });
    session.execute(session.project().revision,command(replacement.clone())).unwrap();
    assert_eq!(sources(session.project(),size),&replacement);
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&original);
    session.redo().unwrap();
    assert_eq!(sources(session.project(),size),&replacement);
}

#[test]
fn moving_legacy_artwork_to_document_uses_real_source_and_keeps_exact_undo() {
    use desegnos_core::{ElementKind, ElementMove, Pointer, PointerKind, PointerSource, PointerTarget};
    let mut project = Project::new("Mixed layout movement".into(),Viewport {
        width:900,height:650,
    },Appearance::Light).unwrap();
    let page = project.home_page_id;
    let source = project.pages[0].base_size_id();
    let destination = uid(751);
    let mut layer = desegnos_core::empty_element(ElementKind::Group,Rect {
        x:28.,y:43.,width:170.,height:95.,
    });
    let id = layer.id;
    let mut child = desegnos_core::empty_element(ElementKind::Text,rect(13.,15.));
    child.text = "Keep nested text".into();
    let child_id = child.id;
    layer.children.push(child);
    project.pages[0].sizes[0].legacy_elements_mut().push(layer);
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        id:destination,label:"Phone".into(),width:390,height:780,kind:BoundaryKind::Page,
        x:1000.,y:0.,elements:Default::default(),code:Some(PageCode {
            html:"<!doctype html><body><main><p id='keep'>Keep visible destination</p></main></body>".into(),
            css:"#keep{color:blue}".into(),js:"document.body.dataset.loaded='yes'".into(),
        }.into()),
    }.into());
    project.pointers.push(Pointer {
        id:uid(752),
        from:PointerSource::Element { page_id:page,size_id:Some(source),element_id:id },
        to:PointerTarget::Boundary { page_id:page,size_id:Some(destination) },
        comment:"Keep a pointer".into(),kind:PointerKind::Reference,wiring:None,play:None,
        play_comment:String::new(),
    });
    let original=project.pages[0].sizes.clone();
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::MoveElements { moves:vec![ElementMove {
        id,to_page_id:page,to_parent_id:None,index:0,size_id:Some(destination),
        rect:Rect { x:41.,y:57.,width:170.,height:95. },
    }] }).unwrap();
    let next=session.project();
    assert!(next.page(page).unwrap().size(source).unwrap().elements().is_empty());
    let moved=next.page(page).unwrap().size(destination).unwrap().document_source().unwrap();
    let index=moved.layer_index().unwrap();
    assert!(index.get(id).is_some());
    assert_eq!(index.get(child_id).unwrap().parent,Some(id));
    assert!(moved.html.contains("Keep nested text") && moved.html.contains("Keep visible destination"));
    assert!(moved.css.starts_with("#keep{color:blue}"));
    assert_eq!(moved.js,"document.body.dataset.loaded='yes'");
    assert!(!moved.html.contains("data-desegnos-model"));
    assert!(!next.pointers[0].is_broken(next));
    assert_eq!(next.pointers[0].from,PointerSource::Element {
        page_id:page,size_id:Some(destination),element_id:id,
    });
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes,original);
    assert_eq!(session.project().pointers[0].from,PointerSource::Element {
        page_id:page,size_id:Some(source),element_id:id,
    });
}

#[test]
fn moving_document_artwork_upgrades_only_the_verified_legacy_destination() {
    use desegnos_core::ElementKind;
    let [source_layer,destination,sibling] = [uid(755),uid(756),uid(757)];
    let (mut project,page,size) = fixture(PageCode {
        html:format!(r#"<main><button id="donor" data-d="{source_layer}">Keep me</button></main>"#),
        css:"#donor{position:absolute;left:30px;top:40px;width:100px;height:60px}#donor:hover{opacity:.6}".into(),
        js:"document.querySelector('#donor').addEventListener('click',()=>document.title='Moved')".into(),
    });
    let mut native = desegnos_core::empty_element(ElementKind::Box,rect(30.,140.));
    native.style.fill = Some("#276bd1".into());
    let native_id = native.id;
    project.pages[0].sizes.push(desegnos_core::StoredPageSize {
        id:destination,label:"Old destination".into(),width:430,height:700,kind:BoundaryKind::Page,
        x:1200.,y:0.,elements:vec![native].into(),code:None,
    }.into());
    let mut unrelated = project.pages[0].sizes[1].clone();
    unrelated.id=sibling;
    unrelated.legacy_elements_mut()[0].id=uid(758);
    unrelated.width=500;
    project.pages[0].sizes.push(unrelated.clone());
    let before=project.pages[0].sizes.clone();
    let bundle=project.capture_authored_copy(&[(page,size,source_layer)]).unwrap().unwrap();
    let movement = Command::MoveDocumentClipboard {
        bundle,page_id:page,size_id:destination,parent_id:None,offset:0.,offset_xy:Some([23.,31.]),
    };
    let mut unsafe_target = project.clone();
    unsafe_target.pages[0].sizes[1].replace_file_code(Some(PageCode {
        html:format!("<main><template data-d='{}' data-desegnos-model></template></main>",uid(999999)),
        css:"/* do not rewrite */".into(),js:String::new(),
    }.into()));
    let mut refused = Session::new(unsafe_target.clone()).unwrap();
    assert!(refused.execute(0,movement.clone()).is_err());
    assert_eq!(refused.project(),&unsafe_target);
    assert!(!refused.can_undo());

    let mut session=Session::new(project).unwrap();
    session.execute(0,movement).unwrap();
    let actual=session.project();
    let target=actual.page(page).unwrap().size(destination).unwrap();
    assert!(target.elements().is_empty());
    let target=target.document_source().unwrap();
    let live=target.layer_index().unwrap();
    assert!(live.get(source_layer).is_some() && live.get(native_id).is_some());
    assert!(target.html.contains("Keep me"));
    assert!(target.css.contains("#276bd1") && target.css.contains("opacity"));
    assert!(target.js.contains("addEventListener"));
    assert!(sources(actual,size).layer_index().unwrap().get(source_layer).is_none());
    assert_eq!(actual.page(page).unwrap().size(sibling),Some(&unrelated));
    let after=actual.pages[0].sizes.clone();
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes,before);
    session.redo().unwrap();
    assert_eq!(session.project().pages[0].sizes,after);
}

#[test]
fn explicit_blank_document_layout_does_not_upgrade_unrelated_legacy_artwork() {
    use desegnos_core::ElementKind;
    let mut project=Project::new("Existing compatibility artwork".into(),Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let page=project.home_page_id;
    let old=desegnos_core::empty_element(ElementKind::Textarea,rect(27.,42.));
    project.pages[0].sizes[0].legacy_elements_mut().push(old);
    let original=project.pages[0].sizes[0].clone();
    let phone=uid(760);
    let mut session=Session::new(project).unwrap();
    session.execute(0,Command::AddPageSize {
        page_id:page,
        size:desegnos_core::StoredPageSize {
            id:phone,label:"Phone".into(),width:390,height:780,kind:BoundaryKind::Page,
            x:1200.,y:0.,elements:Default::default(),code:Some(Default::default()),
        }.into(),
        moves:vec![],reference:vec![],
    }).unwrap();
    let blank=sources(session.project(),phone).clone();
    assert!(!blank.html.is_empty());
    assert!(blank.layer_index().unwrap().roots().is_empty());
    let layer=desegnos_core::empty_element(ElementKind::Box,rect(18.,20.));
    let id=layer.id;
    session.execute(session.project().revision,Command::InsertElements {
        page_id:page,size_id:Some(phone),parent_id:None,index:0,elements:vec![layer],picture_data_uri:None,
    }).unwrap();
    assert!(sources(session.project(),phone).layer_index().unwrap().get(id).is_some());
    assert!(session.project().page(page).unwrap().size(phone).unwrap().elements().is_empty());
    assert_eq!(session.project().pages[0].sizes[0],original);
    session.undo().unwrap();
    assert_eq!(sources(session.project(),phone),&blank);
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes.as_slice(), &[original]);
}

#[test]
fn migrated_form_fields_read_and_edit_their_own_placeholder_and_selected_choice() {
    use desegnos_core::{ElementKind,ElementPatch,InputType,document_layer_projection,empty_element};
    let mut old=Project::new("Old form artwork".into(),Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut input=empty_element(ElementKind::Input { input_type:InputType::Email },rect(20.,25.));
    input.text="you@example.invalid".into();
    let mut select=empty_element(ElementKind::Select { options:vec!["Monthly".into(),"Yearly".into()] },rect(160.,25.));
    select.text="Yearly".into();
    let mut checkbox=empty_element(ElementKind::Checkbox,rect(20.,150.));
    checkbox.text="Keep me signed in".into();
    let (input_id,select_id,check_id)=(input.id,select.id,checkbox.id);
    old.pages[0].sizes[0].replace_legacy_elements(vec![input,select,checkbox].into());
    let project=desegnos_core::prepare_document_projects(&old).unwrap();
    let read=|project:&Project,id| document_layer_projection(project,page,size,id).unwrap();
    assert_eq!(read(&project,input_id).text,"you@example.invalid");
    assert_eq!(read(&project,input_id).kind,ElementKind::Input { input_type:InputType::Email });
    assert_eq!(read(&project,select_id).text,"Yearly");
    assert_eq!(read(&project,select_id).kind,ElementKind::Select { options:vec!["Monthly".into(),"Yearly".into()] });
    assert_eq!(read(&project,check_id).text,"Keep me signed in");
    let before=sources(&project,size).clone();
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::UpdateElements { page_id:page,patches:vec![
        ElementPatch { id:input_id,size_id:Some(size),text:Some("New Email".into()),..Default::default() },
        ElementPatch { id:select_id,size_id:Some(size),text:Some("Monthly".into()),..Default::default() },
    ] }).unwrap();
    assert_eq!(read(session.project(),input_id).text,"New Email");
    assert_eq!(read(session.project(),select_id).text,"Monthly");
    assert_eq!(read(session.project(),check_id).text,"Keep me signed in");
    let html=&sources(session.project(),size).html;
    assert!(html.contains("placeholder=\"New Email\""),"{html}");
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&before);
}

#[test]
fn native_code_block_roundtrips_edits_as_literal_source_and_undoes_as_one_step() {
    use desegnos_core::{ElementKind, ElementPatch, document_layer_projection, empty_element};
    let mut old=Project::new("Old code snippet".into(),Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let initial="\n<html>\n  A & B\n</html>\n";
    let block=empty_element(ElementKind::Code { language:"html".into(),source:initial.into() },rect(25.,35.));
    let id=block.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(block);
    let project=desegnos_core::prepare_document_projects(&old).unwrap();
    let before=sources(&project,size).clone();
    assert_eq!(document_layer_projection(&project,page,size,id).unwrap().kind,
        ElementKind::Code { language:"html".into(),source:initial.into() });

    let replacement="\n<script>Only literal text</script>\n  ñ & café\n";
    let mut session=Session::new(project).unwrap();
    session.execute(0,Command::UpdateElements { page_id:page,patches:vec![ElementPatch {
        id,size_id:Some(size),language:Some("example".into()),source:Some(replacement.into()),..Default::default()
    }] }).unwrap();
    let actual=session.project();
    let code=sources(actual,size);
    assert!(code.html.contains("data-language=\"example\""));
    assert!(code.html.contains("&lt;script&gt;Only literal text&lt;/script&gt;"));
    assert!(!code.html.contains("<script>Only literal text</script>"));
    assert_eq!(document_layer_projection(actual,page,size,id).unwrap().kind,
        ElementKind::Code { language:"example".into(),source:replacement.into() });
    assert_eq!(code.css,before.css);
    assert!(actual.pages[0].sizes[0].elements().is_empty());
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&before);
}

#[test]
fn native_internal_embed_keeps_route_identity_and_retargets_only_its_own_frame() {
    use desegnos_core::{CanvasDocument, ElementKind, ElementPatch, document_layer_projection, empty_element};
    let mut session = Session::new(Project::new("Project embeds".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap()).unwrap();
    let page = session.project().home_page_id;
    let size = session.project().pages[0].base_size_id();
    for (index, (name, path)) in [("Details", "/details"), ("Same Filename", "/other-place"), ("Other", "/other/place"), ("Hidden", "/hidden")]
        .into_iter().enumerate()
    {
        session.execute(session.project().revision, Command::AddCanvasPage {
            name: name.into(), path: path.into(), size: desegnos_core::StoredPageSize {
                id: Uuid::new_v4(), label: "Desktop".into(), width: 600, height: 400,
                kind: BoundaryKind::Page, x: 1200. * (index as f64 + 1.), y: 0.,
                elements: Default::default(), code: None,
            }.into(), moves: vec![], reference: vec![],
        }).unwrap();
    }
    let mut old = session.project().clone();
    let hidden = old.pages.iter_mut().find(|page| page.path == "/hidden").unwrap();
    hidden.included = false;
    let details = old.pages.iter().find(|page| page.path == "/details").unwrap().clone();
    let other = old.pages.iter().find(|page| page.path == "/other/place").unwrap().clone();
    let mut embed = empty_element(ElementKind::Embed, rect(30., 45.));
    embed.url = Some("/details".into());
    let id = embed.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(embed);
    let old_canvas = CanvasDocument::for_editor_layout(&old, page, size).unwrap();
    let migrated = desegnos_core::prepare_document_projects(&old).unwrap();
    let baseline = sources(&migrated, size).clone();
    let migrated_canvas = CanvasDocument::for_editor_layout(&migrated, page, size).unwrap();
    assert_eq!(old_canvas.html, migrated_canvas.html);
    assert_eq!(old_canvas.css, migrated_canvas.css);
    let project = |s: &Session| document_layer_projection(s.project(), page, size, id).unwrap();
    let mut session = Session::new(migrated).unwrap();
    assert_eq!(project(&session).url.as_deref(), Some("/details"));
    assert!(baseline.layer_index().unwrap().embeds_page(&details));
    assert!(!baseline.layer_index().unwrap().embeds_page(&other));
    let address = |url: Option<&str>| Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id: Some(size), url: Some(url.map(str::to_owned)), ..Default::default()
    }] };
    for url in ["/", "/missing", "/hidden"] {
        assert!(session.execute(session.project().revision, address(Some(url))).is_err(), "{url}");
        assert_eq!(sources(session.project(), size), &baseline);
    }
    session.execute(session.project().revision, address(Some("/other/place"))).unwrap();
    assert_eq!(project(&session).url.as_deref(), Some("/other/place"));
    let adjusted = sources(session.project(), size).clone();
    assert!(adjusted.layer_index().unwrap().embeds_page(&other));
    assert!(!adjusted.layer_index().unwrap().embeds_page(&details));
    assert_eq!(adjusted.html, baseline.html.replace(
        &format!(r#"data-desegnos-embed-page="{}" data-desegnos-embed-src="details.html""#, details.id),
        &format!(r#"data-desegnos-embed-page="{}" data-desegnos-embed-src="other-place-2.html""#, other.id)));
    assert_eq!(adjusted.css, baseline.css);
    let include_target_only = desegnos_core::direct_export_bundle(session.project(), &[page, other.id]).unwrap();
    let exported = String::from_utf8_lossy(&include_target_only.files["index.html"]);
    assert!(exported.contains(r#"data-desegnos-embed-src="other-place.html""#), "{exported}");
    assert!(include_target_only.files.contains_key("other-place.html"));
    let collision = session.project().pages.iter().find(|page| page.path == "/other-place").unwrap().id;
    let omit_target = desegnos_core::direct_export_bundle(session.project(), &[page, collision]).unwrap();
    let html = String::from_utf8_lossy(&omit_target.files["index.html"]);
    let dom = Document::from(html.as_ref());
    let selector = format!(r#"iframe[data-desegnos-id="{id}"]"#);
    let frame = dom.select(&selector).nodes()[0];
    assert!(!frame.has_attr("data-desegnos-embed-src") && !frame.has_attr("src"));
    assert!(omit_target.files.contains_key("other-place.html"));
    if let Some(browser) = std::env::var_os("DESEGNOS_TEST_CHROMIUM") {
        let read = |bundle: &desegnos_core::ExportBundle| {
            let dir = std::env::temp_dir().join(format!("desegnos-embed-{}", Uuid::new_v4()));
            for (name, bytes) in &bundle.files {
                let file = dir.join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, bytes).unwrap();
            }
            let root = dir.join("index.html");
            let listener = r#"<script>window.addEventListener('message',e=>{
                if(e.data==='child-painted')document.body.dataset.received='child-painted'
            })</script>"#;
            let host = std::fs::read_to_string(&root).unwrap().replace("</head>", &format!("{listener}</head>"));
            std::fs::write(&root, host).unwrap();
            let asset = dir.join("other-place.html");
            let report = r#"<script>window.addEventListener('load',()=>parent.postMessage('child-painted','*'))</script>"#;
            let child = std::fs::read_to_string(&asset).unwrap().replace("</body>", &format!("{report}</body>"));
            std::fs::write(asset, child).unwrap();
            let output = std::process::Command::new(&browser)
                .args(["--headless", "--disable-gpu", "--no-first-run", "--disable-background-networking",
                    "--virtual-time-budget=3000", "--dump-dom",
                    &format!("--user-data-dir={}/profile", dir.display()), &format!("file://{}", root.display())])
                .output().unwrap();
            std::fs::remove_dir_all(dir).unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).unwrap()
        };
        let loaded = read(&include_target_only);
        assert!(loaded.contains(r#"data-received="child-painted""#), "{loaded}");
        assert!(loaded.contains("__desegnosEmbed="), "{loaded}");
        let omitted = read(&omit_target);
        assert!(!omitted.contains(r#"data-received="child-painted""#), "{omitted}");
        eprintln!("Chromium: included iframe painted, omitted iframe did not load the colliding filename");
    }
    assert_eq!(sources(session.project(), size), &adjusted);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &baseline);
    session.redo().unwrap();
    assert_eq!(sources(session.project(), size), &adjusted);
    session.execute(session.project().revision, address(Some("https://example.invalid/static"))).unwrap();
    let external = sources(session.project(), size);
    let dom = Document::from(external.html.as_str());
    let selector = format!(r#"iframe[data-desegnos-id="{id}"]"#);
    let frame = dom.select(&selector).nodes()[0];
    assert_eq!(frame.attr("src").as_deref(), Some("https://example.invalid/static"));
    assert_eq!(frame.attr("sandbox").as_deref(), Some(""));
    assert!(!frame.has_attr("data-desegnos-embed-src"));
    assert!(!frame.has_attr("data-desegnos-embed-page"));
    assert_eq!(project(&session).url.as_deref(), Some("https://example.invalid/static"));
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &adjusted);
}

#[test]
fn adapt_selected_legacy_artwork_to_new_document_boundary_keeps_the_original() {
    use desegnos_core::{ElementKind,OutputType,empty_element};
    let mut old=Project::new("Legacy to Slide".into(),
        Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let source=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut chosen=empty_element(ElementKind::Text,rect(30.,60.));
    chosen.text="Keep this sentence".into();
    let id=chosen.id;
    let mut ignored=empty_element(ElementKind::Text,rect(240.,60.));
    ignored.text="Not part of this selection".into();
    old.pages[0].sizes[0].replace_legacy_elements(vec![chosen,ignored].into());
    let mut destination=old.pages[0].clone();
    destination.id=Uuid::new_v4();
    destination.name="Slide copy".into();
    destination.path="/slide-copy".into();
    destination.output=OutputType::Slide;
    destination.sizes=vec![desegnos_core::StoredPageSize {
        id:Uuid::new_v4(),label:"Slide".into(),width:1280,height:720,
        x:1200.,y:0.,kind:BoundaryKind::Screen,elements:Default::default(),code:Some(Default::default()),
    }.into()].into();
    let target=destination.id;
    let mut session=Session::new(old.clone()).unwrap();
    session.execute(session.project().revision,Command::AdaptBoundaryToOutput {
        source_page_id:source,source_size_id:size,page:destination,selected_element_ids:vec![id],
    }).unwrap();
    let actual=session.project();
    assert_eq!(actual.page(source).unwrap(), old.page(source).unwrap());
    let layout=&actual.page(target).unwrap().sizes[0];
    let source=layout.document_source().expect("ordinary Adapt creates a document in a mixed project");
    assert!(source.html.contains("Keep this sentence"));
    assert!(!source.html.contains("Not part of this selection"));
    let index=source.layer_index().unwrap();
    assert_eq!(index.roots().len(),1);
    assert_ne!(index.roots()[0],id);
    let adapted=layout.clone();
    session.undo().unwrap();
    assert_eq!(session.project().pages,old.pages);
    session.redo().unwrap();
    assert_eq!(&session.project().page(target).unwrap().sizes[0],&adapted);
}

#[test]
fn replacing_an_independent_document_layout_from_legacy_source_never_reinstalls_a_model() {
    use desegnos_core::{ElementKind, empty_element};
    let mut old=Project::new("Independent mixed sizes".into(),
        Viewport { width:900,height:650 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let desktop=old.pages[0].base_size_id();
    let phone=uid(2001);
    let mut artwork=empty_element(ElementKind::Text,rect(25.,45.));
    artwork.text="Desktop tag remains on Desktop".into();
    let id=artwork.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(artwork);
    old.pages[0].sizes.push(desegnos_core::StoredPageSize { id:phone,label:"Phone".into(),width:390,height:750,
        kind:BoundaryKind::Page,x:1100.,y:0.,elements:Default::default(),code:Some(PageCode {
            html:format!(r#"<main><span data-d="{}">Replace only this layout</span></main>"#,uid(2002)),
            css:"main { color:#153aad }".into(),js:String::new(),
        }.into()),
    }.into());
    let mut session=Session::new(old.clone()).unwrap();
    session.execute(session.project().revision,Command::AdaptLayout {
        page_id:page,source_size_id:desktop,size_id:phone,
    }).unwrap();
    let result=session.project().page(page).unwrap();
    assert_eq!(result.size(desktop),old.pages[0].size(desktop));
    let target=result.size(phone).unwrap();
    assert_eq!((target.width,target.height,target.x),(390,750,1100.));
    let source=target.document_source().unwrap();
    assert!(source.html.contains("Desktop tag remains on Desktop") && !source.html.contains("Replace only this layout"));
    let index=source.layer_index().unwrap();
    assert_eq!(index.roots().len(),1);
    assert_ne!(index.roots()[0],id);
    session.undo().unwrap();
    assert_eq!(session.project().pages,old.pages);
}

#[test]
fn migrating_and_renaming_observed_layer_labels_does_not_change_authored_attribute() {
    use desegnos_core::{CanvasDocument,ElementKind,ElementPatch,document_layer_projection,empty_element};
    let mut old=Project::new("Author-owned attributes".into(),
        Viewport { width:800,height:600 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut card=empty_element(ElementKind::Box,rect(20.,30.));
    card.name=Some("Editor display name".into());
    let id=card.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(card);
    let css=r#"#card{position:absolute;left:20px;top:30px;width:120px;height:70px}[data-d-name="Author CMS name"] + #target{background:#b83dc5}"#;
    let script="window.originalName=document.querySelector('#card').dataset.dName;";
    old.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!(r#"<!doctype html><main><div data-d="{id}" id="card" data-d-name="Author CMS name"></div>
           <span id="target">Keep adjacent paint</span></main>"#),
        css:css.into(),js:script.into(),
    }.into()));
    let before=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
    let migrated=desegnos_core::prepare_document_projects(&old).unwrap();
    let baseline=sources(&migrated,size).clone();
    let rendered=CanvasDocument::for_editor_layout(&migrated,page,size).unwrap();
    assert_eq!(rendered.css,before.css);
    assert_eq!(rendered.js,before.js);
    let paint=|document:&CanvasDocument| {
        let Some(browser)=std::env::var_os("DESEGNOS_TEST_CHROMIUM") else {return};
        let directory=std::env::temp_dir().join(format!("desegnos-author-label-{}",Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        for (relative,data) in &document.assets {
            let file=directory.join(relative);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file,data.as_slice()).unwrap();
        }
        std::fs::write(directory.join("index.css"),&document.css).unwrap();
        let file=directory.join("index.html");
        let probe=r#"<script>window.addEventListener('load',()=>{
            const el=document.querySelector('#target');
            document.body.dataset.livePaint=getComputedStyle(el).backgroundColor;
            document.body.dataset.liveName=window.originalName;
        });</script>"#;
        let html=if document.html.contains("</body>") {
            document.html.replace("</body>",&format!("{probe}</body>"))
        } else { format!("{}{probe}",document.html) };
        std::fs::write(&file,html).unwrap();
        let output=std::process::Command::new(&browser).args([
            "--headless","--disable-gpu","--disable-background-networking","--no-first-run",
            "--virtual-time-budget=2000","--dump-dom",
            &format!("--user-data-dir={}/profile",directory.display()),&format!("file://{}",file.display()),
        ]).output().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
        assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
        let result=String::from_utf8(output.stdout).unwrap();
        assert!(result.contains(r#"data-live-paint="rgb(184, 61, 197)""#),"{result}");
        assert!(result.contains(r#"data-live-name="Author CMS name""#),"{result}");
    };
    paint(&before);
    paint(&rendered);
    let layer=|project:&Project| document_layer_projection(project,page,size,id).unwrap();
    assert_eq!(layer(&migrated).name.as_deref(),Some("Editor display name"));
    let mut session=Session::new(migrated).unwrap();
    for name in [Some("New editor label"),None] {
        session.execute(session.project().revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),
                name:Some(name.map(str::to_owned)),..Default::default() }],
        }).unwrap();
        let updated=sources(session.project(),size);
        assert!(updated.html.contains(r#"data-d-name="Author CMS name""#));
        assert_eq!(updated.css,css);
        assert_eq!(updated.js,script);
        assert_eq!(layer(session.project()).name.as_deref(),name);
    }
    session.undo().unwrap();
    assert_eq!(layer(session.project()).name.as_deref(),Some("New editor label"));
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&baseline);

    let mut sensitive=old;
    sensitive.pages[0].sizes[0].code_mut().unwrap().css.push_str(
        "[data-desegnos-editor-label] + #target{background:red}");
    let raw=CanvasDocument::for_editor_layout(&sensitive,page,size).unwrap();
    let converted=desegnos_core::prepare_document_open(&sensitive).unwrap();
    let converted_sources=sources(&converted,size).as_ref().clone();
    assert_eq!(converted_sources.css,sources(&sensitive,size).css);
    assert!(!converted_sources.html.contains("data-desegnos-editor-label"));
    assert!(converted.has_only_document_layouts());
    assert_eq!(CanvasDocument::for_editor_layout(&converted,page,size).unwrap().css,raw.css);
    assert_eq!(CanvasDocument::for_editor_layout(&converted,page,size).unwrap().js,raw.js);
    assert_eq!(layer(&converted).name.as_deref(),Some("Editor display name"));
    paint(&raw);
    paint(&CanvasDocument::for_editor_layout(&converted,page,size).unwrap());
    let mut session=Session::new(converted).unwrap();
    for name in [Some("Private title"), None] {
        session.execute(session.project().revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),
                name:Some(name.map(str::to_owned)),..Default::default() }],
        }).unwrap();
        assert_eq!(sources(session.project(),size).as_ref(),&converted_sources);
        assert_eq!(layer(session.project()).name.as_deref(),name);
        assert_eq!(desegnos_core::editor_layer_description(session.project(),Some(page),Some(size),id)
            .unwrap().2,name.unwrap_or("div"));
    }
    session.undo().unwrap();
    assert_eq!(layer(session.project()).name.as_deref(),Some("Private title"));
    let copy=session.project().capture_authored_copy(&[(page,size,id)]).unwrap().unwrap();
    let (commands,new_ids)=session.project().plan_authored_paste(&copy,page,size,None,16.).unwrap();
    for command in commands {
        session.execute(session.project().revision,command).unwrap();
    }
    let duplicate=new_ids[0];
    assert_ne!(duplicate,id);
    assert_eq!(document_layer_projection(session.project(),page,size,duplicate).unwrap().name.as_deref(),
        Some("Private title"));
    assert!(!sources(session.project(),size).html.contains("data-desegnos-editor-label"));
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size).as_ref(),&converted_sources);
    let drag=session.project().prepare_document_drag_copy(page,size,None,&[id]).unwrap();
    let dragged=drag.roots()[0];
    let command=drag.command(session.project(),vec![desegnos_core::DocumentPlacement {
        id:dragged,before:Rect{x:20.,y:30.,width:120.,height:70.},
        after:Rect{x:47.,y:52.,width:120.,height:70.},
    }]).unwrap().unwrap();
    session.execute(session.project().revision,command).unwrap();
    assert_eq!(document_layer_projection(session.project(),page,size,dragged).unwrap().name.as_deref(),
        Some("Private title"));
    session.undo().unwrap();

    let phone=Uuid::new_v4();
    session.execute(session.project().revision,Command::DuplicatePageSize {
        page_id:page,source_size_id:size,size:desegnos_core::StoredPageSize {id:phone,label:"Extra".into(),width:390,height:640,
            kind:BoundaryKind::Page,x:1000.,y:0.,elements:Default::default(),code:None}.into(),
        moves:vec![],reference:vec![],
    }).unwrap();
    let phone_id=sources(session.project(),phone).layer_index().unwrap().roots()[0];
    assert_ne!(phone_id,id);
    assert_eq!(document_layer_projection(session.project(),page,phone,phone_id).unwrap().name.as_deref(),
        Some("Private title"));
    session.execute(session.project().revision,Command::AdaptLayout {
        page_id:page,source_size_id:size,size_id:phone,
    }).unwrap();
    let adapted=sources(session.project(),phone).layer_index().unwrap().roots()[0];
    assert_ne!(adapted,phone_id);
    assert_eq!(document_layer_projection(session.project(),page,phone,adapted).unwrap().name.as_deref(),
        Some("Private title"));
    let copy=session.project().capture_authored_copy(&[(page,size,id)]).unwrap().unwrap();
    session.execute(session.project().revision,Command::MoveDocumentClipboard {
        bundle:copy,page_id:page,size_id:phone,parent_id:None,offset:0.,offset_xy:None,
    }).unwrap();
    assert_eq!(document_layer_projection(session.project(),page,phone,id).unwrap().name.as_deref(),
        Some("Private title"));
    assert!(document_layer_projection(session.project(),page,size,id).is_err());
    session.undo().unwrap();
    assert_eq!(layer(session.project()).name.as_deref(),Some("Private title"));
}

#[test]
fn migrating_an_author_owned_lock_attribute_keeps_lock_editable_without_repainting_siblings() {
    use desegnos_core::{CanvasDocument,ElementKind,ElementPatch,document_layer_projection,empty_element};
    let mut old=Project::new("Author lock attributes".into(),
        Viewport { width:800,height:600 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let box_layer=empty_element(ElementKind::Box,rect(20.,30.));
    let id=box_layer.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(box_layer);
    let css=r#"[data-d-locked="catalogue"] + #sibling{color:#60a5b3}"#;
    let js="window.lockCatalogue=document.querySelector('#box').dataset.dLocked;";
    old.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!(r#"<main><div id="box" data-d="{id}" data-d-locked="catalogue">Keep me</div>
         <span id="sibling">Keep my paint</span></main>"#),
        css:css.into(),js:js.into(),
    }.into()));
    let before=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
    let migrated=desegnos_core::prepare_document_projects(&old).unwrap();
    let baseline=sources(&migrated,size).clone();
    assert_eq!(CanvasDocument::for_editor_layout(&migrated,page,size).unwrap().css,before.css);
    let mut session=Session::new(migrated).unwrap();
    for locked in [true,false] {
        session.execute(session.project().revision,Command::UpdateElements {
            page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),locked:Some(locked),..Default::default() }],
        }).unwrap();
        let code=sources(session.project(),size);
        assert!(code.html.contains(r#"data-d-locked="catalogue""#));
        assert_eq!(code.css,css);
        assert_eq!(code.js,js);
        assert_eq!(document_layer_projection(session.project(),page,size,id).unwrap().locked,locked);
        if locked {
            assert!(session.execute(session.project().revision,Command::UpdateElements {
                page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),name:Some(Some("Should fail".into())),..Default::default() }],
            }).unwrap_err().0.contains("Unlock"));
        }
    }
    session.undo().unwrap();
    assert!(document_layer_projection(session.project(),page,size,id).unwrap().locked);
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&baseline);
    let mut sensitive = old;
    sensitive.pages[0].sizes[0].legacy_elements_mut()[0].locked=true;
    sensitive.pages[0].sizes[0].code_mut().unwrap().css.push_str(
        "[data-desegnos-editor-lock] + #sibling{color:red}");
    let published=desegnos_core::prepare_document_open(&sensitive).unwrap();
    assert!(published.has_only_document_layouts());
    let active=sources(&published,size);
    let baseline=active.as_ref().clone();
    assert!(!baseline.html.contains("data-desegnos-editor-lock"));
    assert_eq!(active.private_layer_metadata()[&id].locked,Some(true));
    let mut history=Session::new(published).unwrap();
    let edit=|value| Command::UpdateElements { page_id:page,patches:vec![ElementPatch {
        id,size_id:Some(size),locked:Some(value),..Default::default()
    }] };
    assert!(history.execute(history.project().revision,Command::UpdateElements {
        page_id:page,patches:vec![ElementPatch { id,size_id:Some(size),
            name:Some(Some("Cannot rename locked layer".into())),..Default::default() }],
    }).unwrap_err().0.contains("Unlock"));
    history.execute(history.project().revision,edit(false)).unwrap();
    let unlocked=sources(history.project(),size);
    assert!(!unlocked.layer_index().unwrap().locked_by_ancestry(id));
    assert_eq!(unlocked.as_ref(),&baseline);
    let mut transaction=desegnos_core::DocTransaction::begin(unlocked);
    transaction.set_layer_lock(id,true).unwrap();
    let restored=transaction.commit(unlocked).unwrap();
    assert!(restored.layer_index().unwrap().locked_by_ancestry(id));
    assert_eq!(restored.as_ref(),&baseline);
    history.undo().unwrap();
    assert!(sources(history.project(),size).layer_index().unwrap().locked_by_ancestry(id));
}

#[test]
fn migrating_a_layer_kind_keeps_the_authors_own_data_kind_and_convert_remains_editable() {
    use desegnos_core::{ElementKind,document_layer_projection,empty_element};
    let mut old=Project::new("Author kind markers".into(),
        Viewport { width:800,height:600 },Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut card=empty_element(ElementKind::Text,rect(20.,30.));
    card.text="Open details".into();
    let id=card.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(card);
    let css=r#"[data-d-kind="catalogue-widget"] + #sibling{color:#ad176a}"#;
    old.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!(r#"<main><div id="box" data-d="{id}" data-d-kind="catalogue-widget">Open details</div>
         <span id="sibling">Keep colour</span></main>"#),
        css:css.into(),js:String::new(),
    }.into()));
    let migrated=desegnos_core::prepare_document_projects(&old).unwrap();
    let baseline=sources(&migrated,size).clone();
    assert_eq!(document_layer_projection(&migrated,page,size,id).unwrap().kind,ElementKind::Text);
    let mut session=Session::new(migrated).unwrap();
    session.execute(session.project().revision,Command::ConvertLayoutLayer {
        page_id:page,size_id:size,id,kind:ElementKind::Button,image:None,
    }).unwrap();
    let code=sources(session.project(),size);
    assert!(code.html.contains(r#"data-d-kind="catalogue-widget""#) && code.html.contains("<button"));
    assert_eq!(code.css,css);
    assert_eq!(document_layer_projection(session.project(),page,size,id).unwrap().kind,ElementKind::Button);
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&baseline);
    let mut sensitive=old;
    sensitive.pages[0].sizes[0].code_mut().unwrap().css.push_str(
        "[data-desegnos-editor-kind] + #sibling {color:red}");
    let migrated=desegnos_core::prepare_document_open(&sensitive).unwrap_or_else(|| panic!(
        "observed layer kind: {:?}",desegnos_core::prepare_document_projects(&sensitive).err()));
    assert!(migrated.has_only_document_layouts());
    let original=sources(&migrated,size).clone();
    assert_eq!(original.private_layer_metadata()[&id].kind.as_deref(),Some("text"));
    assert_eq!(document_layer_projection(&migrated,page,size,id).unwrap().kind,ElementKind::Text);
    assert!(!original.html.contains("data-desegnos-editor-kind"));
    let mut changed=Session::new(migrated).unwrap();
    changed.execute(changed.project().revision,Command::ConvertLayoutLayer {
        page_id:page,size_id:size,id,kind:ElementKind::Button,image:None,
    }).unwrap();
    let updated=sources(changed.project(),size);
    assert_eq!(updated.private_layer_metadata()[&id].kind.as_deref(),Some("button"));
    assert_eq!(updated.css,original.css);
    assert!(updated.html.contains(r#"<button id="box""#) && updated.html.contains(r#"data-d-kind="catalogue-widget""#));
    assert!(!updated.html.contains("data-desegnos-editor-kind"));
    changed.undo().unwrap();
    assert_eq!(sources(changed.project(),size),&original);
}

#[test]
fn only_an_actual_inline_observer_isolates_migrated_layer_metadata() {
    use desegnos_core::{ElementKind, empty_element};
    for observes in [false, true] {
        let mut project = Project::new("Authored inline metadata".into(),
            Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
        let size = project.pages[0].base_size_id();
        let mut button = empty_element(ElementKind::Button, rect(25., 30.));
        button.name = Some("Editor label".into());
        let id = button.id;
        let observer = if observes { r#" onclick="document.title=this.dataset.dName""# } else { "" };
        project.pages[0].sizes[0].legacy_elements_mut().push(button);
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html: format!(r#"<button data-d="{id}" data-d-name="Original"{observer}>Keep</button>"#),
            css: "button{color:navy}".into(),
            js: String::new(),
        }.into()));
        let migrated = desegnos_core::prepare_document_projects(&project).unwrap();
        let html = &sources(&migrated, size).html;
        if observes {
            assert!(html.contains(r#"data-d-name="Original""#));
            assert!(html.contains(r#"data-desegnos-editor-label="Editor label""#));
            assert!(html.contains(observer.trim_start()));
        } else {
            assert!(html.contains(r#"data-d-name="Editor label""#));
            assert!(!html.contains("data-desegnos-editor-label"));
        }
    }
}

#[test]
fn code_draft_can_edit_around_legacy_slots_but_cannot_create_or_duplicate_them() {
    use desegnos_core::{CodeDraft, ElementKind, LayoutCodeDraft, empty_element};
    let mut project = Project::new("Old mixed source".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let card = empty_element(ElementKind::Box, rect(25., 30.));
    let old_slot = format!(r#"<template data-d="{}" data-desegnos-model></template>"#, card.id);
    project.pages[0].sizes[0].legacy_elements_mut().push(card);
    let before = format!("<main>{old_slot}<p>Old heading</p></main>");
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: before.clone(), ..Default::default()
    }.into()));
    let mut session = Session::new(project).unwrap();
    let command = |expected: &str, next: String| Command::PublishCodeDrafts {
        layouts: vec![LayoutCodeDraft {
            page_id:page, size_id:size, html:Some(CodeDraft { expected:expected.into(),text:next }), css:None, js:None,
        }],
    };
    let original = session.project().clone();
    for prohibited in [
        before.replace("</main>", &format!("{old_slot}</main>")),
        before.replace("</main>", &format!("<template data-d='{}' DATA-DESEGNOS-MODEL></template></main>", Uuid::new_v4())),
    ] {
        let err = session.execute(original.revision, command(&before, prohibited)).unwrap_err();
        assert!(err.0.contains("cannot add a legacy model placeholder"));
        assert_eq!(session.project(), &original);
    }

    let next = before.replace("Old heading", "New heading about data-desegnos-model");
    session.execute(original.revision, command(&before, next.clone())).unwrap();
    let changed = session.project();
    assert_eq!(changed.pages[0].sizes[0].code().unwrap().html, next);
    assert_eq!(changed.pages[0].sizes[0].elements().len(), 1);
    session.undo().unwrap();
    assert_eq!(session.project().pages, original.pages);
}

#[test]
fn showing_a_source_layer_clears_only_its_literal_inline_hide() {
    use desegnos_core::{ElementPatch, document_layer_projection};
    let mut project = Project::new("Inline hide".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = project.home_page_id;
    let size = project.pages[0].base_size_id();
    let id = Uuid::new_v4();
    let original = PageCode {
        html: format!(r#"<main><article data-d="{id}" hidden data-d-visible="false" style="color: navy; /* keep */ DISPLAY: none ! important; padding: 2px; --example: 'display:none;'">Hide once</article><div style="display:none">Leave hidden</div></main>"#),
        css: "main > article { background: #18ffa2; }".into(), js: "console.log('untouched');".into(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(original.clone().into()));
    let mut session = Session::new(project).unwrap();
    let patch = |visible| Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
        id, size_id: Some(size), visible: Some(visible), ..Default::default()
    }] };
    session.execute(0, patch(true)).unwrap();
    let now = sources(session.project(), size);
    assert!(document_layer_projection(session.project(), page, size, id).unwrap().visible);
    assert!(now.html.contains("color: navy; /* keep */  padding: 2px; --example: 'display:none;'"));
    assert!(now.html.contains(r#"<div style="display:none">Leave hidden</div>"#));
    assert!(!now.html.contains("DISPLAY: none"));
    assert_eq!(now.css, original.css);
    assert_eq!(now.js, original.js);
    let visible = now.clone();
    session.execute(session.project().revision, patch(false)).unwrap();
    assert!(!document_layer_projection(session.project(), page, size, id).unwrap().visible);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &visible);
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
}

#[test]
fn observed_legacy_visibility_preserves_raw_author_marker_and_adjacent_paint() {
    use desegnos_core::{CanvasDocument, ElementKind, ElementPatch, document_layer_projection, empty_element};
    let mut old = Project::new("Observed hidden layer".into(),
        Viewport { width: 900, height: 650 }, Appearance::Light).unwrap();
    let page = old.home_page_id;
    let size = old.pages[0].base_size_id();
    let mut badge = empty_element(ElementKind::Box, rect(25., 30.));
    badge.visible = false;
    let id = badge.id;
    old.pages[0].sizes[0].legacy_elements_mut().push(badge);
    let css = "#badge{display:flex!important} #adjacent{background:blue} [data-d-visible='false']+#adjacent{background:#bc3178}";
    old.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html: format!(r#"<main><div id="badge" data-d="{id}" data-d-visible="false" style="color: navy; display:none!important; padding:2px">Badge</div><b id="adjacent">Keep adjacent</b></main>"#),
        css: css.into(), js: String::new(),
    }.into()));
    for private in [false,true] {
        let mut old=old.clone();
        let raw=old.pages[0].sizes[0].code_mut().unwrap();
        if private {
            raw.css.push_str(" [data-desegnos-editor-visible] + #adjacent{background:red}");
        }
        let css=raw.css.clone();
        let mut unsupported = old.clone();
        unsupported.pages[0].sizes[0].code_mut().unwrap().css.push_str(" #badge[data-d-visible='false']{display:none!important}");
        assert!(desegnos_core::prepare_document_projects(&unsupported).is_err());

        let before = CanvasDocument::for_editor_layout(&old, page, size).unwrap();
        let converted = desegnos_core::prepare_document_projects(&old).unwrap();
        let hidden = CanvasDocument::for_editor_layout(&converted, page, size).unwrap();
        let baseline = sources(&converted, size).clone();
        assert_eq!(baseline.html.contains(r#"data-desegnos-editor-visible="false""#), !private);
        assert_eq!(baseline.private_layer_metadata().get(&id).and_then(|props| props.visible),
            private.then_some(false));
        assert!(!document_layer_projection(&converted, page, size, id).unwrap().visible);
        let mut session = Session::new(converted).unwrap();
        let toggle = |visible| Command::UpdateElements { page_id: page, patches: vec![ElementPatch {
            id, size_id: Some(size), visible: Some(visible), ..Default::default()
        }] };
        session.execute(0, toggle(true)).unwrap();
        let visible = CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
        assert!(document_layer_projection(session.project(), page, size, id).unwrap().visible);
        let shown = sources(session.project(), size).clone();
        assert!(shown.html.contains(r#"data-d-visible="false""#));
        assert_eq!(shown.html.contains(r#"data-desegnos-editor-visible="true""#), !private);
        assert_eq!(shown.private_layer_metadata().get(&id).and_then(|props| props.visible),
            private.then_some(true));
        assert!(!shown.html.contains("display:none"));
        assert_eq!(shown.css, css);
        session.execute(session.project().revision, toggle(false)).unwrap();
        let hidden_again = CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
        assert!(!document_layer_projection(session.project(), page, size, id).unwrap().visible);
        assert!(sources(session.project(), size).html.contains("desegnos-editor-hide"));
        session.execute(session.project().revision, toggle(true)).unwrap();
        assert_eq!(sources(session.project(), size), &shown);
        session.undo().unwrap();
        session.undo().unwrap();
        assert_eq!(sources(session.project(), size), &shown);
        session.undo().unwrap();
        assert_eq!(sources(session.project(), size), &baseline);

        if let Some(browser) = std::env::var_os("DESEGNOS_TEST_CHROMIUM") {
            for (doc, display) in [(&before, "none"), (&hidden, "none"), (&visible, "flex"), (&hidden_again, "none")] {
                let folder = std::env::temp_dir().join(format!("document-hidden-boundary-{}", Uuid::new_v4()));
                std::fs::create_dir_all(&folder).unwrap();
                let file = folder.join("index.html");
                std::fs::write(folder.join("index.css"), &doc.css).unwrap();
                let verify = r#"<script>
    document.body.dataset.display=getComputedStyle(document.querySelector('#badge')).display;
    document.body.dataset.adjacent=getComputedStyle(document.querySelector('#adjacent')).backgroundColor;
    </script>"#;
                std::fs::write(&file, doc.html.replace("</body>", &format!("{verify}</body>"))).unwrap();
                let output = std::process::Command::new(&browser).args([
                    "--headless", "--disable-gpu", "--disable-background-networking", "--no-first-run", "--dump-dom",
                    &format!("--user-data-dir={}/profile", folder.display()), &format!("file://{}", file.display()),
                ]).output().unwrap();
                std::fs::remove_dir_all(folder).unwrap();
                assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
                let text = String::from_utf8(output.stdout).unwrap();
                assert!(text.contains(&format!(r#"data-display="{display}""#)), "{text}");
                assert!(text.contains(r#"data-adjacent="rgb(188, 49, 120)""#), "{text}");
            }
        }
    }
}

#[test]
fn wrapped_authored_textarea_migrates_and_edits_only_its_owned_value() {
    use desegnos_core::{CanvasDocument, Command, ElementKind, ElementPatch, Session, empty_element};
    let mut old=Project::new("Wrapped notes".into(),Viewport{width:900,height:650},Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let field=empty_element(ElementKind::Textarea,rect(60.,56.));
    let id=field.id;
    let html=format!(r#"<!doctype html><html><body><main><label id='wrapper' data-d='{id}'><span>Person’s note</span><textarea id='answer' aria-label='Your note'>Keep &amp; edit</textarea><small>Hint stays</small></label><textarea id='unrelated'>Leave me alone</textarea></main></body></html>"#);
    let css="main > label > textarea {width:260px; height:120px} main > label > small {color:#382712}";
    let js="document.querySelector('#answer').addEventListener('input',()=>document.title='Edited')";
    old.pages[0].sizes[0].legacy_elements_mut().push(field);
    old.pages[0].sizes[0].replace_file_code(Some(PageCode {html:html.clone(),css:css.into(),js:js.into()}.into()));

    let baseline=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
    let project=desegnos_core::prepare_document_open(&old).expect("owned wrapped textarea may be converted");
    let source=project.pages[0].sizes[0].document_source().unwrap().clone();
    assert!(source.html.contains("<textarea id='answer' aria-label='Your note'>Keep &amp; edit</textarea>"));
    let old_paint=dom_query::Document::from(baseline.html.as_str());
    let new_paint=CanvasDocument::for_editor_layout(&project,page,size).unwrap();
    let parsed=dom_query::Document::from(new_paint.html.as_str());
    assert_eq!(parsed.select("#answer").html(),old_paint.select("#answer").html());
    let projected=desegnos_core::document_layer_projection(&project,page,size,id).unwrap();
    assert_eq!(projected.kind,ElementKind::Textarea);
    assert_eq!(projected.text,"Keep & edit");

    let mut session=Session::new(project).unwrap();
    let set=|session:&mut Session,text:&str| session.execute(session.project().revision,Command::UpdateElements {
        page_id:page,patches:vec![ElementPatch{id,size_id:Some(size),text:Some(text.into()),..Default::default()}],
    });
    let read=|session:&Session| session.project().pages[0].sizes[0].document_source().unwrap().clone();
    let value="\n2 < 3 & café\nTrailing line\n";
    set(&mut session,value).unwrap();
    let edited=read(&session);
    assert!(edited.html.contains("<textarea id='answer' aria-label='Your note'>\n\n2 &lt; 3 &amp; café\nTrailing line\n</textarea>"));
    assert!(edited.html.contains("<span>Person’s note</span>") && edited.html.contains("<small>Hint stays</small>"));
    assert!(edited.html.contains("<textarea id='unrelated'>Leave me alone</textarea>"));
    assert_eq!(edited.css,source.css);
    assert_eq!(edited.js,source.js);
    assert_eq!(desegnos_core::document_layer_projection(session.project(),page,size,id).unwrap().text,value);
    session.undo().unwrap();
    assert_eq!(read(&session),source);
    session.redo().unwrap();
    assert_eq!(read(&session),edited);
    set(&mut session,"").unwrap();
    assert!(read(&session).html.contains("<textarea id='answer' aria-label='Your note'></textarea>"));

    let mut ambiguous=old;
    ambiguous.pages[0].sizes[0].code_mut().unwrap().html=html.replace("</label>","<textarea>Second value</textarea></label>");
    assert!(desegnos_core::prepare_document_open(&ambiguous).is_none(),"ambiguous wrapper must stay editable in compatibility rather than pick a field");
}

#[test]
fn wrapped_native_media_migrates_only_when_its_url_can_be_edited_in_place() {
    use desegnos_core::{Command, ElementKind, ElementPatch, Session, empty_element};
    for (kind,tag) in [(ElementKind::Video,"video"),(ElementKind::Audio,"audio")] {
        let mut old=Project::new("Wrapped media".into(),Viewport{width:900,height:650},Appearance::Light).unwrap();
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut field=empty_element(kind,rect(60.,56.));
        let id=field.id;
        let before="https://example.invalid/first";
        let after="https://example.invalid/second";
        field.url=Some(before.into());
        let html=format!(r#"<!doctype html><html><body><figure id="wrap" data-d="{id}"><{tag} controls id="player" preload="none" src="{before}"><track kind="captions" srclang="en"></{tag}><figcaption>Keep label</figcaption></figure></body></html>"#);
        old.pages[0].sizes[0].legacy_elements_mut().push(field);
        old.pages[0].sizes[0].replace_file_code(Some(PageCode{html:html.clone(),css:"#wrap > #player {width:220px}".into(),js:"document.body.dataset.mode='stable'".into()}.into()));
        let project=desegnos_core::prepare_document_open(&old).unwrap_or_else(||panic!(
            "wrapped ordinary direct {tag} URL survives: {:?}", desegnos_core::prepare_document_projects(&old).err()
        ));
        let source=project.pages[0].sizes[0].document_source().unwrap().clone();
        let mut session=Session::new(project).unwrap();
        session.execute(0,Command::UpdateElements {page_id:page,patches:vec![
            ElementPatch{id,size_id:Some(size),url:Some(Some(after.into())),..Default::default()},
        ]}).unwrap();
        let updated=session.project().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(updated.html,source.html.replace(before,after));
        assert_eq!((updated.css.as_str(),updated.js.as_str()),(source.css.as_str(),source.js.as_str()));
        let projection=desegnos_core::document_layer_projection(session.project(),page,size,id).unwrap();
        assert_eq!(projection.url.as_deref(),Some(after));
        session.undo().unwrap();
        assert_eq!(session.project().pages[0].sizes[0].document_source().unwrap(),&source);
        session.redo().unwrap();
        assert!(session.project().pages[0].sizes[0].document_source().unwrap().html.contains(after));
        let mut unsupported=old;
        unsupported.pages[0].sizes[0].code_mut().unwrap().html=html.replace("<track", &format!(r#"<source src="{before}"><track"#));
        assert!(desegnos_core::prepare_document_open(&unsupported).is_none());
    }
}

#[test]
fn wrapped_iframe_has_a_scoped_url_without_changing_its_sandbox_or_caption() {
    use desegnos_core::{Command, ElementKind, ElementPatch, Session, empty_element};
    for opaque in [false,true] {
        let mut old=Project::new("Wrapped iframe".into(),Viewport{width:900,height:650},Appearance::Light).unwrap();
        let page=old.home_page_id;
        let size=old.pages[0].base_size_id();
        let mut field=empty_element(ElementKind::Embed,rect(60.,56.));
        let id=field.id;
        let before="https://example.invalid/first";
        let after="https://example.invalid/second";
        field.url=Some(before.into());
        let attrs=if opaque {format!(r#"src="{before}" srcdoc="&lt;h1&gt;Keep local document&lt;/h1&gt;""#)} else {format!(r#"src="{before}""#)};
        let html=format!(r#"<!doctype html><html><body><figure id="wrap" data-d="{id}"><iframe id="preview" title="Keep title" sandbox="" {attrs}></iframe><figcaption>Keep label</figcaption></figure></body></html>"#);
        old.pages[0].sizes[0].legacy_elements_mut().push(field);
        old.pages[0].sizes[0].replace_file_code(Some(PageCode{html:html.clone(),css:"#wrap > #preview {width:220px}".into(),js:"document.body.dataset.mode='stable'".into()}.into()));
        let project=desegnos_core::prepare_document_open(&old).unwrap_or_else(||panic!(
            "unique sandboxed wrapper should migrate: {:?}", desegnos_core::prepare_document_projects(&old).err()
        ));
        let projected=desegnos_core::document_layer_projection(&project,page,size,id).unwrap();
        assert_eq!(projected.kind,ElementKind::Embed);
        assert_eq!(projected.url.as_deref(),(!opaque).then_some(before));
        let source=project.pages[0].sizes[0].document_source().unwrap().clone();
        let mut session=Session::new(project).unwrap();
        let result=session.execute(0,Command::UpdateElements {page_id:page,patches:vec![
            ElementPatch{id,size_id:Some(size),url:Some(Some(after.into())),..Default::default()},
        ]});
        if opaque {
            assert!(result.is_err());
            assert_eq!(session.project().pages[0].sizes[0].document_source().unwrap(),&source);
        } else {
            result.unwrap();
            let updated=session.project().pages[0].sizes[0].document_source().unwrap();
            assert_eq!(updated.html,source.html.replace(before,after));
            assert_eq!((updated.css.as_str(),updated.js.as_str()),(source.css.as_str(),source.js.as_str()));
            session.undo().unwrap();
            assert_eq!(session.project().pages[0].sizes[0].document_source().unwrap(),&source);
        }
        let mut unsupported=old;
        unsupported.pages[0].sizes[0].code_mut().unwrap().html=html.replace("</figure>", "<iframe sandbox srcdoc='Other frame'></iframe></figure>");
        assert!(desegnos_core::prepare_document_open(&unsupported).is_none());
    }
}

#[test]
fn shared_document_edit_promotes_each_compatible_old_instance_atomically() {
    use desegnos_core::{Command, ElementKind, ElementPatch, LinkedDefinition, RequestLayerLock, Session, empty_element};
    use std::sync::Arc;
    let mut old=Project::new("Mixed shared instances".into(),Viewport{width:900,height:650},Appearance::Light).unwrap();
    let page=old.home_page_id;
    let desktop=old.pages[0].base_size_id();
    let definition=Uuid::new_v4();
    let mut master=empty_element(ElementKind::Text,rect(0.,0.));
    master.text="Original shared value".into();
    old.linked.insert(definition,LinkedDefinition{id:definition,name:"Shared note".into(),master});
    let mut desk=empty_element(ElementKind::Box,rect(40.,70.));
    let mut phone=empty_element(ElementKind::Box,rect(25.,50.));
    desk.link=Some(definition);
    phone.link=Some(definition);
    let (desk_id,phone_id)=(desk.id,phone.id);
    old.pages[0].sizes[0].legacy_elements_mut().push(desk);
    let mut narrow=old.pages[0].sizes[0].clone();
    narrow.id=Uuid::new_v4();
    narrow.label="Phone".into();
    narrow.width=390;
    narrow.replace_legacy_elements(vec![phone].into());
    let phone=narrow.id;
    old.pages[0].sizes.push(narrow);
    let mixed=desegnos_core::prepare_document_layouts(&old,&[(page,desktop)]).unwrap();
    assert!(mixed.pages[0].size(desktop).unwrap().document_source().is_some());
    assert!(mixed.pages[0].size(phone).unwrap().document_source().is_none());
    let change=||Command::UpdateElements{page_id:page,patches:vec![
        ElementPatch{id:desk_id,size_id:Some(desktop),text:Some("Published once".into()),..Default::default()},
    ]};
    let mut session=Session::new(mixed.clone()).unwrap();
    let request=Arc::new(RequestLayerLock::new(page,phone));
    assert_eq!(request.add(session.project(),&[phone_id]),[phone_id]);
    session.protect_request_layers(&request);
    assert!(session.execute(0,change()).is_err());
    assert_eq!(session.project(),&mixed);
    drop(request);
    session.execute(0,change()).unwrap();
    assert!(session.project().has_only_document_layouts());
    for (size,id) in [(desktop,desk_id),(phone,phone_id)] {
        let live=desegnos_core::document_layer_projection(session.project(),page,size,id).unwrap();
        assert_eq!(live.text,"Published once");
    }
    let saved=session.project().clone();
    session.undo().unwrap();
    assert_eq!(session.project().pages,mixed.pages);
    assert_eq!(session.project().linked,mixed.linked);
    session.redo().unwrap();
    assert_eq!(session.project().pages,saved.pages);
    assert_eq!(session.project().linked,saved.linked);

    let mut protected=mixed;
    let mut embed=empty_element(ElementKind::Embed,rect(30.,95.));
    embed.url=Some("https://example.invalid/legacy".into());
    protected.pages[0].sizes[1].replace_file_code(Some(PageCode {html:format!(
        r#"<main><span data-d="{phone_id}">Original shared value</span><iframe data-d="{}" sandbox="allow-same-origin" src="https://example.invalid/legacy" srcdoc="&lt;p&gt;Local&lt;/p&gt;"></iframe></main>"#,embed.id),
        css:String::new(),js:String::new()
    }.into()));
    protected.pages[0].sizes[1].legacy_elements_mut().push(embed);
    let original=protected.clone();
    let mut protected_session=Session::new(protected).unwrap();
    assert!(protected_session.execute(0,change()).unwrap_err().0.contains("cannot preserve"));
    assert_eq!(protected_session.project(),&original);
}

#[test]
fn private_control_kind_is_shared_by_layer_inspection_and_source_edits() {
    use desegnos_core::{ElementKind, ElementPatch, InputType, document_layer_projection, empty_element};
    let mut old = Project::new("Private authored control roles".into(),
        Viewport {width: 900, height: 650}, Appearance::Light).unwrap();
    let page = old.home_page_id;
    let size = old.pages[0].base_size_id();
    let kinds = [ElementKind::Input{input_type:InputType::Text},ElementKind::Textarea,
        ElementKind::Select{options:vec!["Monthly".into(),"Annual".into()]},
        ElementKind::Audio,ElementKind::Video,ElementKind::Embed];
    let mut fields:Vec<_> = kinds.into_iter().enumerate()
        .map(|(i,kind)|empty_element(kind,rect(20.,20.+70.*i as f64))).collect();
    let ids:Vec<_> = fields.iter().map(|field|field.id).collect();
    for field in &mut fields[3..] {field.url=Some("https://example.invalid/original".into());}
    fields[0].text="Email".into(); fields[1].text="Old note".into(); fields[2].text="Annual".into();
    let bodies=[
        r#"<label for="email">Email address</label><input id="email" type="text" placeholder="Email">"#,
        r#"<label for="notes">Notes</label><textarea id="notes">Old note</textarea>"#,
        r#"<label for="plan">Billing period</label><select id="plan"><option value="m">Monthly</option><option value="a" selected>Annual</option></select>"#,
        r#"<audio id="sound" preload="none" controls src="https://example.invalid/original"></audio><span>Audio caption</span>"#,
        r#"<video id="movie" preload="none" controls src="https://example.invalid/original"></video><span>Video caption</span>"#,
        r#"<iframe id="frame" sandbox="" src="https://example.invalid/original"></iframe><span>Embedded caption</span>"#,
    ];
    let html=format!("<main>{}<b id='neighbor'>Keep neighbor</b></main>",ids.iter().zip(bodies)
        .map(|(id,body)|format!(r#"<div data-d="{id}" data-d-kind="author-role" data-desegnos-editor-kind="author-state">{body}</div>"#))
        .collect::<String>());
    let css = r#"[data-d-kind="author-role"] > label{color:blue}[data-desegnos-editor-kind="author-state"] + b{color:red}"#;
    let js = "document.querySelector('#neighbor').dataset.unchanged='yes'";
    old.pages[0].sizes[0].replace_legacy_elements(fields.into());
    old.pages[0].sizes[0].replace_file_code(Some(PageCode{html:html.clone(),css:css.into(),js:js.into()}.into()));
    let project=desegnos_core::prepare_document_open(&old).unwrap_or_else(||panic!(
        "private control roles should migrate: {:?}",desegnos_core::prepare_document_projects(&old).err()));
    let baseline=sources(&project,size).clone();
    assert_eq!(baseline.html,html);
    assert_eq!(baseline.private_layer_metadata().len(),6);
    let index=baseline.layer_index().unwrap();
    for (id,expected) in ids.iter().zip(["Email","Old note","Annual"]) {
        let element=document_layer_projection(&project,page,size,*id).unwrap();
        let entry=index.get(*id).unwrap();
        assert_eq!(entry.property_control_text(&element.kind),Some(expected));
        assert!(entry.control_text_is_property_only(&element.kind));
    }
    let mut session=Session::new(project).unwrap();
    let patches=vec![
        ElementPatch{id:ids[0],size_id:Some(size),input_type:Some(InputType::Email),text:Some("Your email".into()),..Default::default()},
        ElementPatch{id:ids[1],size_id:Some(size),text:Some("New note".into()),..Default::default()},
        ElementPatch{id:ids[2],size_id:Some(size),text:Some("Monthly".into()),..Default::default()},
        ElementPatch{id:ids[3],size_id:Some(size),url:Some(Some("https://example.invalid/sound".into())),..Default::default()},
        ElementPatch{id:ids[4],size_id:Some(size),url:Some(Some("https://example.invalid/movie".into())),..Default::default()},
        ElementPatch{id:ids[5],size_id:Some(size),url:Some(Some("https://example.invalid/frame".into())),..Default::default()},
    ];
    session.execute(session.project().revision,Command::UpdateElements{page_id:page,patches}).unwrap();
    let changed=sources(session.project(),size).clone();
    assert_eq!((changed.css.as_str(),changed.js.as_str()),(css,js));
    assert_eq!(changed.private_layer_metadata(),baseline.private_layer_metadata());
    assert_eq!(changed.html.matches("data-d-kind=\"author-role\"").count(),6);
    assert_eq!(changed.html.matches("data-desegnos-editor-kind=\"author-state\"").count(),6);
    let dom=Document::from(changed.html.as_str());
    assert_eq!(dom.select("#email").attr("type").as_deref(),Some("email"));
    assert_eq!(dom.select("#email").attr("placeholder").as_deref(),Some("Your email"));
    assert_eq!(dom.select("#notes").text().to_string(),"New note");
    assert_eq!(dom.select("#plan option[selected]").attr("value").as_deref(),Some("m"));
    for name in ["sound","movie","frame"] {
        assert_eq!(dom.select(&format!("#{name}")).attr("src").as_deref(),Some(format!("https://example.invalid/{name}").as_str()));
    }
    assert_eq!(dom.select("label[for='notes']").text().to_string(),"Notes");
    assert_eq!(dom.select("#neighbor").text().to_string(),"Keep neighbor");
    assert_eq!(document_layer_projection(session.project(),page,size,ids[0]).unwrap().kind,
        ElementKind::Input{input_type:InputType::Email});
    assert_eq!(document_layer_projection(session.project(),page,size,ids[2]).unwrap().text,"Monthly");
    session.undo().unwrap(); assert_eq!(sources(session.project(),size),&baseline);
    session.redo().unwrap(); assert_eq!(sources(session.project(),size),&changed);

    // Never pick a random descendant if author markup now contains two
    // untagged semantic controls. The original old file remains usable.
    for (needle,extra) in [("<input id=\"email\"", "<input id='second-email'>"),
        ("<select id=\"plan\"", "<select><option>Other</option></select>")] {
        let mut ambiguous=old.clone();
        let source=ambiguous.pages[0].sizes[0].code_mut().unwrap();
        source.html=source.html.replacen(needle,&format!("{extra}{needle}"),1);
        assert!(desegnos_core::prepare_document_open(&ambiguous).is_none());
        assert!(desegnos_core::prepare_document_projects(&ambiguous).is_err());
    }
}

#[test]
fn mixed_layout_promotes_native_and_managed_embed_routes_without_a_second_model() {
    use desegnos_core::{CanvasDocument,ElementKind,ElementPatch,document_layer_projection,empty_element};
    let mut old=Project::new("Mixed native embed".into(),Viewport{width:900,height:650},Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut session=Session::new(old).unwrap();
    let route_id=uid(0x9821);
    let next_id=uid(0x9822);
    for (id,name,path) in [(route_id,"Details","/details"),(next_id,"Other","/other")] {
        session.execute(session.project().revision,Command::AddCanvasPage{
            name:name.into(),path:path.into(),moves:vec![],reference:vec![],
            size:desegnos_core::StoredPageSize{id,label:"Desktop".into(),width:600,height:400,
                kind:BoundaryKind::Page,x:1200.,y:0.,elements:Default::default(),code:None}.into(),
        }).unwrap();
    }
    old=session.project().clone();
    let details=old.pages.iter().find(|p|p.path=="/details").unwrap().id;
    let mut frame=empty_element(ElementKind::Embed,rect(25.,30.));
    frame.url=Some("/details".into());
    let id=frame.id;
    let mut label=empty_element(ElementKind::Text,rect(145.,30.));
    label.text="Keep caption".into();
    let label_id=label.id;
    old.pages[0].sizes[0].replace_legacy_elements(vec![frame,label].into());
    let css="#caption{color:#7341aa} /* preserve author rule */";
    let js="document.getElementById('caption').dataset.kept='1';";
    old.pages[0].sizes[0].replace_file_code(Some(PageCode{
        html:format!(r#"<!doctype html><html><body><main><template data-d="{id}" data-desegnos-model></template><p id="caption" data-d="{label_id}">Keep caption</p></main></body></html>"#),
        css:css.into(),js:js.into(),
    }.into()));
    let before=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
    let project=desegnos_core::prepare_document_open(&old).expect("mixed native Embed must promote");
    assert!(project.has_only_document_layouts(),"{:?}",desegnos_core::prepare_document_projects(&old).err());
    let baseline=sources(&project,size).clone();
    assert!(!baseline.html.contains("data-desegnos-model"));
    assert!(baseline.css.starts_with(css));
    assert_eq!(baseline.js,js);
    assert!(baseline.html.contains("Keep caption"));
    assert!(baseline.layer_index().unwrap().embeds_page(project.page(details).unwrap()));
    let after=CanvasDocument::for_editor_layout(&project,page,size).unwrap();
    assert_eq!((after.css,after.js,after.assets),(before.css,before.js,before.assets));
    assert_eq!(document_layer_projection(&project,page,size,id).unwrap().url.as_deref(),Some("/details"));
    let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::UpdateElements{
        page_id:page,patches:vec![ElementPatch{id,size_id:Some(size),url:Some(Some("/other".into())),..Default::default()}]
    }).unwrap();
    assert_eq!(document_layer_projection(session.project(),page,size,id).unwrap().url.as_deref(),Some("/other"));
    let changed=sources(session.project(),size).clone();
    assert_eq!(changed.css,baseline.css);
    assert_eq!(changed.js,baseline.js);
    assert!(changed.html.contains("Keep caption"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&baseline);
    session.redo().unwrap();assert_eq!(sources(session.project(),size),&changed);
}

#[test]
fn migrated_logical_group_retains_each_member_in_its_actual_untagged_wrapper() {
    use desegnos_core::{CanvasDocument,ElementKind,ElementPatch,document_layer_projection,empty_element};
    let mut old=Project::new("Group across authored containers".into(),
        Viewport{width:900,height:650},Appearance::Light).unwrap();
    let page=old.home_page_id;
    let size=old.pages[0].base_size_id();
    let mut group=empty_element(ElementKind::Group,Rect{x:20.,y:30.,width:390.,height:180.});
    group.name=Some("Composite".into());
    let a=empty_element(ElementKind::Box,Rect{x:30.,y:40.,width:120.,height:60.});
    let b=empty_element(ElementKind::Box,Rect{x:220.,y:115.,width:130.,height:55.});
    let ids=[group.id,a.id,b.id];
    group.children=vec![a,b];
    old.pages[0].sizes[0].replace_legacy_elements(vec![group].into());
    let [g,a,b]=ids;
    let raw=PageCode{
        html:format!(r#"<!doctype html><html><body><main>
<section id="group-holder"><div data-d="{g}" id="group"></div></section>
<section id="left-holder"><div data-d="{a}" class="card" id="left"></div><b id="left-peer">Keep left peer</b></section>
<section id="right-holder"><div data-d="{b}" class="card" id="right"></div><b id="right-peer">Keep right peer</b></section>
</main></body></html>"#),
        css:"main{position:relative} #group{display:contents} #left-holder{position:absolute;left:30px;top:40px;transform-origin:0 0;transform:scale(2)} #right-holder{position:absolute;left:220px;top:115px;transform-origin:0 0;transform:scale(.5)} #left-holder>.card{position:absolute;width:120px;height:60px;background:#2185d4} #right-holder>.card{position:absolute;width:130px;height:55px;background:#178c52} .card + b{color:#6c2387}".into(),
        js:"document.getElementById('left-peer').dataset.keep='1';".into(),
    };
    old.pages[0].sizes[0].replace_file_code(Some(raw.clone().into()));
    let original=CanvasDocument::for_editor_layout(&old,page,size).unwrap();
    let project=desegnos_core::prepare_document_open(&old).unwrap_or_else(||panic!(
        "group members are distinct paint roots in real untagged parent wrappers: {:?}",desegnos_core::prepare_document_projects(&old).err()));
    assert!(project.has_only_document_layouts());
    let code=sources(&project,size).clone();
    assert_eq!(code.logical_groups()[&g],[a,b]);
    let dom=Document::from(code.html.as_str());
    for (parent,id) in [("group-holder",g),("left-holder",a),("right-holder",b)] {
        assert!(dom.select(&format!("#{parent} > [data-d='{id}']")).exists());
    }
    assert_eq!(code.css,raw.css);
    assert_eq!(code.js,raw.js);
    let compiled=CanvasDocument::for_editor_layout(&project,page,size).unwrap();
    assert_eq!((compiled.css,compiled.js,compiled.assets),(original.css,original.js,original.assets));
    let mut session=Session::new(project).unwrap();
    let change=Command::UpdateElements{page_id:page,patches:vec![ElementPatch{id:g,size_id:Some(size),visible:Some(false),..Default::default()}]};
    session.execute(session.project().revision,change).unwrap();
    assert!(!document_layer_projection(session.project(),page,size,g).unwrap().visible);
    session.undo().unwrap();
    assert_eq!(sources(session.project(),size),&code);

    let mut bundle=session.project().capture_authored_copy(&[(page,size,g)]).unwrap().unwrap();
    // Browser measured world->parent inverses: one authored wrapper is
    // scaled 2x; the other .5x. A duplicate must move 24 *world* pixels.
    let roots=session.project().authored_group_clipboard_motion_roots(&bundle,page,size).unwrap().unwrap();
    assert_eq!(roots.len(),2);
    assert_ne!(roots[&a],roots[&b]);
    bundle["groupParentDeltas"]=serde_json::json!({(a.to_string()):[0.5,0.,0.,0.5],(b.to_string()):[2.,0.,0.,2.]});
    let (commands,selected)=session.project().plan_authored_paste(&bundle,page,size,None,24.).unwrap();
    assert_eq!(selected.len(),1);
    let copied_group=selected[0];
    let [cmd]:[Command;1]=commands.try_into().unwrap();
    session.execute(session.project().revision,cmd).unwrap();
    let copied=sources(session.project(),size).clone();
    let members=&copied.logical_groups()[&copied_group];
    assert_eq!(members.len(),2);
    assert_eq!(copied.logical_groups()[&g],[a,b]);
    let dom=Document::from(copied.html.as_str());
    for (parent,id) in [("group-holder",copied_group),("left-holder",members[0]),("right-holder",members[1])] {
        assert!(dom.select(&format!("#{parent} > [data-d='{id}']")).exists());
    }
    assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(&copied,members[0],"background",900.).as_deref(),Some("#2185d4"));
    assert_eq!(desegnos_core::resolve_element_css_property_from_shared_code_for_width(&copied,members[1],"background",900.).as_deref(),Some("#178c52"));
    assert!(copied.css.starts_with(&raw.css));
    assert!(copied.css.contains("translate:12px 12px"));
    assert!(copied.css.contains("translate:48px 48px"));
    assert!(copied.html.contains("Keep left peer")&&copied.html.contains("Keep right peer"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&code);
    session.redo().unwrap();assert_eq!(sources(session.project(),size),&copied);
    session.undo().unwrap();

    // Deferred Cut and Paste in the original scope moves the real paint
    // roots in place; source wrappers, author CSS and sibling order survive.
    session.execute(session.project().revision,Command::MoveDocumentClipboard{
        bundle,page_id:page,size_id:size,parent_id:None,offset:0.,offset_xy:Some([30.,15.]),
    }).unwrap();
    let moved=sources(session.project(),size);
    assert_eq!(moved.html,code.html);
    assert!(moved.css.starts_with(&raw.css));
    assert!(moved.css.contains("translate:15px 7.5px"));
    assert!(moved.css.contains("translate:60px 30px"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&code);
}

#[test]
fn text_clip_is_a_reversible_scoped_paint_modifier_and_stack_edits_still_work(){
    use desegnos_core::{CascadeLens,CascadeState,CascadeWriter,FillOverlay,SharedPageCode};
    let [text,peer,overlay]=[uid(901),uid(902),uid(903)];
    let source=PageCode{html:format!("<main><h2 data-d='{text}' data-d-kind='text' class='title'>Hello</h2><h2 data-d='{peer}' data-d-kind='text' class='title'>Peer</h2></main>"),css:".title{color:#154b79;background:linear-gradient(90deg,red,blue) center/cover no-repeat}".into(),js:"".into()};
    let mut clipped=desegnos_core::set_text_clip(&source,text,900.,true).unwrap();
    let lens=CascadeLens::new(&clipped.html,&clipped.css,900.);
    assert_eq!(lens.get(text,CascadeState::Default,"background-clip").unwrap().resolved_value,"text");
    assert_eq!(lens.get(peer,CascadeState::Default,"background-clip").unwrap().resolved_value,"border-box");
    assert_eq!(lens.get(text,CascadeState::Default,"color").unwrap().resolved_value,"#154b79");
    assert!(desegnos_core::layered_print_paint(&clipped.html,&clipped.css));
    assert_eq!(desegnos_core::set_text_clip(&clipped,text,900.,false).unwrap(),source);
    desegnos_core::patch_fill_overlay(&mut clipped,text,900.,overlay,Some(FillOverlay::new(overlay)),None).unwrap();
    assert!(desegnos_core::has_text_clip(&clipped,text));
    CascadeWriter::apply_inspector_declarations_with_geometry(&mut clipped,text,900.,BTreeMap::from([("color".into(),Some("#102030".into()))]),None).unwrap();
    let released=desegnos_core::set_text_clip(&clipped,text,900.,false).unwrap();
    assert_eq!(desegnos_core::read_fill_overlays(&SharedPageCode::new(released.clone()),text,900.,None).unwrap().len(),1);
    let lens=CascadeLens::new(&released.html,&released.css,900.);
    assert_eq!(lens.get(text,CascadeState::Default,"color").unwrap().resolved_value,"#102030");
    assert_ne!(lens.get(text,CascadeState::Default,"background-clip").unwrap().resolved_value,"text");
    assert_eq!(lens.get(peer,CascadeState::Default,"color").unwrap().resolved_value,"#154b79");
    let (project,page,size)=fixture(source.clone());let mut session=Session::new(project).unwrap();
    session.execute(session.project().revision,Command::SetLayoutCode{page_id:page,size_id:size,code:clipped.clone()}).unwrap();
    session.undo().unwrap();assert_eq!(&**sources(session.project(),size),&source);
    session.redo().unwrap();assert_eq!(&**sources(session.project(),size),&clipped);
}

#[test]
fn document_shape_mask_reparents_intact_content_and_releases_reframed_child_with_one_undo(){
    let [photo,shape,peer,group]=[uid(910),uid(911),uid(912),uid(913)];
    let source=PageCode{html:format!("<main><div data-d='{photo}' data-d-kind='box' class='photo'><a href='/site'>Link</a></div><div data-d='{shape}' data-d-kind='ellipse' class='shape'></div><div data-d='{peer}' class='peer'></div></main>"),css:".photo{position:absolute;left:20px;top:40px;width:180px;height:150px;transform:rotate(10deg);background:#a63555}.shape{position:absolute;left:70px;top:80px;width:100px;height:70px;border-radius:50%;background:black}.peer{position:absolute;left:300px;top:40px;width:90px;height:50px;background:blue}".into(),js:"".into()};
    let (project,page,size)=fixture(source.clone());let mut session=Session::new(project).unwrap();
    let photo_rect=Rect{x:20.,y:40.,width:180.,height:150.};
    let shape_rect=Rect{x:70.,y:80.,width:100.,height:70.};
    let path=desegnos_core::mask_rectangle(shape_rect,desegnos_core::CornerRadii::uniform(0.),true);
    session.execute(session.project().revision,Command::StructureDocumentLayers{page_id:page,size_id:size,edit:DocumentStructure::Mask{group_id:group,mask_id:shape,bounds:shape_rect,rects:BTreeMap::from([(photo,photo_rect),(shape,shape_rect)]),path:path.clone()}}).unwrap();
    let masked=sources(session.project(),size).clone();
    assert_eq!(desegnos_core::mask_source(&masked,group),Some(shape));
    assert!(masked.html.contains("href='/site'"));
    let index=masked.layer_index().unwrap();assert_eq!(index.get(group).unwrap().children,vec![photo,shape]);assert_eq!(index.get(peer).unwrap().parent,None);
    let quad=desegnos_core::document_vector_path(&masked,group,desegnos_core::DocumentVector::Clip).unwrap().unwrap();
    assert_eq!(quad.nodes.len(),path.nodes.len());
    session.undo().unwrap();assert_eq!(&**sources(session.project(),size),&source);
    session.redo().unwrap();assert_eq!(sources(session.project(),size),&masked);
    let moved_photo=Rect{x:30.,y:55.,..photo_rect};
    session.execute(session.project().revision,Command::StructureDocumentLayers{page_id:page,size_id:size,edit:DocumentStructure::Ungroup{group_id:group,rects:BTreeMap::from([(photo,moved_photo),(shape,shape_rect)])}}).unwrap();
    let released=sources(session.project(),size);
    assert_eq!(released.layer_index().unwrap().roots(),&[photo,shape,peer]);
    assert!(!released.html.contains("data-d-mask"));
    let lens=desegnos_core::CascadeLens::from_shared(released,900.);
    assert_eq!(lens.get(photo,desegnos_core::CascadeState::Default,"left").unwrap().resolved_value,"30px");
    assert_eq!(lens.get(photo,desegnos_core::CascadeState::Default,"transform").unwrap().resolved_value,"rotate(10deg)");
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&masked);
}

#[test]
fn svg_mask_uses_viewbox_fit_and_refuses_multiple_or_transformed_contours(){
    use desegnos_core::{SharedPageCode,document_mask_vector};
    let mask=uid(921);
    let rect=Rect{x:0.,y:0.,width:200.,height:100.};
    let raw=PageCode{html:format!("<svg data-d='{mask}' data-d-kind='path' viewBox='10 20 100 100'><path d='M60 20 L110 70 L60 120 L10 70 Z'/></svg>"),css:String::new(),js:String::new()};
    let doc=|source:PageCode|SharedPageCode::new(source);
    let path=document_mask_vector(&doc(raw.clone()),mask,rect,900.).unwrap().unwrap();
    assert_eq!((path.nodes[0].x,path.nodes[0].y),(0.5,0.));
    assert_eq!((path.nodes[1].x,path.nodes[1].y),(0.75,0.5));
    assert_eq!((path.nodes[3].x,path.nodes[3].y),(0.25,0.5));
    let stretched=PageCode{html:raw.html.replace("viewBox=","preserveAspectRatio='none' viewBox="),..raw.clone()};
    assert_eq!(document_mask_vector(&doc(stretched),mask,rect,900.).unwrap().unwrap().nodes[1].x,1.);
    let wrapped=PageCode{html:format!("<div data-d='{mask}' data-d-kind='path'><svg viewBox='0 0 1 1' preserveAspectRatio='none' width='100%' height='100%'><path d='M0 0 L1 0 L1 1 L0 1 Z'/></svg></div>"),..Default::default()};
    assert_eq!(document_mask_vector(&doc(wrapped),mask,rect,900.).unwrap().unwrap().nodes.len(),4);
    let hole=PageCode{html:raw.html.replace("L10 70 Z","L10 70 Z M50 50 L70 50 L70 70 L50 70 Z"),..raw.clone()};
    let hole=doc(hole);let before=hole.clone();
    assert!(document_mask_vector(&hole,mask,rect,900.).is_err(),"a multi-contour mask must refuse");
    assert_eq!(hole,before,"invalid mask inspection leaves the document unchanged");
    let transform=PageCode{html:raw.html.replace("<path d=","<path transform='rotate(20)' d="),..raw.clone()};
    assert!(document_mask_vector(&doc(transform),mask,rect,900.).is_err());
}

#[test]
fn mask_clipboard_and_resize_keep_fixed_frame_and_independent_source_owners(){
    use desegnos_core::{CascadeLens,CascadeState,DocumentPlacement,DocumentVector};
    let [photo,shape,peer,group,phone]=[uid(931),uid(932),uid(933),uid(934),uid(935)];
    let start=PageCode{html:format!("<main><div data-d='{photo}' data-d-kind='box' class='photo'></div><svg data-d='{shape}' data-d-kind='path' viewBox='0 0 100 70'><path d='M50 0 L100 35 L50 70 L0 35 Z'/></svg><div data-d='{peer}' class='peer'></div></main>"),css:format!(".photo{{position:absolute;left:20px;top:40px;width:180px;height:150px;background:#a63555}}[data-d='{shape}']{{position:absolute;left:70px;top:80px;width:100px;height:70px}}.peer{{position:absolute;width:90px;height:50px;background:blue}}"),js:String::new()};
    let (mut project,page,size)=fixture(start.clone());
    let mut other=project.pages[0].sizes[0].clone();other.id=phone;other.width=390;other.label="Phone".into();other.replace_file_code(Some(PageCode{html:format!("<div data-d='{peer}' class='peer'></div>"),css:".peer{background:green}".into(),js:String::new()}.into()));project.pages[0].sizes.push(other);
    let mut session=Session::new(project).unwrap();
    let photo_rect=Rect{x:20.,y:40.,width:180.,height:150.};let shape_rect=Rect{x:70.,y:80.,width:100.,height:70.};
    let path=desegnos_core::document_mask_vector(sources(session.project(),size),shape,shape_rect,900.).unwrap().unwrap();
    session.execute(session.project().revision,Command::StructureDocumentLayers{page_id:page,size_id:size,edit:DocumentStructure::Mask{group_id:group,mask_id:shape,bounds:shape_rect,rects:BTreeMap::from([(photo,photo_rect),(shape,shape_rect)]),path:path.clone()}}).unwrap();
    let masked=sources(session.project(),size).clone();
    assert!(masked.layer_index().unwrap().get(group).unwrap().mask_frame);
    let before=Rect{x:0.,y:0.,width:100.,height:70.};
    session.execute(session.project().revision,Command::PlaceDocumentLayers{page_id:page,size_id:size,placements:vec![DocumentPlacement{id:group,before,after:Rect{width:160.,height:90.,..before}}]}).unwrap();
    let resized=sources(session.project(),size).clone();
    let lens=CascadeLens::from_shared(&resized,900.);
    assert_eq!(lens.get(group,CascadeState::Default,"width").unwrap().resolved_value,"160px");
    assert_eq!(lens.get(photo,CascadeState::Default,"width").unwrap().resolved_value,"180px");
    assert_eq!(desegnos_core::document_vector_path(&resized,group,DocumentVector::Clip).unwrap().unwrap(),path);
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&masked);
    session.redo().unwrap();assert_eq!(sources(session.project(),size),&resized);
    let bundle=session.project().capture_authored_copy(&[(page,size,group)]).unwrap().unwrap();
    let (commands,ids)=session.project().plan_authored_paste(&bundle,page,phone,None,0.).unwrap();
    for command in commands{session.execute(session.project().revision,command).unwrap();}
    let duplicate=ids[0];let copied=sources(session.project(),phone).clone();
    assert!(copied.layer_index().unwrap().get(duplicate).unwrap().mask_frame);
    let copied_source=desegnos_core::mask_source(&copied,duplicate).unwrap();assert_ne!(copied_source,shape);
    let lens=CascadeLens::from_shared(&copied,390.);
    assert_eq!(lens.get(copied_source,CascadeState::Default,"visibility").unwrap().resolved_value,"hidden");
    assert_eq!(desegnos_core::document_vector_path(&copied,duplicate,DocumentVector::Clip).unwrap().unwrap(),path);
    assert_eq!(sources(session.project(),size),&resized);
    session.execute(session.project().revision,Command::RemoveDocumentLayers{page_id:page,size_id:phone,ids:vec![duplicate]}).unwrap();
    let after=sources(session.project(),phone);
    assert!(!after.html.contains("data-d-mask")&&!after.css.contains("data-d-mask-source")&&!after.css.contains(&format!("d-clip-{duplicate}")));
    assert!(after.layer_index().unwrap().get(peer).is_some());
    assert_eq!(sources(session.project(),size),&resized);
    session.undo().unwrap();assert_eq!(sources(session.project(),phone),&copied);
}

#[test]
fn mask_source_composites_entire_svg_and_refuses_unsuppressible_inline_interactions(){
    use desegnos_core::{CascadeLens,CascadeState};
    let [photo,shape,group]=[uid(940),uid(941),uid(942)];
    let source=PageCode{html:format!("<main><div data-d='{photo}' data-d-kind='box' class='photo'></div><svg data-d='{shape}' data-d-kind='path' class='shape' viewBox='0 0 100 70'><path style='visibility:visible;pointer-events:auto' d='M50 0 L100 35 L50 70 L0 35 Z'/></svg></main>"),
        css:"@layer authored{.shape{opacity:.75!important;transition:opacity 5s!important;visibility:visible!important}.shape path{pointer-events:auto!important}}.photo{position:absolute;left:20px;top:40px;width:180px;height:150px;background:blue}.shape{position:absolute;left:70px;top:80px;width:100px;height:70px}".into(),js:String::new()};
    let photo_rect=Rect{x:20.,y:40.,width:180.,height:150.};
    let shape_rect=Rect{x:70.,y:80.,width:100.,height:70.};
    let edit=|source:PageCode| {
        let (project,page,size)=fixture(source);let mut session=Session::new(project).unwrap();
        let path=desegnos_core::document_mask_vector(sources(session.project(),size),shape,shape_rect,900.).unwrap().unwrap();
        let command=Command::StructureDocumentLayers{page_id:page,size_id:size,edit:DocumentStructure::Mask{group_id:group,mask_id:shape,bounds:shape_rect,rects:BTreeMap::from([(photo,photo_rect),(shape,shape_rect)]),path}};
        let result=session.execute(session.project().revision,command);
        (session,page,size,result)
    };
    let (mut session,page,size,result)=edit(source.clone());result.unwrap();
    let masked=sources(session.project(),size).clone();let lens=CascadeLens::from_shared(&masked,900.);
    for (p,v) in [("opacity","0"),("visibility","hidden"),("pointer-events","none"),("transition","none")] {
        assert_eq!(lens.get(shape,CascadeState::Default,p).unwrap().resolved_value,v,"{p}");
    }
    assert!(masked.css.starts_with("@layer desegnos-shape-mask;"));
    assert!(masked.html.contains("visibility:visible;pointer-events:auto"));
    session.execute(session.project().revision,Command::StructureDocumentLayers{page_id:page,size_id:size,edit:DocumentStructure::Ungroup{group_id:group,rects:BTreeMap::from([(photo,photo_rect),(shape,shape_rect)])}}).unwrap();
    let released=sources(session.project(),size);let lens=CascadeLens::from_shared(released,900.);
    assert_eq!(lens.get(shape,CascadeState::Default,"opacity").unwrap().resolved_value,"0.75");
    assert_eq!(lens.get(shape,CascadeState::Default,"transition").unwrap().resolved_value,"opacity 5s");
    assert!(!released.css.contains("desegnos-shape-mask"));
    assert!(released.html.contains("visibility:visible;pointer-events:auto"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&masked);
    for bad in [source.html.replace("pointer-events:auto'","pointer-events:auto!important'"),source.html.replace("class='shape'","class='shape' style='opacity:1!important'"),source.html.replace("class='shape'","class='shape' style='transition:opacity 5s!important'")]{
        let failed=PageCode{html:bad,..source.clone()};
        let (session,_,size,result)=edit(failed.clone());
        assert!(result.is_err(),"unsafe root or descendant important declaration must refuse");
        assert_eq!(&**sources(session.project(),size),&failed);
    }
}

#[test]
fn negative_stack_gap_reconciles_canonical_position_visibility_copy_and_code(){
    use desegnos_core::{CascadeWriter,StackFlow,StackFlowChild,ElementPatch,negative_stack_gap};
    let [parent,a,b,c,peer]=[uid(1701),uid(1702),uid(1703),uid(1704),uid(1705)];
    let original=PageCode{
        html:format!("<main><div data-d='{parent}' class='stack'><div data-d='{a}' class='item'></div><div data-d='{b}' id='bravo' class='item'></div></div><div data-d='{peer}'></div></main>"),
        css:".stack{display:flex;box-sizing:border-box;gap:20px}.item{width:100px;height:80px}#bravo{margin:6px 15px 3px 7px}".into(),js:String::new()
    };
    let (project,page,size)=fixture(original.clone());
    let mut session=Session::new(project).unwrap();
    let flow=StackFlow{
        direction:"row".into(),writing_mode:"horizontal-tb".into(),rtl:false,wrap:"nowrap".into(),unsupported:false,
        children:vec![StackFlowChild{id:a,order:0,margins:std::array::from_fn(|_|"0px".into())},
            StackFlowChild{id:b,order:0,margins:["6px".into(),"15px".into(),"3px".into(),"7px".into()]}],
        excluded:vec![],padding:std::array::from_fn(|_|"0px".into()),box_sizing:"border-box".into(),gap:["20px".into(),"20px".into()]
    };
    let mut start=original.clone();
    CascadeWriter::set_stack_gap(&mut start,parent,900.,-12.,&flow).unwrap();
    let set=|s:&mut Session,code:PageCode|s.execute(s.project().revision,Command::EditBatch{commands:vec![Command::SetLayoutCode{page_id:page,size_id:size,code}],nudge:false});
    set(&mut session,start).unwrap();
    let start=sources(session.project(),size).clone();
    assert_eq!(negative_stack_gap(&start.css,parent),Some(-12.));
    // A pure reorder must not reformat the derived CSS.
    session.execute(session.project().revision,Command::ReorderDocumentLayers{orders:vec![desegnos_core::DocumentSiblingOrder{
        page_id:page,size_id:size,parent:Some(parent),before:vec![a,b],after:vec![b,a],moving:vec![a]
    }]}).unwrap();
    assert_eq!(sources(session.project(),size).css,start.css);
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&start);
    // Canonical fixed/auto changes through Code use the same source-install
    // gate as Position, and can never count a pinned first predecessor.
    let mut fixed=(*start).clone();fixed.css.push_str(&format!("\n[data-d='{a}']{{position:fixed}}"));
    set(&mut session,fixed).unwrap();
    let fixed=sources(session.project(),size).clone();
    let excluded=format!(":not(:is([data-d=\"{a}\"]");
    assert!(fixed.css.contains(&excluded));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&start);
    session.execute(session.project().revision,Command::UpdateElements{page_id:page,patches:vec![ElementPatch{id:a,size_id:Some(size),visible:Some(false),..Default::default()}]}).unwrap();
    let hidden=sources(session.project(),size).clone();
    assert!(hidden.css.contains(&excluded));
    session.execute(session.project().revision,Command::UpdateElements{page_id:page,patches:vec![ElementPatch{id:a,size_id:Some(size),visible:Some(true),..Default::default()}]}).unwrap();
    assert!(!sources(session.project(),size).css.contains(&excluded));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&hidden);
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&start);
    // A new direct child with independent authored margins (the same
    // canonical payload as paste/duplicate) gets its own exact raw term.
    let mut copied=(*start).clone();
    copied.html=copied.html.replace("</div></div><div data-d=", &format!("</div><div data-d='{c}' id='bravo-copy' class='item'></div></div><div data-d="));
    copied.css.push_str("\n#bravo-copy{margin:6px 15px 3px 7px}");
    set(&mut session,copied).unwrap();
    let copied=sources(session.project(),size).clone();
    assert!(copied.css.contains(&format!(":is([data-d=\"{c}\"]")));
    assert_eq!(copied.css.matches("margin-left:calc((7px) + (-12px))").count(),2);
    // An ordinary raw margin edit while overlap is active regenerates the
    // relevant term, leaving the other instance unchanged.
    let mut changed=(*copied).clone();changed.css.push_str("\n#bravo-copy{margin-left:11px}");
    set(&mut session,changed).unwrap();
    let changed=sources(session.project(),size).clone();
    assert!(changed.css.contains("margin-left:calc((11px) + (-12px))"));
    assert_eq!(changed.css.matches("margin-left:calc((7px) + (-12px))").count(),1);
    assert_eq!(negative_stack_gap(&changed.css,parent),Some(-12.));
    // Dormant inherited responsive direction is refused atomically even
    // though the artboard is currently below or above that breakpoint.
    let mut responsive=(*changed).clone();responsive.css.push_str("\n@media(max-width:1200px){body{direction:rtl}}");
    assert!(set(&mut session,responsive).is_err());
    assert_eq!(sources(session.project(),size),&changed);
    // Deleting the parent must remove the whole generated modifier before
    // arbitrary scoped CSS cleanup, not leave an orphan receipt.
    let mut removed=(*changed).clone();removed.html=format!("<main><div data-d='{peer}'></div></main>");
    set(&mut session,removed).unwrap();
    assert!(!sources(session.project(),size).css.contains("desegnos-negative-stack-gap"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&changed);
}

#[test]
fn negative_stack_runtime_proves_literal_hidden_toggle_and_rejects_unchecked_mutation_atomically(){
    use desegnos_core::{CascadeWriter,StackFlow,StackFlowChild};
    let [parent,a,b]=[uid(1710),uid(1711),uid(1712)];
    let initial=PageCode{
        html:format!("<main><div data-d='{parent}' class='stack'><div data-d='{a}' id='alpha' class='item'></div><div data-d='{b}' id='bravo' class='item'></div></div></main>"),
        css:".stack{display:flex;box-sizing:border-box;gap:20px}.item{width:100px;height:80px}#bravo{margin-left:7px}".into(),js:String::new()
    };
    let (project,page,size)=fixture(initial.clone());let mut session=Session::new(project).unwrap();
    let flow=StackFlow{direction:"row".into(),writing_mode:"horizontal-tb".into(),rtl:false,wrap:"nowrap".into(),unsupported:false,
        children:vec![StackFlowChild{id:a,order:0,margins:std::array::from_fn(|_|"0px".into())},StackFlowChild{id:b,order:0,margins:["0px".into(),"0px".into(),"0px".into(),"7px".into()]}],
        excluded:vec![],padding:std::array::from_fn(|_|"0px".into()),box_sizing:"border-box".into(),gap:["20px".into(),"20px".into()]};
    let set=|s:&mut Session,code:PageCode|s.execute(s.project().revision,Command::EditBatch{commands:vec![Command::SetLayoutCode{page_id:page,size_id:size,code}],nudge:false});
    let mut negative=initial.clone();CascadeWriter::set_stack_gap(&mut negative,parent,900.,-12.,&flow).unwrap();
    set(&mut session,negative).unwrap();let negative=sources(session.project(),size).clone();
    let mut safe=(*negative).clone();safe.js="document.addEventListener('keydown', e=>{if(e.key==='x') document.getElementById('alpha').toggleAttribute('hidden');});".into();
    set(&mut session,safe).unwrap();let safe=sources(session.project(),size).clone();
    assert!(safe.css.contains(&format!(":not(:is([data-d=\"{a}\"],[data-desegnos-id=\"{a}\"])[hidden])")));
    assert!(safe.css.contains("margin-left:calc((7px) + (-12px))"));
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&negative);
    session.redo().unwrap();assert_eq!(sources(session.project(),size),&safe);
    for runtime in [
        "document.getElementById('alpha').style.display='none'",
        "document.getElementById('alpha')['classList'].toggle('gone')",
        "document.getElementById('alpha').remove()",
        "const alias=document.getElementById('alpha');alias.toggleAttribute('hidden')",
        "document.body.appendChild(document.createElement('div'))"
    ]{
        let mut rejected=(*safe).clone();rejected.js=runtime.into();let revision=session.project().revision;
        assert!(set(&mut session,rejected).is_err());assert_eq!(session.project().revision,revision);assert_eq!(sources(session.project(),size),&safe);
    }
    let mut override_css=(*safe).clone();override_css.css.push_str("#alpha{display:block!important}");
    assert!(set(&mut session,override_css).is_err());assert_eq!(sources(session.project(),size),&safe);
    let mut dependent_css=(*safe).clone();dependent_css.css.push_str(".stack:has([hidden]){flex-direction:column}");
    assert!(set(&mut session,dependent_css).is_err());assert_eq!(sources(session.project(),size),&safe);
    let mut harmless=(*safe).clone();harmless.js="document.addEventListener('keydown', e=>{console.log(e.key);});".into();
    set(&mut session,harmless).unwrap();assert_eq!(sources(session.project(),size).css,negative.css);
    session.undo().unwrap();assert_eq!(sources(session.project(),size),&safe);
}

#[test]
fn negative_stack_play_visibility_is_ephemeral_and_reconciles_show_and_hide(){
    use desegnos_core::{CascadeWriter,StackFlow,StackFlowChild,SharedPageCode};
    let [parent,a,b,c]=[uid(1720),uid(1721),uid(1722),uid(1723)];
    let mut code=PageCode{
        html:format!("<main><div data-d='{parent}' class='stack'><div data-d='{a}' id='alpha' class='item'></div><div data-d='{b}' id='bravo' class='item'></div><div data-d='{c}' id='charlie' class='item'></div></div></main>"),
        css:".stack{display:flex;box-sizing:border-box;gap:20px}.item{width:100px;height:80px}#charlie{display:none;margin-left:7px}".into(),js:String::new()
    };
    let flow=StackFlow{direction:"row".into(),writing_mode:"horizontal-tb".into(),rtl:false,wrap:"nowrap".into(),unsupported:false,
        children:[a,b].into_iter().map(|id|StackFlowChild{id,order:0,margins:std::array::from_fn(|_|"0px".into())}).collect(),
        excluded:vec![c],padding:std::array::from_fn(|_|"0px".into()),box_sizing:"border-box".into(),gap:["20px".into(),"20px".into()]};
    CascadeWriter::set_stack_gap(&mut code,parent,900.,-12.,&flow).unwrap();
    let (project,page,size)=fixture(code.clone());let layout=project.page(page).unwrap().size(size).unwrap();
    let original=layout.document_source().unwrap().clone();
    let mut transient=SharedPageCode::from(code);transient.css.push_str("#alpha{display:none!important}");transient.js="/* trusted generated runtime */ document.getElementById('charlie').style.display='block';".into();
    let changed=layout.with_play_preview_code(transient,&std::collections::BTreeMap::from([(a,true),(c,false)])).unwrap();
    let output=changed.document_source().unwrap();
    assert!(output.css.contains(&format!(":not(:is([data-d=\"{a}\"]")));
    assert!(!output.css.contains(&format!(":not(:is([data-d=\"{c}\"]")));
    assert!(output.css.contains("margin-left:calc((7px) + (-12px))"));
    assert!(output.js.contains("trusted generated runtime"));
    assert_eq!(layout.document_source().unwrap(),&original);
}

#[test]
fn unlink_components_is_layout_scoped_for_same_hook_plain_shared_and_distinct_instances() {
    use desegnos_core::{DocumentComponentIndex, RequestLayerLock,link_location_in_layout};
    let [root,child,grandchild,second,plain,phone]=[uid(9301),uid(9302),uid(9303),uid(9304),uid(9305),uid(9306)];
    let original=PageCode{
        html:format!(r#"<!doctype html><main><section data-d="{root}" id="card"><div data-d="{child}"><a data-d="{grandchild}" href="/offer">Desktop offer</a></div></section><article data-d="{second}">Other linked</article><aside data-d="{plain}">Keep untouched</aside></main>"#),
        css:"#card{position:absolute;left:20px;top:30px;width:150px;height:100px}#card a{color:#a22c13}article{position:absolute;left:250px;top:60px;width:120px;height:80px}".into(),
        js:"const untouched=1;".into(),
    };
    let (mut project,page,desktop)=fixture(original.clone());
    let phone_original=PageCode{html:original.html.replace("Desktop offer","Phone offer"),css:original.css.replace("#a22c13","#4499dd"),js:original.js.clone()};
    let mut peer=project.pages[0].sizes[0].clone();
    peer.id=phone;peer.label="Phone".into();peer.width=390;peer.x=1400.;
    peer.replace_file_code(Some(phone_original.clone().into()));
    project.pages[0].sizes.push(peer);
    let mut initial=Session::new(project).unwrap();
    let link=|size_id,id,rects|Command::LinkDocumentLayer{page_id:page,size_id,id,rects};
    let group_rects=BTreeMap::from([(root,rect(20.,30.)),(child,rect(24.,35.)),(grandchild,rect(28.,39.))]);
    initial.execute(initial.project().revision,link(desktop,root,group_rects.clone())).unwrap();
    initial.execute(initial.project().revision,link(desktop,second,BTreeMap::from([(second,rect(250.,60.))]))).unwrap();
    let base=initial.project().clone();
    let desktop_linked=sources(&base,desktop).clone();
    let definition=DocumentComponentIndex::for_layout(&base,page,desktop).unwrap().instance(root).unwrap().definition;
    assert_eq!(link_location_in_layout(&base,page,desktop,grandchild).unwrap().instance,root);
    for mode in ["plain","same","different"]{
        let mut candidate=base.clone();
        if mode=="same"{
            candidate.pages[0].size_mut(phone).unwrap().replace_file_code(Some(desktop_linked.clone()));
        }
        let mut session=Session::adopt(candidate).unwrap();
        if mode=="different"{
            session.execute(session.project().revision,link(phone,root,group_rects.clone())).unwrap();
        }
        let peer_before=sources(session.project(),phone).clone();
        let definitions_before=session.project().linked.clone();
        let peer_binding=link_location_in_layout(session.project(),page,phone,grandchild);
        assert_eq!(peer_binding.is_some(),mode!="plain");
        if let Some(binding)=peer_binding{
            assert_eq!(binding.definition==definition,mode=="same");
        }
        let before=session.project().clone();
        // An old id-only request cannot infer Desktop from which layout is linked.
        let error=session.execute(before.revision,Command::UnlinkElements{ids:vec![root]}).unwrap_err();
        assert!(error.to_string().contains("Choose the layout"));
        assert_eq!(session.project(),&before);
        let command=Command::UnlinkLayoutLayers{page_id:page,size_id:desktop,ids:vec![grandchild,child,root,second,plain]};
        // A same-ID locked Phone slot must not block a Desktop detach.
        let lock=std::sync::Arc::new(RequestLayerLock::new(page,phone));
        assert!(!lock.add(session.project(),&[grandchild]).is_empty());
        session.protect_request_layers(&lock);
        session.execute(session.project().revision,command.clone()).unwrap();
        assert_eq!(sources(session.project(),desktop),&original, "detach removes only instance and slot metadata: {mode}");
        assert_eq!(sources(session.project(),phone),&peer_before);
        assert_eq!(session.project().linked,definitions_before);
        assert!(link_location_in_layout(session.project(),page,desktop,grandchild).is_none());
        drop(lock);
        session.undo().unwrap();
        assert_eq!(sources(session.project(),desktop),&desktop_linked);
        assert_eq!(sources(session.project(),phone),&peer_before);
        // A lock on any slot in the actual instance must block unlinking its root.
        let lock=std::sync::Arc::new(RequestLayerLock::new(page,desktop));
        lock.add(session.project(),&[grandchild]);
        session.protect_request_layers(&lock);
        let before=session.project().clone();
        assert!(session.execute(before.revision,command).is_err());
        assert_eq!(session.project(),&before);
        drop(lock);
        session.redo().unwrap();
        assert_eq!(sources(session.project(),desktop),&original);
        assert_eq!(sources(session.project(),phone),&peer_before);
        session.undo().unwrap();
        // The shared definition's Delete route uses the same exact ownership
        // and intentionally detaches all its instances, not same-ID peers
        // belonging to another definition.
        session.execute(session.project().revision,Command::DeleteItems{
            elements:vec![],reference_ids:vec![],pointer_ids:vec![],request_ids:vec![],
            page_ids:vec![],size_ids:vec![],linked_ids:vec![definition],
        }).unwrap();
        assert!(!session.project().linked.contains_key(&definition));
        assert!(link_location_in_layout(session.project(),page,desktop,root).is_none());
        assert!(link_location_in_layout(session.project(),page,desktop,second).is_some());
        if mode=="same"{
            assert!(link_location_in_layout(session.project(),page,phone,root).is_none());
            assert!(link_location_in_layout(session.project(),page,phone,second).is_some());
        }else{
            assert_eq!(sources(session.project(),phone),&peer_before);
        }
        session.undo().unwrap();
        assert_eq!(sources(session.project(),desktop),&desktop_linked);
        assert_eq!(sources(session.project(),phone),&peer_before);
        assert_eq!(session.project().linked,definitions_before);
    }
}

#[test]
fn des331_grouping_moved_and_transformed_layers_preserves_exact_position_paint_order_and_nesting() {
    let [a, b_middle, c, g_outer, g_inner] = [uid(33101), uid(33102), uid(33103), uid(33104), uid(33105)];
    // Layer `a` was moved on canvas (`/* desegnos-position:a */` with `translate: 120px 80px !important`),
    // `b_middle` is an unselected sibling between `a` and `c` inside a flex/@container untagged `<section>`,
    // and `c` has authored `rotate` + `scale` + `%` sizing.
    let original = PageCode {
        html: format!(
            "<main style='container-type:inline-size;position:relative;left:48px;top:36px'>\
             <section class='row' style='display:flex;gap:16px'>\
             <div data-d='{a}' class='card'>Moved card</div>\
             <div data-d='{b_middle}' class='card'>Middle untouched</div>\
             <div data-d='{c}' class='card' style='width:35%;rotate:18deg;scale:-1 1'>Rotated flipped</div>\
             </section></main>"
        ),
        css: format!(
            "@container (min-width: 400px) {{ .row > .card {{ padding: 12px; }} }}\n\
             /* desegnos-position:{a} */\n\
             [data-d=\"{a}\"], [data-desegnos-id=\"{a}\"] {{\n  translate: 120px 80px !important;\n}}\n"
        ),
        js: String::new(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();
    let placeholder = Rect {
        x: 0.,
        y: 0.,
        width: 1.,
        height: 1.,
    };

    // 1. Group non-contiguous `[a, c]` without touching `b_middle` paint order or `a`/`c` geometry/CSS!
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id: g_outer,
                    rects: BTreeMap::from([(a, placeholder), (c, placeholder)]),
                    stack: false,
                },
            },
        )
        .unwrap();
    let grouped = sources(session.project(), size).clone();
    let idx = grouped.layer_index().unwrap();
    assert_eq!(idx.roots(), &[a, b_middle, c, g_outer], "DOM paint order of [a, b_middle, c] must stay intact");
    assert_eq!(idx.logical_members(g_outer), Some(&[a, c][..]));
    assert_eq!(idx.editor_parent(a), Some(g_outer));
    assert_eq!(idx.editor_parent(c), Some(g_outer));
    assert_eq!(idx.editor_parent(b_middle), None);
    let prop = |src: &desegnos_core::SharedPageCode, id: Uuid, key: &str| {
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(src, id, key, 900.)
    };
    // No child geometry (`position`, `left`, `top`) was rewritten, and `translate` was NOT double-applied.
    assert_eq!(prop(&grouped, a, "position"), None);
    assert_eq!(prop(&grouped, a, "left"), None);
    assert_eq!(prop(&grouped, a, "top"), None);
    assert_eq!(prop(&grouped, a, "translate").as_deref(), Some("120px 80px"));
    assert_eq!(prop(&grouped, c, "width").as_deref(), Some("35%"));
    assert_eq!(prop(&grouped, c, "rotate").as_deref(), Some("18deg"));
    assert_eq!(prop(&grouped, c, "scale").as_deref(), Some("-1 1"));
    assert_eq!(prop(&grouped, a, "padding").as_deref(), Some("12px"));
    assert_eq!(prop(&grouped, b_middle, "padding").as_deref(), Some("12px"));
    assert!(desegnos_core::document_hook_declares_no_box(&grouped, g_outer, 900.));

    // 2. Nest `g_outer` and `b_middle` into a parent group `g_inner` (testing nested logical groups),
    //    then reorder siblings and ungroup both levels cleanly back to byte-identical `original`.
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id: g_inner,
                    rects: BTreeMap::from([(b_middle, placeholder), (g_outer, placeholder)]),
                    stack: false,
                },
            },
        )
        .unwrap();
    let nested = sources(session.project(), size).clone();
    let nested_idx = nested.layer_index().unwrap();
    assert_eq!(nested_idx.logical_members(g_inner), Some(&[b_middle, g_outer][..]));
    assert_eq!(nested_idx.editor_parent(g_outer), Some(g_inner));
    assert_eq!(nested_idx.editor_parent(a), Some(g_outer));

    // Reordering `[c, a]` in DOM syncs `g_outer`'s `logical_groups` order too.
    session
        .execute(
            session.project().revision,
            Command::ReorderDocumentLayers {
                orders: vec![desegnos_core::DocumentSiblingOrder {
                    page_id: page,
                    size_id: size,
                    parent: None,
                    before: vec![a, b_middle, c, g_outer, g_inner],
                    after: vec![b_middle, c, a, g_outer, g_inner],
                    moving: vec![a],
                }],
            },
        )
        .unwrap();
    assert_eq!(
        sources(session.project(), size)
            .layer_index()
            .unwrap()
            .logical_members(g_outer),
        Some(&[c, a][..])
    );
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &nested);

    // Ungroup outer wrapper `g_inner`, then `g_outer` -> exact `original` bytes!
    for gid in [g_inner, g_outer] {
        session
            .execute(
                session.project().revision,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: DocumentStructure::Ungroup {
                        group_id: gid,
                        rects: BTreeMap::new(),
                    },
                },
            )
            .unwrap();
    }
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());

    // Undo twice -> back to `nested`; Undo twice more -> back to `original`; Redo -> `grouped`.
    session.undo().unwrap();
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &nested);
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size), &grouped);
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());
    session.redo().unwrap();
    assert_eq!(sources(session.project(), size), &grouped);

    // 3. Deleting all members `[a, c]` cascades removal of the virtual logical group and its metadata.
    session
        .execute(
            session.project().revision,
            Command::RemoveDocumentLayers {
                page_id: page,
                size_id: size,
                ids: vec![a, c],
            },
        )
        .unwrap();
    let after_delete = sources(session.project(), size);
    assert!(after_delete.logical_groups().is_empty());
    assert!(!after_delete.private_layer_metadata().contains_key(&g_outer));
    assert!(!after_delete.html.contains(&g_outer.to_string()));
    assert!(!after_delete.css.contains(&g_outer.to_string()));
    assert_eq!(after_delete.layer_index().unwrap().roots(), &[b_middle]);
}

#[test]
fn des331_ordinary_group_is_pure_metadata_leaving_dom_css_and_div_before_byte_identical() {
    // Exact Codex rejection repro: flex container with `div::before` painting a magenta
    // pseudo-box on every `<div>` child. Grouping non-contiguous A and C must NOT insert
    // any DOM node or CSS rule, so HTML/CSS/JS remain 100% byte-identical and `div::before`
    // can never match a synthetic group hook.
    let [a, b, c, group_id] = [uid(33121), uid(33122), uid(33123), uid(33124)];
    let original = PageCode {
        html: format!(
            "<main>\
             <div data-d='{a}'>A</div>\
             <div data-d='{b}'>B</div>\
             <div data-d='{c}'>C</div>\
             </main>"
        ),
        css: "main { display: flex; gap: 10px; width: 400px; }\n\
              main > div { width: 80px; height: 50px; }\n\
              div::before { content: 'NEW'; display: block; width: 100px; height: 40px; background: magenta; }\n"
            .into(),
        js: "console.log(document.querySelectorAll('main > div').length);\n".into(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();
    let placeholder = Rect { x: 0., y: 0., width: 80., height: 50. };

    // 1. Group non-contiguous A and C -> HTML, CSS, JS are byte-for-byte unchanged!
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id,
                    rects: BTreeMap::from([(a, placeholder), (c, placeholder)]),
                    stack: false,
                },
            },
        )
        .unwrap();
    let grouped = sources(session.project(), size).clone();
    assert_eq!(grouped.html, original.html, "Group must never insert DOM nodes");
    assert_eq!(grouped.css, original.css, "Group must never insert CSS rules");
    assert_eq!(grouped.js, original.js, "Group must never alter JS");
    let idx = grouped.layer_index().unwrap();
    assert!(idx.get(group_id).unwrap().virtual_group);
    assert_eq!(idx.logical_members(group_id), Some(&[a, c][..]));
    assert!(desegnos_core::document_hook_declares_no_box(&grouped, group_id, 400.));

    // 2. Rename, Hide/Show, and Lock/Unlock virtual group without mutating HTML/CSS!
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: group_id,
                    name: Some(Some("Header items".into())),
                    visible: Some(false),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let hidden_locked = sources(session.project(), size).clone();
    assert_eq!(hidden_locked.html, original.html);
    assert_eq!(hidden_locked.css, original.css);
    let hl_idx = hidden_locked.layer_index().unwrap();
    assert_eq!(hl_idx.get(group_id).unwrap().name.as_deref(), Some("Header items"));
    assert!(hl_idx.hides_logical_members(group_id));
    assert!(hl_idx.locked_by_ancestry(a));
    assert!(hl_idx.locked_by_ancestry(c));
    assert!(!hl_idx.locked_by_ancestry(b));

    // Locked virtual group refuses Ungroup atomically with 0 mutation.
    let rev_before = session.project().revision;
    assert!(
        session
            .execute(
                rev_before,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: DocumentStructure::Ungroup {
                        group_id,
                        rects: BTreeMap::new(),
                    },
                },
            )
            .is_err()
    );
    assert_eq!(session.project().revision, rev_before);

    // Unlock and show virtual group, then Duplicate (copy + paste) -> remapped virtual group + members!
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: group_id,
                    visible: Some(true),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let bundle = session
        .project()
        .capture_authored_copy(&[(page, size, group_id)])
        .unwrap()
        .expect("copy virtual group");
    let (cmds, pasted_roots) = session
        .project()
        .plan_authored_paste(&bundle, page, size, None, 0.0)
        .unwrap();
    assert_eq!(pasted_roots.len(), 1);
    let pasted_group = pasted_roots[0];
    assert_ne!(pasted_group, group_id);
    for cmd in cmds {
        session.execute(session.project().revision, cmd).unwrap();
    }
    let after_dup = sources(session.project(), size).clone();
    let dup_idx = after_dup.layer_index().unwrap();
    assert!(dup_idx.get(pasted_group).unwrap().virtual_group);
    assert_eq!(dup_idx.logical_members(pasted_group).unwrap().len(), 2);
    assert_eq!(
        dup_idx.get(pasted_group).unwrap().name.as_deref(),
        Some("Header items")
    );
    // Undo duplicate -> back to exact original HTML/CSS/JS with group_id intact!
    session.undo().unwrap();
    assert_eq!(sources(session.project(), size).html, original.html);
    assert_eq!(sources(session.project(), size).css, original.css);

    // Ungroup -> byte-identical original with empty logical_groups and metadata!
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Ungroup {
                    group_id,
                    rects: BTreeMap::new(),
                },
            },
        )
        .unwrap();
    let ungrouped = sources(session.project(), size);
    assert_eq!(ungrouped.html, original.html);
    assert_eq!(ungrouped.css, original.css);
    assert!(ungrouped.logical_groups().is_empty());
    assert!(ungrouped.private_layer_metadata().is_empty());
}

#[test]
fn des331_stack_clears_stale_editor_translate_and_grouping_refuses_locked_or_slot_with_zero_mutation() {
    let [a, b, comp_root, comp_slot, comp_slot2, group_id] = [
        uid(33111),
        uid(33112),
        uid(33113),
        uid(33114),
        uid(33116),
        uid(33115),
    ];
    let original = PageCode {
        html: format!(
            "<main>\
             <div data-d='{a}'>First</div>\
             <div data-d='{b}'>Second</div>\
             <div data-d='{comp_root}'><span data-d='{comp_slot}'>Slot 1</span><span data-d='{comp_slot2}'>Slot 2</span></div>\
             </main>"
        ),
        css: format!(
            "/* desegnos-position:{a} */\n\
             [data-d=\"{a}\"], [data-desegnos-id=\"{a}\"] {{\n  translate: 90px 45px !important;\n}}\n"
        ),
        js: String::new(),
    };
    let (project, page, size) = fixture(original.clone());
    let mut session = Session::new(project).unwrap();

    // Wrapping `[a, b]` in a Stack (`stack: true`) at visual position `(110, 65)` clears stale `desegnos-position` on `a`.
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id,
                    rects: BTreeMap::from([(a, rect(110., 65.)), (b, rect(110., 130.))]),
                    stack: true,
                },
            },
        )
        .unwrap();
    let stacked = sources(session.project(), size);
    assert!(!stacked.css.contains(&format!("desegnos-position:{a}")));
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(stacked, group_id, "left", 900.)
            .as_deref(),
        Some("110px")
    );
    assert_eq!(
        desegnos_core::resolve_element_css_property_from_shared_code_for_width(stacked, a, "translate", 900.),
        None
    );
    session.undo().unwrap();
    let ungrouped_all = sources(session.project(), size);
    assert_eq!(ungrouped_all.html, original.html);
    assert_eq!(ungrouped_all.css.trim_end(), original.css.trim_end());
    assert!(ungrouped_all.logical_groups().is_empty());

    // Locked layer refusal is atomic with 0 mutation.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: a,
                    size_id: Some(size),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let locked_snapshot = session.project().clone();
    assert!(
        session
            .execute(
                locked_snapshot.revision,
                Command::StructureDocumentLayers {
                    page_id: page,
                    size_id: size,
                    edit: DocumentStructure::Group {
                        group_id,
                        rects: BTreeMap::from([(a, rect(0., 0.)), (b, rect(0., 0.))]),
                        stack: false,
                    },
                },
            )
            .is_err()
    );
    assert_eq!(session.project(), &locked_snapshot);

    // Unlock `a`, link `comp_root`, and verify grouping internal `comp_slot` refuses with 0 mutation.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: a,
                    size_id: Some(size),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::LinkDocumentLayer {
                page_id: page,
                size_id: size,
                id: comp_root,
                rects: BTreeMap::from([
                    (comp_root, rect(20., 20.)),
                    (comp_slot, rect(24., 24.)),
                    (comp_slot2, rect(24., 80.)),
                ]),
            },
        )
        .unwrap();
    let linked_snapshot = session.project().clone();
    let err = session
        .execute(
            linked_snapshot.revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id,
                    rects: BTreeMap::from([(comp_slot, rect(0., 0.)), (comp_slot2, rect(0., 0.))]),
                    stack: false,
                },
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("linked components"), "{err}");
    assert_eq!(session.project(), &linked_snapshot);
}

#[test]
fn code_draft_deletion_reconciles_unlocked_virtual_groups_and_refuses_locked_members() {
    let [a, b, c, g_inner, g_outer] = [
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    ];
    let original = PageCode {
        html: format!(
            "<main>\
             <div data-d='{a}'>Alpha</div>\
             <div data-d='{b}'>Beta</div>\
             <div data-d='{c}'>Gamma</div>\
             </main>"
        ),
        css: String::new(),
        js: String::new(),
    };
    let (mut project, page, desktop) = fixture(original.clone());
    // Add an independent sibling Phone layout sharing the same IDs.
    let mut phone = project.pages[0].sizes[0].clone();
    phone.id = Uuid::new_v4();
    phone.label = "Phone".into();
    phone.width = 390;
    let phone_id = phone.id;
    project.pages[0].sizes.push(phone);
    let mut session = Session::new(project).unwrap();

    // Create nested pure-metadata virtual groups on Desktop: g_inner([a, c]), g_outer([g_inner, b]).
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: g_inner,
                    rects: BTreeMap::from([(a, rect(10., 10.)), (c, rect(10., 80.))]),
                    stack: false,
                },
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: desktop,
                edit: DocumentStructure::Group {
                    group_id: g_outer,
                    rects: BTreeMap::from([(g_inner, rect(10., 10.)), (b, rect(10., 45.))]),
                    stack: false,
                },
            },
        )
        .unwrap();

    // 1. Delete `a` via ApplyCodeDrafts: g_inner reconciles to [c], g_outer stays intact, Phone untouched.
    let before_html = sources(session.project(), desktop).html.clone();
    let without_a = before_html.replace(&format!("<div data-d='{a}'>Alpha</div>"), "");
    session
        .execute(
            session.project().revision,
            Command::ApplyCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id: page,
                    size_id: desktop,
                    html: Some(desegnos_core::CodeDraft {
                        expected: before_html.clone(),
                        text: without_a.clone(),
                    }),
                    css: None,
                    js: None,
                }],
            },
        )
        .unwrap();
    let after_a = sources(session.project(), desktop);
    assert_eq!(after_a.logical_groups().get(&g_inner).map(Vec::as_slice), Some(&[c][..]));
    assert_eq!(after_a.logical_groups().get(&g_outer).map(Vec::as_slice), Some(&[b, g_inner][..]));
    assert_eq!(sources(session.project(), phone_id).html, original.html);
    assert!(sources(session.project(), phone_id).logical_groups().is_empty());

    // 2. Delete `c` via PublishCodeDrafts: g_inner becomes empty and is pruned (along with its metadata),
    // and g_outer reconciles to [b].
    let without_a_c = without_a.replace(&format!("<div data-d='{c}'>Gamma</div>"), "");
    session
        .execute(
            session.project().revision,
            Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id: page,
                    size_id: desktop,
                    html: Some(desegnos_core::CodeDraft {
                        expected: without_a.clone(),
                        text: without_a_c.clone(),
                    }),
                    css: None,
                    js: None,
                }],
            },
        )
        .unwrap();
    let after_c = sources(session.project(), desktop);
    assert!(!after_c.logical_groups().contains_key(&g_inner));
    assert!(!after_c.private_layer_metadata().contains_key(&g_inner));
    assert_eq!(after_c.logical_groups().get(&g_outer).map(Vec::as_slice), Some(&[b][..]));

    // 3. Single-step Undo restores `c` and `g_inner`; second Undo restores `a` and `g_inner([a, c])`.
    session.undo().unwrap();
    assert_eq!(
        sources(session.project(), desktop).logical_groups().get(&g_inner).map(Vec::as_slice),
        Some(&[c][..])
    );
    session.undo().unwrap();
    assert_eq!(
        sources(session.project(), desktop).logical_groups().get(&g_inner).map(Vec::as_slice),
        Some(&[a, c][..])
    );

    // 4. Locking g_inner refuses deleting `a` via ApplyCodeDrafts atomically with 0 mutation.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g_inner,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let locked_snapshot = session.project().clone();
    let err = session
        .execute(
            locked_snapshot.revision,
            Command::ApplyCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id: page,
                    size_id: desktop,
                    html: Some(desegnos_core::CodeDraft {
                        expected: before_html,
                        text: without_a,
                    }),
                    css: None,
                    js: None,
                }],
            },
        )
        .unwrap_err();
    assert!(err.to_string().contains("Unlock"), "{err}");
    assert_eq!(session.project(), &locked_snapshot);

    // 5. Nested physical descendant `e` inside surviving grouped `<article>` `a` under locked `g_outer`:
    //    ApplyCodeDrafts, PublishCodeDrafts, and SetLayoutCode must ALL refuse deleting `e` atomically,
    //    while unlocking allows deleting `e` cleanly with exact 1-step Undo/Redo!
    let e = Uuid::new_v4();
    let nested_html = format!(
        "<main>\
         <article data-d='{a}'><span data-d='{e}'>Nested</span></article>\
         <div data-d='{b}'>Beta</div>\
         <div data-d='{c}'>Gamma</div>\
         </main>"
    );
    let nested_without_e = nested_html.replace(&format!("<span data-d='{e}'>Nested</span>"), "");
    // Unlock g_inner first to replace article markup with nested child `e`, then lock g_outer.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g_inner,
                    size_id: Some(desktop),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::SetLayoutCode {
                page_id: page,
                size_id: desktop,
                code: PageCode {
                    html: nested_html.clone(),
                    css: String::new(),
                    js: String::new(),
                },
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g_outer,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let outer_locked = session.project().clone();
    assert!(
        sources(&outer_locked, desktop)
            .layer_index()
            .unwrap()
            .locked_by_ancestry(e)
    );
    for cmd in [
        Command::ApplyCodeDrafts {
            layouts: vec![desegnos_core::LayoutCodeDraft {
                page_id: page,
                size_id: desktop,
                html: Some(desegnos_core::CodeDraft {
                    expected: nested_html.clone(),
                    text: nested_without_e.clone(),
                }),
                css: None,
                js: None,
            }],
        },
        Command::PublishCodeDrafts {
            layouts: vec![desegnos_core::LayoutCodeDraft {
                page_id: page,
                size_id: desktop,
                html: Some(desegnos_core::CodeDraft {
                    expected: nested_html.clone(),
                    text: nested_without_e.clone(),
                }),
                css: None,
                js: None,
            }],
        },
        Command::SetLayoutCode {
            page_id: page,
            size_id: desktop,
            code: PageCode {
                html: nested_without_e.clone(),
                css: String::new(),
                js: String::new(),
            },
        },
    ] {
        let err = session.execute(outer_locked.revision, cmd).unwrap_err();
        assert!(err.to_string().contains("Unlock"), "{err}");
        assert_eq!(session.project(), &outer_locked);
    }
    // Unlocking g_outer allows deleting nested descendant `e` while keeping groups intact.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g_outer,
                    size_id: Some(desktop),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::ApplyCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id: page,
                    size_id: desktop,
                    html: Some(desegnos_core::CodeDraft {
                        expected: nested_html,
                        text: nested_without_e,
                    }),
                    css: None,
                    js: None,
                }],
            },
        )
        .unwrap();
    assert!(!sources(session.project(), desktop).html.contains(&e.to_string()));
    assert_eq!(
        sources(session.project(), desktop).logical_groups().get(&g_inner).map(Vec::as_slice),
        Some(&[a, c][..])
    );
    session.undo().unwrap();
    assert!(sources(session.project(), desktop).html.contains(&e.to_string()));
}

#[test]
fn des324_per_element_aspect_ratio_lock_persists_per_layout_without_mutating_source() {
    let [a, b] = [Uuid::new_v4(), Uuid::new_v4()];
    let original = PageCode {
        html: format!("<main><div data-d='{a}'>Alpha</div><div data-d='{b}'>Beta</div></main>"),
        css: format!("[data-d='{a}']{{width:200px;height:100px}}"),
        js: String::new(),
    };
    let (mut project, page, desktop) = fixture(original.clone());
    let mut phone = project.pages[0].sizes[0].clone();
    phone.id = Uuid::new_v4();
    phone.label = "Phone".into();
    phone.width = 390;
    let phone_id = phone.id;
    project.pages[0].sizes.push(phone);
    let mut session = Session::new(project).unwrap();

    // 1. Enable aspect_ratio_locked on `a` (Desktop): HTML/CSS/JS stay byte-identical; `b` and Phone stay unlocked.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: a,
                    size_id: Some(desktop),
                    aspect_ratio_locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let desk_src = sources(session.project(), desktop);
    assert_eq!(desk_src.html, original.html);
    assert_eq!(desk_src.css, original.css);
    assert_eq!(desk_src.js, original.js);
    assert!(desk_src.layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);
    assert!(!desk_src.layer_index().unwrap().get(b).unwrap().aspect_ratio_locked);
    assert!(!sources(session.project(), phone_id).layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);

    // 2. Save/Reopen JSON round-trip preserves aspect_ratio_locked per element and layout.
    let saved = serde_json::to_string(session.project()).unwrap();
    let reopened: Project = serde_json::from_str(&saved).unwrap();
    reopened.validate().unwrap();
    assert!(sources(&reopened, desktop).layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);
    assert!(!sources(&reopened, desktop).layer_index().unwrap().get(b).unwrap().aspect_ratio_locked);
    assert!(!sources(&reopened, phone_id).layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);

    // 3. 1-step Undo/Redo restores and re-applies lock; turning it off removes empty metadata cleanly.
    session.undo().unwrap();
    assert!(!sources(session.project(), desktop).layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);
    assert!(sources(session.project(), desktop).private_layer_metadata().is_empty());
    session.redo().unwrap();
    assert!(sources(session.project(), desktop).layer_index().unwrap().get(a).unwrap().aspect_ratio_locked);

    // 4. Locking the layer refuses toggling aspect_ratio_locked atomically with 0 mutation.
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: a,
                    size_id: Some(desktop),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let locked_snap = session.project().clone();
    assert!(
        session
            .execute(
                locked_snap.revision,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![desegnos_core::ElementPatch {
                        id: a,
                        size_id: Some(desktop),
                        aspect_ratio_locked: Some(false),
                        ..Default::default()
                    }],
                },
            )
            .is_err()
    );
    assert_eq!(session.project(), &locked_snap);
}

#[test]
fn shift_left_patch_layout_css_and_request_lock_enforce_selector_suffix_locks_and_project_border_line_style() {
    use desegnos_core::{
        BoxBorderLineStyle, RequestLayerLock, StrokeStyle, editor_layout_elements,
    };
    use std::sync::Arc;

    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let c = Uuid::new_v4();
    let d = Uuid::new_v4();
    let g = Uuid::new_v4();

    let base_code = PageCode {
        html: format!(
            "<!doctype html><html><body>\
             <div data-d=\"{a}\"><button>CTA</button></div>\
             <div data-d=\"{b}\">Mixed</div>\
             <div data-d=\"{c}\">Double</div>\
             <div data-d=\"{d}\">Aligned</div>\
             </body></html>"
        ),
        css: format!(
            "[data-d=\"{a}\"] > :is(button, a, input, select, textarea):only-child {{ border: 4px dashed #336699; }}\n\
             [data-d=\"{b}\"] {{ border-top: 4px solid #111111; border-bottom: 4px dashed #222222; }}\n\
             [data-d=\"{c}\"] {{ border: 6px double #445566; }}\n\
             [data-d=\"{d}\"] {{ border: 12px dotted #264d83; }}\n"
        ),
        js: String::new(),
    };
    let aligned_code = desegnos_core::set_document_stroke(
        &base_code,
        d,
        900.0,
        Rect { x: 0.0, y: 0.0, width: 100.0, height: 50.0 },
        desegnos_core::DocumentStrokeEdit::Align("outside"),
    )
    .unwrap();
    let (site, page, size) = fixture(aligned_code);
    let mut session = Session::new(site).unwrap();

    // 1. Canonical `editor_layout_elements` projects 4-side `border_line_style` directly in core.
    let projected = editor_layout_elements(
        session.project(),
        session.project().page(page).unwrap(),
        size,
    );
    let find_meta = |id: Uuid| {
        projected
            .iter()
            .find(|el| el.id == id)
            .unwrap()
            .meta
            .border_line_style
            .clone()
    };
    assert_eq!(find_meta(a), Some(BoxBorderLineStyle::Uniform(StrokeStyle::Dashed)));
    assert_eq!(find_meta(b), Some(BoxBorderLineStyle::Mixed));
    assert_eq!(find_meta(c), Some(BoxBorderLineStyle::Authored("double".into())));
    assert_eq!(find_meta(d), Some(BoxBorderLineStyle::Uniform(StrokeStyle::Dotted)));

    // 2. Group `a` and `b` into a virtual group `g` and lock `g` -> `locked_by_ancestry(a) == true`.
    let placeholder = Rect { x: 0.0, y: 0.0, width: 100.0, height: 50.0 };
    session
        .execute(
            session.project().revision,
            Command::StructureDocumentLayers {
                page_id: page,
                size_id: size,
                edit: DocumentStructure::Group {
                    group_id: g,
                    rects: BTreeMap::from([(a, placeholder), (b, placeholder)]),
                    stack: false,
                },
            },
        )
        .unwrap();
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g,
                    size_id: Some(size),
                    locked: Some(true),
                    ..Default::default()
                }],
            },
        )
        .unwrap();

    let locked_snap = session.project().clone();
    let locked_pos = session.history().position;
    let selector_variants = [
        a.to_string(),
        format!("{a}:hover"),
        format!("{a}[data-d]"),
        format!("desegnos:{a}:active"),
        format!("{a} > :is(button, a, input, select, textarea):only-child:focus-visible"),
    ];
    for sel in &selector_variants {
        let mut decls = BTreeMap::new();
        decls.insert("opacity".into(), Some("0.5".into()));
        assert!(
            session
                .execute(
                    locked_snap.revision,
                    Command::PatchLayoutCss {
                        page_id: page,
                        size_id: size,
                        selector_id: sel.clone(),
                        breakpoint_max_width: None,
                        declarations: decls,
                    },
                )
                .is_err(),
            "PatchLayoutCss must refuse locked_by_ancestry selector {sel}"
        );
        assert_eq!(session.project(), &locked_snap);
        assert_eq!(session.history().position, locked_pos);
    }

    // Unlock `g`, then protect `a` with `RequestLayerLock` -> every selector suffix variant is refused!
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![desegnos_core::ElementPatch {
                    id: g,
                    size_id: Some(size),
                    locked: Some(false),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let req_lock = Arc::new(RequestLayerLock::new(page, size));
    req_lock.add(session.project(), &[a]);
    session.protect_request_layers(&req_lock);
    let req_snap = session.project().clone();
    let req_pos = session.history().position;
    for sel in &selector_variants {
        let mut decls = BTreeMap::new();
        decls.insert("opacity".into(), Some("0.5".into()));
        assert!(
            session
                .execute(
                    req_snap.revision,
                    Command::PatchLayoutCss {
                        page_id: page,
                        size_id: size,
                        selector_id: sel.clone(),
                        breakpoint_max_width: None,
                        declarations: decls,
                    },
                )
                .is_err(),
            "RequestLayerLock must refuse AI-locked selector {sel}"
        );
        assert_eq!(session.project(), &req_snap);
        assert_eq!(session.history().position, req_pos);
    }
    // Unlocked sibling `c` remains editable while `a` is protected by RequestLayerLock!
    let mut c_decls = BTreeMap::new();
    c_decls.insert("opacity".into(), Some("0.8".into()));
    session
        .execute(
            session.project().revision,
            Command::PatchLayoutCss {
                page_id: page,
                size_id: size,
                selector_id: format!("{c}:hover"),
                breakpoint_max_width: None,
                declarations: c_decls,
            },
        )
        .unwrap();
    session.clear_request_layer_protection();
}
