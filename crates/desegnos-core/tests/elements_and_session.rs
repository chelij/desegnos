use desegnos_core::{
    Appearance, BoundaryKind, Command, Element, ElementKind, ElementMove, ElementPatch, OutputType,
    Page, PageSize, Project, Rect, Session, Viewport, empty_element, nested_element_id,
    resolve_element,
};
use serde_json::json;
use uuid::Uuid;

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn project() -> Project {
    Project::new(
        "Test".into(),
        Viewport {
            width: 800,
            height: 600,
        },
        Appearance::Light,
    )
    .unwrap()
}

fn apply(project: &Project, command: Command) -> desegnos_core::Result<Project> {
    project.apply(project.revision, command)
}

fn page_id(project: &Project) -> Uuid {
    project.home_page_id
}

fn base_size_id(project: &Project) -> Uuid {
    project.page(page_id(project)).unwrap().base_size_id()
}

fn element(id: Uuid, kind: ElementKind, rect: Rect) -> Element {
    let mut element = empty_element(kind, rect);
    element.id = id;
    element
}

fn text(id: Uuid, value: &str) -> Element {
    let mut element = element(id, ElementKind::Text, rect(10.0, 20.0, 120.0, 24.0));
    element.text = value.into();
    element
}

fn patch(id: Uuid) -> ElementPatch {
    serde_json::from_value(json!({ "id": id })).unwrap()
}

fn insert(project: &Project, elements: Vec<Element>) -> desegnos_core::Result<Project> {
    apply(
        project,
        Command::InsertElements {
            page_id: page_id(project),
            parent_id: None,
            index: 0,
            elements,
            picture_data_uri: None,
            size_id: None,
        },
    )
}

fn step(session: &Session) -> usize {
    session.history().position
}

#[test]
fn element_validation_rejects_bad_geometry_kind_content_and_duplicates() {
    let project = project();

    let mut broken = element(Uuid::new_v4(), ElementKind::Box, rect(0.0, 0.0, 10.0, 10.0));
    broken.rect.width = f64::NAN;
    assert!(insert(&project, vec![broken]).is_err());

    let image = element(
        Uuid::new_v4(),
        ElementKind::Image,
        rect(0.0, 0.0, 10.0, 10.0),
    );
    assert!(insert(&project, vec![image]).is_err());

    let mut text_with_child = text(Uuid::new_v4(), "parent");
    text_with_child.children.push(text(Uuid::new_v4(), "child"));
    assert!(insert(&project, vec![text_with_child]).is_err());

    let select = element(
        Uuid::new_v4(),
        ElementKind::Select {
            options: vec!["One".into(), "one".into()],
        },
        rect(0.0, 0.0, 100.0, 32.0),
    );
    assert!(insert(&project, vec![select]).is_err());

    let id = Uuid::new_v4();
    let populated = insert(&project, vec![text(id, "one")]).unwrap();
    assert!(insert(&populated, vec![text(id, "again")]).is_err());

    let mut missing_link = text(Uuid::new_v4(), "linked");
    missing_link.link = Some(Uuid::new_v4());
    assert!(insert(&project, vec![missing_link]).is_err());
}

#[test]
fn insert_update_move_reparent_and_remove_are_one_undo_step_each() {
    let mut session = Session::new(project()).unwrap();
    let page = page_id(session.project());
    let box_id = Uuid::new_v4();
    let text_id = Uuid::new_v4();
    let box_element = element(box_id, ElementKind::Box, rect(100.0, 50.0, 300.0, 200.0));
    let text_element = text(text_id, "Hello");

    let before = step(&session);
    session
        .execute(
            session.project().revision,
            Command::InsertElements {
                page_id: page,
                parent_id: None,
                index: 0,
                elements: vec![box_element, text_element],
                picture_data_uri: None,
                size_id: None,
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    assert_eq!(
        session
            .project()
            .page(page)
            .unwrap()
            .base_size()
            .elements()
            .len(),
        2
    );
    session.undo().unwrap();
    assert!(
        session
            .project()
            .page(page)
            .unwrap()
            .base_size()
            .elements()
            .is_empty()
    );
    session.redo().unwrap();

    let before = step(&session);
    let mut update = patch(text_id);
    update.rect = Some(rect(30.0, 40.0, 200.0, 60.0));
    update.text = Some("Changed".into());
    session
        .execute(
            session.project().revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![update],
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    assert_eq!(
        session.project().element(text_id).unwrap().1.text,
        "Changed"
    );
    assert_eq!(session.project().element(text_id).unwrap().1.rect.x, 30.0);
    session.undo().unwrap();
    assert_eq!(session.project().element(text_id).unwrap().1.text, "Hello");
    assert_eq!(session.project().element(text_id).unwrap().1.rect.x, 10.0);

    let before = step(&session);
    session
        .execute(
            session.project().revision,
            Command::MoveElements {
                moves: vec![ElementMove {
                    id: text_id,
                    to_page_id: page,
                    to_parent_id: Some(box_id),
                    index: 0,
                    rect: rect(12.0, 18.0, 120.0, 24.0),
                    size_id: None,
                }],
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    let (_, moved) = session.project().element(text_id).unwrap();
    assert_eq!((moved.rect.x, moved.rect.y), (12.0, 18.0));
    assert_eq!(
        session.project().element(box_id).unwrap().1.children.len(),
        1
    );
    session.undo().unwrap();
    assert_eq!(session.project().element(text_id).unwrap().1.rect.x, 10.0);
    assert!(
        session
            .project()
            .element(box_id)
            .unwrap()
            .1
            .children
            .is_empty()
    );

    let before = step(&session);
    session
        .execute(
            session.project().revision,
            Command::RemoveElements {
                page_id: page,
                ids: vec![text_id],
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    assert!(session.project().element(text_id).is_none());
    session.undo().unwrap();
    assert!(session.project().element(text_id).is_some());
}

#[test]
fn group_and_ungroup_are_one_undo_step_each() {
    let mut session = Session::new(
        insert(
            &project(),
            vec![
                element(
                    Uuid::new_v4(),
                    ElementKind::Box,
                    rect(10.0, 10.0, 100.0, 80.0),
                ),
                element(
                    Uuid::new_v4(),
                    ElementKind::Box,
                    rect(150.0, 50.0, 60.0, 60.0),
                ),
            ],
        )
        .unwrap(),
    )
    .unwrap();
    let page = page_id(session.project());
    let ids: Vec<Uuid> = session
        .project()
        .page(page)
        .unwrap()
        .base_size()
        .elements()
        .iter()
        .map(|element| element.id)
        .collect();

    let before = step(&session);
    session
        .execute(
            session.project().revision,
            Command::GroupElements {
                page_id: page,
                ids: ids.clone(),
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    let roots = &session.project().page(page).unwrap().base_size().elements();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].kind, ElementKind::Group);
    assert_eq!(roots[0].rect, rect(10.0, 10.0, 200.0, 100.0));
    assert_eq!(roots[0].children.len(), 2);
    assert_eq!(roots[0].children[0].rect, rect(0.0, 0.0, 100.0, 80.0));
    assert_eq!(roots[0].children[1].rect, rect(140.0, 40.0, 60.0, 60.0));
    let group_id = roots[0].id;

    session.undo().unwrap();
    assert_eq!(
        session
            .project()
            .page(page)
            .unwrap()
            .base_size()
            .elements()
            .len(),
        2
    );
    session.redo().unwrap();

    let before = step(&session);
    session
        .execute(
            session.project().revision,
            Command::UngroupElements {
                page_id: page,
                id: group_id,
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    let roots = &session.project().page(page).unwrap().base_size().elements();
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0].rect, rect(10.0, 10.0, 100.0, 80.0));
    assert_eq!(roots[1].rect, rect(150.0, 50.0, 60.0, 60.0));
    session.undo().unwrap();
    assert_eq!(
        session
            .project()
            .page(page)
            .unwrap()
            .base_size()
            .elements()
            .len(),
        1
    );
    assert_eq!(
        session.project().page(page).unwrap().base_size().elements()[0].kind,
        ElementKind::Group
    );
}

fn linked_boxes(project: &Project) -> (Project, Uuid, Uuid) {
    let left = Uuid::new_v4();
    let right = Uuid::new_v4();
    let mut first = element(left, ElementKind::Box, rect(0.0, 0.0, 200.0, 100.0));
    first.children = vec![text(Uuid::new_v4(), "Shared")];
    let mut second = element(right, ElementKind::Box, rect(300.0, 0.0, 200.0, 100.0));
    second.children = vec![text(Uuid::new_v4(), "Other")];
    let project = insert(project, vec![first, second]).unwrap();
    let project = apply(
        &project,
        Command::LinkElements {
            ids: vec![left, right],
            source_id: Some(left),
        },
    )
    .unwrap();
    (project, left, right)
}

#[test]
fn nested_path_ids_are_stable_and_match_the_shared_algorithm() {
    let root = Uuid::parse_str("12345678-1234-4234-8234-1234567890ab").unwrap();
    assert_eq!(
        nested_element_id(root, &[0]).to_string(),
        "12345678-1234-4234-8234-12343e44d4c0"
    );
    assert_eq!(
        nested_element_id(root, &[1, 2]).to_string(),
        "12345678-1234-4234-8234-12344a75f0a3"
    );
    assert_eq!(
        nested_element_id(root, &[0, 1, 2]).to_string(),
        "12345678-1234-4234-8234-1234cc84f503"
    );
}

#[test]
fn link_requires_the_same_structure() {
    let project = project();
    let box_id = Uuid::new_v4();
    let text_id = Uuid::new_v4();
    let mut boxed = element(box_id, ElementKind::Box, rect(0.0, 0.0, 200.0, 100.0));
    boxed.children = vec![text(Uuid::new_v4(), "Inside")];
    let project = insert(&project, vec![boxed, text(text_id, "Loose")]).unwrap();
    let error = apply(
        &project,
        Command::LinkElements {
            ids: vec![box_id, text_id],
            source_id: None,
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("Different structure"),
        "unexpected error: {error}"
    );
}

#[test]
fn linked_copies_resolve_one_definition_and_edit_together() {
    let (project, left, right) = linked_boxes(&project());
    let definition = project.linked.values().next().cloned().unwrap();
    assert_eq!(project.linked.len(), 1);
    assert_eq!(definition.name, "Rectangle 1");

    let resolved_left = resolve_element(&project, project.element(left).unwrap().1);
    let resolved_right = resolve_element(&project, project.element(right).unwrap().1);
    assert_eq!(resolved_left.children[0].text, "Shared");
    assert_eq!(resolved_right.children[0].text, "Shared");
    assert_eq!(resolved_left.rect.x, 0.0);
    assert_eq!(resolved_right.rect.x, 300.0);
    assert_eq!(resolved_left.children[0].id, nested_element_id(left, &[0]));
    assert_eq!(
        resolved_right.children[0].id,
        nested_element_id(right, &[0])
    );
    assert_ne!(
        resolved_left.children[0].id, resolved_right.children[0].id,
        "each copy keeps its own nested ids"
    );

    let nested_id = nested_element_id(left, &[0]);
    let mut update = patch(nested_id);
    update.text = Some("Edited once".into());
    let page = page_id(&project);
    let step = project.revision;
    let next = project
        .apply(
            step,
            Command::UpdateElements {
                page_id: page,
                patches: vec![update],
            },
        )
        .unwrap();
    assert_eq!(
        next.linked[&definition.id].master.children[0].text,
        "Edited once"
    );
    assert_eq!(
        resolve_element(&next, next.element(right).unwrap().1).children[0].text,
        "Edited once"
    );
    assert_eq!(next.revision, step + 1);

    let location = desegnos_core::link_location(&next, nested_id).unwrap();
    assert_eq!(location.definition, definition.id);
    assert_eq!(location.instance, left);
    assert_eq!(location.path, vec![0]);
    assert!(next.element_subtree_ids(left).contains(&nested_id));

    let unlinked = apply(&next, Command::UnlinkElements { ids: vec![left] }).unwrap();
    assert!(unlinked.element(left).unwrap().1.link.is_none());
    assert!(!unlinked.element(left).unwrap().1.children.is_empty());
    assert_eq!(
        resolve_element(&unlinked, unlinked.element(right).unwrap().1).children[0].text,
        "Edited once"
    );

    let mut detach_update = patch(nested_id);
    detach_update.text = Some("Only left".into());
    let unlinked = apply(
        &unlinked,
        Command::UpdateElements {
            page_id: page,
            patches: vec![detach_update],
        },
    )
    .unwrap();
    assert_eq!(unlinked.element(nested_id).unwrap().1.text, "Only left");
    assert_eq!(
        resolve_element(&unlinked, unlinked.element(right).unwrap().1).children[0].text,
        "Edited once"
    );

    let error = apply(
        &unlinked,
        Command::RemoveLinkedDefinition { id: definition.id },
    )
    .unwrap_err();
    assert!(error.to_string().contains("still used"));

    let unlinked = apply(&unlinked, Command::UnlinkElements { ids: vec![right] }).unwrap();
    apply(
        &unlinked,
        Command::RemoveLinkedDefinition { id: definition.id },
    )
    .unwrap();
}

#[test]
fn linking_creates_a_named_definition_when_unnamed() {
    let left = Uuid::new_v4();
    let right = Uuid::new_v4();
    let mut start = project();
    start.pages[0].sizes[0].legacy_elements_mut().push(element(
        left,
        ElementKind::Box,
        rect(0.0, 0.0, 50.0, 50.0),
    ));
    start.pages[0].sizes[0].legacy_elements_mut().push(element(
        right,
        ElementKind::Box,
        rect(60.0, 0.0, 50.0, 50.0),
    ));
    let project = apply(
        &start,
        Command::LinkElements {
            ids: vec![left, right],
            source_id: None,
        },
    )
    .unwrap();
    let definition = project.linked.values().next().unwrap();
    assert_eq!(definition.name, "Box");
    assert_eq!(project.element(left).unwrap().1.name, None);
    assert_eq!(project.element(right).unwrap().1.name, None);
}

fn project_with_phone() -> (Project, Uuid, Uuid, Uuid) {
    let element_id = Uuid::new_v4();
    let project = insert(&project(), vec![text(element_id, "Shared text")]).unwrap();
    let page = page_id(&project);
    let base = base_size_id(&project);
    let phone = Uuid::new_v4();
    let project = apply(
        &project,
        Command::AddPageSize {
            page_id: page,
            size: desegnos_core::StoredPageSize {
                elements: Default::default(),
                code: None,
                id: phone,
                label: "Phone".into(),
                width: 390,
                height: 844,
                kind: desegnos_core::BoundaryKind::Page,
                x: 1200.0,
                y: 0.0,
            }.into(),
            moves: vec![],
            reference: vec![],
        },
    )
    .unwrap();
    (project, page, base, phone)
}

fn add_page(project: &mut Project, path: &str, sizes: Vec<PageSize>) -> Uuid {
    let id = Uuid::new_v4();
    let next_num = project.pages.len() + 1;
    project.pages.push(Page {
        id,
        name: format!("Page {next_num}"),
        path: path.into(),
        included: true,
        output: OutputType::Webpage,
        sizes: sizes.into(),
        background: "#ffffff".into(),
        appearance: None,
    });
    id
}

fn page_size(id: Uuid, label: &str, width: u32, height: u32, x: f64) -> PageSize {
    desegnos_core::StoredPageSize {
        elements: Default::default(),
        code: None,
        id,
        label: label.into(),
        width,
        height,
        kind: BoundaryKind::Page,
        x,
        y: 0.0,
    }.into()
}

#[test]
fn layout_edit_changes_only_its_owner_and_rejects_foreign_layer_ids() {
    let (project, page, desktop, phone) = project_with_phone();
    let base = project.page(page).unwrap().size(desktop).unwrap();
    let owner = base.elements()[0].id;
    let before = serde_json::to_vec(base).unwrap();
    let id = Uuid::new_v4();
    let project = apply(
        &project,
        Command::InsertElements {
            page_id: page,
            size_id: Some(phone),
            parent_id: None,
            index: 0,
            elements: vec![text(id, "Mobile text")],
            picture_data_uri: None,
        },
    )
    .unwrap();
    assert_eq!(
        project
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .elements()
            .len(),
        1
    );
    let mut session = Session::adopt(project.clone()).unwrap();
    let mut invalid = patch(owner);
    invalid.size_id = Some(phone);
    invalid.rect = Some(rect(1., 2., 20., 30.));
    assert!(
        session
            .execute(
                project.revision,
                Command::UpdateElements {
                    page_id: page,
                    patches: vec![invalid],
                }
            )
            .is_err()
    );
    assert_eq!(session.project(), &project);
    assert_eq!(session.history().position, 0);
    let mut local = patch(id);
    local.size_id = Some(phone);
    local.rect = Some(rect(40., 82., 100., 32.));
    local.text = Some("Mobile only".into());
    session
        .execute(
            project.revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![local],
            },
        )
        .unwrap();
    let changed = session.project().page(page).unwrap().size(phone).unwrap();
    assert_eq!(changed.elements()[0].rect.x, 40.0);
    assert_eq!(changed.elements()[0].text, "Mobile only");
    assert_eq!(
        serde_json::to_vec(session.project().page(page).unwrap().size(desktop).unwrap()).unwrap(),
        before
    );
    assert_eq!(session.history().position, 1);
    session.undo().unwrap();
    let mut expected = project;
    expected.revision = session.project().revision;
    assert_eq!(
        serde_json::to_vec(session.project()).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
}

#[test]
fn adding_and_hiding_a_wide_layer_never_adds_or_packs_it_into_another_layout() {
    let (before, page, desktop, phone) = project_with_phone();
    assert!(
        before
            .page(page)
            .unwrap()
            .size(phone)
            .unwrap()
            .elements()
            .is_empty()
    );
    let wide = Uuid::new_v4();
    let mut session = Session::adopt(before.clone()).unwrap();
    let art = element(wide, ElementKind::Box, rect(136.0, 606.0, 720.0, 356.0));
    let command = Command::InsertElements {
        page_id: page,
        parent_id: None,
        index: 1,
        size_id: Some(phone),
        elements: vec![art.clone()],
        picture_data_uri: None,
    };
    session.execute(before.revision, command).unwrap();
    let after_insert = session.project().clone();
    let shape = after_insert.element(wide).unwrap().1;
    assert_eq!(shape.rect, art.rect);
    assert_eq!(
        after_insert.page(page).unwrap().size(phone).unwrap().height,
        844
    );
    let mut hide = patch(wide);
    hide.size_id = Some(phone);
    hide.visible = Some(false);
    session
        .execute(
            after_insert.revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![hide],
            },
        )
        .unwrap();
    assert!(!session.project().element(wide).unwrap().1.visible);
    assert_eq!(session.history().position, 2);
    session.undo().unwrap();
    assert!(session.project().element(wide).unwrap().1.visible);
    session.undo().unwrap();
    assert!(session.project().element(wide).is_none());
    assert_eq!(
        session.project().page(page).unwrap().size(desktop).unwrap(),
        before.page(page).unwrap().size(desktop).unwrap(),
    );
}

#[test]
fn cross_page_move_keeps_exact_artwork_and_undo_restores_source_layout() {
    for has_matching_mobile_label in [false, true] {
        let (mut project, source_page, desktop, phone) = project_with_phone();
        let id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        let mut group = element(id, ElementKind::Box, rect(11.0, 9.0, 100.0, 80.0));
        group.children.push(text(child_id, "Nested mobile text"));
        project = apply(
            &project,
            Command::InsertElements {
                page_id: source_page,
                parent_id: None,
                index: 0,
                elements: vec![group],
                picture_data_uri: None,
                size_id: Some(phone),
            },
        )
        .unwrap();
        let target = Uuid::new_v4();
        let mut layouts = vec![page_size(Uuid::new_v4(), "Desktop", 940, 680, 2400.0)];
        if has_matching_mobile_label {
            layouts.push(page_size(target, "Phone", 390, 844, 3600.0));
        } else {
            layouts[0].id = target;
        }
        let destination_page = add_page(&mut project, "/destination", layouts);
        let before = project.clone();
        let mut session = Session::adopt(project).unwrap();
        let mut movement = ElementMove {
            id,
            to_page_id: destination_page,
            to_parent_id: None,
            index: 0,
            rect: rect(-0.0, 27.0, 100.0, 80.0),
            size_id: None,
        };
        assert!(
            session
                .execute(
                    before.revision,
                    Command::MoveElements {
                        moves: vec![movement.clone()],
                    }
                )
                .is_err()
        );
        assert_eq!(session.project(), &before);
        movement.size_id = Some(target);
        session
            .execute(
                before.revision,
                Command::MoveElements {
                    moves: vec![movement],
                },
            )
            .unwrap();
        let (_, layout, moved) = session.project().element_with_size(id).unwrap();
        assert_eq!(layout.id, target);
        assert_eq!(moved.rect.x.to_bits(), (-0.0f64).to_bits());
        assert_eq!(moved.rect.y, 27.0);
        assert_eq!(moved.children[0], *before.element(child_id).unwrap().1);
        assert!(
            session
                .project()
                .page(source_page)
                .unwrap()
                .size(phone)
                .unwrap()
                .elements()
                .is_empty()
        );
        assert_eq!(
            session
                .project()
                .page(source_page)
                .unwrap()
                .size(desktop)
                .unwrap(),
            before.page(source_page).unwrap().size(desktop).unwrap(),
        );
        session.undo().unwrap();
        let mut expected = before;
        expected.revision = session.project().revision;
        assert_eq!(
            serde_json::to_vec(session.project()).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
    }
}

#[test]
fn placing_text_and_typing_it_is_one_undo_step() {
    let mut session = Session::new(project()).unwrap();
    let id = Uuid::new_v4();
    let page = page_id(session.project());
    let before = step(&session);
    let revision = session.project().revision;
    session
        .execute(
            revision,
            Command::InsertElements {
                page_id: page,
                parent_id: None,
                index: 0,
                elements: vec![text(id, "")],
                picture_data_uri: None,
                size_id: None,
            },
        )
        .unwrap();
    session.end_history_step();
    let mut typed = patch(id);
    typed.text = Some("hello".into());
    let revision = session.project().revision;
    session
        .execute(
            revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![typed],
            },
        )
        .unwrap();
    assert_eq!(step(&session), before + 1);
    let mut edited = patch(id);
    edited.text = Some("hello again".into());
    let revision = session.project().revision;
    session
        .execute(
            revision,
            Command::UpdateElements {
                page_id: page,
                patches: vec![edited],
            },
        )
        .unwrap();
    assert_eq!(
        step(&session),
        before + 2,
        "later text edits are their own step"
    );
    session.undo().unwrap();
    session.undo().unwrap();
    assert!(
        session
            .project()
            .page(page)
            .unwrap()
            .base_size()
            .elements()
            .is_empty()
    );
}

#[test]
fn reference_round_trip_preserves_shapes_text_children_pictures_and_history() {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let uri = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    );
    for kind in [
        ElementKind::Ellipse,
        ElementKind::Text,
        ElementKind::Group,
        ElementKind::Image,
        ElementKind::Line,
    ] {
        let mut project = project();
        let (picture, uri) = Project::prepare_picture(&uri, 2).unwrap();
        project.pictures.insert(
            picture,
            desegnos_core::PictureData::from_data_uri(&uri).unwrap(),
        );
        let page = page_id(&project);
        let mut original = element(
            Uuid::new_v4(),
            kind.clone(),
            rect(
                10.0,
                20.0,
                90.0,
                if kind == ElementKind::Line { 0.0 } else { 60.0 },
            ),
        );
        original.name = Some("My ellipse is not a prompt".into());
        original.text = "hello".into();
        original.style.fill = Some("#123456".into());
        original.style.opacity = 0.7;
        original.rotation = 15.0;
        original.meta.requests.push(desegnos_core::RequestRecord {
            id: Uuid::new_v4(),
            prompt: "An earlier explicit request".into(),
            attachments: vec![],
            created_at: "test".into(),
            outcome: None,
            job_id: None,
        });
        if kind == ElementKind::Group {
            let child = text(Uuid::new_v4(), "Nested text");
            original.children.push(child);
        }
        if kind == ElementKind::Image {
            original.image = Some(picture);
        }
        let mut project = insert(&project, vec![original.clone()]).unwrap();
        let original = project.page(page).unwrap().base_size().elements()[0].clone();
        project = apply(
            &project,
            Command::ElementToReference {
                page_id: page,
                element_id: original.id,
                rect: rect(-200.0, -100.0, 90.0, original.rect.height),
                size_id: None,
            },
        )
        .unwrap();
        assert!(project.page(page).unwrap().base_size().elements().is_empty());
        assert!(project.requests.is_empty());
        let stored = match &project.reference[0].kind {
            desegnos_core::ReferenceKind::Element { element, .. } => element,
            _ => panic!("a design layer must stay a design layer"),
        };
        assert_eq!(stored.as_ref(), &original);
        if kind == ElementKind::Image {
            assert!(project.pictures.contains_key(&picture));
        }
        let reopened: Project =
            serde_json::from_slice(&serde_json::to_vec(&project).unwrap()).unwrap();
        let restored = apply(
            &reopened,
            Command::ReferenceToElement {
                item_id: reopened.reference[0].id,
                page_id: page,
                rect: original.rect,
                size_id: None,
            },
        )
        .unwrap();
        assert_eq!(
            restored.page(page).unwrap().base_size().elements().as_slice(),
            &[original]
        );
        assert!(restored.reference.is_empty());
        assert!(
            restored.requests.is_empty(),
            "moving a layer does not create an AI request"
        );
    }
}

#[test]
fn reference_keeps_layout_artwork_and_existing_requests() {
    use desegnos_core::{PendingRequest, ReferenceKind, RequestTarget};
    let (project, page, desktop, phone) = project_with_phone();
    let id = Uuid::new_v4();
    let mut layer = text(id, "Native mobile art");
    layer.rect = rect(20.0, 30.0, 80.0, 40.0);
    let project = apply(
        &project,
        Command::InsertElements {
            page_id: page,
            parent_id: None,
            index: 0,
            elements: vec![layer],
            picture_data_uri: None,
            size_id: Some(phone),
        },
    )
    .unwrap();
    let original = project.element(id).unwrap().1.clone();
    let desktop_before = project.page(page).unwrap().size(desktop).unwrap().clone();
    let request = PendingRequest {
        boundary_retry_order: Vec::new(),
        id: Uuid::new_v4(),
        text: "Make the text larger".into(),
        attachments: vec![],
        targets: vec![RequestTarget::Element {
            page,
            size: Some(phone),
            id,
        }],
        area: None,
        requested_at: "test".into(),
    };
    let project = apply(
        &project,
        Command::AddRequest {
            request: request.clone(),
        },
    )
    .unwrap();
    let project = apply(
        &project,
        Command::ElementToReference {
            page_id: page,
            element_id: id,
            rect: rect(-200.0, 0.0, 80.0, 40.0),
            size_id: Some(phone),
        },
    )
    .unwrap();
    assert!(
        matches!(&project.reference[0].kind, ReferenceKind::Element { element } if element.as_ref() == &original)
    );
    let restored = apply(
        &project,
        Command::ReferenceToElement {
            item_id: project.reference[0].id,
            page_id: page,
            rect: rect(20.0, 30.0, 80.0, 40.0),
            size_id: Some(phone),
        },
    )
    .unwrap();
    assert_eq!(
        restored.page(page).unwrap().size(phone).unwrap().elements()[0],
        original
    );
    assert_eq!(
        restored.page(page).unwrap().size(desktop).unwrap(),
        &desktop_before
    );
    assert_eq!(restored.requests, vec![request]);
}

#[test]
fn reference_notes_create_only_draft_requests_using_note_content() {
    let project = project();
    let page = page_id(&project);
    let item = desegnos_core::ReferenceItem {
        id: Uuid::new_v4(),
        rect: rect(-200.0, 0.0, 100.0, 80.0),
        kind: desegnos_core::ReferenceKind::Note {
            text: "Use a calm blue background".into(),
        },
    };
    let project = apply(
        &project,
        Command::AddReferenceItem {
            item: item.clone(),
            picture_data_uri: None,
        },
    )
    .unwrap();
    let project = apply(
        &project,
        Command::ReferenceToElement {
            item_id: item.id,
            page_id: page,
            rect: rect(10.0, 20.0, 100.0, 80.0),
            size_id: None,
        },
    )
    .unwrap();
    assert_eq!(project.requests.len(), 1);
    assert_eq!(project.requests[0].text, "Use a calm blue background");
    assert!(project.latest_generation.is_none());
    assert!(project.applied_job_ids.is_empty());
}

#[test]
fn stored_reference_trees_still_validate_nested_identifiers() {
    let mut project = project();
    let mut group = element(
        Uuid::new_v4(),
        ElementKind::Group,
        rect(0.0, 0.0, 100.0, 80.0),
    );
    group.children = vec![text(group.id, "Duplicate id")];
    project.reference.push(desegnos_core::ReferenceItem {
        id: Uuid::new_v4(),
        rect: rect(-200.0, 0.0, 100.0, 80.0),
        kind: desegnos_core::ReferenceKind::Element {
            element: Box::new(group),
        },
    });
    assert!(project.validate().is_err());
}

#[test]
fn repeated_nudges_use_current_positions_and_share_one_undo_step() {
    let project = project();
    let page = page_id(&project);
    let layer = text(Uuid::new_v4(), "Nudge");
    let id = layer.id;
    let initial = layer.rect;
    let project = insert(&project, vec![layer]).unwrap();
    let mut session = Session::new(project).unwrap();
    for _ in 0..5 {
        session
            .execute(
                session.project().revision,
                Command::NudgeElements {
                    moves: vec![ElementMove {
                        id,
                        to_page_id: page,
                        to_parent_id: None,
                        index: 0,
                        rect: initial,
                        size_id: None,
                    }],
                    dx: 1.0,
                    dy: 0.0,
                },
            )
            .unwrap();
    }
    assert_eq!(
        session.project().element(id).unwrap().1.rect.x,
        initial.x + 5.0
    );
    assert_eq!(step(&session), 1);
    session.undo().unwrap();
    assert_eq!(session.project().element(id).unwrap().1.rect, initial);
    session.redo().unwrap();
    assert_eq!(
        session.project().element(id).unwrap().1.rect.x,
        initial.x + 5.0
    );
}

#[test]
fn stack_wraps_a_single_text_layer_and_converts_a_box_in_place() {
    let project = project();
    let page = page_id(&project);
    let layer = text(Uuid::new_v4(), "Stack");
    let id = layer.id;
    let project = insert(&project, vec![layer]).unwrap();
    let wrapped = apply(
        &project,
        Command::StackElements {
            page_id: page,
            ids: vec![id],
        },
    )
    .unwrap();
    let container = &wrapped.page(page).unwrap().base_size().elements()[0];
    assert_eq!(container.kind, ElementKind::Box);
    assert!(matches!(
        container.layout,
        desegnos_core::ElementLayout::Stack { .. }
    ));
    assert_eq!(container.children[0].id, id);
    let box_id = Uuid::new_v4();
    let project = insert(
        &project,
        vec![element(
            box_id,
            ElementKind::Box,
            rect(0.0, 0.0, 200.0, 100.0),
        )],
    )
    .unwrap();
    let converted = apply(
        &project,
        Command::StackElements {
            page_id: page,
            ids: vec![box_id],
        },
    )
    .unwrap();
    let container = converted.element(box_id).unwrap().1;
    assert!(container.children.is_empty());
    assert!(matches!(
        container.layout,
        desegnos_core::ElementLayout::Stack { .. }
    ));
}

#[test]
fn reference_image_in_authored_scope_gains_visible_source_and_keeps_its_name() {
    use desegnos_core::{PageCode,PendingRequest,PictureData,ReferenceItem,ReferenceKind,RequestTarget};
    for canonical in [false,true] {
        let mut project=project();
        let page=page_id(&project);
        let size=base_size_id(&project);
        let present=text(Uuid::new_v4(),"Keep existing heading");
        let tag=present.id;
        if !canonical { project.pages[0].sizes[0].legacy_elements_mut().push(present); }
        let before_css="#heading{font-size:20px}";
        let before_js="document.querySelector('#heading').onclick=()=>document.title='existing'";
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><h1 data-d="{tag}" id="heading">Keep existing heading</h1></main>"#),
            css:before_css.into(),js:before_js.into(),
        }.into()));
        let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="red"/></svg>"#;
        let (picture,uri)=Project::prepare_picture_bytes("image/svg+xml",svg,2).unwrap();
        project.pictures.insert(picture,PictureData::from_data_uri(&uri).unwrap());
        let reference=Uuid::new_v4();
        let name="reference-photo.svg";
        project.reference.push(ReferenceItem {
            id:reference,rect:rect(-140.,20.,80.,80.),
            kind:ReferenceKind::Image { picture,name:name.into(),artwork:None },
        });
        let request=Uuid::new_v4();
        project.requests.push(PendingRequest { id:request,boundary_retry_order:vec![],
            text:"Keep the exact image when moved".into(),attachments:vec![],
            targets:vec![RequestTarget::Reference{id:reference}],area:None,requested_at:"test".into(),
        });
        let mut session=Session::new(project.clone()).unwrap();
        session.execute(session.project().revision,Command::ReferenceToElement {
            item_id:reference,page_id:page,size_id:Some(size),rect:rect(220.,130.,90.,90.),
        }).unwrap();
        let actual=session.project();
        assert!(actual.reference.is_empty());
        let layout=actual.page(page).unwrap().size(size).unwrap();
        assert_eq!(layout.document_source().is_some(),canonical);
        let code=layout.code().unwrap();
        let paths=[format!("assets/{}.svg",picture.simple()),format!("assets/{picture}.svg")];
        assert!(code.html.contains("Keep existing heading") && paths.iter().any(|path| code.html.contains(path)),
            "canonical={canonical}, picture={picture}: {}",code.html);
        let canvas=desegnos_core::CanvasDocument::for_editor_layout(actual,page,size).unwrap();
        assert!(paths.iter().any(|path| canvas.assets.contains_key(path)
            && canvas.html.contains(path)),"{} {:?}",canvas.html,canvas.assets.keys());
        if let Some(browser)=std::env::var_os("DESEGNOS_TEST_CHROMIUM") {
            let temp=std::env::temp_dir().join(format!("desegnos-reference-artwork-{}",Uuid::new_v4()));
            for (relative,bytes) in &canvas.assets {
                let file=temp.join(relative);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file,bytes.as_slice()).unwrap();
            }
            std::fs::write(temp.join("index.css"),&canvas.css).unwrap();
            let file=temp.join("index.html");
            let script=r#"<script>window.addEventListener('load',()=>{
                const image=document.querySelector('img'), box=image.getBoundingClientRect();
                if(image.naturalWidth===2&&Math.round(box.width)===90&&Math.round(box.height)===90)
                    document.body.dataset.probe='picture-and-geometry';
            })</script>"#;
            let html=if canvas.html.to_ascii_lowercase().contains("</body>") {
                canvas.html.replace("</body>",&format!("{script}</body>"))
            } else { format!("{}{script}",canvas.html) };
            std::fs::write(&file,html).unwrap();
            let output=std::process::Command::new(browser)
                .args(["--headless","--disable-gpu","--disable-background-networking","--no-first-run",
                    "--virtual-time-budget=2000","--dump-dom",
                    &format!("--user-data-dir={}/profile",temp.display()),&format!("file://{}",file.display())])
                .output().unwrap();
            std::fs::remove_dir_all(&temp).unwrap();
            assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
            let dom=String::from_utf8(output.stdout).unwrap();
            assert!(dom.contains("data-probe=\"picture-and-geometry\""),"canonical={canonical}: {dom}");
        }
        assert!(!code.html.contains("data-desegnos-model"));
        assert!(code.css.contains(before_css), "canonical={canonical}: {}",code.css);
        assert_eq!(code.js,before_js);
        let index=code.layer_index().unwrap();
        let layer=index.roots()[1];
        assert_eq!(index.get(layer).unwrap().tag,"img");
        assert_eq!(actual.requests[0].targets,vec![RequestTarget::Element { page,size:Some(size),id:layer }]);
        if canonical {
            assert_eq!(desegnos_core::document_layer_projection(actual,page,size,layer).unwrap()
                .meta.image_source.as_deref(),Some(name));
        }
        session.undo().unwrap();
        assert_eq!(session.project().pages,project.pages);
        assert_eq!(session.project().reference,project.reference);
        assert_eq!(session.project().requests,project.requests);
    }
}

#[test]
fn document_reference_roundtrip_keeps_visible_source_and_undoable_request_ownership() {
    use base64::Engine;
    use desegnos_core::{DocumentLayerNotes,PageCode,PendingRequest,ReferenceKind,RequestTarget};
    let mut project=project();
    let page=page_id(&project);
    let size=base_size_id(&project);
    let button=Uuid::new_v4();
    let neighbor=Uuid::new_v4();
    let request_id=Uuid::new_v4();
    let origin=rect(40.,50.,135.,60.);
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!(r#"<!doctype html><main><button id="launch" data-d="{button}" data-d-name="Start">Launch</button>
            <p id="neighbor" data-d="{neighbor}">Unrelated sibling</p></main>"#),
        css:"#launch{position:absolute;left:40px;top:50px;width:135px;height:60px;color:rgb(17,23,27)} #neighbor{color:#167ca5}".into(),
        js:"document.querySelector('#launch').addEventListener('click',()=>document.title='button action');".into(),
    }.into()));
    project.document_layer_notes.entry(size).or_default().insert(button,DocumentLayerNotes {
        image_source:Some("Reference metadata".into()),..Default::default()
    });
    project.requests.push(PendingRequest { id:request_id,boundary_retry_order:vec![],text:"Edit Launch".into(),
        attachments:vec![],targets:vec![RequestTarget::Element { page,size:Some(size),id:button }],
        area:None,requested_at:"test".into() });
    let mut raw=std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2,2).write_to(&mut raw,image::ImageFormat::Png).unwrap();
    let png=format!("data:image/png;base64,{}",base64::engine::general_purpose::STANDARD.encode(raw.into_inner()));
    let mut session=Session::new(project.clone()).unwrap();
    session.execute(session.project().revision,Command::MoveDocumentToReference {
        page_id:page,size_id:size,layer:button,reference_id:Uuid::new_v4(),origin,rect:rect(-180.,75.,135.,60.),preview_data_uri:png,
    }).unwrap();
    let moved=session.project().clone();
    assert!(moved.pages[0].sizes[0].document_source().is_some());
    let code=moved.pages[0].sizes[0].document_source().unwrap();
    assert!(code.layer_index().unwrap().get(button).is_none());
    assert!(code.html.contains("Unrelated sibling"));
    let item=&moved.reference[0];
    let ReferenceKind::Image { picture,artwork:Some(artwork),.. }=&item.kind else {
        panic!("missing authoritative source");
    };
    assert!(moved.has_picture(*picture));
    assert_eq!(artwork.origin,origin);
    assert_eq!(artwork.notes[&button].image_source.as_deref(),Some("Reference metadata"));
    assert_eq!(moved.requests[0].targets,vec![RequestTarget::Reference { id:item.id }]);
    let saved:Project=serde_json::from_slice(&serde_json::to_vec(&moved).unwrap()).unwrap();
    assert_eq!(saved,moved);
    saved.validate().unwrap();
    let strip_js=code.js.clone();
    session.execute(session.project().revision,Command::PublishCodeDrafts { layouts:vec![desegnos_core::LayoutCodeDraft {
        page_id:page,size_id:size,html:None,css:None,js:Some(desegnos_core::CodeDraft {
            expected:strip_js.clone(),text:format!("{strip_js}\nwindow.unrelatedEdit=true;"),
        }),
    }] }).unwrap();
    let conflicting=session.project().clone();
    assert!(session.execute(session.project().revision,Command::ReferenceToElement {
        item_id:item.id,page_id:page,size_id:Some(size),rect:rect(205.,170.,135.,60.),
    }).unwrap_err().0.contains("changed after moving"));
    assert_eq!(session.project(),&conflicting);
    session.undo().unwrap();
    session.execute(session.project().revision,Command::ReferenceToElement {
        item_id:item.id,page_id:page,size_id:Some(size),rect:rect(205.,170.,135.,60.),
    }).unwrap();
    let result=session.project();
    let restored=result.pages[0].sizes[0].document_source().unwrap();
    assert!(restored.layer_index().unwrap().get(button).is_some());
    assert!(restored.html.contains("Unrelated sibling")&&restored.html.contains("Launch"));
    assert!(restored.css.contains("#167ca5")&&restored.css.contains("165px")&&restored.css.contains("120px"),"{}",restored.css);
    assert!(restored.js.contains("button action"),"{}",restored.js);
    assert_eq!(result.document_layer_notes[&size][&button].image_source.as_deref(),Some("Reference metadata"));
    assert_eq!(result.requests[0].targets,project.requests[0].targets);
    assert!(result.reference.is_empty());
    session.undo().unwrap();
    assert_eq!(session.project().pages,moved.pages);
    assert_eq!(session.project().reference,moved.reference);
    assert_eq!(session.project().requests,moved.requests);
    session.undo().unwrap();
    assert_eq!(session.project().pages,project.pages);
    assert_eq!(session.project().reference,project.reference);
    assert_eq!(session.project().requests,project.requests);
}

#[test]
fn copies_canonical_css_at_the_layout_width_without_unrelated_model_or_rules() {
    use desegnos_core::PageCode;
    let mut project=project();
    let page=page_id(&project);
    let size=base_size_id(&project);
    let card=Uuid::new_v4();
    let adjacent=Uuid::new_v4();
    project.pages[0].sizes[0].replace_file_code(Some(PageCode {
        html:format!(r#"<main><button class="cta" data-d-name="Project CTA" data-d="{card}">Download</button>
           <p data-d="{adjacent}" style="outline:7px dotted red">Keep this exact outside the copied layer</p></main>"#),
        css:".cta{color:#247381;background:conic-gradient(red,blue)} @media(min-width:700px){.cta{letter-spacing:4px}} .cta:hover{opacity:.5}".into(),
        js:String::new(),
    }.into()));
    assert!(project.has_only_document_layouts());
    let snapshot=project.clone();
    let css=desegnos_core::element_css_snippet(&project,page,size,card).unwrap();
    assert!(css.starts_with(".project-cta {"),"{css}");
    assert!(css.contains("letter-spacing: 4px;"),"{css}");
    assert!(css.contains("conic-gradient"),"{css}");
    assert!(!css.contains("dotted")&&!css.contains("opacity"),"{css}");
    assert_eq!(project,snapshot);
}
