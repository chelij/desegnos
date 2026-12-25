// Installed only in a compiled interactive web layout, not the editable page.
// A native top-layer popover keeps the actual node, ancestry, scoped CSS,
// IDs, listeners and form state. No cloning, reparenting or authored JS edits.
(function wireOverlays(actions) {
  "use strict";
  const selector = id => `[data-d="${id}"],[data-desegnos-id="${id}"]`;
  const find = id => {
    const matches = document.querySelectorAll(selector(id));
    return matches.length === 1 ? matches[0] : null;
  };
  const frames = new Map(), triggers = new Map(), stack = [];
  const inert = new Map();
  let scrolling = null;
  const top = () => stack[stack.length - 1];
  const set = (el, name, value) => el.style.setProperty(name, value, "important");
  const saveAttr = (el, names) => new Map(names.map(n => [n, el.getAttribute(n)]));
  const restoreAttrs = (el, saved) => {
    for (const [n,v] of saved) v === null ? el.removeAttribute(n) : el.setAttribute(n,v);
  };
  const captureStyle = (el, names) => new Map(names.map(n => [n,[el.style.getPropertyValue(n),el.style.getPropertyPriority(n)]]));
  const restoreStyle = (el, saved) => {
    for(const [n,[v,p]] of saved) v ? el.style.setProperty(n,v,p) : el.style.removeProperty(n);
  };
  const changed = ["display","position","inset","top","left","right","bottom","margin","margin-left","margin-right","margin-top","margin-bottom",
    "width","height","max-width","max-height","min-width","min-height","box-sizing",
    "overflow","visibility","pointer-events","translate","rotate","scale","transform",
    "padding-top","padding-right","padding-bottom","padding-left","background-color","color",
    "border-top-width","border-right-width","border-bottom-width","border-left-width",
    "border-top-style","border-right-style","border-bottom-style","border-left-style",
    "border-top-color","border-right-color","border-bottom-color","border-left-color"];
  const attr = ["popover","hidden","inert","role","aria-modal","tabindex","data-d-overlay-active","data-d-overlay-measuring"];
  // Browsing contexts are separate realms: instanceof Element in the
  // parent is false for a real input in a same-origin iframe. Every check
  // uses the element's own document and walks its frame ancestry.
  const isElement = el => el?.nodeType===1 && typeof el.focus==="function";
  const isFrame = el => el?.localName==="iframe";
  const frameDoc = frame => {
    try {
      const doc=frame.contentDocument;
      return doc?.defaultView && doc.documentElement ? doc : null;
    } catch { return null; } // Browser isolation is deliberate.
  };
  const hostingFrame = doc => {
    try {return doc.defaultView?.frameElement || null;} catch {return null;}
  };
  const within = (node,root) => {
    let at=node;
    while(at){
      if(root.contains(at))return true;
      at=hostingFrame(at.ownerDocument || at);
    }
    return false;
  };
  const isVisible = el => {
    if(!isElement(el)||!el.isConnected||el.closest("[inert]")||
      el.matches(":disabled,[aria-disabled=true]")||!el.getClientRects().length)return false;
    const view=el.ownerDocument.defaultView;
    if(!view||view.getComputedStyle(el).visibility!=="visible")return false;
    const frame=hostingFrame(el.ownerDocument);
    return !frame||isVisible(frame);
  };
  const focusSelector="a[href],area[href],button,input:not([type=hidden]),select,textarea,summary,iframe,[tabindex],[contenteditable]:not([contenteditable=false]),audio[controls],video[controls]";
  const localFocusables = root => {
    const ordered=[...root.querySelectorAll(focusSelector)].filter(n=>n.tabIndex>=0&&isVisible(n))
      .sort((a,b)=>(a.tabIndex||Number.MAX_SAFE_INTEGER)-(b.tabIndex||Number.MAX_SAFE_INTEGER));
    // A native named radio group is one sequential tab stop. Counting all
    // unselected radios could miss the modal boundary before a frame.
    return ordered.filter(el=>{
      if(!el.matches('input[type="radio"][name]')||!el.name)return true;
      const group=ordered.filter(n=>n.matches('input[type="radio"]')&&n.name===el.name&&n.form===el.form);
      return el===(group.find(n=>n.checked)||group[0]);
    });
  };
  const focusables = root => {
    const out=[];
    for(const el of localFocusables(root)){
      if(!isFrame(el)){out.push(el);continue;}
      const doc=frameDoc(el);
      if(!doc)continue; // Inaccessible frames are not modal focus stops.
      const inside=focusables(doc);
      // Empty but accessible scrollable frame is still a legitimate stop.
      if(inside.length)out.push(...inside);else out.push(el);
    }
    return out;
  };
  const activeDeep = () => {
    let el=document.activeElement;
    while(isFrame(el)){
      const inner=frameDoc(el)?.activeElement;
      if(!inner||inner===inner.ownerDocument.body||inner===inner.ownerDocument.documentElement)break;
      el=inner;
    }
    return el;
  };
  const focusFirst = el => {
    const preferred=el.querySelector("[autofocus]");
    (preferred && isVisible(preferred) ? preferred : focusables(el)[0] || el).focus();
  };
  // Only the active modal owns descendant frame listeners. Navigations
  // replace Document objects; removed/replaced documents are disconnected,
  // not retained or allowed to swallow keys after the overlay closes.
  const frameScopes=new Map(),blockedFrames=new Map();
  const restoreFrame=frame=>{
    const state=blockedFrames.get(frame);if(!state)return;
    restoreAttrs(frame,state.attrs);restoreStyle(frame,state.style);
    blockedFrames.delete(frame);
  };
  const blockFrame=frame=>{
    if(blockedFrames.has(frame))return;
    blockedFrames.set(frame,{attrs:saveAttr(frame,["inert","tabindex","title"]),style:captureStyle(frame,["pointer-events"])});
    frame.setAttribute("inert","");frame.setAttribute("tabindex","-1");
    if(!frame.hasAttribute("title"))frame.setAttribute("title","Cross-origin frame is view-only in this overlay");
    set(frame,"pointer-events","none");
  };
  const declaresInaccessible = frame=>{
    if(frame.hasAttribute("sandbox")&&!frame.sandbox.contains("allow-same-origin"))return true;
    if(frame.hasAttribute("srcdoc"))return false;
    try {
      const url=new URL(frame.getAttribute("src")||"about:blank",frame.ownerDocument.baseURI);
      return /^(https?:|blob:)$/.test(url.protocol) && url.origin!==frame.ownerDocument.defaultView.location.origin;
    } catch {return false;}
  };
  const detachDoc=doc=>{
    const state=frameScopes.get(doc);if(!state)return;
    doc.removeEventListener("keydown",onKeydown,true);
    doc.removeEventListener("focusin",onFocusin,true);
    doc.removeEventListener("load",onFrameLoad,true);
    state.disconnect();frameScopes.delete(doc);
  };
  const refreshFrameScope = (recoverFocus=true) => {
    const current=top();
    const needed=new Set(),blocked=new Set();
    const visit=root=>{
      for(const frame of root.querySelectorAll("iframe")){
        if(declaresInaccessible(frame)){blocked.add(frame);continue;}
        const doc=frameDoc(frame);
        if(!doc){blocked.add(frame);continue;}
        // A previously isolated frame can navigate to a same-origin page.
        // Restore its own authored focus/pointer properties before using it.
        restoreFrame(frame);
        needed.add(doc);visit(doc);
      }
    };
    if(current?.el.isConnected)visit(current.el);
    for(const doc of [...frameScopes.keys()])if(!needed.has(doc))detachDoc(doc);
    for(const frame of [...blockedFrames.keys()])if(!blocked.has(frame))restoreFrame(frame);
    for(const frame of blocked)blockFrame(frame);
    for(const doc of needed){
      if(frameScopes.has(doc))continue;
      doc.addEventListener("keydown",onKeydown,true);
      doc.addEventListener("focusin",onFocusin,true);
      doc.addEventListener("load",onFrameLoad,true);
      const observer=new MutationObserver(()=>refreshFrameScope());
      observer.observe(doc.documentElement,{childList:true,subtree:true,attributes:true,attributeFilter:["src","srcdoc","sandbox"]});
      frameScopes.set(doc,observer);
    }
    // Removing the currently focused embedded frame can return focus to
    // the parent BODY without a focusin event. Restore modal ownership.
    if(recoverFocus&&current?.el.isConnected&&!within(activeDeep(),current.el))focusFirst(current.el);
  };
  function onFrameLoad(ev){
    if(top()&&isFrame(ev.target)&&within(ev.target,top().el))refreshFrameScope();
  }
  // Resolve ordinary CSS-hidden frames without flattening flex/grid. Only
  // suspend display declarations for the measurement and immediately restore.
  const recoverDisplay = el => {
    if(getComputedStyle(el).display!=="none")return getComputedStyle(el).display;
    const saved = [], candidates=[];
    const disable = style => {
      const value=style.getPropertyValue("display");
      if(!value)return;
      saved.push([style,value,style.getPropertyPriority("display")]);style.removeProperty("display");
    };
    const walk=rules=>{
      for(const r of rules){
        try{
          const d=r.style?.getPropertyValue("display").trim();
          if(d==="none")disable(r.style);
          else if(d && /var\(/i.test(d))candidates.push(r.style);
          if(r.cssRules)walk(r.cssRules);
        }catch{}
      }
    };
    try{
      const own=el.style.getPropertyValue("display");
      if(own==="none"||/var\(/i.test(own))disable(el.style);
      for(const s of document.styleSheets)try{walk(s.cssRules)}catch{}
      let display=getComputedStyle(el).display;
      if(display==="none"){
        for(const st of candidates){
          disable(st);
          display=getComputedStyle(el).display;
          if(display!=="none")break;
        }
      }
      if(display!=="none")return display;
      const cs=getComputedStyle(el);
      return cs.gridTemplateColumns!=="none"||cs.gridTemplateRows!=="none"?"grid":"block";
    } finally {
      for(const [st,v,p] of saved.reverse())st.setProperty("display",v,p);
    }
  };
  const updateInert = () => {
    for(const [el,old] of inert)el.inert=old;
    inert.clear();
    if(!top()){
      if(scrolling){
        restoreStyle(document.documentElement,scrolling.html);
        restoreStyle(document.body,scrolling.body);scrolling=null;
      }
      return;
    }
    if(!scrolling){
      scrolling={html:captureStyle(document.documentElement,["overflow"]),body:captureStyle(document.body,["overflow"])};
      set(document.documentElement,"overflow","hidden");set(document.body,"overflow","hidden");
    }
    let at=top().el;
    while(at && at!==document.body){
      const parent=at.parentElement;
      if(!parent)break;
      for(const sibling of parent.children){
        if(sibling===at || !(sibling instanceof HTMLElement) || sibling.matches("script,style,link,template"))continue;
        if(!inert.has(sibling)){inert.set(sibling,sibling.inert);sibling.inert=true;}
      }
      at=parent;
    }
  };
  const hide = record => {
    const el=record.el;
    restoreStyle(el,record.originalStyle);
    restoreAttrs(el,record.originalAttrs);
    el.setAttribute("popover","manual");
    set(el,"display","none");
  };
  const close = () => {
    const record=stack.pop();if(!record)return false;
    const el=record.el;
    try{if(el.matches(":popover-open"))el.hidePopover()}catch{}
    hide(record);
    updateInert();refreshFrameScope(false);
    const trigger=record.returnFocus?.isConnected ? record.returnFocus : record.trigger;
    if(trigger?.isConnected && isVisible(trigger))trigger.focus({preventScroll:true});
    else if(top())focusFirst(top().el);
    return true;
  };
  const open = record => {
    const el=record.el;
    if(!el.isConnected||!(el instanceof HTMLElement)||typeof el.showPopover!=="function")return false;
    if(top()?.el===el)return true;
    if(stack.some(r=>r.el===el)){
      while(top() && top().el!==el)close();
      focusFirst(el);return true;
    }
    const layer=frames.get(el);
    // Re-measure its own authored dimensions at the current viewport. Remove
    // our transient hiding; author declarations and variables remain intact.
    const currentStyle=captureStyle(el,changed);
    currentStyle.set("display",layer.originalStyle.get("display"));
    layer.originalStyle=currentStyle;
    restoreStyle(el,layer.originalStyle);restoreAttrs(el,layer.originalAttrs);
    el.removeAttribute("hidden");el.removeAttribute("inert");el.setAttribute("data-d-overlay-measuring","");
    let display=recoverDisplay(el);set(el,"display",display);
    const computed=getComputedStyle(el);
    const uaPaint=changed.filter(n=>/^(padding-|background-color$|color$|border-)/.test(n))
      .map(n=>[n,computed.getPropertyValue(n)]);
    const bw=parseFloat(computed.width),bh=parseFloat(computed.height);
    const plus=(names)=>names.reduce((sum,name)=>sum+(parseFloat(computed[name])||0),0);
    const width=Number.isFinite(bw)?bw+(computed.boxSizing==="border-box"?0:plus(["paddingLeft","paddingRight","borderLeftWidth","borderRightWidth"])):el.offsetWidth;
    const height=Number.isFinite(bh)?bh+(computed.boxSizing==="border-box"?0:plus(["paddingTop","paddingBottom","borderTopWidth","borderBottomWidth"])):el.offsetHeight;
    const opened={...layer,...record,returnFocus:record.trigger.contains(document.activeElement)?document.activeElement:record.trigger};
    el.removeAttribute("data-d-overlay-measuring");
    el.setAttribute("data-d-overlay-active",record.dim?"dim":"clear");
    el.setAttribute("popover","manual");el.setAttribute("role","dialog");el.setAttribute("aria-modal","true");
    if(el.tabIndex<0)el.setAttribute("tabindex","-1");
    set(el,"display",display);set(el,"visibility","visible");set(el,"pointer-events","auto");
    set(el,"position","fixed");set(el,"inset","0");set(el,"margin","auto");
    // Placement replaces the frame's own authored positioning transform;
    // children retain their exact authored transforms and paint.
    for(const n of ["translate","rotate","scale","transform"])set(el,n,"none");
    // The UA popover stylesheet must not introduce an unrequested border,
    // padding, background or text colour on an otherwise plain HTML frame.
    for(const [n,v] of uaPaint)if(v&&getComputedStyle(el).getPropertyValue(n)!==v)set(el,n,v);
    set(el,"box-sizing","border-box");set(el,"min-width","0");set(el,"min-height","0");
    set(el,"max-width","100dvw");set(el,"max-height","100dvh");
    set(el,"overflow","auto");
    if(width>0)set(el,"width",width+"px");
    if(height>0)set(el,"height",height+"px");
    if(record.placement==="left"){set(el,"right","auto");set(el,"margin-left","0")}
    else if(record.placement==="right"){set(el,"left","auto");set(el,"margin-right","0")}
    else if(record.placement==="top"){set(el,"bottom","auto");set(el,"margin-top","0")}
    else if(record.placement==="bottom"){set(el,"top","auto");set(el,"margin-bottom","0")}
    // A hidden ancestor in the author's document cannot be opened by moving
    // its child alone. Do not leave a partially activated modal.
    try{el.showPopover()}catch{hide(layer);return false}
    for(const [n,v] of uaPaint)if(v&&getComputedStyle(el).getPropertyValue(n)!==v)set(el,n,v);
    if(!el.matches(":popover-open")||el.getBoundingClientRect().width<=0||el.getBoundingClientRect().height<=0){
      try{el.hidePopover()}catch{}hide(layer);return false;
    }
    stack.push(opened);updateInert();refreshFrameScope(false);focusFirst(el);return true;
  };
  const arm = () => {
    for(const action of actions){
      const trigger=find(action.trigger),el=find(action.target);
      if(!(trigger instanceof Element)||typeof trigger.focus!=="function"||!(el instanceof HTMLElement)||el.contains(trigger)||trigger.contains(el))continue;
      if(el.hasAttribute("popover")&&!frames.has(el))continue;
      if(!frames.has(el)){
        const frame={el,originalStyle:captureStyle(el,changed),originalAttrs:saveAttr(el,attr)};
        frames.set(el,frame);hide(frame);
      }
      if(!triggers.has(trigger)){
        const native=trigger.matches("button,a[href],input,select,textarea,summary")||
          !!trigger.querySelector(":scope > :is(button,a[href],input,select,textarea,summary):only-child");
        if(!native){if(!trigger.hasAttribute("role"))trigger.setAttribute("role","button");if(trigger.tabIndex<0)trigger.tabIndex=0;}
        triggers.set(trigger,{...action,trigger,el,native});
      }
      const closeNode=action.close&&find(action.close);
      if(closeNode&&el.contains(closeNode)&&!closeNode.matches("button,a[href],input,select,textarea,summary")&&
        !closeNode.querySelector(":scope > :is(button,a[href],input,select,textarea,summary):only-child")){
        if(!closeNode.hasAttribute("role"))closeNode.setAttribute("role","button");
        if(closeNode.tabIndex<0)closeNode.tabIndex=0;
      }
    }
  };
  let downOutside = false;
  const outside = (event,el) => {
    const r=el.getBoundingClientRect();
    return !el.contains(event.target)||((event.type==="pointerdown"||event.detail>0)&&
      (event.clientX<r.left||event.clientX>r.right||event.clientY<r.top||event.clientY>r.bottom));
  };
  document.addEventListener("pointerdown",ev=>{
    downOutside=!!top()&&outside(ev,top().el);
    if(downOutside){ev.preventDefault();ev.stopImmediatePropagation();}
  },true);
  document.addEventListener("click",ev=>{
    const current=top();
    if(current){
      if(outside(ev,current.el)){
        ev.preventDefault();ev.stopImmediatePropagation();
        if(downOutside)close();downOutside=false;return;
      }
      if(current.close){
        const cl=find(current.close);
        if(cl&&current.el.contains(cl)&&cl.contains(ev.target)){
          ev.preventDefault();close();return;
        }
      }
    }
    for(let el=ev.target instanceof Element?ev.target:null;el;el=el.parentElement){
      const record=triggers.get(el);
      if(record && (!current||current.el.contains(el)) && !el.matches(":disabled,[aria-disabled=true]")){
        ev.preventDefault();open(record);return;
      }
    }
  },true);
  function onKeydown(ev){
    const current=top();
    // Listeners belong only to the current modal's same-origin browsing
    // context tree. Ignore stale events after navigation/removal.
    if(ev.target?.ownerDocument!==document&&
      (!current||!frameScopes.has(ev.target?.ownerDocument)||!within(ev.target,current.el)))return;
    if(current && ev.key==="Escape"){
      ev.preventDefault();ev.stopImmediatePropagation();close();return;
    }
    if(current && ev.key==="Tab" && !ev.altKey && !ev.ctrlKey && !ev.metaKey){
      const list=focusables(current.el),active=activeDeep(),at=list.indexOf(active);
      const before=ev.shiftKey;
      const wrapping=!list.length||at<0||(before?at===0:at===list.length-1);
      const next=wrapping?(before?list.at(-1):list[0]):list[at+(before?-1:1)];
      // Keep Chromium's native sequential order within each document
      // (radio groups, native inputs, etc). Cross-document transitions and
      // modal boundaries must be explicit: TAB does not bubble out of a
      // child frame and otherwise can land on the parent BODY.
      if(wrapping||next?.ownerDocument!==active?.ownerDocument||isFrame(next)||isFrame(active)){
        ev.preventDefault();ev.stopImmediatePropagation();
        (next||current.el).focus();
      }
      return;
    }
    const closeNode=current?.close&&find(current.close);
    if(closeNode===document.activeElement&&!closeNode.matches("button,a[href],input,select,textarea,summary")&&(ev.key==="Enter"||ev.key===" ")){
      ev.preventDefault();close();return;
    }
    const record=triggers.get(document.activeElement);
    if(record&&!record.native&&(ev.key==="Enter"||ev.key===" ")){ev.preventDefault();open(record);}
  }
  function onFocusin(ev){
    if(top()&&!within(ev.target,top().el))focusFirst(top().el);
  }
  document.addEventListener("keydown",onKeydown,true);
  document.addEventListener("focusin",onFocusin,true);
  document.addEventListener("load",onFrameLoad,true);
  // An authored DOM removal cannot leave the page inert, and dynamic
  // iframe insertions/navigation update the active context tree.
  new MutationObserver(()=>{
    while(top()&&!top().el.isConnected)close();
    if(top())refreshFrameScope();
  }).observe(document.documentElement,{childList:true,subtree:true,attributes:true,attributeFilter:["src","srcdoc","sandbox"]});
  arm();
})
