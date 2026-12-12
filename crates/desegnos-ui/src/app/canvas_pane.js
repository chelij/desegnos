(() => {
    const editor = "desegnos-canvas://editor";
    if (window === top) {
        window.startCanvasHost = (token, url, placement) => {
            const frame = document.querySelector("iframe");
            let state;

            window.placeCanvas = (x, y, width, height, zoom) => {
                Object.assign(frame.style, {
                    width: width + "px", height: height + "px",
                    transform: `translate(${x}px, ${y}px) scale(${zoom})`
                });
            };
            const send = data => frame.contentWindow.postMessage(data, "*");
            window.patchCanvas = (css, html, js, clearDraft, scriptChanged) =>
                send({css, html, js, clearDraft, scriptChanged});
            window.overlayCanvas = next => {
                if (next.draft.length || state?.draft.length || next.preview_css !== state?.preview_css) {
                    send({draft: next.draft, previewCss: next.preview_css ?? null});
                }
                state = next;
            };
            window.pickCanvas = (request, x, y) => send({request, x, y});
            window.highlightSelector = (highlight, selectors) => send({highlight, selectors});
            addEventListener("message", event => {
                if (event.source !== frame.contentWindow) return;
                if (event.data === "canvas-ready") ipc.postMessage(token);
                const highlight = event.data?.highlight;
                if (highlight && Number.isSafeInteger(highlight.request) && Array.isArray(highlight.rects)) {
                    ipc.postMessage(JSON.stringify({token, highlight: highlight.request, rects: highlight.rects.slice(0, 256)}));
                }
                const hit = event.data?.hit;
                if (hit && Number.isSafeInteger(hit.request) && Array.isArray(hit.ids)) {
                    ipc.postMessage(JSON.stringify({token, request: hit.request, ids: hit.ids.slice(0, 24)}));
                }
            });
            window.placeCanvas(...placement);
            frame.src = url;
        };
        return;
    }
    if (parent !== top) return;

    const reply = parent.postMessage.bind(parent);
    addEventListener("load", () => reply("canvas-ready", editor), {once: true});
    const stylesheetLink = 'link[rel~="stylesheet"][href]';
    let canvasStyle;
    let canvasStylesheet;
    let draftStyle;
    let previewStyle;
    let draft = [];
    let renderDraft = 0;

    function patch_preview_css(css) {
        if (!css) {
            if (previewStyle) previewStyle.textContent = "";
            return;
        }
        if (!previewStyle) {
            previewStyle = document.createElement("style");
            previewStyle.id = "desegnos-preview-style";
            document.head.append(previewStyle);
        }
        previewStyle.textContent = css;
    }

    function patch_css(css) {
        if (!canvasStyle) {
            const companion = new URL(location.href);
            companion.pathname = companion.pathname.replace(/\.html$/, ".css");
            const link = [...document.head.querySelectorAll(stylesheetLink)]
                .find(node => node.href === companion.href);
            canvasStyle = document.createElement("style");
            canvasStyle.id = "desegnos-canvas-style";
            if (link) {
                canvasStylesheet = link.href;
                link.replaceWith(canvasStyle);
            } else {
                document.head.insertBefore(canvasStyle, overlayStyle());
            }
        }
        canvasStyle.textContent = css;
    }

    function overlayStyle() {
        return [...document.head.children].find(node => node === draftStyle || node === previewStyle) ?? null;
    }

    function patch_head_styles(next) {
        const head = document.head;
        const links = new Map([...head.querySelectorAll(stylesheetLink)].map(node => [node.href, node]));
        if (canvasStylesheet) links.set(canvasStylesheet, canvasStyle);
        const resolveLink = node => {
            if (node === canvasStyle && canvasStylesheet) return node;
            if (!node.matches(stylesheetLink)) return null;
            try { return links.get(new URL(node.getAttribute("href"), document.URL).href); } catch { return null; }
        };
        // Reconcile author styles in groups before each existing stylesheet. This preserves
        // the authored cascade and leaves scripts, stylesheet links and editor overlays alone.
        const collect = source => {
            const groups = new Map();
            let anchor = null;
            for (const node of [...source.children].reverse()) {
                const link = resolveLink(node);
                if (link) anchor = link;
                else if (node.localName === "style" && node !== draftStyle && node !== canvasStyle
                    && node !== previewStyle && node.id !== "desegnos-canvas-style" && node.id !== "desegnos-preview-style") {
                    if (!groups.has(anchor)) groups.set(anchor, []);
                    groups.get(anchor).push(node);
                }
            }
            return groups;
        };
        const current = collect(head), incoming = collect(next);
        for (const anchor of new Set([...current.keys(), ...incoming.keys()])) {
            const before = current.get(anchor) ?? [], after = incoming.get(anchor) ?? [];
            let at = anchor ?? (!canvasStylesheet && canvasStyle || overlayStyle());
            for (let i = 0; i < Math.max(before.length, after.length); i++) {
                const old = before[i], style = after[i];
                if (!style) old.remove();
                else if (!old) {
                    head.insertBefore(style, at);
                    at = style;
                } else if (old.isEqualNode(style)) at = old;
                else {
                    old.replaceWith(style);
                    at = style;
                }
            }
        }
    }

    // A flow edit changes sibling order in the generated markup. Reuse those elements so
    // script listeners and already running animations survive the authoritative update.
    function reorder_html(current, incoming) {
        const plans = [];
        const id = node => node.nodeType === Node.ELEMENT_NODE
            && (node.getAttribute("data-d") || node.getAttribute("data-desegnos-id"));
        function compare(before, after) {
            if (before.isEqualNode(after)) return true;
            if (before.nodeType !== Node.ELEMENT_NODE || !before.cloneNode(false).isEqualNode(after.cloneNode(false))
                || before.childNodes.length !== after.childNodes.length) return false;
            const children = [...before.childNodes];
            const byId = new Map(children.filter(id).map(node => [id(node), node]));
            const positional = children.filter(node => !id(node));
            const order = [];
            for (const node of after.childNodes) {
                const previous = id(node) ? byId.get(id(node)) : positional.shift();
                if (!previous || !compare(previous, node)) return false;
                order.push(previous);
            }
            if (order.some((node, index) => node !== children[index])) plans.push([before, order]);
            return true;
        }
        if (!compare(current, incoming)) return false;
        for (const [element, order] of plans) {
            let next = element.firstChild;
            for (const node of order) {
                if (node === next) next = next.nextSibling;
                else if (element.moveBefore) element.moveBefore(node, next);
                else element.insertBefore(node, next);
            }
        }
        return true;
    }

    function patch_html(html) {
        const next = new DOMParser().parseFromString(html, "text/html");
        document.title = next.title;
        patch_head_styles(next.head);
        if (reorder_html(document.body, next.body)) return true;
        document.body.replaceChildren(...next.body.childNodes);
        for (const oldScript of document.body.querySelectorAll("script:not([src])")) {
            const script = document.createElement("script");
            script.textContent = oldScript.textContent;
            oldScript.replaceWith(script);
        }
        return false;
    }

    function drawDraft() {
        renderDraft = 0;
        if (!draftStyle && draft.length) {
            draftStyle = document.createElement("style");
            document.head.append(draftStyle);
        }
        if (!draftStyle) return;
        draftStyle.textContent = draft.map(({id, dx, dy, width, height, order, matrix}) => {
            const selector = `[data-d="${id}"],[data-desegnos-id="${id}"]`;
            if (matrix) return `${selector}{transform:matrix(${matrix.join(",")})!important;transform-origin:center!important;}`;
            if (order !== null) return `${selector}{order:${order}!important;}`;
            return `${selector}{translate:${dx}px ${dy}px!important;`
                + (width === null ? "" : `width:${width}px!important;height:${height}px!important;`)
                + "}";
        }).join("\n");
    }

    addEventListener("message", event => {
        if (event.source !== parent || event.origin !== editor) return;
        const data = event.data;
        if (Number.isSafeInteger(data.highlight) && Array.isArray(data.selectors)) {
            const nodes = new Set();
            for (const selector of data.selectors) {
                // An unsaved selector can be incomplete. Others should still resolve.
                try { for (const node of document.querySelectorAll(selector)) nodes.add(node); } catch {}
            }
            let rects = [];
            let count = 0;
            nodesLoop: for (const node of nodes) {
                if (getComputedStyle(node).visibility !== "visible") continue;
                for (const rect of node.getClientRects()) {
                    const x = Math.max(rect.x, 0), y = Math.max(rect.y, 0);
                    const w = Math.min(rect.right, innerWidth) - x;
                    const h = Math.min(rect.bottom, innerHeight) - y;
                    if (!(w > 0 && h > 0)) continue;
                    if (count++ === 8192) break nodesLoop;
                    rects.push([x, y, w, h]);
                    if (rects.length === 256) {
                        reply({highlight: {request: data.highlight, rects}}, editor);
                        rects = [];
                    }
                }
            }
            if (rects.length) reply({highlight: {request: data.highlight, rects}}, editor);
            return;
        }
        if (Object.hasOwn(data, "request")) {
            const ids = new Set();
            for (const element of document.elementsFromPoint(data.x, data.y)) {
                const node = element.closest("[data-d],[data-desegnos-id]");
                if (node) ids.add(node.getAttribute("data-d") || node.getAttribute("data-desegnos-id"));
            }
            reply({hit: {request: data.request, ids: [...ids].slice(0, 24)}}, editor);
            return;
        }
        if (Array.isArray(data.draft)) {
            draft = data.draft;
            if (!renderDraft) renderDraft = requestAnimationFrame(drawDraft);
            if (Object.hasOwn(data, "previewCss")) patch_preview_css(data.previewCss);
            return;
        }
        const {css, html, js, clearDraft, scriptChanged} = data;
        if (css !== null) patch_css(css);
        const keptNodes = html === null || patch_html(html);
        if (clearDraft) {
            draft = [];
            if (renderDraft) cancelAnimationFrame(renderDraft);
            drawDraft();
        }
        if (js && (scriptChanged || !keptNodes)) {
            const behaviour = document.createElement("script");
            behaviour.textContent = js;
            document.body.append(behaviour);
            behaviour.remove();
        }
    });

    addEventListener("click", event => {
        if (event.target.closest?.("a[href]")) event.preventDefault();
    }, true);
    addEventListener("submit", event => event.preventDefault(), true);
})();
