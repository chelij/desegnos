use desegnos_core::{
    Appearance, CanvasTemplate, Command, ElementKind, ElementPatch, OutputType, PageCode, Project,
    Rect, Session, empty_element, index_page_code,
};
use uuid::Uuid;

fn fixture() -> (Project, Uuid, [Uuid; 3], [Uuid; 3]) {
    let mut project = Project::untitled(
        "Independent layouts".into(),
        Appearance::Light,
        CanvasTemplate::Website,
    )
    .unwrap();
    let page = project.home_page_id;
    let sizes = std::array::from_fn(|i| project.pages[0].sizes[i].id);
    let ids = std::array::from_fn(|i| {
        let layout = &mut project.pages[0].sizes[i];
        let mut root = empty_element(
            ElementKind::Box,
            Rect {
                x: 20.0 + 7.0 * i as f64,
                y: 7.0,
                width: 90.0,
                height: 35.0,
            },
        );
        let child = empty_element(
            ElementKind::Text,
            Rect {
                x: 7.0,
                y: 9.0,
                width: 29.0,
                height: 13.0,
            },
        );
        root.children.push(child);
        let id = root.id;
        layout.legacy_elements_mut().push(root);
        layout.replace_file_code(Some((PageCode {
            html: format!(r#"<section data-d="{id}">Layout {i}</section>"#),
            css: format!(r#"[data-d="{id}"] {{ color: red; }}"#),
            js: format!(r#"document.querySelector('[data-d="{id}"]');"#),
        }).into()));
        id
    });
    (project, page, sizes, ids)
}

fn bytes<T: serde::Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn explicit_adaptation_copies_only_the_destination_and_is_atomic_to_undo() {
    let (before, page, [desktop, tablet, mobile], [desktop_id, _, mobile_id]) = fixture();
    let mut session = Session::adopt(before.clone()).unwrap();
    let expected_height = before.page(page).unwrap().size(mobile).unwrap().height;
    session
        .execute(
            before.revision,
            Command::AdaptLayout {
                page_id: page,
                source_size_id: desktop,
                size_id: mobile,
            },
        )
        .unwrap();
    assert_eq!(session.history().position, 1);
    let next = session.project().clone();
    let before_page = before.page(page).unwrap();
    let next_page = next.page(page).unwrap();
    for unchanged in [desktop, tablet] {
        assert!(
            before_page
                .size(unchanged)
                .unwrap()
                .elements()
                .ptr_eq(&next_page.size(unchanged).unwrap().elements())
        );
        assert_eq!(
            bytes(before_page.size(unchanged).unwrap()),
            bytes(next_page.size(unchanged).unwrap())
        );
    }
    let destination = next_page.size(mobile).unwrap();
    assert_eq!(destination.height, expected_height);
    assert_eq!(destination.width, before_page.size(mobile).unwrap().width);
    assert_eq!(
        destination.elements()[0].rect,
        before_page.size(desktop).unwrap().elements()[0].rect
    );
    let copied_id = destination.elements()[0].id;
    let copied_child = destination.elements()[0].children[0].id;
    assert_ne!(copied_id, desktop_id);
    assert_ne!(copied_id, mobile_id);
    assert!(before.element(copied_child).is_none());
    assert!(next.element(mobile_id).is_none());
    let code = destination.code().unwrap();
    assert!(
        index_page_code(code, OutputType::Webpage)
            .get(&copied_id.to_string())
            .is_some()
    );
    assert!(code.css.contains(&copied_id.to_string()));
    assert!(code.js.contains(&copied_id.to_string()));
    assert!(!code.html.contains(&desktop_id.to_string()));
    assert!(session.undo_with_geometry_delta().unwrap().is_none());
    let mut expected = before;
    expected.revision = session.project().revision;
    assert_eq!(bytes(session.project()), bytes(&expected));
    assert!(session.redo_with_geometry_delta().unwrap().is_none());
    expected = next;
    expected.revision = session.project().revision;
    assert_eq!(bytes(session.project()), bytes(&expected));
}

#[test]
fn desktop_edits_do_not_resize_repack_or_restyle_other_layouts() {
    let (before, page, [desktop, tablet, mobile], [desktop_id, _, _]) = fixture();
    let mut session = Session::adopt(before.clone()).unwrap();
    let original = before.element(desktop_id).unwrap().1;
    for (height, x) in [(4800, 930.0), (640, -0.0), (1080, 2.0)] {
        session
            .execute(
                session.project().revision,
                Command::UpdatePageSize {
                    page_id: page,
                    size_id: desktop,
                    label: None,
                    width: None,
                    height: Some(height),
                    kind: None,
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        session
            .execute(
                session.project().revision,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![ElementPatch {
                        id: desktop_id,
                        size_id: Some(desktop),
                        rect: Some(Rect { x, ..original.rect }),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let active = session.project().page(page).unwrap();
        assert_eq!(active.size(desktop).unwrap().height, height);
        assert_eq!(
            active.size(desktop).unwrap().elements()[0].rect.x.to_bits(),
            x.to_bits()
        );
        for sibling in [tablet, mobile] {
            let old = before.page(page).unwrap().size(sibling).unwrap();
            let new = active.size(sibling).unwrap();
            assert!(old.elements().ptr_eq(&new.elements()));
            assert_eq!(bytes(old), bytes(new));
        }
    }
}

#[test]
fn adapting_document_artwork_keeps_destination_scaffolding_and_other_layouts_unchanged() {
    let mut original = Project::untitled("Copy document geometry".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
    let page = original.home_page_id;
    let [desktop, tablet, phone] = std::array::from_fn(|i| original.pages[0].sizes[i].id);
    let box_layer = empty_element(ElementKind::Box, Rect { x: 9., y: 13., width: 100., height: 50. });
    original.pages[0].sizes[0].legacy_elements_mut().push(box_layer);
    original.pages[0].sizes[2].height = 610;
    original.pages[0].sizes[2].kind = desegnos_core::BoundaryKind::Screen;
    let mut original = desegnos_core::prepare_document_projects(&original).unwrap();
    let author = "/* archive exact byte spelling */\r\n@media (max-width:430px) { .art { border:1px solid red; } }";
    original.pages[0].sizes[0].code_mut().unwrap().css.push_str(author);
    let before = original.page(page).unwrap();
    let destination = before.size(phone).unwrap().clone();
    let mut session = Session::adopt(original.clone()).unwrap();
    session.execute(original.revision, Command::AdaptLayout {
        page_id: page, source_size_id: desktop, size_id: phone,
    }).unwrap();
    let after = session.project().page(page).unwrap();
    let copied = after.size(phone).unwrap();
    assert_eq!(copied.width, destination.width);
    assert_eq!(copied.height, destination.height);
    assert_eq!(copied.kind, destination.kind);
    let css = &copied.document_source().unwrap().css;
    assert!(css.contains(&format!("--desegnos-unit:calc(100cqw / {});", destination.width)));
    assert!(css.contains(&format!("max-width:{}px;", destination.width)));
    assert!(css.contains("height:calc(610 * var(--desegnos-unit));"));
    assert!(css.contains("overflow:auto;"));
    assert!(css.ends_with(author));
    assert_eq!(after.size(desktop), before.size(desktop));
    assert_eq!(after.size(tablet), before.size(tablet));
    session.undo().unwrap();
    assert_eq!(session.project().page(page).unwrap().size(phone), Some(&destination));
    let duplicate_id = Uuid::new_v4();
    session.execute(session.project().revision, Command::DuplicatePageSize {
        page_id: page, source_size_id: desktop,
        size: desegnos_core::StoredPageSize {
            id: duplicate_id, label: "Phone copy".into(), x: 5000.0,
            elements: Default::default(), code: None, ..destination.clone().into()
        }.into(),
        moves: vec![], reference: vec![],
    }).unwrap();
    let p = session.project().page(page).unwrap();
    let duplicate = p.size(duplicate_id).unwrap().document_source().unwrap();
    assert!(duplicate.css.contains("height:calc(610 * var(--desegnos-unit));"));
    assert!(duplicate.css.contains(&format!("--desegnos-unit:calc(100cqw / {});", destination.width)));
    let source_index = before.size(desktop).unwrap().document_source().unwrap().layer_index().unwrap();
    let copy_index = duplicate.layer_index().unwrap();
    assert_eq!(source_index.roots().len(), 1);
    assert_eq!(copy_index.roots().len(), 1);
    assert_ne!(source_index.roots()[0], copy_index.roots()[0]);
    assert_eq!(p.size(phone), Some(&destination));
    session.undo().unwrap();
    assert!(session.project().page(page).unwrap().size(duplicate_id).is_none());
}
