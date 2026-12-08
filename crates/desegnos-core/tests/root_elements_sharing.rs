use desegnos_core::{
    Appearance, BoundaryKind, CanvasTemplate, Command, ElementKind, ElementMove, OutputType, Page, PageSize,
    Project, Rect, empty_element,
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
        sizes: vec![PageSize {
            id: Uuid::new_v4(),
            label: "Desktop".into(),
            width: 1440,
            height: 900,
            kind: BoundaryKind::Page,
            x: 0.0,
            y: 0.0,
        }],
        background: "#ffffff".into(),
        appearance: None,
        elements: vec![].into(),
        code: None,
    }
}

#[test]
fn moving_the_only_box_on_a_later_page_keeps_earlier_roots_shared() {
    let mut project = Project::untitled("Sharing".into(), Appearance::Light, CanvasTemplate::Website)
        .unwrap();

    let first = project.home_page_id;
    let source = page("/source");
    let destination = page("/destination");
    let source_id = source.id;
    let destination_id = destination.id;

    let early_id = Uuid::new_v4();
    let box_id = Uuid::new_v4();
    let mut early = empty_element(ElementKind::Box, rect(0.0, 0.0, 100.0, 100.0));
    early.id = early_id;
    let mut boxed = empty_element(ElementKind::Box, rect(10.0, 10.0, 40.0, 40.0));
    boxed.id = box_id;

    project.pages.push(source);
    project.pages.push(destination);
    for (page_id, element) in [(first, early), (source_id, boxed)] {
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![element],
                    picture_data_uri: None,
                    size_id: None,
                },
            )
            .unwrap();
    }

    let earlier_roots = project.page(first).unwrap().elements.clone();
    assert_eq!(project.page(source_id).unwrap().elements.len(), 1);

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
                    size_id: None,
                    all_sizes: false,
                }],
            },
        )
        .unwrap();

    assert!(
        project
            .page(first)
            .unwrap()
            .elements
            .ptr_eq(&earlier_roots),
        "moving a layer from a later page must not detach the first page's roots"
    );
    assert!(project.page(source_id).unwrap().elements.is_empty());
    assert_eq!(project.page(destination_id).unwrap().elements.len(), 1);
    assert_eq!(
        project.page(destination_id).unwrap().elements[0].id,
        box_id
    );
}
