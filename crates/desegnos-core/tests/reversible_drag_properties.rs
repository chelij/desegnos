use desegnos_core::{
    Appearance, CanvasTemplate, Command, DossierTarget, ElementKind, ElementMove, ElementPatch,
    GenerationApplicationStatus, GenerationDossier, GeometryDelta, Project, Rect, Session,
    empty_element,
};
use uuid::Uuid;

fn base_project() -> (Project, Uuid, Uuid, Vec<Uuid>) {
    let project = Project::untitled(
        "Drag parity".into(),
        Appearance::Light,
        CanvasTemplate::SocialImage,
    )
    .unwrap();
    let page_id = project.home_page_id;
    let size_id = project.page(page_id).unwrap().base_size_id();
    let elements: Vec<_> = (0..4)
        .map(|index| {
            empty_element(
                ElementKind::Box,
                Rect {
                    x: f64::from(index) * 120.0,
                    y: 40.0,
                    width: 100.0,
                    height: 80.0,
                },
            )
        })
        .collect();
    let ids = elements.iter().map(|element| element.id).collect();
    let project = project
        .apply(
            project.revision,
            Command::InsertElements {
                page_id,
                parent_id: None,
                index: 0,
                elements,
                picture_data_uri: None,
                size_id: Some(size_id),
            },
        )
        .unwrap();
    (project, page_id, size_id, ids)
}

fn serialize(project: &Project) -> Vec<u8> {
    serde_json::to_vec(project).unwrap()
}

fn assert_parity(incremental: &Session, full: &Session, context: &str) {
    assert_eq!(
        incremental.project().revision,
        full.project().revision,
        "{context}"
    );
    assert_eq!(
        serialize(incremental.project()),
        serialize(full.project()),
        "{context}"
    );
    let a = incremental.history();
    let b = full.history();
    assert_eq!(
        (a.start, a.position, a.end, a.version),
        (b.start, b.position, b.end, b.version),
        "{context}"
    );
    assert_eq!(incremental.can_undo(), full.can_undo(), "{context}");
    assert_eq!(incremental.can_redo(), full.can_redo(), "{context}");
    let a: Vec<_> = incremental
        .history_entries()
        .iter()
        .map(|entry| (&entry.label, entry.position))
        .collect();
    let b: Vec<_> = full
        .history_entries()
        .iter()
        .map(|entry| (&entry.label, entry.position))
        .collect();
    assert_eq!(a, b, "{context}");
}

#[test]
fn incremental_drag_and_full_edit_stay_equal_through_mixed_undo_redo() {
    let (base, page_id, size_id, ids) = base_project();
    let mut incremental = Session::adopt(base.clone()).unwrap();
    let mut full = Session::adopt(base).unwrap();
    let mut sequence = 0x9e37_79b9_u64;
    let xs = [0.0, -0.0, 12.5, -8.0, 300.0, -0.0, 55.25];
    for step in 0..160 {
        sequence = sequence.wrapping_mul(6364136223846793005).wrapping_add(1);
        let action = sequence % 8;
        let context = format!("step={step}, action={action}");
        match action {
            0..=4 => {
                let id = ids[(sequence as usize / 8) % ids.len()];
                let x = xs[(sequence as usize / 3) % xs.len()];
                let revision = incremental.project().revision;
                let current = incremental.project().element(id).unwrap().1.rect;
                let rect = Rect { x, ..current };
                let style = incremental.project().element(id).unwrap().1.style.clone();
                let narrow = Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id,
                        size_id: Some(size_id),
                        rect: Some(rect),
                        ..ElementPatch::default()
                    }],
                };
                let wide = Command::UpdateElements {
                    page_id,
                    patches: vec![ElementPatch {
                        id,
                        size_id: Some(size_id),
                        rect: Some(rect),
                        style: Some(style),
                        ..ElementPatch::default()
                    }],
                };
                incremental.execute(revision, narrow).unwrap();
                full.execute(revision, wide).unwrap();
            }
            5 => {
                let revision = incremental.project().revision;
                let name = format!("  Drag {step}  ");
                incremental
                    .execute(revision, Command::RenameProject { name: name.clone() })
                    .unwrap();
                full.execute(revision, Command::RenameProject { name })
                    .unwrap();
            }
            6 => {
                let undo_a = incremental.undo();
                let undo_b = full.undo();
                assert_eq!(undo_a.is_ok(), undo_b.is_ok(), "{context}");
            }
            _ => {
                let redo_a = incremental.redo();
                let redo_b = full.redo();
                assert_eq!(redo_a.is_ok(), redo_b.is_ok(), "{context}");
            }
        }
        assert_parity(&incremental, &full, &context);
    }
}

#[test]
fn signed_zero_survives_journal_delta_and_undo_redo() {
    let (base, page_id, size_id, ids) = base_project();
    let id = ids[0];
    assert_eq!(
        base.element(id).unwrap().1.rect.x.to_bits(),
        0.0_f64.to_bits()
    );
    let mut journal = Session::adopt(base.clone()).unwrap();
    let mut full = Session::adopt(base.clone()).unwrap();
    let revision = base.revision;
    let style = base.element(id).unwrap().1.style.clone();
    let narrow = Command::UpdateElements {
        page_id,
        patches: vec![ElementPatch {
            id,
            size_id: Some(size_id),
            rect: Some(Rect {
                x: -0.0,
                ..base.element(id).unwrap().1.rect
            }),
            ..ElementPatch::default()
        }],
    };
    let wide = Command::UpdateElements {
        page_id,
        patches: vec![ElementPatch {
            id,
            size_id: Some(size_id),
            rect: Some(Rect {
                x: -0.0,
                ..base.element(id).unwrap().1.rect
            }),
            style: Some(style),
            ..ElementPatch::default()
        }],
    };
    let delta = journal
        .execute_with_geometry_delta(revision, narrow, Some(page_id))
        .unwrap()
        .expect("the journaled drag should emit its single-layer receipt");
    let full_delta = full
        .execute_with_geometry_delta(revision, wide, Some(page_id))
        .unwrap()
        .expect("the authoritative full edit should emit a full-root receipt");
    assert_eq!(
        journal.project().element(id).unwrap().1.rect.x.to_bits(),
        (-0.0_f64).to_bits()
    );
    assert_parity(&journal, &full, "after signed-zero move");
    assert_eq!(delta.changes.len(), 1);
    assert_eq!(full_delta.changes.len(), 1);
    let compact = serde_json::to_value(&delta).unwrap();
    let replacement = serde_json::to_value(&full_delta).unwrap();
    assert_eq!(
        compact["changes"][0]["id"],
        serde_json::to_value(id).unwrap()
    );
    assert!(compact["changes"][0].get("element").is_none());
    assert_eq!(
        replacement["changes"][0]["element"]["id"],
        compact["changes"][0]["id"]
    );
    for x in [
        &compact["changes"][0]["rect"]["x"],
        &replacement["changes"][0]["element"]["rect"]["x"],
    ] {
        assert_eq!(x.as_f64().unwrap().to_bits(), (-0.0_f64).to_bits());
    }
    for wire in [compact, replacement] {
        assert_eq!(wire["sizeId"], serde_json::to_value(size_id).unwrap());
        let mut mirror = Session::adopt(base.clone()).unwrap();
        let receipt: GeometryDelta = serde_json::from_value(wire).unwrap();
        mirror.apply_geometry_delta(receipt).unwrap();
        assert_eq!(serialize(mirror.project()), serialize(journal.project()));
    }

    journal.undo().unwrap();
    full.undo().unwrap();
    assert_eq!(
        journal.project().element(id).unwrap().1.rect.x.to_bits(),
        0.0_f64.to_bits()
    );
    assert_parity(&journal, &full, "after undo");
    journal.redo().unwrap();
    full.redo().unwrap();
    assert_eq!(
        journal.project().element(id).unwrap().1.rect.x.to_bits(),
        (-0.0_f64).to_bits()
    );
    assert_parity(&journal, &full, "after redo");
}

#[test]
fn single_layer_move_matches_project_apply_and_undoes_to_the_original_bytes() {
    let (base, page_id, size_id, ids) = base_project();
    let id = ids[1];
    let element = base.element(id).unwrap().1;
    let command = Command::MoveElements {
        moves: vec![ElementMove {
            id,
            to_page_id: page_id,
            to_parent_id: None,
            index: 1,
            rect: Rect {
                x: element.rect.x - 24.0,
                y: element.rect.y + 9.0,
                ..element.rect
            },
            size_id: Some(size_id),
            all_sizes: false,
        }],
    };
    let expected = base.apply(base.revision, command.clone()).unwrap();
    let mut session = Session::adopt(base.clone()).unwrap();
    let delta = session
        .execute_with_geometry_delta(base.revision, command, Some(page_id))
        .unwrap()
        .expect("same-page root move should stay on the guarded path");
    assert_eq!(serialize(session.project()), serialize(&expected));
    assert_eq!(delta.changes.len(), 1);
    let moved_revision = session.project().revision;
    session.undo().unwrap();
    assert_eq!(session.project().revision, moved_revision + 1);
    let mut undone = base.clone();
    undone.revision = session.project().revision;
    assert_eq!(serialize(session.project()), serialize(&undone));
    let undone_revision = session.project().revision;
    session.redo().unwrap();
    assert_eq!(session.project().revision, undone_revision + 1);
    let mut redone = expected;
    redone.revision = session.project().revision;
    assert_eq!(serialize(session.project()), serialize(&redone));
}

fn generation_project() -> (Project, Uuid, Uuid, Vec<Uuid>, GenerationDossier) {
    let (mut project, page_id, size_id, ids) = base_project();
    let job_id = Uuid::new_v4();
    let dossier = GenerationDossier {
        job_id,
        attempt_ordinal: 1,
        base_revision: project.revision,
        recorded_at_revision: project.revision,
        requirements_sha256: "a".repeat(64),
        candidate_sha256: "b".repeat(64),
        summary: "Filled a frame".into(),
        targets: vec![DossierTarget {
            page_id,
            element_id: ids[0],
        }],
        decision_proposals: vec![],
        criticism: vec![],
        application_status: GenerationApplicationStatus::Applied,
        applied_at_revision: Some(project.revision),
        accepted_decision_indices: vec![],
    };
    project.applied_job_ids = vec![job_id];
    project.latest_generation = Some(dossier.clone());
    (project, page_id, size_id, ids, dossier)
}

#[test]
fn reversible_moves_keep_revisions_monotonic_through_undo_and_redo() {
    let (base, page_id, size_id, ids) = base_project();
    let mut session = Session::adopt(base).unwrap();
    let mut sequence = 0x2545_f491_4f6c_dd1d_u64;
    for step in 0..64 {
        sequence = sequence
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let id = ids[(sequence as usize >> 32) % ids.len()];
        let before = session.project().clone();
        let current = before.element(id).unwrap().1.rect;
        let index = before
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .elements
            .iter()
            .position(|element| element.id == id)
            .unwrap();
        let command = Command::MoveElements {
            moves: vec![ElementMove {
                id,
                to_page_id: page_id,
                to_parent_id: None,
                index,
                rect: Rect {
                    x: current.x + ((sequence >> 16) % 77) as f64 - 38.0,
                    y: current.y + ((sequence >> 8) % 41) as f64 - 20.0,
                    ..current
                },
                size_id: Some(size_id),
                all_sizes: false,
            }],
        };
        let revision = before.revision;
        let expected = before.apply(revision, command.clone()).unwrap();
        session.execute(revision, command).unwrap();
        assert_eq!(session.project().revision, revision + 1, "step {step}");
        assert_eq!(
            serialize(session.project()),
            serialize(&expected),
            "step {step}"
        );

        let moved_revision = session.project().revision;
        session.undo().unwrap();
        assert_eq!(
            session.project().revision,
            moved_revision + 1,
            "undo step {step}"
        );
        let mut undone = before;
        undone.revision = session.project().revision;
        assert_eq!(
            serialize(session.project()),
            serialize(&undone),
            "undo step {step}"
        );

        let undone_revision = session.project().revision;
        session.redo().unwrap();
        assert_eq!(
            session.project().revision,
            undone_revision + 1,
            "redo step {step}"
        );
        let mut redone = expected;
        redone.revision = session.project().revision;
        assert_eq!(
            serialize(session.project()),
            serialize(&redone),
            "redo step {step}"
        );
    }
}

#[test]
fn generation_metadata_survives_reversible_history_traversal() {
    let (base, page_id, size_id, ids, dossier) = generation_project();
    let mut session = Session::adopt(base).unwrap();
    let mut sequence = 0x9e37_79b9_7f4a_7c15_u64;
    for step in 0..48 {
        sequence = sequence
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let id = ids[(sequence as usize >> 32) % ids.len()];
        let current = session.project().element(id).unwrap().1.rect;
        let command = Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id,
                size_id: Some(size_id),
                rect: Some(Rect {
                    x: current.x + ((sequence >> 24) % 53) as f64 - 26.0,
                    ..current
                }),
                ..ElementPatch::default()
            }],
        };
        let revision = session.project().revision;
        session.execute(revision, command).unwrap();
        assert_eq!(session.project().revision, revision + 1, "step {step}");
        assert_eq!(session.project().latest_generation.as_ref(), Some(&dossier));
        assert_eq!(session.project().applied_job_ids, vec![dossier.job_id]);

        let moved_revision = session.project().revision;
        session.undo().unwrap();
        assert_eq!(
            session.project().revision,
            moved_revision + 1,
            "undo step {step}"
        );
        assert_eq!(session.project().latest_generation.as_ref(), Some(&dossier));
        assert_eq!(session.project().applied_job_ids, vec![dossier.job_id]);

        let undone_revision = session.project().revision;
        session.redo().unwrap();
        assert_eq!(
            session.project().revision,
            undone_revision + 1,
            "redo step {step}"
        );
        assert_eq!(session.project().latest_generation.as_ref(), Some(&dossier));
        assert_eq!(session.project().applied_job_ids, vec![dossier.job_id]);
    }
}
