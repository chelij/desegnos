# Architecture Invariants

Load this document before modifying workspace/delta/undo replies, picture decoding or tile rendering, autosave/recovery, per-layout ownership, or generation clarifications.

## Editor data flow

- **Workspace picture cache:** In-process `desegnos-desktop` command replies serialize typed results straight to JSON. When the editor advertises its adopted `pictureCache` (project id + sorted picture ids) and the ids match, the serializer omits `project.pictures` and returns `picturesOmitted` and `pictureIds` (verified by the editor before merging). First open, project replacement, and explicit resync return full replies. Picture ids are content addresses.
- **No per-edit decoding:** `Session::adopt` trusts native replies, `prune_unreferenced_pictures` sweeps edits without decoding, and `write_parts` reuses stored blobs already listed in the current manifest.
- **Tile-bucket pictures:** Canvas tiles embed pictures scaled to the tile pixel bucket (`canvas_pictures_for`) so each photo is decoded once, not per visible tile. Zooming past a bucket rebuilds surfaces; never embed full-resolution pictures in a canvas snapshot.
- **Autosave change token:** Skip autosave when session revision and SQLite change token (pre-write `PRAGMA data_version` + connection post-write `total_changes`) match the last successful write. Reset the mark on save, recovery, branch switch, file replacement, and discard; record nothing on failure so the next tick retries.
- **Compact rename:** `rename_project` (`revision`, `name`) returns only name, revision, history, and workspace metadata; patch without adopting the project or rebuilding canvas surfaces.
- **Compact geometry edits:** `edit_project_delta` (project id, base revision, owning page/layout) runs the normal command/history path. Sparse same-page changes may include extra layers; verify base revision and layer ids before adopting. Use full validation for nested/Fit content, and return full state for reorders or broad/global edits. Reuse unrelated canvas surfaces/hit regions only when no picture, identity, playback, width preview, or dependent internal embed needs a general refresh.
- **Per-layout ownership:** Each `(page, layout)` owns its artwork and page code; edit only the active one (copying/adapting requires an explicit command). In the default desktop build, `PageSize` owns one `SharedPageCode`. Open, recovery, and saved history reject model-backed layouts before changing the active session or its recovery files. Historical format tests enable `legacy-layout-fixtures` through dev dependencies.
- **Explicit recovery:** Load the selected autosave once under ownership, keep saved-head validation, and refresh the recovery list after activation. Batched manifest loads must reconstruct every part name when multiple names map to the same address.
- **Multi-boundary Properties:** One atomic canvas command and one history entry; single-boundary edits keep their existing command.
- **Compact Undo/Redo:** May opt in to the compact geometry receipt with current project id and revision; snapshot steps, broad changes, and generation metadata return full state. Capture revision at send time and resynchronize instead of replaying stale history.

## Rendering and pictures

- `npm run desktop` renders with GPU (Vulkan); `--software` is the fallback (native checks force software on purpose).
- Rasterize each boundary once per batch (parse, draw surface, decode pictures once, then cut tiles); never run one `resvg` pass per tile.
- Run picture scaling and local import re-encoding (`2x DEFAULT_PICTURE_WIDTH` ceiling, matching website import) on the background executor; never decode on the UI thread or store camera originals.

## Generation clarifications

- Open-ended requests may pause after one bounded planner round with a short question (max 2 questions before proceeding). Planner runs only on `local` and `opencodeGo` (API-key auth); other providers and requests explicitly asking for online search generate directly.
- Questions never create a job, add a request, or touch the canvas. Freeze selected element ids, reference ids, project id, and revision in `generation/<project>/clarification.json`; an answer or "Generate anyway" resumes those exact targets.
- Store bounded user-authored request/question/answer turns per project, include them in the next planner prompt and final frozen requirements, and keep normal scope validation/review unchanged (answers do not expand target scope).
