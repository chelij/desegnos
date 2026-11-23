# Handoff — GPUI parity, 2026-11-15

## Goal
Finish GPUI parity with the Tauri/React editor (`src/` is the read-only reference), then click through the app to prove the fixes work. Done means `tests/native/gpui-editor.mjs`, `gpui-services.mjs`, `gpui-visual.mjs` (light and dark, 41/41), `npm run release:local`, `npm test` and `npm run check:rust` all pass, and the work is committed (named files only, never pushed).

## State
- `main` is at `755aba7`. All earlier parity work is committed there.
- **Uncommitted on main:**
  - `scripts/xvfb.mjs`: `xvfbEnvironment` now sets `VK_DRIVER_FILES`/`VK_ICD_FILENAMES` to lavapipe (`/usr/share/vulkan/icd.d/lvp_icd.json`), so Xvfb checks never use the real NVIDIA GPU.
  - `crates/desegnos-ui/src/app/properties.rs`: the Properties title row uses `justify_between` and drops `flex_1` from the name, matching React's `.dock-layer-title` (`flex-wrap` plus `space-between`). "This size / All sizes" now wraps under the name instead of squeezing it.
- **Worktrees to merge, unbuilt and untested:**
  - `.worktrees/reqhandles` (`port/reqhandles`, `3c8b6b13`): a selected request area looks like React's (no selection handles).
  - `.worktrees/layerhl` (`port/layerhl`, `bb242aab`): Layers highlights the same rows React does when several are selected.
  - `.worktrees/tracking` (`port/tracking`): a `theme::tracked()` per-character letter-spacing helper, applied to the React elements that use CSS `letter-spacing`. **The pi run was stopped mid-task on request.** It left 6 files edited (52+/14−), uncommitted and unbuilt. Review `git -C .worktrees/tracking diff`. Then finish the remaining elements: h1 -0.4px, `.wordmark` -0.35px, h1/h2/h3 -0.015em, `.surface-title`/`.log-who`/`.dock-size-tag`/`.canvas-media-kind` at 0.04em, `.shortcut-help h3` 0.04em, and `startPage.css` ~l.108 -0.01em. Also remove the GPUI_PORT.md "no letter spacing" bullet, then commit. Watch for the same flex-basis clipping as problem 1 below.
- PID 2384 is the user's own unrelated `pi` session (from `~`, started 11-13). Leave it alone.

## Why the computer rebooted
At 23:47 on 11-14 the NVIDIA GPU logged an uncorrectable double-bit ECC/SRAM error in its L2 cache (Xid 48, 172, 154). It hit both the test app and Chromium; see `journalctl -b -1 -k | grep Xid`. The test app was rendering on the real GPU because the harness forced only software GL, not software Vulkan. The lavapipe change above fixes that. Under lavapipe the "freeze" does not reproduce. The Xid errors themselves point to a possible GPU hardware fault, and the user should watch for them.

## Open problems
1. **"This size" text is clipped** in the Properties segmented control. Cause: `ui::segmented_button` sets `.flex_1()` (basis 0) and `min_w(40)`, and `field_segmented` (`app/property_fields.rs:814`) only adds `.flex_none()`. Each button therefore collapses to 40 px with `overflow_hidden`. Fix: give these buttons auto/content basis (e.g. `.flex_basis(auto)` or don't inherit `flex_1`). Check other `field_segmented` users don't change.
2. Click-through of the audit fixes has barely started. Verified so far:
   - Drawing returns to Select.
   - Escape selects the page.
   - The floating selection bar shows.
   
   Still to do: hover outline, handles/cursors, marquee, Ctrl/Shift-click, drag between pages, number-field arithmetic/scrubbing/validation, Layers keyboard nav/tooltips/context menus, palette, recovery dialogs, HTML clipboard paste from another window.
3. Multi-size (Website template) projects are not covered by the 41 visual states, so test them by hand.

## Tools
- The scratch interactive driver lives in the session scratchpad and was lost on reboot. Recreate it if needed. It runs the debug app on a guarded Xvfb, reads `{"steps":[...]}` commands from a folder and writes window screenshots. It is modelled on `tests/native/gpui-visual.mjs`, using `tests/native/x11-input.py`. That helper's modifiers are `Control/Shift/Alt`; letter keys go through `{"action":"text","text":"r"}`.
- Run `node scripts/gpui.mjs build` before `gpui-editor.mjs`, which doesn't build.
- Workflow: pi does one small task per worktree (`pi -p --no-session "<brief>" < /dev/null > out 2>&1`; briefs say no cargo/builds/tests). Claude merges, builds, tests and commits.

## Next step
Merge `port/reqhandles`, `port/layerhl` and `port/tracking` into main. Fix the segmented-button clipping. Then run `node scripts/gpui.mjs build`, take light and dark visual captures, and run `gpui-editor.mjs`, `gpui-services.mjs`, `npm test`, `npm run check:rust` and `npm run release:local`. Commit the named files, then continue the click-through list. Update `docs/GPUI_PORT.md` "Still different or unproven" as items close.
