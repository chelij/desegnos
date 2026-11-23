# GPUI experiment results — 2026-11-10

**Keep the prototype; do not approve a full migration yet.** Native GPUI improved pan and zoom cadence in these software-rendered scenes. Single-layer drag had the same median cadence, with worse native tail behavior at 2,560 layers. Embedded website preview worked, but the direct child webview covered overlapping GPUI controls. Hardware performance and full editor fidelity remain unproven.

## Canvas measurements

Optimized native Rust build; production React bundle importing the existing `ProjectCanvas` unchanged. Both run sequentially in Wry/GPUI host windows on private Xvfb `:90`, with the same 1,200 × 900 viewport, synthetic project geometry and installed Liberation Sans font. Each scene is 25% text and 75% boxes. The renderer order reverses at the larger scene. Each phase retains 180 callback intervals after warm-up; low values are better.

Machine: AMD Ryzen 7 5800X (16 logical CPUs), Linux 7.2.15-2-omarchy, Mesa 26.2.6 llvmpipe/lavapipe (LLVM 23.1.4), WebKitGTK 2.54.2, GTK 3.24.52. GPUI 0.2.2 and Wry 0.57.0 are pinned. Both renderers were forced to software rendering. This is **not a hardware GPU benchmark**.

| Layers | Trace | GPUI median / p95, ms | Current React canvas median / p95, ms | Intervals >25 ms, GPUI / React |
| ---: | --- | ---: | ---: | ---: |
| 640 | Pan | 16.0 / 16.0 | 31.0 / 32.0 | 0 / 180 |
| 640 | Zoom | 16.0 / 16.0 | 42.0 / 48.0 | 0 / 157 |
| 640 | Drag | 16.0 / 16.0 | 16.0 / 17.0 | 0 / 0 |
| 2,560 | Pan | 16.0 / 16.0 | 37.0 / 40.0 | 8 / 180 |
| 2,560 | Zoom | 32.0 / 32.0 | 63.0 / 70.0 | 180 / 180 |
| 2,560 | Drag | 16.0 / 32.0 | 16.0 / 25.0 | 17 / 8 |

The clean confirmation run reproduced the first complete run's median behavior: at 2,560 layers, GPUI pan/zoom were 16/32 ms versus React's 37/63 ms (first run: 16/32 versus 37/65). The first run's GPUI pan p95 was 32 ms; the confirmation's was 16 ms. Treat tail measurements as variable, not a fixed guarantee.

GPUI view-render callback intervals and WebKit `requestAnimationFrame` intervals are different observations of a refresh-limited rendering loop. WebKit timestamps have coarser precision; GPUI's virtual-display interval is about 16 ms and WebKit's about 16.7 ms. Small differences around that floor do not establish a speedup. Neither metric measures input-to-photon latency. Both automated drag traces were checked to move the layer visibly; native dragging was also checked with real XTest input. The native canvas lacks much of the current editor's selection UI and general rendering behavior. These numbers demonstrate a promising rendering path, not feature-equivalent editor performance.

The baseline contains the real theme styles. Earlier development/debug smoke runs were excluded. The clean confirmation had no concurrent build/check job. Full Tauri IPC, storage, AI, other panels, startup time and memory use were not compared.

## Website preview on Linux

| Check | GPUI / direct Wry | Current React preview |
| --- | --- | --- |
| Render the actual core HTML/CSS export (640 elements) | Passed | Passed |
| Real pointer click updates JavaScript counter | Passed | Passed |
| Real keyboard input updates the page | Passed | Passed |
| In-page link activates | Passed | Passed |
| Escape while focus is in the page returns to the editor | Passed through prototype bridge | Passed through production bridge |
| Resize the viewport from 1,040 to 660 px, responsive probe updates | Passed | Not exercised |
| Draw a GPUI control over the browser | Browser occludes it | Native-child composition is not involved inside the React editor |
| Native Wayland preview | Not supported by this Wry child-window route; not run | Not tested here |

The prototype uses an opaque-origin sandboxed iframe with the production preview sandbox permissions, not an unsandboxed external website. The page is a frozen core export plus an interaction strip. Preview does not regenerate from prototype edits. The native wrapper's Escape bridge and GTK event pumping are prototype integration code.

The pink GPUI overlay is visible when the browser is hidden and disappears behind the browser when shown. The harness verifies both states by sampling the same screenshot pixel: exposed `[244,63,94]`, covered white. This is a real compositing limitation of **this GPUI 0.2.2/direct-Wry path**. Current GPUI Kit/Fast documents other composition paths; this experiment does not evaluate them. An application could keep all controls outside the browser rectangle, use a separate preview window, or evaluate newer composition support before migration.

- [Native canvas](results/gpui-640-canvas.png) and [current React canvas](results/react-webkit-640-canvas.png).
- [Browser covering the native overlay](results/gpui-640-preview.png) and [the same overlay with the browser hidden](results/gpui-640-overlay-without-browser.png).
- [Native preview after clicks and typing](results/gpui-640-preview-click.png), [narrow viewport](results/gpui-640-preview-narrow.png), and [current React preview](results/react-webkit-640-preview-click.png).

## Checks and limits

The optimized native build, locked dependency resolution, Rust formatting, prototype script syntax, production app typecheck/build and complete isolated interaction harness passed. The bootstrap was checked to leave an already-patched dependency unchanged. A final focused run also passed the exported-element count assertion and clean close of both windows. The close handler drops the GTK child before its X11 parent and defers quitting past GPUI's X11 close callback. The source project's existing large-bundle build warning remains.

Loading a generated 2,560-layer `.desegnos` through the copied-file path reproduced identical project JSON. Its original SHA-256 stayed unchanged. Desktop checks confirmed the original X11 socket/lock identities and desktop connection were unchanged after each run. Test windows and private process groups were cleaned up.

Published GPUI 0.2.2 required an X11 window-handle shim and an old `xattr`/current-libc constant fix; both are confined to this experiment. Wry also needs an XCB-to-Xlib XID adapter. No production dependency was replaced. These are costs of this pinned release; newer GPUI versions must be assessed on their own.

The native renderer supports simple boxes and text, not the project's full rendering contract. It does not establish complex project fidelity, accurate text wrapping across exports, image performance, stack/grid behavior, production editing/undo, IME, accessibility, real monitor scaling, native Wayland integration or hardware acceleration. Software results cannot predict NVIDIA/Wayland performance.

## Recommendation and next step

The canvas result justifies continuing a bounded GPUI investigation. It does **not** justify replacing the editor today. Next, evaluate a current GPUI composition implementation with an overlapping menu/dialog, then run the same scenes on an isolated hardware-accelerated display and add representative image/text/layout projects. Keep the existing Rust project format, export and model throughout.

[Run instructions and scope](README.md). [Confirmation summary](results/summary.json), [first complete run](results/first-run-summary.json), [project-file check](results/project-file-check.json), [desktop check](results/desktop-check.json), [final preview and close check](results/preview-and-close-summary.json), [its desktop cleanup check](results/preview-desktop-check.json) and the four renderer/scene JSONL files in `results/` preserve the measurements and input evidence.

Upstream references: [published GPUI 0.2.2](https://docs.rs/crate/gpui/0.2.2), [Wry child-webview documentation](https://docs.rs/wry/0.57.0/wry/struct.WebViewBuilder.html#method.build_as_child), [GPUI Kit's experimental webview/composition guide](https://gpui-kit.com/docs/webview/).
