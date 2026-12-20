function (source, maxBoxes) {
    if (parent === window || parent !== top || location.href !== source) return;
    const publish = result => window.webkit.messageHandlers.placement.postMessage(JSON.stringify(result));
    // Capture in artboard CSS pixels, including boxes left beyond the viewport.
    // Clip only in the raster path; the out-of-view coordinates are evidence here.
    addEventListener("load", async () => {
        try {
            await document.fonts.ready;
            const result = [];
            const painted = new WeakMap();
            const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
            const clean = (value, limit = 100) => (value ?? "").slice(0, limit)
                .replace(/([\uD800-\uDBFF][\uDC00-\uDFFF])|[\uD800-\uDFFF]/g, (_, pair) => pair ?? "\uFFFD")
                .replace(/\s+/g, " ").trim();
            const drawsOwnBox = style => style.backgroundImage !== "none"
                || !["transparent", "rgba(0, 0, 0, 0)"].includes(style.backgroundColor)
                || style.boxShadow !== "none"
                || ["Top", "Right", "Bottom", "Left"].some(side =>
                    parseFloat(style["border" + side + "Width"]) > 0
                    && style["border" + side + "Style"] !== "none");
            function ancestorOpacity(element) {
                if (!element) return true;
                if (painted.has(element)) return painted.get(element);
                const chain = [];
                let at = element;
                while (at && !painted.has(at)) {
                    chain.push(at);
                    at = at.parentElement;
                }
                let visible = !at || painted.get(at);
                while (chain.length) {
                    const parent = chain.pop();
                    const style = getComputedStyle(parent);
                    visible = visible && Number(style.opacity) > 0 && style.contentVisibility !== "hidden";
                    painted.set(parent, visible);
                }
                return visible;
            }
            function semanticKey(element, tag, style) {
                if (element.id) return "id:" + clean(element.id, 160);
                if (element.matches(".desegnos-page,.desegnos-viewport")) return null;
                // Use semantic groups, not sibling indices: an insertion above
                // a repeated card must not turn all its neighbors into additions.
                let text = "";
                for (let node = element.firstChild, n = 0; node && n < 8; node = node.nextSibling, n++) {
                    if (node.nodeType === Node.TEXT_NODE) {
                        text = clean(node.textContent, 160);
                        if (text) break;
                    }
                }
                const label = clean(element.getAttribute("aria-label") || element.getAttribute("alt"));
                const mediaOrControl = /^(a|button|input|textarea|select|img|svg|canvas|video|iframe)$/.test(tag);
                if (!text && !label && !mediaOrControl && !element.childElementCount) {
                    const pseudo = pseudo => !["normal", "none"].includes(getComputedStyle(element, pseudo).content);
                    if (drawsOwnBox(style) || pseudo("::before") || pseudo("::after")) {
                        return tag + "|visual|" + clean(element.getAttribute("class"), 120);
                    }
                    return null;
                }
                if (!text && !label && !mediaOrControl) return null;
                const name = clean(element.getAttribute("name") || element.getAttribute("href") || element.getAttribute("src"));
                return [tag, label, name, text].join("|");
            }
            // DOM traversal is bounded separately from the number of measured
            // boxes. Exceeding either limit fails the check instead of quietly
            // ignoring potentially misplaced content.
            const nodes = document.body?.querySelectorAll("*") ?? [];
            if (nodes.length > maxBoxes * 8) return publish(null);
            for (const element of nodes) {
                const tag = element.localName;
                if (/^(script|style|link|template|meta|defs|source|track|option)$/.test(tag)) continue;
                const rect = element.getBoundingClientRect();
                if (rect.width <= 0 || rect.height <= 0) continue;
                const style = getComputedStyle(element);
                if (style.visibility !== "visible" || !ancestorOpacity(element)) continue;
                const candidate = element.getAttribute("data-d") ?? "";
                const legacy = element.getAttribute("data-desegnos-id") ?? "";
                const id = uuid.test(candidate) ? candidate : (uuid.test(legacy) ? legacy : null);
                const key = id ? "" : semanticKey(element, tag, style);
                if (key === null) continue;
                if (result.length === maxBoxes) return publish(null);
                result.push([id, key, [rect.left + scrollX, rect.top + scrollY, rect.width, rect.height]]);
            }
            publish(result);
        } catch {
            publish(null);
        }
    }, {once: true});
}
