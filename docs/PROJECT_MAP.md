# Desegnos project map

A source map for people and AI agents, reviewed against the files present on 2026-11-08. Paths are relative to this document. Product direction is [PRODUCT.md](../PRODUCT.md), the canvas concept [CANVAS.md](../CANVAS.md), the editor look and behaviour [DESIGN.md](../DESIGN.md) and the vocabulary [GLOSSARY.md](../GLOSSARY.md). Check claims here against the source before changing behaviour.

## Architecture

The Rust workspace has three libraries, the GPUI frontend and the native service host. Crates use the `desegnos` name; the application identifier is `io.github.chelij.desegnos`.

- **`desegnos-core`** is pure project logic: the model, elements, boundaries, pointers, reference, history semantics, generation contracts and validation, direct renderers, export plans and website-to-element conversion. It performs no I/O.
- **`desegnos-storage`** owns disk: the `.desegnos` SQLite project, content-addressed versions and branches, project folders, safe staged export writing, website snapshots and brand-source readers.
- **`desegnos-ai`** owns provider communication: request bodies and schemas, credentials and secure storage, streaming transports, image APIs, ChatGPT sign-in and bounded public website fetching.
- **Tauri** (`src-tauri/src/`) owns native authority: windows and commands, dialogs, open-project tabs, loopback static servers, generation/export lifecycles, recovery and app data.
- **GPUI** (`crates/desegnos-ui/src/`) owns the native editor. `app.rs` holds the view state; `app/` separates canvas gestures, drawing, properties, layers, imports, requests and project/AI panels. `backend.rs` calls registered native operations through inherited pipes. Embedded browser views handle exported websites and import extraction only.

The native launch path is `desegnos` → `desegnos-gpui` → `desegnos --gpui-backend`. The backend creates no editor webview. `build.rs` generates the GPUI dispatch from the same command registry and typed function signatures. See [GPUI_PORT.md](GPUI_PORT.md) for verification and remaining migration work.

Typical boundary: GPUI view → inherited-pipe request → `native(command, args)` or `edit(revision, command)` → `#[tauri::command]` → library operation → serialized `WorkspaceView`. `WorkspaceView` returns the authoritative `Project`, its open-project tabs, undo/history state, recovery offers and derived pointer states. Every edit carries the revision it was made against; stale edits are rejected rather than merged. Mutations autosave to the hidden recovery branch before the view is published (throttled to every 3 seconds). All AI, file, dialog and clipboard capability stays in native code; the renderer never receives credentials or arbitrary filesystem access.

There is one editor: the project canvas. Code is not stored on the canvas and exists only in exports. Imported websites become canvas elements; brand import remains evidence for the project brief.

## Source tree

```text
Cargo.toml, package.json, rust-toolchain.toml
crates/
├── desegnos-core/src/       Project model, elements, generation, renderers, export, website import.
│   └── render/pdf.rs        Minimal PDF writer for slide decks.
├── desegnos-storage/src/    SQLite project, versions, safe export writing, website and brand sources.
└── desegnos-ai/src/         Providers, transports, credentials, images, ChatGPT, website fetching.
    └── chatgpt/             Sign-in, accounts, token storage, HTTP and loopback callback.
src-tauri/src/               Desktop commands, workspace, generation, export, local site, import.
tests/                       Node tests; native/ holds the GPUI Xvfb checks and fake provider/OAuth servers.
scripts/                     Toolchain/release wrappers, startup and vault checks, usage reporting.
docs/                        Contracts, guides and this map.
test-results/                Local evidence from smoke, startup and vault runs (gitignored).
```

## `desegnos-core`

[lib.rs](../crates/desegnos-core/src/lib.rs) declares modules and re-exports the API the app uses and what core's own integration tests import; internal callers import the owning module directly.

| Module | Owns |
| --- | --- |
| [model.rs](../crates/desegnos-core/src/model.rs) | `Project`, `Page` (the spec's boundary) and `PageSize`, reference items, pointers and wiring, pending requests with their targets and areas, brief, decisions, exceptions, export records, `CanvasTemplate` and project validation. |
| [elements.rs](../crates/desegnos-core/src/elements.rs) | `Element` tree, element kinds, styles, free/stack/grid layout, per-size overrides, linked definitions, `resolve_element`, shared style resolution and nested ids. |
| [limits.rs](../crates/desegnos-core/src/limits.rs) | Shared limits (including the website-import caps) and URL, colour, SHA-256 and embedded-image validation and `data:` URI building/parsing. |
| [commands.rs](../crates/desegnos-core/src/commands.rs) | `Command`, labels, burst history policy and the project edit interpreter. |
| [element_edit.rs](../crates/desegnos-core/src/element_edit.rs) | Element patches/moves, project tree editing, linked-size resolution, outlines and layer naming. |
| [project_new.rs](../crates/desegnos-core/src/project_new.rs) | Project construction and template initialization. |
| [project_styles.rs](../crates/desegnos-core/src/project_styles.rs) | Shared style removal and detachment. |
| [pointer_edit.rs](../crates/desegnos-core/src/pointer_edit.rs) | Pointer mutation and validation when editing. |
| [reference_edit.rs](../crates/desegnos-core/src/reference_edit.rs) | Reference mutation, transfers between canvas and reference, and attachment promotion. |
| [request_edit.rs](../crates/desegnos-core/src/request_edit.rs) | Pending request mutation and one-request-per-layer normalization. |
| [session.rs](../crates/desegnos-core/src/session.rs) | `Session`: revision checks, undo/redo, burst-step merging, version labels, export metadata outside undo, generation recording/application, context import, restore and history position. |
| [pointers.rs](../crates/desegnos-core/src/pointers.rs) | Pointer states (unwired, needs generating/exporting, code changed, wired, contradicts, broken), contradiction detection and target descriptions. |
| [requirements.rs](../crates/desegnos-core/src/requirements.rs) | Frozen `RequirementsSnapshot`, capabilities, request markdown, targeted requirements and `validate_current`. |
| [generation.rs](../crates/desegnos-core/src/generation.rs) | `GenerationCandidate`, `ElementOperation` (including area-bound `InsertInBoundary`/`AddReference`), outcomes, batches, generated images, pointer classifications and typed validation. |
| [adapt.rs](../crates/desegnos-core/src/adapt.rs) | Boundary size adaptation. |
| [json_parse.rs](../crates/desegnos-core/src/json_parse.rs) | Provider JSON extraction, repair and reply parsing. |
| [schema_conformance.rs](../crates/desegnos-core/src/schema_conformance.rs) | Schema-guided reply conformance, independent of validation and application. |
| [generation_scope.rs](../crates/desegnos-core/src/generation_scope.rs) | Request permissions and area geometry. |
| [generation_apply.rs](../crates/desegnos-core/src/generation_apply.rs) | Operation interpretation, boundary coverage and generation application. |
| [generation_schema.rs](../crates/desegnos-core/src/generation_schema.rs) | Candidate and result JSON schemas. |
| [svg_validation.rs](../crates/desegnos-core/src/svg_validation.rs) | Portable embedded SVG validation. |
| [validation.rs](../crates/desegnos-core/src/validation.rs) | Text validation, error construction, hashing and nullable deserialization. |
| [request_history.rs](../crates/desegnos-core/src/request_history.rs) | Text-only earlier-request context derived from frozen requests, plus retry rejection history. |
| [dossier.rs](../crates/desegnos-core/src/dossier.rs) | `GenerationDossier`, application status, acceptance data and recording on the project. |
| [attachments.rs](../crates/desegnos-core/src/attachments.rs) | Bounded text, picture and link attachments on requests, previews and validation. |
| [identity.rs](../crates/desegnos-core/src/identity.rs) | `ImportedIdentity`, `ImportedContext`, evidence pages, project photos/items and merging approved brand context into the brief. |
| [identity_pages.rs](../crates/desegnos-core/src/identity_pages.rs) | Source-page kinds and portable route names for imported evidence. |
| [project_assets.rs](../crates/desegnos-core/src/project_assets.rs) | `desegnos-asset:` references, the content-addressed picture store, `prepare_picture`, image catalogues and unused-picture cleanup. |
| [picture_scaling.rs](../crates/desegnos-core/src/picture_scaling.rs) | AI preview size/quality and display-scaled picture copies. |
| [website.rs](../crates/desegnos-core/src/website.rs) | `website_links`, `website_assets` and `css_urls`: stylesheets, logos, pages, photos, media frames and CSS references. |
| [website_import.rs](../crates/desegnos-core/src/website_import.rs) | `WebCapture` types and the pure conversion into pages, elements, reference notes, behaviour pointers and linked-size overrides. |
| [export.rs](../crates/desegnos-core/src/export.rs) | Export plans, exact AI request markdown, schemas, reply parsing/validation, AI and direct bundles, manifests, pointer fingerprints and `RecordExport`. |
| [web_codegen.rs](../crates/desegnos-core/src/web_codegen.rs) | Deterministic HTML/CSS from resolved element trees and linked sizes, packaged assets and behaviour hooks and DOM fingerprints. |
| [element_style.rs](../crates/desegnos-core/src/element_style.rs) | Shared element padding, clipping, text/control metrics, input hooks and font fallback policy for Rust emitters. |
| [text_layout.rs](../crates/desegnos-core/src/text_layout.rs) | Font resolution, glyph measurement, wrapping, intrinsic sizing and persisted fit geometry. |
| [geometry.rs](../crates/desegnos-core/src/geometry.rs) | Shared paths, points and colour parsing for layout and render emitters. |
| [render.rs](../crates/desegnos-core/src/render.rs) | Direct SVG/PNG/PDF scene painting from resolved trees and shared text layout, with raster limits. |
| [render/pdf.rs](../crates/desegnos-core/src/render/pdf.rs) | Minimal vector/raster PDF deck writer. No embedded font program. |

## `desegnos-storage`

| Module | Owns |
| --- | --- |
| [lib.rs](../crates/desegnos-storage/src/lib.rs) | Module wiring, atomic small-file writes, `.previous` backups and `write_text`. |
| [project_db.rs](../crates/desegnos-storage/src/project_db.rs) | `ProjectDatabase`: the `.desegnos` SQLite file, blobs/versions/branches/head tables, rollback-journal transactions, checked saves, the hidden `__autosave` branch, alternatives, restore, compaction and save-conflict stamps. |
| [project_parts.rs](../crates/desegnos-storage/src/project_parts.rs) | `split_project`/`join_project`: one part per boundary, plus `reference`, `pointers`, `brief`, `identity`, `dossier`, `settings` and one part per picture. |
| [project_folder.rs](../crates/desegnos-storage/src/project_folder.rs) | Project-folder naming, one-project-file lookup, collision-safe creation and name sanitising. |
| [website_export.rs](../crates/desegnos-storage/src/website_export.rs) | Bounded, staged export writing, no-replace destination rules, output verification, receipts and `read_export_file`. |
| [source_files.rs](../crates/desegnos-storage/src/source_files.rs) | Shared source paths, archive safety, file classification and bounded reads. |
| [website_snapshot.rs](../crates/desegnos-storage/src/website_snapshot.rs) | Shared URL/folder/ZIP snapshot and page types, route/file rules, titles, charset/percent decoding, bounded local collection and private import folders. |
| [identity_source.rs](../crates/desegnos-storage/src/identity_source.rs) | Read-only brand evidence from files, folders, archives and websites, including photos and assets. |
| [request_zip.rs](../crates/desegnos-storage/src/request_zip.rs) | Bounded in-memory ZIP extraction into request attachments. |
| [system_tools.rs](../crates/desegnos-storage/src/system_tools.rs) | Executable lookup for OS launchers using inherited and common tool directories. |

## `desegnos-ai`

[lib.rs](../crates/desegnos-ai/src/lib.rs) declares modules, re-exports the API the app uses, and gathers the crate-internal names (`pub(crate) use`) that sibling modules and tests import from the root.

| Module | Owns |
| --- | --- |
| [providers.rs](../crates/desegnos-ai/src/providers.rs) | `ProviderId`, `ProviderDescriptor`, provider catalogue, `ProviderClient`, estimates, model access checks and generation/identity dispatch. |
| [transport.rs](../crates/desegnos-ai/src/transport.rs) | `OpenAiClient`, HTTP/SSE streaming, deadlines/idle limits, response identity and correlation, and ChatGPT bearer use. |
| [estimate.rs](../crates/desegnos-ai/src/estimate.rs) | Shared cost, pricing overrides, image fees, spending and context-window arithmetic with explicit wire-format reserves. |
| [model_discovery.rs](../crates/desegnos-ai/src/model_discovery.rs) | Provider discovery profiles, model parsing, authorization, shared connectivity probes and ChatGPT catalogue discovery. |
| [retry.rs](../crates/desegnos-ai/src/retry.rs) | Pre-output retry budgets, backoff and bounded Retry-After handling, including token revocation. |
| [schema_wire.rs](../crates/desegnos-ai/src/schema_wire.rs) | Wire-only schema property ordering, independent of persisted canonical hashes. |
| [settings.rs](../crates/desegnos-ai/src/settings.rs) | `ProviderSettings`, model catalogue, token/size limits and billed output caps. |
| [request.rs](../crates/desegnos-ai/src/request.rs) | Shared frozen-packet/schema validation and task content: instructions, documents, images and reply schema, plus the OpenAI Responses request body, size checks and cost estimate. |
| [redact.rs](../crates/desegnos-ai/src/redact.rs) | The one credential pattern list (token prefixes, secret names) used by provider messages, diagnostic replies and crash reports. |
| [credentials.rs](../crates/desegnos-ai/src/credentials.rs) | `ApiKey`, `CredentialManager`, system/session storage, masked identifiers and credential status. |
| [error.rs](../crates/desegnos-ai/src/error.rs) | `ProviderError`, error kinds, submission outcomes, diagnostics scrubbing and authentication context; `ErrorKind::NEEDS_AI_SETTINGS` marks errors that need settings. |
| [sse.rs](../crates/desegnos-ai/src/sse.rs) | Bounded SSE decoder, event framing, terminal output extraction and stream validation. |
| [identity.rs](../crates/desegnos-ai/src/identity.rs) | Brand analysis bodies/budgets, logo and photo images, identity schema checks and estimates. |
| [website.rs](../crates/desegnos-ai/src/website.rs) | `WebsiteFetcher` snapshot and image methods under public-address, size, redirect and timeout rules. |
| [public_fetch.rs](../crates/desegnos-ai/src/public_fetch.rs) | Public web fetch requests, DNS pinning, fixture boundary and redirect policy. |
| [net.rs](../crates/desegnos-ai/src/net.rs) | Hardened HTTP clients, shared deadlines and cancellable bounded response reads. |
| [image_generation.rs](../crates/desegnos-ai/src/image_generation.rs) | Bounded Image API generation, its model and fixed output dimensions, reply decoding and generated bytes. |
| [image_access.rs](../crates/desegnos-ai/src/image_access.rs) | Account-specific image capability discovery and caching. |
| [chatgpt/mod.rs](../crates/desegnos-ai/src/chatgpt/mod.rs) | `ChatgptManager`: browser sign-in lifecycle, accounts, sign-in state and sign-out; refresh and catalogue operations have separate modules. |
| [chatgpt/callback.rs](../crates/desegnos-ai/src/chatgpt/callback.rs) | Loopback OAuth callback listener with state checks and cancellation. |
| [chatgpt/http.rs](../crates/desegnos-ai/src/chatgpt/http.rs) | OAuth discovery, authorize/token/JWKS calls, JWT validation, revocation and model access. |
| [chatgpt/storage.rs](../crates/desegnos-ai/src/chatgpt/storage.rs) | Registration/token records, system vault abstraction, test vault and bounded private files. |
| [chatgpt/refresh.rs](../crates/desegnos-ai/src/chatgpt/refresh.rs) | Refresh-token rotation and recovery after secure-storage failures. |
| [chatgpt/models.rs](../crates/desegnos-ai/src/chatgpt/models.rs) | Account-bound catalogue refresh and stale-result checks. |
| [chatgpt/lock.rs](../crates/desegnos-ai/src/chatgpt/lock.rs) | Shared lock polling and deadlines, with cancellable asynchronous leases. |
| [chatgpt/types.rs](../crates/desegnos-ai/src/chatgpt/types.rs) | ChatGPT error/view/account types. |
| [tests.rs](../crates/desegnos-ai/src/tests.rs), [identity_tests.rs](../crates/desegnos-ai/src/identity_tests.rs) | Rust provider/transport/identity tests, including loopback fake servers. |
| [chatgpt/tests.rs](../crates/desegnos-ai/src/chatgpt/tests.rs) | ChatGPT OAuth/token/storage tests against loopback servers. |
| [chatgpt/README.md](../crates/desegnos-ai/src/chatgpt/README.md), [chatgpt/dependency-review.json](../crates/desegnos-ai/src/chatgpt/dependency-review.json), [chatgpt/fixtures/test-jwk.json](../crates/desegnos-ai/src/chatgpt/fixtures/test-jwk.json), [chatgpt/fixtures/test-key.der](../crates/desegnos-ai/src/chatgpt/fixtures/test-key.der) | Documents that boundary and supplies its test JWK/key. |

## Native shell: `src-tauri/src/`

| File | Owns |
| --- | --- |
| [main.rs](../src-tauri/src/main.rs) | Service initialization on the chosen data folder, plugins, window lifecycle and crash finish, with `shutdown.rs` installing the quit and OS shutdown handlers; the command registry comes from `commands.txt`. |
| [commands.txt](../src-tauri/commands.txt), [build.rs](../src-tauri/build.rs) | The one list of native commands. `build.rs` turns it into the `registered_commands!` macro, the permission manifest and the editor capability (written to `OUT_DIR`, not checked in). Every line is module-qualified. Tauri writes `permissions/autogenerated/` during the build; it is git-ignored. |
| [native_error.rs](../src-tauri/src/native_error.rs) | Typed failure envelope at every native command boundary; retains recovery codes, provider details and browser URLs. |
| [workspace.rs](../src-tauri/src/workspace.rs) | `Workspace`, `WorkspaceView`, active plus parked projects, tabs, untitled projects and their recovery databases, autosave, recovery, checked saves/conflicts, project folders, recents, history/alternatives and the generation/import publication seams. |
| [ai_job.rs](../src-tauri/src/ai_job.rs) | What generation, identity and export share about a paid AI job: `ActiveJobs` (live-attempt guard), shared `SwitchGuard` enforced by workspace tab transitions, `Failure::of`, stop/sign-out/interrupted notices, and the construction-time `SwitchGuard` every service receives (export registers its sends through `ActiveJobs` too). |
| [ai_access.rs](../src-tauri/src/ai_access.rs) | The one AI access step: `Connection`, `bound_account`, `ChatgptAccount::usable` checks, `resolve` (account or key, model, epoch) into an `Access` with the shared input check. |
| [native_files.rs](../src-tauri/src/native_files.rs) | `NativeResult`, poison-tolerant `LockExt::locked`, private directories, regular-file checks, size-limited JSON reads/writes (`SMALL_RECORD_BYTES`) and lock-file opening and the bounded update lock shared by the services. |
| [ai_settings.rs](../src-tauri/src/ai_settings.rs) | `AiSettingsStore`: provider settings, credentials, model catalogue, image-access probes and AI settings commands, shared directly with ChatGPT, identity and export. |
| [generation_job_store.rs](../src-tauri/src/generation_job_store.rs) | Generation record persistence, bounded in-memory cache, current-format history indexes, disk validation and retained unsaved records. |
| [generation.rs](../src-tauri/src/generation.rs) | `GenerationService`: prepare/submit/retry/cancel/discard/apply, reply validation, dossier maintenance and usage. Borrows selected settings from the independently managed settings store. |
| [export.rs](../src-tauri/src/export.rs) | `ExportService`: frozen export jobs, previews, destination writes, safe commits, `RecordExport`, recheck, pointer code/comment clash commands and open-in-browser. |
| [website_import.rs](../src-tauri/src/website_import.rs) | Fetch/read a website, install a token-served snapshot, validate captures, resolve pictures into the project store and apply an import as one undo step. |
| [identity.rs](../src-tauri/src/identity.rs) | `IdentityService`: brand source selection/fetching, analysis lifecycle, photo descriptions and approved-context handoff. |
| [local_site.rs](../src-tauri/src/local_site.rs) | `LocalSite`: loopback GET/HEAD static servers with token prefixes, path rules and stop control. |
| [chatgpt.rs](../src-tauri/src/chatgpt.rs) | `ChatgptState`: accounts, sign-in commands, epochs/revocation, secure-storage repair and usage links. |
| [project_history.rs](../src-tauri/src/project_history.rs) | Renderer history and save-conflict contract types, converted explicitly from native storage values. |
| [project_location.rs](../src-tauri/src/project_location.rs), [recent.rs](../src-tauri/src/recent.rs) | App settings in `project-settings.json` (default project location, show start page on launch) and the recent-project catalogue with pins and last-opened times. |
| [clipboard.rs](../src-tauri/src/clipboard.rs), [image_drop.rs](../src-tauri/src/image_drop.rs) | Editor-only clipboard adapter and OS image-drop events. |
| [fonts.rs](../src-tauri/src/fonts.rs) | `resolve_canvas_font`, `list_canvas_fonts` and `load_canvas_font`: the canvas font handshake; a face must be resolved before its id can be loaded. |
| [shutdown.rs](../src-tauri/src/shutdown.rs) | Handlers for OS close, logoff and shutdown that finish the crash record and exit within the few seconds the OS allows. |
| [testing.rs](../src-tauri/src/testing.rs) | The one place native-test fixtures meet production commands (OpenAI endpoint, website fixture origin, OAuth opener, benchmark capture); real behaviour without `native-tests`. |
| [system_open.rs](../src-tauri/src/system_open.rs), [file_dialogs.rs](../src-tauri/src/file_dialogs.rs), [portal.rs](../src-tauri/src/portal.rs), [linux_startup.rs](../src-tauri/src/linux_startup.rs) | OS opening with Linux fallbacks (and the `open_preview_link` command), dialog result handling, XDG desktop-portal detection and the NVIDIA/Wayland startup workaround. |
| [data_location.rs](../src-tauri/src/data_location.rs), [crash_report.rs](../src-tauri/src/crash_report.rs), [updates.rs](../src-tauri/src/updates.rs), [usage.rs](../src-tauri/src/usage.rs), [release.rs](../src-tauri/src/release.rs) | Writable data-folder choice, opt-in crash reports, signed Tauri updates with a quiet startup check, local usage JSONL and the shared repository constant. |

## Editor: `crates/desegnos-ui/src/`

The editor is native GPUI. `app.rs` holds `AppView`, the one editor state (open projects and tabs, selection, dock, notices and the start page); `app/` splits the surfaces and gestures into modules that all extend it.

| File | Owns |
| --- | --- |
| [main.rs](../crates/desegnos-ui/src/main.rs) | Opens the window, installs the asset source and the theme. |
| [app.rs](../crates/desegnos-ui/src/app.rs) | `AppView`: editor state, update loop and the surfaces the modules below extend. |
| [backend.rs](../crates/desegnos-ui/src/backend.rs) | The native client: command calls, revision-checked `edit`, polled views and the private inherited pipe. |
| [app/state.rs](../crates/desegnos-ui/src/app/state.rs) | `invoke` and the pass-through into the native client; the shared entry every command and edit takes. |
| [app/actions.rs](../crates/desegnos-ui/src/app/actions.rs) | The keymap ([keymap.json](../crates/desegnos-ui/assets/keymap.json)), shortcut labels, matching and keyboard help. |
| [app/chrome.rs](../crates/desegnos-ui/src/app/chrome.rs), [app/palette.rs](../crates/desegnos-ui/src/app/palette.rs) | App bar, tabs and menus; the searchable command palette and its keyboard navigation. |
| [app/view.rs](../crates/desegnos-ui/src/app/view.rs), [app/canvas_tiles.rs](../crates/desegnos-ui/src/app/canvas_tiles.rs) | Canvas composition, camera fit/pan/zoom, minimap, grid and boundary tiles. |
| [app/gestures.rs](../crates/desegnos-ui/src/app/gestures.rs), [app/canvas_edit.rs](../crates/desegnos-ui/src/app/canvas_edit.rs) | Pointer sessions, drawing, moving, resizing and keyboard-driven canvas edits. |
| [app/canvas_items.rs](../crates/desegnos-ui/src/app/canvas_items.rs), [app/selection_items.rs](../crates/desegnos-ui/src/app/selection_items.rs), [app/selection_edit.rs](../crates/desegnos-ui/src/app/selection_edit.rs) | Element, boundary, reference and pointer drawing and hit testing; selection state and the edits made from it. |
| [app/boundary_layout.rs](../crates/desegnos-ui/src/app/boundary_layout.rs), [app/responsive.rs](../crates/desegnos-ui/src/app/responsive.rs) | Boundary layout, push-apart and moves; linked sizes, per-size overrides and the responsive preview. |
| [app/request_geometry.rs](../crates/desegnos-ui/src/app/request_geometry.rs), [app/requests.rs](../crates/desegnos-ui/src/app/requests.rs), [app/request_markers.rs](../crates/desegnos-ui/src/app/request_markers.rs) | Request outlines and coverage, the request box and the markers drawn on the canvas. |
| [app/paste.rs](../crates/desegnos-ui/src/app/paste.rs), [app/clipboard.rs](../crates/desegnos-ui/src/app/clipboard.rs) | Linked/unlinked paste, clipboard payloads and file drops. |
| [app/insert.rs](../crates/desegnos-ui/src/app/insert.rs), [app/styles.rs](../crates/desegnos-ui/src/app/styles.rs) | Insert groups and element kinds; style resolution and style edits. |
| [app/layers.rs](../crates/desegnos-ui/src/app/layers.rs) | Layers, requests, pointers, styles and named-view trees with drag reordering and drop targets. |
| [app/properties.rs](../crates/desegnos-ui/src/app/properties.rs), [app/property_fields.rs](../crates/desegnos-ui/src/app/property_fields.rs) | Properties dock: fields that read "Mixed" across a selection and edit every selected layer; the small field controls they use. |
| [app/property_colour.rs](../crates/desegnos-ui/src/app/property_colour.rs), [app/property_font.rs](../crates/desegnos-ui/src/app/property_font.rs), [app/property_code.rs](../crates/desegnos-ui/src/app/property_code.rs) | Colour and text-style pickers, the searchable font field, and the monospace code block for `code` elements. |
| [app/property_behaviour.rs](../crates/desegnos-ui/src/app/property_behaviour.rs), [app/property_request.rs](../crates/desegnos-ui/src/app/property_request.rs) | Behaviour pointers and clash actions; the per-layer and per-boundary request box. |
| [app/dock.rs](../crates/desegnos-ui/src/app/dock.rs), [app/panels.rs](../crates/desegnos-ui/src/app/panels.rs) | Dock host, panel weights and splitters; toasts, banners and the shared panel chrome. |
| [app/project_panels.rs](../crates/desegnos-ui/src/app/project_panels.rs), [app/rules.rs](../crates/desegnos-ui/src/app/rules.rs), [app/style_guide.rs](../crates/desegnos-ui/src/app/style_guide.rs) | Project brief, decisions and exceptions with scope labels; the visual brand rules and samples. |
| [app/start.rs](../crates/desegnos-ui/src/app/start.rs), [app/assets.rs](../crates/desegnos-ui/src/app/assets.rs), [app/files.rs](../crates/desegnos-ui/src/app/files.rs) | Home rail, template tiles, recents, launch setting and recovery offers; wordmarks and pictures; placed picture files. |
| [app/ai_panels.rs](../crates/desegnos-ui/src/app/ai_panels.rs), [app/ai_models.rs](../crates/desegnos-ui/src/app/ai_models.rs) | AI settings, provider/model/key fields and ChatGPT accounts; the model chooser. |
| [app/identity_review.rs](../crates/desegnos-ui/src/app/identity_review.rs), [app/imports.rs](../crates/desegnos-ui/src/app/imports.rs) | Brand evidence review; website import and the extractor handoff ([website-extractor.js](../crates/desegnos-ui/assets/website-extractor.js)). |
| [app/play.rs](../crates/desegnos-ui/src/app/play.rs), [app/browser.rs](../crates/desegnos-ui/src/app/browser.rs) | Transient Play state and click routing; embedded website and preview browser hosts. |
| [app/activity.rs](../crates/desegnos-ui/src/app/activity.rs), [app/usage.rs](../crates/desegnos-ui/src/app/usage.rs) | Activity/completion surfaces; the batched local usage log. |
| [app/inline_text.rs](../crates/desegnos-ui/src/app/inline_text.rs), [app/number_expression.rs](../crates/desegnos-ui/src/app/number_expression.rs), [app/transform.rs](../crates/desegnos-ui/src/app/transform.rs) | Inline text editing; arithmetic in compact number fields; element tree lookups. |
| [app/grid.rs](../crates/desegnos-ui/src/app/grid.rs), [app/pointer_panel.rs](../crates/desegnos-ui/src/app/pointer_panel.rs) | Grid settings and unit controls; pointer endpoints and their panel. |
| [assets.rs](../crates/desegnos-ui/src/assets.rs), [icons.rs](../crates/desegnos-ui/src/icons.rs) | The bundled asset source (wordmarks plus the icon table); the icon table, generated by `scripts/generate-gpui-icons.mjs` from `assets/icons/`. |
| [theme.rs](../crates/desegnos-ui/src/theme.rs), [ui.rs](../crates/desegnos-ui/src/ui.rs), [widgets.rs](../crates/desegnos-ui/src/widgets.rs), [platform.rs](../crates/desegnos-ui/src/platform.rs) | Design tokens, shared UI building blocks, reusable widgets and platform specifics. |

## Key data flows

### Project file: open, save, version, restore

1. **Open** (`open_project`, recent, or Home) → `Workspace::open_file_tab` → `ProjectDatabase::open` on the `.desegnos` file, taking a sidecar `.lock` and enabling WAL. `load_project` joins the content-addressed parts back into a `Project`.
2. **Untitled** (`new_untitled_project`) creates `Project::untitled` named `Canvas N` (blank or a template's starter boundaries) and a real SQLite database under app data `untitled/<id>.desegnos`, plus a `<project-id>.recovery.json` pointer. Opening, creating and recovering add a tab; `switch_project`/`close_project` change the active one. Closing the last tab returns to Home.
3. **Autosave** while dirty runs at most every 3 seconds (`autosave_project`) into the hidden `__autosave` branch, so a crash keeps edits. Saves seconds apart amend the previous version instead of adding one.
4. **Save** (`save_untitled_project`, `save_project_checked`, `save_project_copy`) writes one transaction and labels the new version from `Session` history. `save_untitled_project` asks for a name and file for an untitled project and removes its recovery database; `save_project_copy` writes one version without history. Checked saves compare the stored `FileStamp` (project id + head version); a changed/different/unreadable file returns a conflict resolved by `resolve_save_conflict` as copy, replace or cancel.
5. **Versions** are manifests of part hashes with parent, branch, time and label. `restore_version` writes the restored state as a new version and applies it as **one undo step**; history is never rewritten. `switch_alternative` / `create_alternative` / `rename_alternative` / `delete_alternative` move between named branches (`Main` cannot be deleted); `compact_history` thins old versions.
6. **Recovery** at startup scans `.recovery.json` pointers, reads the autosave branch with `read_autosave` and publishes `WorkspaceView.recoveries`. `recover_project` loads the unsaved state, `dismiss_recovery` discards the autosave copy and clears the offer; RecoveryBanner.tsx offers Recover or Open saved version.

### Edit commands and undo

1. A canvas gesture or panel control builds a `Command` (`InsertElements`, `UpdateElements`, `MoveElements`, `GroupElements`, `LinkElements`, `AddRequest`, `UpdateRequest`, `RemoveRequests`, `DeleteItems`, `SetCanvasLayout`, `ImportWebsite`, `RecordExport`, …).
2. [useProjectSession.ts](../crates/desegnos-ui/src/backend.rs) serializes mutations and calls `edit(revision, command)` → `edit_project` → `Session::execute`. `assert_revision` rejects a stale base; `Project::apply` validates the command, enforces bounds and increments `Project.revision`.
3. `Session` pushes the previous project onto the undo stack as one history step. A burst of edits to one request text, page/size setting, pointer comment, project name or grid merges into one step until the pause (5 seconds) or `end_history_step` (`historySteps.ts` calls it when a text field loses focus).
4. `undo_project`/`redo_project` traverse the same session; autosave then runs if due. Element designs, requests, reference, pointers, brief and boundaries all share this history and durability.
5. Recording an export is metadata, not a design change: `Session::record_export` updates the project without pushing an undo step. Applying a generation reply is one design edit and one undo step.

### Requests: targets and areas

1. **Pick** is the Request tool's default mode. With a layer, reference item, pointer or boundary selected, F starts a request on the selection; with nothing selected it selects the tool. A click starts the request on the target under the cursor, or removes it when it is already the target; Shift-click adds or removes one target of a multi-target request.
2. **Areas** come from the tool's flyout: Rectangle, Ellipse, Polygon and Freehand. [requestGeometry.ts](../crates/desegnos-ui/src/app/request_geometry.rs) tests the real outline (`requestAreaContains`), not its bounding box, and [requests.tsx](../crates/desegnos-ui/src/app/requests.rs) collects `coveredTargets`: layers mostly inside, boundaries wholly inside, reference items inside and pointers whose line crosses. An empty area inside a boundary targets that boundary, so new layers can fill the area.
3. **Shift+F** uses the selected shape's own outline (its rectangle, or its ellipse for an ellipse layer) as the area and keeps the shape as a target. Polygon points close with Enter or a click near the first point; Escape cancels a draft.
4. The box is `RequestBoxEditor` in screen pixels beside the targets. Enter queues a `PendingRequest` (`text`, `attachments`, `targets`, `area`, `requestedAt`) through `add_request`; Escape cancels. `RequestLayer` draws each pending request's marker, area outline and, when selected, its target highlights. The dock's Requests group and [RequestProperties](../crates/desegnos-ui/src/app/property_request.rs) edit text, show targets and the area label, attach reference items and delete the request.

### Deleting selections

1. **Delete/Backspace** removes every selection kind in one gesture: layers, reference items, pointers and requests, or the focused boundary when nothing is selected. The canvas action modules collect the selection and call `removeCanvasSelection` in [useCanvasEdits.ts](../crates/desegnos-ui/src/app/selection_edit.rs), which sends one `delete_items` command.
2. The dock's row trash buttons use the same path: a layer row, reference row, pointer row or request row deletes just that item, and a boundary is removed as a page or as one linked size through `delete_items` page/size ids. [RequestProperties](../crates/desegnos-ui/src/app/property_request.rs) has its own Delete request action.
3. Core removes explicitly selected requests first, then their targets, then `prune_requests` drops dangling targets and requests left with nothing to act on. The gesture is one undoable step and its toast offers Undo.

### Generation: request → element operations → apply

1. Each `PendingRequest` in `Project.requests` carries its text, attachments, targets and optional area. Requests are built on the canvas by Pick clicks, a drawn area or F/Shift+F, or edited in the request dock or a layer's Properties box (which edits the one request that targets only that layer).
2. **Generate** → `prepare_generation` → `GenerationService::prepare_requests` → `Project::prepare_targeted_requirements` freezes a `RequirementsSnapshot`: brief, decisions, exceptions, each request's text, targets and area, all linked sizes and element trees, reference, pointers, pictures and capabilities. Every pending request is frozen with its own digest, so changing its text, targets or area makes the snapshot stale. It carries a SHA-256 digest. The job is persisted before any paid send.
3. `start_generation` / `retry_generation` stream from the selected provider with cancellation, deadline, usage and validation. The accepted reply is a `GenerationCandidate`: per-request `ElementOperation`s (`ReplaceChildren`, `Update`, `Insert`, `Remove`, `InsertInBoundary`, `AddReference`), generated image requests, pointer classifications, decision proposals and design criticism. `get_generation` polls the latest job; `list_generations`/`get_past_generation` expose history; `cancel_generation` and `discard_generation` stop or drop it.
4. `apply_generation` rechecks that the snapshot is still current, resolves permitted images through the provider and project picture store, then `Workspace::apply_generated` → `Session::apply_generation` → `apply_generation_output`. The core validates ids, scope and layout, assigns element ids, applies overrides/Play actions, records the applied job id and publishes the new elements. This is one undo step.
5. `record_generation` stores the draft dossier (`GenerationDossier`: attempt, base revision, requirements/candidate digests, summary, targets, proposals, criticism, application status) for history and audit. Automatic site application never silently accepts identity proposals.

### Export: model visuals, generated behaviour, PDF/PNG/SVG and clashes

1. **Export** → useExportJobs.ts → native `prepare_export`. Native checks project id/revision, inclusion and saved-version requirements, chooses a destination and freezes `plan_export`.
2. [web_codegen.rs](../crates/desegnos-core/src/web_codegen.rs) compiles HTML/CSS from the resolved website/app-screen model and linked sizes. Missing, uncached change-pointer behaviours can require an AI job; AI replies supply marked JavaScript, not replacement markup or CSS. Direct exports can write without a provider request; missing behaviours are reported rather than invented.
3. [render.rs](../crates/desegnos-core/src/render.rs) and [render/pdf.rs](../crates/desegnos-core/src/render/pdf.rs) write slides as `slides.pdf` and images as PNG/eligible SVG. Bundles pass to storage's staged writer. Full exports record version, destination, page files, pointer fingerprints and accepted behaviour cache; previews use temporary folders.
4. A prepared AI job waits for the explicit `start_export` paid-send decision. Parsing and bundle validation check frozen identity, behaviour ownership, syntax, paths and size limits before writing.
5. `recheck_export` detects drift in pointer-marked code. Keep code rewrites the comment to match; Keep comment forgets wiring for rebuilding. Contradicting pointers resolve with `ResolvePointerClash`; broken endpoints are reattached or removed. useExportJobs.ts schedules checks on project updates and window focus.
6. `open_in_browser` serves the last export through `LocalSite`; `open_export_folder` checks its destination; `desegnos-export.json` is the manifest. These are ordinary output files. Implementation alone does not prove responsive or visual quality; see [capability status](../CANVAS.md#capability-status).

### Preview export and Play

1. **Preview export** (Ctrl/Cmd+Enter) calls `prepare_export` with `preview: true` and exactly one included webpage/app-screen boundary. It writes to a fresh temporary preview folder without the manifest, serves it through `LocalSite` at a token-prefixed loopback URL, and ProjectCanvas.tsx draws it in an opaque sandboxed iframe over the boundary. A revision change marks it stale; Refresh re-exports, Escape/Close calls `close_preview` and stops the server.
2. **Play** (Shift+Space) is client-only and never saved. `PlayState` (`src/projectCanvas/play.ts`) holds the active boundary plus hidden elements and swaps. Clicking an element runs the matching pointer whose `Pointer.play` action was classified by generation: go to boundary, show, hide, toggle or swap. Go-to re-fits the camera on the target boundary. Escape exits.
3. Preview and Play share `preview-overlay`/`.playing` canvas layers, but Preview shows real exported code while Play only restyles the in-memory design.

### Website import to elements

1. **Import website…** calls `prepare_website_import_url` or `pick_website_import_source` → bounded fetch (`fetch_website_snapshot`) or read (`collect_import_snapshot`/`collect_import_html`) into a private import folder, served by `LocalSite` and held in `WebsiteImportState`.
2. [WebsiteImport.tsx](../crates/desegnos-ui/src/app/imports.rs) renders each page in a hidden iframe through [websiteImportExtract.ts](../crates/desegnos-ui/assets/website-extractor.js). The page itself runs in a nested script-disabled frame; only the extractor reads the DOM and posts a compact `WebCapture` tree of positions, text, computed styles, links, pictures and script tags.
3. `import_website_pages` validates routes and picture sources, downloads or reads bounded images, stores them through `Project::prepare_picture`, then calls the pure `import_website` conversion in core. It returns pages, elements, reference notes, behaviour pointers where recognisable, linked-size overrides and pictures.
4. `Command::ImportWebsite` applies the whole import in **one undo step**. Page code never runs; scripts become notes or pointer comments.

Brand import is separate: `prepare_website_import_url` and `pick_website_import_source` (website evidence) feed [identity.rs](../src-tauri/src/identity.rs) and [identity_source.rs](../crates/desegnos-storage/src/identity_source.rs) collect evidence; `analyze_identity` asks the configured provider; approved findings and logos go through `import_context` into brief decisions and project pictures as one undo step. Evidence pages and source files never gain file or network authority.

### Start page, untitled projects and recovery

1. Launch asks `get_app_settings`. With **Show start page on launch** on, [StartPage.tsx](../crates/desegnos-ui/src/app/start.rs) shows the Home rail, Blank canvas and template tiles, then recent projects. Turning the setting off calls `new_untitled_project` immediately and, if recoveries exist, offers them.
2. A template (`website`, `appScreen`, `slideDeck`, `socialImage`) creates its own starter boundaries with common sizes; `blank` creates one untitled canvas. Untitled projects get the lowest unused `Canvas N` and live in app data until their first save names them.
3. Recent projects support pin, remove and Enter/double-click open. `forget_recent_project` and `set_recent_project_pin` only change the catalogue; the project files are untouched.
4. Recovery offers appear on Home and in the project surface. Recover opens the hidden autosave branch in its own tab; Open saved version opens the file and discards the autosave; dismiss discards the autosave copy. A failed checked save shows SaveConflict.tsx instead of overwriting.

## Terminology: spec vs code

[GLOSSARY.md](../GLOSSARY.md) is authoritative for names. Current code still carries older identifiers:

| Spec term | In code | Note |
| --- | --- | --- |
| **Boundary** | `Page`, `PageSize`, `Page.sizes`, `BoundaryKind::{Page, Screen}` | One `Page` draws one boundary per linked size. "Page" here is a canvas output, not an HTML page or a website home page. |
| **Layer** | `Element`, `ElementKind::Group` | A layer is one element or a group; `ElementMeta` carries its request history and context. |
| **Request** | `PendingRequest`, `Project.requests`, `RequestLayer`, `RequestBoxEditor`, [RequestProperties](../crates/desegnos-ui/src/app/property_request.rs), `request_history.rs` | Requests belong to the project, not to one layer, so one request can target a mix of layers, boundaries, reference items and pointers. The old **Frame** word survives only in the session label `"AI filled frames"`, historical wording for a generation step. |
| **Reference** | `Project.reference`, `ReferenceItem`, `ReferenceKind`, reference.tsx | The spec renamed **Moodboard** to Reference. No `moodboard` identifier remains in `crates/` or `src-tauri/`; only the glossary's Gone table still records the old word. |
| **Pointer / comment / wired** | `Pointer`, `Pointer.comment`, `PointerWiring`, `PointerState` | `Pointer.play` holds a classified simple action. |
| **Clash** | `PointerState::{CodeChanged, Contradicts, Broken}`, `ExportRecord.pointers`, `pointer_fingerprints` | Resolved by `ResolvePointerClash`, `SetPointerWiring`/Keep code and `ForgetExportPointer`/Keep comment. |
| **Linked sizes / base size / override / placeholder** | `PageSize`, `Page.sizes`, `ElementOverride`, `Element.overrides`, `resolve_for_size`, [sizes.ts](../crates/desegnos-ui/src/app/responsive.rs) | This size / All sizes controls choose scope; double-click enters groups or text. Placeholders mark hidden elements. |
| **Play / Preview export** | `PlayState`, `playClick`/`playPointerAt`, `prepare_export { preview: true }`, `LocalSite` | Play is transient; Preview runs the real export in a sandbox. |
| **Export / Open in browser** | `ExportPlan`, `plan_export`, `ai_export_bundle`, `direct_export_bundle`, `ExportRecord`, `LocalSite` | Websites/app screens compile visuals from the model and may use AI for missing behaviour; slides/images render directly. |
| **Project file / version / history / alternative** | `ProjectDatabase`, `versions` table, `ProjectHistoryView`, `branches` table, `create_alternative` | Restore is a new version and one undo step. |
| **Flexible / Precise** | `GenerationMode::{Fuzzy, Strict}` | Project-level setting frozen into the generation job. |
| **Scope / targets** | `Scope` (project, boundary or layer) and `PendingRequest.targets` | Decisions and exceptions carry a `Scope`; a request's scope is its targets plus what pointers grant. |
| **Targets** | `RequestTarget` (`element`, `boundary`, `reference`, `pointer`), `coveredTargets`, `requestTargetKey`, `scope_for` | What a request may change. Pick targets what you click, an area targets what its outline covers, and F/Shift+F target the selection. Core validates targets on every edit and prunes those that disappear. |
| **Request shape** | `RequestShape` (`rect`, `ellipse`, `polygon`, `freehand`), `RequestArea`, [requestGeometry.ts](../crates/desegnos-ui/src/app/request_geometry.rs) | Coverage uses the real outline: `requestAreaContains`, `requestShapePath` and `requestShapeBounds` in the renderer, `RequestShape` validation in core. Rectangle, ellipse, polygon and freehand are implemented; Shift+F takes a selected shape's outline. |

Named views persist in `Project.views`; commands and validation live in [model.rs](../crates/desegnos-core/src/model.rs), the Layers UI in [layers.tsx](../crates/desegnos-ui/src/app/layers.rs), and camera/shortcut handling in useProjectCanvas.tsx and [keyboardActions.ts](../crates/desegnos-ui/src/app/actions.rs). [views.rs](../crates/desegnos-core/tests/views.rs) covers the model contract.

## Tests, builds and evidence

| Command | Runs |
| --- | --- |
| `npm run desktop` / `npm run dev` | `scripts/gpui.mjs` → native GPUI editor plus headless native services. |
| `npm run build` | Build the GPUI editor and native services in release mode. |
| `npm test` | `cargo test --workspace` through `scripts/run.mjs cargo`. |
| `npm run check:rust` | Clippy for the workspace, all targets, warnings denied. |
| `npm run test:editor` | `scripts/test-editor.mjs` runs every top-level `tests/*.test.mjs`: release orchestration and the launcher. |
| `npm run test:vault` | `scripts/test-vault.mjs`: native secret-service vault flow against a loopback provider. |
| `npm run release:local` | `scripts/build-release.mjs`: GPUI sidecar plus native host release build (no bundle), then an isolated Linux editor workflow check. `--dist` keeps the full LTO release profile. |

Every top-level test file runs under one of these scripts. Packages are installed with `npm` (`package-lock.json`). `node scripts/startup-test.mjs --binary <path>` runs the guarded startup check directly; set `DESEGNOS_XVFB_GUARD_DIR` to a directory inside the private runtime dir if your Xvfb wrapper reserves per-display lock files there.

| Test file | Covers |
| --- | --- |
| [hug_synchronization.rs](../crates/desegnos-core/tests/hug_synchronization.rs) | Fixed-geometry edits and Hug synchronization in descendants and size overrides; replaces the former timing probe. |
| [template_projects.rs](../crates/desegnos-core/examples/template_projects.rs) | Example binary that prints the starter template projects. |
| [build-release.test.mjs](../tests/build-release.test.mjs) | Release orchestration, `--dist` profile and failure stopping. |
| [tauri-launcher.test.mjs](../tests/tauri-launcher.test.mjs) | Launcher `CI` normalization and environment. |
| [fixtures/resolution.json](../tests/fixtures/resolution.json) | Golden per-size resolution output for one fixture project. |
| [resolution_fixture.rs](../crates/desegnos-core/tests/resolution_fixture.rs) | Writes and checks that fixture; fails when it is stale. |
| [native/gpui-editor.mjs](../tests/native/gpui-editor.mjs) | Builds the GPUI editor and drives real workflows on a guarded Xvfb display and private session bus. |
| [native/gpui-services.mjs](../tests/native/gpui-services.mjs) | Native service host over its private pipe: projects, edits, generation and export. |
| [native/gpui-visual.mjs](../tests/native/gpui-visual.mjs) | Screenshots the editor states in light and dark themes and checks them. |
| [native/provider-server.mjs](../tests/native/provider-server.mjs) | Loopback provider fixture that asserts no synthetic keys leak. |
| [native/oauth-server.mjs](../tests/native/oauth-server.mjs) | Loopback OAuth/JWKS fixture. |

Evidence lands under `test-results/`, which is gitignored:

- `test-results/startup/<ISO>-<pid>/`: `app.log`, `startup.png`, `report.json`, `cleanup.json`, Xvfb log.
- `test-results/system-vault/<ISO>-<pid>/`: vault test evidence.

Logs, screenshots and JSON at the root of `test-results/`, including records of removed suites, are historical records from earlier work; they are not regenerated by the current scripts.

## Scripts and documents

- [run.mjs](../scripts/run.mjs), [toolchain.mjs](../scripts/toolchain.mjs): shared Cargo/Tauri process runner and pinned toolchain discovery.
- [test-editor.mjs](../scripts/test-editor.mjs): discovers and runs the top-level Node test files.
- [build-release.mjs](../scripts/build-release.mjs): local release build and startup check; `--dist` for publishing.
- [startup-test.mjs](../scripts/startup-test.mjs), [test-vault.mjs](../scripts/test-vault.mjs), [xvfb.mjs](../scripts/xvfb.mjs), [native-guard.mjs](../scripts/native-guard.mjs): guarded native diagnostics; `native-guard.mjs` holds the process-group, private-XDG and desktop-unchanged checks shared by the startup, vault and smoke tests.
- [usage-report.mjs](../scripts/usage-report.mjs): summarises local usage JSONL and generation folders (`job.json`, `REQUIREMENTS.md`) into Markdown from the data folder given as an argument or `DESEGNOS_DATA_DIR`. It sends nothing.
- [docs/](./): contracts and guides, including [CHATGPT_CONTRACT.md](./CHATGPT_CONTRACT.md), [IDENTITY_IMPORT.md](./IDENTITY_IMPORT.md), [INSTALL_AND_FIRST_SITE.md](./INSTALL_AND_FIRST_SITE.md), [GENERATION_BENCHMARK.md](./GENERATION_BENCHMARK.md) and the CodeMirror dependency records. Check their claims against source before changing behaviour.
