use desegnos_core::{
    Appearance, BoundaryKind, Command, ElementKind, ElementMove, ElementPatch, Project, Rect,
    SizingMode, Viewport, empty_element,
};

#[test]
fn canvas_edits_preserve_fixed_geometry_and_synchronize_hug() {
    let mut project = Project::new(
        "Canvas edits".into(),
        Viewport {
            width: 1080,
            height: 1080,
        },
        Appearance::Light,
    )
    .unwrap();
    project.pages[0].sizes[0].kind = BoundaryKind::Screen;
    let page_id = project.pages[0].id;
    let size_id = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_legacy_elements((0..640)
        .map(|i| {
            empty_element(
                ElementKind::Box,
                Rect {
                    x: f64::from(i % 32 * 32),
                    y: f64::from(i / 32 * 32),
                    width: 24.0,
                    height: 24.0,
                },
            )
        })
        .collect());
    project.validate().unwrap();
    for count in [1, 640] {
        let moves: Vec<_> = project.pages[0].sizes[0]
            .elements()
            .iter()
            .take(count)
            .enumerate()
            .map(|(index, element)| ElementMove {
                id: element.id,
                to_page_id: page_id,
                to_parent_id: None,
                index,
                rect: Rect {
                    x: element.rect.x + 8.0,
                    ..element.rect
                },
                size_id: Some(size_id),
            })
            .collect();
        for _ in 0..2 {
            let changed = project
                .apply(
                    project.revision,
                    Command::MoveElements {
                        moves: moves.clone(),
                    },
                )
                .unwrap();
            assert_eq!(changed.pages[0].sizes[0].elements().len(), 640);
            assert_eq!(changed.pages[0].sizes[0].elements()[0].rect.x, 8.0);
        }
    }
    let mut copies = project.pages[0].sizes[0].elements()[..320].to_vec();
    for element in &mut copies {
        element.id = uuid::Uuid::new_v4();
    }
    for _ in 0..2 {
        let changed = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 640,
                    elements: copies.clone(),
                    picture_data_uri: None,
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        assert_eq!(changed.pages[0].sizes[0].elements().len(), 960);
    }
    let mut child = empty_element(
        ElementKind::Box,
        Rect {
            x: 20.0,
            y: 10.0,
            width: 40.0,
            height: 30.0,
        },
    );
    let mut parent = empty_element(
        ElementKind::Box,
        Rect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        },
    );
    parent.children.push(child.clone());
    parent.style.sizing.width = SizingMode::Fit;
    parent.style.sizing.height = SizingMode::Fit;
    child.id = uuid::Uuid::new_v4();
    child.children = vec![parent.clone()];
    let inner_id = parent.children[0].id;
    project.pages[0].sizes[0].replace_legacy_elements(Vec::new().into());
    let inserted = project
        .apply(
            project.revision,
            Command::InsertElements {
                page_id,
                parent_id: None,
                index: 0,
                elements: vec![child],
                picture_data_uri: None,
                size_id: Some(size_id),
            },
        )
        .unwrap();
    let fixed = &inserted.pages[0].sizes[0].elements()[0];
    assert_eq!(fixed.children[0].rect.width, 60.0);
    assert_eq!(fixed.children[0].rect.height, 40.0);
    assert_eq!(fixed.rect.width, 40.0, "fixed ancestor stays fixed");

    let old_inner = fixed.children[0].children[0].rect;
    let changed = inserted
        .apply(
            inserted.revision,
            Command::UpdateElements {
                page_id,
                patches: vec![ElementPatch {
                    id: inner_id,
                    size_id: Some(size_id),
                    rect: Some(Rect {
                        x: 32.0,
                        y: 8.0,
                        ..old_inner
                    }),
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    let fixed = &changed.pages[0].sizes[0].elements()[0];
    assert_eq!(fixed.children[0].rect.width, 72.0);
    assert_eq!(fixed.children[0].rect.height, 38.0);
    assert_eq!(fixed.rect.width, 40.0, "fixed ancestor stays fixed");
}
