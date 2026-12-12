use desegnos_core::{
    Appearance, CanvasTemplate, Command, ElementKind, ElementLayout, ElementMove, ElementPatch,
    ElementStyle, GeometryDelta, Project, Rect, Session, canvas_snapshot, empty_element,
};
use serde_json::{Value, json};

fn fixture(template: CanvasTemplate, legacy_overrides: bool) -> Session {
    let mut project = Project::untitled("Synthetic geometry".into(), Appearance::Light, template).unwrap();
    if legacy_overrides {
        project.schema_version = 14;
    }
    let mut session = Session::adopt(project).unwrap();
    let shape_count = 20;
    let (width, height, spacing) = if legacy_overrides {
        (320., 180., 8.)
    } else {
        (8., 8., 20.)
    };
    let elements = (0..shape_count)
        .map(|i| {
            empty_element(
                ElementKind::Box,
                Rect {
                    x: f64::from(i) * spacing,
                    y: 0.,
                    width,
                    height,
                },
            )
        })
        .collect();
    let project = session.project();
    let size_id = project.pages[0].base_size_id();
    session
        .execute(
            project.revision,
            Command::InsertElements {
                page_id: project.home_page_id,
                parent_id: None,
                index: 0,
                elements,
                picture_data_uri: None,
                size_id: Some(size_id),
            },
        )
        .unwrap();
    session
}

fn from_wire(value: &Value) -> GeometryDelta {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
fn compact_move_matches_full_history_and_rebuilds_equivalent_bounds() {
    for offset in [-12., -1., 1., 30.] {
        let mut host = fixture(CanvasTemplate::SocialImage, false);
        let start = host.project().clone();
        let page = &start.pages[0];
        let element = &page.base_size().elements[0];
        let command = Command::MoveElements {
            moves: vec![ElementMove {
                id: element.id,
                to_page_id: page.id,
                to_parent_id: None,
                index: 0,
                rect: Rect {
                    x: element.rect.x + offset,
                    ..element.rect
                },
                size_id: Some(page.sizes[0].id),
                all_sizes: false,
            }],
        };
        let mut full = Session::adopt(start.clone()).unwrap();
        let mut client = Session::adopt(start.clone()).unwrap();
        let before = host.history();
        full.execute(start.revision, command.clone()).unwrap();
        let hint = command.geometry_page();
        let delta = host
            .execute_with_geometry_delta(start.revision, command, hint)
            .unwrap()
            .expect("same-page root move should have a compact receipt");
        let wire = serde_json::to_value(&delta).unwrap();
        assert_eq!(delta.changes.len(), 1);
        client.apply_geometry_delta(from_wire(&wire)).unwrap();
        assert_eq!(client.project(), host.project());
        assert_eq!(host.project(), full.project());
        assert_eq!(host.history().position, before.position + 1);
        for size in &page.sizes {
            let mirrored = canvas_snapshot(client.project(), page.id, size.id).unwrap();
            let authoritative = canvas_snapshot(full.project(), page.id, size.id).unwrap();
            assert_eq!(mirrored.svg, authoritative.svg);
            assert_eq!(mirrored.bounds, authoritative.bounds);
        }
        let snapshot = client.project().clone();
        let history = client.history();
        assert!(client.apply_geometry_delta(from_wire(&wire)).is_err());
        assert_eq!(client.project(), &snapshot);
        assert_eq!(client.history(), history);
        host.undo().unwrap();
        full.undo().unwrap();
        assert_eq!(host.project(), full.project());
        host.redo().unwrap();
        full.redo().unwrap();
        assert_eq!(host.project(), full.project());
    }
}

#[test]
fn wrong_project_or_malformed_second_change_is_atomic() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let base = host.project().clone();
    let page = &base.pages[0];
    let command = Command::UpdateElements {
        page_id: page.id,
        patches: page.base_size().elements[..2]
            .iter()
            .map(|element| ElementPatch {
                id: element.id,
                rect: Some(Rect {
                    y: element.rect.y + 21.,
                    ..element.rect
                }),
                ..ElementPatch::default()
            })
            .collect(),
    };
    let hint = command.geometry_page();
    let delta = host
        .execute_with_geometry_delta(base.revision, command, hint)
        .unwrap()
        .unwrap();
    let reply = serde_json::to_value(delta).unwrap();
    assert_eq!(reply["changes"].as_array().unwrap().len(), 2);
    for key in [
        "wrong project",
        "wrong layout",
        "invalid rectangle",
        "duplicate",
        "invalid index",
        "wrong element",
    ] {
        let mut broken = reply.clone();
        match key {
            "wrong project" => broken["projectId"] = json!(uuid::Uuid::new_v4()),
            "wrong layout" => broken["sizeId"] = json!(uuid::Uuid::new_v4()),
            "invalid rectangle" => broken["changes"][1]["rect"]["width"] = json!(-1.0),
            "duplicate" => broken["changes"][1] = broken["changes"][0].clone(),
            "invalid index" => broken["changes"][1]["index"] = json!(99),
            _ => broken["changes"][1]["id"] = json!(uuid::Uuid::new_v4()),
        }
        let mut client = Session::adopt(base.clone()).unwrap();
        let history = client.history();
        assert!(client.apply_geometry_delta(from_wire(&broken)).is_err());
        assert_eq!(client.project(), &base, "{key}");
        assert_eq!(client.history(), history, "{key}");
    }
}

#[test]
fn sparse_layout_replacement_validates_full_element_before_applying_any_change() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let before = host.project().clone();
    let page = &before.pages[0];
    let command = Command::UpdateElements {
        page_id: page.id,
        patches: page.base_size().elements[..2]
            .iter()
            .map(|element| ElementPatch {
                id: element.id,
                style: Some(ElementStyle {
                    opacity: 0.5,
                    ..element.style.clone()
                }),
                ..ElementPatch::default()
            })
            .collect(),
    };
    let delta = host
        .execute_with_geometry_delta(before.revision, command, Some(page.id))
        .unwrap()
        .expect("sparse layout replacement");
    let wire = serde_json::to_value(delta).unwrap();
    let mut invalid = wire.clone();
    invalid["changes"][1]["element"]["style"]["opacity"] = json!(2.0);
    let mut mirror = Session::adopt(before.clone()).unwrap();
    assert!(mirror.apply_geometry_delta(from_wire(&invalid)).is_err());
    assert_eq!(mirror.project(), &before);
    mirror.apply_geometry_delta(from_wire(&wire)).unwrap();
    assert_eq!(mirror.project(), host.project());
}

#[test]
fn dense_override_receipt_roundtrips_and_matches_full_history() {
    let mut host = fixture(CanvasTemplate::Website, true);
    let start = host.project().clone();
    let page = &start.pages[0];
    let element = &page.elements[0];
    let command = Command::UpdateElements {
        page_id: page.id,
        patches: vec![ElementPatch {
            id: element.id,
            rect: Some(Rect {
                x: element.rect.x + 8.,
                ..element.rect
            }),
            ..ElementPatch::default()
        }],
    };
    let mut full = Session::adopt(start.clone()).unwrap();
    let history_before = (host.history().position, full.history().position);
    full.execute(start.revision, command.clone()).unwrap();
    let hint = command.geometry_page();
    let delta = host
        .execute_with_geometry_delta(start.revision, command, hint)
        .unwrap()
        .expect("a broad reflow should use the dense receipt");
    let wire = serde_json::to_value(&delta).unwrap();
    assert!(wire.get("dense").is_some());
    let changes = wire["changes"].as_array().unwrap();
    assert!(changes.iter().any(|change| {
        change.get("element").is_none()
            && change["overrides"]
                .as_array()
                .is_some_and(|overrides| !overrides.is_empty())
    }));
    assert_eq!(host.project(), full.project());
    assert_eq!(host.history().position - history_before.0, full.history().position - history_before.1);
    let mut mirror = Session::adopt(start.clone()).unwrap();
    mirror.apply_geometry_delta(from_wire(&wire)).unwrap();
    assert_eq!(
        serde_json::to_vec(mirror.project()).unwrap(),
        serde_json::to_vec(full.project()).unwrap()
    );

    let snapshot = mirror.project().clone();
    let history = mirror.history();
    assert!(mirror.apply_geometry_delta(from_wire(&wire)).is_err());
    assert_eq!(mirror.project(), &snapshot);
    assert_eq!(mirror.history(), history);

    let edited = host.project().clone();
    let mut restored = Session::adopt(start.clone()).unwrap();
    restored.restore(edited.clone()).unwrap();
    assert!(restored.undo_with_geometry_delta().unwrap().is_none());
    let mut expected_restore = start.clone();
    expected_restore.revision = restored.project().revision;
    assert_eq!(serde_json::to_vec(restored.project()).unwrap(), serde_json::to_vec(&expected_restore).unwrap());
    assert!(restored.redo_with_geometry_delta().unwrap().is_none());
    expected_restore = edited.clone();
    expected_restore.revision = restored.project().revision;
    assert_eq!(serde_json::to_vec(restored.project()).unwrap(), serde_json::to_vec(&expected_restore).unwrap());

    let undo = host
        .undo_with_geometry_delta()
        .unwrap()
        .expect("the dense snapshot step should have a compact undo receipt");
    let undo_wire = serde_json::to_value(&undo).unwrap();
    assert!(undo_wire.get("dense").is_some());
    assert_eq!(undo.previous_revision, edited.revision);
    assert_eq!(undo.revision, edited.revision + 1);
    let mut expected = start.clone();
    expected.revision = undo.revision;
    assert_eq!(
        serde_json::to_vec(host.project()).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    mirror.apply_geometry_delta(from_wire(&undo_wire)).unwrap();
    assert_eq!(
        serde_json::to_vec(mirror.project()).unwrap(),
        serde_json::to_vec(host.project()).unwrap()
    );
    assert!(mirror.apply_geometry_delta(from_wire(&undo_wire)).is_err());
    assert_eq!(mirror.project(), host.project());

    let redo = host
        .redo_with_geometry_delta()
        .unwrap()
        .expect("the dense snapshot step should have a compact redo receipt");
    let redo_wire = serde_json::to_value(&redo).unwrap();
    assert!(redo_wire.get("dense").is_some());
    assert_eq!(redo.previous_revision, undo.revision);
    assert_eq!(redo.revision, undo.revision + 1);
    let mut expected = edited;
    expected.revision = redo.revision;
    assert_eq!(
        serde_json::to_vec(host.project()).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    mirror.apply_geometry_delta(from_wire(&redo_wire)).unwrap();
    assert_eq!(
        serde_json::to_vec(mirror.project()).unwrap(),
        serde_json::to_vec(host.project()).unwrap()
    );
    assert!(mirror.apply_geometry_delta(from_wire(&redo_wire)).is_err());
    assert_eq!(mirror.project(), host.project());

    let roots: Vec<usize> = changes
        .iter()
        .enumerate()
        .filter(|(_, change)| change.get("element").is_none())
        .map(|(index, _)| index)
        .collect();
    assert!(roots.len() > 1);
    for fault in ["duplicate root", "duplicate override", "wrong size", "mixed shapes"] {
        let mut broken = wire.clone();
        let target = roots[1];
        match fault {
            "duplicate root" => broken["changes"][target] = changes[roots[0]].clone(),
            "duplicate override" => {
                let overrides = broken["changes"][target]["overrides"].as_array_mut().unwrap();
                overrides.push(overrides[0].clone());
            }
            "wrong size" => broken["changes"][target]["overrides"][0]["size_id"] = json!(uuid::Uuid::new_v4()),
            _ => broken["changes"][target]["element"] = serde_json::to_value(&page.elements[0]).unwrap(),
        }
        let mut duplicate = Session::adopt(start.clone()).unwrap();
        let before = serde_json::to_vec(duplicate.project()).unwrap();
        let duplicate_history = duplicate.history();
        assert!(duplicate.apply_geometry_delta(from_wire(&broken)).is_err(), "{fault}");
        assert_eq!(serde_json::to_vec(duplicate.project()).unwrap(), before, "{fault}");
        assert_eq!(duplicate.history(), duplicate_history, "{fault}");
    }
}

#[test]
fn dense_style_and_layout_option_flips_use_lossless_replacement() {
    let mut host = fixture(CanvasTemplate::Website, true);
    let start = host.project().clone();
    let page = &start.pages[0];
    let size_id = page.sizes[1].id;
    let page_id = page.id;
    let patches = page
        .elements
        .iter()
        .map(|element| ElementPatch {
            id: element.id,
            style: Some(ElementStyle {
                flip_x: !element.style.flip_x,
                ..element.style.clone()
            }),
            layout: Some(ElementLayout::Free),
            size_id: Some(size_id),
            ..ElementPatch::default()
        })
        .collect();
    let command = Command::UpdateElements { page_id, patches };
    let mut full = Session::adopt(start.clone()).unwrap();
    full.execute(start.revision, command.clone()).unwrap();
    let delta = host
        .execute_with_geometry_delta(start.revision, command, Some(page_id))
        .unwrap()
        .expect("the override-only edit should use the dense receipt");
    let wire = serde_json::to_value(&delta).unwrap();
    assert!(wire.get("dense").is_some());
    assert!(wire["changes"].as_array().unwrap().iter().any(|change| {
        change["overrides"].as_array().is_some_and(|overrides| {
            overrides.iter().any(|over| {
                over.get("replace").is_some_and(|value| !value.is_null())
            })
        })
    }));
    let mut mirror = Session::adopt(start).unwrap();
    mirror.apply_geometry_delta(from_wire(&wire)).unwrap();
    assert_eq!(mirror.project(), full.project());
}

#[test]
fn signed_zero_move_keeps_bytes_equal_to_authoritative_reply() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let before = host.project().clone();
    let page = &before.pages[0];
    let element = &page.base_size().elements[0];
    assert_eq!(element.rect.x.to_bits(), 0.0f64.to_bits());
    let command = Command::UpdateElements {
        page_id: page.id,
        patches: vec![ElementPatch {
            id: element.id,
            rect: Some(Rect {
                x: -0.0,
                ..element.rect
            }),
            ..ElementPatch::default()
        }],
    };
    let hint = command.geometry_page();
    let delta = host
        .execute_with_geometry_delta(before.revision, command, hint)
        .unwrap()
        .unwrap();
    assert_eq!(delta.changes.len(), 1);
    let wire = serde_json::to_value(delta).unwrap();
    let mut mirror = Session::adopt(before).unwrap();
    mirror.apply_geometry_delta(from_wire(&wire)).unwrap();
    assert_eq!(
        host.project().pages[0].base_size().elements[0].rect.x.to_bits(),
        (-0.0f64).to_bits()
    );
    assert_eq!(
        serde_json::to_vec(mirror.project()).unwrap(),
        serde_json::to_vec(host.project()).unwrap()
    );
}

#[test]
fn compact_undo_and_redo_match_the_authoritative_revisions() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let start = host.project().clone();
    let page = &start.pages[0];
    let element = &page.base_size().elements[0];
    let command = Command::MoveElements {
        moves: vec![ElementMove {
            id: element.id,
            to_page_id: page.id,
            to_parent_id: None,
            index: 0,
            rect: Rect {
                x: element.rect.x + 12.,
                ..element.rect
            },
            size_id: Some(page.sizes[0].id),
            all_sizes: false,
        }],
    };
    let hint = command.geometry_page();
    let moved = host
        .execute_with_geometry_delta(start.revision, command, hint)
        .unwrap()
        .expect("compact move");
    let moved_project = host.project().clone();
    let mut mirror = Session::adopt(start.clone()).unwrap();
    mirror
        .apply_geometry_delta(from_wire(&serde_json::to_value(&moved).unwrap()))
        .unwrap();
    assert_eq!(mirror.project(), &moved_project);

    let undo = host
        .undo_with_geometry_delta()
        .unwrap()
        .expect("journal step has a compact undo receipt");
    assert_eq!(undo.previous_revision, moved_project.revision);
    assert_eq!(undo.revision, moved_project.revision + 1);
    assert_eq!(undo.changes.len(), 1);
    let mut expected = start.clone();
    expected.revision = undo.revision;
    assert_eq!(serde_json::to_vec(host.project()).unwrap(), serde_json::to_vec(&expected).unwrap());
    let undo_wire = from_wire(&serde_json::to_value(&undo).unwrap());
    mirror.apply_geometry_delta(undo_wire).unwrap();
    assert_eq!(mirror.project(), host.project());

    let undone = host.project().clone();
    let stale = serde_json::to_value(&undo).unwrap();
    assert!(mirror.apply_geometry_delta(from_wire(&stale)).is_err());
    assert_eq!(mirror.project(), host.project());

    let redo = host
        .redo_with_geometry_delta()
        .unwrap()
        .expect("journal step has a compact redo receipt");
    assert_eq!(redo.previous_revision, undone.revision);
    assert_eq!(redo.revision, undone.revision + 1);
    let mut expected = moved_project;
    expected.revision = redo.revision;
    assert_eq!(serde_json::to_vec(host.project()).unwrap(), serde_json::to_vec(&expected).unwrap());
    mirror
        .apply_geometry_delta(from_wire(&serde_json::to_value(&redo).unwrap()))
        .unwrap();
    assert_eq!(mirror.project(), host.project());
}

#[test]
fn zero_geometry_change_still_gets_an_exact_empty_receipt() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let before = host.project().clone();
    let page = &before.pages[0];
    let element = &page.base_size().elements[0];
    let command = Command::UpdateElements {
        page_id: page.id,
        patches: vec![ElementPatch {
            id: element.id,
            rect: Some(element.rect),
            ..ElementPatch::default()
        }],
    };
    let hint = command.geometry_page();
    let delta = host
        .execute_with_geometry_delta(before.revision, command, hint)
        .unwrap()
        .expect("an exact no-op is a committed history step");
    assert!(delta.changes.is_empty());
    let undo = host
        .undo_with_geometry_delta()
        .unwrap()
        .expect("the no-op step still has an exact empty receipt");
    assert!(undo.changes.is_empty());
    assert_eq!(host.project().revision, before.revision + 2);
    assert_eq!(
        serde_json::to_vec(host.project()).unwrap(),
        serde_json::to_vec(&Project {
            revision: before.revision + 2,
            ..before
        })
        .unwrap()
    );
}

#[test]
fn snapshot_steps_keep_the_full_history_fallback_inside_mixed_history() {
    let mut host = fixture(CanvasTemplate::SocialImage, false);
    let start = host.project().clone();
    let page = &start.pages[0];
    let element = &page.base_size().elements[0];
    let move_command = Command::MoveElements {
        moves: vec![ElementMove {
            id: element.id,
            to_page_id: page.id,
            to_parent_id: None,
            index: 0,
            rect: Rect {
                y: element.rect.y + 10.,
                ..element.rect
            },
            size_id: Some(page.sizes[0].id),
            all_sizes: false,
        }],
    };
    let hint = move_command.geometry_page();
    host.execute_with_geometry_delta(start.revision, move_command, hint)
        .unwrap()
        .expect("compact move");
    host.execute(
        host.project().revision,
        Command::RenameProject {
            name: "Renamed".into(),
        },
    )
    .unwrap();
    assert!(
        host.undo_with_geometry_delta().unwrap().is_none(),
        "a snapshot step must publish the full project"
    );
    assert_eq!(host.project().name, start.name);
    assert!(
        host.undo_with_geometry_delta().unwrap().is_some(),
        "the mixed history continues with its compact step"
    );
    let mut expected = start.clone();
    expected.revision = host.project().revision;
    assert_eq!(serde_json::to_vec(host.project()).unwrap(), serde_json::to_vec(&expected).unwrap());
}

#[test]
fn multi_page_snapshot_changes_keep_the_full_history_fallback() {
    let mut host = fixture(CanvasTemplate::SlideDeck, false);
    let start = host.project().clone();
    let source = &start.pages[0];
    let target = &start.pages[1];
    let element = &source.base_size().elements[0];
    let command = Command::MoveElements {
        moves: vec![ElementMove {
            id: element.id,
            to_page_id: target.id,
            to_parent_id: None,
            index: 0,
            rect: element.rect,
            size_id: Some(target.sizes[0].id),
            all_sizes: false,
        }],
    };
    host.execute(start.revision, command).unwrap();
    assert!(start.pages[0].base_size().elements.len() > 1 && start.pages[1].base_size().elements.is_empty());
    assert!(
        host.undo_with_geometry_delta().unwrap().is_none(),
        "a change spanning two pages must publish the full project"
    );
    let mut expected = start.clone();
    expected.revision = host.project().revision;
    assert_eq!(serde_json::to_vec(host.project()).unwrap(), serde_json::to_vec(&expected).unwrap());
}
