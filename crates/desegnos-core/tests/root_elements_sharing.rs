use desegnos_core::{
    Appearance, BoundaryKind, CanvasTemplate, Command, ElementKind, ElementMove, OutputType, Page,
    PageSize, Project, Rect, empty_element,
};
use uuid::Uuid;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn page(path: &str) -> Page {
    Page {
        id: Uuid::new_v4(),
        name: path.trim_start_matches('/').to_owned(),
        path: path.into(),
        included: true,
        output: OutputType::Webpage,
        sizes: vec![desegnos_core::StoredPageSize {
            elements: Default::default(),
            code: None,
            id: Uuid::new_v4(),
            label: "Desktop".into(),
            width: 1440,
            height: 900,
            kind: BoundaryKind::Page,
            x: 0.0,
            y: 0.0,
        }.into()]
        .into(),
        background: "#ffffff".into(),
        appearance: None,
    }
}

#[test]
fn moving_the_only_box_on_a_later_page_keeps_earlier_roots_shared() {
    let mut project =
        Project::untitled("Sharing".into(), Appearance::Light, CanvasTemplate::Website).unwrap();

    let first = project.home_page_id;
    let source = page("/source");
    let destination = page("/destination");
    let source_id = source.id;
    let destination_id = destination.id;
    let destination_size = destination.base_size_id();

    let early_id = Uuid::new_v4();
    let box_id = Uuid::new_v4();
    let mut early = empty_element(ElementKind::Box, rect(0.0, 0.0, 100.0, 100.0));
    early.id = early_id;
    let mut boxed = empty_element(ElementKind::Box, rect(10.0, 10.0, 40.0, 40.0));
    boxed.id = box_id;

    project.pages.push(source);
    project.pages.push(destination);
    for (page_id, element) in [(first, early), (source_id, boxed)] {
        let size_id = project.page(page_id).unwrap().base_size_id();
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![element],
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
    }

    let earlier_roots: Vec<_> = project
        .page(first)
        .unwrap()
        .sizes
        .iter()
        .map(|size| (size.id, size.elements().clone()))
        .collect();
    assert_eq!(
        project.page(source_id).unwrap().base_size().elements().len(),
        1
    );

    let project = project
        .apply(
            project.revision,
            Command::MoveElements {
                moves: vec![ElementMove {
                    id: box_id,
                    to_page_id: destination_id,
                    to_parent_id: None,
                    index: 0,
                    rect: rect(20.0, 20.0, 40.0, 40.0),
                    size_id: Some(destination_size),
                }],
            },
        )
        .unwrap();

    for (size_id, roots) in earlier_roots {
        assert!(
            project
                .page(first)
                .unwrap()
                .size(size_id)
                .unwrap()
                .elements()
                .ptr_eq(&roots),
            "moving a layer from a later page must not detach roots of earlier layouts",
        );
    }
    assert!(
        project
            .page(source_id)
            .unwrap()
            .base_size()
            .elements()
            .is_empty()
    );
    assert_eq!(
        project
            .page(destination_id)
            .unwrap()
            .base_size()
            .elements()
            .len(),
        1
    );
    assert_eq!(
        project.page(destination_id).unwrap().base_size().elements()[0].id,
        box_id
    );
}

#[test]
fn project_clone_and_incremental_layout_rect_edits_preserve_structural_sharing() {
    use desegnos_core::{ElementPatch, Session};

    let mut project =
        Project::untitled("Sharing".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
    let home = project.home_page_id;
    let other = page("/other");
    let other_id = other.id;
    project.pages.push(other);

    let box_el = empty_element(ElementKind::Box, rect(10.0, 10.0, 120.0, 60.0));
    let box_id = box_el.id;
    let size_id = project.page(home).unwrap().base_size_id();
    project.pages[0].sizes[0].legacy_elements_mut().push(box_el);

    // 1. Project::clone() is O(1) for pages, sizes, and elements.
    let cloned = project.clone();
    assert!(project.pages.ptr_eq(&cloned.pages));
    assert!(project.page(other_id).unwrap().sizes.ptr_eq(&cloned.page(other_id).unwrap().sizes));
    assert!(
        project.page(home).unwrap().sizes[0]
            .elements()
            .ptr_eq(&cloned.page(home).unwrap().sizes[0].elements())
    );

    // 2. Editing a rect on `home` via Session::execute (incremental validate_layout_rects)
    // keeps `other`'s SharedSizes pointer-identical and supports undo/redo.
    let other_sizes_before = project.page(other_id).unwrap().sizes.clone();
    let mut session = Session::new(project).unwrap();
    let moved_rect = rect(40.0, 50.0, 120.0, 60.0);
    let rev = session.project().revision;
    session
        .execute(
            rev,
            Command::UpdateElements {
                page_id: home,
                patches: vec![ElementPatch {
                    id: box_id,
                    size_id: Some(size_id),
                    rect: Some(moved_rect),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    assert_eq!(
        session.project().page(home).unwrap().sizes[0].elements()[0].rect,
        moved_rect
    );
    assert!(
        session
            .project()
            .page(other_id)
            .unwrap()
            .sizes
            .ptr_eq(&other_sizes_before),
        "editing home layout must keep unchanged page sizes structurally shared"
    );

    session.undo().unwrap();
    assert_eq!(
        session.project().page(home).unwrap().sizes[0].elements()[0].rect,
        rect(10.0, 10.0, 120.0, 60.0)
    );
    session.redo().unwrap();
    assert_eq!(
        session.project().page(home).unwrap().sizes[0].elements()[0].rect,
        moved_rect
    );

    // 3. Incremental layout validation still rejects invalid rects.
    let mut bad = session.project().clone();
    bad.pages[0].sizes[0].legacy_elements_mut()[0].rect.width = f64::NAN;
    assert!(bad.validate_layout_rects(home, size_id, &[0]).is_err());
    assert!(bad.validate_layout(home, size_id).is_err());
}
