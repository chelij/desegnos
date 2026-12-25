# Desegnos product direction

Date: 2026-12-14. Owner decisions. Where this file and [RELEASE_PLAN.md](RELEASE_PLAN.md) disagree on product direction, this file wins; the release plan still governs technical, milestone, and safety contracts.

## What Desegnos is

**A native, local-first All-in-One Creative Suite with spatial AI.** A desktop design tool where you create websites, app screens, slide decks, social images, and vector/image graphics on one infinite canvas — by hand or by describing them. One `.desegnos` SQLite file holds the brand brief, design tokens, assets, and versioned branches. Everything runs on **one unified HTML/CSS/SVG + CEF engine**: GPUI provides native vector path/boolean/mask editing writing clean inline `<svg>`, CSS handles live non-destructive crop/masks/filters, and the Rust/AI backend handles non-destructive image operations (generation, mask inpainting/outpainting, background removal, upscaling) stored in SQLite with full undo. No dual-renderer split and no Photoshop-style freehand brush painting. You own the ordinary output files. See [CANVAS.md](CANVAS.md).

## What makes it different

**Placement and control.** Many AI creation tools start with a chat prompt and a generated result. In Desegnos, you decide where things go and the AI fills them in. When the choice is between AI convenience and user control, control wins.

What this means in practice:
- **Placement fidelity is the core quality measure.** AI-made elements land in the request that asked for them, and exports keep elements where they were placed, at about that size, in that order and grouping. Every Request composer exposes explicit **Global | Page | Element** scope controls to bound what the AI may edit.
- **One Page type for web output.** Website and App screen are templates, not different boundary types. Keep desktop, tablet, phone and custom sizes, with growing or fixed heights. Existing Screen projects retain their content and layout.
- **Visual first.** Work happens on the canvas, not in code. Generate writes and caches behaviour code; export produces ordinary files users can read and edit and builds only missing behaviour.
- **Keep the layout independent.** In an inline request, selection tells the AI where to start. A redesign can involve other layers in that layout. Changing another layout takes an explicit request, such as “Adapt Desktop to Mobile”. The two remain independent afterward.
- **The output is ordinary files** that open without Desegnos and are not locked to any host.

## Who it is for

**Primary:** designers, creators, hobbyists, small-business owners and freelancers who want to compose a social image, slide deck, website or app screen themselves, with AI helping inside their chosen areas. They need direct placement, editable layers and an output that keeps the intended appearance.

**Secondary:** developers who want a visual starting point for websites and app screens, and ordinary exported web files. App screens currently export as web files; native application packaging is not the promised output.

**Not the target:** people who want a finished output generated from a single sentence with no further input. Chat-first tools already serve them.

## Business model & AI access

| Phase | Model |
| --- | --- |
| v0.3 | Free, MITNC-1.0 (source-available), **bring your own key (BYOK)** and local OpenAI-compatible models. |
| v0.4–v0.5 | **Zero-friction AI bridge:** 1-click OAuth provider connect (e.g. OpenRouter PKCE) + local Ollama/llama.cpp auto-detection, alongside BYOK. |
| v1.0 | **Hosted Desegnos AI:** one account with unified credits routing best LLM, image, SVG, and search models per task. BYOK and local models remain first-class. |

Implications for current work:
- **Hosted generation is a provider.** Build it as one more adapter behind the `desegnos-ai` provider boundary, with the same frozen requirements, streaming, cancellation and usage reporting as the others. Nothing in the editor should assume a user-supplied key.
- **Report usage in provider-neutral terms.** Usage and cost display must already cover "plan/credits" vs. "USD estimate", as the ChatGPT path does today.
- **Accounts later.** A paid service will need sign-in, billing and a server. Don't build them before v1.0, but keep account state isolated in native code, the way ChatGPT accounts are handled.
- **Local-first, batteries-included core.** Keep projects as single-file `.desegnos` SQLite databases with lightweight template/export adapters; do not pursue real-time multiplayer CRDTs.

## AI providers

The ChatGPT-plan path and OpenAI-only support exist **for testing only**. The goal is **any major AI provider**: OpenAI, Anthropic, Google, OpenRouter, and local OpenAI-compatible servers.

- **Don't advertise ChatGPT-plan sign-in.** It stays available but should not be the headline. Further work on it is low priority.
- **Choose models per task.** Each provider declares its capabilities (vision, image generation, streaming), and features ask for a capability rather than a provider.

## Platforms

**Windows, macOS and Linux**, all as first-class platforms. Only Linux is verified today.
- **Code signing.** Start Apple Developer and Windows code-signing enrollment early, since lead times are long.
- **Test runners.** Native tests need Windows and macOS runners before release.

## Success measure

**"I can make an image, deck, website or app screen look how I imagined it, edit it, and keep that appearance when I export and reopen it."**

To make this testable:
- **Placement fidelity score.** For each benchmark scenario, compare each request box with the bounds of the element generated for it: relative order, alignment, size ratio, and whether it stayed inside its area.
- **Owner rating.** For each scenario: "looks like what I imagined" yes or no.
- **Kept rate.** The share of generations kept without Undo, measured in benchmark runs.
- **Time to a finished output.** From a new project to an exported image, deck, website or app screen that the owner rates "done".
- **Round-trip appearance.** Check the edited design, opened export and reopened project for each of the [three milestone examples](CANVAS.md#next-milestone-three-finished-examples). Current capability evidence is scoped in [CANVAS.md](CANVAS.md#capability-status).

## Feedback and diagnostics

- **Opt-in only.** Crash and error reporting is off by default and is offered once, in plain language. Reports never include prompts, site content, keys or file paths.
- **Send feedback.** Add a **Menu → Help → Send feedback** entry that opens a pre-filled issue or email with the app version and platform only.

## Testing with people

The owner tests by hand. After that, run a few short sessions with people in the primary audience: they make an image, short deck or two-page website without help while someone watches. File what you see as TaskCraft tickets.

## Launch

- **v0.3 public launch:** Tag v0.3 on GitHub Releases once the v0.3 gates in [RELEASE_PLAN.md](RELEASE_PLAN.md) pass, and launch publicly right away (Show HN / Reddit) with a short blank-to-website demo clip and honest platform/preview caveats. Use real user feedback from v0.3 to tune v0.4 priorities.
- **Capture demo material as you go:** save good results as sample projects and screen recordings.
- **Before v1.0 / paid launch, check the name:** complete a trademark and domain check for "Desegnos".

## Working process

- **Version control from now on.** Every change goes into git, one branch per feature or audit item, merged once its checks pass.
- **Small CI:** frontend build, Rust tests, clippy, canvas tests. Native workflow tests run locally until runners exist.
- **Evidence per change:** one native workflow test and screenshots of key states. `test-results/` is not committed. Keep only the latest run per feature locally.
- **Document order of authority:** PRODUCT.md (direction) → CANVAS.md and RELEASE_PLAN.md (current milestone and gates) → DESIGN.md (visual rules).
