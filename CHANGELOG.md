# Changelog

## 0.3.0 (unreleased)

First public preview of Desegnos: a native GPUI editor with an embedded CEF rendering engine, independent layouts, bidirectional visual/code editing, and spatial AI.

- **Native GPUI editor & embedded CEF canvas:** GPU-accelerated (Vulkan, with `--software` fallback) native desktop editor backed by an embedded CEF engine for live canvas rendering, Play, Preview, and export.
- **One infinite canvas per project:** Page, Screen, Slide, and Image boundaries with a dot grid; everything inside a boundary ships at export, and everything outside stays as AI reference material.
- **Independent layouts:** Phone, tablet, and desktop layouts sit side by side and each owns its own element tree and editable HTML, CSS, and JavaScript—editing one layout never mutates another.
- **Visual editing & split Code drawer:** Select, move, resize, edit text inline, adjust typography/layout/styles in Properties, or edit HTML/CSS/JS directly in the split Code drawer with bidirectional sync.
- **Spatial AI requests (`F` / `Ctrl+K`):** Target elements or draw request areas on the canvas; inline AI edits update layout-local HTML, CSS, and JavaScript with atomic checkpoints, cancellation, cost/budget controls, and multi-provider BYOK (OpenAI, Anthropic, Google, OpenRouter, OpenCode Go, ChatGPT plan, or local OpenAI-compatible servers, with separate LLM and image models).
- **Pointers, Play, and Preview:** Reference and change pointers with plain-language comments, automatic link lines, in-canvas Play (`Shift+Space`), and live exported Preview (`Ctrl/Cmd+Enter`).
- **Website import & design references:** Capture a URL, folder, or ZIP in a script-disabled frame into editable boundaries, layers, pictures, and reference notes (one undo step), or attach website design references via URL or web search (Firecrawl / SearXNG).
- **Local-first `.desegnos` storage:** Single-file SQLite projects with content-addressed version history, automatic labelled versions, local Alternatives branches, crash recovery, and save-conflict handling.
- **Zero-lock-in exports:** Ordinary HTML/CSS/JS folders for websites and app screens, plus PDF slide decks and PNG/SVG images.
- **Unified keymap & release hygiene:** One shared keymap (`keymap.json`) for tooltips, menu, and keyboard help; opt-in scrubbed crash reports, update checks, private security reporting, and install guide.

**v0.3 platform & output status (unreleased):** Websites is the target release gate (Slides, Social images, and App screens ship as early preview). Packaged runtime verification for Linux (AppImage/`.deb`) and Windows (unsigned) is pending; macOS is unsigned and untested.
