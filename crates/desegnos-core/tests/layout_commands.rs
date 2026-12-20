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
        layout.elements.push(root);
        layout.code = Some((PageCode {
            html: format!(r#"<section data-d="{id}">Layout {i}</section>"#),
            css: format!(r#"[data-d="{id}"] {{ color: red; }}"#),
            js: format!(r#"document.querySelector('[data-d="{id}"]');"#),
        }).into());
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
                .elements
                .ptr_eq(&next_page.size(unchanged).unwrap().elements)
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
        destination.elements[0].rect,
        before_page.size(desktop).unwrap().elements[0].rect
    );
    let copied_id = destination.elements[0].id;
    let copied_child = destination.elements[0].children[0].id;
    assert_ne!(copied_id, desktop_id);
    assert_ne!(copied_id, mobile_id);
    assert!(before.element(copied_child).is_none());
    assert!(next.element(mobile_id).is_none());
    let code = destination.code.as_ref().unwrap();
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
            active.size(desktop).unwrap().elements[0].rect.x.to_bits(),
            x.to_bits()
        );
        for sibling in [tablet, mobile] {
            let old = before.page(page).unwrap().size(sibling).unwrap();
            let new = active.size(sibling).unwrap();
            assert!(old.elements.ptr_eq(&new.elements));
            assert_eq!(bytes(old), bytes(new));
        }
    }
}
