# GPUI frontend migration

The normal editor now runs in GPUI. `npm run desktop`, `npm run dev`, `npm run gpui` and the old `prototype:gpui` alias all launch `desegnos-gpui`. The packaged `desegnos` entry point also launches GPUI. The synthetic benchmark is retired.

The port is feature-complete on Linux against the previous frontend's smoke flow; the items under Known differences and Remaining work are what still separates it from full parity.

## Architecture

- `crates/desegnos-ui` owns the native editor, inputs, canvas, selection, panels and browser integration.
- The existing native host owns project mutations, validation, SQLite history, recovery, files, credentials, AI and export. GPUI calls its registered operations over inherited stdin/stdout pipes. There is no network command endpoint.
- `src-tauri/build.rs` generates dispatch from the same command registry and Rust function signatures. The host creates **zero editor webviews** in `--gpui-backend` mode.
- WebKit/Wry browser children render exported websites and website import captures. React does not render the editor.
- Canvas drawing uses the core's exact SVG/export renderer, including glyph outlines, images and layouts. Visible tiles bound texture size. The native frontend never substitutes benchmark rectangles for project content.
- Linux launch uses the verified X11 path for browser children. A pure Wayland browser embedding path remains unverified.

## Implemented

- Home, templates, recent/pinned projects, project tabs, open/save/copy, save conflicts, recovery, dirty-close protection and idle autosave.
- Boundaries, linked/custom sizes, output types, neighbour placement, elements, shapes, text, pictures, form/media/code settings, notes, references, pointers and clash review.
- Selection across layers, references, pointers and requests; marquee; mixed layer/reference drag and resize; proportional selection/group resizing; Alt-drag duplication; alignment guides; modifier keys; pixel/percent grid; pan/zoom; ordering, alignment, grouping/linking, clipboard and file drop. Mixed paste and transforms validate together and undo as one edit.
- Direct text editing on the canvas, including multiline input, focus commit and Escape cancellation. Multiline Properties fields retain newlines rather than committing on Enter.
- Native Properties and virtualized Layers, layer drag/reparent, editing scopes, layouts, sizing, typography, reusable styles, project brief and scoped design rules/exceptions.
- Requests, area shapes, attachments, per-layer context, AI providers/accounts/access/models/pricing, explicit cost review, generation status/history, apply/discard/retry and decision review.
- Website import/extraction and reviewed brand findings, logos, photos, content and source pages. The project picture gallery has searchable Pictures/Logos/Photos tabs, bounded background thumbnail loading and native insertion.
- Play actions/presentation, browser preview with reload/external-browser controls, preview Escape handling, responsive boundary-width preview, export and export-folder/browser actions. Width preview uses the website's breakpoint choice without editing saved sizes or history.
- Command palette, shortcut map, saved views/minimap, appearance, persistent resizable/collapsible docks and activity feedback.
- Release building and CI bundle preparation include the GPUI executable as a sidecar. Native releases embed an empty host page rather than the previous React editor.
- Signed update download/install progress and restart controls, with save-all or recovery before installation. Restart waits for the old services to exit and launches the normal entry without the service-host argument. Linux self-install is available only for AppImage; Windows GPUI currently uses the release page because its installer also needs to retire the separate frontend process.

## Verification

Last full pass: 2026-11-14, on Linux (X11 via Xvfb), debug and release builds.

- Full workspace: **533 Rust tests passed**. Workspace Clippy with warnings denied is clean. Generated contracts are current (`npm run generate:contract`).
- Private native-service check (`tests/native/gpui-services.mjs`): passes. Evidence: `test-results/gpui-services-WCAImY`.
- Normal entry point (`tests/native/gpui-editor.mjs`): passes. Evidence: `test-results/gpui-editor-cfS7Pc`. It covers startup, saving, rename, native and inline text entry, undo/redo, resizing, mixed clipboard/deletion/resizing with one-step undo, autosave recovery, responsive-width preview, dark appearance and dock persistence. The debug build applies typed text slowly under software rendering, so the check waits about 1.5 s around inline text edits.
- Release build (`npm run release:local`): passes, including the same editor workflow through the release `desegnos` entry point. It does not install a distribution package.
- Visual parity: `tests/native/gpui-visual.mjs` drives the GPUI app through the same 41 states as the Tauri reference (`test-results/visual-audit/tauri/`, captured from the previous frontend) and writes same-named shots to `test-results/visual-audit/gpui/`. All 41 states capture without a crash. All 41 pairs were read on 2026-11-13; the 13 differences found were fixed and the affected pairs re-read. All 41 dark pairs were read too; the four differences found there were fixed. `GPUI_VISUAL_THEME=dark` captures the dark theme into `gpui-dark/`, against `tauri-dark/` (from `DESEGNOS_SMOKE_SHOTS=1 DESEGNOS_SMOKE_THEME=dark node tests/native/canvas-smoke.mjs --skip-build`). The capture clicks by window coordinates, so layout changes need its constants updated.
- GUI checks run on guarded virtual displays with private data and a private session bus. They check the original desktop connection after cleanup.

## Known differences from the previous frontend

Parity with the previous frontend comes first; GPUI-only improvements wait until this list is empty.

- Keyboard shortcuts section headings and the Home heading have no letter spacing: this GPUI build cannot render it.
- A narrowed text layer keeps its saved width and does not re-wrap, as before, but its selection box follows the saved width where the previous frontend's box hugs the glyphs.
- Reduced motion is read from GTK's animation setting; desktops that do not mirror it there still get the fades.
- On a dark page the new-text draft is drawn dark until it is committed; the previous frontend shows the light colour while typing.
- Remembered stroke and text colours and the dark-page defaults apply to drawn layers only, not to panel insert, paste or drop.
- Boundary-to-boundary alignment snapping while drawing a page is not ported.
- Matched from the previous frontend's source on 2026-11-14 but not exercised in the running app: fit selection, zoom rectangle and Play fit margins, staged Escape, notice fades and replay, the disabled Grid Save button (invalid, busy, saving), palette Home/End, Ctrl+Enter in text, Alt while drawing a page, remembered stroke and text colours, light defaults on dark pages, the per-project export folder, and pasting the HTML clipboard entry from another window.

Not differences: the reference shots show the canvas 65 px further left from state 28 on. Nothing in the previous frontend's source pans the canvas when a panel opens; the shift comes from the smoke test's own focus calls scrolling the canvas container.

## Remaining work

- Finish Windows updater process handoff and validate real signed-package installation/restart on supported platforms. A real signed update has not been downloaded or installed.
- Validate installer contents and runtime behavior on macOS/Windows and pure Wayland. Linux is the verified runtime environment.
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
