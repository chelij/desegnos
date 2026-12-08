# Desegnos performance and correctness goals

Keep four separate scorecards. A win on one operation is not a whole-editor speedup, and adding regression tests is not a reason to hide production code in another crate.

| Goal | How to measure progress |
| --- | --- |
| 100× faster | Run the same native workflows and fixtures on the same machine and build profile. Keep startup, rename, drag-to-present, commit, recovery and export separate. Measure through the visible result where possible; report backend-only timings as such. |
| Half the Rust code without losing behavior | Keep the original 104,972-line basis (physical lines in first-party Rust source directories, excluding standalone test paths but including inline tests). The target is 52,486. Also report test and production changes separately. Count code moved to another language instead of calling it a deletion. |
| Turn fixed bugs into properties | Start from `docs/SNAGS.md` and later fixes. For each bug, record the failing example, its property and the range of inputs/actions tested. Keep visual checks for issues that cannot be observed in the model, such as the zoom seam. |
| Prove invariants or find counterexamples | State assumptions before checking a claim. Record the difference between an inductive argument on a model, exhaustive bounded exploration of implementation, and sampled checks. Keep executable counterexamples. |

## Editor transitions

- **Rename and history.** Without burst coalescing or undo eviction, model history as a nonempty timeline with a cursor pointing at the visible state. Initially there is one entry and the cursor is zero. A valid new edit truncates after the cursor and appends one state; the new cursor is the last valid index. Undo moves left only above zero; redo moves right only below the last index. Invalid operations do not move the cursor or change the timeline. Induction on these transitions gives a valid cursor and explains why an edit after undo cannot redo the discarded branch. This proves the stated model property, not equivalence for arbitrary Rust code or timed editing. The bounded Rust regression test exercises both named paths with an independent timeline model, stale/invalid operations, and authoritative full-command content for successful renames.
- **Responsive geometry.** “Moving one box changes only that box” is false. The overlapping website fixture changes sibling geometry/overrides in linked sizes. A fixed-size social image can change just the moved box. The regression test checks that replaying the complete change set reconstructs authoritative state and keeps a small runnable counterexample to echoing only the requested box.
- **Autosave.** Identify a recoverable state by the revision and database change token after a successful write. A failed write must not mark the revision recoverable; an external discard must enable another write. Check write entry separately from reopen/recovery fidelity.
- **Persisted bytes.** Equal semantics alone are insufficient for stored JSON parts; preserve exact canonical bytes and content hashes across serializer changes. Keep original bytes as fixtures.

## Next structural experiment

Benchmark a recorded one-box move through the actual editor on fixed-size, spaced responsive and overlapping responsive fixtures. Compare the current full-project reply to a single authoritative document revision with an explicit changed-set result and full snapshot fallback. Measure input-to-present, stage timing, and code removed across the model, host and UI before promoting it. Avoid rewriting SQLite or the export engines without separate evidence; round-trip and export equality are compatibility checks, not targets to weaken.

A prior indexed-journal prototype measured about 3,681× on the in-process 1,000-box move/undo/redo sequence. It matched project contents and undo/redo availability on those fixtures, but omitted full validation, history labels, responsive layout, transport and paint. This makes the narrow transaction path worth a production trial; it is neither an equivalent replacement nor a measured app speedup.

## December 3 checkpoint

- Verified cleanup: 105,271 → 104,720 Rust source lines on the fixed counting basis (551 fewer in this pass, 252 fewer than the original baseline). Rejected the crash-report cleanup because its redaction tests failed.
- Verification: 580 Rust tests passed, 3 ignored; the native desktop build, 29-check editor smoke run and text-property smoke run passed. The tests used a private display, not the live Wayland session.
- Preview generated identical landing-page HTML in all trials, with median 102.94 ms before and 102.66 ms after on the one fixture. Treat that as unchanged. Compact rename still returned 3,085 bytes; five idle recovery ticks still made no observed commits. Undo, redo and recovery after an external discard passed.
- See local evidence under `test-results/editor-performance-takeover-20261203-vHORha/` and the original fast-path measurements under `test-results/editor-performance-20261203-edr85ulj/`.

## December 3 follow-up: where more time goes

Raw samples and throwaway harnesses: `test-results/editor-speed-discovery-20261203-AJnFD7/`. The shipping editor and storage paths were not changed. Native RPC runs used a private virtual display and measured from request write to receipt of the complete reply, excluding client parse and paint. Rust component timings used the existing optimized development profile, excluding pipe, database commit and GPU presentation unless stated otherwise.

| Opportunity | Evidence | Correctness gate |
| --- | --- | --- |
| Send authoritative changed layers for ordinary geometry edits | Current native service took 61.8 ms for a spaced 1,000-box website. A shadow reply reconstructed the full project with 3.9 KB instead of 2.19 MB. The overlapping fixture took 62.3 ms and changed 951 boxes, so its element-list shadow was still 2.07 MB. In a separate 25-page fixture, a prototype client matched full project contents and rejected stale replay without mutation: full project parse and adoption 27.71 ms; compact parse and apply 0.021 ms. The client prototype excludes history metadata, painting and host work. | Keep old full reply as oracle for geometry, revision, history, linked and overlapping cases. Fall back to full state for broad changes, stale bases and unsupported edits. Measure actual end-to-visible latency. |
| Skip rebuilding unchanged canvas surfaces | One edit in a 25-page project changed SVG or hit bounds on only 3 of 27 surfaces. Checked SVG and bounds for all. Resolving and making all snapshots took 4.40 ms versus 0.46 ms for the edited page. This excludes hit-walk and paint. | Compare both paint and hit bounds; shared styles, linked instances, pictures and responsive changes may invalidate other pages. |
| Serialize typed replies once, omitting cached pictures before building JSON | The real host took 13.12 ms to move an ordinary box with 17.8 MB of embedded synthetic image data versus 0.40 ms in a matched-layer-count box-only project, even though replies were both about 13 KB. This locates a hidden cost but does not assign all of it to JSON. In the staged host serializer, typed output took 4.45 ms vs 13.49 ms on the box fixture and 4.50 vs 15.66 ms with the same synthetic picture store. Early omission alone took 13.68 ms in the latter case. | Equivalent decoded project and cache behavior; keep first-open/picture-change/project-switch replies complete. Verify no marker can bind a reply to the wrong cache. |
| Reuse canonical save parts for changed-revision autosave | On the 25-page fixture, one move left 24 boundaries byte-for-byte unchanged. Keeping those serialized parts cut canonical part preparation from 18.88 to 2.98 ms, retaining structural validation and matching all 31 output parts exactly. Does not measure hashing, SQLite commit or recovery latency. | Preserve content hashes and actual reopen, external discard and recovery after failed writes. Start with page-local edits and retain a full fallback. |

## Four optimizations implemented

The real native protocol was replayed against the preceding and rebuilt binaries on the same synthetic fixtures and machine. These medians cover the complete backend reply or autosave acknowledgement, before UI parsing and display. Source samples, replay scripts and the line census are in `test-results/editor-performance-shipped-20261203-1afRBZ/` (local evidence).

| Operation | Before | After | Notes |
| --- | ---: | ---: | --- |
| Ordinary move/rectangle edits, 1,000 fixed-size boxes | 25.96 ms | 2.89 ms | 806 KB → 2.5 KB; compact |
| Same edits, 1,000 spaced responsive boxes | 73.42 ms | 14.38 ms | 2.19 MB → 3.9 KB; compact |
| Same edits, 1,000 overlapping responsive boxes | 74.46 ms | 23.82 ms | Still a 2.18 MB full reply; direct serialization avoids the intermediate tree |
| Box edits with 17.8 MB of already-cached synthetic picture data | 11.07 ms | 0.137 ms | Both replies were about 14 KB. The new reply proves its cache ids, and unknown/mismatched caches get full bytes. |
| Autosave of a changed revision, 25 pages / 1,600 layers | 28.98 ms | 8.01 ms | 24 unaffected boundary hashes preserved; external discard and reconstruction verified. |

Selective canvas refresh keeps independent surfaces and hit regions when the authoritative change only affected one page. Playback, width previews, pictures, identity and dependent internal embeds retain full redraws. This is a correctness-checked optimization, not a physical-display latency measurement.

The same source census is 105,766 lines (was 104,720 after the cleanup pass). The speed gains above do not count toward the half-code goal, and none establishes a whole-app 100× speedup.

Final verification: 590 Rust tests passed (three ignored); the 29-check native editor smoke, text-property smoke, and inherited-pipe service smoke passed. The GUI trace saw both compact and full-fallback replies; no physical-display frame timing was measured. No test display or benchmark process was left running.

## Drag-journal pilot and responsive follow-up

The edit planner now journals before/after for a supported single root box on one fixed-size boundary, with unchanged layer order. That record drives the compact reply and undo/redo without saving a full project snapshot for each move. The guard keeps responsive, linked, compound and other unsupported edits on the original path. Undo with generation metadata uses a validated candidate so a failed replay cannot partially publish metadata. On-disk format is unchanged.

Separate changes indexed responsive decoration containment, reused row-wide text checks, and deferred allocations for validation error text until a check fails. On a core profile of the spaced fixture, responsive adaptation dropped from 3.73 to 0.82 ms, and the two validation passes from approximately 3.90 to 0.75 ms combined. Fifty responsive outputs from 25 mixed fixtures matched byte for byte.

| Native median, 1,000 boxes | Before this pass | After |
| --- | ---: | ---: |
| Single fixed-size move | 2.09 ms | 0.287 ms |
| Spaced responsive move | 13.02 ms | 5.82 ms |
| Overlapping responsive move | 18.29 ms | 13.88 ms |

The older original native baseline was 25.96 ms on the fixed-size fixture and 73.42 ms on the spaced responsive fixture. This gives roughly 91× and 12.6× respectively, not a whole-app or presented-frame speedup. The original responsive target remains 0.734 ms. The measured remainder includes full project cloning, validation, responsive layout, and reply preparation; a journaled responsive row change needs a design that avoids rebuilding those unaffected inputs, not another wire format.

The same Rust census is 106,429 lines, up from 105,766. The guarded move no longer stores a full snapshot, but the full fallback remains and the codebase has not halved. See `test-results/drag-pilot-20261203-i4kdop/` for the profile, parity hashes, native replay, and test evidence.
Final verification: 597 Rust tests passed (3 ignored), the 29-check native editor smoke and private backend replays passed, and the changed-revision autosave recovered with the same manifest hashes after external discard. The live editor was not restarted.

## Four-path follow-up: responsive edits, text, canvas, and files

Before/after native runs used the same optimized development profile, synthetic data and private Xvfb display. Backend numbers stop at receipt of the complete reply; they do not measure GPU presentation. See local evidence in `test-results/four-path-performance-20261203-IUFUqn/`.

- **Responsive geometry:** the spaced 1,000-layer fixture went from 5.57 ms to 1.52 ms per move (73.42 ms original, about 48×). The pilot journals the changed roots and linked-size heights without cloning the document. Broad overlapping geometry initially regressed to 17.25 ms; the conservative overlap gate restores the full path (13.86 ms versus 13.50 ms immediately before). The 0.734 ms target is still open. Compare against the full project path for every correctness extension, including consecutive edits and history round trips; this pilot does not avoid rebuilding every responsive row.
- **Text and history:** one four-page Properties change uses one command and one undo step rather than four individual edits. Median complete native replies for the two command shapes were 23.20 ms versus 5.52 ms; one Undo restored all four pages after batching. This does not establish faster single-layer typing; the isolated native font/size/undo smoke still checked visible text and persistence.
- **Canvas:** keep one active background raster; stop superseded work before the next surface, preserve the same-revision overview and only accept current detail. Same-level pans still reuse the active batch. The timed photo run showed identical settled pixels in all four visible crop comparisons but no improvement in first-sharp timing at the sampling resolution. Treat this as a bound on unnecessary raster work, not a demonstrated increase in frame rate or proof of driver behavior.
- **Project files:** fetch stored parts in batches without losing names that share an address. Explicit recovery no longer reconstructs the selected autosave twice. Direct export reuses its prepared plan and syncs each directory once rather than per file. Keep validation, destination checks, durable file writes and final on-disk verification. The RAM-backed fixture's fresh-process open was essentially unchanged (92.83 → 91.85 ms); warm open was 79.86 → 74.47 ms, and explicit recovery 171.81 → 133.96 ms. On the project filesystem, median recovery fell from 192.89 to 148.19 ms and export from 573.40 to 356.11 ms; all 59 export file hashes matched. Open was unchanged within run variation.
- **Line count:** this pass increases the same source census from 106,429 to 107,590 lines, including inline tests. The goal of 52,486 Rust source lines from the original 104,972 has not changed; the next responsive work needs to replace existing edit/history paths, not keep adding parallel ones.

Exact-build recheck: 610 Rust tests passed (4 ignored), including legacy automatic-override Undo parity; the native protocol kept authoritative state parity across move, undo and redo. Medians were 0.292 ms fixed, 1.518 ms spaced responsive and 14.253 ms overlapping responsive. The integrated editor smoke completed 29 checks. Final isolated zoom crops matched the previous build pixel-for-pixel in all four settled comparisons. No live editor restart or test process was left running.

## Compact Undo/Redo and responsive validation follow-up

Benchmarks below are native request-to-complete-reply medians on the existing synthetic 1,000-layer fixtures and optimized development profile. Timing stops before client parsing and GPU painting. Evidence: `test-results/compact-history-20261203-CGunvn/`.

- Spaced responsive moves: **1.518 → 1.049 ms** (~70× compared with the original 73.42 ms). The general layout pass skips unnecessary text/decorative work and preserves row ordering. On the guarded visual-root journal path, validate changed layers and page sizes without revalidating the entire project. Cross-row edits still calculate the full responsive page; overlapping moves remain on the full path (14.253 → 13.547 ms on this sample).
- Spaced responsive Undo: **7.291 → 1.169 ms** and 2,193,646 → 3,062 reply bytes. Redo: **7.635 → 1.206 ms**, with the same compact representation. Fixed-size Undo: **2.898 → 0.654 ms**. Snapshot, broad, generation-metadata and changed-height steps retain full replies. Wrong project ids and stale revisions leave the document and history intact.
- Validation: 50 mixed-layout outputs and all 11 same-save cross-row/history/recovery states matched the prior build. The native editor smoke exercised physical Undo and Redo for a resize, saved exact bounds both ways, and confirmed compact replies on the wire. 614 Rust tests passed (4 ignored). The application was not restarted.
- The target remains **0.734 ms on the same responsive workload**. Reducing validation does not replace the work of proving what rows can stay unchanged; the original half-code goal also remains separate.

The separate same-row shortcut was not integrated. Its draft repeated the row-order, width, and gap rules and added a revision certificate without verified parity; it would create a second source of truth. A future incremental attempt should make the existing layout pass expose reusable row inputs and outgoing state. This pass changed the source census from 107,586 to 107,817 lines on the same basis, excluding standalone tests.

## Shared layout preparation and history cleanup

Base sibling classification, ordering and content insets are now prepared once for all narrower sizes in one edit. Both the standard and journaled edit paths call the same preparation and packing code. Nested layout still prepares its own siblings, and no state is cached between edits. History now shares apply, rollback, validation and stack movement between its two journal variants, removing 27 lines from `session.rs`.

On two alternating before/after native runs (20 moves per condition), the spaced 1,000-layer fixture went from **1.0292 to 0.8848 ms** per move, about **83×** versus the original 73.42 ms. Heavy overlap was 13.478 → 12.615 ms. These medians end at the backend reply, not GPU presentation. The **0.734 ms** target remains open. The Rust count including inline tests is 107,817 → 107,878 physical lines; the half-code goal remains open.

615 Rust tests passed (4 ignored), including a byte-for-byte comparison of shared and independent preparation. The native editor smoke passed 30 checks on the integrated candidate; final exact-build cross-row and recovery states (11) and mixed-layout outputs (50) matched the reference. The first history-only suite hit a temporary-SearXNG test fixture failure; the bounded rerun and final full suite passed. Raw samples are in `test-results/shared-layout-20261203-UMVTCn/`. No live editor restart, commit, or push.

## Page-local live drag preview

Eligible drag previews now rebuild just the edited page's snapshots and hit
regions. Previous previews, dependent embeds, shared inputs and changes to another
page retain a full refresh when needed; the authoritative mouse-up command and
history are unchanged. In a paired component test on ten pages with 1,621 layers,
surface preparation fell from **5.449 ms to 0.167 ms** (10 snapshots to 1, and
1,621 hit records to 1). This excludes command application, raster, paint and
presentation. Four targeted correctness tests passed. Three physical X11 drags
in the rebuilt editor matched the baseline saved rectangle, selection hit and
Undo result. See `test-results/drag-preview-20261203-zEbuQY` for local evidence. This is separate from the
0.7342 ms backend target. The patch adds 464 physical Rust lines including tests;
it does not advance the half-code target.

## First-edit feedback, opening, and wheel detail

See `test-results/desegnos-whole-app-20261204/three-latency/RESULT.md`. A pending single-page geometry release changes only the displayed preview, never the acknowledged session or recovery state. A deliberately delayed reply showed the accepted edit on the candidate before acknowledgement; an injected rejection did not change persisted geometry. Archive reads preserve typed contents and validation, and every paired abrupt-exit trial recovered the same edit without changing the saved head. Opaque wheel-focus tiles now publish from the authoritative shared batch ahead of the rest. Rendering the focus tile in a separate crop was disproven as byte-equivalent: JPEG sampling changed 217 and 248 byte channels on the two tested windows. The installed approach kept exact settled pixels and all 12 rapid reversal samples per build covered. These paths do not establish whole-app 100× speed or complete the original line-count, property, or proof goals.
