// Actual compiled Website fixture via private headless Chromium. Run after
// DES292_EXPORT_DIR=<dir> cargo test -p desegnos-core --test export viewport_entrances_compile_only
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {writeFile,mkdir} from 'node:fs/promises';
import {withExport} from './responsive-browser.mjs';
const [entry,folder]=process.argv.slice(2);
assert.ok(entry&&folder,'compiled entry and private evidence dir required');
await mkdir(folder,{recursive:true});
const evidence={};
const scope=`const frame=[...document.querySelectorAll("iframe.desegnos-layout")].find(f=>f.offsetWidth);const d=frame?frame.contentDocument:document;const w=d?.defaultView;`;
const poll=async(fn,description)=>{for(let i=0;i<70;i++){let value=await fn();if(value)return value;await delay(50)}throw Error(description)};
const test=async(allowScripts,width,reduced,run)=>withExport(folder,entry,{allowScripts},async({call,evaluate,local})=>{
 await call('Emulation.setDeviceMetricsOverride',{width,height:520,deviceScaleFactor:1,mobile:false});
 await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:reduced?'reduce':'no-preference'}]});
 await call('Page.navigate',{url:local.url+'/'+entry.split('/').at(-1)});
 const scoped=expr=>evaluate(`(()=>{${scope} if(!d||!w||d.readyState!=='complete')return null;${expr}})()`);
 await poll(()=>scoped('return !!d.querySelector("#entrance-0");'),'export actual layout loaded');
 const targetName=i=>typeof i==='number'?'entrance-'+i:i;
 const read=i=>scoped(`const el=d.querySelector("#${targetName(i)}");if(!el)return null;let s=w.getComputedStyle(el),r=el.getBoundingClientRect();return {filter:s.filter,opacity:s.opacity,translate:s.translate,scale:s.scale,transform:s.transform,transition:s.transition,animation:s.animationName,display:s.display,inlineFilter:el.style.filter,rect:[r.x,r.y,r.width,r.height],scroll:w.scrollY,animations:el.getAnimations().map(a=>({state:a.playState,time:a.currentTime,duration:a.effect.getTiming().duration,delay:a.effect.getTiming().delay})),author:w.desegnosAuthorProbe,layout:d.location.pathname};`);
 const scroll=i=>scoped(`const el=d.querySelector("#${targetName(i)}");w.scrollTo(0,el.getBoundingClientRect().top+w.scrollY-180);return true;`);
 const scrollTop=()=>scoped('w.scrollTo(0,0);return true;');
 return run({read,scroll,scrollTop,scoped,call});
});
const shown=s=>s.filter==='brightness(1.15)'&&s.opacity==='0.6'&&!s.animations.some(a=>a.duration===700);
const hidden=s=>/opacity\(0(?:\.0+)?\)$/.test(s.filter);
const base=s=>{assert.equal(s.opacity,'0.6');assert.equal(s.translate,'10px 5px');assert.equal(s.scale,'0.9');assert.match(s.transform,/^matrix\(/);assert.match(s.transition,/background-color/);};
await test(true,900,false,async({read,scroll,scrollTop,scoped,call})=>{
 const before=await poll(async()=>{let b=await read(0);return b&&hidden(b)?b:null},'offscreen target armed');
 assert.equal(before.author,1);base(before);evidence.before=before;
 const starting=[[10,5],[10,53],[10,-43],[58,5],[-38,5],null];
 for(let i=0;i<6;i++){
   await scroll(i);
   let start=await poll(async()=>{let r=await read(i);return r?.animations.some(a=>a.duration===700 && a.time<220)?r:null},'running preset '+i);
   if(starting[i]){const [x,y]=start.translate.split(' ').map(parseFloat);assert.ok(Math.abs(x-starting[i][0])<8&&Math.abs(y-starting[i][1])<8,JSON.stringify(start));}
   else assert.ok(Math.abs(parseFloat(start.scale)-.72)<.035,JSON.stringify(start));
   assert.equal(start.opacity,'0.6');assert.equal(start.transform,before.transform);
   let mid=await poll(async()=>{let r=await read(i);return r?.animations.some(a=>a.duration===700&&a.time>300&&a.time<650)?r:null},'intermediate preset '+i);
   assert.ok(/brightness\(1\.15\) opacity\((0\.[0-9]+)\)/.test(mid.filter),JSON.stringify(mid));
   let end=await poll(async()=>{let r=await read(i);return shown(r)?r:null},'settled preset '+i);
   base(end);evidence['preset-'+i]={start,mid,end};
 }
 await scrollTop();await delay(250);let once=await read(0),replay=await read(1);assert.ok(shown(once),'Once never re-arms');assert.ok(hidden(replay),'Replay arms after leave');
 await scroll(0);await delay(300);assert.ok(shown(await read(0)));
 await scroll(1);let replayRun=await poll(async()=>{let s=await read(1);return s.animations.some(a=>a.duration===700)?s:null},'Replay actually enters again');evidence.replay=replayRun;
 await poll(async()=>shown(await read(1)),'Replay settles');
 await scrollTop();await delay(250);
 // Focus reveals an offscreen pending/appearing focusable target without
 // trapping or disabling the author's link; the browser scrolls naturally.
 await scoped('d.querySelector("#entrance-0 a").focus();return true');
 await call("Input.dispatchKeyEvent",{type:"keyDown",key:"Tab",code:"Tab",windowsVirtualKeyCode:9,nativeVirtualKeyCode:9});
 await call("Input.dispatchKeyEvent",{type:"keyUp",key:"Tab",code:"Tab",windowsVirtualKeyCode:9,nativeVirtualKeyCode:9});
 await poll(async()=>shown(await read(1)),'keyboard-focused entrance immediately visible');
 assert.equal(await scoped('return d.activeElement.closest("section")?.id'),'entrance-1');
 assert.equal(await scoped('return d.activeElement.getAttribute("href")'),'#peer');
 // Nested target must not finish behind its still-hidden parent.
 await scoped('d.activeElement.blur();return true');
 await scroll('outer');
 let parentRunning=await poll(async()=>{let s=await read('outer');return s.animations.some(a=>a.duration===700)?s:null},'outer enters');
 let childWaiting=await read('inner');assert.ok(hidden(childWaiting));assert.ok(!childWaiting.animations.some(a=>a.duration===700),'child waits for outer');
 await poll(async()=>shown(await read('outer')),'outer settled');
 await poll(async()=>{let s=await read('inner');return s.animations.some(a=>a.duration===700)?s:null},'child enters after outer');
 await poll(async()=>{let s=await read('inner');return s.filter==='none'&&!s.animations.length;},'child settled');
 evidence.nested={parentRunning,childWaiting};
 // The author's hidden state is not rewritten, and a real author
 // interaction can reveal it before the very first viewport entrance.
 assert.equal((await read('dynamic')).display,'none');
 await scoped('d.querySelector("#reveal-dynamic").click();return true');await scroll('dynamic');
 await poll(async()=>{let s=await read('dynamic');return s.animations.some(a=>a.duration===700)?s:null},'dynamic target enters');
 await poll(async()=>shown(await read('dynamic')),'dynamic target settles');
 // CSSAnimation stays active throughout the browser additive effect.
 await scroll('animated');
 const animationStart=await poll(async()=>{let s=await read('animated');return s.animations.some(a=>a.duration===700)?s:null},'animated target enters');assert.equal(animationStart.animation,'authorPulse');
 assert.ok(animationStart.animations.some(a=>a.duration===2000));
 await poll(async()=>{let s=await read('animated');return s.filter==='brightness(1.15)'&&s.animations.some(a=>a.duration===2000)&&!s.animations.some(a=>a.duration===700)},'author animation survives');
 // Authored dynamic important paint takes priority. Never leave a hidden
 // target or write a competing style declaration.
 await scoped('d.querySelector("#make-conflict").click();return true');
 await scroll('conflict');await delay(1500);const conflict=await read('conflict');
 assert.equal(conflict.inlineFilter,'grayscale(0.5)');assert.equal(conflict.filter,'grayscale(0.5)');assert.ok(!conflict.animations.length);
 evidence.dynamic=true;evidence.authorAnimation=true;evidence.dynamicConflict=conflict;
});
await test(true,900,true,async({read,scroll})=>{
 for(let i=0;i<6;i++){await scroll(i);await delay(100);let s=await read(i);assert.ok(shown(s),JSON.stringify(s));base(s);}
 evidence.reduced=true;
});
await test(false,900,false,async({read,scroll})=>{
 await scroll(2);let s=await read(2);assert.ok(shown(s),'script disabled retains authored visible paint');base(s);evidence.noJs=true;
});
await test(true,390,false,async({read,scroll})=>{
 await scroll(1);let s=await read(1);assert.ok(shown(s),'unconfigured same-ID Phone has no entrance');base(s);assert.match(s.layout,/00000000000000000000000000007219/);evidence.phoneIsolation=true;
});
await writeFile(join(folder,'scroll-entrance-browser.json'),JSON.stringify(evidence,null,2));
console.log('Compiled Website six presets, real scroll, delay/intermediate/end geometry, Once/Replay, focus, reduced motion, no-JS and same-ID Phone isolation passed');
