// The generated CSS owns the keyframe values; JavaScript only observes
// viewport entry and manages additive native effects. No inline author style,
// class, DOM ancestry or animation property is written.
(function wireAppearOnScroll(config){
  "use strict";
  if(!globalThis.IntersectionObserver||!Element.prototype.animate||!globalThis.matchMedia)return;
  const reduced=matchMedia("(prefers-reduced-motion: reduce)");
  const print=matchMedia("print");
  const states=new Map(), completed=new Set();
  const find=id=>{
    const matches=document.querySelectorAll(`[data-d="${id}"],[data-desegnos-id="${id}"]`);
    return matches.length===1?matches[0]:null;
  };
  const variable=(el,name)=>getComputedStyle(el).getPropertyValue(config.prefix+name).trim();
  const motionSettings=el=>{
    const duration=Number(variable(el,"duration")),delay=Number(variable(el,"delay"));
    const easing=variable(el,"easing"),prop=variable(el,"property"),offset=variable(el,"offset");
    const from=variable(el,"from"),to=variable(el,"to"),repeat=variable(el,"replay");
    if(!from||!to||!offset||!["none","translate","scale"].includes(prop)||
       !["ease","ease-in","ease-out","ease-in-out","linear"].includes(easing)||
       !Number.isFinite(duration)||duration<0||duration>20000||!Number.isFinite(delay)||delay<0||delay>20000||
       !["0","1"].includes(repeat))return null;
    return {duration,delay,easing,prop,offset,from,to,replay:repeat==="1"};
  };
  const noMotion=()=>reduced.matches||print.matches;
  const hasFocus=el=>el===document.activeElement||el.contains(document.activeElement);
  const hasBox=el=>el.isConnected&&el.getClientRects().length>0&&getComputedStyle(el).visibility==="visible";
  const hasFixedChild=el=>{
    // A filter establishes a containing block for viewport-fixed descendants.
    // Do not change their authored geometry, even with a dynamically inserted
    // untagged fixed child. Large structures safely stay visible.
    const children=el.querySelectorAll("*");
    if(children.length>2000)return true;
    for(const child of children)if(getComputedStyle(child).position==="fixed")return true;
    return false;
  };
  const cancel=s=>{
    const animation=s.effect;s.effect=null;
    if(animation)animation.cancel();
  };
  const warn=(s,why)=>{
    if(!s.warned){
      s.warned=true;
      console.warn("Appear on scroll left the layer visible:",s.id,why);
    }
  };
  const refresh=s=>{
    if(s.el.isConnected&&s.phase!=="done"){observer.unobserve(s.el);observer.observe(s.el);}
  };
  const reveal=(s,finish=true)=>{
    cancel(s);
    s.phase=finish&&!s.settings.replay?"done":"shown";
    if(s.phase==="done"){completed.add(s.id);observer.unobserve(s.el);}
    else refresh(s);
    // A nested entrance waits for the outer one to become readable.
    for(const child of states.values())if(child!==s&&s.el.contains(child.el))refresh(child);
  };
  const refuse=(s,why)=>{
    cancel(s);s.phase="done";completed.add(s.id);observer.unobserve(s.el);warn(s,why);
    for(const child of states.values())if(child!==s&&s.el.contains(child.el))refresh(child);
  };
  const hold=s=>{
    if(noMotion()||hasFocus(s.el)){reveal(s);return;}
    cancel(s);s.phase="pending";
    if(getComputedStyle(s.el).display==="contents"){refuse(s,"the layer has no own box");return;}
    if(!hasBox(s.el))return; // display:none and authored visibility remain untouched
    if(hasFixedChild(s.el)){refuse(s,"fixed-position descendants");return;}
    try{
      const a=s.el.animate([{filter:s.settings.from},{filter:s.settings.from}],
        {duration:1,fill:"both",composite:"add"});
      a.pause();a.currentTime=0;s.effect=a;
      // Important authored paint has priority over animation origin.
      const filter=getComputedStyle(s.el).filter;
      if(!/opacity\(0(?:\.0+)?\)\s*$/.test(filter))refuse(s,"authored filter takes priority");
    }catch{refuse(s,"additive effects are unavailable");}
  };
  const begin=s=>{
    if(s.phase!=="pending"||!hasBox(s.el))return;
    if(noMotion()||hasFocus(s.el)){reveal(s);return;}
    if(!s.settings.duration&&!s.settings.delay){reveal(s);return;}
    for(let parent=s.el.parentElement;parent;parent=parent.parentElement){
      const outer=states.get(parent);
      if(outer&&["pending","running"].includes(outer.phase)&&hasBox(parent))return;
    }
    if(hasFixedChild(s.el)){refuse(s,"fixed-position descendants");return;}
    const settings=s.settings,el=s.el;
    cancel(s);s.phase="running";
    try{
      const start={filter:settings.from},end={filter:settings.to};
      if(settings.prop==="translate"){start.translate=settings.offset;end.translate="0px 0px";}
      if(settings.prop==="scale"){start.scale=settings.offset;end.scale="1";}
      const propertyBefore=settings.prop==="none"?null:getComputedStyle(el).getPropertyValue(settings.prop);
      const animation=el.animate([start,end],{duration:settings.duration,
        delay:settings.delay,easing:settings.easing,fill:"both",composite:"add"});
      s.effect=animation;
      // Check a real keyframe against the actual current cascade, without
      // letting an overlay's important viewport geometry get overwritten.
      animation.pause();animation.currentTime=0;
      if(settings.prop!=="none"&&((settings.prop==="scale"&&Number(settings.offset)!==1)||
        (settings.prop==="translate"&&settings.offset.split(/\s+/).some(v=>parseFloat(v)!==0)))&&
        getComputedStyle(el).getPropertyValue(settings.prop)===propertyBefore){
        refuse(s,"authored "+settings.prop+" takes priority");return;
      }
      if(!/opacity\(0(?:\.0+)?\)\s*$/.test(getComputedStyle(el).filter)&&settings.duration>0){
        refuse(s,"authored filter takes priority");return;
      }
      animation.play();
      animation.finished.then(()=>{
        if(s.effect!==animation)return;
        // Cancel the neutral end effect too: do not retain a filter
        // stacking context or compete with future author transitions.
        reveal(s);
      },()=>{});
    }catch{refuse(s,"additive effects are unavailable");}
  };
  const observer=new IntersectionObserver(entries=>{
    for(const entry of entries){
      const s=states.get(entry.target);
      if(!s||s.phase==="done")continue;
      s.intersecting=entry.isIntersecting;
      if(noMotion()||hasFocus(s.el)){
        if(s.phase!=="shown")reveal(s);
        continue;
      }
      if(s.phase==="running")continue; // animated geometry must not re-arm itself
      if(s.intersecting){
        if(s.phase==="pending")begin(s);
      }else if(s.phase==="shown"&&s.settings.replay){
        hold(s);
      }
    }
  },{threshold:[0,0.01]});
  const configured=new Map();
  const attach=id=>{
    const el=find(id);
    const prior=configured.get(id);
    if(prior?.el===el)return;
    if(prior){cancel(prior);observer.unobserve(prior.el);states.delete(prior.el);configured.delete(id);}
    if(!el)return;
    const settings=motionSettings(el);
    if(!settings)return; // missing/blocked stylesheet: visible
    const s={id,el,settings,effect:null,phase:"pending",intersecting:false,warned:false};
    configured.set(id,s);states.set(el,s);
    if(noMotion()||hasFocus(el)||completed.has(id)&&!settings.replay){reveal(s);}
    else{hold(s);if(s.phase!=="done")observer.observe(el);}
  };
  for(const id of config.ids)attach(id);
  const revealTarget=event=>{
    for(let node=event.target;node&&node.nodeType===1;node=node.parentElement){
      const s=states.get(node);
      if(s&&(s.phase==="pending"||s.phase==="running"))reveal(s);
    }
  };
  // Keyboard navigation must never enter an invisible control. Focus and
  // direct pointer interaction reveal immediately without intercepting input.
  document.addEventListener("focusin",revealTarget,true);
  document.addEventListener("pointerdown",revealTarget,true);
  document.addEventListener("focusout",event=>{
    for(let node=event.target;node&&node.nodeType===1;node=node.parentElement){
      const s=states.get(node);
      if(s?.settings.replay)queueMicrotask(()=>{if(!hasFocus(s.el))refresh(s);});
    }
  },true);
  const motionPreference=()=>{
    for(const s of states.values()){
      if(noMotion())reveal(s);
      else if(s.settings.replay&&s.phase!=="done")refresh(s);
    }
  };
  reduced.addEventListener?.("change",motionPreference);
  print.addEventListener?.("change",motionPreference);
  window.addEventListener("beforeprint",()=>{for(const s of states.values())reveal(s);});
  // Observe actual viewport/visibility changes without polling. Child
  // replacements are scoped to the configured hook, not a persistent clone.
  let scheduled=false,scanHooks=false;
  const dirty=new Set(),subtreeDirty=new Set();
  const sync=()=>{
    if(scheduled)return;scheduled=true;
    requestAnimationFrame(()=>{
      scheduled=false;
      if(scanHooks){scanHooks=false;for(const id of config.ids)attach(id);}
      for(const s of dirty){
        if(!s.el.isConnected||states.get(s.el)!==s)continue;
        if(subtreeDirty.has(s)&&(s.phase==="pending"||s.phase==="running")&&hasBox(s.el)&&hasFixedChild(s.el))
          refuse(s,"fixed-position descendants");
        else if(s.phase!=="running"&&s.phase!=="done")refresh(s);
      }
      dirty.clear();subtreeDirty.clear();
    });
  };
  const mutations=new MutationObserver(records=>{
    for(const record of records){
      if(record.type==="childList"||["data-d","data-desegnos-id"].includes(record.attributeName))scanHooks=true;
      for(const s of states.values()){
        if(s.phase==="done")continue;
        if(record.target===s.el||record.target.contains(s.el)||s.el.contains(record.target)){
          dirty.add(s);
          if(s.el.contains(record.target)&&record.target!==s.el)subtreeDirty.add(s);
        }
      }
    }
    if(scanHooks||dirty.size)sync();
  });
  mutations.observe(document.documentElement,{subtree:true,childList:true,attributes:true,
    attributeFilter:["hidden","class","style","data-d-overlay-active","data-d","data-desegnos-id"]});
  window.addEventListener("resize",()=>{for(const s of states.values())dirty.add(s);sync();},{passive:true});
}); 
