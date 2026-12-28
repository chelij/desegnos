import argparse
from collections import deque
import json
from pathlib import Path
import re
import shlex
import sys
import tomllib

WORKSPACE_LAYERS = (
    (
        "desegnos-core",
        Path("crates/desegnos-core/Cargo.toml"),
        frozenset({"desegnos-storage", "desegnos-ai", "desegnos-desktop", "desegnos-ui", "reqwest", "tokio", "gpui"}),
        True,
    ),
    (
        "desegnos-storage",
        Path("crates/desegnos-storage/Cargo.toml"),
        frozenset({"desegnos-ai", "desegnos-desktop", "desegnos-ui", "reqwest", "tokio", "gpui"}),
        False,
    ),
    (
        "desegnos-ai",
        Path("crates/desegnos-ai/Cargo.toml"),
        frozenset({"desegnos-desktop", "desegnos-ui", "gpui"}),
        False,
    ),
    (
        "desegnos-desktop",
        Path("crates/desegnos-desktop/Cargo.toml"),
        frozenset({"desegnos-ui", "gpui"}),
        False,
    ),
    (
        "desegnos-ui",
        Path("crates/desegnos-ui/Cargo.toml"),
        frozenset(),
        False,
    ),
)
FIRST_PARTY_CRATES = frozenset(name for name, _, _, _ in WORKSPACE_LAYERS)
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
    "app::headless_harness::headless_harness_mounts_canonical_project_and_records_id_debug_bounds",
    "app::headless_harness::zero_layout_shift_sweep",
    "app::headless_harness::interactive_wiring_and_keyboard_sweep",
    "app::headless_harness::narrow_viewport_and_min_dock_overflow_sweep",
    "app::headless_harness::locked_layer_zero_mutation_sweep",
    "app::headless_harness::des329_escape_and_invalid_blur_revert_property_input_with_zero_mutation",
    "app::headless_harness::des329_select_commits_use_fresh_closures_and_cross_layout_css_patches_do_not_leak",
    "app::headless_harness::des329_locked_code_field_reverts_and_blocks_mutations",
    "app::headless_harness::des330_flyout_hit_areas_roving_tabs_and_lifo_cleanup_menu",
    "app::headless_harness::des333_narrow_auto_collapse_preserves_manual_dock_prefs",
    "app::actions::code_shortcut_tests::non_canvas_focus_blocks_single_key_tool_delete_opacity_and_nudge_shortcuts",
    "app::style_guide::tests::style_guide_sample_palette_avoids_white_on_white_and_honors_decisions",
})


def check_architecture(metadata):
    root = Path(metadata["workspace_root"])
    packages = {p["id"]: p for p in metadata["packages"]}
    graph = {p["id"]: p["dependencies"] for p in metadata["resolve"]["nodes"]}
    workspace_members = set(metadata["workspace_members"])

    for crate_name, manifest, forbidden, forbid_sqlite in WORKSPACE_LAYERS:
        matches = [
            p["id"] for p in packages.values()
            if Path(p["manifest_path"]) == root / manifest
            and p["name"] == crate_name
            and p["id"] in workspace_members
        ]
        if len(matches) != 1:
            raise ValueError(f"Expected a resolved {crate_name} workspace member at {manifest}.")

        queue = deque([(matches[0], [crate_name])])
        seen = {matches[0]}
        while queue:
            node, chain = queue.popleft()
            for dependency in graph[node]:
                if dependency in seen:
                    continue
                seen.add(dependency)
                name = packages[dependency]["name"]
                path = [*chain, name]
                if name == "tauri" or name.startswith("tauri-"):
                    raise ValueError(
                        "Workspace crates must not depend on Tauri runtime crates: "
                        + " -> ".join(path)
                        + "."
                    )
                if (forbid_sqlite and "sqlite" in name.lower()) or name in forbidden:
                    raise ValueError(
                        f"Layer boundary violation for {crate_name}: "
                        + " -> ".join(path)
                        + ". Remove this dependency from its transitive graph."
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


def check_no_tauri_tooling(root):
    package_json = json.loads((root / "package.json").read_text("utf-8"))
    for section in ("dependencies", "devDependencies", "optionalDependencies"):
        for pkg in package_json.get(section, {}):
            if "tauri" in pkg.lower():
                raise ValueError(f"Remove Tauri npm dependency {pkg!r} from package.json ({section}).")
    if (root / "src-tauri").exists():
        raise ValueError("Remove legacy src-tauri/ directory; desktop host lives in crates/desegnos-desktop/.")
    for workflow_name in ("release.yml", "release-packaging.yml"):
        workflow = root / ".github/workflows" / workflow_name
        if workflow.exists():
            text = workflow.read_text("utf-8")
            if "tauri-action" in text or "tauri build" in text or "tauri bundle" in text:
                raise ValueError(f"{workflow_name} must not invoke Tauri CLI or tauri-action.")


_ENV_ASSIGN_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=.*$")

_CARGO_TEST_OPTIONS_WITH_VALUE = frozenset({
    "-p", "--package", "--exclude", "--manifest-path", "--target", "--target-dir",
    "--features", "-F", "--profile", "--color", "--jobs", "-j", "--message-format",
    "--config", "-Z", "--test", "--bin", "--example", "--bench", "--timings",
})

_RUNNER_OPTIONS_WITH_VALUE = frozenset({
    "--test-threads", "--color", "--format", "--logfile", "--report-time",
})

_RUNNER_ALLOWED_FLAGS = frozenset({
    "--nocapture", "--show-output", "--quiet", "-q", "--include-ignored", "--no-capture",
})


def _checks_workflow_runs_ui_tests(workflow_text):
    """Verify an actual executed `cargo test` command in checks.yml runs the
    normal `desegnos-ui` test suite (rejecting `--no-run`, `--doc`, `--exclude desegnos-ui`,
    `echo cargo test ...`, and test-skipping filters like `-- --ignored` or `-- --list`)."""
    joined = re.sub(r"\\\r?\n", " ", workflow_text)
    for raw_line in joined.splitlines():
        line = re.sub(r"^\s*(?:-\s*)?(?:run:\s*)?", "", raw_line)
        for segment in re.split(r"&&|\|\||[;|]", line):
            segment = segment.strip()
            if not segment or segment.startswith("#"):
                continue
            try:
                tokens = shlex.split(segment, comments=True)
            except ValueError:
                tokens = segment.split()
            if not tokens:
                continue
            idx = 0
            while idx < len(tokens) and (tokens[idx] == "env" or _ENV_ASSIGN_RE.match(tokens[idx])):
                idx += 1
            if idx >= len(tokens) or tokens[idx] != "cargo":
                continue
            idx += 1
            if idx < len(tokens) and tokens[idx].startswith("+"):
                idx += 1
            if idx >= len(tokens) or tokens[idx] != "test":
                continue

            rest = tokens[idx + 1 :]
            if "--" in rest:
                dd = rest.index("--")
                before_dd = rest[:dd]
                after_dd = rest[dd + 1 :]
            else:
                before_dd = rest
                after_dd = []

            targets_ui = False
            excludes_ui = False
            disqualified = False

            j = 0
            while j < len(before_dd):
                arg = before_dd[j]
                if arg in ("--no-run", "--doc", "--bins", "--examples", "--benches"):
                    disqualified = True
                    break
                if arg in ("-p", "--package"):
                    if j + 1 < len(before_dd) and before_dd[j + 1] == "desegnos-ui":
                        targets_ui = True
                    j += 2
                    continue
                if arg in ("-p=desegnos-ui", "--package=desegnos-ui"):
                    targets_ui = True
                    j += 1
                    continue
                if arg == "--workspace":
                    targets_ui = True
                    j += 1
                    continue
                if arg == "--exclude":
                    if j + 1 < len(before_dd) and before_dd[j + 1] == "desegnos-ui":
                        excludes_ui = True
                    j += 2
                    continue
                if arg == "--exclude=desegnos-ui":
                    excludes_ui = True
                    j += 1
                    continue
                if arg in ("--test", "--bin", "--example", "--bench") or any(
                    arg.startswith(prefix) for prefix in ("--test=", "--bin=", "--example=", "--bench=")
                ):
                    disqualified = True
                    break
                if arg in _CARGO_TEST_OPTIONS_WITH_VALUE:
                    j += 2
                    continue
                if arg.startswith("-"):
                    j += 1
                    continue
                # Positional test filter before `--` skips the full UI suite.
                disqualified = True
                break

            if disqualified or not targets_ui or excludes_ui:
                continue

            # Inspect runner args after `--`: reject `--ignored`, `--list`, `--skip`,
            # `--exact`, or positional filters that avoid running normal UI tests.
            k = 0
            while k < len(after_dd):
                arg = after_dd[k]
                if arg in _RUNNER_OPTIONS_WITH_VALUE:
                    k += 2
                    continue
                if any(arg.startswith(opt + "=") for opt in _RUNNER_OPTIONS_WITH_VALUE):
                    k += 1
                    continue
                if arg in _RUNNER_ALLOWED_FLAGS:
                    k += 1
                    continue
                disqualified = True
                break

            if not disqualified:
                return True
    return False


def _strip_cfg_test_items(source):
    """Blank out ONLY actual `#[cfg(test)]` items (modules/fns/impls) using
    brace-depth tracking while preserving line numbers and keeping any
    production code declared AFTER a `#[cfg(test)] mod ... { ... }` block."""
    out = list(source)
    n = len(source)
    i = 0

    def skip_string(pos):
        q = source[pos]
        pos += 1
        while pos < n:
            if source[pos] == "\\":
                pos += 2
                continue
            if source[pos] == q:
                return pos + 1
            pos += 1
        return n

    def skip_raw_string(pos):
        # pos points to 'r' followed by optional '#'s and '"'
        hashes = 0
        j = pos + 1
        while j < n and source[j] == "#":
            hashes += 1
            j += 1
        if j >= n or source[j] != '"':
            return None
        j += 1
        closing = '"' + ("#" * hashes)
        end = source.find(closing, j)
        return n if end == -1 else end + len(closing)

    def skip_block_comment(pos):
        depth = 1
        pos += 2
        while pos + 1 < n and depth > 0:
            if source[pos : pos + 2] == "/*":
                depth += 1
                pos += 2
            elif source[pos : pos + 2] == "*/":
                depth -= 1
                pos += 2
            else:
                pos += 1
        return pos

    cfg_test_re = re.compile(r"#\[\s*cfg\s*\(\s*test\s*\)\s*\]")
    while i < n:
        ch = source[i]
        if ch == "/" and i + 1 < n and source[i + 1] == "/":
            nl = source.find("\n", i)
            i = n if nl == -1 else nl + 1
            continue
        if ch == "/" and i + 1 < n and source[i + 1] == "*":
            i = skip_block_comment(i)
            continue
        if ch == '"':
            i = skip_string(i)
            continue
        if ch == "r" and i + 1 < n and source[i + 1] in ('"', "#"):
            end = skip_raw_string(i)
            if end is not None:
                i = end
                continue
        m = cfg_test_re.match(source, i)
        if m:
            start = i
            j = m.end()
            # Advance to either `{` (item body) or `;` (external mod/item).
            depth = 0
            saw_brace = False
            while j < n:
                c = source[j]
                if c == "/" and j + 1 < n and source[j + 1] == "/":
                    nl = source.find("\n", j)
                    j = n if nl == -1 else nl + 1
                    continue
                if c == "/" and j + 1 < n and source[j + 1] == "*":
                    j = skip_block_comment(j)
                    continue
                if c == '"':
                    j = skip_string(j)
                    continue
                if c == "r" and j + 1 < n and source[j + 1] in ('"', "#"):
                    end = skip_raw_string(j)
                    if end is not None:
                        j = end
                        continue
                if c == "{":
                    depth += 1
                    saw_brace = True
                    j += 1
                    continue
                if c == "}":
                    depth -= 1
                    j += 1
                    if saw_brace and depth == 0:
                        break
                    continue
                if c == ";" and not saw_brace:
                    j += 1
                    break
                j += 1
            for k in range(start, j):
                if out[k] != "\n":
                    out[k] = " "
            i = j
            continue
        i += 1
    return "".join(out)


# Exact line-level baseline for pre-existing audited non-tooltip middot lines.
# Never allowlist whole files: any new `" · "` anywhere in crates/desegnos-ui/src
# outside tooltip calls fails closed immediately.
ALLOWED_LEGACY_MIDDOT_LINES = frozenset({
    ("crates/desegnos-ui/src/app/activity.rs", 'format!("Export ready · {warning}"),'),
    ("crates/desegnos-ui/src/app/artwork_transform.rs", 'Handle::RotateCorner(_, _) => (9., 9., 5., "Rotate · Shift snaps"),'),
    ("crates/desegnos-ui/src/app/artwork_transform.rs", 'Handle::Scale(_, _) => (8., 8., 1., "Scale · Shift keeps proportions"),'),
    ("crates/desegnos-ui/src/app/canvas_edit.rs", '"{} · {}",'),
    ("crates/desegnos-ui/src/app/canvas_edit.rs", '"{}% · {}%",'),
    ("crates/desegnos-ui/src/app/chrome.rs", '"{} · {}",'),
    ("crates/desegnos-ui/src/app/chrome.rs", '"Export · {}",'),
    ("crates/desegnos-ui/src/app/layers.rs", 'format!("{} · {}", page.name, size.label)'),
    ("crates/desegnos-ui/src/app/layers.rs", '"Go to {name} · double-click to rename"'),
    ("crates/desegnos-ui/src/app/layers.rs", 'title = format!("{title} · linked as {name}");'),
    ("crates/desegnos-ui/src/app/layers.rs", 'title = format!("{title} · double-click to rename");'),
    ("crates/desegnos-ui/src/app/project_panels.rs", 'label:format!("{boundary} · {}",element.label()),'),
    ("crates/desegnos-ui/src/app/project_panels.rs", 'return format!("{} · {label}",super::layers::boundary_label(page,layout));'),
    ("crates/desegnos-ui/src/app/properties.rs", 'label: format!("{} · {}", page.name, page.path),'),
    ("crates/desegnos-ui/src/app/property_colour.rs", 'let label = format!("{} · {}", style.name, value);'),
    ("crates/desegnos-ui/src/app/property_colour.rs", 'Some((c.id,SharedString::from(format!("{} · {value}",c.name)),colour_hsla(&value)?))'),
    ("crates/desegnos-ui/src/app/request_history_panel.rs", 'Some(layout) => format!("{target} · {layout}"),'),
    ("crates/desegnos-ui/src/app/requests.rs", 'Some(format!("{} · {}", page.name, size.label))'),
    ("crates/desegnos-ui/src/app/requests.rs", 'let heading = format!("{target} · {property}");'),
    ("crates/desegnos-ui/src/app/requests.rs", 'format!("{count}× est. {tokens_label} · $0.00 (local/included)"),'),
    ("crates/desegnos-ui/src/app/requests.rs", '"{count}× est. {tokens_label} · {cost_label} (limit {limit_label}; stops before next call)"'),
    ("crates/desegnos-ui/src/app/requests.rs", 'format!("{count}× est. {tokens_label} · {cost_label} (limit {limit_label})"),'),
    ("crates/desegnos-ui/src/app/requests.rs", 'return (format!("{count}× est. {tokens_label} · {cost_label}"), false);'),
    ("crates/desegnos-ui/src/app/state.rs", 'Some(size) => format!("Removed {} · {}.", page.name, size.label),'),
    ("crates/desegnos-ui/src/app/view.rs", '"Fit all boundaries · {}",'),
    ("crates/desegnos-ui/src/app/view.rs", '"Zoom to 100% · {}",'),
    ("crates/desegnos-ui/src/app/view.rs", '"Snap on · Click for snap settings"'),
    ("crates/desegnos-ui/src/app/view.rs", '"Snap off · Click for snap settings"'),
    ("crates/desegnos-ui/src/app.rs", '"Boundary · {} · {}",'),
    ("crates/desegnos-ui/src/app.rs", '"Boundary kind · {}",'),
    ("crates/desegnos-ui/src/app.rs", '"Request area shape · {}",'),
    ("crates/desegnos-ui/src/app.rs", '"{} · {}",'),
    ("crates/desegnos-ui/src/app.rs", '"Shape tools · {}",'),
})

_FORMAT_MACRO_STRING_RE = re.compile(
    r'format!\s*[\(\{\[]\s*(?:r(#*)"([\s\S]*?)"\1|"((?:[^"\\]|\\.)*)")'
)
_DEBUG_SPEC_RE = re.compile(r"\{[^{}]*:[^{}]*\?\s*\}")


def _find_debug_format_violation(production):
    for match in _FORMAT_MACRO_STRING_RE.finditer(production):
        template = match.group(2) if match.group(2) is not None else match.group(3)
        unescaped = template.replace("{{", "").replace("}}", "")
        if _DEBUG_SPEC_RE.search(unescaped):
            return production[: match.start()].count("\n") + 1
    return None


def _is_tooltip_middot_line(lines, line_idx):
    line = lines[line_idx]
    if any(tok in line for tok in (".tooltip(", "ui::tip(", "action_tooltip(", "shortcut_label", "_shortcut")):
        return True
    # Allow multi-line tooltip builders where `.tooltip(` or `ui::tip(` opens on a preceding line.
    start = max(0, line_idx - 3)
    window_text = "\n".join(lines[start : line_idx + 1])
    return any(tok in window_text for tok in (".tooltip(", "ui::tip(", "action_tooltip("))


def check_ui_hygiene(root):
    checks_yml = root / ".github/workflows/checks.yml"
    if checks_yml.exists():
        workflow_text = checks_yml.read_text("utf-8")
        if not _checks_workflow_runs_ui_tests(workflow_text):
            raise ValueError(".github/workflows/checks.yml must run `cargo test ... -p desegnos-ui`.")

    ui_src = root / "crates/desegnos-ui/src"
    if not ui_src.exists():
        return

    forbidden_literals = (
        ('"\u2713 ', "Raw `✓ ` checkmark prefix in UI label; use `ui::active` or `ui::check_row`"),
        ('"\u25cb ', "Raw `○ ` radio/bullet prefix in UI label; use `ui::check_row` or `ui::segmented_button`"),
    )
    double_tooltip_re = re.compile(
        r"\b(close_button|close_button_with_tip|section_add_button|add_modifier_button|check_row)\s*\([^;]*?\.tooltip\s*\(",
        re.DOTALL,
    )
    for rs_file in sorted(ui_src.rglob("*.rs")):
        if rs_file.name == "headless_harness.rs":
            continue
        production = _strip_cfg_test_items(rs_file.read_text("utf-8"))
        rel = rs_file.relative_to(root).as_posix()
        dbg_line = _find_debug_format_violation(production)
        if dbg_line is not None:
            raise ValueError(
                f"UI hygiene violation at {rel}:{dbg_line}: Rust Debug `{{:?}}` dump in UI string; use a human label helper."
            )
        lines = production.splitlines()
        for line_idx, line in enumerate(lines):
            line_no = line_idx + 1
            stripped = line.lstrip()
            if stripped.startswith("//"):
                continue
            for token, reason in forbidden_literals:
                if token in line:
                    raise ValueError(f"UI hygiene violation at {rel}:{line_no}: {reason}.")
            if " \u00b7 " in line:
                if not _is_tooltip_middot_line(lines, line_idx) and (rel, line.strip()) not in ALLOWED_LEGACY_MIDDOT_LINES:
                    raise ValueError(
                        f"UI hygiene violation at {rel}:{line_no}: Middot (` · `) metadata join in UI label; use structured flex chips/rows or allowlisted shortcut tooltips."
                    )
        match = double_tooltip_re.search(production)
        if match:
            line_no = production[: match.start()].count("\n") + 1
            raise ValueError(
                f"UI hygiene violation at {rel}:{line_no}: `{match.group(1)}` already sets `.tooltip(...)`; "
                f"chaining a second `.tooltip(...)` panics GPUI at runtime (use `close_button_with_tip` instead)."
            )

    ui_primitives = ui_src / "ui.rs"
    if ui_primitives.exists():
        ui_text = ui_primitives.read_text("utf-8")
        for fn_name in (
            "pub fn icon_action(",
            "pub fn close_button_with_tip(",
            "pub fn section_add_button(",
            "pub fn dock_link_action(",
            "pub fn segmented_button_roving(",
            "pub fn tab(",
        ):
            idx = ui_text.find(fn_name)
            if idx == -1:
                raise ValueError(f"Expected shared UI primitive `{fn_name}` in crates/desegnos-ui/src/ui.rs.")
            next_pub = ui_text.find("\npub ", idx + len(fn_name))
            body = ui_text[idx:] if next_pub == -1 else ui_text[idx:next_pub]
            if ".focusable()" not in body:
                raise ValueError(
                    f"Shared UI primitive `{fn_name}` in crates/desegnos-ui/src/ui.rs must remain `.focusable()`."
                )
        for sec_fn in ("pub fn section_label(", "pub fn section_label_tracked("):
            idx = ui_text.find(sec_fn)
            if idx != -1:
                next_pub = ui_text.find("\npub ", idx + len(sec_fn))
                body = ui_text[idx:] if next_pub == -1 else ui_text[idx:next_pub]
                if "to_uppercase" in body or "to_ascii_uppercase" in body:
                    raise ValueError(
                        f"`{sec_fn}` in crates/desegnos-ui/src/ui.rs must use sentence case (DES-234)."
                    )


def _package_name(record):
    target = record.get("target") or {}
    pkg_id = record.get("package_id") or ""
    # Cargo package_id formats:
    # - path+file:///.../crates/desegnos-core#0.3.0 (Cargo >= 1.77)
    # - desegnos-core 0.3.0 (path+file://...) (older Cargo)
    if "#" in pkg_id:
        left, right = pkg_id.rsplit("#", 1)
        if "@" in right:
            return right.split("@", 1)[0]
        tail = left.rstrip("/").rsplit("/", 1)[-1]
        if tail:
            return tail
    if " " in pkg_id:
        return pkg_id.split(" ", 1)[0]
    manifest = record.get("manifest_path") or ""
    if manifest:
        return Path(manifest).parent.name
    return target.get("name") or pkg_id


def check_warnings(output, stream=None):
    """Enforce zero first-party compiler warnings from `cargo check --message-format=json`
    while reporting upstream/dependency warnings separately without failing on them."""
    first_party = []
    upstream = []
    errors = []
    seen_first_party = set()
    seen_upstream = set()
    build_finished = None

    for raw_line in output.splitlines():
        line = raw_line.strip()
        if not line or not line.startswith("{"):
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        reason = record.get("reason")
        if reason == "build-finished":
            build_finished = bool(record.get("success"))
            continue
        if reason != "compiler-message":
            continue
        message = record.get("message") or {}
        level = message.get("level")
        text = message.get("message") or ""
        if level == "error":
            errors.append(message.get("rendered") or text)
            continue
        if level != "warning":
            continue
        # Skip Cargo's aggregate "`crate` generated N warnings" footer lines.
        if message.get("code") is None and "generated " in text and "warning" in text:
            continue

        pkg = _package_name(record)
        spans = message.get("spans") or []
        primary = next((s for s in spans if s.get("is_primary")), spans[0] if spans else None)
        loc = f"{primary['file_name']}:{primary['line_start']}" if primary else "<unknown>"
        code = (message.get("code") or {}).get("code") or "warning"
        summary = f"[{pkg}] [{code}] {loc}: {text}"
        rendered = (message.get("rendered") or summary).rstrip()

        if pkg in FIRST_PARTY_CRATES:
            if summary not in seen_first_party:
                seen_first_party.add(summary)
                first_party.append((summary, rendered))
        else:
            if summary not in seen_upstream:
                seen_upstream.add(summary)
                upstream.append(summary)

    out = stream if stream is not None else sys.stderr
    if upstream:
        print(f"Upstream/dependency warnings ({len(upstream)}, informational):", file=out)
        for item in upstream:
            print(f"  {item}", file=out)
    if first_party:
        print(f"First-party compiler warnings ({len(first_party)}):", file=out)
        for _, rendered in first_party:
            print(rendered, file=out)
    if errors:
        for err in errors:
            print(err.rstrip(), file=out)
        raise ValueError(f"Compilation failed with {len(errors)} error(s).")
    if build_finished is not True:
        raise ValueError("Cargo check did not succeed (missing or failed build-finished event).")
    if first_party:
        listed = "; ".join(summary for summary, _ in first_party[:10])
        suffix = "" if len(first_party) <= 10 else f" (+{len(first_party) - 10} more)"
        raise ValueError(
            f"Found {len(first_party)} first-party compiler warning(s): {listed}{suffix}"
        )
    return {"first_party": len(first_party), "upstream": len(upstream)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("check", choices=("metadata", "test-results", "warnings"))
    args = parser.parse_args()
    try:
        if args.check == "metadata":
            root = Path(__file__).resolve().parents[1]
            check_architecture(json.load(sys.stdin))
            with (root / "Cargo.toml").open("rb") as manifest:
                check_profiles(tomllib.load(manifest))
            check_no_tauri_tooling(root)
            check_ui_hygiene(root)
        elif args.check == "warnings":
            check_warnings(sys.stdin.read())
        else:
            check_tests(sys.stdin.read())
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.exit(1, f"Repo policy: {error}\n")


if __name__ == "__main__":
    main()
