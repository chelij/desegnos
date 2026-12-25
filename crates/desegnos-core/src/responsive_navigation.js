(() => {
  // Each static responsive variant is its own document. Inherit navigation
  // state before author scripts run; media queries alone still choose layouts.
  let frame;
  let shell;
  try {
    frame = window.frameElement;
    if (!frame?.matches("iframe.desegnos-layout[src]")) return;
    shell = parent.location;
    const source = new URL(frame.getAttribute("src"), shell.href);
    if (source.origin !== location.origin || source.pathname !== location.pathname) return;
  } catch {
    return;
  }

  let pending = "";
  function revealFragment() {
    if (!pending || !frame.getClientRects().length || document.readyState === "loading") return;
    const fragment = pending;
    pending = "";
    let name = fragment.slice(1);
    try { name = decodeURIComponent(name); } catch {}
    const anchor = document.getElementById(name) ||
      Array.from(document.getElementsByName(name)).find(node => node.localName === "a");
    if (anchor) anchor.scrollIntoView();
    else if (!name || name.toLowerCase() === "top") window.scrollTo(0, 0);
  }

  function syncAddress() {
    const { search, hash } = shell;
    if (location.search !== search || location.hash !== hash) {
      const url = new URL(location.href);
      url.search = search;
      url.hash = hash;
      history.replaceState(history.state, "", url);
    }
    pending = hash;
    revealFragment();
  }

  syncAddress();
  document.addEventListener("DOMContentLoaded", revealFragment, { once: true });
  // Another breakpoint's frame can be ready but hidden when a fragment arrives.
  window.addEventListener("resize", revealFragment);
  parent.addEventListener("hashchange", syncAddress);
  window.addEventListener("pagehide", event => {
    if (!event.persisted) parent.removeEventListener("hashchange", syncAddress);
  });
})();
