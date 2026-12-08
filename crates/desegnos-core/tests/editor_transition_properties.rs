use desegnos_core::{Appearance, Command, Project, Session, Viewport};

#[test]
fn compact_rename_matches_full_edit_and_failed_steps_are_atomic() {
    const ACTIONS: usize = 6;
    for trace in 0..ACTIONS.pow(5) {
        let mut original = Project::new(
            "Original".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        original.revision = 1;
        let mut compact = Session::new(original.clone()).unwrap();
        let mut full = Session::new(original.clone()).unwrap();
        let mut model = vec![original.name.clone()];
        let mut cursor = 0;
        let mut sequence = trace;
        for step in 0..5 {
            let action = sequence % ACTIONS;
            sequence /= ACTIONS;
            compact.end_history_step();
            full.end_history_step();
            let before = compact.project().clone();
            let history = compact.history();
            let revision = before.revision;
            let (a, b, expected_success) = match action {
                1 => {
                    let allowed = cursor > 0;
                    if allowed {
                        cursor -= 1;
                    }
                    (compact.undo(), full.undo(), allowed)
                }
                2 => {
                    let allowed = cursor + 1 < model.len();
                    if allowed {
                        cursor += 1;
                    }
                    (compact.redo(), full.redo(), allowed)
                }
                _ => {
                    let name = match action {
                        3 => "  ".into(),
                        4 => format!("stale-{step}"),
                        5 => format!("  Édit {step}  "),
                        _ => format!("Rename {step}"),
                    };
                    let request_revision = if action == 4 {
                        revision
                            .checked_sub(1)
                            .expect("initial revision must permit a stale revision")
                    } else {
                        revision
                    };
                    let allowed = action != 3 && action != 4;
                    if allowed {
                        model.truncate(cursor + 1);
                        model.push(name.trim().to_owned());
                        cursor += 1;
                    }
                    let command = Command::RenameProject { name: name.clone() };
                    let expected_project =
                        allowed.then(|| before.apply(revision, command.clone()).unwrap());
                    let a = compact.rename_project(request_revision, name);
                    if let Some(expected) = expected_project {
                        assert_eq!(compact.project(), &expected, "trace={trace}, step={step}");
                    }
                    let b = full.execute(request_revision, command);
                    (a, b, allowed)
                }
            };
            let context = format!("trace={trace}, step={step}, action={action}");
            assert_eq!(a.is_ok(), expected_success, "{context}");
            assert_eq!(
                a.err().map(|e| e.to_string()),
                b.err().map(|e| e.to_string()),
                "{context}"
            );
            assert_eq!(compact.project(), full.project(), "{context}");
            assert_eq!(compact.project().name, model[cursor], "{context}");
            assert_eq!(compact.history().position, cursor, "{context}");
            assert_eq!(compact.history().end, model.len() - 1, "{context}");
            assert_eq!(
                compact.project().revision,
                revision + u64::from(expected_success),
                "{context}"
            );
            if !expected_success {
                assert_eq!(compact.project(), &before, "{context}");
                assert_eq!(compact.history(), history, "{context}");
            }
        }
    }
}

#[test]
fn rectangle_edit_change_set_must_include_derived_sibling_changes() {
    use desegnos_core::{CanvasTemplate, ElementKind, Rect, empty_element};
    use serde_json::json;

    for (template, linked) in [
        (CanvasTemplate::SocialImage, false),
        (CanvasTemplate::Website, true),
    ] {
        let mut session =
            Session::new(Project::untitled("Layout".into(), Appearance::Light, template).unwrap())
                .unwrap();
        let page_id = session.project().home_page_id;
        let elements: Vec<_> = (0..10)
            .map(|i| {
                empty_element(
                    ElementKind::Box,
                    Rect {
                        x: i as f64 * 8.0,
                        y: 0.0,
                        width: 320.0,
                        height: 180.0,
                    },
                )
            })
            .collect();
        let moved_id = elements[0].id;
        let mut rect = elements[0].rect;
        session
            .execute(
                session.project().revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements,
                    picture_data_uri: None,
                    size_id: None,
                },
            )
            .unwrap();

        for x in [8.0, 9.0, 8.0, 9.0] {
            let mut replay = session.project().clone();
            rect.x = x;
            let patch = serde_json::from_value(json!({"id": moved_id, "rect": rect})).unwrap();
            session
                .execute(
                    replay.revision,
                    Command::UpdateElements {
                        page_id,
                        patches: vec![patch],
                    },
                )
                .unwrap();
            let authoritative = session.project();
            replay.revision = authoritative.revision;
            let mut changed = 0;
            for (old, new) in replay.pages[0]
                .elements
                .iter_mut()
                .zip(&authoritative.pages[0].elements)
            {
                assert_eq!(
                    old.id, new.id,
                    "rectangle edits keep the layer order and identity"
                );
                if old != new {
                    *old = new.clone();
                    changed += 1;
                }
            }
            assert_eq!(&replay, authoritative);
            if linked {
                assert!(
                    changed > 1,
                    "a one-layer echo drops derived linked-size edits"
                );
            } else {
                assert_eq!(changed, 1, "fixed-size geometry does not change siblings");
            }
        }
    }
}
