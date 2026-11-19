# GPUI frontend migration

The normal editor now runs in GPUI. `npm run desktop`, `npm run dev`, `npm run gpui` and the old `prototype:gpui` alias all launch `desegnos-gpui`. The packaged `desegnos` entry point also launches GPUI. The synthetic benchmark is retired.

The port is feature-complete on Linux against the previous frontend's smoke flow; the items under Known differences and Remaining work are what still separates it from full parity.

## Architecture

- `crates/desegnos-ui` owns the native editor, inputs, canvas, selection, panels and browser integration.
- The existing native host owns project mutations, validation, SQLite history, recovery, files, credentials, AI and export. GPUI calls its registered operations over inherited stdin/stdout pipes. There is no network command endpoint.
- `src-tauri/build.rs` generates dispatch from the same command registry and Rust function signatures. The host creates **zero editor webviews** in `--gpui-backend` mode.
- WebKit/Wry browser children render exported websites and website import captures. React does not render the editor.
- Canvas drawing uses the core's exact SVG/export renderer, including glyph outlines, images and layouts. Visible tiles bound texture size. The native frontend never substitutes benchmark rectangles for project content.
- Linux uses the embedded browser on X11. On pure Wayland, the preview opens in a native window and website extraction runs in a GTK container with no mapped window.

## Implemented

- Home, templates, recent/pinned projects, project tabs, open/save/copy, save conflicts, recovery, dirty-close protection and idle autosave.
- Boundaries, linked/custom sizes, output types, neighbour placement, elements, shapes, text, pictures, form/media/code settings, notes, references, pointers and clash review.
- Selection across layers, references, pointers and requests; marquee; mixed layer/reference drag and resize; proportional selection/group resizing; Alt-drag duplication; alignment guides; modifier keys; pixel/percent grid; pan/zoom; ordering, alignment, grouping/linking, clipboard and file drop. Mixed paste and transforms validate together and undo as one edit.
- Direct text editing on the canvas, including multiline input and committing edits on focus loss or Escape. Multiline Properties fields retain newlines rather than committing on Enter.
- Native Properties and virtualized Layers, layer drag/reparent, editing scopes, layouts, sizing, typography, reusable styles, project brief and scoped design rules/exceptions.
- Requests, area shapes, attachments, per-layer context, AI providers/accounts/access/models/pricing, explicit cost review, generation status/history, apply/discard/retry and decision review.
- Website import/extraction and reviewed brand findings, logos, photos, content and source pages. The project picture gallery has searchable Pictures/Logos/Photos tabs, bounded background thumbnail loading and native insertion.
- Play actions/presentation, browser preview with reload/external-browser controls, preview Escape handling, responsive boundary-width preview, export and export-folder/browser actions. Width preview uses the website's breakpoint choice without editing saved sizes or history.
- Command palette, shortcut map, saved views/minimap, appearance, persistent resizable/collapsible docks and activity feedback.
- Release building and CI bundle preparation include the GPUI executable as a sidecar. Native releases embed an empty host page rather than the previous React editor.
- Signed update download/install progress and restart controls, with save-all or recovery before installation. Restart waits for the old services to exit and launches the normal entry without the service-host argument. Linux self-install is available only for AppImage; Windows GPUI currently uses the release page because its installer also needs to retire the separate frontend process.

## Verification

The November 18, 2026 Linux check used guarded X11 virtual displays, software Vulkan and private project data. Each automated GUI check verified the original desktop connection after cleanup.

- All **533 Rust tests passed**, including two regressions for moving responsive layers between pages and undoing the move. Workspace Clippy passed with warnings denied.
- The native services check passed. Debug and release builds passed the normal editor workflow, including inline multiline editing, undo/redo, responsive preview, idle recovery and saved project contents. The release check builds and runs the local binary. The evidence directories under `test-results/` are `gpui-services-SIoe6u`, `gpui-editor-zjcOMS` (debug) and `gpui-editor-xwanp7` (release).
- The visual check captured **41/41 states in light and 41/41 in dark**. It verifies the queued requests and their targets, the saved project on disk and the reopened project title before capturing those states. Both runs produced the reference filenames and dimensions. Screenshots support visual comparison with the Tauri reference. See `test-results/gpui-visual-04FvC4` and `test-results/gpui-visual-MWTQnL`. The images are in `test-results/visual-audit/gpui` and `gpui-dark`, alongside the earlier Tauri captures.
- In a multi-size Website project, the Properties scope buttons showed both full labels and switched scope. The click-through covered field arithmetic, scrubbing and validation, hover and marquee selection, modifier-click selection, linked-size highlighting, resize cursors, the command palette and the Layers context menu. In the Layers tree, Down and Up selected adjacent rows, and hovering a layer in a linked size showed the correct tooltip.
- The clipboard check used a separate application offering only HTML and verified the pasted layer by its unique name. A private restart exposed the recovery and discard dialogs. Cancelling discard and recovering restored the edited project. Dragging a layer from the responsive page to a single-size page then saved it on the destination. See `test-results/manual-F1xjRp`, `manual-TppAeM`, `manual-fAfRM6` and `manual-DqVpgd`.

### Linux browser and interaction checks, November 19

- The normal launcher opened the editor on a private headless Sway output with Xwayland disabled, no `DISPLAY`, and software Vulkan. Importing a local HTML file produced an autosaved page with Desktop and Phone sizes and the expected text layer. Sway showed only the editor after import. The preview rendered the imported text in its own `xdg_shell` window. Escape with the page focused and the window manager’s Close action returned to the editor. See `test-results/wayland-audit-n19/`.
- The interaction check on X11 verified canvas context menu navigation, keyboard tabs in Project brief, the palette over Grid settings, saving Grid settings, dropping a layer outside all pages, Alt-dragging a note, the pointer dock and opacity drag with one-step Undo. The saved project confirms the outside-page conversion, the note keeping its ID and moving, and the opacity changing from 100% to 47% and back. The shortcut bundle includes all 91 bindings from the reference, and the shortcut panel was exercised through its last group. See `test-results/drive-J8dKdU/verified/`.
- Reduced-motion support reads the desktop’s Settings portal in addition to GTK’s animation preference. A change applies when the next palette or notice animation starts. The editor queried a simulated Settings portal on a private session bus. The Rust tests cover both portal reply forms, setting changes, unknown values and precedence.
- The debug build, all 538 Rust tests, Clippy, the native service check and the local release editor check passed. The X11 visual checks recorded all 41 states in each theme. The GUI checks confirmed the desktop connection after cleanup.

## Known differences from the previous frontend

Parity with the previous frontend comes first; GPUI-only improvements wait until this list is empty.

On 2026-11-14 eight read-only audits (Properties, Layers, canvas, commands and shortcuts, Home and Preferences, side panels, AI surfaces, dialogs and notices) compared the two frontends' source and reported 115 differences. Each went to its own fix run, which first re-checked the claim against the previous frontend: 105 were fixed and 10 skipped as wrong or already fixed. One fix was wrong and was reverted after measurement: the Home tile preview follows the 180x120 drawing (138 px), not the CSS 8:5 bed.

Still different or unproven:

- Short labels use the reference letter spacing. Long names and complex scripts keep native text shaping.
- Individual interaction verification is still open for parts of the November 14 audit, including the AI model refresh and generation history flows and parts of the Home, Layers style and export workflows.

Not differences: the reference shots show the canvas 65 px further left from state 28 on. Nothing in the previous frontend's source pans the canvas when a panel opens.

## Remaining work

- Finish Windows updater process handoff and validate real signed-package installation/restart on supported platforms. A real signed update has not been downloaded or installed.
- Validate installer contents and runtime behavior on macOS and Windows.
- Paid AI provider calls have not been made as part of this migration; generation is verified up to the cost review and the not-connected error path.
- Keep this status honest; do not describe the entire frontend migration as finished while these items remain.

## Launch and rollback

```sh
npm run desktop
npm run desktop -- --no-build
npm run release:local
```

Build wrappers prepare the pinned SDK fixes before Cargo resolves the workspace. Keep the `desegnos` service/entry executable beside `desegnos-gpui` when running unpackaged builds.

The previous frontend source remains under `src/` for parity work; `dev:web` and `build:web` expose that development reference. Native releases use `src-tauri/native-host/index.html`. Git retains the original launch/build configuration; temporary files under `/tmp` are not a durable rollback source. Project files and real user storage have not been migrated or rewritten by the private checks.
