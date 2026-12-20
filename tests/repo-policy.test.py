from pathlib import Path
from runpy import run_path
import unittest

policy = run_path(str(Path(__file__).resolve().parents[1] / "scripts/check-repo-policy.py"))


WORKSPACE = (
    ("desegnos-core", "crates/desegnos-core/Cargo.toml", ()),
    ("desegnos-storage", "crates/desegnos-storage/Cargo.toml", ("desegnos-core", "rusqlite")),
    ("desegnos-ai", "crates/desegnos-ai/Cargo.toml", ("desegnos-core", "desegnos-storage", "reqwest", "tokio")),
    ("desegnos-desktop", "crates/desegnos-desktop/Cargo.toml", ("desegnos-core", "desegnos-storage", "desegnos-ai", "wry")),
    ("desegnos-ui", "crates/desegnos-ui/Cargo.toml", ("desegnos-core", "desegnos-desktop", "gpui", "wry")),
)


def metadata(extra_edges=None):
    extra_edges = extra_edges or {}
    packages = []
    nodes = {}
    name_to_id = {}

    def add_pkg(name, manifest=""):
        if name not in name_to_id:
            pkg_id = str(len(packages))
            name_to_id[name] = pkg_id
            packages.append({
                "id": pkg_id,
                "name": name,
                "manifest_path": f"/repo/{manifest}" if manifest else "",
            })
            nodes[pkg_id] = []
        return name_to_id[name]

    workspace_members = [add_pkg(name, manifest) for name, manifest, _ in WORKSPACE]
    for name, _, deps in WORKSPACE:
        pkg_id = name_to_id[name]
        for dep in deps:
            nodes[pkg_id].append(add_pkg(dep))

    for source, target in extra_edges.items():
        bridge = add_pkg(f"transitive_{source}")
        target_id = add_pkg(target)
        nodes[name_to_id[source]].append(bridge)
        nodes[bridge].append(target_id)

    return {
        "workspace_root": "/repo",
        "workspace_members": workspace_members,
        "packages": packages,
        "resolve": {
            "nodes": [
                {
                    "id": pkg_id,
                    "dependencies": targets,
                    "deps": [{"pkg": target, "name": f"alias_{target}"} for target in targets],
                }
                for pkg_id, targets in nodes.items()
            ],
        },
    }


class RepoPolicyTests(unittest.TestCase):
    def test_valid_in_process_architecture_passes(self):
        policy["check_architecture"](metadata())

    def test_forbidden_dependencies_are_rejected_through_a_transitive_alias(self):
        cases = (
            ("desegnos-core", "rusqlite"),
            ("desegnos-core", "libsqlite3-sys"),
            ("desegnos-core", "desegnos-storage"),
            ("desegnos-core", "tokio"),
            ("desegnos-storage", "desegnos-ai"),
            ("desegnos-storage", "reqwest"),
            ("desegnos-ai", "desegnos-desktop"),
            ("desegnos-ai", "gpui"),
            ("desegnos-desktop", "desegnos-ui"),
            ("desegnos-desktop", "gpui"),
            ("desegnos-ui", "tauri"),
            ("desegnos-ui", "tauri-plugin-fs"),
            ("desegnos-desktop", "tauri"),
        )
        for source, forbidden in cases:
            with self.subTest(source=source, forbidden=forbidden), self.assertRaisesRegex(
                ValueError, f"{source} -> transitive_{source} -> {forbidden}"
            ):
                policy["check_architecture"](metadata({source: forbidden}))

    def test_missing_workspace_member_or_graph_node_fails(self):
        graph = metadata()
        graph["resolve"]["nodes"].pop()
        with self.assertRaises(KeyError):
            policy["check_architecture"](graph)
        graph = metadata()
        graph["workspace_members"].pop()
        with self.assertRaisesRegex(ValueError, "desegnos-ui"):
            policy["check_architecture"](graph)

    def test_dev_profiles_must_keep_both_optimization_levels(self):
        def check(workspace, dependencies):
            policy["check_profiles"]({"profile": {"dev": {
                "opt-level": workspace, "package": {"*": {"opt-level": dependencies}},
            }}})
        check(1, 3)
        for values in [(0, 3), (1, 0)]:
            with self.subTest(values=values), self.assertRaisesRegex(ValueError, "opt-level"):
                check(*values)

    def test_renamed_missing_ignored_or_failing_tests_are_not_passes(self):
        required = sorted(policy["REQUIRED_TESTS"])
        passed = [f"test {name} ... ok" for name in required]
        policy["check_tests"]("\n".join(passed))
        for line in ("", f"test {required[0]} ... ignored", f"test {required[0]} ... FAILED", "test renamed ... ok"):
            with self.subTest(line=line), self.assertRaisesRegex(ValueError, required[0]):
                policy["check_tests"]("\n".join([*passed[1:], line]))


if __name__ == "__main__":
    unittest.main()
