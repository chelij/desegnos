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
