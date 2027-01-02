use desegnos_core::{legacy_layout_element_id, migrate_v14_json, resolve_layout_elements};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

#[test]
fn legacy_resolution_projection_stays_exact_after_materialization() {
    let mut fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/resolution.json")).unwrap();

    let project_id = Uuid::from_u128(0xA001);
    fixture["project"]["id"] = json!(project_id);
    fixture["project"]["pages"][0]["elements"][1]["children"][0]["kind"] = json!("box");

    let project = migrate_v14_json(fixture["project"].clone()).unwrap();
    let page = &project.pages[0];
    let mut saved_ids = BTreeSet::new();
    for raw in fixture["cases"].as_array().unwrap() {
        let layout_id: Uuid = serde_json::from_value(raw["sizeId"].clone()).unwrap();
        let mut expected = raw["elements"].clone();
        expected[1]["children"][0]["kind"] = json!("box");
        let mut actual = json!(resolve_layout_elements(&project, page, layout_id));
        let mut source_ids = BTreeSet::new();
        fn normalize(
            expected: &mut Value,
            actual: &mut Value,
            source_ids: &mut BTreeSet<Uuid>,
            saved_ids: &mut BTreeSet<Uuid>,
            remap: &impl Fn(Uuid) -> Uuid,
        ) {
            let expected = expected.as_array_mut().unwrap();
            let actual = actual.as_array_mut().unwrap();
            assert_eq!(expected.len(), actual.len());
            for (old, new) in expected.iter_mut().zip(actual) {
                let old_id: Uuid = serde_json::from_value(old["id"].clone()).unwrap();
                let new_id: Uuid = serde_json::from_value(new["id"].clone()).unwrap();
                assert!(
                    saved_ids.insert(new_id),
                    "migration produced a duplicate id"
                );
                if source_ids.insert(old_id) {
                    assert_eq!(new_id, remap(old_id));
                }
                old.as_object_mut().unwrap().remove("id");
                old.as_object_mut().unwrap().remove("overrides");
                new.as_object_mut().unwrap().remove("id");
                normalize(
                    &mut old["children"],
                    &mut new["children"],
                    source_ids,
                    saved_ids,
                    remap,
                );
            }
        }
        normalize(
            &mut expected,
            &mut actual,
            &mut source_ids,
            &mut saved_ids,
            &|old| {
                if layout_id == page.base_size_id() {
                    old
                } else {
                    legacy_layout_element_id(project.id, page.id, layout_id, old)
                }
            },
        );
        assert_eq!(
            actual, expected,
            "legacy projection changed for {layout_id}"
        );
    }
}
