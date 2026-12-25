# Desegnos infinite canvas

[Product direction](PRODUCT.md) defines the editing rules. See [Design](DESIGN.md) for controls and the [glossary](GLOSSARY.md) for terms. The [project map](docs/PROJECT_MAP.md) covers the current format and migration.

## Idea

One infinite canvas per project. Everything on it is visual: you place elements by hand or ask the AI to fill a request, and what you see is the design. Generate writes and caches behaviour code; export compiles website or app-screen HTML/CSS and writes only behaviour still missing. Slides and images export directly. The bounds you draw decide what ships. Placement and control still win over AI convenience.

## Primitives

| Primitive | User draws | Becomes |
|---|---|---|
| **Element** | Text, box, shape, line, image, control… | A visual item that can have children |
| **Layer** | — | One element, or a collection of elements, with its own AI request history and context |
| **Request** | A box with what you want in it | A box element the AI fills with visual elements |
| **Boundary** | A rectangle on empty canvas | An output: a page, slide or image, with its own sizes |
| **Pointer** | A line from an element or boundary to something else | Behaviour or reference, described by its comment |
| **Reference** | Anything placed outside every boundary | Material the AI can read; never shipped |

## Bounds decide what ships

- Inside a boundary: the design that ships at export.
- Outside every boundary: reference (images, pasted URLs, notes, swatches).
- Pasting from another app follows the same rule: text or an image pasted inside a boundary becomes a layer, and outside every boundary it becomes reference.
- Dropping files from the file manager follows the same rule: pictures and text become layers inside a boundary or reference outside it, and other accepted files attach to a request under the pointer.
- Dragging between the two converts. A reference image dragged into a boundary becomes an image element; an element dragged out becomes reference while keeping its appearance and complete element tree. Dragging it back restores that element. Drops never run generation; reference content may create a draft request for an explicit Generate action.
- Selecting elements or a boundary plus reference items and writing a request sends those items as context. No attach step.

## Elements and layers

- An element is any visual item that can have children: box, text, ellipse, line, image, button, input and other controls, video, embed, and code blocks carried into the export. Boxes hold children and lay them out freely, in a stack (row or column, gap, padding) or in a grid.
- Place and style elements on the canvas. Web pages can also store editable HTML, CSS and JavaScript.
- A layer or boundary can carry a **behaviour**: what it does by itself, in plain words, such as "rotates to point at the mouse" or "text scrolls left forever". It is a change pointer from the layer to itself, drawn as a badge. A request can set it when the canvas cannot show what was asked (motion, timers, hover, data, games). Requests are its only input. Generate writes and caches its JavaScript in the background within the spending limit; Preview and Export build anything still missing. Properties shows its text and state read-only. It may change anything on its page.
- A layer is one element or a collection of elements (a group). Each layer carries its AI request history and context (attachments, reference items, pointers touching it), shown in Properties under the layer's own settings.
- Users add elements by hand; the AI request box is the fallback for anything they would rather describe. Common elements sit in the tool strip; Insert lists every kind.
- The Request tool works like a pointer by default: the cursor is an arrow, clicking anything targets it (Shift-click adds more, click again removes), and a request box appears beside the targets to type in. Enter sends it to the pending requests; Escape cancels.
- **By area**, draw where the result should go. **By selection**, select layers and press F or Mod+K. For example, select a card and ask for a separate animated background behind it.
- A request area can be any shape. The Request tool's flyout offers Pick (the default), then Rectangle, Ellipse, Polygon and Freehand (lasso); coverage uses the real outline, not its bounding box. Any shape already on the canvas can define one: select a shape and press Shift+F to turn its outline into a request area (the shape itself stays).
- See [request scope](PRODUCT.md#what-makes-it-different). Keep editing while a request runs. Apply independent edits together, preserve conflicting manual edits and show what the request proposed.

## Linked elements

- A name is a label, not a link: naming a layer, or clearing its name, never links or detaches it. On a linked copy the name is the linked name every copy shares.
- **Make linked** (Mod+Alt+K) is its own action, on the selection bar and in Properties. On one layer it makes that layer a linked element; on several it joins them under one linked name. It uses the layer's name when it has one, otherwise the next free name; when copies differ in content it asks which copy wins. Every copy is then one element, so editing one edits all of them, across boundaries and sizes. Each copy keeps its own position.
- Mod+V shows a small inline choice at the paste point: Linked or Unlinked, with "Use as default". Once a default is set, Mod+V uses it; Mod+Shift+V always shows the choice.
- Unlink (Mod+Alt+B) detaches a copy. Elements with different structure (different element kinds or different children) cannot be linked and say so inline.
- The same linked element can sit in many places on the canvas and be used in different ways around it.

## Pointers

- The comment is the spec. "Clicking a project opens it here" on a shelf → viewer pointer becomes behaviour.
- A **reference** pointer (dashed) gives read-only context. A **change** pointer (solid arrow) lets generation change its target within the project. External URLs and reference items stay read-only. A pointer does not link copies.
- The kind is a compact toggle in the comment editor; the line shows it, and generation and export read it wherever pointer permission is decided.
- Simple pointers work visually on the canvas in Play: go to a boundary, show, hide, toggle, swap content. The AI recognises these from the comment. Everything else compiles at export.
- The comment is written on the line. Zoomed out, it collapses to an icon.
- Link lines: when a text or button element links to another boundary, a faint line draws itself; nobody draws those by hand.

## Clashes

The canvas never resolves disagreements silently. A clash turns the affected lines amber; clicking one offers the choices in place, no dialog.

| Clash | Choices |
|---|---|
| A pointer's exported code was changed outside it (hand edit of the exported files, another request) | **Keep comment** (rebuild at next export) or **Keep code** (rewrite the comment to match) |
| Two pointers contradict | **Keep this one** or **Merge** |
| Source or target deleted | **Reattach** or **Remove** |

Each export records a fingerprint of the code it made for every pointer. A pointer whose comment changed since the last export is not a clash; it simply needs exporting (dashed line).

## Output types

| Boundary type | Exports as | Who builds it | Pointer between boundaries means |
|---|---|---|---|
| Webpage | HTML, CSS, JS | Desegnos; AI for missing behaviour | Link, embed or behaviour |
| App screen | HTML, CSS, JS | Desegnos; AI for missing behaviour | Navigation |
| Slide | PDF (deck) | Desegnos, directly | Order and transition |
| Image | PNG or SVG | Desegnos, directly | Variant |

Website and app-screen exports contain ordinary web files. The browser displays the layout for its viewport width. Test appearance and interaction in the [finished examples](#next-milestone-three-finished-examples).

## Layout and sizes

- One canvas per project, saved in the project file.
- Each layout owns its layers and optional HTML, CSS and JavaScript. Editing Desktop leaves Mobile intact.
- To reuse a design, ask “Adapt Desktop to Mobile”. The result has its own layer IDs. Undo the adaptation in one step.
- A **Page** can have several layouts side by side. **Grow** follows content height. **Fixed** scrolls overflowing content in web exports.
- Boundaries never overlap. Moving or growing one pushes its neighbours aside, so every element belongs to exactly one boundary.
- Boundary **Background** uses the shared swatch and hex control, with white, off-white, light grey, dark grey, near-black and black presets. New boundaries start at `#ffffff`; new text and lines choose readable defaults from background luminance. The editor theme changes only the editor. Canvas and SVG/PNG/PDF/web exports use the boundary background.
- The toolbar **Export** panel lists every boundary with Include, name, Page/Slide/Image and Page Preview controls. Click a name to select its boundary; Preview also works for excluded web/app boundaries. Folder and export/send controls follow the list.
- Any boundary can be deleted, including the first one drawn. The first remaining included boundary becomes the entry that export opens first and the editor focuses.

## Rendering, Play and Preview export

- The canvas is the design surface. A web page’s stored code is editable in the Code drawer and is used in browser preview.
- **Play** (Shift+Space on a boundary): the boundary becomes clickable and simple pointers run visually. A web boundary with behaviours or other change pointers opens Preview instead, since only exported code runs them. In slide decks, Play presents one slide at a time, starting from the selected slide or the first; arrows, Space and Page Up/Down navigate. Escape stops.
- **Preview export**: exports the focused webpage/app-screen boundary in the background. When AI is connected and behaviours are missing, it starts the code job within the spending limit and otherwise waits for Send; without AI it names the unbuilt behaviours. It runs the real result in place over the boundary, in a sandbox. It shows the last preview until the design changes; Escape returns to the design.
- Web exports set CSS `color-scheme` on `:root` and a matching meta tag. AI behaviour requests judge light/dark suitability from the boundary background and content colours; direct exports and invalid AI values use background luminance.
- **Open in browser** serves the last export for a final check in a real browser.
- **Minimap**: a small overview in the bottom-right corner draws every boundary and reference item with the visible viewport on top; click or drag it to move the view. It hides while the whole canvas fits on screen; Shift+M shows or hides it.
- **Named views**: Layers lists saved cameras. Click one to glide back to it, double-click to rename it, and use '+' to save the current camera. Mod+Alt+1–9 saves the current camera to that slot; Alt+1–9 returns to it.

## Import

Importing a website (address, folder, archive) renders it and converts it into elements and layers on the canvas: one boundary per page, boxes for containers, text, images and controls with their computed positions and styles. Scripts and behaviour come across as pointers with comments where they can be recognised, otherwise as reference notes.

## Saving and versions

- A project is one `.desegnos` file: a SQLite database holding the current design and its whole history. Exports stay ordinary folders and record the version they came from.
- Content-addressed: boundaries, reference, pointers, the brief and pictures are stored as blobs by hash, so unchanged parts are stored once across all versions. A version is a manifest of hashes with a parent, time and label.
- Every save is one transaction (write-ahead logging), so a crash never leaves a half-written project. Saves create versions automatically, labelled from their undo steps; saves seconds apart are combined.
- History (top bar) lists versions; restoring one is a single undo step. Alternatives are named branches of versions to switch between, e.g. "dark version".
- Save a copy without history writes only the current version; Compact history thins out old versions.

## Keyboard

The canonical shortcut registry is `crates/desegnos-ui/assets/keymap.json`. **Mod** means Ctrl on Linux/Windows and Command (⌘) on macOS. Alt and Shift use the native ⌥ and ⇧ symbols in macOS UI; Ctrl always means the physical Control key.

<!-- canonical-keymap:start -->
### Tools (canvas)

| Action | Keys |
|---|---|
| Transform artwork | Q |
| Select tool | V |
| Boundary tool | B |
| Request tool | F |
| Request from a shape outline | Shift+F |
| Text tool | T |
| Rectangle tool | R |
| Ellipse tool | O |
| Line tool | L |
| Pen tool | P |
| Point editor tool | A |
| Image tool | Mod+Shift+K |
| Insert any element | Shift+I |
| Pointer tool | W |
| Note tool | N |
| Pan tool | H |
| Hold to pan | Space |
| Hold to zoom | Z / Alt+Z |
| Eyedropper | I |

### File, tabs and app chrome

| Action | Keys |
|---|---|
| New project | Mod+N |
| Open project… | Mod+O |
| Save | Mod+S |
| Save as | Mod+Shift+S |
| Close project | Mod+W |
| Command palette | Mod+/ |
| Keyboard shortcuts | F1 / Shift+/ |
| Next project tab | Ctrl+Tab |
| Previous project tab | Ctrl+Shift+Tab |
| Preferences | Mod+, |

### Edit, clipboard and typography

| Action | Keys |
|---|---|
| Undo | Mod+Z |
| Redo | Mod+Shift+Z / Ctrl+Y (Linux/Windows) |
| Cut | Mod+X |
| Copy | Mod+C |
| Paste | Mod+V |
| Paste with linked or unlinked choice | Mod+Shift+V |
| Duplicate | Mod+D |
| Copy style | Mod+Alt+C |
| Paste style | Mod+Alt+V |
| Paint format | Mod+Alt+Shift+C |
| Link layers | Mod+Alt+K |
| Unlink layers | Mod+Alt+B |
| Delete selection | Delete / Backspace |
| Rename selected layer | Mod+R / F2 |
| Find and replace across project | Mod+Shift+F |
| Toggle bold | Mod+B |
| Toggle italic | Mod+I |
| Increase font size | Mod+Shift+. |
| Decrease font size | Mod+Shift+, |
| Opacity 100% | 0 |
| Opacity 10% | 1 |
| Opacity 20% | 2 |
| Opacity 30% | 3 |
| Opacity 40% | 4 |
| Opacity 50% | 5 |
| Opacity 60% | 6 |
| Opacity 70% | 7 |
| Opacity 80% | 8 |
| Opacity 90% | 9 |
| Select all | Mod+A |
| Select child | Enter |
| Select parent | Shift+Enter |
| Nudge | Arrows |
| Far nudge | Shift+Arrows |
| Toggle underline | Mod+U |
| Find in Code drawer (Code drawer) | Mod+F |

### Arrange, layout and components

| Action | Keys |
|---|---|
| Flip horizontal | Shift+H |
| Flip vertical | Shift+V |
| Adapt layout | Mod+Alt+Shift+A |
| Align left | Alt+A |
| Align horizontal centres | Alt+H |
| Align right | Alt+D |
| Align top | Alt+W |
| Align vertical centres | Alt+V |
| Align bottom | Alt+S |
| Distribute horizontally | Alt+Shift+H |
| Distribute vertically | Alt+Shift+V |
| Hide or show selection | Mod+Shift+H |
| Lock or unlock selection | Mod+Shift+L |
| Bring forward | Mod+] |
| Send backward | Mod+[ |
| Bring to front | Mod+Shift+] |
| Send to back | Mod+Shift+[ |
| Group | Mod+G |
| Ungroup | Mod+Shift+G |
| Wrap in Stack | Shift+A |
| Combine: Union | Alt+Shift+U |
| Combine: Subtract | Alt+Shift+S |
| Combine: Intersect | Alt+Shift+I |
| Combine: Exclude | Alt+Shift+E |

### View, guides, Code and Run

| Action | Keys |
|---|---|
| Zoom in | Mod+= |
| Zoom out | Mod+- |
| Zoom to 100% | Mod+0 / Shift+0 |
| Fit all boundaries | Shift+1 |
| Fit the selection | Shift+2 |
| Show or hide the minimap | Shift+M |
| Save the current view | Mod+Alt+1–9 |
| Go to a saved view | Alt+1–9 |
| Hide or show panels | Mod+\ |
| Toggle rulers | Shift+R |
| Toggle guides | Mod+; |
| Lock guides | Mod+Alt+; |
| Play | Shift+Space |
| Preview export | Mod+Enter |
| Request on selection | Mod+K |
| Export… | Mod+E |
| Next slide (presentation) | Right / Down / Space / PageDown |
| Previous slide (presentation) | Left / Up / PageUp |
| Toggle presenter notes (presentation) | N |
| Stop presentation (presentation) | Escape |
| Toggle grid | Mod+' |
| Toggle snap | Mod+Shift+' |
| Toggle Code drawer | Mod+\` |
| Apply Code drawer edits (Code drawer) | Mod+Enter |

<!-- canonical-keymap:end -->

Code drawer Mod+Enter applies the focused Code buffer; Canvas Mod+Enter opens Preview. Text and Code inputs keep their own clipboard/history, including plain-text paste with Mod+Shift+V. F1 opens the shortcut sheet and Shift+/ (the ? key) does so on the canvas.

Transform keys follow the conventions of Figma, Photoshop and Excel:

- Shift keeps a layer's ratio while resizing (images keep it by default and Shift frees it); Alt resizes from the centre; both combine. Shift snaps a drawn line's angle to 15° steps.
- Shift draws a square or circle while drawing a rectangle, ellipse, boundary or request area; Alt draws it from the centre.
- Shift locks a layer drag (and a reference drag) to the dominant axis.

Holding Z turns the pointer into a zoom tool: drag a rectangle to zoom to fit it, or click to zoom one step at the pointer (Alt+Z+click zooms out). Middle-mouse drag pans from any tool without changing the selection. Escape cancels the armed format painter.

Mod+D duplicates and remembers the offset: move the copy, press Mod+D again, and each new copy repeats the same offset until the selection changes. An Alt-drag duplicate followed by Mod+D repeats that drag's offset too. Mod+Alt+C copies the selected layer's style and Mod+Alt+V pastes it over the selection (one undo step); Mod+Shift+Alt+C arms the painter so the next clicked layer receives the style.

## Tools

The active tool decides what a click does, as in Photoshop. Each tool has its own cursor, a button in the tool strip and a single-key shortcut.

| Tool | Click or drag | Double click |
|---|---|---|
| Select | Select in this size | Enter group or edit text |
| Text | Place or edit text | — |
| Rectangle / Ellipse / Line | Draw the shape | — |
| Image | Place a picture | — |
| Request | Pick targets (default), or draw a request area in the flyout's shape; then type what to make or change | — |
| Boundary | Draw a Page, Slide or Image boundary | — |
| Pointer | Drag from an element or boundary to its target | — |
| Note | Place a reference note | — |
| Pan | Drag the canvas (or middle-mouse drag from any tool) | — |

## Example: chelib

- Boundary `index` holds layers for the chat background, portrait, project shelf and project viewer.
- Each project page (solopong, papan, sheets-ribbon…) is its own boundary nearby.
- Pointer shelf → viewer: "clicking a project opens it here". It works in Play by swapping the viewer's content, and Generate writes and caches its code.
- Reference beside it: sites and images the AI can draw from.

## Capability status

Reviewed 2026-10-28 against the current working tree. **Implemented** means a code path exists, with quality still unverified. **Verified** applies only to the checks stated in the cell, not to a finished output. **Not yet** means the capability is absent. Tests cited here were inspected, not rerun for this documentation update. No current execution record for the output-specific appearance gate was established, so no whole capability is marked Verified.

| Output type | Design | Interact (Play/pointers) | Export | Reopen |
| --- | --- | --- | --- | --- |
| Social image / Image | Implemented | Implemented (shared Play) | Implemented (PNG; eligible SVG) | Implemented |
| Slide deck | Implemented | Implemented (shared Play; presentation transitions: Not yet) | Implemented (PDF) | Implemented |
| Website | Implemented | Implemented | Implemented | Implemented |
| App screen | Implemented | Implemented | Implemented (web files; native app packaging: Not yet) | Implemented |

[Template tests](crates/desegnos-core/tests/canvas_templates.rs) check starter geometry. [Native layout checks](tests/native/gpui-independent-layouts.mjs) exercise separate layouts and browser navigation. [Request history checks](tests/native/gpui-request-history.mjs) exercise adaptation, Undo and exported behaviour with a scripted provider.

`slides_render_a_valid_pdf_and_images_render_png_and_svg` in [export.rs](crates/desegnos-core/tests/export.rs) asserts PNG signature/chunks, SVG dimensions, and a PDF header, page marker and EOF. These structural assertions do not prove appearance or a usable deck. No passing execution record for the current export changes was identified during this review.

Play implements go-to, show, hide, toggle and swap in [play.ts](../crates/desegnos-ui/src/app/play.ts). That shared path does not prove slide presentation, exported interaction fidelity or usable app behaviour. Static PNG/SVG/PDF outputs do not carry Play interactions.

Reopen uses the shared `.desegnos` database. `split_and_join_round_trip_and_unchanged_parts_keep_their_hash` in [storage.rs](crates/desegnos-storage/tests/storage.rs) checks model round-trip equality; [gpui-editor.mjs](tests/native/gpui-editor.mjs) includes “Reopen the saved project from Home”. Neither establishes intended appearance for each output type. No complete edit → export → reopen appearance evidence for the three finished examples was identified in the reviewed sources.

## Next milestone: three finished examples

Deliver three editable `.desegnos` sample projects with their ordinary exported files. All three remain pending. The gate is intended appearance after a meaningful edit, export, closing and reopening the saved project, and a second export. Record the app revision, platform, provider/model if used, exact edit, output files, owner verdict and screenshots of canvas, reopened canvas and opened export. This is a recorded review of real examples; it does not require new test infrastructure.

| Example | Needs before it is finished |
| --- | --- |
| Social image | One 1080 × 1080 image boundary with final headline, supporting copy, supplied picture/logo and intentional typography, crop, spacing and colour. Edit text and move/resize an element; save and reopen with assets intact. Open PNG and eligible SVG independently; check dimensions, clipping, opacity, text and image appearance against the design. |
| Short slide deck | Three 1920 × 1080 slides: title, content and closing slide, with consistent type, colours and imagery. Edit copy and layout on one slide without changing the others. Save and reopen all three; open the PDF independently and check slide order, page dimensions, text, images and clipping. Record any unsupported transition rather than presenting it as shipped. |
| Responsive two-page website | Design Home and About for desktop, tablet and a 390 px phone with real copy, navigation and local assets. Adapt one layout, then edit it independently. Save, reopen and verify the others stayed intact. Export twice. Check navigation, keyboard focus, pointer behaviour, content order and overflow at named and intermediate widths. |

The [release plan](RELEASE_PLAN.md) uses these examples as the next preview gate; file validity and build success do not satisfy the appearance gate.

### Sizing and shared styles

Every element has independent width and height modes: Fixed keeps its dimensions, Hug fits text or children, and Fill takes the available space. In a stack, Fill shares the remaining main-axis space and fills the cross axis; in a grid it fills its cell. In free layout it reaches the parent's edge from its offset. Optional minimum and maximum dimensions constrain every mode. These visual settings live in `ElementStyle.sizing`. Properties places the mode beside each dimension; Min / max reveals the optional limits.

Responsive preview uses the widest layout that fits, or the narrowest layout if none fits. Preview leaves saved layouts and history unchanged.

`Project.styles` contains named colour and text styles. A layer can reference colours for its fill, stroke and text, plus one text style for typography. References resolve for canvas, image/slide rendering and website CSS. Style edits update every reference; deleting a style preserves each reference's current resolved appearance as local properties. Add, update and remove commands each form one undo step. Properties offers style selection and creation; the dock's Styles section edits names and values and deletes styles.
