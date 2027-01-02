(() => {
    const editor = "desegnos-canvas://editor";
    const tintDefs = body => body.querySelector(":scope > svg[data-desegnos-tint-defs]");
    if (window === top) {
        window.startCanvasHost = (token, url, placement, scope) => {
            let frame = document.querySelector("iframe");
            let state;
            let hostScope = scope && typeof scope === "object" ? scope : null;
            let reloadGeneration = 0;

            window.placeCanvas = (x, y, width, height, zoom) => {
                Object.assign(frame.style, {
                    width: width + "px", height: height + "px",
                    transform: `translate(${x}px, ${y}px) scale(${zoom})`
                });
            };
            const send = data => frame.contentWindow?.postMessage(data, "*");
            window.patchCanvas = (css, html, previousHtml, clearDraft, reload, background, rev, pageId, sizeId, reloadGen, playMutation=null) => {
                if (Number.isSafeInteger(reloadGen)) {
                    reloadGeneration = reloadGen;
                }
                if (Number.isSafeInteger(rev) || typeof pageId === "string" || typeof sizeId === "string") {
                    hostScope = {
                        pageId: typeof pageId === "string" ? pageId : (hostScope?.pageId ?? null),
                        sizeId: typeof sizeId === "string" ? sizeId : (hostScope?.sizeId ?? null),
                        rev: Number.isSafeInteger(rev) ? rev : (hostScope?.rev ?? null),
                    };
                }
                if (background != null) {
                    document.documentElement.style.background = background;
                    document.body.style.background = background;
                    frame.style.background = background;
                }
                let patchBody = false;
                let textPatches = null;
                let playMarkup=null;
                if (!reload && html !== null) {
                    const parser = new DOMParser();
                    const before = parser.parseFromString(previousHtml, "text/html");
                    const after = parser.parseFromString(html, "text/html");
                    tintDefs(before.body)?.remove();
                    tintDefs(after.body)?.remove();
                    patchBody = !before.body.isEqualNode(after.body);
                    if (patchBody) {
                        textPatches = diff_text_patches(before.body, after.body);
                    }
                    playMarkup=playMutation&&diff_play_markup(before,after);
                    if(playMarkup){patchBody=false;textPatches=null;html=null;}
                    else reload = needs_reload(before, after, patchBody && !textPatches);
                }
                if (clearDraft && state) state = {...state, draft: []};
                if (reload) {
                    const nextFrame = document.createElement("iframe");
                    nextFrame.setAttribute("sandbox", frame.getAttribute("sandbox")||"allow-scripts");
                    nextFrame.setAttribute("title", "Canvas page");
                    nextFrame.style.cssText = frame.style.cssText;
                    frame.replaceWith(nextFrame);
                    frame = nextFrame;
                    ipc.postMessage(reloadGeneration > 0 ? `${token}:reload:${reloadGeneration}` : `${token}:reload`);
                    frame.src = url;
                } else {
                    send({css, html, patchBody: patchBody && !textPatches, textPatches, clearDraft, rev, pageId: hostScope?.pageId ?? null, sizeId: hostScope?.sizeId ?? null, playMutation,playMarkup});
                }
            };
            window.overlayCanvas = next => {
                const patch = {};
                if (next.draft.length || state?.draft.length) patch.draft = next.draft;
                if ((next.preview_css ?? null) !== (state?.preview_css ?? null)) {
                    patch.previewCss = next.preview_css ?? null;
                }
                if (JSON.stringify(next.tint_preview ?? []) !== JSON.stringify(state?.tint_preview ?? [])) {
                    patch.tintPreview = next.tint_preview ?? [];
                }
                if (Object.keys(patch).length) send(patch);
                state = next;
            };
            window.pickCanvas = (request, x, y, selected, stack = false, deep = false) => send({request, x, y, selected, stack, deep});
            window.reviseCanvasScope = (rev, pageId, sizeId) => {
                hostScope = {rev, pageId, sizeId};
                send({scope: hostScope});
            };
            window.highlightSelector = (highlight, selectors) => send({highlight, selectors});
            window.inspectStyle = (inspect, ids, measureContainers, palette) => send({inspect, ids, measureContainers, palette});
            window.startInlineEdit = (id, rich) => { frame.focus(); send({inlineEdit: "start", id, rich}); };
            window.formatInline = (action,value) => { frame.focus(); send({inlineFormatAction:action,value}); };
            window.commitInlineEdit = (exitPoint=null) => send({inlineEdit: "commit",exitPoint});
            window.cancelInlineEdit = () => send({inlineEdit: "cancel"});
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
                    if (hostScope) send({scope: hostScope});
                    if (state) send({draft: state.draft, previewCss: state.preview_css ?? null, tintPreview: state.tint_preview ?? []});
                    if (paused) send({paused: true});
                    ipc.postMessage(reloadGeneration > 0 ? `${token}:ready:${reloadGeneration}` : token);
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
                    const payload = {token, request: hit.request, ids: hit.ids.slice(0, hit.stack === true ? 2048 : 24)};
                    if (Number.isSafeInteger(hit.rev)) payload.revision = hit.rev;
                    if (hit.passive === true) payload.passive = true;
                    if (Array.isArray(hit.unhooked) && hit.unhooked.every(n => Number.isInteger(n) && n >= 0)) {
                        payload.unhooked = hit.unhooked.slice(0, 64);
                    }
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
                    if (event.data.quads && typeof event.data.quads === "object" && !Array.isArray(event.data.quads)) {
                        payload.quads = event.data.quads;
                    }
                    if (event.data.stackFlows && typeof event.data.stackFlows === "object") payload.stackFlows = event.data.stackFlows;
                    if (event.data.hiddenParentBases && typeof event.data.hiddenParentBases === "object" && !Array.isArray(event.data.hiddenParentBases)) {
                        payload.hiddenParentBases = event.data.hiddenParentBases;
                    }
                    if (Array.isArray(event.data.hidden)) {
                        payload.hidden = event.data.hidden;
                    }
                    if (Array.isArray(event.data.invisible)) {
                        payload.invisible = event.data.invisible;
                    }
                    if (Array.isArray(event.data.animatedGeometry)) {
                        payload.animatedGeometry = event.data.animatedGeometry;
                    }
                    if (Number.isSafeInteger(event.data.rev)) payload.rev = event.data.rev;
                    if (typeof event.data.pageId === "string") payload.pageId = event.data.pageId;
                    if (typeof event.data.sizeId === "string") payload.sizeId = event.data.sizeId;
                    ipc.postMessage(JSON.stringify(payload));
                }
                const playInput=event.data?.playInput;
                if(event.data?.playReceipt===token&&playInput?.kind==="focus" && typeof playInput.focused==="boolean"){
                    ipc.postMessage(JSON.stringify({token,playInput}));
                }else if(event.data?.playReceipt===token&&playInput?.kind==="click" && Array.isArray(playInput.ids)){
                    ipc.postMessage(JSON.stringify({token,playInput:{kind:"click",ids:playInput.ids.filter(x=>typeof x==="string").slice(0,64),
                        href:typeof playInput.href==="string"&&playInput.href.length<=2048?playInput.href:null}}));
                }
                const inlineText = event.data?.inlineText;
                if (inlineText && typeof inlineText.id === "string" && typeof inlineText.text === "string") {
                    ipc.postMessage(JSON.stringify({token, inlineText}));
                }
                const inlineFormat=event.data?.inlineFormat;
                if(inlineFormat && typeof inlineFormat.id==="string") ipc.postMessage(JSON.stringify({token,inlineFormat}));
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

        function diff_play_markup(before,after){
            if(!(before.doctype?.isEqualNode(after.doctype)??!after.doctype))return null;
            if(!before.documentElement.cloneNode(false).isEqualNode(after.documentElement.cloneNode(false)))return null;
            const generatedLink=node=>node.nodeType===1&&node.localName==="link"
                && /^_*desegnos-logical-visibility-[0-9a-f]{32}_*\.css$/.test(node.getAttribute("href")||"");
            const generatedScript=node=>node.nodeType===1&&node.localName==="script"
                && /^scripts\/[0-9a-f]{32}\.js$/.test(node.getAttribute("src")||"")&&node.hasAttribute("defer");
            const copyHead=doc=>{
                const head=doc.head.cloneNode(true);
                [...head.children].filter(n=>generatedLink(n)||generatedScript(n)).forEach(n=>n.remove());
                return head;
            };
            if(!copyHead(before).isEqualNode(copyHead(after)))return null;
            const patches=[];
            const allowed=new Set(["hidden","data-d-visible","data-desegnos-editor-visible","data-desegnos-logical-hidden","style"]);
            function walk(b,a){
                if(b.isEqualNode(a))return true;
                if(b.nodeType!==1||a.nodeType!==1||b.namespaceURI!==a.namespaceURI||b.localName!==a.localName||b.childNodes.length!==a.childNodes.length)return false;
                const id=a.getAttribute("data-d")||a.getAttribute("data-desegnos-id");
                if(id!==(b.getAttribute("data-d")||b.getAttribute("data-desegnos-id")))return false;
                const attrs=[];
                for(const name of new Set([...b.attributes,...a.attributes].map(x=>x.name))){
                    const old=b.getAttribute(name),next=a.getAttribute(name);
                    if(old===next)continue;
                    if(!id||!allowed.has(name))return false;
                    if(name==="style"){
                        const other=node=>[...node.style].filter(k=>k!=="display").map(k=>[k,node.style.getPropertyValue(k),node.style.getPropertyPriority(k)]);
                        if(JSON.stringify(other(b))!==JSON.stringify(other(a)))return false;
                        attrs.push({name:"display",value:a.style.getPropertyValue("display"),priority:a.style.getPropertyPriority("display")});
                    }else attrs.push({name,value:next});
                }
                if(attrs.length)patches.push({id,attrs});
                return [...a.childNodes].every((child,i)=>walk(b.childNodes[i],child));
            }
            if(!walk(before.body,after.body))return null;
            return {attrs:patches,oldLinks:[...before.head.children].filter(generatedLink).map(n=>n.getAttribute("href")),
                links:[...after.head.children].filter(generatedLink).map(n=>n.getAttribute("href"))};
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
            if (!patchBody) return false;
            const runtime = "script,iframe,object,embed";
            const prevRuntime = [...before.body.querySelectorAll(runtime)];
            const nextRuntime = [...after.body.querySelectorAll(runtime)];
            return prevRuntime.length !== nextRuntime.length
                || prevRuntime.some((node, i) => !node.isEqualNode(nextRuntime[i]));
        }
        return;
    }
    if (parent !== top) return;

    const playConfig=window.__desegnosCanvasPlay;
    const playing=Array.isArray(playConfig?.sources);
    const nativePlaySources=new Set(playing?playConfig.sources:[]);
    delete window.__desegnosCanvasPlay;

    const hideCanvasScrollbar = () => {
        if (document.querySelector("style[data-desegnos-canvas-scrollbar]")) return;
        const s = document.createElement("style");
        s.setAttribute("data-desegnos-canvas-scrollbar", "");
        s.textContent = "html,body{scrollbar-width:none!important}html::-webkit-scrollbar,body::-webkit-scrollbar{display:none!important;width:0!important;height:0!important}"
            + (playing?"":"html,body,body *,body *::before,body *::after{user-select:none!important;-webkit-user-select:none!important}"
            + "html:not([data-desegnos-inline-editing]) ::selection{background:transparent!important}"
            + "[data-desegnos-inline-editing],[data-desegnos-inline-editing] *{user-select:text!important;-webkit-user-select:text!important}")
            + "path[data-d-seam]{stroke:var(--d-sf);stroke-width:1.1px;vector-effect:non-scaling-stroke;stroke-linecap:butt}";
        (document.head || document.documentElement)?.append(s);
    };
    if (document.head) hideCanvasScrollbar();
    else addEventListener("DOMContentLoaded", hideCanvasScrollbar, {once: true});

    let managedShow=[],managedSwap=[];
    const playNode=id=>document.querySelector(`[data-d="${id}"],[data-desegnos-id="${id}"]`);
    const restorePlayMutation=()=>{
        for(const entry of managedSwap){
            let current=playNode(entry.id);
            if(!current)continue;
            if(current!==entry.node){current.replaceWith(entry.node);current=entry.node;}
            for(const [name,value] of entry.attrs){
                if(value===null)current.removeAttribute(name);else current.setAttribute(name,value);
            }
            if(current.childNodes.length!==entry.children.length||entry.children.some((node,i)=>current.childNodes[i]!==node)){
                current.replaceChildren(...entry.children);
            }
        }
        for(const {node,display,priority,hidden} of managedShow){
            if(!node.isConnected)continue;
            if(display)node.style.setProperty("display",display,priority);else node.style.removeProperty("display");
            if(hidden===null)node.removeAttribute("hidden");else node.setAttribute("hidden",hidden);
        }
        managedSwap=[];managedShow=[];
    };
    const applyPlayMutation=patch=>{
        if(!playing||!patch)return;
        managedShow=(patch.show??[]).flatMap(id=>{
            const node=playNode(id);return node?[{node,display:node.style.getPropertyValue("display"),
                priority:node.style.getPropertyPriority("display"),hidden:node.getAttribute("hidden")}]:[];
        });
        managedSwap=(patch.swap??[]).flatMap(id=>{
            const node=playNode(id);if(!node)return [];
            let depth=0;for(let parent=node.parentElement;parent;parent=parent.parentElement)depth++;
            return [{id,node,depth,attrs:["style","src","srcset","alt"].map(name=>[name,node.getAttribute(name)]),
                children:[...node.childNodes]}];
        }).sort((a,b)=>a.depth-b.depth);
        if(patch.script){
            const script=document.createElement("script");
            script.textContent=patch.script;
            (document.body||document.documentElement).appendChild(script);
            script.remove();
        }
    };
    if(playing&&playConfig.mutation){
        addEventListener("load",()=>applyPlayMutation(playConfig.mutation),{once:true});
    }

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
    let lastBoundsJson = "";
    let boundsObserver;
    let inspectedResizeObserver;
    let inspectedMutationObserver;
    function watchInspectedStyles(request, ids, editor, measureContainers, palette=[]) {
        inspectedResizeObserver?.disconnect();
        inspectedMutationObserver?.disconnect();
        if (!ids.length) return;
        let previous;
        const observe = new Set();
        const contentWidths = new WeakMap();
        const containersFor = element => {
            const result = [];
            for (let ancestor = element.parentElement; ancestor; ancestor = ancestor.parentElement) {
                observe.add(ancestor);
                const cs = getComputedStyle(ancestor);
                if (!/(^|\s)(inline-size|size)(\s|$)/.test(cs.containerType)
                    || ["none", "contents", "inline"].includes(cs.display)) continue;
                let width = contentWidths.get(ancestor);
                if (width === undefined) {
                    width = Number.parseFloat(cs.width);
                    if (cs.boxSizing === "border-box") {
                        width -= [cs.paddingLeft, cs.paddingRight, cs.borderLeftWidth, cs.borderRightWidth]
                            .reduce((sum, value) => sum + Number.parseFloat(value), 0);
                    }
                }
                if (Number.isFinite(width)) {
                    result.push({names: cs.containerName === "none" ? [] : cs.containerName.split(/\s+/), width: Math.max(0, width)});
                }
                if (result.length === 64) break;
            }
            return result;
        };
        const read = () => {
            const snapshotStyle = (id, cs) => ({
                id,
                backgroundColor: cs.backgroundColor,
                backgroundImage: cs.backgroundImage,
                backgroundClip: cs.backgroundClip || cs.webkitBackgroundClip || "",
                webkitTextFillColor: cs.webkitTextFillColor || "",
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
                borderRightStyle: cs.borderRightStyle,
                borderRightWidth: cs.borderRightWidth,
                borderRightColor: cs.borderRightColor,
                borderBottomStyle: cs.borderBottomStyle,
                borderBottomWidth: cs.borderBottomWidth,
                borderBottomColor: cs.borderBottomColor,
                borderLeftStyle: cs.borderLeftStyle,
                borderLeftWidth: cs.borderLeftWidth,
                borderLeftColor: cs.borderLeftColor,
                borderRadius: cs.borderRadius,
                borderTopLeftRadius: cs.borderTopLeftRadius,
                borderTopRightRadius: cs.borderTopRightRadius,
                borderBottomRightRadius: cs.borderBottomRightRadius,
                borderBottomLeftRadius: cs.borderBottomLeftRadius,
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
            const readDefaultStyle = (id, target) => snapshotStyle(id, getComputedStyle(target));
            const styles = [];
            for (const id of ids.slice(0, 32)) {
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
                const visualChild = el.children.length === 1
                    && el.firstElementChild.matches("button,a,input,select,textarea")
                    && el.firstElementChild;
                const style = target === el ? cs0 : readDefaultStyle(id, target);
                const paletteOwner = el.matches("svg") ? (el.querySelector("path")||el) : target;
                const paletteStyle = getComputedStyle(paletteOwner);
                style.palette = Object.fromEntries(palette.slice(0,256)
                    .filter(id=>typeof id==="string"&&/^[0-9a-f-]{36}$/i.test(id))
                    .map(id=>[id,paletteStyle.getPropertyValue("--colour-"+id).trim().slice(0,128)]));
                const layout = getComputedStyle(el);
                let parent = el.parentElement;
                while (parent && getComputedStyle(parent).display === "contents") parent = parent.parentElement;
                Object.assign(style, {
                    layoutDisplay: layout.display, layoutParentDisplay: parent ? getComputedStyle(parent).display : "",
                    layoutParentId: parent ? (layerId(parent) || "") : "",
                    layoutAspectRatio: layout.aspectRatio,
                    layoutCssWidth: layout.width, layoutCssHeight: layout.height,
                    layoutAlignSelf: layout.alignSelf, layoutJustifySelf: layout.justifySelf,
                    layoutParentAlignItems: parent ? getComputedStyle(parent).alignItems : "",
                    layoutParentJustifyItems: parent ? getComputedStyle(parent).justifyItems : "",
                    layoutParentFlexDirection: parent ? getComputedStyle(parent).flexDirection : "",
                    layoutStackPin: ids.length === 1 && parent && /^(?:inline-)?flex$/.test(getComputedStyle(parent).display)
                        && ["static","relative"].includes(layout.position) ? measureStackPin(el, parent) : "",
                    layoutPosition: layout.position, layoutColumns: layout.gridTemplateColumns,
                    layoutRows: layout.gridTemplateRows, layoutRowGap: layout.rowGap,
                    layoutColumnGap: layout.columnGap, layoutColumnStart: layout.gridColumnStart,
                    layoutColumnEnd: layout.gridColumnEnd, layoutRowStart: layout.gridRowStart,
                    layoutRowEnd: layout.gridRowEnd,
                    layoutTextWrapMode: layout.textWrapMode, layoutTextWrapStyle: layout.textWrapStyle,
                    layoutMaxLines: layout.webkitLineClamp, layoutParagraphSpacing: layout.marginBottom,
                    layoutNumericVariant: layout.fontVariantNumeric, layoutNumericFeatures: layout.fontFeatureSettings, layoutWritingMode: layout.writingMode,
                });
                if (measureContainers) {
                    style.containers = {
                        outer: containersFor(el),
                        child: visualChild ? containersFor(visualChild) : null,
                    };
                }
                styles.push(style);
            }
            const payload = JSON.stringify(styles);
            if (payload !== previous) {
                previous = payload;
                reply({inspected: {request, styles}}, editor);
            }
        };
        read();
        if (measureContainers && typeof ResizeObserver === "function") {
            inspectedResizeObserver = new ResizeObserver(entries => {
                for (const entry of entries) contentWidths.set(entry.target, entry.contentRect.width);
                read();
            });
            for (const node of observe) inspectedResizeObserver.observe(node);
        }
        if (measureContainers && typeof MutationObserver === "function") {
            inspectedMutationObserver = new MutationObserver(() => {
                for (const node of observe) contentWidths.delete(node);
                read();
            });
            for (const node of observe) inspectedMutationObserver.observe(node, {
                attributes: true,
                attributeFilter: ["class", "style", "hidden"],
            });
        }
    }
    let resizeObserver;
    let currentRev = null;
    let currentPageId = null;
    let currentSizeId = null;
    const geometryNeutralFrameKeys = new Set(["offset", "computedOffset", "easing", "composite", "opacity"]);
    function hasRunningGeometryAnimation(el) {
        if (!el.getAnimations) return false;
        for (const anim of el.getAnimations()) {
            if (anim.playState !== "running") continue;
            const keyframes = anim.effect?.getKeyframes?.();
            if (!keyframes || !keyframes.length) return true;
            for (const frame of keyframes) {
                for (const key of Object.keys(frame)) {
                    if (!geometryNeutralFrameKeys.has(key)) return true;
                }
            }
        }
        return false;
    }
    function isHoveredOrActive(el) {
        try {
            return el.matches(":hover, :active");
        } catch {
            return false;
        }
    }
    function measureUnrotatedSize(el, rect, hasLinearTransform) {
        if (!hasLinearTransform) {
            return [
                Math.round(rect.width * 10000) / 10000,
                Math.round(rect.height * 10000) / 10000,
            ];
        }
        const cs = getComputedStyle(el);
        const cw = parseFloat(cs.width);
        const ch = parseFloat(cs.height);
        if (cw > 0 && ch > 0 && Number.isFinite(cw) && Number.isFinite(ch)) {
            if (cs.boxSizing === "border-box") {
                return [round4(cw), round4(ch)];
            }
            const px = (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0)
                + (parseFloat(cs.borderLeftWidth) || 0) + (parseFloat(cs.borderRightWidth) || 0);
            const py = (parseFloat(cs.paddingTop) || 0) + (parseFloat(cs.paddingBottom) || 0)
                + (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.borderBottomWidth) || 0);
            return [round4(cw + px), round4(ch + py)];
        }
        const ow = Number(el.offsetWidth);
        const oh = Number(el.offsetHeight);
        if (ow > 0 && oh > 0 && Number.isFinite(ow) && Number.isFinite(oh)) {
            return [ow, oh];
        }
        return [round4(rect.width), round4(rect.height)];
    }
    function round4(n) {
        return Math.round(n * 10000) / 10000;
    }
    function parseCssRotateMatrix(raw) {
        if (!raw || raw === "none") return null;
        const parts = raw.trim().split(/\s+/);
        let angle = null;
        if (parts.length === 1) {
            angle = parts[0];
        } else if (parts.length === 2) {
            if (parts[0] === "z" || parts[0] === "Z") angle = parts[1];
            else return false;
        } else if (parts.length === 4) {
            const x = parseFloat(parts[0]), y = parseFloat(parts[1]), z = parseFloat(parts[2]);
            if (Math.abs(x) < 1e-6 && Math.abs(y) < 1e-6 && Math.abs(z) > 1e-6) {
                angle = z < 0 ? `calc(-1 * (${parts[3]}))` : parts[3];
            } else {
                return false;
            }
        } else {
            return false;
        }
        try {
            const m = new DOMMatrix(`rotate(${angle})`);
            return m.is2D ? m : false;
        } catch {
            return false;
        }
    }
    function parseCssScaleMatrix(raw) {
        if (!raw || raw === "none") return null;
        const parts = raw.trim().split(/\s+/).map(v => {
            if (v.endsWith("%")) return parseFloat(v) / 100;
            return parseFloat(v);
        });
        if (!parts.length || parts.some(n => !Number.isFinite(n))) return false;
        if (parts.length === 3 && Math.abs(parts[2] - 1) > 1e-6) return false;
        const sx = parts[0];
        const sy = parts.length >= 2 ? parts[1] : sx;
        return new DOMMatrix().scale(sx, sy);
    }
    function ownTransformOriginShift(cs,size) {
        try {
            if ((!cs.translate||cs.translate==="none")&&(!cs.rotate||cs.rotate==="none")&&(!cs.scale||cs.scale==="none")&&(!cs.transform||cs.transform==="none"))return [0,0];
            const split = String(cs.translate || "none").match(/(?:[^\s()]|\([^()]*(?:\([^()]*\)[^()]*)*\))+/g) || [];
            const length = (v, basis) => {
                if (!v || v === "0") return 0;
                if (/^[+-]?(?:\d*\.)?\d+px$/.test(v)) return parseFloat(v);
                if (/^[+-]?(?:\d*\.)?\d+%$/.test(v)) return parseFloat(v)*basis/100;
                const sum = CSSNumericValue.parse(v).toSum("px","percent");
                return [...sum.values].reduce((n, x) => n + (x.unit === "percent" ? x.value*basis/100 : x.value), 0);
            };
            const [w,h] = size;
            let m = new DOMMatrix();
            if (split[0] !== "none" && split.length) {
                if (split.length > 3 || (split[2] && Math.abs(length(split[2],0)) > 1e-8)) return null;
                m = m.translate(length(split[0],w),length(split[1],h));
            }
            const rot = parseCssRotateMatrix(cs.rotate), scl = parseCssScaleMatrix(cs.scale);
            if (rot === false || scl === false) return null;
            if (rot) m = m.multiply(rot);
            if (scl) m = m.multiply(scl);
            if (cs.transform !== "none") m = m.multiply(new DOMMatrix(cs.transform));
            if (!m.is2D) return null;
            const [ox,oy] = cs.transformOrigin.split(/\s+/).map(parseFloat);
            return [ox+m.e-m.a*ox-m.c*oy,oy+m.f-m.b*ox-m.d*oy];
        } catch(_) {return null;}
    }
    function absoluteContainingOrigin(el,cs,cache) {
        if(cs.position!=="absolute")return null;
        let parent=el.offsetParent;
        if(!parent && el instanceof SVGSVGElement && !el.ownerSVGElement) {
            for(let node=el.parentElement;node;node=node.parentElement) {
                const style=getComputedStyle(node);
                const establishes=style.position!=="static" ||
                    [style.transform,style.translate,style.rotate,style.scale,style.filter,style.backdropFilter,style.perspective].some(v=>v&&v!=="none") ||
                    /(?:^|\s)(layout|paint|strict|content)(?:$|\s)/.test(style.contain||"") ||
                    /(?:^|,\s*)(transform|filter|perspective|contain)(?:$|,)/.test(style.willChange||"") ||
                    style.contentVisibility==="auto" || (style.containerType&&style.containerType!=="normal");
                if(establishes){parent=node;break;}
            }
            if(!parent)return [0,0];
        }
        if(!parent)return null;
        if(cache.has(parent))return cache.get(parent);
        const ps=getComputedStyle(parent);
        if(parent===document.body&&ps.position==="static"&&ps.transform==="none"&&
            ps.translate==="none"&&ps.rotate==="none"&&ps.scale==="none"&&ps.filter==="none"&&(!ps.backdropFilter||ps.backdropFilter==="none")&&ps.perspective==="none"&&(!ps.contain||ps.contain==="none")&&(!ps.willChange||ps.willChange==="auto")&&(!ps.containerType||ps.containerType==="normal")&&ps.contentVisibility!=="auto"){cache.set(parent,[0,0]);return [0,0];}
        const r=parent.getBoundingClientRect();
        const origin=[r.left+(parseFloat(ps.borderLeftWidth)||0)-(parent.scrollLeft||0),
                r.top+(parseFloat(ps.borderTopWidth)||0)-(parent.scrollTop||0)];
        cache.set(parent,origin);return origin;
    }
    function measureStackPin(el, parent) {
        try {
            if (el.parentElement !== parent) return "Choose a direct Stack child.";
            const ps = getComputedStyle(parent), cs = getComputedStyle(el);
            for (let node = el; node; node = node.parentElement) {
                const zoom = getComputedStyle(node).zoom;
                if (zoom && zoom !== "normal" && Number(zoom) !== 1)
                    return "Ignore Stack is unavailable for CSS-zoomed artwork.";
            }
            const relative = ps.position === "static";
            if (relative && [...parent.querySelectorAll("*")].some(node =>
                getComputedStyle(node).position === "absolute" &&
                (!node.offsetParent || !parent.contains(node.offsetParent)))) {
                return "This Stack has absolute artwork anchored outside it.";
            }
            const quad = node => {
                const info = cumulativeLinear2D(node);
                if (!info) return null;
                const r = node.getBoundingClientRect();
                const size = measureUnrotatedSize(node, r, info.hasTransform);
                const c = measureSceneQuadCorners(r, size[0], size[1], info.hasTransform ? info.cum : null);
                return c.exact && size.every(n => n > 0) ? {size, m: info.cum, xy: c.points.slice(0,2)} : null;
            };
            const child = quad(el), p = quad(parent);
            if (!child || !p) return "The Stack geometry cannot be measured safely.";
            const [a,b,c,d] = p.m, det = a*d-b*c;
            if (Math.abs(det) < 1e-8) return "The Stack transform cannot be inverted.";
            const shift = ownTransformOriginShift(cs, child.size);
            if (!shift) return "3D Stack positioning is unsupported.";
            const [w,h]=child.size;
            const dx = child.xy[0]-p.xy[0], dy = child.xy[1]-p.xy[1];
            const left = (d*dx-c*dy)/det - (parseFloat(ps.borderLeftWidth)||0) + parent.scrollLeft
                - shift[0];
            const top = (-b*dx+a*dy)/det - (parseFloat(ps.borderTopWidth)||0) + parent.scrollTop
                - shift[1];
            if (![left,top,w,h].every(Number.isFinite)) return "The Stack geometry cannot be measured safely.";
            return JSON.stringify({left:round4(left),top:round4(top),width:w,height:h,parent_relative:relative});
        } catch (_) { return "The Stack geometry cannot be measured safely."; }
    }
    function cumulativeLinear2D(el) {
        const chain = [];
        for (let cur = el; cur && cur !== document.documentElement; cur = cur.parentElement) {
            chain.push(cur);
            if (cur === document.body) break;
        }
        let a = 1, b = 0, c = 0, d = 1;
        let sa = 1, sb = 0, sc = 0, sd = 1;
        let hasTransform = false;
        const applyLinear = (cs, target) => {
            const mul = m => {
                const na = target[0] * m.a + target[2] * m.b;
                const nb = target[1] * m.a + target[3] * m.b;
                const nc = target[0] * m.c + target[2] * m.d;
                const nd = target[1] * m.c + target[3] * m.d;
                target[0] = na; target[1] = nb; target[2] = nc; target[3] = nd;
                hasTransform = true;
            };
            const rot = parseCssRotateMatrix(cs.rotate);
            if (rot === false) return false;
            if (rot) mul(rot);
            const scl = parseCssScaleMatrix(cs.scale);
            if (scl === false) return false;
            if (scl) mul(scl);
            const t = cs.transform;
            if (t && t !== "none") {
                const m = new DOMMatrix(t);
                if (!m.is2D) return false;
                mul(m);
            }
            return true;
        };
        const cum = [a, b, c, d];
        const own = [sa, sb, sc, sd];
        for (let i = chain.length - 1; i >= 0; i--) {
            const cs = getComputedStyle(chain[i]);
            if ((cs.perspective && cs.perspective !== "none") || !applyLinear(cs, cum)) return null;
            if (i === 0 && !applyLinear(cs, own)) return null;
        }
        return { cum, own, hasTransform };
    }
    function measureSceneQuadCorners(rect, lw, lh, lin) {
        const fallback = (exact) => {
            const x1 = round4(rect.x), y1 = round4(rect.y);
            const x2 = round4(rect.x + rect.width), y2 = round4(rect.y + rect.height);
            return { points: [x1, y1, x2, y1, x2, y2, x1, y2], exact };
        };
        if (!lin) return fallback(true);
        if (!(lw > 0 && lh > 0)) return fallback(false);
        const [a, b, c, d] = lin;
        const raw = [
            [0, 0],
            [a * lw, b * lw],
            [a * lw + c * lh, b * lw + d * lh],
            [c * lh, d * lh],
        ];
        let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
        for (const [px, py] of raw) {
            if (px < minX) minX = px;
            if (px > maxX) maxX = px;
            if (py < minY) minY = py;
            if (py > maxY) maxY = py;
        }
        const spanX = maxX - minX;
        const spanY = maxY - minY;
        if (!Number.isFinite(spanX) || !Number.isFinite(spanY)
            || Math.abs(spanX - rect.width) > 2.5
            || Math.abs(spanY - rect.height) > 2.5) {
            return fallback(false);
        }
        const tx = rect.x - minX;
        const ty = rect.y - minY;
        return { exact: Math.abs(spanX - rect.width) <= 0.1 && Math.abs(spanY - rect.height) <= 0.1, points: [
            round4(raw[0][0] + tx), round4(raw[0][1] + ty),
            round4(raw[1][0] + tx), round4(raw[1][1] + ty),
            round4(raw[2][0] + tx), round4(raw[2][1] + ty),
            round4(raw[3][0] + tx), round4(raw[3][1] + ty),
        ] };
    }
    function hiddenParentBasis(el) {
        const parent = el.parentElement;
        if (!parent || parent.checkVisibility && !parent.checkVisibility()) return null;
        for (let cur = parent; cur; cur = cur.parentElement) {
            const cs = getComputedStyle(cur);
            if (cs.display === "none" || cs.display === "contents"
                || (cs.zoom && cs.zoom !== "normal" && Number(cs.zoom) !== 1)
                || hasRunningGeometryAnimation(cur)) return null;
            if (cur === document.documentElement && (cs.transform !== "none"
                || cs.rotate !== "none" || cs.scale !== "none")) return null;
        }
        const info = cumulativeLinear2D(parent);
        if (!info) return null;
        const [a,b,c,d] = info.cum;
        const det = a*d-b*c;
        if (!Number.isFinite(det) || Math.abs(det) < 1e-9) return null;
        return [d/det, -b/det, -c/det, a/det];
    }
    function collectLiveRects() {
        const bounds = {};
        const sizes = {};
        const quads = {};
        const hidden = [];
        const hiddenParentBases = {};
        const invisible = [];
        const animatedGeometry = [];
        const stackFlows = {};
        const entries = [];
        const spacingParents = new Map();
        const containingOrigins = new Map();
        let count = 0;
        let paintRank = 0;
        for (const el of document.querySelectorAll(layerHook)) {
            const id = layerId(el);
            if (!id) continue;
            const rank = paintRank++;
            if (el.checkVisibility && !el.checkVisibility()) {
                hidden.push(id);
                const basis = hiddenParentBasis(el);
                if (basis) hiddenParentBases[id] = basis;
                continue;
            }
            if (el.checkVisibility && !el.checkVisibility({opacityProperty: true, visibilityProperty: true})) {
                invisible.push(id);
            }
            if (hasRunningGeometryAnimation(el)) {
                animatedGeometry.push(id);
                continue;
            }
            const hovered = isHoveredOrActive(el);
            entries.push({ el, id, hovered, rank });
            if (++count >= 2048) break;
        }
        for (const { el, id, hovered, rank } of entries) {
            const rect = el.getBoundingClientRect();
            if (!(rect.width > 0 && rect.height > 0)
                || !Number.isFinite(rect.x) || !Number.isFinite(rect.y)
                || !Number.isFinite(rect.width) || !Number.isFinite(rect.height)) {
                hidden.push(id);
                continue;
            }
            bounds[id] = [
                round4(rect.x),
                round4(rect.y),
                round4(rect.width),
                round4(rect.height),
            ];
            const linInfo = cumulativeLinear2D(el);
            const lin = linInfo?.hasTransform ? linInfo.cum : null;
            const own = linInfo?.own || [1, 0, 0, 1];
            const size = measureUnrotatedSize(el, rect, lin !== null);
            sizes[id] = size;
            const corners = measureSceneQuadCorners(rect, size[0], size[1], lin);
            const style = getComputedStyle(el);
            if (/^(?:inline-)?flex$/.test(style.display)) {
                const children = [], excluded = [];
                let unsupported = Array.from(el.childNodes).some(n => n.nodeType === 3 && n.textContent.trim());
                for (const pseudo of ["::before","::after"]) {
                    const ps=getComputedStyle(el,pseudo);
                    if (!["none","normal"].includes(ps.content) && ps.display!=="none" && !["absolute","fixed"].includes(ps.position)) unsupported=true;
                }
                for (const child of el.children) {
                    const cs=getComputedStyle(child), childId=layerId(child);
                    if (cs.display==="none" || ["absolute","fixed"].includes(cs.position)) {
                        if (childId) excluded.push(childId); else unsupported=true;
                        continue;
                    }
                    if (!childId || cs.display==="contents" || !["static","relative"].includes(cs.position)) {unsupported=true;continue;}
                    children.push({id:childId,order:Number(cs.order),margins:[cs.marginTop,cs.marginRight,cs.marginBottom,cs.marginLeft]});
                }
                stackFlows[id]={direction:style.flexDirection,writingMode:style.writingMode,rtl:style.direction==="rtl",
                    wrap:style.flexWrap, children,excluded,unsupported,
                    padding:[style.paddingTop,style.paddingRight,style.paddingBottom,style.paddingLeft],
                    boxSizing:style.boxSizing, gap:[style.rowGap,style.columnGap]};
            }
            const passive = style.pointerEvents === "none" ? 1 : 0;
            let spacingGroup = 0;
            if (el.parentElement && (style.position === "absolute" || style.position === "fixed")) {
                if (!spacingParents.has(el.parentElement)) spacingParents.set(el.parentElement, spacingParents.size + 1);
                spacingGroup = spacingParents.get(el.parentElement);
            }
            const originParts = (style.transformOrigin || "").trim().split(/\s+/);
            const rawOx = parseFloat(originParts[0]);
            const rawOy = parseFloat(originParts[1]);
            const ox = Number.isFinite(rawOx) && size[0] > 0 ? round4(rawOx / size[0]) : 0.5;
            const oy = Number.isFinite(rawOy) && size[1] > 0 ? round4(rawOy / size[1]) : 0.5;
            const ownShift=ownTransformOriginShift(style,size);
            const containingOrigin=absoluteContainingOrigin(el,style,containingOrigins);
            quads[id] = [
                size[0], size[1], ...corners.points, passive, rank,
                round4(own[0]), round4(own[1]), round4(own[2]), round4(own[3]),
                ox, oy,
                linInfo && corners.exact ? 1 : 0,
                round4((parseFloat(style.borderLeftWidth) || 0) - (el.scrollLeft || 0)),
                round4((parseFloat(style.borderTopWidth) || 0) - (el.scrollTop || 0)),
                spacingGroup,
                ...(ownShift&&ownShift.every(Number.isFinite)?[...ownShift.map(round4),...(containingOrigin&&containingOrigin.every(Number.isFinite)?containingOrigin.map(round4):[])]:[]),
            ];
        }
        return {bounds, sizes, quads, hidden, invisible, hiddenParentBases, animatedGeometry, stackFlows};
    }
    function postLiveRects(force = false) {
        if (boundsTimer) {
            nativeClearTimeout(boundsTimer);
            boundsTimer = 0;
        }
        if (draft.length) return;
        if (!(innerWidth > 0 && innerHeight > 0)) return;
        const {bounds, sizes, quads, hidden, invisible, hiddenParentBases, animatedGeometry, stackFlows} = collectLiveRects();
        const payload = {bounds, sizes, quads, hiddenParentBases, stackFlows};
        if (hidden.length) payload.hidden = hidden;
        if (invisible.length) payload.invisible = invisible;
        if (animatedGeometry.length) payload.animatedGeometry = animatedGeometry;
        if (currentRev !== null) payload.rev = currentRev;
        if (currentPageId !== null) payload.pageId = currentPageId;
        if (currentSizeId !== null) payload.sizeId = currentSizeId;
        const encoded = JSON.stringify(payload);
        if (!force && encoded === lastBoundsJson) return;
        lastBoundsJson = encoded;
        reply(payload, editor);
    }
    function scheduleLiveRects() {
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
            for (const type of ["animationstart", "animationend", "animationcancel", "transitionrun", "transitionend", "transitioncancel"]) {
                document.addEventListener(type, scheduleLiveRects, true);
            }
            document.fonts?.ready?.then(() => postLiveRects(false));
        }
    }
    addEventListener("resize", () => postLiveRects(false));
    addEventListener("load", () => {
        startBoundsObserver();
        const finishReady = () => {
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
    let interactionPreviewStyle;
    let draft = [];
    let renderDraft = 0;
    const draftMovements = new Map();
    const draftTransforms = new Map();
    const draftClones = new Map();

    function clearDraftClones(keepIds = null) {
        for (const [id, clone] of draftClones) {
            if (!keepIds || !keepIds.has(id) || !clone.isConnected) {
                clone.remove();
                draftClones.delete(id);
            }
        }
    }

    function needsRootOverlayClone(src, hostRoot) {
        const lin = cumulativeLinear2D(src);
        if (!lin) return false;
        const [a, b, c, d] = lin.cum;
        if (Math.abs(a - 1) > 1e-3 || Math.abs(b) > 1e-3 || Math.abs(c) > 1e-3 || Math.abs(d - 1) > 1e-3) {
            return false;
        }
        for (let anc = src.parentElement; anc && anc !== hostRoot && anc !== document.body && anc !== document.documentElement; anc = anc.parentElement) {
            const cs = getComputedStyle(anc);
            if (cs.overflowX !== "visible" || cs.overflowY !== "visible" || cs.clipPath !== "none" || cs.isolation === "isolate") {
                return true;
            }
        }
        return false;
    }

    function ensureDraftClone(id) {
        const existing = draftClones.get(id);
        if (existing && existing.isConnected) return existing;
        const src = document.querySelector(layerSelector(id));
        if (!src || !src.parentNode) return null;
        const clone = src.cloneNode(true);
        const cs = src instanceof Element ? getComputedStyle(src) : null;
        const srcRect = src.getBoundingClientRect();
        for (const attr of ["id", "data-d", "data-desegnos-id"]) {
            clone.removeAttribute(attr);
            for (const desc of clone.querySelectorAll(`[${attr}]`)) desc.removeAttribute(attr);
        }
        clone.setAttribute("data-desegnos-draft-copy", id);
        if (clone instanceof HTMLElement && cs && srcRect.width > 0 && srcRect.height > 0) {
            Object.assign(clone.style, {
                boxSizing: "border-box",
                width: `${srcRect.width}px`,
                height: `${srcRect.height}px`,
                minWidth: "0",
                maxWidth: "none",
                minHeight: "0",
                maxHeight: "none",
                backgroundColor: cs.backgroundColor,
                backgroundImage: cs.backgroundImage,
                borderRadius: cs.borderRadius,
                borderTop: `${cs.borderTopWidth} ${cs.borderTopStyle} ${cs.borderTopColor}`,
                borderRight: `${cs.borderRightWidth} ${cs.borderRightStyle} ${cs.borderRightColor}`,
                borderBottom: `${cs.borderBottomWidth} ${cs.borderBottomStyle} ${cs.borderBottomColor}`,
                borderLeft: `${cs.borderLeftWidth} ${cs.borderLeftStyle} ${cs.borderLeftColor}`,
                boxShadow: cs.boxShadow,
                opacity: cs.opacity,
            });
        }
        const hostRoot = document.querySelector(".desegnos-page") || document.body;
        if (clone instanceof HTMLElement && hostRoot && needsRootOverlayClone(src, hostRoot)) {
            const hostCs = getComputedStyle(hostRoot);
            let originX = 0, originY = 0;
            if (hostCs.position !== "static") {
                const hostRect = hostRoot.getBoundingClientRect();
                originX = hostRect.left + (parseFloat(hostCs.borderLeftWidth) || 0) - (hostRoot.scrollLeft || 0);
                originY = hostRect.top + (parseFloat(hostCs.borderTopWidth) || 0) - (hostRoot.scrollTop || 0);
            }
            Object.assign(clone.style, {
                position: "absolute",
                left: `${round4(srcRect.left - originX)}px`,
                top: `${round4(srcRect.top - originY)}px`,
                right: "auto",
                bottom: "auto",
                margin: "0",
                zIndex: "2147483646",
            });
            clone.dataset.desegnosRootClone = "1";
            hostRoot.append(clone);
        } else {
            src.after(clone);
        }
        draftClones.set(id, clone);
        return clone;
    }

    function patch_preview_css(css) {
        const marker = "/* desegnos-interaction-preview */";
        const endMarker = "/* desegnos-interaction-preview-end */";
        const end = css?.startsWith(marker) ? css.indexOf(endMarker) : -1;
        if (end !== -1) {
            if (!interactionPreviewStyle) {
                interactionPreviewStyle = document.createElement("style");
                interactionPreviewStyle.id = "desegnos-interaction-preview-style";
                document.head.prepend(interactionPreviewStyle);
            }
            const interactionCss = css.slice(marker.length, end);
            if (interactionPreviewStyle.textContent !== interactionCss) {
                interactionPreviewStyle.textContent = interactionCss;
            }
            css = css.slice(end + endMarker.length).trim();
        } else {
            interactionPreviewStyle?.remove();
            interactionPreviewStyle = undefined;
        }
        if (!css) {
            if (previewStyle?.textContent) previewStyle.textContent = "";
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

    let tintPreviewDefs, tintPreviewStyle;
    const tintPreviewMatrices = new Map();
    function patch_tint_preview(previews) {
        if (!previews.length) {
            tintPreviewStyle?.remove();
            tintPreviewDefs?.remove();
            tintPreviewStyle = tintPreviewDefs = undefined;
            tintPreviewMatrices.clear();
            return;
        }
        if (!tintPreviewDefs?.isConnected) {
            tintPreviewMatrices.clear();
            tintPreviewDefs = document.createElementNS("http://www.w3.org/2000/svg", "svg");
            tintPreviewDefs.setAttribute("width", "0");
            tintPreviewDefs.setAttribute("height", "0");
            tintPreviewDefs.setAttribute("aria-hidden", "true");
            tintPreviewDefs.style.cssText = "position:absolute;pointer-events:none";
            document.documentElement.append(tintPreviewDefs);
        }
        if (!tintPreviewStyle?.isConnected) {
            tintPreviewStyle = document.createElement("style");
            document.head.prepend(tintPreviewStyle);
        }
        const desired = new Set();
        const rules = [];
        for (const item of previews) {
            if (typeof item.id !== "string" || !/^[0-9a-f-]{36}$/.test(item.id)) continue;
            if (item.matrix !== null && typeof item.matrix === "string") {
                desired.add(item.id);
                let matrix = tintPreviewMatrices.get(item.id);
                if (!matrix) {
                    const filter = document.createElementNS("http://www.w3.org/2000/svg", "filter");
                    filter.id = "desegnos-preview-tint-" + item.id;
                    for (const [key, val] of Object.entries({
                        x:"0%", y:"0%", width:"100%", height:"100%", "color-interpolation-filters":"sRGB"
                    })) filter.setAttribute(key, val);
                    matrix = document.createElementNS("http://www.w3.org/2000/svg", "feColorMatrix");
                    matrix.setAttribute("type", "matrix");
                    filter.append(matrix);
                    tintPreviewDefs.append(filter);
                    tintPreviewMatrices.set(item.id, matrix);
                }
                if (matrix.getAttribute("values") !== item.matrix) matrix.setAttribute("values", item.matrix);
            }
            const child = "> :is(button, a, input, select, textarea):only-child";
            const selectors = ["data-d", "data-desegnos-id"].flatMap(attr => {
                const layer = `[${attr}="${item.id}"]`;
                return [`${layer}:not(:has(${child}))`, `${layer} ${child}`];
            });
            rules.push(`${selectors.join(",")}{filter:${item.filter}!important;}`);
        }
        for (const [id, matrix] of tintPreviewMatrices) {
            if (!desired.has(id)) {
                matrix.parentNode.remove();
                tintPreviewMatrices.delete(id);
            }
        }
        const css = "@layer desegnos-canvas-tint-preview {\n" + rules.join("\n") + "\n}";
        if (tintPreviewStyle.textContent !== css) tintPreviewStyle.textContent = css;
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
        const collect = source => {
            const groups = new Map();
            let anchor = null;
            for (const node of [...source.children].reverse()) {
                const link = resolveLink(node);
                if (link) anchor = link;
                else if (node.localName === "style" && node !== draftStyle && node !== canvasStyle
                    && node !== previewStyle && node !== interactionPreviewStyle && node !== tintPreviewStyle
                    && node.id !== "desegnos-canvas-style" && node.id !== "desegnos-preview-style"
                    && node.id !== "desegnos-interaction-preview-style"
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

    function sync_attributes(liveEl, nextEl) {
        for (const attr of [...liveEl.attributes]) {
            if (!nextEl.hasAttribute(attr.name)) liveEl.removeAttribute(attr.name);
        }
        for (const attr of nextEl.attributes) {
            if (liveEl.getAttribute(attr.name) !== attr.value) {
                liveEl.setAttribute(attr.name, attr.value);
            }
        }
    }

    function morph_children(liveParent, nextParent) {
        const nodeHook = node => node.nodeType === Node.ELEMENT_NODE
            && (node.getAttribute("data-d") || node.getAttribute("data-desegnos-id"));
        for (const draftClone of [...liveParent.children]) {
            if (draftClone.hasAttribute("data-desegnos-draft-copy")) draftClone.remove();
        }
        const keyed = new Map();
        const unkeyed = [];
        for (const child of liveParent.childNodes) {
            if (child.nodeType === Node.ELEMENT_NODE) {
                const k = nodeHook(child);
                if (k && !keyed.has(k)) keyed.set(k, child);
                else unkeyed.push(child);
            }
        }
        const used = new Set();
        let cursor = liveParent.firstChild;
        const advancePast = target => {
            if (cursor === target) cursor = cursor.nextSibling;
            else liveParent.insertBefore(target, cursor);
        };
        for (const incoming of nextParent.childNodes) {
            if (incoming.nodeType === Node.ELEMENT_NODE) {
                const k = nodeHook(incoming);
                let match = k ? keyed.get(k) : null;
                if (match && (used.has(match) || match.localName !== incoming.localName || match.namespaceURI !== incoming.namespaceURI)) {
                    match = null;
                }
                if (!match && !k) {
                    const inId = incoming.getAttribute("id");
                    const inCls = incoming.getAttribute("class");
                    match = unkeyed.find(cand => !used.has(cand)
                        && cand.localName === incoming.localName
                        && cand.namespaceURI === incoming.namespaceURI
                        && cand.getAttribute("id") === inId
                        && cand.getAttribute("class") === inCls)
                        || unkeyed.find(cand => !used.has(cand)
                            && cand.localName === incoming.localName
                            && cand.namespaceURI === incoming.namespaceURI);
                }
                if (match) {
                    used.add(match);
                    if (match instanceof SVGElement) {
                        if (!match.isEqualNode(incoming)) {
                            const imported = document.importNode(incoming, true);
                            advancePast(match);
                            match.replaceWith(imported);
                            continue;
                        }
                        advancePast(match);
                    } else {
                        advancePast(match);
                        if (!match.isEqualNode(incoming)) {
                            sync_attributes(match, incoming);
                            morph_children(match, incoming);
                        }
                    }
                } else {
                    liveParent.insertBefore(document.importNode(incoming, true), cursor);
                }
            } else if (incoming.nodeType === Node.TEXT_NODE) {
                if (cursor && cursor.nodeType === Node.TEXT_NODE) {
                    if (cursor.nodeValue !== incoming.nodeValue) cursor.nodeValue = incoming.nodeValue;
                    cursor = cursor.nextSibling;
                } else {
                    liveParent.insertBefore(document.createTextNode(incoming.nodeValue), cursor);
                }
            } else if (incoming.nodeType === Node.COMMENT_NODE) {
                if (cursor && cursor.nodeType === Node.COMMENT_NODE) {
                    if (cursor.nodeValue !== incoming.nodeValue) cursor.nodeValue = incoming.nodeValue;
                    cursor = cursor.nextSibling;
                } else {
                    liveParent.insertBefore(document.createComment(incoming.nodeValue), cursor);
                }
            }
        }
        while (cursor) {
            const next = cursor.nextSibling;
            cursor.remove();
            cursor = next;
        }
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
            morph_children(document.body, next.body);
        } else if (!patchBody) {
            const current = tintDefs(document.body);
            const updated = tintDefs(next.body);
            if (updated && !current) document.body.append(updated);
            else if (!updated) current?.remove();
            else if (!current.isEqualNode(updated)) current.replaceWith(updated);
        }
    }

    const layerHook = "[data-d]:not(.desegnos-page),[data-desegnos-id]:not(.desegnos-page)";
    const maskSource = node => !!node?.closest("[data-d-mask]>[data-d-mask-source]");
    const layerId = node => node.getAttribute("data-d") || node.getAttribute("data-desegnos-id");
    const layerSelector = id => `[data-d="${id}"],[data-desegnos-id="${id}"]`;

    const compoundPaintHit = (node,el) => !node.hasAttribute("data-d-compound") || el instanceof SVGGeometryElement || el instanceof SVGUseElement;
    function passiveLayerAt(node, x, y) {
        if (!node || node.hasAttribute("data-d-compound") || maskSource(node) || ![...node.getClientRects()].some(rect =>
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        )) return false;
        return getComputedStyle(node).pointerEvents === "none"
            && node.checkVisibility({opacityProperty: true, visibilityProperty: true});
    }

    function isPageRootOrShell(el) {
        return !el || el === document.documentElement || el === document.body
            || el.classList?.contains("desegnos-page")
            || el.classList?.contains("desegnos-viewport")
            || !!el.closest?.("svg[data-desegnos-tint-defs],svg[data-d-vector-clip],[data-desegnos-draft-copy]");
    }

    function bodyElementPath(el) {
        if (!document.body || !document.body.contains(el) || isPageRootOrShell(el)) return null;
        const path = [];
        for (let cur = el; cur && cur !== document.body; cur = cur.parentElement) {
            const parent = cur.parentElement;
            if (!parent) return null;
            const kids = parent === document.body
                ? [...parent.children].filter(c => !c.hasAttribute("data-desegnos-tint-defs") && !c.hasAttribute("data-d-vector-clip") && !c.hasAttribute("data-desegnos-draft-copy"))
                : [...parent.children].filter(c => !c.hasAttribute("data-desegnos-draft-copy"));
            const idx = kids.indexOf(cur);
            if (idx < 0) return null;
            path.push(idx);
            if (path.length > 64) return null;
        }
        path.reverse();
        return path.length ? path : null;
    }

    function stackingRankWithin(node, sc) {
        let outermostContext = null;
        let positionedAncestor = null;
        for (let cur = node; cur && cur !== sc; cur = cur.parentElement) {
            const cs = getComputedStyle(cur);
            if (establishesStackingContext(cur, cs)) outermostContext = cur;
            const parentCs = cur.parentElement && getComputedStyle(cur.parentElement);
            const flexOrGridItem = cur.parentElement === sc && parentCs && (parentCs.display.includes("flex") || parentCs.display.includes("grid"));
            if (cs.position !== "static" || flexOrGridItem) positionedAncestor = cur;
        }
        if (outermostContext) {
            const z = paintLevel(getComputedStyle(outermostContext));
            const tier = z < 0 ? -1 : (z > 0 ? 2 : 1);
            return {tier, z, anchor: outermostContext};
        }
        if (positionedAncestor) {
            return {tier: 1, z: 0, anchor: positionedAncestor};
        }
        return {tier: 0, z: 0, anchor: node};
    }

    function paintOrderComparison(a, b) {
        if (a === b) return 0;
        if (b.contains(a)) return descendantPaintComparison(a, b);
        if (a.contains(b)) return -descendantPaintComparison(b, a);
        let sc = a.parentElement;
        while (sc && (!sc.contains(b) || !establishesStackingContext(sc))) {
            if (!sc.parentElement) break;
            sc = sc.parentElement;
        }
        if (!sc) sc = document.documentElement;
        const ra = stackingRankWithin(a, sc);
        const rb = stackingRankWithin(b, sc);
        if (ra.tier !== rb.tier) return Math.sign(ra.tier - rb.tier);
        if (ra.z !== rb.z) return Math.sign(ra.z - rb.z);
        const p = ra.anchor.parentElement;
        if (p && p === rb.anchor.parentElement) {
            const pcs = getComputedStyle(p);
            if (pcs.display.includes("flex") || pcs.display.includes("grid")) {
                const oa = Number(getComputedStyle(ra.anchor).order) || 0;
                const ob = Number(getComputedStyle(rb.anchor).order) || 0;
                if (oa !== ob) return Math.sign(oa - ob);
            }
        }
        return a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
    }

    function pickLayers(x, y, selected, deep = false) {
        const orderedIds = [];
        const seen = new Set();
        const pushId = id => {
            if (id && !seen.has(id) && orderedIds.length < 24) {
                seen.add(id);
                orderedIds.push(id);
            }
        };
        let passive = false;
        const selectedNode = selected ? document.querySelector(layerSelector(selected)) : null;
        if (selected && passiveLayerAt(selectedNode, x, y)) {
            pushId(selected);
            passive = true;
        }
        const nativeElements = document.elementsFromPoint(x, y);
        let topPaintedEl = null;
        const nativeNodes = [];
        for (const element of nativeElements) {
            if (element.hasAttribute?.("data-desegnos-draft-copy") || element.closest?.("[data-desegnos-draft-copy]") || maskSource(element)) {
                continue;
            }
            if (!topPaintedEl) topPaintedEl = element;
            const node = element.closest(layerHook);
            if (node && compoundPaintHit(node, element) && (!deep || node.checkVisibility({opacityProperty: true, visibilityProperty: true}))) {
                nativeNodes.push(node);
            }
        }
        let unhooked = null;
        if (topPaintedEl && !isPageRootOrShell(topPaintedEl) && !topPaintedEl.closest(layerHook)) {
            unhooked = bodyElementPath(topPaintedEl);
        }
        const topCompareTarget = (unhooked ? topPaintedEl : null) || nativeNodes[0] || null;
        const passiveHits = [];
        const allHooks = document.querySelectorAll(layerHook);
        for (let i = allHooks.length - 1; i >= 0; i--) {
            const node = allHooks[i];
            if (!passiveLayerAt(node, x, y)) continue;
            if (!topCompareTarget || paintOrderComparison(node, topCompareTarget) > 0) {
                passiveHits.push(node);
            }
        }
        passiveHits.sort((a, b) => paintOrderComparison(b, a));
        if (passiveHits.length) {
            unhooked = null;
            if (!orderedIds.length) passive = true;
            for (const node of passiveHits) pushId(layerId(node));
        }
        for (const node of nativeNodes) pushId(layerId(node));
        if (!orderedIds.length) {
            for (let i = allHooks.length - 1; i >= 0 && orderedIds.length < 24; i--) {
                if (passiveLayerAt(allHooks[i], x, y)) {
                    pushId(layerId(allHooks[i]));
                    passive = true;
                }
            }
        }
        return {ids: orderedIds.slice(0, 24), passive, unhooked};
    }

    function pickLayerStack(x, y) {
        const visible = el => el && !maskSource(el) && el.checkVisibility({
            opacityProperty: true, visibilityProperty: true
        });
        const passive = [...document.querySelectorAll(layerHook)].filter(el =>
            visible(el) && getComputedStyle(el).pointerEvents === "none");
        const oldSheets = [...document.adoptedStyleSheets];
        const hook = el => {
            const id = CSS.escape(layerId(el));
            return `:is([data-d="${id}"],[data-desegnos-id="${id}"]):not(#__desegnos_stack_1):not(#__desegnos_stack_2):not(#__desegnos_stack_3)`;
        };
        try {
            if (passive.length) {
                const sheet = new CSSStyleSheet();
                const svgChildren=passive.filter(el=>el instanceof SVGElement)
                    .map(el=>`${hook(el)} *`);
                sheet.replaceSync(`${passive.map(hook).join(",")}{pointer-events:auto!important}`
                    + (svgChildren.length ? `${svgChildren.join(",")}{pointer-events:visiblePainted!important}` : ""));
                document.adoptedStyleSheets = [...oldSheets, sheet];
                const proxies = [];
                for (const el of passive) {
                    const cs=getComputedStyle(el);
                    if (cs.pointerEvents !== "none" || ![...el.getClientRects()].some(r=>
                        x>=r.left && x<r.right && y>=r.top && y<r.bottom)) continue;
                    if (!(el instanceof HTMLElement) || !el.offsetWidth || !el.offsetHeight) continue;
                    const positioned = cs.position !== "static" || cs.transform !== "none"
                        || cs.rotate !== "none" || cs.scale !== "none" || cs.translate !== "none"
                        || cs.filter !== "none" || cs.perspective !== "none"
                        || cs.contain.includes("layout") || cs.contain.includes("paint")
                        || cs.containerType !== "normal";
                    const left=positioned ? -(parseFloat(cs.borderLeftWidth)||0) : el.offsetLeft;
                    const top=positioned ? -(parseFloat(cs.borderTopWidth)||0) : el.offsetTop;
                    const before=getComputedStyle(el,"::before").content;
                    const pseudo=(before==="none" || before==="normal") ? "::before" : "::after";
                    proxies.push(`${hook(el)}${pseudo}{content:""!important;display:block!important;position:absolute!important;left:${left}px!important;top:${top}px!important;right:auto!important;bottom:auto!important;width:${el.offsetWidth}px!important;height:${el.offsetHeight}px!important;box-sizing:border-box!important;margin:0!important;padding:0!important;border:0!important;border-radius:inherit!important;opacity:0!important;background:transparent!important;pointer-events:auto!important;transform:none!important;rotate:none!important;scale:none!important;translate:none!important;clip-path:none!important;mask:none!important;filter:none!important;animation:none!important;transition:none!important;z-index:auto!important}`);
                }
                if (proxies.length) {
                    const proxySheet=new CSSStyleSheet();
                    proxySheet.replaceSync(proxies.join("\n"));
                    document.adoptedStyleSheets=[...oldSheets,sheet,proxySheet];
                }
            }
            const nativeHits=document.elementsFromPoint(x,y);
            const ids=[], owners=new Map();
            for (const el of nativeHits) {
                const node=el.closest(layerHook), id=node&&layerId(node);
                if (id && compoundPaintHit(node,el) && !maskSource(el) && visible(node) && !owners.has(id)) {
                    owners.set(id,{owner:node,layer:node});
                    ids.push(id);
                }
            }
            for (const el of passive) {
                const id=layerId(el);
                if (!id || owners.has(id) || getComputedStyle(el).pointerEvents!=="none") continue;
                if (el instanceof HTMLElement && /^(IMG|VIDEO|CANVAS|IFRAME|INPUT|OBJECT|EMBED)$/.test(el.tagName)) {
                    const probe=layerStackProxy(el,x,y,nativeHits);
                    if (probe) insertProxyHit(ids,owners,id,el,el,probe);
                } else if (el instanceof SVGGeometryElement) {
                    const root=svgPaintOwner(el,x,y);
                    if (root) {
                        const probe=layerStackProxy(root,x,y,nativeHits);
                        if (probe) insertProxyHit(ids,owners,id,root,el,probe);
                    }
                }
            }
            return ids.slice(0,2048);
        } finally {
            document.adoptedStyleSheets = oldSheets;
        }
    }

    function selectorForNode(el) {
        const parts=[];
        for (let node=el;node && node!==document.documentElement;node=node.parentElement) {
            if (!node.parentElement) return null;
            parts.unshift(`:nth-child(${[...node.parentElement.children].indexOf(node)+1})`);
        }
        return ":root" + (parts.length ? ">" + parts.join(">") : "")
            + ":not(#__desegnos_stack_a):not(#__desegnos_stack_b):not(#__desegnos_stack_c)";
    }

    function layerStackProxy(el,x,y,nativeHits) {
        const rect=el.getBoundingClientRect();
        if (x<rect.left || x>=rect.right || y<rect.top || y>=rect.bottom) return null;
        const parent=el.parentElement, selector=parent&&selectorForNode(parent);
        if (!selector || !(parent instanceof HTMLElement)) return null;
        const cs=getComputedStyle(el);
        const width=el.offsetWidth || parseFloat(cs.width) || rect.width;
        const height=el.offsetHeight || parseFloat(cs.height) || rect.height;
        const left=Number.isFinite(el.offsetLeft)?el.offsetLeft:parseFloat(cs.left);
        const top=Number.isFinite(el.offsetTop)?el.offsetTop:parseFloat(cs.top);
        if (![left,top,width,height].every(Number.isFinite)||width<=0||height<=0) return null;
        const old=[...document.adoptedStyleSheets];
        const before=getComputedStyle(parent,"::before").content;
        const pseudo=before==="none"||before==="normal"?"::before":"::after";
        const other=pseudo==="::before"?"::after":"::before";
        const preserve=[];
        for (const n of nativeHits) {
            if (n===parent || !parent.contains(n)) continue;
            const path=selectorForNode(n), ns=getComputedStyle(n);
            if (path && ns.pointerEvents!=="none") preserve.push(`${path}{pointer-events:${ns.pointerEvents}!important;visibility:${ns.visibility}!important}`);
        }
        const sheet=new CSSStyleSheet();
        sheet.replaceSync(`${selector}{pointer-events:none!important}
            ${selector}${other}{pointer-events:none!important}
            ${preserve.join("\n")}
            ${selector}${pseudo}{content:""!important;display:block!important;position:${cs.position==="fixed"?"fixed":"absolute"}!important;
            left:${left}px!important;top:${top}px!important;right:auto!important;bottom:auto!important;
            width:${width}px!important;height:${height}px!important;box-sizing:border-box!important;
            margin:0!important;padding:0!important;border:0!important;opacity:0!important;background:transparent!important;
            pointer-events:auto!important;visibility:visible!important;transform:${cs.transform}!important;transform-origin:${cs.transformOrigin}!important;
            rotate:${cs.rotate}!important;scale:${cs.scale}!important;translate:${cs.translate}!important;
            clip-path:${cs.clipPath}!important;border-radius:${cs.borderRadius}!important;
            mask:none!important;filter:none!important;animation:none!important;transition:none!important;z-index:${cs.zIndex}!important}`);
        try {
            document.adoptedStyleSheets=[...old,sheet];
            if (getComputedStyle(parent).pointerEvents!=="none") {
                const suppress=new CSSStyleSheet();
                suppress.replaceSync(`${selector}{visibility:hidden!important}`);
                document.adoptedStyleSheets=[...old,sheet,suppress];
                if(getComputedStyle(parent).visibility!=="hidden") return null;
            }
            const hits=document.elementsFromPoint(x,y);
            return hits.includes(parent)?{hits,marker:parent}:null;
        } finally {document.adoptedStyleSheets=old;}
    }

    const paintLevel=cs=>cs.zIndex==="auto"?0:(Number(cs.zIndex)||0);
    function establishesStackingContext(node,cs=getComputedStyle(node)) {
        const parent=node.parentElement&&getComputedStyle(node.parentElement);
        const flexOrGrid=parent&&(parent.display.includes("flex")||parent.display.includes("grid"));
        return node===document.documentElement||cs.position==="fixed"||cs.position==="sticky"||
            cs.zIndex!=="auto"&&(cs.position!=="static"||flexOrGrid)||
            cs.transform!=="none"||cs.rotate!=="none"||cs.scale!=="none"||cs.translate!=="none"||
            Number(cs.opacity)<1||cs.isolation==="isolate"||cs.filter!=="none"||
            cs.perspective!=="none"||cs.mixBlendMode!=="normal"||cs.clipPath!=="none"||
            cs.maskImage!=="none"||cs.contain.includes("layout")||cs.contain.includes("paint")||
            cs.containerType!=="normal"||cs.willChange.split(",").some(p=>
                ["opacity","transform","scale","rotate","translate","filter","perspective","clip-path","mask"].includes(p.trim()));
    }

    function descendantPaintComparison(descendant,ancestor) {
        let outermost=null;
        for(let n=descendant;n&&n!==ancestor;n=n.parentElement) {
            if(establishesStackingContext(n)) outermost=n;
        }
        return outermost && paintLevel(getComputedStyle(outermost))<0
            && !establishesStackingContext(ancestor) ? -1:1;
    }

    function siblingPaintComparison(a,b) {
        if (a===b) return 0;
        if(b.contains(a)) return descendantPaintComparison(a,b);
        if(a.contains(b)) return -descendantPaintComparison(b,a);
        let common=a.parentElement;
        while (common && !common.contains(b)) common=common.parentElement;
        if (!common) return 0;
        let aa=a, bb=b;
        while (aa.parentElement && aa.parentElement!==common) aa=aa.parentElement;
        while (bb.parentElement && bb.parentElement!==common) bb=bb.parentElement;
        if (aa===bb) return 0;
        const ca=getComputedStyle(aa),cb=getComputedStyle(bb),parent=getComputedStyle(common);
        const flexOrGrid=parent.display.includes("flex")||parent.display.includes("grid");
        if (aa!==a && !establishesStackingContext(aa,ca) ||
            bb!==b && !establishesStackingContext(bb,cb)) return 0;
        if ((ca.position==="static")!==(cb.position==="static") && !flexOrGrid) return 0;
        if (paintLevel(ca)!==paintLevel(cb)) return Math.sign(paintLevel(ca)-paintLevel(cb));
        if (flexOrGrid && Number(ca.order)!==Number(cb.order)) return Math.sign(Number(ca.order)-Number(cb.order));
        return aa.compareDocumentPosition(bb)&Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
    }

    function insertProxyHit(ids,owners,id,owner,layer,probe) {
        const marker=probe.hits.indexOf(probe.marker);
        const hitId=n=>n.closest(layerHook)&&layerId(n.closest(layerHook));
        const above=new Set(probe.hits.slice(0,marker).map(hitId));
        const below=new Set(probe.hits.slice(marker+1).map(hitId));
        let index=ids.findIndex(other=>below.has(other));
        if(index<0) index=ids.length;
        let minimum=0,maximum=ids.length;
        for(let i=0;i<ids.length;i++){
            const other=owners.get(ids[i]);
            if(!other) continue;
            let relation=siblingPaintComparison(owner,other.owner);
            if (owner===other.owner && layer!==other.layer)
                relation=layer.compareDocumentPosition(other.layer)&Node.DOCUMENT_POSITION_FOLLOWING?-1:1;
            if (relation>0) maximum=Math.min(maximum,i);
            else if (relation<0) minimum=Math.max(minimum,i+1);
            else if (above.has(ids[i])) minimum=Math.max(minimum,i+1);
        }
        if(minimum<=maximum) index=Math.max(minimum,Math.min(maximum,index));
        ids.splice(index,0,id);owners.set(id,{owner,layer});
    }

    function svgClipHitByBrowser(node,x,y) {
        const selector=selectorForNode(node);
        if(!selector) return null;
        const old=[...document.adoptedStyleSheets];
        const sheet=new CSSStyleSheet();
        sheet.replaceSync(`${selector}{pointer-events:bounding-box!important}`);
        try {
            document.adoptedStyleSheets=[...old,sheet];
            if(getComputedStyle(node).pointerEvents!=="bounding-box") return null;
            return document.elementsFromPoint(x,y).includes(node);
        } finally {document.adoptedStyleSheets=old;}
    }

    function svgClipContains(node,clip,screen,seen=new Set()) {
        const match=clip.match(/^url\(["']?([^"')]+)["']?\)$/);
        if(!match) return false;
        const hash=match[1].lastIndexOf("#");
        const def=hash>=0 && document.getElementById(decodeURIComponent(match[1].slice(hash+1)));
        if(!(def instanceof SVGClipPathElement)||seen.has(def)) return false;
        seen.add(def);
        try {
            let point=screen.matrixTransform(node.getScreenCTM().inverse());
            if(def.clipPathUnits.baseVal===2) {
                const box=node.getBBox();
                if(!box.width||!box.height) return false;
                point=new DOMPoint((point.x-box.x)/box.width,(point.y-box.y)/box.height);
            }
            function localPoint(n,pt) {
                let m=new DOMMatrix();
                const list=n.transform?.baseVal;
                if(list) for(let i=0;i<list.numberOfItems;i++) {
                    const t=list.getItem(i).matrix;
                    m=m.multiply(new DOMMatrix([t.a,t.b,t.c,t.d,t.e,t.f]));
                }
                return pt.matrixTransform(m.inverse());
            }
            function contains(n,pt) {
                const style=getComputedStyle(n);
                if(style.display==="none"||style.visibility!=="visible") return false;
                const p=localPoint(n,pt);
                if(n instanceof SVGGeometryElement) {
                    if(n instanceof SVGPathElement && style.clipRule!==style.fillRule) {
                        const ctx=new OffscreenCanvas(1,1).getContext("2d");
                        return ctx.isPointInPath(new Path2D(n.getAttribute("d")||""),p.x,p.y,style.clipRule);
                    }
                    return n.isPointInFill(p);
                }
                return [...n.children].some(child=>contains(child,p));
            }
            return [...def.children].some(n=>contains(n,localPoint(def,point)));
        } finally {seen.delete(def);}
    }

    function svgPaintOwner(el,x,y) {
        const cs=getComputedStyle(el),matrix=el.getScreenCTM();
        if (!matrix) return null;
        let root=el.ownerSVGElement;
        if (!root) return null;
        while(root.ownerSVGElement) root=root.ownerSVGElement;
        try {
            const p=new DOMPoint(x,y).matrixTransform(matrix.inverse());
            if (!((cs.fill!=="none" && Number(cs.fillOpacity)>0 && el.isPointInFill(p))
                || (cs.stroke!=="none" && Number(cs.strokeOpacity)>0 && parseFloat(cs.strokeWidth)>0 && el.isPointInStroke(p)))) return null;
            for(let n=el;n&&n!==root;n=n.parentElement) {
                const clip=getComputedStyle(n).clipPath;
                if (clip!=="none") {
                    const native=svgClipHitByBrowser(n,x,y);
                    if(!(native ?? svgClipContains(n,clip,new DOMPoint(x,y)))) return null;
                }
            }
            return root;
        } catch {return null;}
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
            if (ancestor) continue;
            const lengths = getComputedStyle(node).translate.split(/\s+(?![^()]*\))/);
            const x = lengths[0] === "none" ? "0px" : lengths[0];
            const y = lengths[1] ?? "0px";
            const z = lengths[2];
            targets.push({key, x, y, z});
        }
        draftMovements.set(id, targets);
        return targets;
    }

    function baseTransformFor(id) {
        if (draftTransforms.has(id)) return draftTransforms.get(id);
        const node = document.querySelector(layerSelector(id));
        const t = node ? getComputedStyle(node).transform : "none";
        const base = t && t !== "none" ? t : "";
        draftTransforms.set(id, base);
        return base;
    }

    function drawDraft() {
        renderDraft = 0;
        const activeCopies = new Set(draft.filter(d => d.copy).map(d => d.id));
        clearDraftClones(activeCopies);
        if (!draft.length) {
            draftMovements.clear();
            draftTransforms.clear();
        }
        if (!draftStyle && draft.length) {
            draftStyle = document.createElement("style");
            document.head.append(draftStyle);
        }
        if (!draftStyle) return;
        const css = draft.flatMap(({id, dx, dy, width, height, order, matrix, compose, copy, children_to_move}) => {
            if (copy) {
                const targets = moveTargets(id, []);
                const clone = ensureDraftClone(id);
                if (!clone || !targets.length) return [];
                if (clone.dataset.desegnosRootClone === "1") {
                    return `[data-desegnos-draft-copy="${CSS.escape(id)}"]{pointer-events:none!important;translate:${dx}px ${dy}px!important;}`;
                }
                const {x, y, z} = targets[0];
                return `[data-desegnos-draft-copy="${CSS.escape(id)}"]{pointer-events:none!important;translate:calc(${x} + ${dx}px) calc(${y} + ${dy}px)${z ? " " + z : ""}!important;}`;
            }
            const selector = layerSelector(id);
            if (matrix) {
                if (compose) {
                    const base = baseTransformFor(id);
                    return `${selector}{transform:${base ? base + " " : ""}${matrix}!important;}`;
                }
                return `${selector}{transform:${matrix}!important;transform-origin:center!important;}`;
            }
            if (order !== null) return `${selector}{order:${order}!important;}`;
            return moveTargets(id, children_to_move).map(({key, x, y, z}) =>
                `${layerSelector(key)}{translate:calc(${x} + ${dx}px) calc(${y} + ${dy}px)${z ? " " + z : ""}!important;`
                + (width === null || key !== id ? "" : `box-sizing:border-box!important;width:${width}px!important;height:${height}px!important;min-width:0!important;max-width:none!important;min-height:0!important;max-height:none!important;`)
                + "}");
        }).join("\n");
        if (draftStyle.textContent !== css) draftStyle.textContent = css;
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
            watchInspectedStyles(data.inspect, data.ids, editor, data.measureContainers === true, Array.isArray(data.palette)?data.palette:[]);
            return;
        }
        if (Object.hasOwn(data, "inlineEdit")) {
            if (data.inlineEdit === "start" && typeof data.id === "string") {
                startInlineEdit(data.id, data.rich);
            } else if (data.inlineEdit === "commit" || data.inlineEdit === "cancel") {
                finishInlineEdit(data.inlineEdit==="commit",data.exitPoint);
            }
            return;
        }
        if (Object.hasOwn(data, "inlineFormatAction")) {
            formatInline(data.inlineFormatAction, data.value);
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
            if (data.stack === true) {
                const ids = pickLayerStack(data.x, data.y);
                reply({hit: {request: data.request, ids, stack: true, rev: currentRev}}, editor);
            } else {
                const {ids, passive, unhooked} = pickLayers(data.x, data.y, data.selected, data.deep === true);
                reply({hit: {request: data.request, ids, passive, unhooked, rev: currentRev}}, editor);
            }
            return;
        }
        if (Array.isArray(data.draft) || Object.hasOwn(data, "previewCss") || Array.isArray(data.tintPreview)) {
            const hadDraft = draft.length > 0;
            if (Array.isArray(data.draft)) {
                draft = data.draft;
                if (renderDraft) {
                    nativeCancelRaf(renderDraft);
                    renderDraft = 0;
                }
                if (hadDraft || draft.length) drawDraft();
            }
            if (Object.hasOwn(data, "previewCss")) patch_preview_css(data.previewCss);
            if (Array.isArray(data.tintPreview)) patch_tint_preview(data.tintPreview);
            if (hadDraft && !draft.length) postLiveRects(true);
            return;
        }
        if (data.scope && typeof data.scope === "object") {
            if (Number.isSafeInteger(data.scope.rev)) currentRev = data.scope.rev;
            if (typeof data.scope.pageId === "string") currentPageId = data.scope.pageId;
            if (typeof data.scope.sizeId === "string") currentSizeId = data.scope.sizeId;
            postLiveRects(true);
            return;
        }
        const {css, html, patchBody, textPatches, clearDraft, rev, pageId, sizeId,playMutation,playMarkup} = data;
        if(playMutation)restorePlayMutation();
        if (Number.isSafeInteger(rev)) currentRev = rev;
        if (typeof pageId === "string") currentPageId = pageId;
        if (typeof sizeId === "string") currentSizeId = sizeId;
        if (draftStyle) draftStyle.textContent = "";
        clearDraftClones();
        draftMovements.clear();
        draftTransforms.clear();
        if (css !== null) patch_css(css);
        if (html !== null) patch_html(html, patchBody, textPatches);
        if(playMarkup){
            for(const entry of playMarkup.attrs){
                const node=playNode(entry.id);if(!node)continue;
                for(const change of entry.attrs){
                    if(change.name==="display"){
                        if(change.value)node.style.setProperty("display",change.value,change.priority);
                        else node.style.removeProperty("display");
                    }else if(change.value===null)node.removeAttribute(change.name);
                    else node.setAttribute(change.name,change.value);
                }
            }
            const links=[...document.head.querySelectorAll("link[rel~=stylesheet]")];
            for(const href of playMarkup.oldLinks){
                if(!playMarkup.links.includes(href))links.find(l=>l.getAttribute("href")===href)?.remove();
            }
            for(const href of [...playMarkup.links].reverse()){
                if(links.some(l=>l.getAttribute("href")===href))continue;
                const link=document.createElement("link");link.rel="stylesheet";link.crossOrigin="anonymous";link.href=href;
                const anchor=[...document.head.children].find(n=>n.matches("link[rel~=stylesheet],style")&&!n.hasAttribute("data-desegnos-canvas-scrollbar"));
                document.head.insertBefore(link,anchor??overlayStyle());
            }
        }
        if(playMutation)applyPlayMutation(playMutation);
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
    function inlineRange() {
        const edit=inlineEdit, sel=window.getSelection();
        if(!edit||typeof edit.rich!=="string"||!sel.rangeCount||!edit.el.contains(sel.anchorNode)||!edit.el.contains(sel.focusNode)) return null;
        const range=sel.getRangeAt(0);
        const prefix=document.createRange();
        prefix.selectNodeContents(edit.el);
        prefix.setEnd(range.startContainer,range.startOffset);
        const start=prefix.toString().length;
        prefix.setEnd(range.endContainer,range.endOffset);
        return {start,end:prefix.toString().length,range};
    }
    function inlineRestoreRange(edit, offsets) {
        if(!offsets) return;
        const nodes=document.createTreeWalker(edit.el,NodeFilter.SHOW_TEXT);
        const range=document.createRange();
        let total=0, start=null, end=null, n;
        while(n=nodes.nextNode()) {
            if(start===null&&offsets.start<=total+n.length) start=[n,Math.max(0,offsets.start-total)];
            if(end===null&&offsets.end<=total+n.length) end=[n,Math.max(0,offsets.end-total)];
            total+=n.length;
        }
        range.selectNodeContents(edit.el);
        if(start && end) {range.setStart(...start);range.setEnd(...end);}
        else range.collapse(false);
        edit.el.focus({preventScroll:true});
        const sel=window.getSelection();
        sel.removeAllRanges();sel.addRange(range);
    }
    function inlineRuns(el) {
        const runs=[];
        let offset=0;
        function emit(node,chain) {
            if(node.nodeType===Node.TEXT_NODE) {
                if(!node.data.length) return;
                const cs=getComputedStyle(node.parentElement);
                let underline=false;
                for(let n=node.parentElement;n;n=n.parentElement) {
                    if(getComputedStyle(n).textDecorationLine.includes("underline")){underline=true;break;}
                }
                runs.push({text:node.data, start:offset,end:offset+node.data.length,chain,
                    bold:Number(cs.fontWeight)>=600, italic:cs.fontStyle!=="normal", underline});
                offset+=node.data.length;
                return;
            }
            if(node.nodeType!==Node.ELEMENT_NODE) return;
            const tag=node.localName;
            if(tag==="br") {runs.push({br:true,start:offset,end:offset,chain,brAttrs:Object.fromEntries([...node.attributes].map(a=>[a.name,a.value]))});return;}
            if(tag==="div"||tag==="p") {
                if(runs.length&&!runs[runs.length-1].br) runs.push({br:true,start:offset,end:offset,chain});
                for(const child of node.childNodes) emit(child,chain);
                return;
            }
            const name=tag==="font"?"span":tag;
            const wrapper={tag:name};
            const attrs={};
            for(const attr of node.attributes) if(attr.name!=="style"&&attr.name!=="href"&&attr.name!=="color") attrs[attr.name]=attr.value;
            if(Object.keys(attrs).length) wrapper.attrs=attrs;
            if(name==="a") wrapper.href=node.getAttribute("href")||"";
            const values={};
            for(const key of ["color","font-weight","font-style","text-decoration","text-decoration-line"]) {
                const value=node.style.getPropertyValue(key);
                if(value) values[key]=value+(node.style.getPropertyPriority(key)==="important"?" !important":"");
            }
            if(tag==="font"&&node.getAttribute("color")) values.color=node.getAttribute("color");
            if(Object.keys(values).length) wrapper.style=values;
            if(name==="span"&&!wrapper.attrs&&!wrapper.style) {for(const child of node.childNodes) emit(child,chain);return;}
            const next=[...chain,wrapper];
            for(const child of node.childNodes) emit(child,next);
        }
        for(const node of el.childNodes) emit(node,[]);
        return runs;
    }
    function inlineBuild(runs) {
        const fragment=document.createDocumentFragment(), stack=[];
        for(const run of runs) {
            if(!run.br&&!run.text) continue;
            const chain=[];
            for(const w of run.chain) {
                const last=chain.at(-1);
                if(w.tag==="span"&&last?.tag==="span"&&!w.attrs&&!last.attrs) {
                    chain[chain.length-1]={tag:"span",style:{...last.style,...w.style}};
                } else chain.push(w);
            }
            let same=0;
            while(same<stack.length&&same<chain.length&&stack[same].key===JSON.stringify(chain[same])) same++;
            stack.length=same;
            for(let i=same;i<chain.length;i++) {
                const w=chain[i],node=document.createElement(w.tag);
                if(w.href) node.setAttribute("href",w.href);
                for(const [key,value] of Object.entries(w.attrs||{})) node.setAttribute(key,value);
                if(w.style) for(const [key,value] of Object.entries(w.style)) node.style.setProperty(key,value.replace(/\s*!important$/i,""),/!important$/i.test(value)?"important":"");
                (stack.at(-1)?.node||fragment).append(node);
                stack.push({key:JSON.stringify(w),node});
            }
            const child=run.br?document.createElement("br"):document.createTextNode(run.text);
            if(run.br) for(const [key,value] of Object.entries(run.brAttrs||{})) child.setAttribute(key,value);
            (stack.at(-1)?.node||fragment).append(child);
        }
        return fragment;
    }
    function richSelectedRuns(edit,r) {
        return inlineRuns(edit.el).filter(run=>!run.br&&run.start<r.end&&run.end>r.start);
    }
    function inlineSelectionReply() {
        const edit=inlineEdit;
        if(typeof edit?.rich!=="string") return;
        const r=inlineRange();
        if(!r||r.start===r.end) {
            if(!edit.panelRange) reply({inlineFormat:{id:edit.id,rect:null}},editor);
            return;
        }
        edit.panelRange={start:r.start,end:r.end};
        const rect=r.range.getBoundingClientRect(), selected=richSelectedRuns(edit,r);
        let inheritedUnderline=false;
        for(let n=edit.el;n;n=n.parentElement) if(getComputedStyle(n).textDecorationLine.includes("underline")) {inheritedUnderline=true;break;}
        const common=key=>{
            const values=selected.map(run=>run.chain.slice().reverse().find(w=>key==="link"?w.tag==="a":w.style?.color));
            const strings=values.map(w=>key==="link"?(w?.href||""):(w?.style?.color||""));
            return strings.every(v=>v===strings[0])?(strings[0]||""):"";
        };
        reply({inlineFormat:{id:edit.id,rect:[rect.x,rect.y,rect.width,rect.height],
            bold:selected.length>0&&selected.every(run=>run.bold),
            italic:selected.length>0&&selected.every(run=>run.italic),
            underline:selected.length>0&&selected.every(run=>run.underline),
            underlineLocked:inheritedUnderline,
            colour:common("colour"),link:common("link")}},editor);
    }
    function inlineRecord(edit,offsets=inlineRange()) {
        const state={html:edit.el.innerHTML,offsets:offsets?{start:offsets.start,end:offsets.end}:null};
        const last=edit.history[edit.historyIndex];
        if(last?.html===state.html) {last.offsets=state.offsets;return;}
        edit.history.splice(edit.historyIndex+1);
        edit.history.push(state);
        if(edit.history.length>150) edit.history.shift();
        edit.historyIndex=edit.history.length-1;
    }
    function inlineHistory(edit,redo) {
        const next=edit.historyIndex+(redo?1:-1);
        if(next<0||next>=edit.history.length) return;
        edit.historyIndex=next;
        const state=edit.history[next];
        edit.el.innerHTML=state.html;
        edit.dirty=true;
        inlineRestoreRange(edit,state.offsets);
        inlineSelectionReply();
    }
    function formatInline(action,value) {
        const edit=inlineEdit;
        if(typeof edit?.rich!=="string") return;
        if(action==="undo"||action==="redo"){inlineHistory(edit,action==="redo");return;}
        const current=inlineRange();
        const r=current&&current.start!==current.end?current:edit.panelRange;
        if(!r||r.start===r.end) return;
        const runs=inlineRuns(edit.el), selected=runs.filter(run=>!run.br&&run.start<r.end&&run.end>r.start);
        if(!selected.length) return;
        const key=action==="colour"?"color":action==="bold"?"font-weight":action==="italic"?"font-style":action==="underline"?"text-decoration":null;
        const tag=action==="bold"?"strong":action==="italic"?"em":action==="underline"?"u":action==="link"?"a":null;
        if(!key&&!tag) return;
        if(action==="colour" && value) {
            if(!CSS.supports("color",value)) return;
            const probe=document.createElement("span");probe.style.color=value;value=probe.style.color;
        }
        if(action==="link" && value && /^(?:javascript|data|vbscript):/i.test(value.trim())) return;
        if(action==="link" && selected.every(run=>(run.chain.find(w=>w.tag==="a")?.href||"")===(value||""))) return;
        if(action==="colour" && selected.every(run=>{
            const colour=run.chain.slice().reverse().find(w=>w.style?.color)?.style.color||"";
            return colour.replace(/\s*!important$/i,"")===(value||"");
        })) return;
        const remove=tag&&action!=="link"?selected.every(run=>run[action]):action==="colour"
            ?!value:!value;
        const root=getComputedStyle(edit.el);
        if(action==="underline"&&remove) {
            for(let n=edit.el;n;n=n.parentElement)
                if(getComputedStyle(n).textDecorationLine.includes("underline")) return;
        }
        inlineRecord(edit,r);
        const parts=[];
        for(const run of runs) {
            if(run.br||run.end<=r.start||run.start>=r.end){parts.push(run);continue;}
            const left=Math.max(0,r.start-run.start),right=Math.min(run.text.length,r.end-run.start);
            if(left>0) parts.push({...run,text:run.text.slice(0,left)});
            const chain=[];
            let existingLink=null;
            for(const w of run.chain) {
                const sameTag=w.tag===tag||(tag==="strong"&&w.tag==="b")||(tag==="em"&&w.tag==="i");
                if(sameTag) {
                    if(action==="link") {
                        existingLink=w;
                        if(!value&&(w.attrs||w.style)) {
                            const attrs={...w.attrs};delete attrs.target;delete attrs.rel;
                            if(Object.keys(attrs).length||w.style) chain.push({tag:"span",...(Object.keys(attrs).length?{attrs}:{}),...(w.style?{style:w.style}:{})});
                        }
                    } else if(w.attrs||w.style) {
                        if(action==="underline"&&remove) {
                            const style={...w.style,"text-decoration":"none !important"};
                            delete style["text-decoration-line"];
                            chain.push({...w,tag:"span",style});
                        } else chain.push(w);
                    }
                    continue;
                }
                if(w.style&&key) {
                    const style={...w.style};
                    delete style[key];
                    if(key==="text-decoration") delete style["text-decoration-line"];
                    const updated={...w};delete updated.style;
                    if(Object.keys(style).length) updated.style=style;
                    if(updated.tag!=="span"||updated.attrs||updated.style) chain.push(updated);
                } else chain.push(w);
            }
            if(action==="underline"&&remove) {
                for(let i=0;i<chain.length;i++) if(chain[i].tag==="a") {
                    chain[i]={...chain[i],style:{...chain[i].style,"text-decoration":"none !important"}};
                }
            }
            if(!remove) {
                if(action==="colour") chain.push({tag:"span",style:{color:value}});
                else if(action==="link") chain.unshift({...existingLink,tag:"a",href:value});
                else if(!(action==="bold"&&Number(root.fontWeight)>=600)&&!(action==="italic"&&root.fontStyle!=="normal")
                    &&!(action==="underline"&&chain.some(w=>w.tag==="a"))
                    &&!chain.some(w=>w.tag===tag||(tag==="strong"&&w.tag==="b")||(tag==="em"&&w.tag==="i"))) chain.push({tag});
            } else if(action==="bold"&&Number(root.fontWeight)>=600) chain.push({tag:"span",style:{"font-weight":"normal"}});
            else if(action==="italic"&&root.fontStyle!=="normal") chain.push({tag:"span",style:{"font-style":"normal"}});
            parts.push({...run,text:run.text.slice(left,right),chain});
            if(right<run.text.length) parts.push({...run,text:run.text.slice(right)});
        }
        edit.el.replaceChildren(inlineBuild(parts));
        if(action==="bold"||action==="italic"||(action==="underline"&&!remove)) {
            const after=inlineRuns(edit.el);
            if(after.some(run=>!run.br&&run.start<r.end&&run.end>r.start&&run[action]===remove)){
                const fallback=after.flatMap(run=>{
                    if(run.br||run.end<=r.start||run.start>=r.end||run[action]!==remove) return [run];
                    const left=Math.max(0,r.start-run.start),right=Math.min(run.text.length,r.end-run.start);
                    const style=action==="bold"?{"font-weight":remove?"normal !important":"bold !important"}:action==="italic"?{"font-style":remove?"normal !important":"italic !important"}:{"text-decoration":"underline !important"};
                    return [
                        {...run,text:run.text.slice(0,left)},
                        {...run,text:run.text.slice(left,right),chain:[...run.chain,{tag:"span",style}]},
                        {...run,text:run.text.slice(right)}
                    ];
                });
                edit.el.replaceChildren(inlineBuild(fallback));
            }
        }
        edit.dirty=true;
        inlineRestoreRange(edit,r);
        inlineRecord(edit,r);
        inlineSelectionReply();
    }

    function finishInlineEdit(commit,exitPoint=null) {
        if (!inlineEdit) return;
        const {el, id, prev, initialText, dirty, onKeyDown, onInput, onBeforeInput, rich} = inlineEdit;
        const exitHits = prev.clampStyle && exitPoint
            && Number.isFinite(exitPoint.x) && Number.isFinite(exitPoint.y)
            ? (() => {
                const pick=pickLayers(exitPoint.x,exitPoint.y,null,exitPoint.deep===true);
                return {passive:pick.passive,hits:pick.ids.flatMap(id=>{
                    const node=document.querySelector(layerSelector(id));
                    if(!node)return [];
                    const rect=node.getBoundingClientRect();
                    if(!(rect.width>0&&rect.height>0))return [];
                    return [{id,node,rx:(exitPoint.x-rect.left)/rect.width,ry:(exitPoint.y-rect.top)/rect.height}];
                })};
            })() : null;
        inlineEdit = null;
        el.removeEventListener("keydown", onKeyDown, true);
        el.removeEventListener("input", onInput, true);
        el.removeEventListener("beforeinput",onBeforeInput,true);
        const text = readInlineText(el);
        let markup=null;
        if(typeof rich==="string" && dirty && commit) {
            const normalized=document.createElement("template");
            normalized.content.append(inlineBuild(inlineRuns(el)));
            markup=normalized.innerHTML;
        }
        const shouldCommit=!!commit&&dirty&&(typeof rich==="string"?markup!==prev.innerHTML:text!==initialText);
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
        for (const [property,value,priority] of prev.clampStyle ?? []) {
            if (value) el.style.setProperty(property,value,priority);
            else el.style.removeProperty(property);
        }
        el.removeAttribute("data-desegnos-inline-editing");
        document.documentElement.removeAttribute("data-desegnos-inline-editing");
        window.getSelection?.()?.removeAllRanges();
        el.blur();
        if(prev.clampStyle){
            el.scrollTop=prev.scrollTop;el.scrollLeft=prev.scrollLeft;
            postLiveRects(true);
        }
        const exitPick=exitHits&&{passive:exitHits.passive,hits:exitHits.hits.flatMap(({id,node,rx,ry})=>{
            if(!node.isConnected)return [];
            const rect=node.getBoundingClientRect();
            if(!(rect.width>0&&rect.height>0))return [];
            const dx=rect.left+Math.min(1,Math.max(0,rx))*rect.width-exitPoint.x;
            const dy=rect.top+Math.min(1,Math.max(0,ry))*rect.height-exitPoint.y;
            return Number.isFinite(dx)&&Number.isFinite(dy)?[{id,delta:[dx,dy]}]:[];
        })};
        reply({inlineText: {id, text: shouldCommit ? text : "", commit: shouldCommit, rich:shouldCommit&&typeof rich==="string"?{expected:rich,html:markup}:null,exitPick}}, editor);
    }
    function startInlineEdit(id, rich) {
        if (inlineEdit) finishInlineEdit(true);
        const el = typeof rich==="string"?document.querySelector(layerSelector(id)):findEditableTarget(id);
        if(el&&typeof rich==="string") {
            const expected=document.createElement("template");expected.innerHTML=rich;
            if(expected.innerHTML!==el.innerHTML) {
                reply({inlineText:{id,text:"",commit:false,stale:true}},editor);return;
            }
        }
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
        const inlineStyle=getComputedStyle(el);
        if (Number.parseInt(inlineStyle.webkitLineClamp,10)>0 && inlineStyle.webkitBoxOrient==="vertical"
            && ["flow-root","-webkit-box","inline-block","inline-flow-root","-webkit-inline-box"].includes(inlineStyle.display)) {
            const overrides = {
                "-webkit-line-clamp":"none",
                "height":"auto", "block-size":"auto",
                "max-height":"none", "max-block-size":"none",
                "overflow-x":"visible", "overflow-y":"visible"
            };
            prev.scrollTop=el.scrollTop;prev.scrollLeft=el.scrollLeft;
            prev.clampStyle=Object.keys(overrides).map(property=>[
                property,el.style.getPropertyValue(property),el.style.getPropertyPriority(property)
            ]);
            for(const [property,value] of Object.entries(overrides))
                el.style.setProperty(property,value,"important");
            el.scrollTop=0;el.scrollLeft=0;
        }
        try { el.contentEditable = typeof rich==="string"?"true":"plaintext-only"; } catch { el.contentEditable = "true"; }
        el.spellcheck = false;
        el.style.outline = "1px solid #0d99ff";
        el.style.outlineOffset = "1px";
        el.style.cursor = "text";
        el.style.userSelect = "text";
        document.documentElement.setAttribute("data-desegnos-inline-editing", "");
        el.setAttribute("data-desegnos-inline-editing", "");
        const onBeforeInput=()=>{if(typeof inlineEdit?.rich==="string") inlineRecord(inlineEdit);};
        const onInput = () => {
            if (inlineEdit) {inlineEdit.dirty = true;if(typeof inlineEdit.rich==="string") inlineRecord(inlineEdit);}
        };
        const onKeyDown = e => {
            if (typeof inlineEdit?.rich==="string"&&(e.ctrlKey||e.metaKey)&&["b","i","u","z","y"].includes(e.key.toLowerCase())) {
                e.preventDefault();e.stopPropagation();
                const key=e.key.toLowerCase();
                formatInline(key==="b"?"bold":key==="i"?"italic":key==="u"?"underline":key==="y"||e.shiftKey?"redo":"undo");
            } else if(typeof inlineEdit?.rich==="string"&&e.key==="Enter"&&!e.ctrlKey&&!e.metaKey) {
                e.preventDefault();document.execCommand("insertLineBreak");
            } else if (e.key === "Escape") {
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
        el.addEventListener("beforeinput",onBeforeInput,true);
        el.addEventListener("keydown", onKeyDown, true);
        inlineEdit = {el, id, prev, initialText, dirty: false, onKeyDown, onInput, onBeforeInput, rich:typeof rich==="string"?rich:null, history:[], historyIndex:-1, panelRange:null};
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
        if(typeof inlineEdit.rich==="string") inlineRecord(inlineEdit);
        if(prev.clampStyle) postLiveRects(true);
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

    addEventListener("mousedown", event => {
        if (playing || isInsideInlineEdit(event.target)) return;
        event.stopImmediatePropagation();
        event.preventDefault();
        const focused = document.activeElement;
        if (!inlineEdit && focused && focused !== document.body
            && focused !== document.documentElement) focused.blur?.();
    }, true);
    addEventListener("keydown", event => {
        if (!playing && event.key === "Tab" && !isInsideInlineEdit(event.target)) event.preventDefault();
    }, true);
    addEventListener("selectstart", event => {
        if (!playing && !isInsideInlineEdit(event.target)) event.preventDefault();
    }, true);
    document.addEventListener("selectionchange", () => {
        const sel = window.getSelection?.();
        if (!playing && sel && !sel.isCollapsed && (!isInsideInlineEdit(sel.anchorNode) || !isInsideInlineEdit(sel.focusNode))) {
            sel.removeAllRanges();
        }
        if(typeof inlineEdit?.rich==="string") {
            if(sel?.isCollapsed&&document.activeElement===inlineEdit.el) inlineEdit.panelRange=null;
            inlineSelectionReply();
        }
    });
    const playPath=event=>event.composedPath().filter(node=>node instanceof Element);
    const playIds=path=>[...new Set(path.map(el=>el.getAttribute("data-d")||el.getAttribute("data-desegnos-id")).filter(Boolean))];
    const ownedClick=new WeakSet();
    addEventListener("click",event=>{
        if(!playing){
            if(!isInsideInlineEdit(event.target)){event.preventDefault();event.stopImmediatePropagation();}
            return;
        }
        if(!event.isTrusted)return;
        const ids=playIds(playPath(event));
        if(ids.some(id=>nativePlaySources.has(id))){
            ownedClick.add(event);
            event.preventDefault();
            reply({playReceipt:playConfig.receipt,playInput:{kind:"click",ids,href:null}},editor);
        }
    },true);
    addEventListener("click",event=>{
        if(!playing||!event.isTrusted||ownedClick.has(event)||event.defaultPrevented)return;
        const path=playPath(event);
        const anchor=path.find(el=>el.localName==="a"||el.localName==="area");
        const href=anchor?.getAttribute("href")??anchor?.getAttributeNS("http://www.w3.org/1999/xlink","href");
        if(href==null||href.trim().startsWith("#")||/^javascript:/i.test(href.trim()))return;
        event.preventDefault();
        reply({playReceipt:playConfig.receipt,playInput:{kind:"click",ids:[],href}},editor);
    });
    for(const name of ["pointerdown","pointerup","mouseup","dblclick","auxclick","contextmenu"]){
        addEventListener(name,event=>{
            if(!playing&&!isInsideInlineEdit(event.target))event.stopImmediatePropagation();
        },true);
    }
    let lastPlayFocus=null;
    const reportPlayFocus=()=>{
        if(!playing)return;
        const active=document.activeElement;
        const focused=!!active&&active!==document.body&&active!==document.documentElement;
        if(focused!==lastPlayFocus){
            lastPlayFocus=focused;
            reply({playReceipt:playConfig.receipt,playInput:{kind:"focus",focused}},editor);
        }
    };
    if(playing){
        addEventListener("focusin",reportPlayFocus,true);
        addEventListener("focusout",()=>nativeSetTimeout(reportPlayFocus,0),true);
        addEventListener("DOMContentLoaded",reportPlayFocus,{once:true});
    }
    addEventListener("submit",event=>{
        if(!playing)event.stopImmediatePropagation();
        event.preventDefault();
    },true);
    addEventListener("drop", event => {if(isInsideInlineEdit(event.target)) event.preventDefault();},true);
    addEventListener("paste", event => {
        if(typeof inlineEdit?.rich==="string"&&isInsideInlineEdit(event.target)){
            event.preventDefault();pasteInlineText(event.clipboardData?.getData("text/plain")||"");
        }
    },true);
})();
