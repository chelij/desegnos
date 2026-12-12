# Desegnos project map

| Area | Start here |
| --- | --- |
| Editor and canvas input | [GPUI entry point](../crates/desegnos-ui/src/main.rs), [view and editor modules](../crates/desegnos-ui/src/app.rs) |
| Native command boundary | [Command registry](../src-tauri/commands.txt), [dispatch generator](../src-tauri/build.rs), [active project and recovery](../src-tauri/src/workspace.rs) |
| Project model and edits | [Core API](../crates/desegnos-core/src/lib.rs), [session and undo](../crates/desegnos-core/src/session.rs), [layout-local editable page code](../crates/desegnos-core/src/page_code.rs), [v14 layout migration](../crates/desegnos-core/src/layout_migration.rs) |
| Storage and version history | [SQLite project owner](../crates/desegnos-storage/src/project_db.rs), [stored parts and canonical bytes](../crates/desegnos-storage/src/project_parts.rs) |
| Provider access and request lifecycle | [AI API](../crates/desegnos-ai/src/lib.rs), [inline requests](../src-tauri/src/inline_edit.rs), [generation jobs](../src-tauri/src/generation.rs) |
| Build and checks | [Workspace manifest](../Cargo.toml), [launch commands](../package.json), [PR checks](../.github/workflows/checks.yml), [native test entry points](../tests/native/) |

Each layout owns its own element tree and optional HTML, CSS, and JavaScript. Editor commands, live canvas, and history use that layout's data. Website export selects independent layouts with CSS media queries; changing one layout never propagates edits into another. Use [Cargo's workspace metadata](../Cargo.toml) and the module declarations for the current dependency and source lists.

For product intent, see [Product](../PRODUCT.md), [Canvas](../CANVAS.md), [Design](../DESIGN.md) and [Glossary](../GLOSSARY.md). For known workflow coverage and gaps, see [GPUI port status](GPUI_PORT.md).
