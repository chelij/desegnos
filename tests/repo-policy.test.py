import io
import json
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
        for idx, missing_name in enumerate(required):
            without_one = passed[:idx] + passed[idx + 1 :]
            with self.subTest(omitted=missing_name), self.assertRaisesRegex(ValueError, missing_name):
                policy["check_tests"]("\n".join(without_one))
        for line in ("", f"test {required[0]} ... ignored", f"test {required[0]} ... FAILED", "test renamed ... ok"):
            with self.subTest(line=line), self.assertRaisesRegex(ValueError, required[0]):
                policy["check_tests"]("\n".join([*passed[1:], line]))

    def test_warnings_gate_blocks_first_party_and_allows_upstream_separately(self):
        def msg(pkg_id, level, code, file_name, line_start, text):
            return json.dumps({
                "reason": "compiler-message",
                "package_id": pkg_id,
                "target": {"name": "sample", "kind": ["lib"]},
                "message": {
                    "level": level,
                    "code": {"code": code} if code else None,
                    "message": text,
                    "spans": [{"file_name": file_name, "line_start": line_start, "is_primary": True}],
                    "rendered": f"warning: {text}",
                },
            })

        finished_ok = json.dumps({"reason": "build-finished", "success": True})
        finished_fail = json.dumps({"reason": "build-finished", "success": False})

        buf = io.StringIO()
        upstream_stream = "\n".join([
            msg("registry+https://github.com/rust-lang/crates.io-index#some-dep@1.0.0", "warning", "deprecated", "src/lib.rs", 10, "deprecated item"),
            finished_ok,
        ])
        counts = policy["check_warnings"](upstream_stream, stream=buf)
        self.assertEqual(counts, {"first_party": 0, "upstream": 1})
        self.assertIn("Upstream/dependency warnings (1, informational)", buf.getvalue())

        buf = io.StringIO()
        first_party_stream = "\n".join([
            msg("path+file:///repo/crates/desegnos-desktop#0.3.0", "warning", "dead_code", "crates/desegnos-desktop/src/lib.rs", 42, "function `old` is never used"),
            finished_ok,
        ])
        with self.assertRaisesRegex(ValueError, "Found 1 first-party compiler warning"):
            policy["check_warnings"](first_party_stream, stream=buf)
        self.assertIn("First-party compiler warnings (1)", buf.getvalue())

        with self.assertRaisesRegex(ValueError, "build-finished"):
            policy["check_warnings"](finished_fail, stream=io.StringIO())
        with self.assertRaisesRegex(ValueError, "build-finished"):
            policy["check_warnings"]("", stream=io.StringIO())

    def test_ui_hygiene_passes_on_live_repo_and_rejects_regressions(self):
        import tempfile

        repo_root = Path(__file__).resolve().parents[1]
        policy["check_ui_hygiene"](repo_root)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            wf = root / ".github/workflows"
            wf.mkdir(parents=True)
            for bad_workflow in (
                "run: cargo check -p desegnos-ui\nrun: cargo test -p desegnos-core\n",
                "run: cargo test --no-run -p desegnos-ui\n",
                "run: cargo test --workspace --exclude desegnos-ui\n",
                "run: echo cargo test -p desegnos-ui\n",
                "run: cargo test -p desegnos-ui -- --ignored\n",
                "run: cargo test -p desegnos-ui -- --list\n",
                "run: cargo test --doc -p desegnos-ui\n",
                "run: cargo test -p desegnos-ui single_filter\n",
            ):
                (wf / "checks.yml").write_text(bad_workflow, "utf-8")
                with self.subTest(bad_workflow=bad_workflow), self.assertRaisesRegex(ValueError, "-p desegnos-ui"):
                    policy["check_ui_hygiene"](root)

            (wf / "checks.yml").write_text("run: cargo test -p desegnos-core -p desegnos-ui\n", "utf-8")
            ui_dir = root / "crates/desegnos-ui/src"
            ui_dir.mkdir(parents=True)
            app_dir = ui_dir / "app"
            app_dir.mkdir(parents=True)
            sample = ui_dir / "bad_panel.rs"
            for bad, expected in (
                ('fn render() -> String { format!("{:?}", kind) }', "Debug"),
                ('fn render() -> String { format!("{:#?}", kind) }', "Debug"),
                ('fn render() -> String { format!("Type: {:?}", kind) }', "Debug"),
                ('fn render() -> String { format!("{kind:?}") }', "Debug"),
                ('fn render() -> String { format!( "{:?}", kind) }', "Debug"),
                ('fn render() -> String { format!(r#"{:?}"#, kind) }', "Debug"),
                ('fn render() -> String { format!("{:>10?}", kind) }', "Debug"),
                ('fn render() -> String { format! { "{:?}", kind } }', "Debug"),
                ('fn render() -> String { format!["{:?}", kind] }', "Debug"),
                ('fn render() -> String { format!("A \u00b7 B") }', "Middot"),
                ('#[cfg(test)]\nmod t { fn ok() { let _ = format!("{:?}", 1); } }\nfn prod() -> String { format!("{:?}", 2) }\n', "Debug"),
                ('fn label() -> &\'static str { "\u2713 Selected" }', "checkmark"),
                ('fn radio() -> &\'static str { "\u25cb Unselected" }', "radio"),
                ('fn close(cx: &App) { close_button("x", cx).tooltip(tip("X")); }', "already sets"),
                ('fn legacy_link() { let _ = Command::LinkElements { ids: vec![], source_id: None }; }', "DES-267"),
                ('fn legacy_els(size: &PageSize) -> usize { size.elements().len() }', "DES-267"),
                ('fn legacy_el(p: &Project, id: Uuid) { let _ = p.element(id); }', "DES-267"),
                ('fn blind_lens(c: &SharedPageCode) { let _ = CascadeLens::from_shared(c, 1440.); }', "Token-blind"),
            ):
                sample.write_text(bad, "utf-8")
                with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, expected):
                    policy["check_ui_hygiene"](root)

            sample.write_text("fn ok() {}\n", "utf-8")
            props = app_dir / "properties.rs"
            props.write_text('fn bad_new_label() -> String { format!("A \u00b7 B") }\n', "utf-8")
            with self.assertRaisesRegex(ValueError, "Middot"):
                policy["check_ui_hygiene"](root)
            props.unlink()

            sample.write_text('fn ok() {}\n#[cfg(test)]\nmod t { fn dbg() { let _ = format!("{:?}", 1); } }\n', "utf-8")
            (ui_dir / "ui.rs").write_text(
                "\n".join(
                    f"{fn_sig}) {{ div() }}"
                    for fn_sig in (
                        "pub fn icon_action(",
                        "pub fn close_button_with_tip(",
                        "pub fn section_add_button(",
                        "pub fn dock_link_action(",
                        "pub fn segmented_button_roving(",
                        "pub fn tab(",
                    )
                ),
                "utf-8",
            )
            with self.assertRaisesRegex(ValueError, "focusable"):
                policy["check_ui_hygiene"](root)

    def test_checks_workflow_runs_required_desktop_lifecycle_gate(self):
        repo_root = Path(__file__).resolve().parents[1]
        workflow = (repo_root / ".github/workflows/checks.yml").read_text("utf-8")
        self.assertIn("-p desegnos-desktop", workflow)
        self.assertIn("des350_inflight_and_untitled_desktop_rpc_lifecycle_matrix", workflow)
        self.assertIn("set -o pipefail", workflow)

    def test_mcp_parity_matrix_passes_repo_and_rejects_unmapped_or_fake_entries(self):
        import tempfile

        repo_root = Path(__file__).resolve().parents[1]
        policy["check_mcp_parity_matrix"](repo_root)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for rel in (
                "docs/mcp-parity-matrix.json",
                "crates/desegnos-ui/assets/keymap.json",
                "crates/desegnos-desktop/commands.txt",
                "crates/desegnos-core/src/commands.rs",
                "crates/desegnos-desktop/src/mcp_tools.rs",
                "crates/desegnos-desktop/src/mcp_parity.rs",
                "crates/desegnos-desktop/src/mcp_parity_structure.rs",
                "crates/desegnos-desktop/src/mcp_parity_design.rs",
                "crates/desegnos-desktop/src/mcp_parity_workflow.rs",
                "crates/desegnos-ui/src/app/mcp_bridge.rs",
            ):
                dst = root / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_text((repo_root / rel).read_text("utf-8"), "utf-8")

            policy["check_mcp_parity_matrix"](root)

            keymap_path = root / "crates/desegnos-ui/assets/keymap.json"
            keymap = json.loads(keymap_path.read_text("utf-8"))
            keymap.append({"action": "brandNewUnmappedAction", "group": "Edit", "keys": []})
            keymap_path.write_text(json.dumps(keymap), "utf-8")
            with self.assertRaisesRegex(ValueError, "brandNewUnmappedAction"):
                policy["check_mcp_parity_matrix"](root)
            keymap.pop()
            keymap_path.write_text(json.dumps(keymap), "utf-8")

            matrix_path = root / "docs/mcp-parity-matrix.json"
            orig_matrix_text = matrix_path.read_text("utf-8")
            matrix = json.loads(orig_matrix_text)
            matrix["keymapActions"]["group"] = {
                "family": "layers_structure",
                "status": "covered",
                "mcpTool": "nonexistent_tool",
                "handler": "layers.rs",
                "readback": "tree",
                "verification": "test",
            }
            matrix_path.write_text(json.dumps(matrix), "utf-8")
            with self.assertRaisesRegex(ValueError, "nonexistent_tool"):
                policy["check_mcp_parity_matrix"](root)

            matrix["keymapActions"]["group"] = {
                "family": "layers_structure",
                "status": "covered",
                "mcpTool": "manage_structure",
                "mcpAction": "invented_unimplemented_action",
                "handler": "layers.rs",
                "readback": "tree",
                "verification": "test",
            }
            matrix_path.write_text(json.dumps(matrix), "utf-8")
            with self.assertRaisesRegex(ValueError, "non-advertised action 'invented_unimplemented_action'"):
                policy["check_mcp_parity_matrix"](root)

            matrix["keymapActions"]["group"] = {
                "family": "layers_structure",
                "status": "owner_only",
                "handler": "layers.rs",
                "ownerOnlyReason": "",
            }
            matrix_path.write_text(json.dumps(matrix), "utf-8")
            with self.assertRaisesRegex(ValueError, "ownerOnlyReason"):
                policy["check_mcp_parity_matrix"](root)

            matrix_path.write_text(orig_matrix_text, "utf-8")
            tools_path = root / "crates/desegnos-desktop/src/mcp_tools.rs"
            orig_tools_text = tools_path.read_text("utf-8")
            tools_path.write_text(orig_tools_text.replace('"wrap_in_stack", ', "", 1), "utf-8")
            with self.assertRaisesRegex(ValueError, "non-advertised action 'wrap_in_stack'"):
                policy["check_mcp_parity_matrix"](root)
            tools_path.write_text(orig_tools_text, "utf-8")

            struct_path = root / "crates/desegnos-desktop/src/mcp_parity_structure.rs"
            orig_struct_text = struct_path.read_text("utf-8")
            struct_path.write_text(orig_struct_text.replace('"wrap_in_stack"', '"removed_arm"'), "utf-8")
            with self.assertRaisesRegex(ValueError, "unhandled action.*wrap_in_stack"):
                policy["check_mcp_parity_matrix"](root)
            struct_path.write_text(orig_struct_text, "utf-8")

            matrix = json.loads(orig_matrix_text)
            matrix["keymapActions"]["saveAs"]["mcpAction"] = "save_copy"
            matrix_path.write_text(json.dumps(matrix), "utf-8")
            with self.assertRaisesRegex(ValueError, "Semantic parity violation for keymapActions.saveAs"):
                policy["check_mcp_parity_matrix"](root)
            matrix_path.write_text(orig_matrix_text, "utf-8")


if __name__ == "__main__":
    unittest.main()
