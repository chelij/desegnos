// Runs at document start inside the sandboxed page. Only its editor parent can patch it.
(() => {
    if (parent === window || parent !== top) return;

    addEventListener("load", () => parent.postMessage("canvas-ready", "desegnos-canvas://editor"), { once: true });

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

    function patch_html(html) {
        const next = new DOMParser().parseFromString(html, "text/html");
        document.title = next.title;
        document.body.replaceChildren(...next.body.childNodes);
        for (const oldScript of document.body.querySelectorAll("script:not([src])")) {
            const script = document.createElement("script");
            script.textContent = oldScript.textContent;
            oldScript.replaceWith(script);
        }
    }

    addEventListener("message", event => {
        if (event.source !== parent || event.origin !== "desegnos-canvas://editor") return;
        const { css, html, js } = event.data;
        if (css !== null) patch_css(css);
        if (html !== null) patch_html(html);
        if (js) {
            const behaviour = document.createElement("script");
            behaviour.textContent = js;
            document.body.append(behaviour);
            behaviour.remove();
        }
    });

    // Clicks still reach site listeners, but a link or form cannot replace the edit document.
    addEventListener("click", event => {
        if (event.target.closest?.("a[href]")) event.preventDefault();
    }, true);
    addEventListener("submit", event => event.preventDefault(), true);
})();
