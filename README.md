# Desegnos

A native, local-first visual creative suite with spatial AI. Place elements where you want them on an infinite canvas, describe changes in place, edit visually in Properties or directly in the split Code drawer, and export ordinary files you own with zero vendor lock-in.

Built in Rust with **GPUI** for the native editor, an embedded **CEF** engine for live canvas rendering, website import, and export, in-process native services (`desegnos-desktop`), and single-file **SQLite** (`.desegnos`) versioned storage.

## Download & v0.3 status (unpublished preview)

**`v0.3.0` is not published yet.** [GitHub Releases](https://github.com/chelij/desegnos/releases) currently lists only the older **`v0.2.2` test build** — do not install `v0.2.2` expecting `v0.3.0` behavior. Once `v0.3.0` is tagged, this section will link the exact `v0.3.0` tag and release assets; until then, follow [Build from source](#build-from-source) and [Install and build your first site](docs/INSTALL_AND_FIRST_SITE.md).

- **Bring your own key (BYOK):** Connect OpenAI, Anthropic, Google, OpenRouter, OpenCode Go, or any local OpenAI-compatible server in **Settings → AI**.
- **Outputs:** Websites, App screens, Slide decks, and Social images are all included. **Websites** is the target v0.3 release gate; Slides, Social images, and App screens ship as early preview.
- **Platforms (packaged `v0.3.0` runtime verification pending):**
  - **Linux:** AppImage and `.deb` packaging verification pending (`DES-72`).
  - **Windows:** **Unsigned** — packaged runtime verification pending (`DES-72`; SmartScreen will require **More info → Run anyway**).
  - **macOS:** **Unsigned and untested** — expect Gatekeeper prompts (`xattr -cr /Applications/Desegnos.app`); see the [install guide](docs/INSTALL_AND_FIRST_SITE.md#macos-unsigned-untested) before trying.

### Documentation

- [Install and first site](docs/INSTALL_AND_FIRST_SITE.md)
- [Product direction](PRODUCT.md)
- [Release plan (v0.3 → v1.0)](RELEASE_PLAN.md)
- [Canvas concept](CANVAS.md)
- [Editor design](DESIGN.md)
- [Glossary](GLOSSARY.md)
- [Project map](docs/PROJECT_MAP.md)
- [Snags](docs/SNAGS.md)

## What the app does

**One canvas per project.** Boundaries define what ships: a page, slide, or image. Everything inside a boundary ships at export; everything outside every boundary is reference material for the AI and never ships. Phone, tablet, and desktop layouts sit side by side and remain independent — editing one leaves the others intact.

**Visual editing + real HTML, CSS, and JavaScript.** Every web layout owns its element tree and editable HTML, CSS, and JavaScript, rendered live through the embedded CEF engine. Select, move, resize, edit text inline, adjust typography/layout/styles in Properties, or toggle the split **Code** drawer for direct code edits with bidirectional sync.

**Spatial AI requests (`F` / `Ctrl+K`).** Pick target elements or draw a request area on the canvas and describe what you want. Inline AI edits update layout-local HTML, CSS, and JavaScript directly with atomic checkpoints, multi-provider BYOK (including separate LLM and image models), and explicit cost/budget controls.

**Pointers, Play, and Preview.** Draw a pointer from a layer or boundary to its target with a plain-language comment (reference pointers grant read-only context; change pointers permit edits). **Play** (`Shift+Space`) tests simple interactions on the canvas; **Preview** (`Ctrl/Cmd+Enter`) runs the real exported page in place.

**Website import.** **Import website…** captures a URL, folder, or ZIP in a script-disabled frame and converts pages into editable boundaries, layers, pictures, and reference notes (undoable in one step).

**Local-first projects and history.** A project is a single `.desegnos` SQLite file containing the design and its content-addressed version history. Saves create labelled versions automatically, **Version history** restores any version in one undo step, and **Alternatives** let you branch designs locally. Exports write ordinary folders (`index.html`, CSS, JS, assets, PDF, PNG, SVG) with no Desegnos runtime.

**Keyboard-driven.** Every tool and action shares one keymap in [keymap.json](crates/desegnos-ui/assets/keymap.json), mirrored in tooltips and **Menu → Keyboard shortcuts**.

## Build from source

Requirements: Node.js, the pinned Rust toolchain (`rust-toolchain.toml`), GPUI graphics dependencies, a desktop portal, and a Secret Service provider on Linux. The build scripts provision the pinned CEF SDK and GPUI fixes automatically.

```sh
npm install
npm run dev        # Native GPUI editor, painted on the GPU through Vulkan
npm run desktop    # Same native editor
npm run gpui       # Explicit native editor command
```

On a machine without a usable Vulkan device, the editor retries with software rendering automatically. Pass `--software` (`npm run desktop -- --software`) to force software rendering up front.

Checks:

```sh
npm run check:rust   # Clippy, all targets, warnings denied
npm test             # Cargo workspace tests
npm run test:editor  # Node tests for release orchestration and the launcher
```

Build both native executables with `npm run build`, or use `npm run release:local` for a local release build and isolated Linux check. Keep `desegnos` and `desegnos-gpui` together when running unpackaged builds; release bundles package GPUI and CEF together.

## Custom AI providers

In **Settings → AI**, choose **Custom API**, enter the provider's OpenAI-compatible base URL,
then click **Connect**. For Synthetic, use `https://api.synthetic.new/openai/v1`.
Connect your API key, select a discovered model, enter its input/output price ceilings,
and save. Use the provider's published rates (or zero for a subscription with no extra charges).
Custom APIs must support `/models`, streaming `/chat/completions`, and JSON-object responses.
HTTPS is required except for loopback servers. Keys are stored separately for each base URL;
changing the URL resets the selected model and its pricing. Existing providers keep their settings.

## OpenCode Go

Create a personal API key for your Go workspace in the [OpenCode Console](https://opencode.ai/docs/console/harnesses/#get-an-api-key).
In Desegnos, open **Settings → AI**, choose **OpenCode Go**, connect the key, and choose a model.
Enter the model's input and output price ceilings and save. You can use zero for both if your subscription covers the requests and Extra Usage is off.

## Web search and public website references

Inline AI requests (`F` / `Ctrl+K`) and Request History **Reply** can inspect public HTTPS URLs you mention in a request statically (sampling page structure and stylesheets without running page scripts or downloading assets; for JS-rendered layouts, attach a screenshot instead). Public URL inspection requires no search provider or container engine.

To let the AI model run web searches (`search_web`) during Requests, open **Menu → Settings → Web Search** and choose one of:

- **Automatic:** checks launch environment variables in order:
  1. `DESEGNOS_SEARXNG_URL`: an existing SearXNG instance with JSON results enabled.
  2. `FIRECRAWL_API_KEY`: [Firecrawl Search](https://docs.firecrawl.dev/api-reference/endpoint/search), without scraping.
  If neither is set, web search stays off until you choose and save a provider in Settings.
- **My SearXNG:** uses your saved HTTPS or loopback HTTP SearXNG base URL with JSON results enabled.
- **Firecrawl:** stores your Firecrawl API key in your system credential vault (never in project files).
- **Temporary SearXNG (optional):** runs the official `docker.io/searxng/searxng:latest` container bound to loopback on a random port with JSON enabled and a bounded lifetime that cleans up even if Desegnos exits abruptly. Supported on Linux (rootless Podman or local Docker) and on Windows and macOS (local Docker Desktop or Podman machine running Linux containers). Docker and Podman are never bundled or required; choosing **Temporary SearXNG** in Settings checks local engine readiness and offers an explicit opt-in image download if the image is not cached yet.

Desegnos never downloads container images automatically, never changes your Docker/Podman context, and never falls back silently to another search provider on error. Only the model's search query is sent to the configured provider, and `search_web` is exposed only when the selected provider is ready.

## Project layout

```text
crates/desegnos-core/     Project model, canvas elements, generation, export plans, website import.
crates/desegnos-storage/  .desegnos SQLite project, versions, safe writing, import snapshots.
crates/desegnos-ai/       Providers, credentials, ChatGPT, image APIs, safe website fetching.
crates/desegnos-ui/       Native GPUI editor, controls, canvas, browser preview and service client.
crates/desegnos-desktop/  Native services, workspace, generation, export and thin desktop launcher.
docs/                     Contracts, guides and the project map.
```

Only current project formats are supported. Keys, sign-in tokens and crash reports stay separate from project files. See [SECURITY.md](SECURITY.md) for reporting a vulnerability.

Desegnos is licensed under MIT + NO CLAUDE License (MITNC-1.0, `LicenseRef-MITNC-1.0`); see [LICENSE](LICENSE). This is a source-available license derived from MIT that excludes Anthropic, PBC and its affiliates.
