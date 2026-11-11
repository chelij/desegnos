# GPUI frontend migration

The normal editor now runs in GPUI. `npm run desktop`, `npm run dev`, `npm run gpui` and the old `prototype:gpui` alias all launch `desegnos-gpui`. The packaged `desegnos` entry point also launches GPUI. The synthetic benchmark is retired.

This remains a migration in progress. Implemented controls and passing checks do not establish full parity with the previous frontend.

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

- Full workspace: **486 Rust tests passed** after the atomic mixed-paste/transform changes. Final check logs are in `test-results/gpui-migration-checks/`.
- Workspace Clippy with warnings denied, generated contracts, TypeScript checks, launcher argument/environment tests and release orchestration checks have passed.
- Private native-service check: `test-results/gpui-services-3MFWnY` verifies project edits, undo/redo, saving, preview HTTP delivery, history/recent, stale/unknown request rejection, stale updater rejection, zero editor webviews, isolated storage, appearance and validated dock-setting persistence.
- Normal entry point: `test-results/gpui-editor-ogOUQ1` verifies startup without input, real project saving, native text entry, undo/redo, resizing, proportional selection resizing, Alt copies, Shift axis locking, inline text commit/cancel, mixed clipboard/deletion/resizing with one-step undo, dark appearance, dock persistence, visible responsive-width changes with saved sizes preserved, latest-edit idle recovery, website browser creation/closure and clean exit. The gallery check covers its empty state; populated imported catalogues need additional workflow coverage.
- Current release build: `test-results/gpui-editor-7keMUo` passes the same editor workflow through the release `desegnos` entry point. Both executable builds, sidecar preparation and release orchestration passed; this check does not install a distribution package.
- The restart handoff test runs a local fake host and entry point, proving graceful host shutdown and that `--gpui-backend` does not reach the restarted app. A real signed update has not been downloaded or installed during these checks.
- GUI checks run on guarded virtual displays with private data and a private session bus. They check the original desktop connection after cleanup.

## Remaining work

- Finish the remaining interaction audit: direct request-area manipulation, mixed-item alignment/nudging, and rich clipboard interchange with the previous frontend's HTML clipboard format. The GPUI clipboard carries its own typed metadata and pictures.
- Finish Windows updater process handoff and validate real signed-package installation/restart on supported platforms.
- Validate the remaining history, import, Play, AI and export workflows end to end. Paid provider calls have not been made as part of this migration.
- Validate installer contents and runtime behavior on macOS/Windows and pure Wayland. Linux is the verified runtime environment.
- Keep this status honest; do not describe the entire frontend migration as finished while these items remain.

## Launch and rollback

```sh
npm run desktop
npm run desktop -- --no-build
npm run release:local
```

Build wrappers prepare the pinned SDK fixes before Cargo resolves the workspace. Keep the `desegnos` service/entry executable beside `desegnos-gpui` when running unpackaged builds.

The previous frontend source remains under `src/` for parity work; `dev:web` and `build:web` expose that development reference. Native releases use `src-tauri/native-host/index.html`. Git retains the original launch/build configuration; temporary files under `/tmp` are not a durable rollback source. Project files and real user storage have not been migrated or rewritten by the private checks.
