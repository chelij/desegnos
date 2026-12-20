# Desegnos release plan

Updated 2026-12-14. Product direction is [PRODUCT.md](PRODUCT.md); the canvas concept is [CANVAS.md](CANVAS.md); editor look and behaviour are [DESIGN.md](DESIGN.md). Where this file and PRODUCT.md disagree on direction, PRODUCT.md wins.

## What ships

Desegnos is a native, local-first All-in-One Creative Suite (Websites, App Screens, Slide Decks, Social Images, plus vector & image editing) built on GPUI, a Rust native host, SQLite `.desegnos` project archives, and one unified HTML/CSS/SVG + CEF rendering/export engine. Each layout owns its own element tree and editable HTML, CSS, and JavaScript. Export produces ordinary web files, PDFs, PNGs, and SVGs with no Desegnos runtime or host lock-in. For today's architecture and module map, see [docs/PROJECT_MAP.md](docs/PROJECT_MAP.md).

## Current state

The GPUI + CEF code-first editor and independent-layout model are implemented on `main`:

- Native GPUI editor with CEF canvas rendering, pan/zoom, rulers, snapping, selection, inline text edit, layers/properties docks, split code drawer (HTML/CSS/JS), and independent layouts per page.
- Inline AI editing (`Ctrl+K`) and generation jobs directly updating layout-local HTML/CSS/JS with atomic checkpoints, multi-provider BYOK (OpenAI, Anthropic, Google, OpenRouter, OpenCode Go, Custom OpenAI-compatible/local), and explicit cost/budget controls.
- Content-addressed `.desegnos` SQLite storage with automatic version history, named branches, crash recovery, and website import.
- Same-engine export for Websites/App Screens (HTML/CSS/JS), Slides (PDF), and Images (PNG/SVG).

Remaining gaps for v0.1 are tracked in TaskCraft (`DES`): 11 open editing/round-trip/polish tickets, end-to-end blank-to-website verification with real AI edits, release-binary smoke checks on Linux and Windows, updated user docs, and a launch demo clip.

## Staged release path (v0.1 → v1.0)

### Stage 1 — Public v0.1 (Current Milestone)
Public source-available release on GitHub Releases (MITNC-1.0, BYOK), announced immediately (Show HN / Reddit) with a blank-to-website demo clip. Real user feedback from v0.1 steers v0.2 priorities.

- **Output scope:** Ship all 4 output types (Website, App screen, Slide deck, Social image) as early preview; **Websites** is the verified release gate.
- **Platform scope:** CI builds Linux, Windows, and macOS ([release.yml](.github/workflows/release.yml)). Linux and Windows release binaries must pass manual smoke verification before tagging; Windows and macOS installers ship **unsigned** with explicit workaround instructions; **macOS is explicitly labeled untested** in the release notes and README.
- **Onboarding:** Refresh [README.md](README.md) and [docs/INSTALL_AND_FIRST_SITE.md](docs/INSTALL_AND_FIRST_SITE.md) + record a blank-to-website demo clip (rely on existing starter templates; no bundled sample project or walkthrough wizard in v0.1).

#### v0.1 release gates (hard blockers)
1. **Checks & build:** `cargo test --locked -p desegnos-core -p desegnos-storage`, `npm run check:rust`, and release build pass.
2. **Blank-to-website end-to-end gate:** Build a real responsive website from a blank canvas using AI edits, visual Properties adjustments, deletion/iteration, export, and reopen — working cleanly without workarounds, with the exported site working in an independent browser.
3. **All 11 open TaskCraft usage/polish tickets resolved:**
   - Core editing & Visual↔Code round-trip: `DES-69` (layered click hit-testing), `DES-64` (AI buttons in Properties), `DES-58` (CSS properties import), `DES-65` (code cleanup for deleted elements), `DES-63` (offscreen slider release), `DES-67` (grid toggle visibility), `DES-46` (Insert popup on delete).
   - First-impression polish: `DES-68` (immediate snap settings), `DES-49` (unified Properties labels), `DES-48` (Styles → Colours box), `DES-56` (tool-specific cursors).
4. **Release-binary smoke pass:** Manual smoke verification on packaged **Linux** and **Windows** binaries (launch, CEF canvas render, AI connect, edit, export, reopen).
5. **Docs & launch assets:** [README.md](README.md) and [docs/INSTALL_AND_FIRST_SITE.md](docs/INSTALL_AND_FIRST_SITE.md) updated for CEF, Request tool, code-first HTML/CSS/JS, unsigned Windows/macOS install steps, and explicit macOS-untested / early-preview caveats; blank-to-website demo clip recorded.
6. **Safety & data contracts:** No AI request sends without explicit user approval/budget rules; projects save, reopen, recover after crash, and restore history cleanly.

### Stage 2 — v0.2–v0.5 (Pro Systems, Vector/Image Studio & Zero-Friction AI)
- **One Brand, Every Format:** True **Components with Overrides** (web navbars/cards, Master Slides, social templates), full **Design Tokens** (color, typography, spacing, radius, shadow), and **Cross-Output Adaptation** (e.g. adapt a Website Hero into Slides or 1080×1080 Social Images).
- **Unified Vector & AI Image Studio:** Native GPUI SVG vector path/boolean/mask tools writing clean inline `<svg>`; non-destructive Rust/AI image pipeline (AI generate, mask inpaint/outpaint, background removal, upscale) stored in SQLite; side-by-side AI visual variations obeying Design Tokens.
- **Zero-Friction AI Bridge:** 1-click OAuth provider connect (e.g. OpenRouter PKCE) + local Ollama/llama.cpp auto-detection.
- **Platform Trust:** Apple Developer + Windows code signing and notarization, real macOS runtime verification, and tested cross-platform auto-updater.

### Stage 3 — v0.6–v0.9 (Motion, Data & Batteries-Included Shipping)
- **Visual States & Motion:** Hover/focus/active state authoring, timeline/scroll animations, and real slide presentation transitions.
- **Batteries-Included Shipping:** Local content collections/CMS, 1-click static deploy (Cloudflare/Netlify/GitHub Pages), curated templates/icons, lightweight export adapters (e.g. `.pptx`, static/framework targets), and read-only shareable preview/review links. Stay local-first (no multiplayer CRDTs).

### Stage 4 — v1.0 (Mainstream Creator Release)
- **Hosted Desegnos AI:** Paid hosted generation as a native provider adapter (one account, unified credits across LLM, image, SVG, and search), with BYOK and local models preserved as first-class.
- **Full Verification:** All 4 output types ([three finished examples](CANVAS.md#next-milestone-three-finished-examples) + app screen), Website Import, and generation quality verified across signed Linux, macOS, and Windows builds.

## Contracts that do not change

- **Placement fidelity.** AI-made elements land in the request area that asked for them. Exports keep positions, size and grouping close to the canvas; Flexible/Precise is a project setting.
- **Scoped changes.** A request changes only its picked or covered targets unless a change pointer explicitly grants wider permission; reference pointers grant read-only context.
- **Ordinary output.** Exports open without Desegnos and are not locked to a host.
- **Untrusted imports.** Fetched sites are bounded, public-address-only downloads. Page code never runs during import, rendering or analysis. Imported bytes are data, not instructions.
- **Local authority.** Credentials live in native secure storage or session memory. The renderer never reads a secret. Export destinations and file writes are chosen and performed natively.
- **History never rewrites itself.** Saves append versions. Restoring a version is one undo step. Export metadata is not an undo step.
- **Plain language.** Controls perform implemented operations; unfinished capabilities are disabled and say so.
- **Opt-in diagnostics.** Crash and error reports are off by default and never include prompts, site content, keys or file paths.
