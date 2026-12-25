import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const pin=randomUUID(),ink=randomUUID(),target=randomUUID(),dayMarker=randomUUID(),nightMarker=randomUUID(),gradient=randomUUID(),archive=randomUUID();
const colour='#f52263',dark='#286bd9';
const urlDependency=process.env.DES295_URL_TEST??'';
const inertArchive=process.env.DES295_DELETE_TEST==='1'||Boolean(urlDependency);
const inertSamples=inertArchive&&!urlDependency;
const urlHandler=`document.getElementById("url-target").style.backgroundColor=getComputedStyle(document.documentElement).getPropertyValue("--colour-${archive}").trim()`;
const urlMarkup=urlDependency==='src'?`<button id="url-target">Runtime</button><script src="data:text/javascript,${encodeURIComponent(`document.getElementById("url-target").onclick=function(){${urlHandler}}`)}"></script>`:urlDependency==='href'?`<a id="url-target" href="javascript:${urlHandler.replaceAll('"','&quot;')};void(0)">Runtime</a>`:'';

const page=(name,marker,mark)=>({html:`<!doctype html><html><body><main><div data-d="${marker}" data-d-name="${name} marker" data-d-kind="box" id="marker"></div><div data-d="${target}" data-d-name="${name} card" data-d-kind="box" id="target"></div><div data-d="${gradient}" data-d-name="${name} gradient" data-d-kind="box" id="gradient"></div>${inertSamples?`<p id="inert-note" title="var(--token-archive)" onclick="this.style.opacity='0.5'">Sample var(--colour-${archive})</p><script type="application/json">{"literal":"var(--colour-${archive})"}</script><script>const annotation='var(--colour-${archive})';</script>`:''}${urlMarkup}</main></body></html>`,css:`html,body{margin:0;background:#e9e7df}main{position:relative;height:900px}#marker{position:absolute;left:40px;top:40px;width:100px;height:80px;background:${mark};--colour-${pin}:#aa4488}#target{position:absolute;left:260px;top:180px;width:390px;height:230px;background:var(--colour-${pin});border:5px solid var(--colour-${ink})}#gradient{position:absolute;left:770px;top:180px;width:280px;height:230px;background:linear-gradient(to right,var(--colour-${pin}) 49%,var(--colour-${ink}) 51%)}${inertSamples?`#inert-note{position:absolute;left:40px;top:700px;font-size:14px}/* var(--colour-${archive}) */`:''}`,js:inertSamples?`window.fixtureText='var(--colour-${archive})';setTimeout(()=>{document.body.dataset.ready='yes';},0);`:''});
export const colourModesFixture={name:'Colour modes lab',pin:{id:pin,name:'Surface',value:colour},ink:{id:ink,name:'Ink',value:'#112233'},archive:inertArchive?{id:archive,name:'Archive',value:'#487263'}:null,code:page('Day',dayMarker,'#a51fe5'),night:page('Night',nightMarker,'#ef521c'),phone:{html:`<!doctype html><html><body><div data-d="${target}" data-d-name="Phone card" data-d-kind="box">Phone</div></body></html>`,css:`body{background:#e9e7df}[data-d]{width:240px;height:150px;background:var(--colour-${pin})}`,js:''}};
export async function verifyColourModes({folder,path,input,shot,key,window,pixelBounds,cefBrowser,withPendingEdit}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-25};
 const canvas={left:window.x+75,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
 const at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const panel=async(name,region=dock)=>{await shot(name);return words(join(folder,name+'.png'),region)};
 const wheel=async(direction,count)=>{await input({action:'wheel',point:{x:dock.left+140,y:dock.top+320},direction,count});await delay(170)};
 const locate=async(label,name=label,scroll=true)=>{for(let i=0;i<12;i++){let rows=await panel(name+'-'+i),p=phrase(rows,label)??(label==='Dark'?rows.find(w=>/^dark/i.test(w.text)):null);if(p)return p;if(scroll)await wheel('down',3);else await delay(100)}throw Error('Missing '+label)};
 const readSaved=(file=path)=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);read=lambda k:db.execute('select bytes from blobs where hash=?',(m[k],)).fetchone()[0].decode();print(json.dumps(dict(styles=json.loads(read('settings'))['styles'],code={k:read(k) for k in m if k.startswith('code/')})))`,file],{encoding:'utf8'}));
 const save=async(file=path)=>{await key('s',['Control']);await delay(500);return readSaved(file)};
 const saveEventually=async(expected,label,file=path)=>{
   await key('s',['Control']);
   const deadline=Date.now()+4500;let observed;
   do{await delay(100);observed=readSaved(file);try{assert.deepEqual(observed,expected);return observed}catch{}}
   while(Date.now()<deadline);
   assert.deepEqual(observed,expected,label+' (first queued Save, bounded persisted-state wait)');
 };
 const record=s=>s.styles.tokens?.darkColours?.find(x=>x.id===pin);
 const point=(r,x,y)=>({x:Math.round(r.x+(x-40)*r.width/100),y:Math.round(r.y+(y-40)*r.width/100)});
 const waitMarkers=async()=>{for(let i=0;i<30;i++){let [a,b]=await pixelBounds([[165,31,229],[239,82,28]],{...canvas,tolerance:3});if(a&&b&&a.width>10&&b.width>10)return [a,b];await delay(150)}throw Error('Both actual Day/Night boundaries are not visible')};
 const sample=async(name,points)=>{await shot(name);return JSON.parse(execFileSync('python3',['-c',`from PIL import Image
import json,sys
im=Image.open(sys.argv[1]).convert('RGB')
print(json.dumps([im.getpixel((p['x'],p['y'])) for p in json.loads(sys.argv[2])]))`,join(folder,name+'.png'),JSON.stringify(points)],{encoding:'utf8'}))};
 const waitPaint=async(name,points,expected)=>{for(let i=0;i<24;i++){let v=await sample(name+'-'+i,points);if(v.every((p,j)=>p.every((c,k)=>Math.abs(c-expected[j][k])<=3)))return v;await delay(130)}throw Error('Actual artboard paint not '+JSON.stringify(expected))};
 await cefBrowser();await key('1',['Shift']);await delay(800);
 const [day,night]=await waitMarkers();
 let dayPt=point(day,420,280),nightPt=point(night,420,280);
 const points=[dayPt,nightPt];
 const baseline=await save();
 await waitPaint('both-light-default',points,[[245,34,99],[245,34,99]]);
 // Blank canvas, not the artwork, exposes Project Styles.
 await key('Escape');await click(canvas.right-14,canvas.bottom-14);await key('Escape');await delay(350);
 const initialRows=await panel('project-styles-current');
 if(!phrase(initialRows,'Colours')){
   let styles=await locate('Styles','project-styles');await at(styles);await delay(350);
 }
 await locate('Colours','colours');
 let rows=await panel('one-swatch');
 const row=phrase(rows,'Surface')??await locate('Surface','surface-style');
 const nearRows=rows.filter(w=>Math.abs(w.top-row.top)<15);
 const darkAction=phrase(nearRows,'Add dark')??nearRows.find(w=>w.text.toLowerCase()==='adddark')??{left:dock.right-66,top:row.top,width:50,height:row.height};
 await at(darkAction);await delay(350);
 let added=await save();assert.equal(record(added)?.value,colour);assert.deepEqual(added.code,baseline.code);
 let darkRow=await locate('Dark','dark-row');
 // The actual Dark swatch sits at the left of the row, independent of its hex label.
 await click(dock.left+36,darkRow.top+darkRow.height/2);await delay(230);
 await shot('dark-picker');await key('a',['Control']);await input({action:'text',text:dark});await key('Return');await delay(500);
 let configured=await save();assert.equal(record(configured)?.value,dark);assert.deepEqual(configured.code,baseline.code);
 assert.equal(configured.styles.colours.find(x=>x.id===pin).value,colour);
 [dayPt,nightPt]=await (async()=>{const [a,b]=await waitMarkers();return [point(a,420,280),point(b,420,280)]})();
 await waitPaint('separate-boundary-modes',[dayPt,nightPt],[[245,34,99],[40,107,217]]);
 // Selection on Dark artwork shows the effective Dark value and the same
 // canonical Fill style, rather than losing its link to Custom.
 await click(nightPt.x,nightPt.y);await delay(550);
 const [activeDay,activeNight]=await waitMarkers();nightPt=point(activeNight,420,280);dayPt=point(activeDay,420,280);
 await click(nightPt.x,nightPt.y);await delay(400);
 await locate('Fill style','night-fill-style');await shot('night-pinned-inspector');
 const surfaceRow=phrase(await panel('night-pinned-row'),'Surface');assert.ok(surfaceRow,'canonical linked style label on the Dark boundary');
 let current=await save();assert.deepEqual(current.code,baseline.code);
 await locate('Stroke style','night-stroke-style');await shot('night-stroke-inspector');
 assert.ok(phrase(await panel('night-stroke-row'),'Ink'),'shorthand Stroke retains actual pin label');
 const [,nightActive]=await waitMarkers();const gradPoint=point(nightActive,850,280);
 await waitPaint('gradient-left-stop',[gradPoint],[[40,107,217]]);
 await click(gradPoint.x,gradPoint.y);await delay(350);await wheel('up',12);
 await locate('Authored CSS','night-gradient-authored');await shot('night-gradient-inspector');
 const gradRow=await panel('night-gradient-row');assert.ok(phrase(gradRow,'Gradient'),'variable-gradient is truthful authored gradient, not Solid');

 // Undo and Redo the actual variant edit, no source rewrite.
 await key('Escape');await key('z',['Control']);await delay(450);
 let undone=await save();assert.equal(record(undone)?.value,colour);assert.deepEqual(undone.code,baseline.code);
 await key('z',['Control','Shift']);await delay(500);assert.deepEqual(await save(),configured);
 await waitPaint('variant-redo',[dayPt,nightPt],[[245,34,99],[40,107,217]]);
 // After removing Dark, a scoped custom property must not suppress the
 // ordinary root default on both separate artboards.
 await key('Escape');await click(canvas.right-14,canvas.bottom-14);await key('Escape');await delay(350);
 const currentRows=await panel('project-styles-for-remove');
 if(!phrase(currentRows,'Colours')){let styles=await locate('Styles','remove-styles');await at(styles);await delay(250);}
 let darkRemove=await locate('Dark','remove-dark-row');await click(dock.right-22,darkRemove.top+darkRemove.height/2);await delay(350);
 const removed=await save();assert.equal(record(removed),undefined);assert.deepEqual(removed.code,baseline.code);
 let [a,b]=await waitMarkers();dayPt=point(a,420,280);nightPt=point(b,420,280);
 await waitPaint('removed-dark-both-light',[dayPt,nightPt],[[245,34,99],[245,34,99]]);
 await key('Escape');await key('z',['Control']);await delay(400);
 assert.deepEqual(await save(),configured);
 await waitPaint('removed-dark-undo',[dayPt,nightPt],[[245,34,99],[40,107,217]]);
 console.log('Native actual initial/add/edit/remove Dark, local override intact, same pin/source, separate boundary paint, shorthand stroke and exact one-step Undo/Redo passed');
 if(inertArchive){
   // Whole-token Delete uses the actual × next to the name; its optional
   // Dark variant's × is a separate action and history step.
   await wheel('up',12);let row=await locate('Archive','archive-unused-dual');
   const version=()=>execFileSync('python3',['-c',"import sqlite3,sys;from pathlib import Path;d=sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True);print(d.execute('select version from head').fetchone()[0])",path],{encoding:'utf8'}).trim();
   const beforeArchive=version();
   await click(dock.right-22,row.top+row.height/2);await delay(350);
   if(urlDependency){
      await shot('url-runtime-dependency-refusal');
      assert.deepEqual(await save(),configured,'actual URL-only token refuses deletion without mutation');
      assert.equal(version(),beforeArchive,'URL-only refusal creates no history version');
      console.log('Actual URL-only dual palette deletion refusal: '+urlDependency);
      return;
   }
   const deleted=await save();assert.ok(!deleted.styles.colours.some(c=>c.id===archive));
   assert.ok(!deleted.styles.tokens.darkColours?.some(c=>c.id===archive));assert.deepEqual(deleted.code,configured.code);assert.equal(record(deleted)?.value,dark);
   await waitPaint('actual-unused-dual-deletion-no-paint-change',[dayPt,nightPt],[[245,34,99],[40,107,217]]);
   await key('z',['Control']);await delay(350);assert.deepEqual(await save(),configured,'one Undo restores exact unused dual token');
   await key('z',['Control','Shift']);await delay(350);assert.deepEqual(await save(),deleted,'one Redo deletes exact same token');
   await key('z',['Control']);await delay(350);assert.deepEqual(await save(),configured);
   await wheel('up',12);let surface=await locate('Surface','surface-used-dual');
   const previousVersion=version();
   await click(dock.right-22,surface.top+surface.height/2);await delay(350);await shot('surface-real-dependency-refusal');
   assert.deepEqual(await save(),configured,'actual used dual Website token refuses deletion without mutation');
   assert.equal(version(),previousVersion,'actual rejected deletion creates no history version');
   console.log('Actual unused dual Website Delete and exact UndoRedo; genuine Surface dependency refuses with unchanged source/paint');
 }
 // Stress physical events while the exact owned backend is paused. A second
 // committed color cannot silently vanish just because the first is pending.
 const stylesOpen=async()=>{await key('Escape');await click(canvas.right-14,canvas.bottom-14);await key('Escape');await delay(250);const r=await panel('stress-project-styles');if(!phrase(r,'Colours')){let st=await locate('Styles','stress-styles');await at(st);await delay(160)}await locate('Colours','stress-colours')};
 const pickerAt=async(r,hex,commit=true)=>{await click(dock.left+36,r.top+r.height/2);await delay(100);await key('a',['Control']);await input({action:'text',text:hex});if(commit)await key('Return')};
 if(process.env.DES295_SCOPE_ONLY!=='1'){
 await stylesOpen();let rapid=await locate('Dark','rapid-dark');
 await withPendingEdit(async()=>{await pickerAt(rapid,'#4060a1');await pickerAt(rapid,'#c14783');await key('s',['Control']);await shot('rapid-two-choice-pending')});
 await delay(1200);let rapidSaved=await save();assert.equal(record(rapidSaved)?.value,'#c14783','second rapid commit not dropped');assert.deepEqual(rapidSaved.code,baseline.code);
 await key('Escape');await key('z',['Control']);await delay(400);assert.equal(record(await save())?.value,'#4060a1','one Undo returns first rapid choice');
 await key('z',['Control']);await delay(350);assert.deepEqual(await save(),configured,'second Undo restores prior exact variant');
 await key('z',['Control','Shift']);await key('z',['Control','Shift']);await saveEventually(rapidSaved,'two rapid Redos preserve both edits');
 await key('z',['Control']);await key('z',['Control']);await saveEventually(configured,'two rapid Undos restore configured variant');
 await stylesOpen();let inkRow=await locate('Ink','stress-ink'),surfaceDark=await locate('Dark','stress-surface-dark');
 const inkAction={left:dock.right-65,top:inkRow.top,width:48,height:inkRow.height};
 await withPendingEdit(async()=>{await at(inkAction);await click(dock.right-22,surfaceDark.top+surfaceDark.height/2);await key('z',['Control']);await shot('rapid-add-remove-undo-pending')});
 await delay(1200);let mixed=await save();assert.equal(record(mixed)?.value,dark,'pending Undo restores removed Dark');
 assert.equal(mixed.styles.tokens.darkColours.find(x=>x.id===ink)?.value,'#112233','pending independent Add Dark kept');
 await key('z',['Control']);await delay(500);assert.deepEqual(await save(),configured,'one Undo removes independent addition');
 console.log('Rapid two commits/Save/UndoRedo and queued Add/Remove/Undo passed');
 }
 // An open, uncommitted picker must cancel on selecting another artboard.
 await stylesOpen();let scopeRow=await locate('Dark','layout-open-picker');await pickerAt(scopeRow,'#115533',false);await shot('layout-draft-open');
 const [layoutDay,layoutNight]=await waitMarkers();nightPt=point(layoutNight,420,280);dayPt=point(layoutDay,420,280);
 await click(nightPt.x,nightPt.y);await delay(450);await click(nightPt.x,nightPt.y);await delay(450);
 await locate('Fill style','layout-dismissed-picker');assert.deepEqual(await save(),configured,'layout switch cancelled uncommitted swatch draft');
 await waitPaint('layout-switch-no-stale',[dayPt,nightPt],[[245,34,99],[40,107,217]]);
 // Open a second actual file with deliberately equal palette IDs, then use the
 // tabs (not simulated project state) while an A swatch draft and Save are open.
 await stylesOpen();
 const menu=phrase(await panel('stress-menu',{...all,bottom:window.y+44}),'Menu');assert.ok(menu);await at(menu);await delay(200);
 const home=phrase(await panel('stress-home',all),'Home');assert.ok(home);await at(home);await delay(500);
 const second=phrase(await panel('stress-second-recent',all),'Colour modes second');assert.ok(second,'second actual Recent project');await at(second);await delay(1100);await cefBrowser();
 const secondPath=join(folder,'projects','colour-modes-second.desegnos');
 const secondBefore=await save(secondPath);assert.equal(record(secondBefore)?.value,'#7327a0');
 const tab=async(name,label)=>{const compact=s=>s.toLowerCase().replace(/[^a-z0-9]/g,'');for(let i=0;i<8;i++){const rows=await panel(label+'-'+i,{left:window.x+95,top:window.y,right:window.x+760,bottom:window.y+48});const p=phrase(rows,name)??rows.find(r=>compact(r.text)===compact(name));if(p)return p;await delay(130)}throw Error('Missing project tab '+name)};
 await at(await tab('Colour modes lab','stress-tab-a'));await delay(650);await cefBrowser();await key('1',['Shift']);await delay(350);
 await stylesOpen();let openA=await locate('Dark','switch-open-picker');await pickerAt(openA,'#006611',false);await shot('switch-uncommitted-a');
 const tabB=await tab('Colour modes second','stress-tab-b');
 await withPendingEdit(async()=>{await key('s',['Control']);await at(tabB);await shot('project-switch-save-pending')});
 await delay(1200);await cefBrowser();assert.ok((await input({action:'inspect'})).window.title.includes('Colour modes second'));
 assert.deepEqual(await save(secondPath),secondBefore,'B file unchanged while A draft/Save switched');
 assert.deepEqual(readSaved(path),configured,'A uncommitted picker draft not saved');
 await key('1',['Shift']);await delay(450);const [bd,bn]=await waitMarkers();
 await waitPaint('second-file-no-stale-preview',[point(bd,420,280),point(bn,420,280)],[[208,113,66],[115,39,160]]);
 await at(await tab('Colour modes lab','stress-return-a'));await delay(650);await cefBrowser();await key('1',['Shift']);await delay(350);const [ad,an]=await waitMarkers();
 await waitPaint('first-file-restored',[point(ad,420,280),point(an,420,280)],[[245,34,99],[40,107,217]]);assert.deepEqual(await save(),configured);
 console.log('Open layout draft and actual same-pin two-project switch with pending Save cancelled safely');
}
