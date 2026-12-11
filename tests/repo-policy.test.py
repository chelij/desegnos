from pathlib import Path
from runpy import run_path
import unittest

policy = run_path(str(Path(__file__).resolve().parents[1] / "scripts/check-repo-policy.py"))


def metadata(dependencies=()):
    names = ("desegnos-ui", "transitive", *dependencies, "tauri")
    ids = list(map(str, range(len(names))))
    return {
        "workspace_root": "/repo",
        "workspace_members": [ids[0]],
        "packages": [
            {"id": id, "name": name, "manifest_path": "/repo/crates/desegnos-ui/Cargo.toml" if id == "0" else ""}
            for id, name in zip(ids, names, strict=True)
        ],
        "resolve": {
            "nodes": [
                {"id": id, "dependencies": targets,
                 "deps": [{"pkg": target, "name": f"alias_{target}"} for target in targets]}
                for id, targets in zip(ids, [[target] for target in ids[1:-1]] + [[], []], strict=True)
            ],
        },
    }


class RepoPolicyTests(unittest.TestCase):
    def test_forbidden_dependencies_are_rejected_through_a_transitive_alias(self):
        for name in ("rusqlite", "libsqlite3-sys", "desegnos-storage", "desegnos-desktop", "tauri", "tauri-plugin-fs"):
            with self.subTest(package=name), self.assertRaisesRegex(
                ValueError, f"desegnos-ui -> transitive -> {name}"
            ):
                policy["check_architecture"](metadata([name]))

    def test_disconnected_host_passes_but_missing_editor_graph_fails(self):
        graph = metadata(["wry"])
        policy["check_architecture"](graph)
        graph["resolve"]["nodes"].pop(0)
        with self.assertRaises(KeyError):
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
