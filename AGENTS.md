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
