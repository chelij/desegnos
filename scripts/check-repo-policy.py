import argparse
from collections import deque
import json
from pathlib import Path
import sys
import tomllib

UI_MANIFEST = Path("crates/desegnos-ui/Cargo.toml")
REQUIRED_TESTS = frozenset({
    "project_parts::tests::canonical_json_sorts_every_object_and_preserves_the_rest_byte_for_byte",
    "project_db::tests::change_token_sees_another_connection_discarding_autosave",
    "cached_parts_are_byte_identical_after_signed_zero_changes_and_page_reorder",
    "unchanged_boundary_is_not_reinserted_and_missing_cached_blob_is_restored",
    "failed_autosave_leaves_last_recoverable_revision_and_retry_succeeds",
    "compact_rename_matches_full_edit_and_failed_steps_are_atomic",
    "compact_move_matches_full_history_and_rebuilds_equivalent_bounds",
    "wrong_project_or_malformed_second_change_is_atomic",
    "compact_undo_and_redo_match_the_authoritative_revisions",
    "layout_geometry_history_matches_the_full_oracle_through_consecutive_edits",
    "nested_or_fit_layout_edits_stay_on_the_full_validation_path",
    "signed_zero_move_keeps_bytes_equal_to_authoritative_reply",
    "project_db::tests::history_follows_branch_jumps_and_validates_only_its_ancestors",
    "project_db::tests::streaming_parts_preserve_shared_hash_names_and_corruption_precedence",
    "project_db::tests::image_heavy_recovery_reads_blobs_in_batches_and_keeps_the_saved_identity",
})


def check_architecture(metadata):
    root = Path(metadata["workspace_root"])
    packages = {p["id"]: p for p in metadata["packages"]}
    graph = {p["id"]: p["dependencies"] for p in metadata["resolve"]["nodes"]}
    editors = [
        p["id"] for p in packages.values()
        if Path(p["manifest_path"]) == root / UI_MANIFEST
        and p["name"] == "desegnos-ui"
        and p["id"] in metadata["workspace_members"]
    ]
    if len(editors) != 1:
        raise ValueError(f"Expected a resolved desegnos-ui workspace member at {UI_MANIFEST}.")

    queue = deque([(editors[0], ["desegnos-ui"])])
    seen = {editors[0]}
    while queue:
        node, chain = queue.popleft()
        for dependency in graph[node]:
            if dependency in seen:
                continue
            seen.add(dependency)
            name = packages[dependency]["name"]
            path = [*chain, name]
            if (
                "sqlite" in name.lower()
                or name in {"desegnos-storage", "desegnos-desktop", "tauri"}
                or name.startswith("tauri-")
            ):
                raise ValueError(
                    "GPUI must use the native host for storage and Tauri: "
                    + " -> ".join(path)
                    + ". Remove this dependency from the frontend's transitive graph."
                )
            queue.append((dependency, path))


def check_profiles(manifest):
    dev = manifest["profile"]["dev"]
    if dev.get("opt-level") != 1 or dev.get("package", {}).get("*", {}).get("opt-level") != 3:
        raise ValueError(
            'Restore [profile.dev] opt-level = 1 and [profile.dev.package."*"] '
            "opt-level = 3 to keep the normal editor responsive."
        )


def check_tests(output):
    passed = {line[5:-7] for line in output.splitlines() if line.startswith("test ") and line.endswith(" ... ok")}
    missing = REQUIRED_TESTS - passed
    if missing:
        raise ValueError("Restore and run the required regression tests: " + ", ".join(sorted(missing)))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("check", choices=("metadata", "test-results"))
    args = parser.parse_args()
    try:
        if args.check == "metadata":
            check_architecture(json.load(sys.stdin))
            with (Path(__file__).resolve().parents[1] / "Cargo.toml").open("rb") as manifest:
                check_profiles(tomllib.load(manifest))
        else:
            check_tests(sys.stdin.read())
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.exit(1, f"Repo policy: {error}\n")


if __name__ == "__main__":
    main()
