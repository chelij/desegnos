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
fn rectangle_edit_change_set_must_include_derived_fit_changes_without_touching_siblings() {
    use desegnos_core::{
        CanvasTemplate, ElementKind, ElementPatch, GeometryDelta, Rect, SizingMode, empty_element,
    };
    fn rect(x: f64, width: f64) -> Rect {
        Rect {
            x,
            y: 12.0,
            width,
            height: 40.0,
        }
    }
    let mut project =
        Project::untitled("Layout".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
    let page_id = project.home_page_id;
    let home = project.page(page_id).unwrap();
    let desktop = home.base_size_id();
    let layouts: Vec<_> = home.sizes.iter().map(|size| size.id).collect();
    let child = empty_element(ElementKind::Box, rect(12.0, 80.0));
    let child_id = child.id;
    let mut fit = empty_element(ElementKind::Box, rect(20.0, 320.0));
    fit.children.push(child);
    fit.style.sizing.width = SizingMode::Fit;
    let fit_id = fit.id;
    for id in layouts {
        let element = if id == desktop {
            fit.clone()
        } else {
            empty_element(ElementKind::Box, rect(7.0, 48.0))
        };
        project = project
            .apply(
                project.revision,
                Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![element],
                    picture_data_uri: None,
                    size_id: Some(id),
                },
            )
            .unwrap();
    }
    let mut session = Session::adopt(project).unwrap();

    for x in [8.0, 9.0, -0.0, 0.0] {
        let before = session.project().clone();
        let mut mirror = Session::adopt(before.clone()).unwrap();
        let moved = rect(x, 80.0);
        let command = Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch {
                id: child_id,
                size_id: Some(desktop),
                rect: Some(moved),
                ..Default::default()
            }],
        };
        let delta = session
            .execute_with_geometry_delta(before.revision, command, Some(page_id))
            .unwrap()
            .expect("the updated Fit root can be replaced in one compact receipt");
        let wire = serde_json::to_value(delta).unwrap();
        assert_eq!(
            wire["changes"][0]["element"]["id"],
            serde_json::json!(fit_id)
        );
        mirror
            .apply_geometry_delta(serde_json::from_value::<GeometryDelta>(wire).unwrap())
            .unwrap();
        let authoritative = session.project();
        assert_eq!(
            authoritative.element(child_id).unwrap().1.rect.x.to_bits(),
            x.to_bits()
        );
        assert_eq!(authoritative.element(fit_id).unwrap().1.rect.width, 80. + x);
        assert_eq!(
            serde_json::to_vec(mirror.project()).unwrap(),
            serde_json::to_vec(authoritative).unwrap()
        );
        for (prior, after) in before.pages[0].sizes[1..]
            .iter()
            .zip(&authoritative.pages[0].sizes[1..])
        {
            assert!(prior.elements().ptr_eq(&after.elements()));
            assert_eq!(
                serde_json::to_vec(prior).unwrap(),
                serde_json::to_vec(after).unwrap()
            );
        }
    }
}
