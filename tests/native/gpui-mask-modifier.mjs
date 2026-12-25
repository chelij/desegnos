import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','title','photo','mask','peer'].map(k=>[k,randomUUID()]));
const tag=(k,kind,label)=>`id="${k}" data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${label}"`;
const uri='data:image/svg+xml;base64,'+Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" width="460" height="260"><rect width="230" height="260" fill="#23b655"/><rect x="230" width="230" height="260" fill="#ffc42a"/></svg>').toString('base64');
const invalidVector=process.env.GPUI_EDITOR_MASK_MODE==='invalid-vector';
const invalidSource=process.env.GPUI_EDITOR_MASK_MODE==='invalid-source';
const animatedOpacity=process.env.GPUI_EDITOR_MASK_MODE==='animated-opacity';
const animatedGeometry=process.env.GPUI_EDITOR_MASK_MODE==='animated-geometry';
const vectorMode=process.env.GPUI_EDITOR_MASK_MODE==='vector'||invalidVector||invalidSource||animatedOpacity||animatedGeometry;
const html=`<!doctype html><html><body><main><div ${tag('anchor','box','Anchor')}></div><h1 ${tag('title','text','Headline')}>PAINT</h1><img ${tag('photo','image','Photo')} src="${uri}">${vectorMode?`<svg ${tag('mask','path','Mask shape')} viewBox="0 0 200 150" xmlns="http://www.w3.org/2000/svg"><path style="visibility:visible;pointer-events:auto${invalidSource?'!important':''}" d="M100 0 L200 75 L100 150 L0 75 Z${invalidVector?' M80 55 L120 55 L120 95 L80 95 Z':''}" fill-rule="evenodd" fill="#ee3344"/></svg>`:`<div ${tag('mask','ellipse','Mask shape')}></div>`}<div ${tag('peer','box','Peer')}></div></main></body></html>`;
const css=`${vectorMode&&!animatedOpacity?'@layer authored{#mask{opacity:.75!important;visibility:visible!important;transition:opacity 3s!important}#mask path{pointer-events:auto!important}}':''}html,body{margin:0;background:#243649}main{position:relative;height:900px;${vectorMode?'left:37px;top:23px':''}}#anchor{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}#title{position:absolute;margin:0;left:180px;top:60px;width:650px;height:150px;color:#ffffff;font:900 110px/150px Arial;background:${process.env.GPUI_EDITOR_MASK_MODE==='image-stack'?`url("${uri}") center /cover no-repeat`:'linear-gradient(90deg,#ff0000,#0000ff)'}}#photo{position:absolute;left:150px;top:300px;width:460px;height:260px;object-fit:fill;transform:rotate(5deg)}#mask{position:absolute;left:280px;top:350px;width:200px;height:150px;${vectorMode?'':'background:#ee3344;border-radius:50%'}}#peer{position:absolute;left:750px;top:300px;width:100px;height:80px;background:#33aaff}${animatedOpacity?'@keyframes mask-opacity{from{opacity:.4}to{opacity:1}}#mask{animation:mask-opacity 1s linear infinite alternate}@keyframes peer-bob{to{transform:translateX(2px)}}#title{animation:peer-bob 1s linear infinite alternate}':''}${animatedGeometry?'@keyframes mask-motion{from{transform:translateX(0px)}to{transform:translateX(4px)}}#mask{animation:mask-motion 1s linear infinite alternate}':''}`;
export const maskFixture={name:'Clip and mask lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html,css,js:''},phone:{html:`<!doctype html><html><body><h1 ${tag('title','text','Phone title')}>Phone</h1></body></html>`,css:'h1{color:blue}',js:''}};
export async function verifyMaskModifier({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const click=(x,y,options={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...options});
 const panel=async n=>{await shot(n);return words(join(folder,n+'.png'),dock)};
 const at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const scroll=async(dir,count)=>{await input({action:'wheel',point:{x:dock.left+120,y:dir==='down'?dock.top+350:dock.top+170},direction:dir,count});await delay(180);};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(300)}assert.ok(anchor);
 let scale=anchor.width/100;const world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const target=async(x,y,opts={})=>{let p=world(x,y);await click(p.x,p.y,opts);await delay(350);};
 const deselect=async()=>{await click(canvas.right-30,canvas.bottom-35);await delay(220);};
 const read=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys\nfrom pathlib import Path\nwith sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:\n m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async(prior=null)=>{await key('s',['Control']);await delay(650);let st=read();if(prior)for(let i=0;i<12&&JSON.stringify(st)===JSON.stringify(prior);i++){await delay(250);st=read();}return st;};
 const source=st=>{const k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes('Headline'));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 let initial=await save();
 let geometryIndex=0;
 const geometry=async(st)=>{const code=source(st),dest=join(folder,'geometry-'+geometryIndex+'.html'),profile=join(folder,'geometry-browser-'+geometryIndex++);
   const html=code.h.replace('</body>','<style>'+code.c+'</style><script>const out=document.createElement("pre");out.id="geometry-oracle";const box=el=>{const r=el.getBoundingClientRect(),s=getComputedStyle(el);return [r.x,r.y,r.width,r.height,s.width,s.height,s.transform,s.visibility]};out.textContent=JSON.stringify({frame:box(document.querySelector("[data-d-mask]")),photo:box(document.getElementById("photo")),peer:box(document.getElementById("peer")),sourcePaint:(()=>{const n=document.getElementById("mask"),s=getComputedStyle(n),d=n.querySelector("path");return [s.opacity,s.visibility,s.pointerEvents,d?getComputedStyle(d).pointerEvents:s.pointerEvents]})()});document.body.append(out)</script></body>');
   await writeFile(dest,html);let raw=execFileSync('chromium',['--headless','--no-sandbox','--disable-gpu','--no-first-run','--disable-background-networking','--window-size=1440,900','--user-data-dir='+profile,'--dump-dom','file://'+dest],{encoding:'utf8',stdio:['ignore','pipe','ignore']});return JSON.parse(raw.match(/<pre id="geometry-oracle">(.*?)<\/pre>/s)[1]);};

 const snapshot=(name)=>execFileSync('python3',['-c',"import sqlite3,sys; a=sqlite3.connect(sys.argv[1]); b=sqlite3.connect(sys.argv[2]); a.backup(b); b.close(); a.close()",path,join(folder,name+'.desegnos')]);
 const pixels=async(name,points)=>{await deselect();await shot(name);return JSON.parse(execFileSync('python3',['-c',`from PIL import Image\nimport json,sys\nim=Image.open(sys.argv[1]).convert('RGB');print(json.dumps([im.getpixel((p['x'],p['y'])) for p in json.loads(sys.argv[2])]))`,join(folder,name+'.png'),JSON.stringify(points.map(([x,y])=>world(x,y)))],{encoding:'utf8'}));};
 const near=(a,b,t=6)=>a.every((v,i)=>Math.abs(v-b[i])<=t);
 const find=async(label)=>{await scroll('up',12);for(let i=0;i<10;i++){const w=await panel('find-'+label+'-'+i);const h=phrase(w,label);if(h&&h.top>dock.top+30&&h.top<dock.bottom-25)return h;await scroll('down',3);}throw Error('missing '+label);};
 const add=async label=>{let view=await panel('before-add');let layer=phrase(view,'Layers');if(layer&&layer.top<dock.bottom-100){await click(dock.right-18,layer.top+layer.height/2);await delay(400);}await scroll('up',12);let h;for(let i=0;i<12&&!h;i++){const w=await panel('add-search-'+i),a=phrase(w,'Appearance');if(a)h=phrase(w.filter(x=>x.top>a.top),'Add modifier');if(!h)await scroll('down',3);}assert.ok(h,'Appearance add modifier');await at(h);await delay(350);for(let i=0;i<8;i++){const w=await panel('menu-'+label+'-'+i);const p=phrase(w.filter(x=>x.top>h.top+5),label)||phrase(w,label);if(p){await at(p);await delay(550);return;}await input({action:'wheel',point:{x:dock.left+135,y:Math.min(dock.bottom-45,((phrase(w,'Add modifier')??h).top)+130)},direction:'down',count:2});await delay(180);}throw Error('missing menu '+label)};
 const undo=async(expected)=>{await deselect();await key('z',['Control']);await delay(450);assert.deepEqual(await save(),expected);};
 const redo=async(expected)=>{await key('z',['Control','Shift']);await delay(450);assert.deepEqual(await save(),expected);};
 const reopen=async(st,label)=>{await key('s',['Control']);await delay(500);await shot(label+'-before-close');let bar=await words(join(folder,label+'-before-close.png'),{left:window.x+50,right:window.x+650,top:window.y,bottom:window.y+45});let tab=phrase(bar,maskFixture.name);await click(tab?tab.left+tab.width+19:window.x+257,window.y+22);await delay(850);await shot(label+'-home');let rows=await words(join(folder,label+'-home.png'),{left:window.x,right:window.x+window.width,top:window.y,bottom:window.y+window.height});let card=phrase(rows,maskFixture.name)||rows.find(x=>/mask/i.test(x.text));assert.ok(card,'Home recent project');await at(card);await delay(1250);await cefBrowser();assert.deepEqual(await save(),st,'actual reopen source');};

 if(!['mask','vector','invalid-vector','invalid-source','animated-opacity','animated-geometry'].includes(process.env.GPUI_EDITOR_MASK_MODE)){
   const before=await pixels('original-text',[[185,65],[815,65],[780,190]]);
   assert.ok(!before.every(v=>near(v,[36,54,73])),'background is painted before clip');
   await target(260,130);await add('Clip to text');let clipped=await save(initial);console.log('clipped',source(clipped));assert.ok(source(clipped).h.includes('data-d-text-clip'),'marker persisted');snapshot('clipped');await writeFile(join(folder,'clipped-source.json'),JSON.stringify(source(clipped)));
   let result=await pixels('clipped-text',[[185,65],[815,65],[780,190]]);assert.ok(result.every(v=>near(v,[36,54,73],12)),'background outside glyphs transparent '+JSON.stringify(result));
   await undo(initial);await redo(clipped);
   if(process.env.GPUI_EDITOR_MASK_MODE==='image-stack'){
      // Actual Fill overlays remain editable while glyph clipping is active.
      await target(260,130);await add('Fill overlay');let added=await save(clipped);
      assert.ok(source(added).c.includes('--desegnos-fill-overlay-')&&source(added).h.includes('data-d-text-clip'));
      await target(260,130);let overlay=await find('Overlay 1');
      await click(dock.left+143,overlay.top+overlay.height/2);await delay(220);
      await key('a',['Control']);await input({action:'text',text:'radial-gradient(circle at 25% 40%,#ff0000 0%,transparent 100%)'});await delay(200);await key('Return');await delay(500);
      let painted=await save(added);assert.ok(source(painted).c.includes('circle at 25% 40%')&&source(painted).h.includes('data-d-text-clip'));
      await undo(added);await redo(painted);await target(260,130);
      let colour=await find('Colour');await click(dock.left+143,colour.top+colour.height/2);await delay(180);await key('a',['Control']);await input({action:'text',text:'#12ab34'});await delay(150);await key('Return');await delay(500);
      let normalColour=await save(painted);assert.match(source(normalColour).c,/color:\s*#12ab34/i,'actual normal text colour changes while clipped');
      assert.ok(source(normalColour).h.includes('data-d-text-clip')&&source(normalColour).c.includes('circle at 25% 40%'));
      clipped=normalColour;snapshot('clipped-stack');await writeFile(join(folder,'clipped-stack-source.json'),JSON.stringify(source(clipped)));
   }

   // Restore via real remove control, not keyboard.
   await target(260,130);let row=await find('Clip to text');await click(dock.right-24,row.top+row.height/2);await delay(550);let restored=await save(clipped);assert.ok(!source(restored).h.includes('data-d-text-clip'));if(process.env.GPUI_EDITOR_MASK_MODE==='image-stack'){assert.ok(source(restored).c.includes('circle at 25% 40%')&&source(restored).c.includes('#12ab34'),'remove restores normal colour without flattening image and gradient layers');await shot('restored-stacked-text');}else assert.ok((await pixels('restored-text',[[185,65],[815,65],[780,190]])).every((v,i)=>near(v,before[i],12)));
   await undo(clipped);await redo(restored);await undo(clipped);await reopen(clipped,'text-clipped');
 }else{
   await target(200,330);await target(invalidVector?320:370,410,{modifiers:['Shift']});await add('Use as mask');
   if(invalidVector||invalidSource){await shot('invalid-mask-refusal');assert.deepEqual(await save(),initial,'invalid mask is refused with no source/history change');return;}
   if(animatedGeometry){
      const refusal=async label=>{await shot(label);const msg=await words(join(folder,label+'.png'),{left:window.x,top:window.y+30,right:window.x+window.width,bottom:window.y+window.height});assert.ok(phrase(msg,'Pause or remove the layer animation in Code before masking')||msg.some(w=>w.text==='animation')&&msg.some(w=>/pause/i.test(w.text))&&msg.some(w=>/masking/i.test(w.text)),'actionable animation refusal visible');assert.deepEqual(await save(),initial,'no mutation/history');};
      await refusal('animated-refusal-first');await delay(2500);await deselect();await target(200,330);await target(370,410,{modifiers:['Shift']});await add('Use as mask');await refusal('animated-refusal-second');
      // Actually disable the animation in Code and resume masking, without
      // mutating the fixture database or re-seeding the project.
      await deselect();const codeButton=async name=>{await shot(name);const bar=await words(join(folder,name+'.png'),{left:window.x,top:window.y+window.height-32,right:window.x+window.width,bottom:window.y+window.height});const b=phrase(bar,'Code');assert.ok(b,'Code status button');await at(b);await delay(450);};
      await codeButton('code-open');const edge=window.x+window.width-264-480;
      await click(edge+67,window.y+64);await delay(200);await click(edge+120,window.y+130);await key('End',['Control']);await key('Return');await input({action:'text',text:'#mask{animation:none!important}'});await delay(800);await shot('code-animation-disabled');
      await click(dock.left-12,window.y+64);await delay(1000);const disabled=await save(initial);assert.match(source(disabled).c,/animation:\s*none\s*!important/);initial=disabled;
      await shot('after-code-close');let fitBar=await words(join(folder,'after-code-close.png'),{left:window.x,top:window.y+window.height-32,right:window.x+window.width,bottom:window.y+window.height});const fit=phrase(fitBar,'Fit');assert.ok(fit,'Fit canvas status after code edits');await at(fit);await delay(1000);await cefBrowser();
      [anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.ok(anchor&&anchor.width>10,'actual Desktop anchor after Fit');scale=anchor.width/100;
      await deselect();await target(200,330);await target(370,410,{modifiers:['Shift']});await add('Use as mask');
   }
   const masked=await save(initial);console.log('masked',source(masked));assert.ok(source(masked).h.includes('data-d-mask='),'shape mask group source persisted');snapshot('masked');await writeFile(join(folder,'mask-before-source.json'),JSON.stringify(source(masked)));
   const result=await pixels('masked-photo',[[170,325],[300,425],[450,425],[500,425],[775,330]]);
   console.log('mask pixels',result);assert.ok(near(result[0],[36,54,73])&&near(result[3],[36,54,73])&&near(result[4],[51,170,255]),'outside transparent and peer unchanged');
   assert.ok(near(result[1],[35,182,85],15)&&near(result[2],[255,196,42],15),'mask interior displays image instead of shape');
   await undo(initial);await redo(masked);
   if(vectorMode){
      // Standalone SVG's actual absolute containing block is an untagged
      // main offset from the artboard. The wrapper uses the measured frame,
      // not the outer AABB of the rotated child or an implicit origin of 0.
      const g=await geometry(masked);console.log('raw SVG mask frame',g);
      assert.ok(near(g.frame.slice(0,4),[317,373,200,150],0.1));
      assert.deepEqual(g.sourcePaint.slice(0,3),['0','hidden','none']);assert.equal(g.sourcePaint[3],'none','visible SVG descendant no longer intercepts pointer hits');
      await deselect();await target(380,425);let width=await find('Width');await shot('frame-inspector');let fields=await panel('frame-inspector-values');
      assert.ok(fields.some(w=>w.text==='200'&&Math.abs(w.top-width.top)<10),'fixed frame Width is 200, not hidden photo bounds');
      const dimensionText=execFileSync('python3',['-c',`from PIL import Image\nimport sys,subprocess\nim=Image.open(sys.argv[1]);x,y=int(sys.argv[2]),int(sys.argv[3]);im=im.crop((x,y,x+260,y+110)).resize((780,330));print(subprocess.check_output(['tesseract','stdin','stdout','--psm','6'],input=__import__('io').BytesIO().getvalue() if False else (lambda b:(im.save(b,format='PNG'),b.getvalue())[1])(__import__('io').BytesIO()),stderr=subprocess.DEVNULL).decode())`,join(folder,'frame-inspector-values.png'),String(dock.left),String(Math.round(width.top-15))],{encoding:'utf8'});assert.match(dimensionText,/Height[^0-9]*150\s+px/i,'fixed frame Height is 150');
      // Inspector resize changes only the clipping frame, with a stable
      // independent child position/dimensions and authored rotation.
      await click(width.left+110,width.top+width.height/2);await delay(200);await key('a',['Control']);await input({action:'text',text:'260'});await delay(200);await key('Return');await delay(500);
      let resized=await save(masked),r=await geometry(resized);console.log('mask frame inspector resize',r);assert.ok(Math.abs(r.frame[2]-260)<0.1,'mask width field commits measured border box');
      assert.deepEqual(r.photo.slice(4,7),g.photo.slice(4,7));assert.deepEqual(r.peer,g.peer);await undo(masked);await redo(resized);await undo(masked);
      await deselect();await target(380,425);await shot('mask-before-corner');let from=world(480,500),to=world(520,530);
      await input({action:'drag',from,to,modifiers:['Control'],hold:400});await delay(500);let corner=await save(masked),cr=await geometry(corner);console.log('mask corner resize',cr);
      assert.ok(cr.frame[2]>220&&cr.frame[3]>165,'actual frame corner resizes visible mask');assert.deepEqual(cr.photo.slice(4,7),g.photo.slice(4,7));await undo(masked);await redo(corner);await undo(masked);
      await deselect();await target(380,425);from=world(380,425);to=world(420,460);await input({action:'drag',from,to,hold:400});await delay(500);let moved=await save(masked),mr=await geometry(moved);console.log('whole mask move',mr);
      assert.ok(Math.abs(mr.frame[0]-g.frame[0])>10&&Math.abs((mr.frame[0]-g.frame[0])-(mr.photo[0]-g.photo[0]))<0.08&&Math.abs((mr.frame[1]-g.frame[1])-(mr.photo[1]-g.photo[1]))<0.08,'frame and inner artwork move together');
      await undo(masked);await redo(moved);await undo(masked);
      await deselect();await target(380,425);await key('d',['Control']);await delay(550);let duplicated=await save(masked);
      const ids=[...source(duplicated).h.matchAll(/data-d-vector-clip="([0-9a-f-]+)"/g)].map(m=>m[1]);assert.equal(new Set(ids).size,2,'duplicate owns a distinct clip definition');assert.equal((source(duplicated).h.match(/data-d-mask=""/g)||[]).length,2);
      await key('Delete');await delay(550);let deleted=await save(duplicated);assert.equal((source(deleted).h.match(/data-d-mask=""/g)||[]).length,1,'delete copy leaves original mask');assert.equal((source(deleted).h.match(/data-d-vector-clip=/g)||[]).length,1);
      await undo(duplicated);await undo(masked);

   }

   // Select the actual child through the Layer list, then drag its visible
   // artwork; its CSS changes but group/clip remains.
   const innerX=vectorMode?365:300;
   await target(innerX,425);
   await shot('masked-selected');
   await input({action:'click',point:world(innerX,425),modifiers:['Control']});await delay(450);await shot('inner-selected');
   let from=world(innerX,425),to=world(innerX+30,425);await input({action:'drag',from,to,hold:350});await delay(550);
   let reframed=await save(masked);console.log('reframed changed',JSON.stringify(reframed)!==JSON.stringify(masked));
   assert.notDeepEqual(reframed,masked,'actual inner motion persisted');
   assert.ok(source(reframed).h.includes('data-d-mask='));
   await undo(masked);await redo(reframed);
   await writeFile(join(folder,'masked-source.json'),JSON.stringify(source(reframed)));snapshot('reframed');
   await deselect();await target(vectorMode?380:300,425);let row=await find('Use as mask');await click(dock.right-24,row.top+row.height/2);await delay(750);let released=await save(reframed);console.log('release marker',source(released).h.includes('data-d-mask'));assert.ok(!source(released).h.includes('data-d-mask'),'actual release removes group marker and restores original shape');assert.ok(source(released).h.includes('id="photo"')&&source(released).h.includes('id="mask"'));if(vectorMode){assert.ok(source(released).h.includes('visibility:visible;pointer-events:auto'));assert.ok(!source(released).c.includes('desegnos-shape-mask')&&(animatedOpacity?source(released).c.includes('animation:mask-opacity 1s linear infinite alternate'):/opacity:\s*0?\.75\s*!important/.test(source(released).c)));}await undo(reframed);await redo(released);await undo(reframed);await reopen(reframed,'photo-reframed');
 }
 console.log('DES286 actual editor workflow completed');
}
