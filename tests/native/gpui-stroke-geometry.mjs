import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase,clipboardText} from './gpui-floating-panel.mjs';
const regression=process.env.GPUI_EDITOR_STROKE_PHASE==='regression';
const cssOwned=process.env.GPUI_EDITOR_STROKE_PHASE==='css-owned';
const ids=Object.fromEntries(['anchor','box','closed','open','line','peer'].map(k=>[k,randomUUID()]));
const tag=(k,kind,label)=>`id="${k}" data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${label}"`;
const svg=(d,extra='')=>`<svg width="100%" height="100%" viewBox="0 0 1000 1000" preserveAspectRatio="none" style="display:block;overflow:visible"><path d="${d}" fill="none" stroke="#ed3344" stroke-width="10" vector-effect="non-scaling-stroke" ${extra}/></svg>`;
const baseHtml=`<!doctype html><html><body><main><div ${tag('anchor','box','Anchor')}></div><div ${tag('box','box','Border box')}></div><div ${tag('closed','path','Closed vector')}>${svg('M0 0 L1000 0 L1000 1000 L0 1000 Z').replace('fill="none"','fill="#37b545"')}</div><div ${tag('open','path','Open curve')}>${svg('M0 500 C300 100 700 900 1000 500')}</div><div ${tag('line','line','Straight line')}><svg width="100%" height="100%" viewBox="0 0 300 60" preserveAspectRatio="none" style="display:block;overflow:visible"><line x1="0" y1="30" x2="300" y2="30" stroke="#ed3344" stroke-width="10" vector-effect="non-scaling-stroke"/></svg></div><div ${tag('peer','box','Peer')}></div></main></body></html>`;
const baseCss=`html,body{margin:0;background:#243649}main{position:relative;height:900px}#anchor{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}#box{position:absolute;left:180px;top:100px;width:240px;height:140px;border:10px solid #ed3344;border-radius:24px;box-sizing:border-box;background:#37b545}#closed{position:absolute;left:520px;top:100px;width:260px;height:140px}#open{position:absolute;left:180px;top:340px;width:300px;height:100px}#line{position:absolute;left:560px;top:360px;width:300px;height:60px}#peer{position:absolute;left:950px;top:180px;width:100px;height:90px;background:#16a3ee}`;
const html=regression?baseHtml.replace('M0 500 C300 100 700 900 1000 500" fill="none" stroke="#ed3344"','M0 500 C300 100 700 900 1000 500" fill="none" stroke="var(--project-stroke)"').replace('viewBox="0 0 300 60"','viewBox="0 0 1000 1000"').replace('x1="0" y1="30" x2="300" y2="30"','x1="130" y1="220" x2="870" y2="790"'):cssOwned?baseHtml.replace('M0 500 C300 100 700 900 1000 500" fill="none" stroke="#ed3344" stroke-width="10"','M0 500 C300 100 700 900 1000 500" fill="none"'):baseHtml;
const css=regression?baseCss.replace('width:300px;height:60px','width:425px;height:150px')+':root{--project-stroke:#ed4367}@layer author{#closed path{stroke-linecap:square!important;stroke-linejoin:bevel!important}}':cssOwned?baseCss+':root{--project-stroke:#ed4367}#open svg path{stroke:var(--project-stroke);stroke-width:16px}@layer author{#closed path{stroke:#13bf85!important}}':baseCss;
export const strokeFixture={name:'Stroke geometry lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html,css,js:''},phone:{html:`<!doctype html><html><body><div ${tag('box','box','Phone box')}>Phone</div></body></html>`,css:'div {color:blue}',js:''}};
export async function verifyStrokeGeometry({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const at=w=>click(w.left+w.width/2,w.top+w.height/2);
 const panel=async name=>{await shot(name);return words(join(folder,name+'.png'),dock);};
 const scroll=async(dir,count)=>{await input({action:'wheel',point:{x:(regression||cssOwned)?dock.right-7:dock.left+130,y:dir==='down'?dock.top+355:dock.top+165},direction:dir,count});await delay(170);};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250)}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 let currentTarget,currentLayer;const select=async(x,y)=>{currentLayer=null;currentTarget=[x,y];const p=world(x,y);await click(p.x,p.y);await delay(320);};
 const selectLayer=async label=>{await shot('select-layer-'+label);const visible=await words(join(folder,'select-layer-'+label+'.png'),{...dock,top:dock.bottom-350});const row=phrase(visible,label)||phrase(visible,label.replaceAll(" ",""));assert.ok(row,'visible Layers row '+label);await at(row);await delay(320);currentLayer=label;currentTarget=null;};
 const deselect=async()=>{await click(canvas.right-35,canvas.bottom-35);await delay(200)};
 const saved=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys\nfrom pathlib import Path\nwith sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:\n m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async()=>{await key('s',['Control']);await delay(1300);return saved()};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const initial=await save();
 const before=await panel('stroke-initial');let layers=phrase(before,'Layers');if(layers){await click(dock.right-18,layers.top+layers.height/2);await delay(350);}
 const find=async label=>{await scroll('up',12);for(let i=0;i<15;i++){const r=phrase(await panel('seek-'+label+'-'+i),label);if(r&&r.top>dock.top+25&&r.top<dock.bottom-25)return r;await scroll('down',3);}throw Error('Missing '+label)};
 const choose=async(label,value)=>{const r=await find(label);await click(dock.right-38,r.top+r.height/2);await delay(150);let menu=await panel('menu-'+label+'-'+value);let opt=phrase(menu.filter(w=>w.top>r.top+3),value)||phrase(menu,value);if(!opt){await scroll('down',2);menu=await panel('menu-scroll-'+label+'-'+value);opt=phrase(menu,value);}assert.ok(opt,'option '+value+' for '+label);await at(opt);await delay(650);await shot('chosen-'+label+'-'+value);if(currentLayer)await selectLayer(currentLayer);else if(currentTarget)await select(...currentTarget);};
 const numeric=async(label,value)=>{const r=await find(label);await click(dock.right-(label==='Width'?126:77),r.top+r.height/2);await delay(180);await key('a',['Control']);await input({action:'text',text:String(value)});await delay(150);await key('Return');await delay(600);if(currentLayer)await selectLayer(currentLayer);else if(currentTarget)await select(...currentTarget);};
 const pixels=async(name,coords)=>{await deselect();await shot(name);return JSON.parse(execFileSync('python3',['-c',`from PIL import Image\nimport json,sys\nim=Image.open(sys.argv[1]).convert('RGB');print(json.dumps([im.getpixel((p['x'],p['y'])) for p in json.loads(sys.argv[2])]))`,join(folder,name+'.png'),JSON.stringify(coords.map(([x,y])=>world(x,y)))],{encoding:'utf8'}));};
 const near=(p,q,t=10)=>p.every((v,i)=>Math.abs(v-q[i])<=t);
 const undo=async(st)=>{await deselect();await key('z',['Control']);await delay(350);assert.deepEqual(await save(),st)};
 const redo=async(st)=>{await deselect();await key('z',['Control','Shift']);await delay(350);assert.deepEqual(await save(),st)};
 if(cssOwned){
  await selectLayer('Open curve');
  // Both values are accurately visible but non-interactive when authored CSS
  // owns the actual SVG path, not the wrapper.
  const verifyLocked=async(label,value)=>{
   const row=await find(label);const name='owned-'+label;const visible=await panel(name);
   const nearby=visible.filter(w=>Math.abs(w.top-row.top)<40);
   assert.ok(phrase(nearby,'Authored CSS'),'authored read-only '+label);
   if(value.startsWith('#')){
    const crop=join(folder,name+'-hex.png');
    execFileSync('python3',['-c',`from PIL import Image,ImageOps
import sys
im=Image.open(sys.argv[1]).convert('L').crop(tuple(map(int,sys.argv[3:7])));ImageOps.autocontrast(im).resize((im.width*5,im.height*5),Image.Resampling.LANCZOS).save(sys.argv[2])`,join(folder,name+'.png'),crop,Math.floor(dock.left+88),Math.floor(row.top+10),Math.ceil(dock.right-12),Math.ceil(row.top+30)]);
    const hex=execFileSync('tesseract',[crop,'stdout','--psm','7','-c','tessedit_char_whitelist=#0123456789abcdef'],{encoding:'utf8',stdio:['ignore','pipe','ignore']}).trim();
    assert.equal(hex,value,'visible resolved hex '+label);
   }else assert.ok(phrase(nearby,value)||phrase(nearby,value.replaceAll(' ','')),'visible value '+label+' '+value);
   const before=await save();await click(dock.right-50,row.top+row.height/2);await delay(200);assert.deepEqual(await save(),before,'locked row did not alter source');
  };
  await verifyLocked('Stroke','#ed4367');await verifyLocked('Stroke width','16 px');
  await choose('End','Triangle');let marker=await save();assert.match(source(marker).h,/data-d-stroke-end="triangle"/);
  assert.ok(source(marker).c.includes('stroke:var(--project-stroke);stroke-width:16px'));
  await choose('Start','Circle');let both=await save();assert.match(source(both).h,/data-d-stroke-start="circle"/);await undo(marker);await redo(both);
  await writeFile(join(folder,'stylesheet-source.json'),JSON.stringify(source(both)));
  // Actual CSS-only marker ink must remain near the nominal strokeWidth
  // geometry, not expand when generic authored path CSS matches a glyph.
  await deselect();await shot('owned-marker-paint');
  const [ink]=await pixelBounds([[237,67,103]],{...canvas,tolerance:4});
  assert.ok(ink,'CSS-only marker artwork visible');
  const a=world(145,355),b=world(481,462);
  assert.ok(Math.abs(ink.x-a.x)<=5&&Math.abs(ink.y-a.y)<=5&&Math.abs(ink.x+ink.width-b.x)<=6&&Math.abs(ink.y+ink.height-b.y)<=6,'nominal marker paint bounds: '+JSON.stringify(ink));
  // Layered CSS owns only stroke colour. Width remains independently editable.
  await selectLayer('Closed vector');await verifyLocked('Stroke','#13bf85');await numeric('Stroke width',20);let widened=await save();
  assert.notDeepEqual(widened,both);assert.match(source(widened).h,/stroke-width="20"/);assert.equal(source(widened).c,source(both).c);
  await undo(both);await redo(widened);await writeFile(join(folder,'mixed-owned-source.json'),JSON.stringify(source(widened)));
  console.log('DES287 CSS-owned stroke real UI verified');return;
 }
 if(regression){
  await selectLayer('Closed vector');
  for(const label of ['Cap','Join']){
   const r=await find(label);const visible=await panel('guard-'+label);const authored=phrase(visible.filter(w=>Math.abs(w.top-r.top)<12),'Authored CSS');
   assert.ok(authored,'truthful authored guard '+label);
   await click(dock.right-50,r.top+r.height/2);await delay(200);assert.deepEqual(await save(),initial,'read-only guard writes nothing');
  }
  await selectLayer('Open curve');await choose('Start','Circle');let token=await save();assert.match(source(token).h,/stroke="var\(--project-stroke\)"/);
  assert.match(source(token).h,/data-d-stroke-start="circle"/);await shot('token-real-stroke');
  await selectLayer('Straight line');await choose('Start','Circle');await choose('End','Diamond');
  let angled=await save();const defs=v=>(source(v).h.match(/<defs data-d-stroke-def="(?:start|end)"[^>]*>.*?<\/defs>/g)||[]).slice(-2);
  assert.ok(defs(angled).every(x=>x.includes('matrix(')),'both anisotropic marker corrections exist');
  await numeric('Stroke width',24);let width24=await save();assert.match(source(width24).h,/<line[^>]+stroke-width="24"/);
  assert.deepEqual(defs(width24),defs(angled),'paint-only width preserves measured marker transforms');
  await undo(angled);await redo(width24);
  await writeFile(join(folder,'width24-source.json'),JSON.stringify(source(width24)));await selectLayer('Straight line');
  // Layout width moves the line's midpoint; update selection to the moved artwork.
  await numeric('Width',510);let resized=await save();assert.notDeepEqual(resized,width24);assert.ok(/width:\s*510px/.test(source(resized).c)||/width:\s*510px/.test(source(resized).h));
  assert.notDeepEqual(defs(resized),defs(width24),'resize recomputes marker transforms');await writeFile(join(folder,'resized-source.json'),JSON.stringify(source(resized)));
  await selectLayer('Straight line');let point=world(815,436);await input({action:'click',point,button:3});await delay(350);await shot('stroke-copy-menu');
  const menu=await words(join(folder,'stroke-copy-menu.png'),{left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height});const copy=phrase(menu,'Copy as SVG');assert.ok(copy,'selection Copy as SVG menu');await at(copy);await delay(1500);
  const standalone=await clipboardText();assert.ok(standalone.includes('<marker')&&standalone.includes('context-stroke')&&!standalone.includes('data:image/png'));
  await writeFile(join(folder,'selection.svg'),standalone);await deselect();await shot('stroke-final');console.log('DES287 actual V5 regression workflow complete');return;
 }
 if(process.env.GPUI_EDITOR_STROKE_PHASE!=='vector'){
 // Actual CSS box border and SVG closed outline share the alignment geometry.
 await select(300,170);await choose('Align','Outside');let boxOutside=await save();assert.match(source(boxOutside).h,/data-d-stroke-box-align="outside"/);let p=await pixels('box-outside',[[175,170],[185,170],[192,170],[300,170]]);
 console.log('box outside',p);assert.ok(near(p[0],[237,51,68])&&near(p[1],[55,181,69])&&near(p[2],[55,181,69]));
 await select(300,170);await choose('Align','Center');let boxCenter=await save();assert.match(source(boxCenter).h,/data-d-stroke-box-align="center"/);await undo(boxOutside);await redo(boxCenter);await select(300,170);await choose('Align','Inside');let boxInside=await save();assert.ok(!source(boxInside).h.includes('data-d-stroke-box-align'));
 await select(620,170);await choose('Align','Inside');let inside=await save();assert.match(source(inside).h,/data-d-stroke-align="inside"/);let c=await pixels('path-inside',[[513,170],[528,170],[540,170],[620,170]]);console.log('path inside',c);assert.ok(near(c[0],[36,54,73])&&near(c[1],[237,51,68])&&near(c[2],[55,181,69]));
 await select(620,170);await choose('Align','Outside');let outside=await save();assert.match(source(outside).h,/data-d-stroke-align="outside"/);c=await pixels('path-outside',[[518,170],[528,170],[540,170],[620,170]]);console.log('path outside',c);assert.ok(near(c[0],[237,51,68])&&near(c[1],[55,181,69]));await undo(inside);await redo(outside);
 if(process.env.GPUI_EDITOR_STROKE_PHASE==='align'){await writeFile(join(folder,'stroke-align-source.json'),JSON.stringify(source(outside)));return;}
 }
 await select(330,390);await choose('Cap','Square');let capped=await save();assert.match(source(capped).h,/stroke-linecap="square"/);
 await choose('Join','Bevel');let joined=await save();assert.match(source(joined).h,/stroke-linejoin="bevel"/);
 await choose('Line style','Dashed');let dashed=await save();assert.match(source(dashed).h,/stroke-dasharray="30 20"/);
 await numeric('Dash',18);let d=await save();assert.match(source(d).h,/stroke-dasharray="18 20"/);
 await numeric('Gap',7);let gap=await save();assert.match(source(gap).h,/stroke-dasharray="18 7"/);
 await choose('Start','Arrow');let arrow=await save();assert.match(source(arrow).h,/data-d-stroke-start="arrow"/);
 await choose('End','Triangle');let triangle=await save();assert.match(source(triangle).h,/data-d-stroke-end="triangle"/);await undo(arrow);await redo(triangle);
 await select(650,390);await choose('Start','Circle');let circle=await save();assert.match(source(circle).h,/data-d-stroke-start="circle"/);await choose('End','Diamond');let diamond=await save();assert.match(source(diamond).h,/data-d-stroke-end="diamond"/);
 await numeric('Stroke width',16);let wide=await save();assert.match(source(wide).h,/<line[^>]*stroke-width="16"/);await undo(diamond);await redo(wide);
 await select(650,390);await numeric('Width',360);let resized=await save();assert.notDeepEqual(resized,wide,'actual non-square line resize persists');assert.ok(/width:\s*360px/.test(source(resized).c)||/width:\s*360px/.test(source(resized).h),'width persists on target');
 assert.match(source(resized).h,/data-d-stroke-end="diamond"/);
 await writeFile(join(folder,'stroke-source.json'),JSON.stringify(source(resized)));
 // Actual selection SVG command, using the editor's context menu and clipboard.
 await select(650,390);let point=world(650,390);await input({action:'click',point,button:3});await delay(350);await shot('stroke-copy-menu');
 const menu=await words(join(folder,'stroke-copy-menu.png'),{left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height});const copy=phrase(menu,'Copy as SVG');assert.ok(copy,'selection Copy as SVG menu');await at(copy);await delay(1200);
 const standalone=await clipboardText();assert.ok(standalone.includes('<marker')&&standalone.includes('context-stroke')&&!standalone.includes('data:image/png'),'real editable SVG, not raster');
 await writeFile(join(folder,'selection.svg'),standalone);
 await deselect();await shot('stroke-final');
 console.log('DES287 actual stroke geometry workflow completed');
}
