use desegnos_core::{
    Appearance, CanvasTemplate, Command, ElementKind, Project, Rect, Session, empty_element,
};
use std::collections::BTreeMap;
use uuid::Uuid;

const PICTURE: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[test]
fn mixed_canvas_paste_validates_every_item_before_applying_and_undoes_together() {
    use desegnos_core::{PendingRequest, ReferenceItem, ReferenceKind, RequestTarget};
    let project = Project::untitled(
        "Mixed paste".into(),
        Appearance::Light,
        CanvasTemplate::Website,
    )
    .unwrap();
    let page = project.pages[0].id;
    let size = project.pages[0].sizes[0].id;
    let element = empty_element(
        ElementKind::Box,
        Rect {
            x: 20.,
            y: 30.,
            width: 100.,
            height: 80.,
        },
    );
    let reference = ReferenceItem {
        id: Uuid::new_v4(),
        rect: element.rect,
        kind: ReferenceKind::Note {
            text: "Context".into(),
        },
    };
    let request = PendingRequest {
        id: Uuid::new_v4(),
        text: "Use this context".into(),
        attachments: vec![],
        targets: vec![
            RequestTarget::Element {
                page,
                size: Some(size),
                id: element.id,
            },
            RequestTarget::Reference { id: reference.id },
        ],
        area: None,
        requested_at: "2026-11-11T00:00:00Z".into(),
        boundary_retry_order: vec![],
    };
    let command = Command::PasteCanvas {
        insertions: vec![desegnos_core::CanvasInsertion {
            page_id: page,
            parent_id: None,
            index: 0,
            size_id: Some(size),
            elements: vec![element],
        }],
        reference: vec![reference],
        requests: vec![request],
        pictures: BTreeMap::new(),
    };
    let mut session = Session::new(project.clone()).unwrap();
    session.execute(project.revision, command.clone()).unwrap();
    assert_eq!(session.project().reference.len(), 1);
    assert_eq!(session.project().requests.len(), 1);
    assert_eq!(session.project().pages[0].sizes[0].elements().len(), 1);
    session.undo().unwrap();
    assert!(session.project().reference.is_empty());
    assert!(session.project().requests.is_empty());
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    let mut invalid = command;
    if let Command::PasteCanvas { reference, .. } = &mut invalid {
        reference[0].rect.width = f64::NAN;
    }
    assert!(
        session
            .execute(session.project().revision, invalid)
            .is_err()
    );
    assert!(session.project().pages[0].sizes[0].elements().is_empty());
    assert!(session.project().reference.is_empty());
    assert!(session.project().requests.is_empty());
}

#[test]
fn cross_project_picture_tree_paste_is_atomic_and_undoable() {
    let target = Project::untitled(
        "Destination".into(),
        Appearance::Light,
        CanvasTemplate::Website,
    )
    .unwrap();
    let page = target.pages[0].id;
    let size = target.pages[0].sizes[0].id;
    let (picture, uri) = Project::prepare_picture(PICTURE, 100).unwrap();
    let mut group = empty_element(
        ElementKind::Group,
        Rect {
            x: 20.,
            y: 30.,
            width: 100.,
            height: 100.,
        },
    );
    let mut image = empty_element(
        ElementKind::Image,
        Rect {
            x: 0.,
            y: 0.,
            width: 100.,
            height: 100.,
        },
    );
    image.image = Some(picture);
    group.children.push(image);
    let command = Command::PasteElements {
        page_id: page,
        parent_id: None,
        index: 0,
        elements: vec![group],
        pictures: BTreeMap::from([(picture, uri.clone())]),
        size_id: Some(size),
    };
    let mut session = Session::new(target.clone()).unwrap();
    session.execute(target.revision, command.clone()).unwrap();
    assert_eq!(
        session.project().pages[0].sizes[0].elements()[0].children[0].image,
        Some(picture)
    );
    assert!(session.project().picture_bytes(picture).is_some());
    session.undo().unwrap();
    assert_eq!(session.project().pages[0].sizes[0].elements().len(), 0);
    assert!(session.project().pictures.is_empty());
    session.redo().unwrap();
    assert!(session.project().picture_bytes(picture).is_some());
    let mut bad = command.clone();
    if let Command::PasteElements { pictures, .. } = &mut bad {
        let value = pictures.remove(&picture).unwrap();
        pictures.insert(Uuid::new_v4(), value);
    }
    assert!(target.apply(target.revision, bad).is_err());
    assert!(target.pictures.is_empty());
    let mut missing = command;
    if let Command::PasteElements { pictures, .. } = &mut missing {
        pictures.clear();
    }
    assert!(target.apply(target.revision, missing).is_err());
    assert!(target.pages[0].sizes[0].elements().is_empty());
}
