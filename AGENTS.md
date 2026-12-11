# Desegnos

Start at [the project map](docs/PROJECT_MAP.md). GPUI owns the editor; `src-tauri/` owns desktop integration and the native backend.

## Working on this repo

- Preserve unrelated edits and user projects. Never copy or sync `target/`. Don't commit, sync, publish or swap installed binaries without authorization. If asked to use `wsync`, know that it requires a clean worktree and talks to the LAN mirror, not GitHub.
- Use a private display and synthetic projects for desktop tests. Don't start or replace the user's live editor. Review isolated worker diffs, then verify the combined change.
- Keep the 100× measured speed and half-code targets open (104,972-line original Rust baseline; comment removal is not simplification). Keep the empty-editor baseline within 512 MiB. Use like-for-like measurements and separate native timing from visible interaction.
- Run the relevant native probes in `tests/native/` and `cargo test --locked -p desegnos-core -p desegnos-storage`. See [the checks](.github/workflows/checks.yml) for architecture, build profiles, exact-byte storage, recovery, and transition requirements. Past results, designs and rejected attempts are in the [December performance log](docs/EDITOR_PERFORMANCE_LOG_2026_12.md), not the starting instructions.

## Editor data flow

- Native replies serialize the typed result straight to JSON. For workspace replies, the
  editor can advertise its adopted `pictureCache` (project id and sorted picture ids).
  When the ids match, the native serializer skips `project.pictures` and returns
  `picturesOmitted` and `pictureIds`; the editor verifies them before merging its cache.
  First open, project replacement, and explicit resync retain full replies. Picture ids are
  content addresses, so an unchanged id set means unchanged bytes.
- Keep picture decoding out of the per-edit path: `Session::adopt` trusts a native reply,
  `prune_unreferenced_pictures` sweeps edits without decoding, and `write_parts` reuses the
  stored blob for a picture the current manifest already lists.
- Canvas tiles embed pictures scaled to the tile pixel bucket (`canvas_pictures_for`), so a
  large photo is decoded once, not once per visible tile. Zooming past a bucket rebuilds the
  surfaces; never embed a full-resolution picture in a canvas snapshot.
- Autosave skips a write when the session revision and SQLite change token (pre-write
  `PRAGMA data_version` plus this connection's post-write `total_changes`) match the last
  successful write. Saves, recovery, branch switches, file replacement and discard reset that
  mark; failures record nothing so the next tick retries, and another connection's discard
  changes `data_version` to force a fresh write.
- Rename has a compact native request (`rename_project` with `revision` and `name`) and returns
  only name, revision, history and workspace metadata. The editor patches those without
  adopting the project or rebuilding canvas surfaces.
- Geometry edits can use `edit_project_delta` with project id and base revision. The host
  still executes the normal command and history path. Sparse same-page changes can contain
  more than the requested layers; the editor checks the base revision and layer ids before
  adopting them. Reorders or broad/global edits return the complete workspace. The editor
  reuses unrelated canvas surfaces and hit regions only when no picture, identity, playback,
  width preview or dependent internal embed needs a general refresh.
- The responsive journal only handles isolated geometry edits on simple visual roots with
  automatically managed narrower sizes. Preserve the full edit path for overlap, manual
  overrides, Fit and linked content; use the full project as the parity oracle. A compact
  receipt cannot represent changed boundary heights, so return full state in that case.
- Explicit recovery loads its selected autosave once under ownership. Keep saved-head
  validation and refresh the recovery list after activation. A saved manifest can map more
  than one part name to the same address; batched loads must reconstruct every name.
- A multi-boundary Properties edit is one atomic canvas command and one history entry.
  Single-boundary edits keep their existing command.

- Both responsive edit paths share one base sibling preparation across narrower sizes.
  It is local to one edit; base structure must remain unchanged while the linked sizes
  are being adapted. Do not cache across project revisions or duplicate packing rules.

- Undo/Redo can opt in to the existing compact geometry receipt with the current project
  id and revision. Snapshot steps, broad changes, linked boundary height changes, and
  generation metadata still return full state. The editor captures the revision at send
  time and resynchronizes instead of replaying stale history.

## Rendering and pictures

- `npm run desktop` paints frames with the GPU (Vulkan). `--software` is the fallback for
  machines without a usable Vulkan device; the native checks always force software on purpose.
- Canvas tiles rasterise each boundary once per batch: parse and draw the surface, decode its
  pictures once, then cut the tiles. Never go back to one resvg pass per tile.
- Picture scaling runs on the background executor; no canvas copy or thumbnail may decode on
  the UI thread.
- Local picture imports are re-encoded to the same 2x`DEFAULT_PICTURE_WIDTH` ceiling website
  import uses, on the background executor; never store a camera original in a project.

## Generation clarifications

- Open-ended requests may pause after one bounded planner round with a short question. The
  planner only runs on the existing lightweight planning providers (`local` and `opencodeGo`
  with API-key authentication); other providers generate directly. Requests that explicitly
  ask for online search skip the planner.
- Questions never create a job, add a request or touch the canvas. The selected element ids,
  reference ids, project id and revision are frozen in
  `generation/<project>/clarification.json`; an answer or "Generate anyway" resumes exactly
  those targets. At most two questions are asked, then the final draft proceeds.
- User-authored request/question/answer turns are bounded, stored per project, included in the
  next planner prompt and in the final frozen requirements as a clarification section. Answers
  do not expand target scope; normal scope validation and review remain unchanged.
