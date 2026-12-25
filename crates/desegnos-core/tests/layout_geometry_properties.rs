use desegnos_core::{
    Appearance, CanvasTemplate, Command, ElementKind, ElementMove, ElementPatch, Project, Rect,
    Session, SizingMode, empty_element,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn fixture(overlap: bool, count: usize) -> (Project, Uuid, Vec<Uuid>) {
    let mut project = Project::untitled(
        "Compact layout history".into(),
        Appearance::Light,
        CanvasTemplate::Website,
    )
    .unwrap();
    let page_id = project.home_page_id;
    let size_id = project.page(page_id).unwrap().base_size_id();
    let (width, height, spacing) = if overlap {
        (320., 180., 8.)
    } else {
        (8., 8., 20.)
    };
    let elements: Vec<_> = (0..count)
        .map(|index| {
            empty_element(
                ElementKind::Box,
                Rect {
                    x: (index % 30) as f64 * spacing,
                    y: (index / 30) as f64 * spacing,
                    width,
                    height,
                },
            )
        })
        .collect();
    let ids = elements.iter().map(|element| element.id).collect();
    project = project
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
    (project, page_id, ids)
}

fn move_command(project: &Project, page_id: Uuid, id: Uuid, dx: f64) -> Command {
    let page = project.page(page_id).unwrap();
    let index = page
        .base_size()
        .elements()
        .iter()
        .position(|element| element.id == id)
        .unwrap();
    let rect = page.base_size().elements()[index].rect;
    Command::MoveElements {
        moves: vec![ElementMove {
            id,
            to_page_id: page_id,
            to_parent_id: None,
            index,
            rect: Rect {
                x: rect.x + dx,
                ..rect
            },
            size_id: Some(page.base_size_id()),
        }],
    }
}

fn assert_history_parity(a: &Session, b: &Session, context: &str) {
    let (a, b) = (a.history(), b.history());
    assert_eq!(
        (a.start, a.position, a.end, a.version),
        (b.start, b.position, b.end, b.version),
        "{context}"
    );
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

#[test]
fn layout_geometry_history_matches_the_full_oracle_through_consecutive_edits() {
    for overlap in [false, true] {
        let (base, page_id, ids) = fixture(overlap, 20);
        let mut incremental = Session::adopt(base.clone()).unwrap();
        let mut full = Session::adopt(base.clone()).unwrap();
        let hint = Some(page_id);

        let command = move_command(
            incremental.project(),
            page_id,
            ids[7],
            if overlap { 8. } else { 4. },
        );
        let expected = base.apply(base.revision, command.clone()).unwrap();
        let compact = incremental
            .execute_with_geometry_delta(base.revision, command.clone(), hint)
            .unwrap();
        let authoritative = full
            .execute_with_geometry_delta(base.revision, command.clone(), hint)
            .unwrap();
        assert_eq!(
            serde_json::to_value(&compact).unwrap(),
            serde_json::to_value(&authoritative).unwrap(),
            "overlap={overlap}, first receipt"
        );
        assert_eq!(incremental.project(), &expected, "overlap={overlap}");
        assert_eq!(incremental.project(), full.project(), "overlap={overlap}");
        assert_history_parity(&incremental, &full, "first edit");
        assert_eq!(
            incremental.last_work().project_clones,
            0,
            "overlap cannot force layout propagation"
        );
        assert_eq!(incremental.last_work().changed_layers, 1);
        for (before, after) in base.pages[0].sizes[1..]
            .iter()
            .zip(&incremental.project().pages[0].sizes[1..])
        {
            assert!(before.elements().ptr_eq(&after.elements()));
            assert_eq!(
                serde_json::to_vec(before).unwrap(),
                serde_json::to_vec(after).unwrap()
            );
        }

        let command = move_command(
            incremental.project(),
            page_id,
            ids[8],
            if overlap { 8. } else { -3. },
        );
        let revision = incremental.project().revision;
        let expected = incremental
            .project()
            .apply(revision, command.clone())
            .unwrap();
        let compact = incremental
            .execute_with_geometry_delta(revision, command.clone(), hint)
            .unwrap();
        let authoritative = full
            .execute_with_geometry_delta(revision, command.clone(), hint)
            .unwrap();
        assert_eq!(
            serde_json::to_value(&compact).unwrap(),
            serde_json::to_value(&authoritative).unwrap(),
            "overlap={overlap}, consecutive receipt"
        );
        assert_eq!(incremental.project(), &expected, "overlap={overlap}");
        assert_eq!(incremental.project(), full.project(), "overlap={overlap}");
        assert_history_parity(&incremental, &full, "consecutive edit");

        let stale = base.revision;
        let snapshot = incremental.project().clone();
        let history = incremental.history();
        let stale_command = move_command(incremental.project(), page_id, ids[9], 1.);
        assert!(incremental.execute(stale, stale_command).is_err());
        assert_eq!(incremental.project(), &snapshot);
        assert_eq!(incremental.history(), history);

        for step in 0..2 {
            incremental.undo().unwrap();
            full.undo().unwrap();
            assert_eq!(
                serde_json::to_vec(incremental.project()).unwrap(),
                serde_json::to_vec(full.project()).unwrap(),
                "overlap={overlap}, undo {step}"
            );
            assert_history_parity(&incremental, &full, "undo");
        }
        for step in 0..2 {
            incremental.redo().unwrap();
            full.redo().unwrap();
            assert_eq!(
                serde_json::to_vec(incremental.project()).unwrap(),
                serde_json::to_vec(full.project()).unwrap(),
                "overlap={overlap}, redo {step}"
            );
            assert_history_parity(&incremental, &full, "redo");
        }
    }
}

#[test]
fn nested_or_fit_layout_edits_stay_on_the_full_validation_path() {
    for nested in [false, true] {
        let (mut base, page_id, ids) = fixture(false, 20);
        let (id, size_id) = {
            let size = &mut base.pages[0].sizes[0];
            if nested {
                let element = empty_element(
                    ElementKind::Box,
                    Rect {
                        x: 12.,
                        y: -0.0,
                        width: 4.,
                        height: 4.,
                    },
                );
                let id = element.id;
                size.legacy_elements_mut()[3].children.push(element);
                (id, size.id)
            } else {
                size.legacy_elements_mut()[0].style.sizing.width = SizingMode::Fit;
                (ids[7], size.id)
            }
        };
        let rect = base.element(id).unwrap().1.rect;
        let mut session = Session::adopt(base.clone()).unwrap();
        let command = Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id,
                size_id: Some(size_id),
                rect: Some(Rect {
                    x: -0.0,
                    y: rect.y + 4.0,
                    ..rect
                }),
                ..Default::default()
            }],
        };
        let expected = base.apply(base.revision, command.clone()).unwrap();
        session
            .execute(base.revision, command)
            .expect("a full validated fallback still applies the edit");
        assert_eq!(session.last_work().project_clones, 1);
        assert_eq!(
            serde_json::to_vec(session.project()).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        session.undo().unwrap();
        base.revision = session.project().revision;
        assert_eq!(
            serde_json::to_vec(session.project()).unwrap(),
            serde_json::to_vec(&base).unwrap()
        );
    }
}

#[test]
fn malformed_patch_rolls_back_without_mutating_the_document() {
    let (base, page_id, ids) = fixture(false, 20);
    let mut session = Session::adopt(base.clone()).unwrap();
    let snapshot = session.project().clone();
    let history = session.history();
    let command = Command::UpdateElements {
        page_id,
        patches: vec![ElementPatch {
            id: ids[4],
            rect: Some(Rect {
                x: -10.,
                y: 0.,
                width: -1.,
                height: 8.,
            }),
            ..ElementPatch::default()
        }],
    };
    assert!(session.execute(base.revision, command).is_err());
    assert_eq!(session.project(), &snapshot);
    assert_eq!(session.history(), history);
    assert!(!session.can_undo());
}

#[test]
#[ignore = "timing check; run explicitly on an idle machine"]
fn layout_geometry_timing_on_1000_spaced_boxes() {
    let (base, page_id, ids) = fixture(false, 1000);
    let mut incremental = Session::adopt(base.clone()).unwrap();
    let mut full = base;
    let mut incremental_samples = Vec::new();
    let mut full_samples = Vec::new();
    for step in 0..8 {
        let id = ids[40 + step * 7];
        let command = move_command(
            incremental.project(),
            page_id,
            id,
            if step % 2 == 0 { 4. } else { -4. },
        );
        let revision = incremental.project().revision;
        let start = Instant::now();
        incremental
            .execute_with_geometry_delta(revision, command.clone(), Some(page_id))
            .unwrap();
        incremental_samples.push(start.elapsed());
        let full_command = move_command(&full, page_id, id, if step % 2 == 0 { 4. } else { -4. });
        let start = Instant::now();
        full = full.apply(revision, full_command).unwrap();
        full_samples.push(start.elapsed());
        assert_eq!(incremental.project(), &full);
    }
    assert_eq!(incremental.last_work().project_clones, 0);
    assert_eq!(incremental.last_work().changed_layers, 1);
    println!(
        "1000 spaced roots: compact median {:?}, full median {:?}, changed layers {}",
        median(incremental_samples),
        median(full_samples),
        incremental.last_work().changed_layers,
    );
}

#[test]
fn work_counter_reports_layout_geometry_without_a_clone() {
    let (base, page_id, ids) = fixture(false, 8);
    let mut session = Session::adopt(base.clone()).unwrap();
    let work = session.last_work();
    assert_eq!(work, desegnos_core::ExecutionWork::default());
    let command = move_command(&base, page_id, ids[2], 4.);
    session.execute(base.revision, command).unwrap();
    let work = session.last_work();
    assert_eq!(work.project_clones, 0);
    assert_eq!(work.changed_layers, 1);
}

#[test]
fn layout_geometry_undo_and_redo_return_exact_receipts() {
    let (base, page_id, ids) = fixture(false, 20);
    let mut session = Session::adopt(base.clone()).unwrap();
    let command = move_command(&base, page_id, ids[7], 4.);
    let delta = session
        .execute_with_geometry_delta(base.revision, command, Some(page_id))
        .unwrap()
        .expect("spaced horizontal move has a compact receipt");
    let moved = session.project().clone();
    let mut mirror = Session::adopt(base.clone()).unwrap();
    let wire = serde_json::to_value(&delta).unwrap();
    mirror
        .apply_geometry_delta(serde_json::from_value(wire).unwrap())
        .unwrap();
    assert_eq!(mirror.project(), &moved);

    let undo = session
        .undo_with_geometry_delta()
        .unwrap()
        .expect("unchanged heights keep the compact undo receipt");
    assert!(!undo.changes.is_empty());
    let undone = session.project().clone();
    mirror
        .apply_geometry_delta(serde_json::from_value(serde_json::to_value(&undo).unwrap()).unwrap())
        .unwrap();
    assert_eq!(mirror.project(), &undone);
    assert_eq!(
        serde_json::to_vec(&undone).unwrap(),
        serde_json::to_vec(&Project {
            revision: undone.revision,
            ..base
        })
        .unwrap()
    );

    let redo = session
        .redo_with_geometry_delta()
        .unwrap()
        .expect("unchanged heights keep the compact redo receipt");
    mirror
        .apply_geometry_delta(serde_json::from_value(serde_json::to_value(&redo).unwrap()).unwrap())
        .unwrap();
    assert_eq!(mirror.project(), session.project());
    let mut expected = moved;
    expected.revision = session.project().revision;
    assert_eq!(
        serde_json::to_vec(session.project()).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
}
