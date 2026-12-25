import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['marker','target','sentinel','peer','parent'].map(k=>[k,randomUUID()]));
const layer=(k,name)=>`data-d="${ids[k]}" data-d-kind="box" data-d-name="${name}"`;
const rule=(id,body)=>`[data-d="${ids[id]}"]{${body}}`;
const html=`<!doctype html><html><body><main><div ${layer('marker','Top marker')}></div><div ${layer('target','Entrance target')}></div><div ${layer('sentinel','Scroll sentinel')}></div><div ${layer('peer','Unchanged peer')}></div></main></body></html>`;
const css='html,body{margin:0;background:#e2c191}main{height:2100px;position:relative}'+
 rule('marker','position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5')+
 rule('target','position:absolute;left:340px;top:1100px;width:320px;height:150px;background:#13b69a')+
 rule('sentinel','position:absolute;left:800px;top:1140px;width:180px;height:90px;background:#ef521c')+
 rule('peer','position:absolute;left:800px;top:100px;width:180px;height:90px;background:#2493ff')+
 (process.env.DES292_NATIVE_PHASE==='motion'?'@media(prefers-reduced-motion:reduce){'+rule('marker','background:#0aaaff')+rule('sentinel','background:#be31cc')+'}':'');
const ancestor=process.env.DES292_NATIVE_PHASE==='ancestor';
const ancestorSettings=JSON.stringify({preset:'fade-up',duration:.6,delay:0,offset:32,easing:'ease-out',replay:false}).replaceAll('"','&quot;');
const ancestorHtml=html.replace('<div '+layer('target','Entrance target')+'></div>',
 '<section '+layer('parent','Locked parent')+' data-d-locked="true"><div '+layer('target','Locked child')+' data-d-appear-on-scroll="'+ancestorSettings+'"></div></section>');
const ancestorCss=css+rule('parent','position:absolute;left:310px;top:170px;width:400px;height:240px;background:#313f59')+
 rule('target','left:20px;top:20px;width:320px;height:150px');
export const scrollEntranceFixture={name:'Scroll entrance lab',code:{html:ancestor?ancestorHtml:html,css:ancestor?ancestorCss:css,js:'window.entranceAuthor=1;'},
 phone:{html:`<!doctype html><html><body><div ${layer('target','Phone unaffected')}>Phone unchanged</div></body></html>`,css:'body{background:#345981}',js:''}};
export async function verifyScrollEntrance({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const wordsAt=async(name,region=dock)=>{await shot(name);return words(join(folder,name+'.png'),region)};
 const scrollDock=async(direction,count=3)=>{await input({action:'wheel',point:{x:dock.left+150,y:dock.top+310},direction,count});await delay(180)};
 const seek=async(label,name=label,region=dock,scroll=false)=>{
  for(let i=0;i<12;i++){const w=phrase(await wordsAt(name+'-'+i,region),label);if(w&&w.top<region.bottom-8)return w;if(scroll)await scrollDock('down');else await delay(200)}
  throw Error('Missing '+label);
 };
 const save=async()=>{await key('s',['Control']);await delay(700);return JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}))};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.marker));return {h:st[k],c:st[k.replace('index.html','styles.css')],j:st[k.replace('index.html','script.js')],k}};
 const settings=(st,k="target")=>JSON.parse(execFileSync('python3',['-c',`from bs4 import BeautifulSoup
import json,sys
d=BeautifulSoup(sys.stdin.read(),'html.parser');n=d.select_one('[data-d="'+sys.argv[1]+'"]');print(json.dumps(json.loads(n['data-d-appear-on-scroll']) if n and n.has_attr('data-d-appear-on-scroll') else None))`,ids[k]],{input:source(st).h,encoding:'utf8'}));
 const isolated=(st,base)=>{assert.equal(source(st).c,source(base).c);assert.equal(source(st).j,source(base).j);for(const k in base)if(!k.startsWith(source(base).k.replace('index.html','')))assert.equal(st[k],base[k],k+' unaffected')};
 const motion=process.env.DES292_NATIVE_PHASE==='motion', initiallyReduced=motion&&process.env.DES292_REDUCED_INITIAL!=='0';
 await cefBrowser();let anchor;for(let i=0;i<15&&!anchor;i++){let painted=await pixelBounds(motion?[[10,170,255],[165,31,229]]:[[165,31,229]],{...canvas,tolerance:3});anchor=painted.find(r=>r&&r.width>10);if(!anchor)await delay(250)}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const cw=(x,y)=>{let p=world(x,y);return click(p.x,p.y)};
 await cw(90,80);await delay(350);
 const base=await save();
 if(ancestor){
   assert.equal(settings(base)?.preset,'fade-up');
   assert.match(source(base).h,/data-d-locked="true"/);
   const layerPanel=async(open)=>{
     const hdr=await seek('Layers','ancestor-layers');
     const rows=await wordsAt('ancestor-layers-state');
     const expanded=!!phrase(rows,'Locked parent');
     if(expanded!==open){await click(dock.right-20,hdr.top+hdr.height/2);await delay(300);}
   };
   const chooseChild=async()=>{
     await layerPanel(true);
     let words=await wordsAt('ancestor-child-list');
     if(!phrase(words,'Locked child')){
       const parent=await seek('Locked parent','ancestor-parent');
       await click(parent.left-17,parent.top+parent.height/2);await delay(300);
     }
     await at(await seek('Locked child','ancestor-child'));
     await delay(350);await layerPanel(false);await delay(250);
   };
   await chooseChild();
   const header=await seek('Appear on scroll','ancestor-locked-header',dock,true);
   const locked=await wordsAt('ancestor-locked-readonly');
   assert.ok(locked.some(w=>/unlock|locked/i.test(w.text)));
   assert.ok(!phrase(locked,'Duration')&&!phrase(locked,'Preset'));
   await click(dock.right-22,header.top+header.height/2);await delay(300);
   assert.deepEqual(await save(),base,'child of locked parent does not mutate');
   await layerPanel(true);await at(await seek('Locked parent','ancestor-unlock-parent'));await delay(250);
   await key('l',['Control','Shift']);await delay(400);
   const unlocked=await save();assert.doesNotMatch(source(unlocked).h,/data-d-locked="true"/);
   assert.deepEqual(settings(unlocked),settings(base));isolated(unlocked,base);
   await chooseChild();
   const active=await seek('Appear on scroll','ancestor-unlocked-header',dock,true);
   if(!phrase(await wordsAt('ancestor-unlocked-rows'),'Duration')){await at(active);await delay(300)}
   const durationRow=await seek('Duration','ancestor-unlocked-duration',dock,true);
   await click(dock.left+175,durationRow.top+durationRow.height/2);
   await key('a',['Control']);await input({action:'text',text:'1.7'});await key('Return');await delay(400);
   const edited=await save();assert.equal(settings(edited).duration,1.7);isolated(edited,base);
   await key('Escape');await key('z',['Control']);await delay(300);assert.deepEqual(await save(),unlocked);
   console.log('Native physical ancestor lock read-only child, exact refusal, parent unlock and edit/Undo passed');return;
 }
 if(process.env.DES292_NATIVE_PHASE==='multi'){
   const choose=async(label,value)=>{
     let row=await seek(label,'multi-row-'+label,dock,true);await click(dock.left+177,row.top+row.height/2);await delay(300);
     await at(await seek(value,'multi-choice-'+value,{...dock,bottom:all.bottom},false));await delay(400);
   };
   const together=async()=>{
     await key('Escape');await cw(680,300);await cw(90,80);const p=world(880,130);await click(p.x,p.y,{modifiers:['Shift']});await delay(400);
   };
   const openMotion=async(label='multi')=>{
     for(let i=0;i<8;i++){
       let rows=await wordsAt(label+'-behaviour-'+i),beh=phrase(rows,'Behaviour');
       if(beh){let btn=phrase(rows.filter(w=>w.top>beh.top),'Add modifier');if(btn){await at(btn);break;}}
       await scrollDock('down',4);
     }
     await at(await seek('Motion',label+'-motion',dock,true));await delay(250);
   };
   const add=async()=>{
     await openMotion();
     await at(await seek('Appear on scroll','multi-appear',dock,true));await delay(400);
   };
   await together();await add();let both=await save();
   assert.deepEqual(settings(both,'marker'),settings(both,'peer'));
   assert.equal(settings(both,'marker').preset,'fade-in');isolated(both,base);
   await choose('Preset','Slide right');both=await save();assert.equal(settings(both,'marker').preset,'slide-right');assert.deepEqual(settings(both,'marker'),settings(both,'peer'));
   await key('Escape');await cw(680,300);await cw(90,80);await delay(300);let header=await seek('Appear on scroll','single-header',dock,true);
   let row=phrase(await wordsAt('single-rows'),'Preset');
   if(!row){await at(header);await delay(300)}
   await choose('Preset','Fade down');const mixed=await save();assert.equal(settings(mixed,'marker').preset,'fade-down');assert.equal(settings(mixed,'peer').preset,'slide-right');
   await together();header=await seek('Appear on scroll','mixed-header',dock,true);await shot('mixed-settings-before-remove');
   await click(dock.right-22,header.top+header.height/2);await delay(350);
   const removed=await save();assert.deepEqual(removed,base,'mixed x restores source');await key('Escape');await key('z',['Control']);await delay(350);assert.deepEqual(await save(),mixed,'one Undo restores both different values');
   await key('Escape');await cw(680,300);await cw(90,80);await key('l',['Control','Shift']);await delay(350);const locked=await save();assert.match(source(locked).h,/data-d-locked="true"/);
   // Existing locked modifier remains readable, but no editable field or
   // remove control remains in Properties. Repeating the prior remove
   // click must leave the exact locked document unchanged.
   const lockedHeader=await seek('Appear on scroll','locked-existing',dock,true);
   let lockedRows=await wordsAt('locked-modifier-inspector');
   assert.ok(lockedRows.some(w=>/unlock|locked/i.test(w.text)),'explicit lock explanation');
   assert.ok(!phrase(lockedRows,'Duration'),'locked duration is not editable');
   assert.ok(!phrase(lockedRows,'Preset'),'locked preset is not editable');
   await click(dock.right-22,lockedHeader.top+lockedHeader.height/2);await delay(350);assert.deepEqual(await save(),locked);
   assert.equal(settings(locked,'marker').preset,'fade-down');await key('Escape');await key('z',['Control']);await delay(350);assert.deepEqual(await save(),mixed);
   // Restore normal unlocked editing, then create a plain locked peer.
   await key('Escape');await cw(680,300);await cw(880,130);await delay(300);
   header=await seek('Appear on scroll','peer-remove',dock,true);
   await click(dock.right-22,header.top+header.height/2);await delay(350);
   const plain=await save();assert.equal(settings(plain,'peer'),null);
   await cw(880,130);await key('l',['Control','Shift']);await delay(350);
   const plainLocked=await save();assert.equal(settings(plainLocked,'peer'),null);assert.match(source(plainLocked).h,/data-d-locked="true"/);
   const lockedMenu=async(label,baseline)=>{
     await seek('Unlock',label+'-notice',dock,true);
     await openMotion(label);
     // The modal list still offers its unrelated controls but must not
     // expose an interactive entrance entry. The explanatory line may
     // itself contain the modifier name, so limit the text check to rows
     // following the actual Transition menu item.
     const menu=await wordsAt(label+'-menu');
     const transition=phrase(menu,'Transition');assert.ok(transition,'real Motion submenu opened');
     const keys=phrase(menu,'Keyframes');assert.ok(keys);
     const option=phrase(menu.filter(w=>w.top>=Math.min(transition.top,keys.top)),'Appear on scroll');
     if(option)assert.ok(option.top<Math.min(transition.top,keys.top)||option.top>Math.max(transition.top,keys.top)+80,'no locked Appear on scroll option in Motion list');
     await key('Escape');await delay(200);assert.deepEqual(await save(),baseline,'locked Add route unchanged');
   };
   await lockedMenu('locked-add',plainLocked);
   // A locked peer retained in a mixed selection cannot enable Add/edit
   // against the unlocked member either. No partial source mutation.
   const p=world(90,80);await click(p.x,p.y,{modifiers:['Shift']});await delay(350);
   const mixedLockedRows=await wordsAt('mixed-locked-inspector');
   assert.ok(mixedLockedRows.some(w=>/unlock|locked/i.test(w.text)));
   assert.deepEqual(await save(),plainLocked);
   console.log('Native multi modifier shared edit, mixed × atomic Undo, locked existing/field/remove and plain Add/mixed refusal passed');
   return;
 }
 // Offscreen artwork is selectable via its ordinary Layers row.
 const layers=await seek('Layers','layers-header');
 let layerRows=await wordsAt('layers-before');
 if(!phrase(layerRows,'Entrance target')){await click(dock.right-20,layers.top+layers.height/2);await delay(400)}
 let target=await seek('Entrance target','layer-target',dock);
 await at(target);await delay(400);await shot('selected-offscreen-target');
 // Collapse Layers if open so Properties gets its normal full height.
 const activeLayers=await seek('Layers','layers-active');
 await click(dock.right-20,activeLayers.top+activeLayers.height/2);await delay(250);
 for(let i=0;i<8;i++){let rows=await wordsAt('behaviour-add-'+i),beh=phrase(rows,'Behaviour');if(beh){let add=phrase(rows.filter(w=>w.top>beh.top),'Add modifier');if(add){await at(add);break;}}await scrollDock('down',4);}
 await at(await seek('Motion','motion-menu',dock,true));await delay(200);
 await at(await seek('Appear on scroll','appear-menu',dock,true));await delay(500);
 let added=await save();assert.equal(settings(added)?.preset,'fade-in');isolated(added,base);
 const choice=async(label,value)=>{
   let row=await seek(label,'row-'+label,dock,true);await click(dock.left+177,row.top+row.height/2);await delay(300);
   await at(await seek(value,'choice-'+value,{...dock,bottom:all.bottom},false));await delay(400);
 };
 for(const [label,id] of (['preview','motion'].includes(process.env.DES292_NATIVE_PHASE)?[['Fade up','fade-up']]:[['Fade up','fade-up'],['Fade down','fade-down'],['Slide left','slide-left'],['Slide right','slide-right'],['Scale in','scale-in'],['Fade in','fade-in'],['Fade up','fade-up']])){
   await choice('Preset',label);assert.equal(settings(await save())?.preset,id);
 }
 const num=async(label,value)=>{
   const row=await seek(label,'number-'+label,dock,true);await click(dock.left+175,row.top+row.height/2);await key('a',['Control']);await input({action:'text',text:String(value)});await key('Return');await delay(450);
 };
 await num('Duration',1.2);await num('Delay',motion?3:0.9);await num('Offset',48);
 await choice('Easing','Linear');
 await at(await seek('Replay','replay-mode',dock,true));await delay(400);
 const configured=await save();assert.deepEqual(settings(configured),{preset:'fade-up',duration:1.2,delay:motion?3:0.9,offset:48,easing:'linear',replay:true});isolated(configured,base);await shot('entrance-configured');
 // Actual interactive Preview scrolls an initially offscreen target into view.
 await cw(90,80);await delay(250);
 if(motion&&process.env.DES292_PLAY==='1')await key('space',['Shift']);else await key('Return',['Control']);
 const waitPaint=async(rgb,filter,region=all,limit=9000)=>{const end=Date.now()+limit;while(Date.now()<end){let [r]=await pixelBounds([rgb],{...region,tolerance:4});if(r&&filter(r))return r;await delay(100)}throw Error('No paint '+rgb)};
 const frame=await waitPaint([226,193,145],r=>r.width>800&&r.height>500);
 const preview={left:frame.x,top:frame.y,right:frame.x+frame.width,bottom:frame.y+frame.height};
 const pivot={x:Math.round(frame.x+frame.width*.55),y:Math.round(frame.y+frame.height*.5)};
 const scroll=async(direction,count)=>{await input({action:'wheel',point:pivot,direction,count});await delay(100)};
 if(motion){
   const setReduced=async(value)=>{await writeFile(join(folder,'mock-reduced-motion'),value?'1':'0');};
   const marker=rgb=>waitPaint(rgb,r=>r.width>25,preview);
   const targetPaint=()=>pixelBounds([[19,182,154]],{...preview,tolerance:3});
   const enter=async(color)=>{for(let i=0;i<12;i++){await scroll('down',2);let [s]=await pixelBounds([color],{...preview,tolerance:4});if(s&&s.width>50)return;}throw Error('Missing viewport sentinel');};
   await marker(initiallyReduced?[10,170,255]:[165,31,229]);
   await shot('native-media-initial');
   if(initiallyReduced){
     await enter([190,49,204]);
     await waitPaint([19,182,154],r=>r.width>80,preview,1200);await shot('native-reduced-immediate');
     for(let i=0;i<4;i++)await scroll('up',7);
     await marker([10,170,255]);
     await setReduced(false);await marker([165,31,229]);await shot('native-media-false');
   }
   await enter([239,82,28]);
   let [pending]=await targetPaint();assert.ok(!pending||pending.width<25,'ordinary native motion respects actual delay');
   await shot('native-normal-delay');
   await setReduced(true);
   await waitPaint([190,49,204],r=>r.width>50,preview,1800);
   await waitPaint([19,182,154],r=>r.width>80,preview,1000);await shot('native-reduced-during-delay');
   await key('Escape');await delay(400);
   assert.deepEqual(await save(),configured,'platform preference does not edit the document');
   console.log('Private portal initial/updated author CSS media, real native immediate reduced/ordinary delay/setting change while pending, exact source and '+(process.env.DES292_PLAY==='1'?'Play':'Preview')+' passed');
   return;
 }
 let [notVisible]=await pixelBounds([[19,182,154]],{...preview,tolerance:3});assert.ok(!notVisible||notVisible.width<25,'target initially below viewport');
 for(let i=0;i<12;i++){await scroll('down',2);let [s]=await pixelBounds([[239,82,28]],{...preview,tolerance:4});if(s&&s.width>50){await shot('entered-during-delay');break;}}
 let [pending]=await pixelBounds([[19,182,154]],{...preview,tolerance:3});assert.ok(!pending||pending.width<25,'entry delay keeps target concealed');
 const shown=await waitPaint([19,182,154],r=>r.width>80,preview);await shot('preview-revealed');assert.ok(shown);
 for(let i=0;i<4;i++)await scroll('up',7);
 await waitPaint([165,31,229],r=>r.width>30,preview);await delay(250);
 for(let i=0;i<12;i++){await scroll('down',2);let [s]=await pixelBounds([[239,82,28]],{...preview,tolerance:4});if(s&&s.width>50)break;}
 let [replayPending]=await pixelBounds([[19,182,154]],{...preview,tolerance:3});assert.ok(!replayPending||replayPending.width<25,'Replay arms again on scroll exit');
 await waitPaint([19,182,154],r=>r.width>80,preview);await shot('preview-replayed');await key('Escape');await delay(400);
 // Re-select the offscreen layer through the Layers panel; × is one Undo.
 const lh=await seek('Layers','layers-reopen');await click(dock.right-20,lh.top+lh.height/2);await delay(300);await at(await seek('Entrance target','target-reselect',dock));await delay(350);
 const lh2=await seek('Layers','layers-collapse');await click(dock.right-20,lh2.top+lh2.height/2);await delay(300);
 let hdr=await seek('Appear on scroll','remove-entrance',dock,true);
 await click(dock.right-22,hdr.top+hdr.height/2);await delay(500);
 let removed=await save();assert.equal(settings(removed),null);assert.deepEqual(removed,base,'removal restores exact code');
 await key('Escape');await key('z',['Control']);await delay(400);assert.deepEqual(await save(),configured,'single Undo restores modifier');
 await writeFile(join(folder,'scroll-entrance-source.json'),JSON.stringify({ids,configured:source(configured)}));
 console.log('Native Behaviour entrance presets/controls, real Preview scroll delay/replay, one-step remove/undo and exact layout isolation passed');
}
