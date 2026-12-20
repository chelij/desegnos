(() => {
    const editor = "desegnos-canvas://editor";
    const tintDefs = body => body.querySelector(":scope > svg[data-desegnos-tint-defs]");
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
            window.patchCanvas = (css, html, previousHtml, clearDraft, reload, background, rev) => {
                if (background != null) {
                    document.documentElement.style.background = background;
                    document.body.style.background = background;
                    frame.style.background = background;
                }
                let patchBody = false;
                let textPatches = null;
                if (!reload && html !== null) {
                    const parser = new DOMParser();
                    const before = parser.parseFromString(previousHtml, "text/html");
                    const after = parser.parseFromString(html, "text/html");
                    // Tint resources are generated, not a structural author edit.
                    tintDefs(before.body)?.remove();
                    tintDefs(after.body)?.remove();
                    patchBody = !before.body.isEqualNode(after.body);
                    if (patchBody) {
                        textPatches = diff_text_patches(before.body, after.body);
                    }
                    reload = needs_reload(before, after, patchBody && !textPatches);
                }
                if (clearDraft && state) state = {...state, draft: []};
                if (reload) {
                    // New scripts must run in a fresh realm. Navigate only to the
                    // original mounted URL, with the same sandbox and policy.
                    ipc.postMessage(token + ":reload");
                    frame.src = url;
                } else {
                    send({css, html, patchBody: patchBody && !textPatches, textPatches, clearDraft, rev});
                }
            };
            window.overlayCanvas = next => {
                if (next.draft.length || state?.draft.length || next.preview_css !== state?.preview_css) {
                    send({draft: next.draft, previewCss: next.preview_css ?? null});
                }
                state = next;
            };
            window.pickCanvas = (request, x, y, selected) => send({request, x, y, selected});
            window.highlightSelector = (highlight, selectors) => send({highlight, selectors});
            window.inspectStyle = (inspect, ids) => send({inspect, ids});
            window.startInlineEdit = id => { frame.focus(); send({inlineEdit: "start", id}); };
            window.commitInlineEdit = () => send({inlineEdit: "commit"});
            window.copyInlineSelection = cut => send({inlineClipboard: cut ? "cut" : "copy"});
            window.pasteInlineText = text => send({inlineClipboard: "paste", text});
            let paused = false;
            window.pauseCanvas = next => {
                paused = !!next;
                send({paused});
            };
            addEventListener("message", event => {
                if (event.source !== frame.contentWindow) return;
                if (event.data === "canvas-ready") {
                    if (state) send({draft: state.draft, previewCss: state.preview_css ?? null});
                    if (paused) send({paused: true});
                    ipc.postMessage(token);
                }
                const highlight = event.data?.highlight;
                if (highlight && Number.isSafeInteger(highlight.request) && Array.isArray(highlight.rects)) {
                    ipc.postMessage(JSON.stringify({token, highlight: highlight.request, rects: highlight.rects.slice(0, 256)}));
                }
                const inspected = event.data?.inspected;
                if (inspected && Number.isSafeInteger(inspected.request) && Array.isArray(inspected.styles)) {
                    ipc.postMessage(JSON.stringify({token, inspect: inspected.request, styles: inspected.styles.slice(0, 32)}));
                }
                const hit = event.data?.hit;
                if (hit && Number.isSafeInteger(hit.request) && Array.isArray(hit.ids)) {
                    const payload = {token, request: hit.request, ids: hit.ids.slice(0, 24)};
                    if (hit.passive === true) payload.passive = true;
                    if (hit.bounds && typeof hit.bounds === "object" && !Array.isArray(hit.bounds)) {
                        payload.bounds = hit.bounds;
                    }
                    ipc.postMessage(JSON.stringify(payload));
                }
                const bounds = event.data?.bounds;
                if (bounds && typeof bounds === "object" && !Array.isArray(bounds)) {
                    const payload = {token, bounds};
                    if (event.data.sizes && typeof event.data.sizes === "object" && !Array.isArray(event.data.sizes)) {
                        payload.sizes = event.data.sizes;
                    }
                    if (Array.isArray(event.data.hidden)) {
                        payload.hidden = event.data.hidden;
                    }
                    if (Number.isSafeInteger(event.data.rev)) payload.rev = event.data.rev;
                    ipc.postMessage(JSON.stringify(payload));
                }
                const inlineText = event.data?.inlineText;
                if (inlineText && typeof inlineText.id === "string" && typeof inlineText.text === "string") {
                    ipc.postMessage(JSON.stringify({token, inlineText}));
                }
                const inlineCopy = event.data?.inlineCopy;
                if (inlineCopy && typeof inlineCopy.text === "string") {
                    ipc.postMessage(JSON.stringify({token, inlineCopy}));
                }
            });
            window.placeCanvas(...placement);
            frame.src = url;
        };

        const textOnlyChild = node => node.nodeType === Node.TEXT_NODE
            || (node.nodeType === Node.ELEMENT_NODE
                && node.tagName === "BR"
                && node.attributes.length === 0
                && node.childNodes.length === 0);
        const runtimeTag = /^(SCRIPT|STYLE|IFRAME|OBJECT|EMBED|TEMPLATE)$/;
        const serializeTextChildren = el => [...el.childNodes].map(node =>
            node.nodeType === Node.TEXT_NODE ? {type: "text", value: node.nodeValue} : {type: "br"});
        function diff_text_patches(beforeRoot, afterRoot) {
            const patches = [];
            function walk(before, after, path) {
                if (before.isEqualNode(after)) return true;
                if (before.nodeType !== Node.ELEMENT_NODE || after.nodeType !== Node.ELEMENT_NODE) return false;
                if (runtimeTag.test(before.tagName) || !before.cloneNode(false).isEqualNode(after.cloneNode(false))) {
                    return false;
                }
                const beforeKids = [...before.childNodes];
                const afterKids = [...after.childNodes];
                if (beforeKids.every(textOnlyChild) && afterKids.every(textOnlyChild)) {
                    const id = after.getAttribute("data-d") || after.getAttribute("data-desegnos-id") || null;
                    patches.push({id, path, children: serializeTextChildren(after)});
                    return true;
                }
                if (beforeKids.length !== afterKids.length) return false;
                let elemIndex = 0;
                for (let i = 0; i < beforeKids.length; i++) {
                    const b = beforeKids[i], a = afterKids[i];
                    if (b.nodeType === Node.ELEMENT_NODE && a.nodeType === Node.ELEMENT_NODE) {
                        if (!walk(b, a, [...path, elemIndex])) return false;
                        elemIndex++;
                    } else if (b.nodeType === Node.TEXT_NODE && a.nodeType === Node.TEXT_NODE) {
                        if (b.nodeValue !== a.nodeValue) {
                            const id = after.getAttribute("data-d") || after.getAttribute("data-desegnos-id") || null;
                            patches.push({id, path, childIndex: i, value: a.nodeValue});
                        }
                    } else if (!b.isEqualNode(a)) {
                        return false;
                    }
                }
                return true;
            }
            return walk(beforeRoot, afterRoot, []) ? patches : null;
        }

        function needs_reload(before, after, patchBody) {
            if (!(before.doctype?.isEqualNode(after.doctype) ?? !after.doctype)) return true;
            for (const part of ["documentElement", "head", "body"]) {
                if (!before[part].cloneNode(false).isEqualNode(after[part].cloneNode(false))) return true;
            }
            const structural = doc => [...doc.head.children].filter(node => !node.matches("style,title"));
            const previousHead = structural(before), nextHead = structural(after);
            if (previousHead.length !== nextHead.length
                || previousHead.some((node, i) => !node.isEqualNode(nextHead[i]))) return true;
            // Replacing a scripted body loses its listeners and runtime state.
            // Let that page initialize once from its updated HTML instead.
            const runtime = "script,iframe,object,embed";
            return patchBody && (before.querySelector(runtime) !== null || after.querySelector(runtime) !== null);
        }
        return;
    }
    if (parent !== top) return;

    // Keep editor canvas artboards free of inner scrollbars so overflow never
    // steals 15px from 100cqw and shrinks --desegnos-unit across the page.
    // Also suppress browser text selection outside active inline text editing
    // so rapid layer clicks and drags never leave a text highlight.
    const hideCanvasScrollbar = () => {
        if (document.querySelector("style[data-desegnos-canvas-scrollbar]")) return;
        const s = document.createElement("style");
        s.setAttribute("data-desegnos-canvas-scrollbar", "");
        s.textContent = "html,body{scrollbar-width:none!important}html::-webkit-scrollbar,body::-webkit-scrollbar{display:none!important;width:0!important;height:0!important}"
            + "html,body,body *,body *::before,body *::after{user-select:none!important;-webkit-user-select:none!important}"
            + "html:not([data-desegnos-inline-editing]) ::selection{background:transparent!important}"
            + "[data-desegnos-inline-editing],[data-desegnos-inline-editing] *{user-select:text!important;-webkit-user-select:text!important}";
        (document.head || document.documentElement)?.append(s);
    };
    if (document.head) hideCanvasScrollbar();
    else addEventListener("DOMContentLoaded", hideCanvasScrollbar, {once: true});

    const nativeSetTimeout = window.setTimeout.bind(window);
    const nativeClearTimeout = window.clearTimeout.bind(window);
    const nativeSetInterval = window.setInterval.bind(window);
    const nativeClearInterval = window.clearInterval.bind(window);
    const nativeRaf = window.requestAnimationFrame.bind(window);
    const nativeCancelRaf = window.cancelAnimationFrame.bind(window);

    let canvasPaused = false;
    let pauseStyle = null;
    const pausedAnimations = new Set();
    const pausedMedia = new Set();
    let nextTimerId = 1;
    const activeTimeouts = new Map();
    const activeIntervals = new Map();
    let nextRafId = 1;
    const pendingRafs = new Map();
    const pausedRafs = new Map();

    function invokeTimer(fn, args) {
        if (typeof fn === "function") fn(...args);
        else if (typeof fn === "string") (0, eval)(fn);
    }
    window.setTimeout = (fn, delay = 0, ...args) => {
        const id = nextTimerId++;
        const ms = Math.max(0, Number(delay) || 0);
        const entry = {fn, args, remaining: ms, started: performance.now(), nativeId: 0};
        activeTimeouts.set(id, entry);
        if (!canvasPaused) {
            entry.nativeId = nativeSetTimeout(() => {
                activeTimeouts.delete(id);
                invokeTimer(fn, args);
            }, ms);
        }
        return id;
    };
    function clearTrackedTimer(id) {
        const key = Number(id);
        if (!Number.isInteger(key)) return false;
        const timeout = activeTimeouts.get(key);
        if (timeout) {
            if (timeout.nativeId) nativeClearTimeout(timeout.nativeId);
            activeTimeouts.delete(key);
            return true;
        }
        const interval = activeIntervals.get(key);
        if (interval) {
            if (interval.nativeId) nativeClearInterval(interval.nativeId);
            activeIntervals.delete(key);
            return true;
        }
        return false;
    }
    window.clearTimeout = id => {
        if (!clearTrackedTimer(id)) nativeClearTimeout(id);
    };
    window.setInterval = (fn, delay = 0, ...args) => {
        const id = nextTimerId++;
        const ms = Math.max(0, Number(delay) || 0);
        const entry = {fn, args, delay: ms, nativeId: 0};
        activeIntervals.set(id, entry);
        if (!canvasPaused) {
            entry.nativeId = nativeSetInterval(() => {
                if (!canvasPaused) invokeTimer(fn, args);
            }, ms);
        }
        return id;
    };
    window.clearInterval = id => {
        if (!clearTrackedTimer(id)) nativeClearInterval(id);
    };
    window.requestAnimationFrame = cb => {
        const id = nextRafId++;
        if (canvasPaused) {
            pausedRafs.set(id, cb);
        } else {
            const nativeId = nativeRaf(ts => {
                pendingRafs.delete(id);
                if (canvasPaused) {
                    pausedRafs.set(id, cb);
                } else {
                    cb(ts);
                }
            });
            pendingRafs.set(id, {cb, nativeId});
        }
        return id;
    };
    window.cancelAnimationFrame = id => {
        if (pausedRafs.delete(id)) return;
        const entry = pendingRafs.get(id);
        if (entry) {
            nativeCancelRaf(entry.nativeId);
            pendingRafs.delete(id);
        } else {
            nativeCancelRaf(id);
        }
    };

    function setCanvasPaused(next) {
        const want = !!next;
        if (want === canvasPaused) return;
        canvasPaused = want;
        if (canvasPaused) {
            const now = performance.now();
            for (const entry of activeTimeouts.values()) {
                if (entry.nativeId) {
                    nativeClearTimeout(entry.nativeId);
                    entry.nativeId = 0;
                    entry.remaining = Math.max(0, entry.remaining - (now - entry.started));
                }
            }
            for (const entry of activeIntervals.values()) {
                if (entry.nativeId) {
                    nativeClearInterval(entry.nativeId);
                    entry.nativeId = 0;
                }
            }
            for (const [id, entry] of pendingRafs) {
                nativeCancelRaf(entry.nativeId);
                pausedRafs.set(id, entry.cb);
            }
            pendingRafs.clear();
            if (document.getAnimations) {
                for (const anim of document.getAnimations()) {
                    if (anim.playState === "running") {
                        try {
                            anim.pause();
                            pausedAnimations.add(anim);
                        } catch {}
                    }
                }
            }
            if (!pauseStyle) {
                pauseStyle = document.createElement("style");
                pauseStyle.id = "desegnos-canvas-pause";
                pauseStyle.setAttribute("data-desegnos-canvas-scrollbar", "");
                pauseStyle.textContent = "*,*::before,*::after{animation-play-state:paused!important}";
                (document.head || document.documentElement)?.append(pauseStyle);
            }
            for (const media of document.querySelectorAll("video,audio")) {
                if (!media.paused && !media.ended) {
                    try {
                        media.pause();
                        pausedMedia.add(media);
                    } catch {}
                }
            }
            postLiveRects(true);
        } else {
            if (pauseStyle) {
                pauseStyle.remove();
                pauseStyle = null;
            }
            for (const anim of pausedAnimations) {
                try { anim.play(); } catch {}
            }
            pausedAnimations.clear();
            for (const media of pausedMedia) {
                try { media.play()?.catch?.(() => {}); } catch {}
            }
            pausedMedia.clear();
            const now = performance.now();
            for (const [id, entry] of activeTimeouts) {
                entry.started = now;
                entry.nativeId = nativeSetTimeout(() => {
                    activeTimeouts.delete(id);
                    invokeTimer(entry.fn, entry.args);
                }, entry.remaining);
            }
            for (const entry of activeIntervals.values()) {
                entry.nativeId = nativeSetInterval(() => {
                    if (!canvasPaused) invokeTimer(entry.fn, entry.args);
                }, entry.delay);
            }
            const queued = [...pausedRafs.entries()];
            pausedRafs.clear();
            for (const [id, cb] of queued) {
                const nativeId = nativeRaf(ts => {
                    pendingRafs.delete(id);
                    if (canvasPaused) {
                        pausedRafs.set(id, cb);
                    } else {
                        cb(ts);
                    }
                });
                pendingRafs.set(id, {cb, nativeId});
            }
            postLiveRects(true);
        }
    }

    const reply = parent.postMessage.bind(parent);
    let boundsTimer = 0;
    let inspectingDefault = false;
    let lastBoundsJson = "";
    let boundsObserver;
    let resizeObserver;
    let currentRev = null;
    const geometryAnimProps = new Set([
        "transform", "translate", "scale", "rotate",
        "left", "top", "right", "bottom", "inset",
        "width", "height",
        "margin", "marginLeft", "marginRight", "marginTop", "marginBottom",
        "offset", "offsetDistance",
    ]);
    function hasRunningGeometryAnimation(el) {
        if (!el.getAnimations) return false;
        for (const anim of el.getAnimations()) {
            if (anim.playState !== "running") continue;
            const keyframes = anim.effect?.getKeyframes?.();
            if (!keyframes || !keyframes.length) return true;
            for (const frame of keyframes) {
                for (const key of Object.keys(frame)) {
                    if (geometryAnimProps.has(key)) return true;
                }
            }
        }
        return false;
    }
    let defaultMirrorStyle = null;
    const inertSkipTag = /^(SCRIPT|IFRAME|OBJECT|EMBED|VIDEO|AUDIO)$/;
    function cloneElementInert(el) {
        const copy = el.cloneNode(false);
        if (inertSkipTag.test(el.tagName)) {
            copy.removeAttribute("src");
            copy.removeAttribute("srcdoc");
            copy.removeAttribute("data");
            copy.removeAttribute("poster");
            copy.removeAttribute("autoplay");
            if (el.tagName === "SCRIPT") {
                copy.setAttribute("type", "application/desegnos-inert");
            }
        }
        return copy;
    }
    function cloneSubtreeInert(node) {
        if (node.nodeType === Node.TEXT_NODE) return node.cloneNode(false);
        if (node.nodeType !== Node.ELEMENT_NODE) return null;
        const copy = cloneElementInert(node);
        if (inertSkipTag.test(node.tagName)) return copy;
        for (const child of node.childNodes) {
            const cloned = cloneSubtreeInert(child);
            if (cloned) copy.appendChild(cloned);
        }
        return copy;
    }
    // Mounts a hidden off-screen mirror of the ancestor chain from <body> down to
    // `target` so structural pseudo-classes (:first-child, :last-child, :nth-child,
    // :only-child, + / ~) and layout geometry match the live DOM while :hover,
    // :active, :focus, animations, and transitions are inactive.
    function withDefaultMirror(target, fn) {
        if (!document.body || !document.documentElement || !document.body.contains(target)) {
            return null;
        }
        const chain = [];
        let cur = target;
        while (cur && cur !== document.body) {
            chain.push(cur);
            cur = cur.parentElement;
        }
        if (cur !== document.body) return null;
        chain.reverse();
        const bodyRect = document.body.getBoundingClientRect();
        const bodyClone = document.body.cloneNode(false);
        bodyClone.setAttribute("data-desegnos-default-mirror", "");
        bodyClone.style.setProperty("position", "fixed", "important");
        bodyClone.style.setProperty("left", "0", "important");
        bodyClone.style.setProperty("top", "0", "important");
        bodyClone.style.setProperty("margin", "0", "important");
        bodyClone.style.setProperty("width", `${bodyRect.width}px`, "important");
        bodyClone.style.setProperty("height", `${bodyRect.height}px`, "important");
        bodyClone.style.setProperty("box-sizing", "border-box", "important");
        bodyClone.style.setProperty("transform", "translate(-99999px, -99999px)", "important");
        bodyClone.style.setProperty("visibility", "hidden", "important");
        bodyClone.style.setProperty("pointer-events", "none", "important");
        let parentLive = document.body;
        let parentClone = bodyClone;
        let targetClone = null;
        for (let depth = 0; depth < chain.length; depth++) {
            const nextLive = chain[depth];
            const isTarget = depth === chain.length - 1;
            let nextClone = null;
            for (const child of parentLive.children) {
                if (child === nextLive) {
                    nextClone = isTarget ? cloneSubtreeInert(child) : cloneElementInert(child);
                    if (nextClone) parentClone.appendChild(nextClone);
                } else {
                    const sibClone = cloneElementInert(child);
                    const sibRect = child.getBoundingClientRect();
                    if (sibRect.width > 0 || sibRect.height > 0) {
                        sibClone.style.setProperty("box-sizing", "border-box", "important");
                        sibClone.style.setProperty("width", `${sibRect.width}px`, "important");
                        sibClone.style.setProperty("height", `${sibRect.height}px`, "important");
                    }
                    parentClone.appendChild(sibClone);
                }
            }
            if (!nextClone) return null;
            if (isTarget) targetClone = nextClone;
            parentLive = nextLive;
            parentClone = nextClone;
        }
        if (!targetClone) return null;
        if (!defaultMirrorStyle) {
            defaultMirrorStyle = document.createElement("style");
            defaultMirrorStyle.setAttribute("data-desegnos-canvas-scrollbar", "");
            defaultMirrorStyle.textContent =
                "[data-desegnos-default-mirror],[data-desegnos-default-mirror] *,"
                + "[data-desegnos-default-mirror]::before,[data-desegnos-default-mirror]::after,"
                + "[data-desegnos-default-mirror] *::before,[data-desegnos-default-mirror] *::after"
                + "{animation:none!important;transition:none!important}";
            (document.head || document.documentElement).append(defaultMirrorStyle);
        }
        inspectingDefault = true;
        try {
            document.documentElement.appendChild(bodyClone);
            return fn(targetClone, bodyClone, bodyRect);
        } finally {
            bodyClone.remove();
            boundsObserver?.takeRecords();
            inspectingDefault = false;
        }
    }
    function isHoveredOrActive(el) {
        try {
            return el.matches(":hover, :active");
        } catch {
            return false;
        }
    }
    function measureDefaultRect(el) {
        if (!isHoveredOrActive(el)) return el.getBoundingClientRect();
        const mirrored = withDefaultMirror(el, (clone, bodyClone, bodyRect) => {
            const bodyCloneRect = bodyClone.getBoundingClientRect();
            const r = clone.getBoundingClientRect();
            return {
                x: r.x - bodyCloneRect.x + bodyRect.x,
                y: r.y - bodyCloneRect.y + bodyRect.y,
                width: r.width,
                height: r.height,
            };
        });
        return mirrored ?? el.getBoundingClientRect();
    }
    function measureUnrotatedSize(el, rect) {
        const ow = Number(el.offsetWidth);
        const oh = Number(el.offsetHeight);
        if (ow > 0 && oh > 0 && Number.isFinite(ow) && Number.isFinite(oh)) {
            const cs = getComputedStyle(el);
            if (cs.transform === "none") {
                return [
                    Math.round(rect.width * 100) / 100,
                    Math.round(rect.height * 100) / 100,
                ];
            }
            return [ow, oh];
        }
        return [
            Math.round(rect.width * 100) / 100,
            Math.round(rect.height * 100) / 100,
        ];
    }
    function collectLiveRects() {
        const bounds = {};
        const sizes = {};
        const hidden = [];
        let count = 0;
        for (const el of document.querySelectorAll(layerHook)) {
            const id = layerId(el);
            if (!id) continue;
            // Only skip elements that genuinely have no layout box (display: none /
            // content-visibility: hidden). Opacity-0 and visibility-hidden elements
            // (such as inactive screenshot panels) still have a real CSS layout box
            // and must report it so overlays never fall back to a stale saved rect.
            if (el.checkVisibility && !el.checkVisibility()) {
                hidden.push(id);
                continue;
            }
            if (hasRunningGeometryAnimation(el)) continue;
            const rect = measureDefaultRect(el);
            if (!(rect.width > 0 && rect.height > 0)
                || !Number.isFinite(rect.x) || !Number.isFinite(rect.y)
                || !Number.isFinite(rect.width) || !Number.isFinite(rect.height)) {
                hidden.push(id);
                continue;
            }
            bounds[id] = [
                Math.round(rect.x * 100) / 100,
                Math.round(rect.y * 100) / 100,
                Math.round(rect.width * 100) / 100,
                Math.round(rect.height * 100) / 100,
            ];
            sizes[id] = measureUnrotatedSize(el, rect);
            if (++count >= 2048) break;
        }
        return {bounds, sizes, hidden};
    }
    function postLiveRects(force = false) {
        if (boundsTimer) {
            nativeClearTimeout(boundsTimer);
            boundsTimer = 0;
        }
        if (draft.length) return;
        // Never report DOM rects before the iframe has a real layout viewport;
        // inside CEF's in-memory scheme, `load` can fire while `innerWidth === 0`,
        // which collapses `100cqw` / `--desegnos-unit` to 0px and poisons bounds.
        if (!(innerWidth > 0 && innerHeight > 0)) return;
        const {bounds, sizes, hidden} = collectLiveRects();
        const payload = hidden.length ? {bounds, sizes, hidden} : {bounds, sizes};
        const encoded = JSON.stringify(payload);
        if (!force && encoded === lastBoundsJson) return;
        lastBoundsJson = encoded;
        if (currentRev !== null) payload.rev = currentRev;
        reply(payload, editor);
    }
    function scheduleLiveRects() {
        if (inspectingDefault) return;
        if (!boundsTimer) boundsTimer = nativeSetTimeout(() => postLiveRects(false), 150);
    }
    let animListenersStarted = false;
    function startBoundsObserver() {
        if (!boundsObserver && document.documentElement) {
            boundsObserver = new MutationObserver(scheduleLiveRects);
            boundsObserver.observe(document.documentElement, {
                attributes: true,
                attributeFilter: ["style", "class"],
                childList: true,
                subtree: true,
            });
        }
        if (!resizeObserver && typeof ResizeObserver === "function" && document.documentElement) {
            resizeObserver = new ResizeObserver(() => postLiveRects(false));
            resizeObserver.observe(document.documentElement);
        }
        if (!animListenersStarted) {
            animListenersStarted = true;
            for (const type of ["animationend", "animationcancel", "transitionend", "transitioncancel"]) {
                document.addEventListener(type, scheduleLiveRects, true);
            }
            document.fonts?.ready?.then(() => postLiveRects(false));
        }
    }
    addEventListener("resize", () => postLiveRects(false));
    addEventListener("load", () => {
        startBoundsObserver();
        const finishReady = () => {
            // Wait for at least one rendered frame of the loaded document (with
            // fonts settled) before signaling readiness so opens and reloads
            // never expose a blank or fallback-font frame.
            nativeRaf(() => nativeRaf(() => {
                reply("canvas-ready", editor);
                postLiveRects(true);
            }));
        };
        if (document.fonts && document.fonts.status !== "loaded" && document.fonts.ready) {
            let settled = false;
            const done = () => {
                if (settled) return;
                settled = true;
                finishReady();
            };
            document.fonts.ready.then(done, done);
            nativeSetTimeout(done, 400);
        } else {
            finishReady();
        }
    }, {once: true});
    const stylesheetLink = 'link[rel~="stylesheet"][href]';
    let canvasStyle;
    let canvasStylesheet;
    let draftStyle;
    let previewStyle;
    let draft = [];
    let renderDraft = 0;
    const draftMovements = new Map();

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
        if (css.includes("-webkit-text-fill-color:transparent")) {
            window.getSelection?.()?.removeAllRanges();
        }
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
                    && node !== previewStyle && node.id !== "desegnos-canvas-style" && node.id !== "desegnos-preview-style"
                    && !node.hasAttribute("data-desegnos-canvas-scrollbar")) {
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

    function apply_text_patches(patches) {
        if (!Array.isArray(patches) || !patches.length) return false;
        const followPath = path => {
            let node = document.body;
            for (const index of path) {
                if (!node || !node.children) return null;
                const kids = node === document.body
                    ? [...node.children].filter(child => !child.matches("svg[data-desegnos-tint-defs]"))
                    : node.children;
                if (index >= kids.length) return null;
                node = kids[index];
            }
            return node;
        };
        const resolved = [];
        for (const patch of patches) {
            const el = (patch.id ? document.querySelector(layerSelector(patch.id)) : null)
                ?? followPath(patch.path);
            if (!el) return false;
            if (Number.isInteger(patch.childIndex)) {
                const target = el.childNodes[patch.childIndex];
                if (!target || target.nodeType !== Node.TEXT_NODE) return false;
            }
            resolved.push([el, patch]);
        }
        for (const [el, patch] of resolved) {
            if (inlineEdit && inlineEdit.el === el) continue;
            if (Number.isInteger(patch.childIndex)) {
                el.childNodes[patch.childIndex].nodeValue = patch.value;
            } else if (Array.isArray(patch.children)) {
                const nodes = patch.children.map(item =>
                    item.type === "br" ? document.createElement("br") : document.createTextNode(item.value));
                el.replaceChildren(...nodes);
            }
        }
        return true;
    }

    function patch_html(html, patchBody, textPatches) {
        const next = new DOMParser().parseFromString(html, "text/html");
        document.title = next.title;
        const schemeSelector = 'meta[name="color-scheme" i]';
        const scheme = document.head.querySelector(schemeSelector);
        const nextScheme = next.head.querySelector(schemeSelector);
        if (scheme && nextScheme && scheme.content !== nextScheme.content) {
            scheme.content = nextScheme.content;
        }
        patch_head_styles(next.head);
        const patchedInPlace = Array.isArray(textPatches) && apply_text_patches(textPatches);
        if ((patchBody || (Array.isArray(textPatches) && !patchedInPlace))
            && !reorder_html(document.body, next.body)) {
            document.body.replaceChildren(...next.body.childNodes);
        } else if (!patchBody) {
            const current = tintDefs(document.body);
            const updated = tintDefs(next.body);
            if (updated && !current) document.body.append(updated);
            else if (!updated) current?.remove();
            else if (!current.isEqualNode(updated)) current.replaceWith(updated);
        }
    }

    const layerHook = "[data-d],[data-desegnos-id]";
    const layerId = node => node.getAttribute("data-d") || node.getAttribute("data-desegnos-id");
    const layerSelector = id => `[data-d="${id}"],[data-desegnos-id="${id}"]`;

    function passiveLayerAt(node, x, y) {
        if (!node || ![...node.getClientRects()].some(rect =>
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        )) return false;
        // Read the editor layer's box, without making it receive browser
        // pointer events or changing any authored styles.
        return getComputedStyle(node).pointerEvents === "none"
            && node.checkVisibility({opacityProperty: true, visibilityProperty: true});
    }

    function pickLayers(x, y, selected) {
        const ids = new Set();
        let passive = false;
        // An explicitly selected decoration should be movable even over
        // another layer. Otherwise the browser's ordinary hits go first.
        if (selected && passiveLayerAt(document.querySelector(layerSelector(selected)), x, y)) {
            ids.add(selected);
            passive = true;
        }
        for (const element of document.elementsFromPoint(x, y)) {
            const node = element.closest(layerHook);
            if (node) ids.add(layerId(node));
        }
        if (!ids.size) {
            const nodes = document.querySelectorAll(layerHook);
            for (let i = nodes.length - 1; i >= 0 && ids.size < 24; i--) {
                if (passiveLayerAt(nodes[i], x, y)) ids.add(layerId(nodes[i]));
            }
        }
        return {ids: [...ids].slice(0, 24), passive};
    }

    function moveTargets(id, children = []) {
        if (draftMovements.has(id)) return draftMovements.get(id);
        const nodes = new Map([id, ...children].flatMap(key => {
            const node = document.querySelector(layerSelector(key));
            return node ? [[node, key]] : [];
        }));
        const targets = [];
        for (const [node, key] of nodes) {
            let ancestor = node.parentElement;
            while (ancestor && !nodes.has(ancestor)) ancestor = ancestor.parentElement;
            if (ancestor) continue; // The DOM parent already moves this child.
            // Read the committed translation once, not once per pointer move.
            const lengths = getComputedStyle(node).translate.split(/\s+(?![^()]*\))/);
            const x = lengths[0] === "none" ? "0px" : lengths[0];
            const y = lengths[1] ?? "0px";
            const z = lengths[2];
            targets.push({key, x, y, z});
        }
        draftMovements.set(id, targets);
        return targets;
    }

    function drawDraft() {
        renderDraft = 0;
        if (!draft.length) draftMovements.clear();
        if (!draftStyle && draft.length) {
            draftStyle = document.createElement("style");
            document.head.append(draftStyle);
        }
        if (!draftStyle) return;
        draftStyle.textContent = draft.flatMap(({id, dx, dy, width, height, order, matrix, children_to_move}) => {
            const selector = layerSelector(id);
            if (matrix) return `${selector}{transform:${matrix}!important;transform-origin:center!important;}`;
            if (order !== null) return `${selector}{order:${order}!important;}`;
            return moveTargets(id, children_to_move).map(({key, x, y, z}) =>
                `${layerSelector(key)}{translate:calc(${x} + ${dx}px) calc(${y} + ${dy}px)${z ? " " + z : ""}!important;`
                + (width === null || key !== id ? "" : `box-sizing:border-box!important;width:${width}px!important;height:${height}px!important;min-width:0!important;max-width:none!important;min-height:0!important;max-height:none!important;`)
                + "}");
        }).join("\n");
    }

    addEventListener("message", event => {
        if (event.source !== parent || event.origin !== editor) return;
        const data = event.data;
        if (typeof data.paused === "boolean") {
            setCanvasPaused(data.paused);
            return;
        }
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
        if (Number.isSafeInteger(data.inspect) && Array.isArray(data.ids)) {
            const snapshotStyle = (id, cs) => ({
                id,
                backgroundColor: cs.backgroundColor,
                backgroundImage: cs.backgroundImage,
                color: cs.color,
                fontFamily: cs.fontFamily,
                fontSize: cs.fontSize,
                fontWeight: cs.fontWeight,
                fontStyle: cs.fontStyle,
                lineHeight: cs.lineHeight,
                letterSpacing: cs.letterSpacing,
                textAlign: cs.textAlign,
                textDecorationLine: cs.textDecorationLine,
                borderTopStyle: cs.borderTopStyle,
                borderTopWidth: cs.borderTopWidth,
                borderTopColor: cs.borderTopColor,
                borderTopLeftRadius: cs.borderTopLeftRadius,
                boxShadow: cs.boxShadow,
                filter: cs.filter,
                backdropFilter: cs.backdropFilter || cs.webkitBackdropFilter || "none",
                opacity: cs.opacity,
                gap: cs.gap,
                rowGap: cs.rowGap,
                columnGap: cs.columnGap,
                paddingTop: cs.paddingTop,
                paddingRight: cs.paddingRight,
                paddingBottom: cs.paddingBottom,
                paddingLeft: cs.paddingLeft,
            });
            // Always inspect the element's default (rest) state so Properties does not
            // change depending on hover state or animation frame at click time.
            const readDefaultStyle = (id, target) => {
                let needsClone = false;
                try {
                    if (target.matches(":hover, :active, :focus")) needsClone = true;
                } catch {}
                if (!needsClone && target.getAnimations) {
                    try {
                        if (target.getAnimations().length > 0) needsClone = true;
                    } catch {}
                }
                if (!needsClone || !target.parentElement) {
                    return snapshotStyle(id, getComputedStyle(target));
                }
                return withDefaultMirror(target, clone => snapshotStyle(id, getComputedStyle(clone)))
                    ?? snapshotStyle(id, getComputedStyle(target));
            };
            const styles = [];
            for (const id of data.ids.slice(0, 32)) {
                const el = document.querySelector(layerSelector(id));
                if (!el) continue;
                let target = el;
                const cs0 = readDefaultStyle(id, el);
                if (el.children.length === 1 && el.tagName === "DIV"
                    && cs0.boxShadow === "none" && cs0.filter === "none"
                    && (!cs0.backdropFilter || cs0.backdropFilter === "none")
                    && (!cs0.opacity || cs0.opacity === "1")
                    && (cs0.backgroundColor === "rgba(0, 0, 0, 0)" || cs0.backgroundColor === "transparent")) {
                    target = el.children[0];
                }
                styles.push(target === el ? cs0 : readDefaultStyle(id, target));
            }
            reply({inspected: {request: data.inspect, styles}}, editor);
            return;
        }
        if (Object.hasOwn(data, "inlineEdit")) {
            if (data.inlineEdit === "start" && typeof data.id === "string") {
                startInlineEdit(data.id);
            } else if (data.inlineEdit === "commit") {
                finishInlineEdit(true);
            }
            return;
        }
        if (Object.hasOwn(data, "inlineClipboard")) {
            if (data.inlineClipboard === "copy" || data.inlineClipboard === "cut") {
                copyInlineSelection(data.inlineClipboard === "cut");
            } else if (data.inlineClipboard === "paste" && typeof data.text === "string") {
                pasteInlineText(data.text);
            }
            return;
        }
        if (Object.hasOwn(data, "request")) {
            if (!inlineEdit) {
                const sel = window.getSelection?.();
                if (sel && !sel.isCollapsed) sel.removeAllRanges();
            }
            const {ids, passive} = pickLayers(data.x, data.y, data.selected);
            reply({hit: {request: data.request, ids, passive}}, editor);
            return;
        }
        if (Array.isArray(data.draft)) {
            const hadDraft = draft.length > 0;
            draft = data.draft;
            if (!renderDraft) renderDraft = nativeRaf(drawDraft);
            if (Object.hasOwn(data, "previewCss")) patch_preview_css(data.previewCss);
            if (hadDraft && !draft.length) scheduleLiveRects();
            return;
        }
        const {css, html, patchBody, textPatches, clearDraft, rev} = data;
        if (Number.isSafeInteger(rev)) currentRev = rev;
        // A newly committed stylesheet or body invalidates cached base positions.
        // Reapply any still-active draft against it in the same frame.
        if (draftStyle) draftStyle.textContent = "";
        draftMovements.clear();
        if (css !== null) patch_css(css);
        if (html !== null) patch_html(html, patchBody, textPatches);
        if (clearDraft) draft = [];
        if (renderDraft) nativeCancelRaf(renderDraft);
        drawDraft();
        if (!draft.length) postLiveRects(true);
    });

    let inlineEdit = null;
    function findEditableTarget(id) {
        const root = document.querySelector(layerSelector(id));
        if (!root) return null;
        if (root.children.length > 0) {
            const textChild = [...root.children].find(
                child => /^(SPAN|P|A|H[1-6]|LABEL|STRONG|EM)$/.test(child.tagName)
                    && child.children.length === 0
            );
            if (textChild) return textChild;
        }
        return root;
    }
    function readInlineText(el) {
        let text = el.querySelector("br")
            ? (el.innerText ?? el.textContent ?? "")
            : (el.textContent ?? el.innerText ?? "");
        text = text.replace(/\r\n/g, "\n");
        if (text === "\n") return "";
        if (text.endsWith("\n") && el.innerHTML.endsWith("<br>")) {
            text = text.slice(0, -1);
        }
        return text;
    }
    function finishInlineEdit(commit) {
        if (!inlineEdit) return;
        const {el, id, prev, initialText, dirty, onKeyDown, onInput} = inlineEdit;
        inlineEdit = null;
        el.removeEventListener("keydown", onKeyDown, true);
        el.removeEventListener("input", onInput, true);
        const text = readInlineText(el);
        const shouldCommit = !!commit && dirty && text !== initialText;
        if (!shouldCommit && dirty) {
            el.innerHTML = prev.innerHTML;
        }
        if (prev.contentEditable == null) el.removeAttribute("contenteditable");
        else el.setAttribute("contenteditable", prev.contentEditable);
        el.spellcheck = prev.spellcheck;
        el.style.outline = prev.outline;
        el.style.outlineOffset = prev.outlineOffset;
        el.style.cursor = prev.cursor;
        el.style.userSelect = prev.userSelect;
        el.removeAttribute("data-desegnos-inline-editing");
        document.documentElement.removeAttribute("data-desegnos-inline-editing");
        window.getSelection?.()?.removeAllRanges();
        el.blur();
        reply({inlineText: {id, text: shouldCommit ? text : "", commit: shouldCommit}}, editor);
    }
    function startInlineEdit(id) {
        if (inlineEdit) finishInlineEdit(true);
        const el = findEditableTarget(id);
        if (!el) {
            reply({inlineText: {id, text: "", commit: false}}, editor);
            return;
        }
        const prev = {
            innerHTML: el.innerHTML,
            contentEditable: el.getAttribute("contenteditable"),
            spellcheck: el.spellcheck,
            outline: el.style.outline,
            outlineOffset: el.style.outlineOffset,
            cursor: el.style.cursor,
            userSelect: el.style.userSelect,
        };
        const initialText = readInlineText(el);
        try { el.contentEditable = "plaintext-only"; } catch { el.contentEditable = "true"; }
        el.spellcheck = false;
        el.style.outline = "1px solid #0d99ff";
        el.style.outlineOffset = "1px";
        el.style.cursor = "text";
        el.style.userSelect = "text";
        document.documentElement.setAttribute("data-desegnos-inline-editing", "");
        el.setAttribute("data-desegnos-inline-editing", "");
        const onInput = () => {
            if (inlineEdit) inlineEdit.dirty = true;
        };
        const onKeyDown = e => {
            if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                finishInlineEdit(false);
            } else if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                e.preventDefault();
                e.stopPropagation();
                finishInlineEdit(true);
            }
        };
        el.addEventListener("input", onInput, true);
        el.addEventListener("keydown", onKeyDown, true);
        inlineEdit = {el, id, prev, initialText, dirty: false, onKeyDown, onInput};
        window.focus();
        el.focus({preventScroll: true});
        const sel = window.getSelection?.();
        if (sel) {
            const range = document.createRange();
            range.selectNodeContents(el);
            range.collapse(false);
            sel.removeAllRanges();
            sel.addRange(range);
        }
    }

    function isInsideInlineEdit(node) {
        if (!inlineEdit) return false;
        const target = node?.nodeType === 1 ? node : node?.parentElement;
        return !!(target && inlineEdit.el.contains(target));
    }

    function copyInlineSelection(cut) {
        if (!inlineEdit) return;
        const sel = window.getSelection?.();
        if (!sel || sel.isCollapsed) return;
        if (!isInsideInlineEdit(sel.anchorNode) || !isInsideInlineEdit(sel.focusNode)) return;
        const text = sel.toString();
        if (!text) return;
        if (cut) {
            if (!document.execCommand?.("delete")) {
                sel.deleteFromDocument();
            }
            inlineEdit.dirty = true;
        }
        reply({inlineCopy: {text}}, editor);
    }

    function pasteInlineText(text) {
        if (!inlineEdit) return;
        inlineEdit.el.focus({preventScroll: true});
        if (!document.execCommand?.("insertText", false, text)) {
            const sel = window.getSelection?.();
            if (sel && sel.rangeCount > 0) {
                const range = sel.getRangeAt(0);
                range.deleteContents();
                const node = document.createTextNode(text);
                range.insertNode(node);
                range.setStartAfter(node);
                range.collapse(true);
                sel.removeAllRanges();
                sel.addRange(range);
            }
        }
        inlineEdit.dirty = true;
    }

    addEventListener("selectstart", event => {
        if (!isInsideInlineEdit(event.target)) event.preventDefault();
    }, true);
    document.addEventListener("selectionchange", () => {
        const sel = window.getSelection?.();
        if (!sel || sel.isCollapsed) return;
        if (!isInsideInlineEdit(sel.anchorNode) || !isInsideInlineEdit(sel.focusNode)) {
            sel.removeAllRanges();
        }
    });
    addEventListener("click", event => {
        if (event.target.closest?.("a[href]")) event.preventDefault();
    }, true);
    addEventListener("submit", event => event.preventDefault(), true);
})();
