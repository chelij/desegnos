# WebMaker (desegnos)

Rust + Tauri desktop app. Cargo workspace under `crates/`, Tauri shell in `src-tauri/`.
`target/` is ignored and enormous (~200G on the desktop); never sync or copy it — each machine builds its own.

## Two machines

- `origin` = GitHub (`chelij/desegnos`), `lan` = `cheli@100.72.51.40:webmaker.git` on mbpserver (tailnet, fast).
- Sync with **`wsync`** (both machines): refuses to run when the tree is dirty, then `pull --rebase lan main` and `push lan main`.
- Workflow: commit, `wsync`, switch machine, `wsync`. Uncommitted work stays on the machine where you made it — that is the one rule that bites.
- A clone is ~40 MB; the first `cargo build` on a new machine takes a while and writes its own `target/`.

## Conventions

- Branch: `main`. Keep GitHub in sync separately (`git push origin main`) — `wsync` only talks to the LAN remote.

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
- Project parts are canonical JSON: an owned value with sorted object keys, written by
  `serde_json::to_vec`. Keep that spelling; blob hashes depend on the exact bytes, including
  escapes and number formatting.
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
- Changed-revision autosaves can reuse unchanged canonical boundary hashes from a bounded
  cache. Confirm the blob still exists in the current transaction and publish the next cache
  only after commit. Keep exact serialized-byte comparisons, including signed zero.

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
- The debug profile optimises every dependency (`[profile.dev.package."*"]`, opt-level 3) and
  leaves workspace crates at opt-level 1. An editor frame is only as fast as GPUI, taffy,
  blade, resvg and usvg, so do not remove those overrides for build-time reasons.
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

## Performance handoff: December 4

- Goals remain 100× speed and half the original 104,972 Rust lines. Report measured workflows, not an app-wide multiplier from a backend timing, and do not count comment stripping as code simplification.
- Read the [morning checklist](test-results/desegnos-morning-checks-20261204/CHECKLIST.md), then check the current dirty diff and [latest Pi integration evidence](test-results/desegnos-pi-integration-20261204/) before resuming. Preserve unrelated work and the commentless baseline.
- The editor build already removes the full resolved-tree copy per prepared size. The shared Undo candidate keeps full snapshot behavior. Combined with the revised overview correction, it passed eight canvas tests, native 24-edit replay and abrupt-exit recovery, and 30 editor checks in an isolated executable. Both patches are now integrated in the normal Cargo dev build; a named rollback and the 275-test Cargo result are in [normal-build evidence](test-results/desegnos-normal-integration-20261204/). The installed build passed all 30 private editor checks. Two same-profile native runs per build on five pages measured 532–772 MiB versus 58–59 MiB of process-private growth and faster native edits; this does not measure display presentation.
- [Shared canvas hit trees](test-results/desegnos-hit-sharing-20261204/RESULT.md) remove repeated descendant copies. Keep one immutable resolved tree per size, IDs cached in hit handles, and root indices inline. Copying a group must still duplicate that selected subtree and renew its IDs. Paired nested preparation measured 66–67→29–31 ms; flatter fixtures overlapped and the full-ID scan did not regress. The revised candidate passed 93 isolated Rust UI tests and 30 native editor checks. The normal build passed 330 Rust checks and launched and dragged successfully in private Wayland. The sampled software-capture bracket is not a paired or physical monitor timing.
- [Fused tile conversion](test-results/desegnos-tile-fused-20261204/RESULT.md) keeps the batch pixmap read-only and converts only requested tile pixels during the crop. One render per batch, old edges and alpha arithmetic, and overview/detail generation guards stay unchanged. Paired CPU results: photo ~128→116–120 ms; two distant missing tiles ~61–63→20 ms. Pixel digests matched, and baseline and candidate each had 12/12 full photo coverage samples on rapid reversal. Installed in the normal build: 331 Rust checks passed, and the installed editor passed the same private 12-sample zoom reversal without a blank crop or a final update requiring mouse movement.
- [Zoom draw profiling](test-results/desegnos-zoom-drawing-20261204/RESULT.md) found expensive intermediate levels during rapid wheel change. Rejected 8/16 MiB CPU tile-cache drafts: some returns improved, but another photo return accrued 1,008 ms of draw work versus 84 ms baseline; settled pixels matched. Installed quiet-wheel detail coalescing: a 45 ms trailing window applies only with a current complete overview. Arm one refresh whenever detail was skipped, including if the deadline crosses mid-walk. Five-return photo draw work 3.36→2.25 s, vectors 1.53→1.10 s, exact settled crop digests. 332 Rust tests and 12/12 private installed zoom coverage samples passed. No tile cache shipped.
- [First high-zoom draw](test-results/desegnos-first-raster-20261204/RESULT.md): preserve isolated artwork compositing while bounding the temporary draw to interior full-quality tiles. Use the existing clipped renderer at edges or for transformed/effect content. The first private editor raster fell 975→646 ms for the photo and 472→123 ms for vectors; all 14 settled comparisons and the mixed page-edge/pan probe matched. The locally relinked editor passed 96 fresh UI tests and 12/12 private zoom samples; the unchanged cached backend/core/storage suite passed 237. Launch the verified development binary with `npm run desktop -- --no-build`. Full Cargo rebuild and physical presentation timings were not verified in this pass.
- Rejected: delaying detail behind an overview. A revision bump with unchanged surface generation can leave a cached overview stale indefinitely under the old replacement rule. The revised Pi draft fixes same-generation stale overview replacement without delay or a second SVG parse. Measure before claiming a speedup.
- The [autosave identity patch](test-results/desegnos-autosave-shared-20261204/RESULT.md) uses a weak root witness without pinning old layers, exact non-root metadata bytes, blob existence inside the same transaction, and the existing cache budget. The full-byte fallback must also check blob existence. The normal build passed 327 Rust checks, exact recovery after two native autosaves, and the private editor launch and menu checks. A five-page synthetic SQLite benchmark measured 13→10 ms for 900 layers and 59–61→52 ms for 2,600 layers after an edit on one page. Physical Wayland frame timing and deleting superseded code remain open.
- For the current batch, wait for every Pi worker, review the isolated diffs, then run one combined verification. Do not launch on the main display or swap the working binary for an unverified candidate.
- [Whole-app export follow-through](test-results/desegnos-whole-app-20261204/follow-through/RESULT.md): installed bounded four-file flushes for the Unix website staging writer after all 59 artifact digests, recovery, nine writer tests and injected flush failure matched. Join before directory sync and atomic publish; fall back to inline flush if worker creation fails. Alternating disk exports took 385–646 ms before and 243–251 ms after in this fixture, two runs per build. Keep every flush and the no-replace safety checks. Normal debug launcher uses the tested backend with `--no-build`. Startup spawn reorder did not help; first-edit autosave took 59 of 65 ms in the isolated disk probe. The next target is the recovery write, not geometry or removal of crash protection.
- [Cold first-edit recovery](test-results/desegnos-whole-app-20261204/recovery-write/RESULT.md): installed bounded four-page CPU encoding batches for a cold, dense project; SQLite writes and FULL commit remain serial. Keep the warm typed-byte fallback (a single canonical-cache variant regressed detached pages). Same-fixture disk autosave median 60→48 ms, native first edit 75→63 ms, no open penalty; all six immediate post-ack kills recovered exact edits and saved heads. Later RAM saves gained under 1 ms of overhead and storage harness peak RSS rose ~3.5 MiB. Do not count this as app-wide speed or physical presentation latency.
- [Startup, AI, and idle pass](test-results/desegnos-whole-app-20261204/three-way/RESULT.md): installed scoped AI completion hints with authoritative reads and 400 ms fallback, and quieter clean idle with an explicit wake when a native command is sent. Final idle median 1,331→583 editor thread switches per 3 s on private X11, not physical presentation. Startup diagnostic only: most of the ~70 ms native startup is before setup; the settings RPC itself was under 1 ms. Do not bypass the authoritative data path or claim faster startup.

- [NVIDIA Wayland backend readiness](test-results/desegnos-whole-app-20261204/backend-ready/RESULT.md): share the compatibility predicate and put the existing flag on the native child at spawn. Keep the host fallback for direct launches. Private real editor startup gave authoritative settings in 159→94 ms from native spawn; no window-map improvement established. X11 settings bounds matched. Installed verified local debug binaries without restarting the editor.

- [Edit feedback, open/recovery, and wheel zoom](test-results/desegnos-whole-app-20261204/three-latency/RESULT.md): keep a single-page release preview until the authoritative edit reply, load typed archive pages with shared picture data, and publish the opaque wheel-focus tile from the same raster. Native 25-page photo open 126→91 ms and crash recovery 289→198 ms; all eight crash checks recovered exact content. Private delayed-resize, rejection, history, and rapid zoom tests passed; no physical display timing. Verified debug binaries installed with rollback. No live restart.

- [Ranked speedup execution](test-results/desegnos-ranked-execution-20261205/RESULT.md): #1 bounded native request buffering and #2 no responsive tree resolution for closed Layers boundaries are installed in the verified debug editor. Real settings RPC with 2,000 advertised picture IDs took 4.23–4.28 ms before and 0.196–0.214 ms after; not edit or presentation latency. 101 UI tests passed and the private editor finished all 30 behavior checks. #3 metadata-only recovery listing deferred because it would hide the existing corrupt-part check. #4 PDF resources staged only. See the rank ledger and rollback in that directory.

- Ranked #4 is now installed in the debug native service. Repeated source images share the exact PDF resource within each deck. A real three-slide export went 59.1→25.6 ms and 1,056,069→32,467 bytes with identical rendered pages; unique-control PDF bytes unchanged. Core/PDF and exact crash-recovery checks passed. Resume at #5; no live restart. See the ranked execution result and PDF rollback.

- Ranked #5 installed: preserve ordered pointer conflicts while grouping equivalent sources and skipping unanimous groups. 1,000 spread pointers ~1.61→0.38 ms in the complete state kernel; 104 core, 7 integration, native response parity and private editor startup/menu checks passed. #6 bounded index not shipped: best modeled savings ~8 µs, shuffled control regressed. #7 SVG parsing is next. No restart; see the ranked execution ledger.

- Ranked #7 installed: reuse at most one parsed non-draft SVG tree across tile batches only when the live source allocation matches. Scaled-photo five-crop probe 728→697 ms, exact pixels; 102 UI and both 12-sample private rapid-zoom checks passed. No physical frame timing or restart. Rank #8 is next.

- Long unbroken text wrapping borrows remaining UTF-8 slices and stops a suffix
  measurement once the monotone nonnegative width crosses the line limit.
  Retain full summation for other metrics and exact per-character additions at
  the split; rounded prefix subtraction can move a character onto another line.

- Website snapshot assets use bounded ordered batches after a small first
  asset, then stay serial after a large asset. Keep projected count and raw
  byte headroom, do not race alternate URLs for the same output file, and
  append CSS discoveries in the original order. Loopback paired fixture and
  private native capture passed; ranked #11 installed in the debug host.

- Tile rendering checks the existing generation epoch before expensive raster
  work and between crop conversions. Keep existing final adoption checks and
  refresh on a revived active epoch so any skipped crops are rescheduled.

- A social image export builds one resolved scene, rasterizes its existing SVG
  string, and retains the same bytes as a companion only when vector-eligible.
  Keep native boundary dimensions and the same PNG raster transform.

- Playback without swaps skips the all-page source lookup but still applies
  hide/show. Nonempty swaps use the existing first matching resolved source.

- Version History lists metadata using one prepared ancestry query and keeps
  existing type/error checks. Save, restore and recovery continue to read real
  manifests; the history-only empty blob projection must not be used there.

- [First LOC cuts](test-results/desegnos-loc-pilot-20261206/RESULT.md): share movement preparation and exact rectangle eligibility; keep fixed/responsive geometry paths separate. Removed 126 counted Rust lines with 132 tests passed, three ignored. Source integrated; installed binaries unchanged. Target remains 52,486 lines from the original 104,972 baseline.

- [Ranked LOC follow-through](test-results/desegnos-loc-execution-20261206/README.md): rank 3 command shape, rank 5 pointer lookup, and rank 6 keyword mapping integrated (41 more lines, 167 cumulative). Core/UI suite passed 394 tests; earlier rank 1 prototype added retained allocation per fixed history step, so did not ship. Keep pointer preview vs session geometry and screen-space URL offsets separate. Continue the exact 100-row ledger; installed binaries unchanged.

- Continued the ranked LOC ledger with the identical multiline sidebar field and 36px pane-header shells (45 more lines, 212 cumulative). All 118 UI unit tests passed. Different close actions, title color and multiline field keys/commit handlers stay at their call sites. Installed binaries unchanged.

- [Completed LOC list](test-results/desegnos-loc-execution-20261206/README.md): 100 tried, 78 applied, 22 rejected; 764 counted Rust lines removed (112,378 remain; fixed target 52,486). Normal binaries unchanged. Keep the half-codebase and 100× targets open; this list does not establish either. The execution ledger records test evidence and named rollbacks.
