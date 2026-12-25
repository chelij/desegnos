// Installed only in a compiled interactive web layout, not the editable page.
// Delegated actions are owned by stable layer IDs, not stale DOM node identities.
(function wireScrollToSection(actions) {
  "use strict";
  if (!Array.isArray(actions) || !actions.length) return;
  const reduced = globalThis.matchMedia
    ? globalThis.matchMedia("(prefers-reduced-motion: reduce)")
    : null;
  const nativeSelector = "button,a[href],input:not([type=hidden]),select,textarea,summary";
  const triggerSelector = "button,a[href]";
  const unrelatedSelector = "input,select,textarea,summary,[contenteditable=true]";
  const hookSelector = "[data-d],[data-desegnos-id]";
  const hook = el => el.getAttribute("data-d") || el.getAttribute("data-desegnos-id");
  const records = new Map();
  for (const action of actions) {
    if (typeof action.trigger !== "string" || typeof action.target !== "string") continue;
    if (!records.has(action.trigger)) records.set(action.trigger, action);
  }
  if (!records.size) return;

  const find = id => {
    if (!id) return null;
    // IDs are serialized UUIDs. Comparing attributes avoids arbitrary selector injection.
    const selector = `[data-d="${CSS.escape(id)}"],[data-desegnos-id="${CSS.escape(id)}"]`;
    const matches = document.querySelectorAll(selector);
    return matches.length === 1 ? matches[0] : null;
  };
  // A wrapped native control can have decorative siblings. Give a wrapper a
  // generated tab stop only when it has no native control of its own. Multiple
  // real descendant controls are not an unambiguous wrapped control.
  const nativeControl = trigger => {
    if (trigger.matches(triggerSelector)) return trigger;
    if (trigger.matches(unrelatedSelector) || trigger.querySelector(unrelatedSelector)) return null;
    const controls = [...trigger.querySelectorAll(triggerSelector)].filter(el => {
      for (let p=el; p && p!==trigger; p=p.parentElement) {
        if (p.matches(hookSelector) && records.has(hook(p))) return false;
      }
      return true;
    });
    return controls.length === 1 ? controls[0] : null;
  };
  const isDisabled = el => !!el && (
    el.matches(":disabled") ||
    !!el.closest("[inert],[aria-disabled=true i]")
  );
  const isPaintableTarget = el => {
    if (!el || !el.isConnected || el.closest("[hidden],[inert]")) return false;
    // Does not reject offscreen content-visibility:auto: scrolling may reveal it.
    if (typeof el.checkVisibility === "function" &&
        !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    if (![...el.getClientRects()].some(r => r.width > 0 && r.height > 0)) return false;
    const own = getComputedStyle(el);
    if (own.display === "none" || own.display === "contents" ||
        own.visibility !== "visible") return false;
    // Fallback for engines without checkVisibility, and explicit ancestor opacity.
    for (let p=el; p; p=p.parentElement) {
      const s=getComputedStyle(p);
      if (s.display === "none" || s.contentVisibility === "hidden" ||
          Number(s.opacity) === 0) return false;
    }
    return true;
  };

  let activeTargetId = null;
  let clearActiveTimer = 0;
  const instantScroll = target => {
    try {
      target.scrollIntoView({ behavior: "instant", block: "start", inline: "nearest" });
    } catch {
      // Override authored smooth behavior in each possible scroll container on
      // platforms without the instant option, restoring only what we own.
      const saved=[];
      for(let el=target.parentElement;el;el=el.parentElement) {
        saved.push([el,el.style.getPropertyValue("scroll-behavior"),el.style.getPropertyPriority("scroll-behavior")]);
        el.style.setProperty("scroll-behavior","auto","important");
      }
      try { target.scrollIntoView({ behavior:"auto",block:"start",inline:"nearest" }); }
      finally { for(const [el,val,prio] of saved) {
        if(val) el.style.setProperty("scroll-behavior",val,prio);
        else el.style.removeProperty("scroll-behavior");
      }}
    }
  };
  if (reduced && typeof reduced.addEventListener === "function") {
    reduced.addEventListener("change", () => {
      if (!reduced.matches || !activeTargetId) return;
      const target=find(activeTargetId);
      if (isPaintableTarget(target)) instantScroll(target);
      activeTargetId=null;
      if(clearActiveTimer){clearTimeout(clearActiveTimer);clearActiveTimer=0;}
    });
  }

  const focusCleanups = new WeakMap();
  const focusTargetSection = target => {
    const naturallyFocusable = target.matches(nativeSelector) ||
      target.isContentEditable || (target.hasAttribute("tabindex") && target.tabIndex >= 0);
    if (naturallyFocusable) {
      try { target.focus({ preventScroll: true }); } catch {}
      return;
    }
    focusCleanups.get(target)?.();
    const addedTab = !target.hasAttribute("tabindex");
    const saved = ["outline","outline-offset"].map(prop =>
      [prop,target.style.getPropertyValue(prop),target.style.getPropertyPriority(prop)]);
    if (addedTab) target.setAttribute("tabindex","-1");
    target.style.setProperty("outline","none","important");
    target.style.setProperty("outline-offset","0px","important");
    const cleanup = () => {
      target.removeEventListener("blur",cleanup);
      if(focusCleanups.get(target)===cleanup) focusCleanups.delete(target);
      if(addedTab && target.getAttribute("tabindex")==="-1") target.removeAttribute("tabindex");
      for(const [prop,val,prio] of saved) {
        const ours=prop==="outline"?"none":"0px";
        if(target.style.getPropertyValue(prop)!==ours ||
           target.style.getPropertyPriority(prop)!=="important") continue;
        if(val) target.style.setProperty(prop,val,prio);
        else target.style.removeProperty(prop);
      }
    };
    focusCleanups.set(target,cleanup);
    target.addEventListener("blur",cleanup,{once:true});
    try {target.focus({preventScroll:true});} catch {}
    if(document.activeElement!==target) cleanup();
  };
  const activate = record => {
    const target = find(record.target);
    if (!isPaintableTarget(target)) return;
    if(clearActiveTimer){clearTimeout(clearActiveTimer);clearActiveTimer=0;}
    if(reduced && reduced.matches) {
      activeTargetId=null;
      instantScroll(target);
    } else {
      activeTargetId=record.target;
      target.scrollIntoView({behavior:"smooth",block:"start",inline:"nearest"});
      clearActiveTimer=setTimeout(()=>{activeTargetId=null;clearActiveTimer=0;},1500);
    }
    focusTargetSection(target);
  };

  // Track only attributes generated by this runtime. Authored semantics survive.
  const generated=new WeakMap();
  const prepare = trigger => {
    const control=nativeControl(trigger);
    const prior=generated.get(trigger);
    if(control || trigger.matches(unrelatedSelector) || trigger.querySelector(nativeSelector+", "+unrelatedSelector)) {
      if(prior?.role && trigger.getAttribute("role")==="button") trigger.removeAttribute("role");
      if(prior?.tab && trigger.getAttribute("tabindex")==="0") trigger.removeAttribute("tabindex");
      generated.delete(trigger);
    } else {
      const owned=prior||{role:false,tab:false};
      if(!trigger.hasAttribute("role")) {trigger.setAttribute("role","button");owned.role=true;}
      if(!trigger.hasAttribute("tabindex") && trigger.tabIndex<0) {
        trigger.setAttribute("tabindex","0");owned.tab=true;
      }
      generated.set(trigger,owned);
    }
  };
  const prepareAll=()=>{
    for(const id of records.keys()) {const trigger=find(id);if(trigger)prepare(trigger);}
  };
  prepareAll();
  // Reconcile if author JS replaces a node with the same stable hook or replaces
  // the inner control. Do not observe our own role/tabindex writes.
  if(typeof MutationObserver==="function") {
    const observer=new MutationObserver(prepareAll);
    observer.observe(document.documentElement,{subtree:true,childList:true,attributes:true,
      attributeFilter:["data-d","data-desegnos-id","href","type"]});
  }

  const findRecord = node => {
    for(let el=node instanceof Element?node:null;el;el=el.parentElement) {
      const id=hook(el), record=records.get(id);
      if(!record || find(id)!==el) continue;
      return {record,trigger:el,control:nativeControl(el)};
    }
    return null;
  };
  // An unrelated nested interactive child of an ambiguous wrapper is not
  // silently commandeered; only a unique wrapped control belongs to it.
  const accepts = (match,node) => {
    if(node instanceof Element && (node.isContentEditable || node.closest(unrelatedSelector))) return false;
    const nested=node instanceof Element?node.closest(nativeSelector):null;
    return !nested || nested===match.control || nested===match.trigger;
  };
  document.addEventListener("click",ev=>{
    const match=findRecord(ev.target);
    if(!match || !accepts(match,ev.target)) return;
    // Even a now-invalid target must suppress the original link/form navigation.
    ev.preventDefault();
    if(isDisabled(match.trigger)||isDisabled(match.control)||isDisabled(ev.target)) return;
    activate(match.record);
  },true);
  document.addEventListener("keydown",ev=>{
    if(ev.altKey||ev.ctrlKey||ev.metaKey||ev.shiftKey) return;
    if(ev.key!=="Enter" && ev.key!==" ") return;
    const active=document.activeElement;
    const match=findRecord(active);
    if(!match || !accepts(match,active)) return;
    if(isDisabled(match.trigger)||isDisabled(match.control)||isDisabled(active)) {
      ev.preventDefault();return;
    }
    // Native Enter and button Space produce a click themselves. Link Space and
    // synthetic wrappers need one explicit click, preserving authored listeners.
    const synthetic=(!match.control && active===match.trigger) ||
      (ev.key===" " && active===match.control && active.matches("a[href]"));
    if(synthetic) {
      ev.preventDefault();
      if(!ev.repeat) active.click();
    } else if(ev.repeat) ev.preventDefault();
  },true);
})
