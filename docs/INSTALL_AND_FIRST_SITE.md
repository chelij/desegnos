# Install and build your first site

## Install

> **v0.3.0 status (unpublished):** `v0.3.0` installers are not published yet. [GitHub Releases](https://github.com/chelij/desegnos/releases) currently only lists the older **`v0.2.2` test build**. Once `v0.3.0` is published, download the exact `v0.3.0` release package for your platform and verify it against its checksums file; until then, build from source per [README.md](../README.md#build-from-source).
>
> **Outputs & AI:** **Websites** is the target release gate; Slide decks, Social images, and App screens are included as early preview. AI features require your own API key (BYOK) or a local OpenAI-compatible model server.

### Linux (packaged verification pending)

CEF is bundled with the release for canvas rendering, website import, and export. Make sure your desktop session provides:

- `xdg-desktop-portal` and a desktop backend (such as `xdg-desktop-portal-gtk`) for native file dialogs.
- A Secret Service provider (such as GNOME Keyring) running and unlocked in your session for secure API-key storage.

For the **AppImage**, make the file executable in your file manager or terminal and run it:

```sh
chmod +x ./<download>.AppImage
./<download>.AppImage
```

For the **.deb** on Debian-based systems:

```sh
sudo apt install ./<download>.deb
```

Then launch **Desegnos** from your applications menu. Package installation does not start or unlock your keyring service.

### Windows (unsigned, packaged verification pending)

Windows builds are **not code-signed yet**. When running the installer or executable, Windows SmartScreen will display an unrecognized-app warning:

1. Click **More info**.
2. Click **Run anyway**.

### macOS (unsigned, untested)

> **Warning:** macOS builds are compiled in CI but have **not been runtime-tested on a Mac** and are **not code-signed or notarized**.

If you want to try the macOS preview anyway, drag `Desegnos.app` into `/Applications` and clear the quarantine attribute before opening:

```sh
xattr -cr /Applications/Desegnos.app
```

If macOS still blocks launch, open **System Settings → Privacy & Security** and click **Open Anyway**.

## First site

1. Desegnos opens on Home: choose **Blank canvas**, a starter template (Website, App screen, Slide deck, Social image), or a recent project. **Menu → Preferences → Show start page on launch** turns Home off. Draw a **Boundary** (`B`) to create a page if you started from a blank canvas.
2. Connect an AI provider in **Menu → Settings → AI** (or **Connect AI**). Desegnos supports **OpenAI**, **Anthropic**, **Google**, **OpenRouter**, **OpenCode Go**, and **Custom API** (including local OpenAI-compatible servers such as Ollama or llama.cpp). Paste your API key, select your LLM (and optional image model), and save. API keys stay in your system credential vault and never enter project files.
3. Place elements by hand from the tool strip (`R` rectangle, `O` ellipse, `T` text, `L` line, `Shift+Ctrl/Cmd+K` image, `Ctrl/Cmd+I` insert any element), or use the **Request** tool (`F`) to pick target layers or drag a request area on the page. You can also select any element and press `Ctrl/Cmd+K` to ask AI for a scoped edit.
4. Choose the Request scope right in the composer: **Element** to limit edits to the selected layer or request area, **Page** to allow edits across the active layout, or **Global** for project-wide changes.
5. Submit the request. The AI edits the active layout's real **HTML, CSS, and JavaScript** directly inside an atomic checkpoint while keeping the canvas live. Keep the result, continue refining visually, or press `Ctrl/Cmd+Z` to undo in one step.
6. Edit visually or in code: click elements to select, double-click text to edit inline, drag to move or resize, and adjust layout, typography, fill/stroke, and styles in **Properties**. Toggle the split **Code** drawer anytime to inspect or edit the layout's HTML, CSS, and JavaScript directly.
7. Use **Play** (`Shift+Space`) to test simple pointer interactions on the canvas, or **Preview** (`Ctrl/Cmd+Enter`) to run the real exported page in place. Press `Esc` to return to editing.
8. To start from an existing site, use **Menu → Import website…** (URL, folder, or ZIP) to convert pages into editable boundaries, elements, pictures, and notes in one undoable step.
9. Save with `Ctrl/Cmd+S`. A project is stored as one `.desegnos` SQLite file with automatic version history (**Version history** restores any prior version in one undo step; **Alternatives** lets you branch designs).
10. Export with `Ctrl/Cmd+E`, choose a destination folder, and open the exported `index.html` in any browser. Exported websites are ordinary static HTML, CSS, and JavaScript files with no Desegnos runtime.

API-key requests use your provider's billing directly; stopped requests can still incur provider charges. Keys and tokens are never saved inside `.desegnos` files.

## Updates and support

Desegnos checks for updates after launch and via **Menu → Check for updates…**.

- **Linux (AppImage / `.deb`), Windows, and macOS:** In `v0.3`, update checks verify the latest release manifest and offer **Download** to open the GitHub Releases page. Automatic in-app installation is not enabled yet.

Crash reports are opt-in. After an unexpected close, **What's included** lets you inspect the scrubbed report, **Report on GitHub** opens a prefilled issue for you to review and submit, and **Dismiss** deletes the local report. Nothing is sent automatically; there is no telemetry.

Use [GitHub Issues](https://github.com/chelij/desegnos/issues) for bugs and feature requests. Report vulnerabilities privately as described in [SECURITY.md](../SECURITY.md).
