# Snags

Usability problems found by using the app for real, or by reading the UI code as a user would experience it. Every live run adds to this file instead of a temporary log, so findings carry over between sessions. Move a snag to **Fixed** with its commit when it lands.

Severity: **blocker** (stuck, wrong result or lost work), **annoying** (slows or confuses every time), **minor** (polish). Source: *live* (seen in the running app) or *code* (traced in the source).

## Open

- **minor** *live* — Right-clicking very small text at low zoom (32%) selects the page instead of the text, so Cut and Copy are disabled.
- **minor** *live* — The sticky Layers header (search and Add page) covers the top of the "Styles" row.
- **minor** *live* — A rejected edit shows the backend's raw message (for example "invalid args `command` for command `edit_project`…") instead of a plain sentence.
- **decision** — Ctrl/Cmd+I italicises only while typing; on a selected text layer it opens Insert. Making it italicise would need a different shortcut for Insert.

### By design (not fixing)

- Typing small text zooms the canvas in and back on Esc: tiny text is unreadable to edit in place.
- "Boundary" in export wording is the glossary term (GLOSSARY.md), not jargon.
- Generate starts without a cost review: it sends automatically only within the per-generation budget, chosen for speed.

## Fixed

### 2026-11-09 sweep — merged in `3417916`, follow-ups in `b536801`, `2a71d61`

Everything below was fixed, checked by the editor, canvas and Rust test suites and the native smoke test (33 steps, including a sweep that opens and closes every panel and overlay and relaunches the app). A1, B1, B2, C1, D1, D4, E1, E2, E4 and E5 were also checked by hand in the running app.

Live sweep: Website template, no AI connected, native test build on a private Xvfb display. Code audit: every surface in `src/`.

#### A. Responsive sizes and export output

- A1 **blocker** *live* — Exported Tablet and Phone text is clipped. Base-size text exports as `width:max-content`, but other sizes keep the canvas box (`width:185; height:29; overflow:hidden`), so a font that renders slightly wider wraps and the second line disappears ("Welcome to Nightfall" → "Welcome to").
- A2 **blocker** *code* — Properties shows base-size values while a narrower size is selected (`src/dock/selection.ts` resolves the element without the selected size), then writes edits scoped to that size.
- A3 **blocker** *code* — Editing text inline on a narrower size writes the base text even with "This size" chosen (`useProjectCanvas.tsx` text commit drops the size).
- A4 **blocker** *code* — The selection toolbar's fill swatch ignores "This size" (`keyboardActions.ts` `setSelectionFill`).

#### B. Export, Preview and Play

- B1 **blocker** *live* — Clicking Export in the toolbar immediately writes the site to disk before you can pick pages or a folder; the panel then shows "Exported". The toolbar button should only open the panel.
- B2 **annoying** *live* — Preview opens the Export panel too (even after you closed it), and marks the Export button pressed.
- B3 **annoying** *code* — A dismissed preview can reopen when its job finishes later; nothing invalidates in-flight preview work.
- B4 **annoying** *code* — Export preparation shows no busy state and allows repeat clicks; automatic behaviour writing leaves folder, page and output controls enabled.
- B5 **annoying** *code* — For pages with behaviour, Play launches Preview but the button stays "Play"; clicking again starts another preview.
- B6 **annoying** *live* — Play runs the page in place at the current zoom (32%); nothing visibly changes and the page isn't framed.
- B7 **annoying** *code* — Esc can't close Preview once focus is inside the previewed site (keys in the iframe never reach the editor).
- B8 **minor** *code* — Preview shows a blank area with no loading or failure state.
- B9 **annoying** *live* — The Export panel clips its own result: "Open folder" and "Open in browser" are cut off.
- B10 **minor** *live* — Export rows read "Page 1 · Page · Preview": the page name looks like a button and the output picker repeats "Page".
- B11 **minor** *live* — A toast repeats the panel's status ("Exported 1 boundary.").

#### C. Panels, dialogs and navigation

- C1 **annoying** *live* — Dock panel headers put the collapse chevron in the middle and Close at the far right.
- C2 **annoying** *live* — The Layers panel scrolls its "Add page" button half out of view.
- C3 **annoying** *code* — Esc doesn't close a workspace panel (brief, import, shortcuts…) while focus is inside it: the panel stops the key event first.
- C4 **annoying** *code* — Panels opened from Home (shortcuts, project location) have no Close button.
- C5 **blocker** *code* — Project-specific form drafts (rename, rule, grid) survive switching projects and then apply to the other project.
- C6 **annoying** *code* — Opening another panel throws away an unfinished AI reply or rule draft.
- C7 **annoying** *code* — AI settings closes (button or Esc) and loses unsaved changes without asking.
- C8 **blocker** *code* — Recovery "Dismiss" permanently discards a saved project's unsaved work with no confirmation.
- C9 **annoying** *code* — Closing a background tab with unsaved changes offers only Discard or Cancel; the active tab offers Save.
- C10 **annoying** *code* — Quitting with unsaved projects offers only "Keep editing" or "Close Desegnos", no Save.
- C11 **minor** *code* — Going Home hides all open project tabs; returning means finding "Back to canvas" in Menu.
- C12 **minor** *code* — The command palette doesn't return focus to what opened it, and disabled commands give no reason.
- C13 **annoying** *code* — Error notices with an action button vanish after ten seconds.

#### D. Canvas editing

- D1 **annoying** *live+code* — Right-click does nothing anywhere: no context menu on the canvas or in Layers.
- D2 **annoying** *code* — Dragging layers has no alignment guides or snapping to other layers (boundaries now have both).
- D3 **annoying** *code* — Several selected layers can't be resized together; the handles disappear.
- D4 **annoying** *live* — The floating selection toolbar covers the page label and content above the selection.
- D5 **annoying** *code* — Paste goes to the page under the last pointer position, not the selected page.
- D6 **annoying** *code* — Copy, cut and duplicate don't work on notes, reference images or requests.
- D7 **annoying** *code* — Ctrl/Cmd+B did nothing on a selected text layer, only while typing in it. (Bold now works; italic stays typing-only, see Open.)
- D8 **annoying** *code* — Enter doesn't start editing a selected text layer.
- D9 **annoying** *code* — F2 rename and the toolbar's "Link to…" do nothing when Properties is collapsed or hidden.
- D10 **annoying** *code* — Space on a focused toolbar or dock button pans instead of pressing the button.
- D11 **annoying** *code* — Clicking with the Boundary tool places the page at a default spot, not where you clicked.
- D12 **annoying** *code* — Shape tools silently draw nothing on a canvas without a page.
- D13 **minor** *code* — Fit does nothing on a canvas that only has notes or reference images.
- D14 **minor** *code* — A percent grid behaves as pixels.
- D15 **minor** *code* — "Snap requests to the grid" doesn't snap request areas.
- D16 **minor** *code* — Resize handles are reachable with Tab but do nothing from the keyboard.
- D18 **minor** *code* — Copied layers can't be pasted into another Desegnos window, and pasting elsewhere shows an internal marker.

#### E. Properties and wording

- E1 **annoying** *live* — Typography for a text layer (font, size, weight, colour) sits at the bottom of Properties, below Layout, Link and Behaviour.
- E2 **annoying** *live* — One layer, two names: Properties says "Text 1" / "Rectangle 1" under a "Box" heading; Layers says "Welcome to Nightfall".
- E3 **annoying** *live* — Text placed on Desktop also appears on Tablet and Phone, yet the toolbar offers "Make linked"; it's unclear whether the copies are linked.
- E4 **minor** *live* — "This size / All sizes" shows twice for one selection (toolbar and Properties).
- E5 **minor** *live* — Two zoom controls show at once (tool strip and status bar).
- E6 **minor** *live* — Page Properties files the page name and URL under "Layout".
- E7 **minor** *code* — The Rules tab calls each rule a "choice" ("Add a choice", "Save choice").
- E8 **minor** *code* — Invalid values in property fields silently revert on blur with no explanation.
- E9 **minor** *live* — The tool strip's Fit button has no accessible name.

#### F. Requests and AI

- F1 **annoying** *code* — The Request button sometimes saves and sometimes starts generating, depending on whether the target is a layer.
- F2 **annoying** *code* — A failed request save closes the editor and loses the typed text.
- F3 **annoying** *code* — Moving an open request to another target keeps the old text.
- F4 **annoying** *code* — Enter submits a request mid IME composition (Chinese, Japanese, Korean input).
- F5 **annoying** *code* — The Stop tooltip says "Esc" but Esc never stops generation.
- F6 **annoying** *code* — A whole-page request shows no prompt and no reply field in the AI conversation.
- F7 **annoying** *code* — A failed AI connection clears the pasted key.
- F8 **annoying** *code* — Ctrl/Cmd+S and Ctrl/Cmd+F do nothing inside a code field.

#### Found while verifying

- Adding a Phone, Tablet or Desktop size to a page failed: the request carried an unknown `preset` field — `b536801`.
- Clicking Preview while a preview was open rebuilt it instead of closing it; the button now toggles and shows as pressed — `2a71d61`.

### Earlier

- Export panel could not be closed once collapsed, and the pressed Export button reran the export instead of closing it — `86dbad6`.
