import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','a','b','modal','field','close','peer'].map(k=>[k,randomUUID()]));
const layer=(k,n,kind='box')=>`data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${n}"`;
const markup=`<!doctype html><html><body><div ${layer('anchor','Marker')}></div><button ${layer('a','First trigger','button')}>Open first</button><button ${layer('b','Second trigger','button')}>Open second</button><section ${layer('modal','Modal panel')}><input ${layer('field','Input','input')}><button ${layer('close','Close control','button')}>Close</button></section><div ${layer('peer','Untouched peer')}></div></body></html>`;
const rule=(id,body)=>`[data-d="${ids[id]}"]{${body}}`;
const code={html:markup,css:'html,body{margin:0;background:#e2c191;min-height:100%}'+
 rule('anchor','position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5')+
 rule('a','position:absolute;left:200px;top:120px;width:220px;height:100px;background:#1d48a5;color:#fff;border:none;font-size:26px')+
 rule('b','position:absolute;left:200px;top:300px;width:220px;height:100px;background:#204177;color:#fff;border:none;font-size:26px')+
 rule('modal','position:absolute;left:500px;top:150px;width:340px;height:260px;display:flex;flex-direction:column;background:#13b69a;box-sizing:border-box;padding:20px;gap:15px')+
 rule('field','width:100%;height:45px;border:3px solid #fff;box-sizing:border-box;background:#090f33;color:white;outline:none')+
 rule('close','width:100%;height:45px;border:none;background:#b02d53;color:white;font-size:24px')+
 rule('peer','position:absolute;left:1050px;top:90px;width:140px;height:100px;background:#2493ff')+
 `[data-d="${ids.field}"]:focus{border-color:#ffff00}[data-d="${ids.close}"]:focus{background:#f9a61a}[data-d="${ids.a}"]:focus{background:#6c22c1}[data-d="${ids.b}"]:focus{background:#6c22c1}`,js:'window.testAuthor=1;'};
export const overlayActionsFixture={name:'Overlay actions lab',pin:{id:randomUUID(),hex:'#a15cdd'},code,phone:{html:`<!doctype html><html><body><button ${layer('a','Phone trigger','button')}>Phone only</button><section ${layer('modal','Phone panel')}>Phone panel visible</section></body></html>`,css:'body{background:#345981}section{background:#17e1a1}',js:''}};
export async function verifyOverlayActions({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:window.y+window.height-28};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
 const at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const scroll=async(direction,count=5)=>{await input({action:'wheel',point:{x:dock.left+135,y:direction==='down'?dock.bottom-65:dock.top+150},direction,count});await delay(180)};
 const panels=async name=>{await shot(name);return words(join(folder,name+'.png'),dock)};
 const seek=async(label,name=label,region=dock,scrollDown=false)=>{for(let i=0;i<10;i++){await shot(name+'-'+i);const w=phrase(await words(join(folder,name+'-'+i+'.png'),region),label);if(w&&w.top<region.bottom-10)return w;if(scrollDown)await scroll('down',3);else await delay(180)}throw Error('Missing '+label)};
 await cefBrowser();let anchor;for(let i=0;i<10&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(300);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const cw=(x,y)=>{const p=world(x,y);return click(p.x,p.y)};
 const save=async()=>{await key('s',['Control']);await delay(650);return JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/') or k=='pointers'}))`,path],{encoding:'utf8'}))};
 const pointers=st=>JSON.parse(st.pointers??'[]');
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes('First trigger'));return {h:st[k],c:st[k.replace('index.html','styles.css')],k,pointers:pointers(st)}};
 const onlyPointers=(before,after)=>{for(const k of Object.keys(before).filter(k=>k!=='pointers'))assert.equal(after[k],before[k],k)};
 const base=await save();
 const phase=process.env.GPUI_EDITOR_OVERLAY_PHASE??'behaviour';
 if(phase==='pointer'){
   await click(window.x+50,window.y+398);await cw(300,165);await delay(250);await cw(650,385);await delay(500);await shot('pointer-composer');
   // The ordinary pointer Request remains available, with a separate
   // deterministic Open overlay action that does not send a request.
   let action=await seek('Open overlay','pointer-overlay-action',canvas);await at(action);await delay(600);
   let st=await save();assert.equal(pointers(st).length,1);assert.equal(pointers(st)[0].play.kind,'openOverlay');onlyPointers(base,st);
   await shot('pointer-configured');await writeFile(join(folder,'overlay-source.json'),JSON.stringify(source(st)));
   await key('Delete');await delay(500);let removed=await save();assert.equal(pointers(removed).length,0);onlyPointers(base,removed);
   await key('z',['Control']);await delay(350);assert.deepEqual(await save(),st);
   await key('Escape');await click(window.x+50,window.y+398);await cw(300,165);await delay(250);await cw(300,350);await delay(500);await shot('ordinary-pointer-ai-composer');
   const ordinary=await words(join(folder,'ordinary-pointer-ai-composer.png'),canvas);
   assert.ok(phrase(ordinary,'What should happen here?')||phrase(ordinary,'Global'),'ordinary pointer request remains available');
   assert.ok(!phrase(ordinary,'Open overlay'),'non-frame pointer has no built-in overlay button');
   console.log('Actual Pointer no-AI action, deletion and exact Undo passed');return;
 }
 await cw(300,165);await delay(450);await scroll('down',10);
 let add;for(let i=0;i<9&&!add;i++){let rows=await panels('beh-add-'+i),beh=phrase(rows,'Behaviour');if(beh)add=phrase(rows.filter(w=>w.top>beh.top),'Add modifier');if(!add)await scroll('down',3);}
 assert.ok(add,'Behaviour Add modifier');await at(add);await delay(350);
 await at(await seek('Actions','actions-menu',dock,true));await delay(300);
 await at(await seek('Open overlay','overlay-menu',dock,true));await delay(450);
 await at(await seek('Choose frame','overlay-target',dock,true));await delay(250);
 await at(await seek('Modal panel','target-option',dock));await delay(1100);await shot('target-chosen');
 let added=await save();assert.equal(pointers(added).length,1);assert.equal(pointers(added)[0].play.kind,'openOverlay');assert.equal(pointers(added)[0].to.elementId,ids.modal);onlyPointers(base,added);
 let p=await seek('Placement','placement',dock,true);await click(dock.left+178,p.top+p.height/2);await delay(250);await at(await seek('Right','right-option',dock));await delay(400);
 let dim=await seek('Dim backdrop','dim-row',dock,true);await click(dock.right-53,dim.top+dim.height/2);await delay(350);
 let close=await seek('Close target','close-target',dock,true);await click(dock.left+178,close.top+close.height/2);await delay(250);await at(await seek('Close control','close-option',dock));await delay(500);
 let configured=await save();let settings=pointers(configured)[0].play.settings;assert.deepEqual([settings.placement,settings.dim,settings.close],['right',false,ids.close]);onlyPointers(base,configured);
 await writeFile(join(folder,'overlay-source.json'),JSON.stringify(source(configured)));await shot('overlay-settings');
 // Actual Preview at Desktop width. Its frame marker yields exact viewport scale.
 await cw(350,700);await key('Return',['Control']);
 const waitPaint=async(rgb,filter,region=all)=>{let until=Date.now()+9000;while(Date.now()<until){let [r]=await pixelBounds([rgb],{...region,tolerance:5});if(r&&filter(r))return r;await delay(130)}throw Error('No paint '+rgb)};
 const previewFrame=await waitPaint([226,193,145],r=>r.width>800&&r.height>500);
 const ps=previewFrame.width/1440;const view=(x,y)=>({x:Math.round(previewFrame.x+x*ps),y:Math.round(previewFrame.y+y*ps)});
 const pvc=(x,y)=>{let p=view(x,y);return click(p.x,p.y)};
 const previewRegion={left:previewFrame.x,top:previewFrame.y,right:previewFrame.x+previewFrame.width,bottom:previewFrame.y+previewFrame.height};
 await pvc(300,165);let modal=await waitPaint([19,182,154],r=>r.width>150,previewRegion);await shot('right-overlay-preview');
 assert.ok(Math.abs(modal.x+modal.width-previewRegion.right)<10,'drawer reaches right edge '+JSON.stringify({modal,previewRegion}));assert.ok(Math.abs(modal.width-340*ps)<10,'drawer width '+JSON.stringify({modal,ps}));
 await waitPaint([255,255,0],r=>r.width>60,previewRegion); // first input focus
 await key('Tab');await waitPaint([249,166,26],r=>r.width>100,previewRegion);
 await key('Tab');await waitPaint([255,255,0],r=>r.width>60,previewRegion);
 await key('Escape');await delay(450);await waitPaint([108,34,193],r=>r.width>80,previewRegion);await shot('escape-focus-restored');
 await pvc(300,165);await waitPaint([19,182,154],r=>r.width>150,previewRegion);
 await click(modal.x+modal.width/2,modal.y+100*ps);await delay(350);
 await waitPaint([108,34,193],r=>r.width>80,previewRegion); // explicit close control
 await pvc(300,165);await waitPaint([19,182,154],r=>r.width>150,previewRegion);
 // Backdrop click is unambiguously outside the drawer.
 await pvc(100,700);await waitPaint([108,34,193],r=>r.width>80,previewRegion);
 await key('Escape');await delay(650);await shot('preview-closed');
 await key('space',['Shift']);await waitPaint([165,31,229],r=>r.width>45);await pvc(300,165);
 await waitPaint([19,182,154],r=>r.width>150,previewRegion);await shot('play-overlay');
 await key('Escape');await delay(400);await waitPaint([108,34,193],r=>r.width>80,previewRegion);
 await key('Escape');await delay(650);
 // Behaviour removal atomically deletes its owned pointer; undo restores.
 await cw(300,165);await delay(400);await scroll('down',10);let hdr=await seek('Open overlay','remove-overlay',dock,true);await click(dock.right-22,hdr.top+hdr.height/2);await delay(500);
 let removed=await save();assert.equal(pointers(removed).length,0);onlyPointers(base,removed);
 await key('z',['Control']);await delay(350);assert.deepEqual(await save(),configured);
 console.log('Actual Behaviour Open overlay, target/placement/dim/close, CEF focus trap/Escape/backdrop, exact remove/Undo and source isolation passed');
}
