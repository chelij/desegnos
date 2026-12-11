(() => {
    const editor = "desegnos-canvas://editor";
    if (window === top) {
        window.startCanvasHost = (token, url, placement) => {
            const frame = document.querySelector("iframe");
            const overlay = document.querySelector("canvas");
            const ctx = overlay.getContext("2d");
            let view = placement;
            let state;
            let scheduled = false;

            function repaint() {
                if (scheduled) return;
                scheduled = true;
                requestAnimationFrame(() => {
                    scheduled = false;
                    if (!state) return;
                    const w = overlay.clientWidth, h = overlay.clientHeight;
                    const dpr = devicePixelRatio;
                    if (overlay.width !== Math.round(w * dpr) || overlay.height !== Math.round(h * dpr)) {
                        overlay.width = Math.round(w * dpr);
                        overlay.height = Math.round(h * dpr);
                    }
                    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
                    ctx.clearRect(0, 0, w, h);
                    if (state.grid) {
                        const g = state.grid;
                        const sx = g.step_x, sy = g.step_y;
                        const startX = g.origin_x + Math.floor((0 - g.origin_x) / sx) * sx;
                        const startY = g.origin_y + Math.floor((0 - g.origin_y) / sy) * sy;
                        ctx.fillStyle = g.color;
                        ctx.strokeStyle = g.color;
                        if (g.kind === "lines") {
                            ctx.beginPath();
                            for (let gx = startX; gx <= w; gx += sx) {
                                const px = Math.round(gx) + .5;
                                ctx.moveTo(px, 0); ctx.lineTo(px, h);
                            }
                            for (let gy = startY; gy <= h; gy += sy) {
                                const py = Math.round(gy) + .5;
                                ctx.moveTo(0, py); ctx.lineTo(w, py);
                            }
                            ctx.stroke();
                        } else if (g.kind === "crosses") {
                            ctx.beginPath();
                            for (let gx = startX; gx <= w; gx += sx) {
                                const px = Math.round(gx) + .5;
                                for (let gy = startY; gy <= h; gy += sy) {
                                    const py = Math.round(gy) + .5;
                                    ctx.moveTo(px - 2.5, py); ctx.lineTo(px + 2.5, py);
                                    ctx.moveTo(px, py - 2.5); ctx.lineTo(px, py + 2.5);
                                }
                            }
                            ctx.stroke();
                        } else {
                            for (let gx = startX; gx <= w; gx += sx) {
                                const px = Math.round(gx);
                                for (let gy = startY; gy <= h; gy += sy) {
                                    ctx.fillRect(px, Math.round(gy), 1.5, 1.5);
                                }
                            }
                        }
                    }
                    const stroke = (r, color, inset = 0) => {
                        if (!r) return;
                        ctx.strokeStyle = color;
                        ctx.strokeRect(r.x + inset + .5, r.y + inset + .5,
                            Math.max(0, r.width - 2 * inset - 1), Math.max(0, r.height - 2 * inset - 1));
                    };
                    stroke(state.drop_target, "#0d99ff", 1);
                    stroke(state.hover, "#0d99ff8c");
                    stroke(state.selection, "#0d99ff");
                    if (state.selection) {
                        const {x, y, width, height} = state.selection;
                        for (const [hx, hy] of [[0,0],[.5,0],[1,0],[1,.5],[1,1],[.5,1],[0,1],[0,.5]]) {
                            const left = Math.round(x + hx * width) - 4, top = Math.round(y + hy * height) - 4;
                            ctx.fillStyle = "#fff";
                            ctx.fillRect(left, top, 8, 8);
                            ctx.strokeStyle = "#0d99ff";
                            ctx.strokeRect(left + .5, top + .5, 7, 7);
                        }
                    }
                    if (state.artwork) {
                        const [first, ...corners] = state.artwork;
                        ctx.strokeStyle = "#0d99ff";
                        ctx.beginPath();
                        ctx.moveTo(...first);
                        for (const point of corners) ctx.lineTo(...point);
                        ctx.closePath();
                        ctx.stroke();
                    }
                    if (state.marquee) {
                        const r = state.marquee;
                        ctx.fillStyle = "#0d99ff18";
                        ctx.fillRect(r.x, r.y, r.width, r.height);
                        stroke(r, "#0d99ff");
                    }
                    const line = (axis, at, color) => {
                        ctx.fillStyle = color;
                        if (axis === 0) ctx.fillRect(Math.round(at), 0, 1, h);
                        else ctx.fillRect(0, Math.round(at), w, 1);
                    };
                    for (const [axis, at] of state.guides) line(axis, at, "#0d99ff");
                    state.snap.forEach((at, axis) => { if (at !== null) line(axis, at, "#f04a88"); });
                    if (state.scrim) {
                        ctx.fillStyle = `rgba(0,0,0,${state.scrim / 255})`;
                        ctx.fillRect(0, 0, w, h);
                    }

                    const ruler = state.ruler;
                    if (ruler === 0) return;
                    ctx.fillStyle = state.ruler_background;
                    ctx.fillRect(0, 0, w, ruler);
                    ctx.fillRect(0, 0, ruler, h);
                    ctx.fillStyle = state.ruler_ink;
                    ctx.font = "10px sans-serif";
                    const zoom = view[4];
                    const unit = 10 ** Math.floor(Math.log10(64 / zoom));
                    const step = [1, 2, 5, 10].map(n => n * unit).find(n => n * zoom >= 52);
                    for (const axis of [0, 1]) {
                        const origin = view[axis], limit = axis === 0 ? w : h;
                        const first = Math.ceil((ruler - origin) / (step * zoom));
                        for (let index = first; origin + index * step * zoom < limit; index++) {
                            const at = Math.round(origin + index * step * zoom);
                            if (axis === 0) {
                                ctx.fillRect(at, ruler - 5, 1, 5);
                                ctx.fillText(String(index * step), at + 3, 11);
                            } else {
                                ctx.fillRect(ruler - 5, at, 5, 1);
                                ctx.save();
                                ctx.translate(11, at + 3);
                                ctx.rotate(Math.PI / 2);
                                ctx.fillText(String(index * step), 0, 0);
                                ctx.restore();
                            }
                        }
                    }
                });
            }

            window.placeCanvas = (x, y, width, height, zoom) => {
                view = [x, y, width, height, zoom];
                Object.assign(frame.style, {
                    width: width + "px", height: height + "px",
                    transform: `translate(${x}px, ${y}px) scale(${zoom})`
                });
                repaint();
            };
            const send = data => frame.contentWindow.postMessage(data, "*");
            window.patchCanvas = (css, html, js, clearDraft, scriptChanged) =>
                send({css, html, js, clearDraft, scriptChanged});
            window.overlayCanvas = next => {
                if (next.draft.length || state?.draft.length || next.preview_css !== state?.preview_css) {
                    send({draft: next.draft, previewCss: next.preview_css ?? null});
                }
                state = next;
                repaint();
            };
            window.pickCanvas = (request, x, y) => send({
                request, x: (x - view[0]) / view[4], y: (y - view[1]) / view[4]
            });
            addEventListener("message", event => {
                if (event.source !== frame.contentWindow) return;
                if (event.data === "canvas-ready") ipc.postMessage(token);
                const hit = event.data?.hit;
                if (hit && Number.isSafeInteger(hit.request) && Array.isArray(hit.ids)) {
                    ipc.postMessage(JSON.stringify({token, request: hit.request, ids: hit.ids.slice(0, 24)}));
                }
            });
            addEventListener("resize", repaint);
            if (typeof ResizeObserver === "function") {
                new ResizeObserver(repaint).observe(overlay);
            }
            window.placeCanvas(...placement);
            frame.src = url;
        };
        return;
    }
    if (parent !== top) return;

    const reply = parent.postMessage.bind(parent);
    addEventListener("load", () => reply("canvas-ready", editor), {once: true});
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
        let style = document.getElementById("desegnos-canvas-style");
        if (!style) {
            style = document.createElement("style");
            style.id = "desegnos-canvas-style";
            document.head.append(style);
            document.querySelector('link[rel="stylesheet"]')?.remove();
        }
        style.textContent = css;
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
