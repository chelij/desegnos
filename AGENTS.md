# Desegnos

Start at [project map](docs/PROJECT_MAP.md). GPUI owns the editor; `crates/desegnos-desktop/` owns desktop integration and the native backend.

## Working on this repo

- Preserve unrelated edits and user projects; never copy/sync `target/`. Do not commit, sync, publish, or swap installed binaries without authorization (`wsync` requires a clean worktree and targets the LAN mirror, not GitHub).
- Run desktop tests on a private display with synthetic projects; never start or replace the user's live editor. Review isolated worker diffs, then verify the combined change.
- Verify with the relevant `tests/native/` probes and `cargo test --locked -p desegnos-core -p desegnos-storage`. See [checks](.github/workflows/checks.yml) for architecture, build, storage, recovery, and transition gates; past results live in [December performance log](docs/EDITOR_PERFORMANCE_LOG_2026_12.md).
- Read [invariants](docs/INVARIANTS.md) before changing workspace/delta/undo replies, picture decoding or tile rendering, autosave/recovery, per-layout ownership, or generation clarifications.

## TaskCraft workflow

Board: `DES` (`https://mbpserver.tail015033.ts.net:8458/projects/DES/board`).

- **Reported problem:** Search existing tickets first (`search_issues` with keywords; avoid dumping the full board). If it is a recurrence, move that ticket back to **Doing** and fix it. If no ticket exists, create one for the overarching problem with details on how it came about, move it to **Doing**, and fix it.
- **Working on tickets:** Move each ticket to **Doing**. Before starting work, ask why the user faced the issue or needed the feature—focusing on what the user actually wants or needs—comment that intent on the ticket, and build the fix or feature to account for it. When done, add a comment summarizing what was done and move the ticket to **Review**.
- **Desktop build:** Rebuild once (`npm run desktop -- build`) after finishing all tickets in a turn rather than per ticket.
