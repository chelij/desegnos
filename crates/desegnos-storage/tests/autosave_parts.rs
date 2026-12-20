use desegnos_core::{Appearance, Project, Viewport, digest};
use desegnos_storage::{
    ProjectDatabase,
    project_parts::{boundary_part, split_project},
    read_autosave,
};
use rusqlite::Connection;
use std::{collections::BTreeMap, fs, path::PathBuf};
use uuid::Uuid;

struct Fixture {
    folder: PathBuf,
    project: Project,
}

impl Fixture {
    fn new() -> Self {
        let folder =
            std::env::temp_dir().join(format!("desegnos-autosave-parts-{}", Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        let mut project = Project::new(
            "Storage".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let mut second = project.pages[0].clone();
        second.id = Uuid::new_v4();
        second.path = "/second".into();
        second.name = "Second".into();
        for size in &mut second.sizes {
            size.id = Uuid::new_v4();
        }
        project.pages.push(second);
        project.validate().unwrap();
        Self { folder, project }
    }

    fn path(&self) -> PathBuf {
        self.folder.join("test.desegnos")
    }

    fn create(&self) -> ProjectDatabase {
        ProjectDatabase::create(&self.path(), &self.project, 1).unwrap()
    }

    fn observer(&self) -> Connection {
        Connection::open(self.path()).unwrap()
    }

    fn assert_full_parts(&self, project: &Project) {
        let recovered = read_autosave(&self.path()).unwrap().unwrap().project;
        assert_eq!(recovered, *project);
        let observer = self.observer();
        let raw_manifest = observer
            .query_row(
                "SELECT v.manifest FROM versions v JOIN branches b ON b.head = v.id
                 WHERE b.name = '__autosave'",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .unwrap();
        let hashes: BTreeMap<String, String> = serde_json::from_slice(&raw_manifest).unwrap();
        let full = split_project(project).unwrap();
        assert_eq!(hashes.len(), full.len());
        for (name, part) in full {
            let expected = part.json().expect("fixture contains only JSON");
            let hash = digest(expected);
            assert_eq!(hashes[&name], hash, "{name}");
            let bytes = observer
                .query_row("SELECT bytes FROM blobs WHERE hash = ?1", [&hash], |row| {
                    row.get::<_, Vec<u8>>(0)
                })
                .unwrap();
            assert_eq!(bytes, expected, "{name}");
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn cached_parts_are_byte_identical_after_signed_zero_changes_and_page_reorder() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let mut edited = fixture.project.clone();
    for (i, x) in [0.0, -0.0, -0.0, 0.0, 81.0, 81.0, -0.0]
        .into_iter()
        .enumerate()
    {
        edited.pages[0].sizes[0].x = x;
        if i == 3 || i == 5 {
            edited.pages.swap(0, 1);
        }
        edited.revision += 1;
        db.autosave(&edited, i as i64 + 2).unwrap();
        fixture.assert_full_parts(&edited);
    }
    drop(db);
    fixture.assert_full_parts(&edited);
}

#[test]
fn unchanged_boundary_is_not_reinserted_and_missing_cached_blob_is_restored() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let mut edited = fixture.project.clone();
    edited.pages[0].sizes[0].x = 29.0;
    edited.revision += 1;
    db.autosave(&edited, 2).unwrap();
    let first_boundary = boundary_part(0, edited.pages[0].id);
    let hash = digest(
        split_project(&edited).unwrap()[&first_boundary]
            .json()
            .unwrap(),
    );
    let observer = fixture.observer();
    observer
        .execute_batch(&format!(
            "CREATE TRIGGER no_reinsert BEFORE INSERT ON blobs WHEN NEW.hash = '{hash}'
         BEGIN SELECT RAISE(ABORT, 'unchanged boundary reinserted'); END;"
        ))
        .unwrap();
    edited.pages[1].name = "Other boundary changed".into();
    edited.revision += 1;
    db.autosave(&edited, 3).unwrap();
    fixture.assert_full_parts(&edited);

    observer
        .execute_batch(
            "DROP TRIGGER no_reinsert;
         DELETE FROM branches WHERE name = '__autosave';
         DELETE FROM versions WHERE branch = '__autosave';",
        )
        .unwrap();
    assert!(db.autosave_work().unwrap().is_none());
    assert!(db.compact(4).unwrap().removed_blobs > 0);
    let still_stored: bool = observer
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM blobs WHERE hash = ?1)",
            [&hash],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!still_stored);
    db.autosave(&edited, 5).unwrap();
    fixture.assert_full_parts(&edited);
}

#[test]
fn failed_autosave_leaves_last_recoverable_revision_and_retry_succeeds() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let mut first = fixture.project.clone();
    first.revision += 1;
    first.pages[0].sizes[0].x = 10.0;
    db.autosave(&first, 2).unwrap();
    let observer = fixture.observer();
    observer
        .execute_batch(
            "CREATE TRIGGER fail_autosave BEFORE INSERT ON branches WHEN NEW.name = '__autosave'
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let mut second = first.clone();
    second.revision += 1;
    second.pages[1].sizes[0].x = 20.0;
    assert!(db.autosave(&second, 3).is_err());
    fixture.assert_full_parts(&first);

    observer
        .execute_batch("DROP TRIGGER fail_autosave;")
        .unwrap();
    db.autosave(&second, 4).unwrap();
    fixture.assert_full_parts(&second);
}

#[test]
fn every_named_edit_remains_restorable_after_save_and_reopen() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let original = db.stamp().unwrap();
    let mut first = fixture.project.clone();
    first.revision += 1;
    first.pages[0].sizes[0].x = 10.0;
    db.checkpoint(&first, &original, "Transform", 2).unwrap();
    let first_id = db.history().unwrap().versions[0].id;
    let mut second = first.clone();
    second.revision += 1;
    second.pages[1].sizes[0].x = 20.0;
    db.checkpoint(&second, &original, "Transform", 3).unwrap();
    let second_id = db.history().unwrap().versions[0].id;
    assert_ne!(first_id, second_id);
    assert_eq!(db.load().unwrap().project, fixture.project);
    assert_eq!(db.stamp().unwrap(), original);
    assert_eq!(db.version_project(first_id).unwrap(), first);
    assert_eq!(db.version_project(second_id).unwrap(), second);
    let mut transient = second.clone();
    transient.revision += 1;
    transient.pages[0].name = "Recovery only".into();
    db.autosave(&transient, 4).unwrap();
    assert_eq!(db.autosave_work().unwrap().unwrap().project, transient);
    assert_eq!(db.history().unwrap().versions[0].id, second_id);
    drop(db);

    assert!(
        fixture
            .project
            .pages
            .iter()
            .flat_map(|page| &page.sizes)
            .any(|size| size.code.is_none())
    );
    let (db, committed, backup) = ProjectDatabase::open_and_migrate(&fixture.path(), 5).unwrap();
    assert!(
        backup.is_none(),
        "do not migrate before the user resolves recovery"
    );
    assert_eq!(committed, fixture.project);
    assert_eq!(db.autosave_work().unwrap().unwrap().project, transient);
    assert_eq!(db.version_project(first_id).unwrap(), first);
    assert_eq!(db.version_project(second_id).unwrap(), second);
    let saved = db.save(&second, &[], None, 5).unwrap();
    assert_eq!(
        (saved.id, saved.created_at, saved.label.as_str()),
        (second_id, 3, "Transform")
    );
    assert_eq!(db.save(&second, &[], None, 6).unwrap().id, second_id);
    assert!(db.autosave_work().unwrap().is_none());
    drop(db);

    let db = ProjectDatabase::open(&fixture.path()).unwrap();
    assert_eq!(db.load().unwrap().project, second);
    assert_eq!(db.restore(first_id, 7).unwrap(), first);
    assert_eq!(db.version_project(second_id).unwrap(), second);
    assert_eq!(db.load().unwrap().project, first);
}

#[test]
fn discarding_unsaved_checkpoints_leaves_old_history_unchanged() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let before = db.stamp().unwrap();
    let mut edited = fixture.project.clone();
    for revision in 1..=3 {
        edited.revision = revision;
        edited.pages[0].sizes[0].x = revision as f64;
        db.checkpoint(&edited, &before, "Move", revision as i64 + 1)
            .unwrap();
    }
    assert_eq!(db.history().unwrap().versions.len(), 4);
    db.discard_autosave().unwrap();
    assert_eq!(db.stamp().unwrap(), before);
    assert_eq!(db.history().unwrap().versions.len(), 1);
    assert_eq!(db.load().unwrap().project, fixture.project);
    assert!(db.autosave_work().unwrap().is_none());
}

#[test]
fn failed_checkpoint_does_not_erase_prior_edit_and_can_retry() {
    let fixture = Fixture::new();
    let db = fixture.create();
    let stamp = db.stamp().unwrap();
    let mut first = fixture.project.clone();
    first.revision += 1;
    first.pages[0].sizes[0].x = 10.0;
    db.checkpoint(&first, &stamp, "Transform", 2).unwrap();
    let first_id = db.history().unwrap().versions[0].id;
    let observer = fixture.observer();
    observer
        .execute_batch(
            "CREATE TRIGGER fail_checkpoint BEFORE INSERT ON branches WHEN NEW.name = '__autosave'
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let mut second = first.clone();
    second.revision += 1;
    second.pages[1].sizes[0].x = 20.0;
    assert!(db.checkpoint(&second, &stamp, "Transform", 3).is_err());
    assert_eq!(db.autosave_work().unwrap().unwrap().project, first);
    assert_eq!(db.history().unwrap().versions[0].id, first_id);
    observer
        .execute_batch("DROP TRIGGER fail_checkpoint;")
        .unwrap();
    db.checkpoint(&second, &stamp, "Transform", 3).unwrap();
    assert_eq!(db.autosave_work().unwrap().unwrap().project, second);
    let mut wrong = stamp;
    wrong.version += 1;
    assert!(db.checkpoint(&second, &wrong, "Transform", 4).is_err());
    assert_eq!(db.history().unwrap().versions.len(), 3);
}

#[test]
fn rejected_overwrite_keeps_every_destination_byte_and_can_retry() {
    let fixture = Fixture::new();
    let db = fixture.create();
    db.create_branch("Destination alternative").unwrap();
    db.switch_branch("Main").unwrap();
    let stamp = db.stamp().unwrap();
    let replacement = Project::new(
        "Replacement".into(), Viewport { width: 800, height: 600 }, Appearance::Dark,
    ).unwrap();
    fixture.observer().execute_batch(
        "CREATE TRIGGER reject_overwrite BEFORE UPDATE ON meta WHEN NEW.key = 'updated_at'
         BEGIN SELECT RAISE(ABORT, 'injected late save failure'); END;",
    ).unwrap();
    let original_bytes = fs::read(fixture.path()).unwrap();
    let failure = db.save_replacing(&replacement, &stamp, true, &[], None, 2).unwrap_err();
    assert!(failure.message.contains("injected late save failure"));
    drop(db);
    assert_eq!(fs::read(fixture.path()).unwrap(), original_bytes);

    let db = ProjectDatabase::open(&fixture.path()).unwrap();
    assert_eq!(db.stamp().unwrap(), stamp);
    assert_eq!(db.load().unwrap().project, fixture.project);
    assert!(db.history().unwrap().branches.iter().any(|branch| branch.name == "Destination alternative"));
    fixture.observer().execute_batch("DROP TRIGGER reject_overwrite").unwrap();
    let saved = db.save_replacing(&replacement, &stamp, true, &[], None, 3).unwrap();
    assert_eq!(db.stamp_with_branch().unwrap(), (desegnos_storage::FileStamp {
        project_id: replacement.id,
        version: saved.id,
    }, saved.branch));
    drop(db);
    assert_eq!(ProjectDatabase::open(&fixture.path()).unwrap().load().unwrap().project, replacement);
}

#[test]
fn restoring_a_pending_checkpoint_preserves_other_checkpoints_and_alternatives() {
    let fixture = Fixture::new();
    let db = fixture.create();
    db.create_branch("Alternate").unwrap();
    let stamp = db.stamp().unwrap();
    let mut first = fixture.project.clone();
    first.revision += 1;
    first.pages[0].sizes[0].x = 50.0;
    db.checkpoint(&first, &stamp, "Move", 2).unwrap();
    let first_id = db.history().unwrap().versions[0].id;
    let mut second = first.clone();
    second.revision += 1;
    second.pages[0].sizes[0].x = 90.0;
    db.checkpoint(&second, &stamp, "Move", 3).unwrap();
    let second_id = db.history().unwrap().versions[0].id;
    assert!(db.switch_branch("Main").is_err());
    assert!(db.create_branch("Third").is_err());
    assert_eq!(db.branch().unwrap(), "Alternate");
    assert_eq!(db.restore(first_id, 4).unwrap(), first);
    assert_eq!(db.version_project(second_id).unwrap(), second);
    assert!(db.autosave_work().unwrap().is_none());
    assert_eq!(db.switch_branch("Main").unwrap().project, fixture.project);
    assert_eq!(db.switch_branch("Alternate").unwrap().project, first);
}

#[test]
fn refusing_a_damaged_switch_does_not_save_dirty_source_edits() {
    let fixture = Fixture::new();
    let db = fixture.create();
    db.create_branch("Target").unwrap();
    let mut target = fixture.project.clone();
    target.name = "Independent target".into();
    let version = db.save(&target, &[], None, 2).unwrap().id;
    db.switch_branch("Main").unwrap();
    let stamp = db.stamp().unwrap();
    let mut edited = fixture.project.clone();
    edited.revision += 1;
    edited.pages[0].sizes[0].x = 37.;
    db.checkpoint(&edited, &stamp, "Move", 3).unwrap();
    let observer = fixture.observer();
    let manifest: Vec<u8> = observer
        .query_row("SELECT manifest FROM versions WHERE id = ?1", [version], |row| row.get(0))
        .unwrap();
    observer
        .execute("UPDATE versions SET manifest = X'7B' WHERE id = ?1", [version])
        .unwrap();
    let before = fs::read(fixture.path()).unwrap();

    let error = db
        .switch_branch_with::<()>("Target", Some(&stamp), Some((&edited, &[])), |_, _| {
            panic!("a malformed destination must not reach session construction");
        })
        .unwrap_err();
    assert!(error.0.contains("manifest is damaged"), "{error}");
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    assert_eq!(db.stamp().unwrap(), stamp);
    assert_eq!(db.branch().unwrap(), "Main");
    assert_eq!(db.load().unwrap().project, fixture.project);
    assert_eq!(db.autosave_work().unwrap().unwrap().project, edited);
    drop(db);
    let db = ProjectDatabase::open(&fixture.path()).unwrap();
    assert_eq!(db.load().unwrap().project, fixture.project);

    observer
        .execute(
            "UPDATE versions SET manifest = ?1 WHERE id = ?2",
            rusqlite::params![manifest, version],
        )
        .unwrap();
    let loaded = db
        .switch_branch_with("Target", Some(&stamp), Some((&edited, &[])), |loaded, stamp| {
            assert_eq!(stamp.version, version);
            Ok(loaded.project)
        })
        .unwrap();
    assert_eq!(loaded, target);
    assert!(db.autosave_work().unwrap().is_none());
    assert_eq!(db.switch_branch("Main").unwrap().project, edited);
    assert_eq!(db.history().unwrap().versions[0].label, "Move");
}

#[test]
fn session_preparation_failure_rolls_back_the_save_and_head_together() {
    let fixture = Fixture::new();
    let db = fixture.create();
    db.create_branch("Target").unwrap();
    db.switch_branch("Main").unwrap();
    let stamp = db.stamp().unwrap();
    let mut edited = fixture.project.clone();
    edited.revision += 1;
    edited.pages[0].sizes[0].x = 82.;
    db.checkpoint(&edited, &stamp, "Move", 2).unwrap();
    let before = fs::read(fixture.path()).unwrap();

    let error = db
        .switch_branch_with::<()>("Target", Some(&stamp), Some((&edited, &[])), |loaded, _| {
            assert_eq!(loaded.project, fixture.project);
            Err(desegnos_core::Error("recovery metadata could not be written".into()))
        })
        .unwrap_err();
    assert_eq!(error.0, "recovery metadata could not be written");
    assert_eq!(fs::read(fixture.path()).unwrap(), before);
    assert_eq!(db.stamp().unwrap(), stamp);
    assert_eq!(db.branch().unwrap(), "Main");
    assert_eq!(db.autosave_work().unwrap().unwrap().project, edited);
}

#[test]
fn saving_before_a_switch_does_not_amend_a_head_shared_with_the_target() {
    let fixture = Fixture::new();
    let now = desegnos_storage::project_db::now_millis();
    let db = ProjectDatabase::create(&fixture.path(), &fixture.project, now).unwrap();
    db.create_branch("Target").unwrap();
    db.switch_branch("Main").unwrap();
    let stamp = db.stamp().unwrap();
    let mut edited = fixture.project.clone();
    edited.revision += 1;
    edited.pages[0].sizes[0].x = 91.;

    let target = db
        .switch_branch_with("Target", Some(&stamp), Some((&edited, &[])), |loaded, _| {
            Ok(loaded.project)
        })
        .unwrap();
    assert_eq!(target, fixture.project);
    assert_eq!(db.load().unwrap().project, target);
    assert_eq!(db.stamp().unwrap(), stamp, "Target must retain its original head");
    assert_eq!(db.switch_branch("Main").unwrap().project, edited);
    assert_ne!(db.stamp().unwrap(), stamp);
}

#[test]
fn checkpoint_queue_applies_backpressure_and_preserves_owned_file_order() {
    use desegnos_storage::CheckpointQueue;
    use std::{sync::mpsc, thread, time::Duration};
    let fixture = Fixture::new();
    let db = fixture.create();
    let queue = CheckpointQueue::start(&db, |_| {}).unwrap();
    let stamp = db.stamp().unwrap();
    let owner = fixture.observer();
    owner.execute_batch("BEGIN IMMEDIATE;").unwrap();

    let mut edited = fixture.project.clone();
    for i in 1..=3 {
        edited.revision = i;
        edited.pages[0].sizes[0].x = i as f64;
        queue
            .enqueue(&edited, &stamp, "Move", i as i64 + 1)
            .unwrap();
    }
    assert_eq!(db.history().unwrap().versions.len(), 1);
    edited.revision = 4;
    edited.pages[0].sizes[0].x = 4.0;
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let queue = &queue;
        let edited = &edited;
        let stamp = &stamp;
        scope.spawn(move || {
            tx.send(queue.enqueue(edited, stamp, "Move", 5)).unwrap();
        });
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(30)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        owner.execute_batch("ROLLBACK;").unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    });
    queue.flush().unwrap();
    let history = db.history().unwrap();
    let revisions: Vec<_> = history
        .versions
        .iter()
        .map(|row| db.version_project(row.id).unwrap().revision)
        .collect();
    assert_eq!(revisions, [4, 3, 2, 1, 0]);
    drop(db);
    assert!(ProjectDatabase::open(&fixture.path()).is_err());
    drop(queue);
    assert!(ProjectDatabase::open(&fixture.path()).is_ok());
}

#[test]
fn checkpoint_queue_retries_failed_front_without_overtaking_or_dropping_edits() {
    use desegnos_storage::CheckpointQueue;
    use std::{sync::mpsc, time::Duration};
    let fixture = Fixture::new();
    let db = fixture.create();
    let (tx, rx) = mpsc::channel();
    let queue = CheckpointQueue::start(&db, move |status| {
        let _ = tx.send(status);
    })
    .unwrap();
    let stamp = db.stamp().unwrap();
    let owner = fixture.observer();
    owner.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let mut edited = fixture.project.clone();
    for i in 1..=2 {
        edited.revision = i;
        edited.pages[0].sizes[0].x = i as f64;
        queue
            .enqueue(&edited, &stamp, "Move", i as i64 + 1)
            .unwrap();
    }
    owner
        .execute_batch(
            "CREATE TRIGGER fail_checkpoint BEFORE INSERT ON branches WHEN NEW.name = '__autosave'
         BEGIN SELECT RAISE(ABORT, 'injected queue failure'); END; COMMIT;",
        )
        .unwrap();
    let failed = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(failed.error.unwrap().contains("injected queue failure"));
    assert!(queue.flush().is_err());
    assert_eq!(db.history().unwrap().versions.len(), 1);

    owner
        .execute_batch("DROP TRIGGER fail_checkpoint;")
        .unwrap();
    for revision in 1..=2 {
        let committed = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(committed.persisted_revision, Some(revision));
        assert!(committed.error.is_none());
    }
    queue.flush().unwrap();
    assert_eq!(db.autosave_work().unwrap().unwrap().project, edited);
    let ids: Vec<_> = db
        .history()
        .unwrap()
        .versions
        .iter()
        .map(|row| row.id)
        .collect();
    db.save(&edited, &[], None, 4).unwrap();
    assert_eq!(
        db.history()
            .unwrap()
            .versions
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        ids
    );
}
