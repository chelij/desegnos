async function (source, ids) {
    if (location.href !== source) return "null";
    try {
        await document.fonts.ready;
        const requested = new Set(ids);
        if (requested.size !== ids.length) return "null";
        const relevant = new Map();
        for (const el of document.querySelectorAll("[data-d],[data-desegnos-id]")) {
            const id = [el.getAttribute("data-d"), el.getAttribute("data-desegnos-id")]
                .find(candidate => requested.has(candidate));
            if (!id) continue;
            if (relevant.has(id)) return "null";
            relevant.set(id, el);
        }
        if (relevant.size !== requested.size) return "null";
        // Measure the resting box, not a transient animation or transition.
        // Only this private CEF page changes.
        const style = document.createElement("style");
        style.textContent = "*,:before,:after{animation:none!important;transition:none!important}";
        document.head.append(style);
        for (const animation of document.getAnimations()) animation.cancel();

        const ancestorsFor = element => {
            const result = [];
            for (let ancestor = element.parentElement; ancestor; ancestor = ancestor.parentElement) {
                const cs = getComputedStyle(ancestor);
                if (!/(^|\s)(inline-size|size)(\s|$)/.test(cs.containerType)
                    || ["none", "contents", "inline"].includes(cs.display)) continue;
                if (result.length === 64) return null;
                result.push(ancestor);
            }
            return result;
        };
        const chains = new Map();
        const observed = new Set();
        for (const [id, el] of relevant) {
            const visualChild = el.children.length === 1
                && el.firstElementChild.matches("button,a,input,select,textarea")
                ? el.firstElementChild : null;
            const outer = ancestorsFor(el);
            const child = visualChild ? ancestorsFor(visualChild) : null;
            if (outer === null || (visualChild && child === null)) return "null";
            chains.set(id, {outer, child});
            for (const ancestor of [...outer, ...(child ?? [])]) observed.add(ancestor);
        }
        // Measure each shared content box just once across all layers.
        const contentWidths = new WeakMap();
        if (observed.size && typeof ResizeObserver !== "undefined") {
            await new Promise(resolve => {
                const remaining = new Set(observed);
                const observer = new ResizeObserver(entries => {
                    for (const entry of entries) {
                        contentWidths.set(entry.target, entry.contentRect.width);
                        remaining.delete(entry.target);
                    }
                    if (!remaining.size) finish();
                });
                const finish = () => {
                    clearTimeout(timer);
                    observer.disconnect();
                    resolve();
                };
                const timer = setTimeout(finish, 250);
                for (const ancestor of observed) observer.observe(ancestor);
            });
        }
        const containersFor = ancestors => {
            const result = [];
            for (const ancestor of ancestors) {
                const cs = getComputedStyle(ancestor);
                let width = contentWidths.get(ancestor);
                if (width === undefined) {
                    width = Number.parseFloat(cs.width);
                    if (cs.boxSizing === "border-box") {
                        width -= [cs.paddingLeft, cs.paddingRight, cs.borderLeftWidth, cs.borderRightWidth]
                            .reduce((sum, value) => sum + Number.parseFloat(value), 0);
                    }
                }
                if (!Number.isFinite(width)) return null;
                result.push({
                    names: cs.containerName === "none" ? [] : cs.containerName.split(/\s+/),
                    width: Math.max(0, width)
                });
            }
            return result;
        };
        const result = {};
        for (const [id, chainsForLayer] of chains) {
            const outer = containersFor(chainsForLayer.outer);
            const child = chainsForLayer.child ? containersFor(chainsForLayer.child) : null;
            if (outer === null || (chainsForLayer.child && child === null)) return "null";
            result[id] = {outer, child};
        }
        return JSON.stringify(result);
    } catch {
        return "null";
    }
}
