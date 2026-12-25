# Desegnos

Start at [project map](docs/PROJECT_MAP.md). GPUI owns the editor; `crates/desegnos-desktop/` owns desktop integration and the in-process native backend.

## Working on this repo

- Preserve unrelated edits and user projects; never copy/sync `target/`. Do not commit, sync, publish, or swap installed binaries without authorization (`wsync` requires a clean worktree and targets the LAN mirror, not GitHub).
- Run desktop tests on a private display with synthetic projects; never start or replace the user's live editor. Review isolated worker diffs, then verify the combined change.
- Verify with the relevant `tests/native/` probes and `cargo test --locked -p desegnos-core -p desegnos-storage`. See [checks](.github/workflows/checks.yml) for architecture, build, storage, recovery, and transition gates; past results live in [December performance log](docs/EDITOR_PERFORMANCE_LOG_2026_12.md).
- Read [invariants](docs/INVARIANTS.md) before changing workspace/delta/undo replies, picture decoding, CEF canvas/cascade, autosave/recovery, per-layout ownership, or AI `DocOp` replay/clarifications.

## TaskCraft workflow

Board: `DES` (`https://mbpserver.tail015033.ts.net:8458/projects/DES/board`).

- **Reported problem:** Search existing tickets first (`search_issues` with keywords; avoid dumping the full board). If it is a recurrence, move that ticket back to **Doing** and fix it. If no ticket exists, create one for the overarching problem with details on how it came about, move it to **Doing**, and fix it.
- **Ticket blueprint:** Write every new or refined ticket as a complete 1-pass contract aligned with [review rules](REVIEW.MD) before implementation starts:
  1. **User intent & goal:** Why the user needs this and what workflow becomes possible.
  2. **Authoritative truth & ownership:** Which engine owns truth (CEF measured post-`fonts.ready` geometry/cascade vs `PageCode`/`CascadeLens` raw source and token provenance); never statically approximate browser flex/grid/`@container`/font layout in Rust.
  3. **Target matrix:** Concrete DOM/CSS shapes covered—direct leaf, wrapped control (`div[data-d] > button|a|input`), raw `<svg>` and wrapped vector, Fit group/mask/linked component, shorthands (`font`/`border`/`background`), `var(--token)` aliases, `@layer`/`!important`, nonzero/transformed parents, and same-ID independent layouts (Desktop vs Phone).
  4. **Positive boundary & failure contract:** Explicit supported allowlist (never open-ended JS/CSS string denylists); outside it, require either a verified fallback with visible disclosure or an atomic zero-mutation refusal (`0` source/revision/history diff, reverted draft, truthful read-only/disabled UI, actionable Code message) including `locked_by_ancestry` and `RequestLayerLock` preflight.
  5. **Day-2 lifecycle & history:** Behavior under subsequent `Duplicate`, `Delete`, `Hide/Show`, `Position`/flow changes, `Code` edits, `Save/Reopen`, and 1-step atomic `Undo/Redo` (preserving focus-local input Undo).
  6. **Surface parity & accessibility:** Required behavior across `CefCanvas` (Edit), `Play`, `PreviewCef`, and standalone `Export` (`Website` Desktop/Mobile, `Social` PNG/SVG, `Slide` PDF), including keyboard focus and platform `prefers-reduced-motion`.
  7. **Protected invariants:** Specific [invariants](docs/INVARIANTS.md) and adjacent settled contracts that must remain intact.
- **Working on tickets:** Move each ticket to **Doing**. Before starting work, ask why the user faced the issue or needed the feature—focusing on what the user actually wants or needs—comment that intent on the ticket, and build the fix or feature to account for it. Fold every confirmed `Rejected` repro or race into a durable `cargo test` or `tests/native/` check (replacing obsolete pre-`DES-267` `elements[]` or out-of-process harness assumptions when touched).
- **Pre-Review self-gate:** Before moving a ticket to **Review**, exercise the staged build through the real UI entry point across (1) default multi-artboard + narrow/`125%`-DPI layout, (2) keyboard `Tab`/`Enter`/`Space`/`Escape` + focus-local vs. canvas `Undo/Redo`, (3) `locked_by_ancestry` / `RequestLayerLock` / invalid-input atomic zero-mutation refusal, and (4) `Play`, `PreviewCef`, and standalone `Export` when affected; list those verified routes in the handoff comment.
- **Zero-bloat review staging:** Never copy binaries into `/tmp` (`tmpfs` RAM) or accumulate `-v1`/`-v2` frozen folders (each diverged debug binary pins `~585 MiB` on Btrfs). Stage at most **one** overwritten CoW slot per active ticket at `target/.review-stage/<KEY>/` (`rm -rf` prior slot first, `cp --reflink=auto` the executable(s), share unchanged CEF assets, record `SHA256` on the ticket), and `rm -rf target/.review-stage/<KEY>/` as soon as the review finishes (**Done** or **Rejected**).
- **Desktop build:** Rebuild once (`npm run desktop -- build`) after finishing all tickets in a turn rather than per ticket.
