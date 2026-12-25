use desegnos_core::{
    Appearance, DocumentPlacement, DocumentVector, PageCode, PathNode, Project, Rect, Session,
    SharedPageCode, VectorPath, Viewport, document_vector_path, set_document_clip,
};
use dom_query::Document;
use uuid::Uuid;

fn fixture(code: PageCode) -> (Project, Uuid, Uuid) {
    let mut project = Project::new(
        "Document drag copy".into(),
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

fn code(project: &Project, size: Uuid) -> &SharedPageCode {
    project.pages[0]
        .size(size)
        .unwrap()
        .document_source()
        .unwrap()
}

fn placement(id: Uuid, x: f64, y: f64) -> Vec<DocumentPlacement> {
    let before = Rect {
        x: 0.,
        y: 0.,
        width: 95.,
        height: 50.,
    };
    vec![DocumentPlacement {
        id,
        before,
        after: Rect { x, y, ..before },
    }]
}

#[test]
fn drag_copy_uses_the_same_document_ids_in_preview_and_commit_and_undos_once() {
    let [wrapper, card] = [Uuid::new_v4(), Uuid::new_v4()];
    let path = VectorPath {
        nodes: vec![
            PathNode::corner(0., 0.),
            PathNode::corner(1., 0.),
            PathNode::corner(0., 1.),
        ],
        closed: true,
    };
    let authored = PageCode {
        html: format!(r#"<main data-d="{wrapper}"><button id="learn" class="card" data-d="{card}">Learn</button></main>"#),
        css: "main{position:relative;transform:rotate(15deg)}.card{position:absolute;left:25px;top:30px;width:95px;height:50px}#learn{color:green}".into(),
        js: r##"document.querySelector("#learn").addEventListener("click", () => console.log("clicked"));"##.into(),
    };
    let (project, page, size) = fixture(set_document_clip(&authored, card, Some(&path)).unwrap());
    let plan = project
        .prepare_document_drag_copy(page, size, Some(wrapper), &[card])
        .unwrap();
    let duplicate = plan.roots()[0];
    assert_ne!(duplicate, card);
    assert!(plan.contains_copy(duplicate));
    assert!(!plan.contains_copy(card));
    assert!(
        plan.command(&project, placement(duplicate, 0., 0.))
            .unwrap()
            .is_none()
    );

    let a = project
        .apply(
            project.revision,
            plan.command(&project, placement(duplicate, 21., -9.))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let b = project
        .apply(
            project.revision,
            plan.command(&project, placement(duplicate, 58., -11.25))
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let [source_a, source_b] = [code(&a, size), code(&b, size)];
    assert_eq!(source_a.html, source_b.html);
    assert_eq!(source_a.js, source_b.js);
    assert!(source_a.css.contains("21px -9px"));
    assert!(source_b.css.contains("58px -11.25px"));
    let document = Document::from(source_b.html.as_str());
    let clone_id = document
        .select(&format!(r#"[data-d="{duplicate}"]"#))
        .attr("id")
        .unwrap()
        .to_string();
    assert_ne!(clone_id, "learn");
    assert!(source_b.js.contains(&authored.js));
    assert!(source_b.js.contains(&format!("#{clone_id}")));
    for id in [card, duplicate] {
        assert_eq!(
            document_vector_path(source_b, id, DocumentVector::Clip).unwrap(),
            Some(path.clone())
        );
    }
    let mut session = Session::new(project.clone()).unwrap();
    let final_command = plan
        .command(session.project(), placement(duplicate, 58., -11.25))
        .unwrap()
        .unwrap();
    session
        .execute(project.revision, final_command.clone())
        .unwrap();
    assert_eq!(code(session.project(), size), source_b);
    assert!(
        plan.command(session.project(), placement(duplicate, 61., 0.))
            .is_err()
    );
    let mut changed = project.clone();
    changed.pages[0]
        .size_mut(size)
        .unwrap()
        .code_mut()
        .unwrap()
        .js
        .push_str("\n/* an intervening edit */");
    assert!(
        changed
            .apply(changed.revision, final_command.clone())
            .is_err()
    );
    let newer = project
        .apply(
            project.revision,
            desegnos_core::Command::RenameProject {
                name: "Unrelated edit while dragging".into(),
            },
        )
        .unwrap();
    assert_eq!(code(&newer, size), code(&project, size));
    assert!(newer.apply(newer.revision, final_command).is_err());
    session.undo().unwrap();
    assert_eq!(code(session.project(), size), code(&project, size));
}

#[test]
fn drag_copy_refuses_to_lie_about_in_flow_and_structurally_restyled_artwork() {
    let [parent, a, b] = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    for (nested, style) in [
        (false, ".card{position:relative;left:10px;top:10px}"),
        (
            false,
            ".card{position:absolute;left:10px;top:10px}.card:last-child{font-weight:700}",
        ),
        (true, ".card{position:absolute;left:10px;top:10px}"),
    ] {
        let children = format!(
            r#"<button class="card" data-d="{a}">One</button><button class="card" data-d="{b}">Two</button>"#
        );
        let inner = if nested {
            format!("<section>{children}</section>")
        } else {
            children
        };
        let (project, page, size) = fixture(PageCode {
            html: format!(r#"<main data-d="{parent}">{inner}</main>"#),
            css: style.into(),
            js: String::new(),
        });
        let expected = code(&project, size).clone();
        assert!(
            project
                .prepare_document_drag_copy(page, size, Some(parent), &[a])
                .is_err(),
            "{nested}: {style}",
        );
        assert_eq!(code(&project, size), &expected);
    }
}

#[test]
fn drag_copy_refuses_to_change_the_copied_layers_appearance() {
    let [parent, original, peer, nested] = [
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    ];
    for scoped in [".item:first-child", ".item:first-child span"] {
        let (project, page, size) = fixture(PageCode {
            html: format!(
                r#"<main data-d="{parent}"><article class="item" data-d="{original}"><span data-d="{nested}">Keep this paint</span></article><article class="item" data-d="{peer}"></article></main>"#
            ),
            css: format!(".item{{position:absolute;left:10px;top:10px}}{scoped}{{opacity:.3}}"),
            js: String::new(),
        });
        assert!(
            project
                .prepare_document_drag_copy(page, size, Some(parent), &[original])
                .is_err(),
            "{scoped} keeps styling the original but cannot apply to the copy",
        );
    }
}

#[test]
fn drag_copy_preserves_root_siblings_and_moves_all_of_the_copies() {
    let [a, b] = [Uuid::new_v4(), Uuid::new_v4()];
    let (project, page, size) = fixture(PageCode {
        html: format!(
            r#"<!doctype html><html><body><div data-d="{a}" style="position:absolute;left:10px;top:20px"></div><div data-d="{b}" style="position:absolute;right:20px;bottom:10px"></div></body></html>"#
        ),
        css: String::new(),
        js: String::new(),
    });
    let plan = project
        .prepare_document_drag_copy(page, size, None, &[a, b])
        .unwrap();
    let [copy_a, copy_b] = [plan.roots()[0], plan.roots()[1]];
    let placements = placement(copy_a, 28., 16.)
        .into_iter()
        .chain(placement(copy_b, 28., 16.))
        .collect();
    let command = plan.command(&project, placements).unwrap().unwrap();
    let changed = project.apply(project.revision, command).unwrap();
    let after = code(&changed, size);
    let index = after.layer_index().unwrap();
    assert_eq!(index.document_order(), &[a, copy_a, b, copy_b]);
    assert_eq!(after.css.matches("28px 16px").count(), 2);
    assert_eq!(after.html.matches("left:10px;top:20px").count(), 2);
    assert_eq!(after.html.matches("right:20px;bottom:10px").count(), 2);
}

#[test]
fn drag_copy_refuses_to_operate_on_a_group_with_locked_children() {
    let [group, child] = [Uuid::new_v4(), Uuid::new_v4()];
    let (project, page, size) = fixture(PageCode {
        html: format!(
            r#"<main><div data-d="{group}"><span data-d="{child}" data-d-locked="true">Keep here</span></div></main>"#
        ),
        css: "main>div{position:absolute;left:10px;top:10px}".into(),
        js: String::new(),
    });
    assert!(
        project
            .prepare_document_drag_copy(page, size, None, &[group])
            .is_err()
    );
}
