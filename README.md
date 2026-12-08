# Desegnos

A visual canvas with AI. Place elements exactly where you want them on an infinite canvas, by hand or by describing them in a request. Everything stays visual while you work; export compiles website and app-screen HTML/CSS from the design, AI can supply missing pointer behaviour, and slides and images render directly.

Desegnos uses a native GPUI editor written in Rust. The existing project, storage, AI and export services remain authoritative in a headless native host; website preview and import use embedded browser views. The frontend migration is in progress; see [the port status](docs/GPUI_PORT.md) for verified workflows and remaining gaps.

- [Product direction](PRODUCT.md)
- [Canvas concept](CANVAS.md)
- [Editor design](DESIGN.md)
- [Glossary](GLOSSARY.md)
- [Project map](docs/PROJECT_MAP.md)
- [Snags](docs/SNAGS.md): open usability problems; live runs add to it

## What the app does

**One canvas per project.** Boundaries are the outputs: a page, slide or image. Pages cover websites and app layouts, with growing or fixed heights; Website and App screen remain starter templates. Everything inside a boundary ships at export. Everything outside every boundary is reference for the AI and never ships. Boundaries sit side by side, never overlap, and linked sizes (phone, tablet, desktop) share their elements with per-size overrides.

**Elements, layers and requests.** Boxes, text, shapes, lines, images, buttons, links, form controls, video, embeds and code blocks are visual elements. A box can lay its children out freely, in a stack or in a grid. A layer is one element or a group, with its own AI request history and context. A request picks targets or covers an area; the AI returns editable elements.

**Pointers.** A pointer is a line from a layer or boundary to its target. Its comment is the instruction. A reference pointer grants read-only context; a change pointer permits changes to its target within the project. Simple pointers run visually in Play; the rest compile at export.

**Play and Preview.** Play makes a boundary clickable and runs simple pointers on the canvas. Preview export builds the real page in the background and runs it over the boundary in a sandbox. Escape returns to the design.

**Import.** Import context reads a website, folder or ZIP as untrusted brand evidence. **Import website…** renders a site's pages in a hidden, script-disabled frame and converts them into elements: containers become boxes, text becomes text, images join the project picture store, controls become their kinds, and links between imported pages draw automatic link lines. Scripts become reference notes and recognisable behaviours become pointers with comments, left unclassified.

**Projects and history.** Several projects can be open as project tabs. A project is one `.desegnos` SQLite file holding the design and its version history. Saves create labelled versions; History restores one as a single undo step; Alternatives are named branches. Exports stay ordinary folders outside the project.

**Keyboard.** Every tool and action has a shortcut from one keymap in [keymap.json](crates/desegnos-ui/assets/keymap.json). The tool strip tooltips, the menu and **Menu → Keyboard shortcuts** read the same table. Shortcuts stay out of text fields except where saving and preview still make sense.

The next milestone is [three finished examples](CANVAS.md#next-milestone-three-finished-examples): a social image, a short slide deck and a responsive two-page website that preserve their intended appearance through editing, export and reopening. Current [capability status](CANVAS.md#capability-status) records implementation and limited test evidence separately; finished-output quality remains unverified. App screens export as web files, not native packages.

## Run it

Requirements: Node.js, the pinned Rust toolchain, GPUI graphics dependencies, WebKitGTK 4.1, a desktop portal and a Secret Service provider on Linux. Build wrappers prepare the pinned GPUI SDK fixes before resolving the workspace.

```sh
npm install
npm run dev        # Native GPUI editor, painted on the GPU through Vulkan
npm run desktop    # Same native editor
npm run gpui       # Explicit native editor command
```

On a machine without a usable Vulkan device the editor launches anyway and retries with
software rendering. Pass `--software` (`npm run desktop -- --software`) to use software
rendering up front.

Checks:

```sh
npm run check:rust   # Clippy, all targets, warnings denied
npm test             # Cargo workspace tests
npm run test:editor  # Node tests for release orchestration and the launcher
```

Build both native executables with `npm run build`, or use `npm run release:local` for the local release profile and an isolated Linux editor check. Keep `desegnos` and `desegnos-gpui` together; `desegnos` starts the editor and also provides its private services. Bundles include GPUI as a sidecar. Linux runtime workflows are tested; the new macOS/Windows bundles still need validation.

The old `prototype:gpui` command is an alias for the native editor.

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

## Website design references

Select a canvas request and choose **Edit request & references**. Under **Website design
reference**, paste a public HTTPS URL and choose **Use URL**, or search for a site and choose
**Use as design reference** on the matching result. Save the request before generating.
The attachment records the source and a short sample of static layout and styles. It does
not run page scripts, copy assets, or reproduce the rendered site. For a site that needs
JavaScript to render, an attached screenshot makes a better visual reference.

Choose **Menu → Settings → Web Search** and save a Firecrawl API key (kept in your system credential vault), your own SearXNG URL, or temporary SearXNG. **Automatic** uses these launch environment variables in order:

1. `DESEGNOS_SEARXNG_URL`: an existing SearXNG instance with JSON results enabled.
2. `FIRECRAWL_API_KEY`: [Firecrawl Search](https://docs.firecrawl.dev/api-reference/endpoint/search), without scraping.
3. If both are unset, Desegnos uses rootless Podman on Linux to start a temporary SearXNG
   instance for the search. The first download asks for approval; the image stays cached,
   but the container is removed after the search. It is bound to loopback and has a hard
   runtime limit even if the app exits unexpectedly.

Search sends only the phrase you enter, not your request or project. A configured backend
that returns no results or an error does not trigger a fallback. **Use URL** bypasses search
and needs no API key or Podman. The AI provider stays the same.

## Project layout

```text
crates/desegnos-core/     Project model, canvas elements, generation, export plans, website import.
crates/desegnos-storage/  .desegnos SQLite project, versions, safe writing, import snapshots.
crates/desegnos-ai/       Providers, credentials, ChatGPT, image APIs, safe website fetching.
crates/desegnos-ui/       Native GPUI editor, controls, canvas, browser preview and service client.
src-tauri/                Native services, workspace, generation, export and private pipe transport.
docs/                     Contracts, guides and the project map.
```

Only current project formats are supported. Keys, sign-in tokens and crash reports stay separate from project files. See [SECURITY.md](SECURITY.md) for reporting a vulnerability.

Desegnos is licensed under GPL-3.0-only; see [LICENSE](LICENSE).
