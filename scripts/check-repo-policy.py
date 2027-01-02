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
    "des350_authored_css_corpus_properties_roundtrip_matrix",
    "des350_v3_repros_patterns_fills_gradient_svg_states_linked_groups_and_import",
    "des350_v5_repros_fills_filters_svg_states_links_wrap_and_import",
    "des350_v6_repros_fills_text_clip_important_inherit_flex_wrap_data_uri_and_locked_css",
    "des350_v7_repros_shorthand_tokens_pseudo_uri_priority_wrap_ungroup_data_uri_disjoint_ai_and_html_locks",
    "des350_v8_repros_shorthand_fill_read_negated_rest_wrap_insets_vars_multiblock_unpadded_base64_and_keyframe_locks",
    "des350_v9_repros_negated_ancestor_rest_token_priority_flex_grid_wrap_and_var_anim_layout_locks",
    "des350_v10_repros_focus_within_rotate_multiwrap_translate_reparent_media_shadow_and_flow_sibling_locks",
    "website_snapshot::tests::des347_website_zip_accepts_windows_backslashes_and_rejects_unsafe_paths",
    "canvas_capture::tests::des347_presenter_notes_manifest_uses_worker_file_contract",
    "website_import::tests::des347_local_site_root_relative_referer_and_same_origin_local_image",
    "website_import::tests::des347_import_website_pages_decodes_case_insensitive_png_and_percent_svg_and_warns_on_invalid",
    "temporary_searxng::tests::des337_podman_named_machine_resolution_and_guards",
    "temporary_searxng::tests::des337_podman_endpoint_uri_precedence_and_no_default_guidance",
    "inline_edit::code_tool_tests::des349_alternatives_preserve_ready_variations_across_switch_and_other_run",
    "inline_edit::code_tool_tests::des349_pin_and_untitled_save_preserve_ready_variations",
    "inline_edit::code_tool_tests::des349_pin_undo_delete_rename_conflict_and_history_reconciliation",
    "inline_edit::code_tool_tests::des349_v5_pin_redo_inflight_history_sweep_and_replay_conflicts",
    "workspace::tests::des350_inflight_and_untitled_desktop_rpc_lifecycle_matrix",
    "app::headless_harness::des350_headless_workflows_insert_layers_linked_drafts_and_dock",
    "app::headless_harness::des350_v3_headless_ui_pattern_text_gradient_fluid_and_group_drag",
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
                disqualified = True
                break

            if disqualified or not targets_ui or excludes_ui:
                continue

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

ALLOWED_LEGACY_UI_ELEMENT_LINES = frozenset({
    ("crates/desegnos-ui/src/app/canvas_edit.rs", "index: if layout_changed { boundary.elements().len() } else { hit.index },"),
    ("crates/desegnos-ui/src/app/canvas_edit.rs", "let (_, element) = self.session.project().element(drag.element)?;"),
    ("crates/desegnos-ui/src/app/canvas_items.rs", "parent.map_or(layout.elements().len(), |id| {"),
    ("crates/desegnos-ui/src/app/canvas_items.rs", "super::project_panels::find_element(&layout.elements(), id).map_or(0, |element| element.children.len())"),
    ("crates/desegnos-ui/src/app/canvas_overlay.rs", "let Some((_, parent)) = movement.to_parent_id.and_then(|id| project.element(id))"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "size.elements().as_ptr().hash(&mut h);"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "size.elements().len().hash(&mut h);"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "msize.elements().as_ptr().hash(&mut h);"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "msize.elements().len().hash(&mut h);"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "collect(&before_size.elements(), None, &mut old_rects);"),
    ("crates/desegnos-ui/src/app/canvas_pane.rs", "collect(&after_size.elements(), None, &mut new_rects);"),
    ("crates/desegnos-ui/src/app/clipboard.rs", "Command::PasteLayoutLinkedInstances { page_id: page, size_id, items },"),
    ("crates/desegnos-ui/src/app/clipboard.rs", "if let Some(el) = super::project_panels::find_element(&size.elements(), id) {"),
    ("crates/desegnos-ui/src/app/clipboard.rs", ".element_with_size(*id)"),
    ("crates/desegnos-ui/src/app/code_drawer.rs", "collect_ids(&size.elements(), &mut live_ids);"),
    ("crates/desegnos-ui/src/app/layers.rs", "let Some(source) = size.document_source() else { return size.elements().len() };"),
    ("crates/desegnos-ui/src/app/layers.rs", "actual(&layout.elements(), &mut identities, &mut links);"),
    ("crates/desegnos-ui/src/app/layers.rs", "if size.elements().is_empty() && size.code().is_none() {"),
    ("crates/desegnos-ui/src/app/layers.rs", "let Some((_, stored)) = self.session.project().element(hit.element.id) else {"),
    ("crates/desegnos-ui/src/app/play.rs", "if !in_document && !may_supply_swap_source(project, &size.elements(), &needed) {"),
    ("crates/desegnos-ui/src/app/project_panels.rs", "} else { find_element(&layout.elements(),*id).map(|element| element.label()) };"),
    ("crates/desegnos-ui/src/app/properties.rs", "let overrides = project.element(element_id)"),
    ("crates/desegnos-ui/src/app/properties.rs", "self.session.project().element(hit.element.id).and_then(|(_, el)| {"),
    ("crates/desegnos-ui/src/app/properties.rs", ".element(*id)"),
    ("crates/desegnos-ui/src/app/properties.rs", "} else { project.element(hit.element.id)?.1.link? };"),
    ("crates/desegnos-ui/src/app/properties.rs", "let (_, element) = project.element(hit.element.id)?;"),
    ("crates/desegnos-ui/src/app/requests.rs", "project.element_with_size(id).is_some_and(|(owner, layout, _)| {"),
    ("crates/desegnos-ui/src/app/selection_edit.rs", "let (_, element) = project.element(id)?;"),
    ("crates/desegnos-ui/src/app/selection_edit.rs", "&layout.elements()[..]"),
    ("crates/desegnos-ui/src/app/selection_edit.rs", "self.execute(Command::GroupElements { page_id: first.page, ids }, cx);"),
    ("crates/desegnos-ui/src/app/undo_router.rs", "|| history_element(size.elements().as_slice(), *id).is_some());"),
    ("crates/desegnos-ui/src/app/undo_router.rs", "|| history_element(size.elements().as_slice(), id).is_some();"),
    ("crates/desegnos-ui/src/app/undo_router.rs", "native(previous.map_or(&[], |layout| layout.elements().as_slice()), current.elements().as_slice(), &mut ids);"),
    ("crates/desegnos-ui/src/app/vector_draw.rs", ".and_then(|size| find_element_world_rect(&size.elements(), *element_id, (size.x, size.y)))"),
    ("crates/desegnos-ui/src/app/vector_draw.rs", "let Some((_, el)) = self.session.project().element(target.1) else {"),
    ("crates/desegnos-ui/src/app/vector_draw.rs", "let Some((_, existing)) = self.session.project().element(element_id) else {"),
    ("crates/desegnos-ui/src/app.rs", "embeds(&layout.elements(), &page.path)"),
})

ALLOWED_TOKEN_BLIND_LENS_LINES = frozenset({
    ("crates/desegnos-ui/src/app/properties.rs", "Some(shared) => desegnos_core::CascadeLens::from_shared(shared, width),"),
    ("crates/desegnos-ui/src/app/properties.rs", "None => desegnos_core::CascadeLens::new(html, css, width),"),
    ("crates/desegnos-ui/src/app/properties.rs", "let lens = desegnos_core::CascadeLens::from_shared(&snapshot,width);"),
    ("crates/desegnos-ui/src/app/properties.rs", "None => desegnos_core::CascadeLens::new(current_html, current_css, size_width)"),
    ("crates/desegnos-ui/src/app/property_behaviour.rs", "let lens=desegnos_core::CascadeLens::from_shared(&code,viewport_width_px);"),
    ("crates/desegnos-ui/src/app/property_grid.rs", "let lens = CascadeLens::from_shared(&shared, width);"),
    ("crates/desegnos-ui/src/app/property_grid.rs", "let lens = CascadeLens::from_shared(&shared,width);"),
})

_LEGACY_UI_ELEMENTS_RE = re.compile(
    r"\.elements\(\)|\.element\(|\.element_mut\(|\.element_with_size\(|Command::LinkElements\b|Command::PasteLayoutLinkedInstances\b|Command::GroupElements\b"
)
_TOKEN_BLIND_LENS_RE = re.compile(r"\bCascadeLens::(?:new|from_shared)\s*\(")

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
            if _LEGACY_UI_ELEMENTS_RE.search(line) and (rel, line.strip()) not in ALLOWED_LEGACY_UI_ELEMENT_LINES:
                raise ValueError(
                    f"UI hygiene violation at {rel}:{line_no}: Retired pre-DES-267 legacy elements[] / legacy Command call in UI; use canonical PageCode / DocumentStructure / LinkDocumentLayers commands."
                )
            if _TOKEN_BLIND_LENS_RE.search(line) and (rel, line.strip()) not in ALLOWED_TOKEN_BLIND_LENS_LINES:
                raise ValueError(
                    f"UI hygiene violation at {rel}:{line_no}: Token-blind CascadeLens call in UI; use `CascadeLens::for_project(project, ...)` or `.with_project_styles(...)`."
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


def _parse_mcp_tool_specs(mcp_text: str):
    specs = {}
    for match in re.finditer(
        r'ToolSpec\s*\{\s*name:\s*"([a-z0-9_]+)"(.*?)\n\s*\},',
        mcp_text,
        re.S,
    ):
        name, body = match.group(1), match.group(2)
        act_match = re.search(
            r'"action"\s*:\s*\{\s*"type"\s*:\s*"string"\s*,\s*"enum"\s*:\s*\[(.*?)\]',
            body,
            re.S,
        )
        if act_match:
            specs[name] = set(re.findall(r'"([a-z0-9_]+)"', act_match.group(1)))
        else:
            specs[name] = None
    return specs


def _mcp_tool_dispatch_literals(root: Path):
    tool_files = {
        "navigate_and_select": (
            "crates/desegnos-desktop/src/mcp_parity.rs",
            "crates/desegnos-ui/src/app/mcp_bridge.rs",
        ),
        "manage_structure": ("crates/desegnos-desktop/src/mcp_parity_structure.rs",),
        "clipboard_action": ("crates/desegnos-desktop/src/mcp_parity_structure.rs",),
        "create_and_transform": ("crates/desegnos-desktop/src/mcp_parity_design.rs",),
        "inspect_and_edit_properties": ("crates/desegnos-desktop/src/mcp_parity_design.rs",),
        "manage_requests_and_search": ("crates/desegnos-desktop/src/mcp_parity_workflow.rs",),
        "manage_project_lifecycle": ("crates/desegnos-desktop/src/mcp_parity_workflow.rs",),
    }
    literals_by_tool = {}
    for tool, rel_paths in tool_files.items():
        combined = []
        for rel in rel_paths:
            path = root / rel
            if path.is_file():
                combined.append(_strip_cfg_test_items(path.read_text(encoding="utf-8")))
        if combined:
            text = "\n".join(combined)
            literals_by_tool[tool] = set(re.findall(r'"([a-z0-9_]+)"', text))
    return literals_by_tool


def check_mcp_parity_matrix(root: Path):
    matrix_path = root / "docs/mcp-parity-matrix.json"
    if not matrix_path.is_file():
        raise ValueError("Missing docs/mcp-parity-matrix.json (DES-372 MCP parity drift gate).")
    matrix = json.loads(matrix_path.read_text(encoding="utf-8"))

    keymap_path = root / "crates/desegnos-ui/assets/keymap.json"
    cmds_path = root / "crates/desegnos-desktop/commands.txt"
    core_cmd_path = root / "crates/desegnos-core/src/commands.rs"
    mcp_tools_path = root / "crates/desegnos-desktop/src/mcp_tools.rs"

    keymap_actions = {
        item["action"]
        for item in json.loads(keymap_path.read_text(encoding="utf-8"))
    }
    native_rpcs = {
        line.strip()
        for line in cmds_path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    }
    core_text = core_cmd_path.read_text(encoding="utf-8")
    enum_match = re.search(r"pub enum Command \{(.*?)\n\}", core_text, re.S)
    if not enum_match:
        raise ValueError("Could not parse pub enum Command in crates/desegnos-core/src/commands.rs.")
    core_commands = set(
        re.findall(r"^\s{4}([A-Z][A-Za-z0-9]+)\s*[\{,\(]", enum_match.group(1), re.M)
    )
    mcp_text = mcp_tools_path.read_text(encoding="utf-8")
    tool_specs = _parse_mcp_tool_specs(mcp_text)
    registered_tools = set(tool_specs.keys())
    dispatch_literals = _mcp_tool_dispatch_literals(root)

    for tool, advertised_actions in tool_specs.items():
        if advertised_actions is None:
            continue
        if tool in dispatch_literals:
            unhandled = sorted(advertised_actions - dispatch_literals[tool])
            if unhandled:
                raise ValueError(
                    f"MCP tool '{tool}' advertises unhandled action(s) in schema: {', '.join(unhandled[:10])}"
                )

    summary = matrix.get("summary")
    for section_name, expected_keys in (
        ("keymapActions", keymap_actions),
        ("nativeRpcs", native_rpcs),
        ("coreCommands", core_commands),
    ):
        section = matrix.get(section_name)
        if not isinstance(section, dict):
            raise ValueError(f"docs/mcp-parity-matrix.json missing object section '{section_name}'.")
        actual_keys = set(section.keys())
        missing = sorted(expected_keys - actual_keys)
        if missing:
            raise ValueError(
                f"Unmapped {section_name} in docs/mcp-parity-matrix.json: {', '.join(missing[:10])}"
            )
        stale = sorted(actual_keys - expected_keys)
        if stale:
            raise ValueError(
                f"Stale {section_name} in docs/mcp-parity-matrix.json: {', '.join(stale[:10])}"
            )
        counts = {"covered": 0, "planned": 0, "owner_only": 0}
        for key, entry in section.items():
            if not isinstance(entry, dict):
                raise ValueError(f"Matrix entry {section_name}.{key} must be an object.")
            status = entry.get("status")
            if status not in ("covered", "planned", "owner_only"):
                raise ValueError(f"Invalid status '{status}' for {section_name}.{key}.")
            counts[status] += 1
            if not str(entry.get("handler") or "").strip():
                raise ValueError(f"Missing handler trace for {section_name}.{key}.")
            if status == "covered":
                tool = str(entry.get("mcpTool") or "").strip()
                if tool not in registered_tools:
                    raise ValueError(
                        f"Covered entry {section_name}.{key} references unregistered MCP tool '{tool}'."
                    )
                advertised_actions = tool_specs[tool]
                mcp_action = str(entry.get("mcpAction") or "").strip()
                if advertised_actions is not None:
                    if not mcp_action:
                        raise ValueError(
                            f"Covered entry {section_name}.{key} targets grouped MCP tool '{tool}' without a canonical mcpAction."
                        )
                    if mcp_action not in advertised_actions:
                        raise ValueError(
                            f"Covered entry {section_name}.{key} references non-advertised action '{mcp_action}' on MCP tool '{tool}'."
                        )
                    if tool in dispatch_literals and mcp_action not in dispatch_literals[tool]:
                        raise ValueError(
                            f"Covered entry {section_name}.{key} references unimplemented action '{mcp_action}' on MCP tool '{tool}'."
                        )
                elif mcp_action:
                    raise ValueError(
                        f"Covered entry {section_name}.{key} sets mcpAction '{mcp_action}' on standalone MCP tool '{tool}'."
                    )
                if not str(entry.get("readback") or "").strip() or not str(entry.get("verification") or "").strip():
                    raise ValueError(f"Covered entry {section_name}.{key} missing readback or verification.")
            elif status == "planned":
                ticket = str(entry.get("childTicket") or "").strip()
                if not re.match(r"^DES-\d+$", ticket):
                    raise ValueError(f"Planned entry {section_name}.{key} missing valid childTicket.")
                if not str(entry.get("mcpTool") or "").strip():
                    raise ValueError(f"Planned entry {section_name}.{key} missing target mcpTool.")
            else:
                if not str(entry.get("ownerOnlyReason") or "").strip():
                    raise ValueError(f"Owner-only entry {section_name}.{key} missing concrete ownerOnlyReason.")
        if isinstance(summary, dict) and isinstance(summary.get(section_name), dict):
            sec_summary = summary[section_name]
            expected_summary = {
                "covered": counts["covered"],
                "planned": counts["planned"],
                "owner_only": counts["owner_only"],
                "total": len(section),
            }
            if sec_summary != expected_summary:
                raise ValueError(
                    f"Summary mismatch for {section_name}: expected {expected_summary}, found {sec_summary}."
                )

    semantic_contracts = (
        ("keymapActions", "saveAs", "manage_project_lifecycle", "save_as"),
        ("keymapActions", "pasteChoice", "clipboard_action", "paste_choice"),
    )
    for section_name, key, expected_tool, expected_action in semantic_contracts:
        entry = matrix.get(section_name, {}).get(key, {})
        actual_pair = (entry.get("mcpTool"), entry.get("mcpAction"))
        if actual_pair != (expected_tool, expected_action):
            raise ValueError(
                f"Semantic parity violation for {section_name}.{key}: expected "
                f"{expected_tool}/{expected_action}, found {actual_pair[0]}/{actual_pair[1]}."
            )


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
            check_mcp_parity_matrix(root)
        elif args.check == "warnings":
            check_warnings(sys.stdin.read())
        else:
            check_tests(sys.stdin.read())
    except (ValueError, KeyError, TypeError, OSError) as error:
        parser.exit(1, f"Repo policy: {error}\n")


if __name__ == "__main__":
    main()
