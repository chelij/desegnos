import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase,clipboardText} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','peer'].map(k=>[k,randomUUID()]));
const tag=(k,label)=>`id="${k}" data-d="${ids[k]}" data-d-kind="box" data-d-name="${label}"`;
export const iconFixture={name:'Symbol icon lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html:`<!doctype html><html><body><main><div ${tag('anchor','Anchor')}></div><div ${tag('peer','Peer')}></div></main></body></html>`,css:'html,body{margin:0;background:#f2f4f5}main{position:relative;height:900px}#anchor{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}#peer{position:absolute;left:950px;top:180px;width:100px;height:90px;background:#16a3ee}',js:''},phone:{html:`<!doctype html><html><body><div ${tag('peer','Phone peer')}>Phone</div></body></html>`,css:'div {color:blue}',js:''}};
export async function verifyUIIcons({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const at=w=>click(w.left+w.width/2,w.top+w.height/2);
 const textAt=async(name,region)=>{await shot(name);return words(join(folder,name+'.png'),region);};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const seek=async(label,name=label,region=all)=>{for(let i=0;i<6;i++){const ws=await textAt(name+'-'+i,region);const w=phrase(ws.map(x=>({...x,text:x.text.replace(/[.…]+$/,'').replace(/^lcons$/i,'Icons').replace(/^Ul$/,'UI')})),label);if(w)return w;await delay(220);}throw Error('Missing '+label)};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const saved=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async()=>{await key('s',['Control']);await delay(1250);return saved()};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const before=await save();
 const library=async(name,route='insert')=>{await key('i',['Shift']);await delay(350);if(route==='assets'){await at(await seek('Assets','assets-route'));await delay(350);await at(await seek('Icons & Logos','assets-category'));}else await at(await seek('Icons & Logos','insert-library'));await delay(350);await seek('UI Icons','ui-tab');await seek('Brand Logos','brand-tab');};
 const search=async(query)=>{const field=await seek('Search','library-search');await click(field.left+10,field.top+field.height+17);await delay(120);await key('a',['Control']);if(query)await input({action:'text',text:query});else await key('BackSpace');await delay(500);return {...all,left:field.left-12,top:field.top+50};};
 if(process.env.GPUI_EDITOR_ICON_PHASE==='pagination'){
   await library('paging');
   const asset={left:window.x+window.width-676,right:window.x+window.width-276,top:window.y+56,bottom:window.y+606};
   await seek('Menu','paging-first',asset);
   await input({action:'wheel',point:{x:asset.left+170,y:asset.bottom-90},direction:'down',count:20});await delay(250);
   let next=await seek('Next','paging-footer',asset);await at(next);await delay(450);
   const page2=await textAt('paging-page2',asset);
   assert.ok(phrase(page2,'Air vent')||phrase(page2,'Airvent')||phrase(page2,'Airplay')||phrase(page2,'Alarm clock'),'new page begins at first result, not prior scroll offset');assert.ok(phrase(page2,'Search'),'search stays accessible');
   const previous=await seek('Previous','paging-previous',asset);await at(previous);await delay(450);
   const back=await textAt('paging-page1',asset);assert.ok(phrase(back,'Menu')&&phrase(back,'Search'),'returns to first row');
   await at(await seek('Next','paging-footer2',asset));await delay(350);
   const queryRegion=await search('hamburger');await seek('Menu','paging-query',queryRegion);
   await search('');await seek('Star','paging-cleared',asset);
   const checkRegion=await search('check');await seek('Check','paging-check',checkRegion);await key('Return');await delay(350);
   const p=world(310,235);await click(p.x,p.y);await delay(450);const after=await save();assert.match(source(after).h,/data-d-icon="lucide:check"/);
   await click(canvas.right-35,canvas.bottom-35);await key('z',['Control']);await delay(300);assert.deepEqual(await save(),before);
   console.log("DES288 page footer and scroll, query/reset, keyboard placement, one Undo verified");return;
 }
 if(process.env.GPUI_EDITOR_ICON_PHASE==='brand'||process.env.GPUI_EDITOR_ICON_PHASE==='brand-narrow'){
   await library('brand');
   const asset={left:window.x+window.width-676,right:window.x+window.width-276,top:window.y+56,bottom:window.y+606};
   await at(await seek('Brand Logos','brand-route',asset));await delay(350);
   const region=await search('github');
   if(process.env.GPUI_EDITOR_ICON_PHASE==='brand-narrow'){
     await input({action:'drag',from:{x:asset.right-3,y:asset.bottom-3},to:{x:asset.left+299,y:asset.top+330},hold:320});await delay(500);
     asset.right=asset.left+300;asset.bottom=asset.top+330;
     await input({action:'wheel',point:{x:asset.left+145,y:asset.bottom-35},direction:'down',count:20});await delay(400);
   }
   const labelWords=await textAt('brand-github-result',asset);const label=labelWords.filter(w=>w.text.toLowerCase()==='github').sort((a,b)=>b.top-a.top)[0];assert.ok(label,'brand result label visible');const insert=await seek('Insert','brand-insert',asset);
   await shot('brand-bounded-preview');
   const metrics=JSON.parse(execFileSync('python3',['-c',`from PIL import Image
import json,sys
im=Image.open(sys.argv[1]).convert('RGB');l,t,r,b=map(int,sys.argv[2:]);points=[(x,y) for y in range(t,b) for x in range(l,r) if max(im.getpixel((x,y)))<80];print(json.dumps({'w':max(x for x,y in points)-min(x for x,y in points)+1,'h':max(y for x,y in points)-min(y for x,y in points)+1,'bottom':max(y for x,y in points)}))`,join(folder,'brand-bounded-preview.png'),String(Math.floor(label.left)),String(Math.floor(label.top-90)),String(Math.ceil(label.left+140)),String(Math.floor(label.top-3))],{encoding:'utf8'}));
   console.log('brand preview black ink bounds',metrics);
   assert.ok(metrics.w<=78&&metrics.h<=78&&metrics.bottom<label.top-3,'bounded brand logo above separate label');
   await at(insert);await delay(700);const after=await save();assert.match(source(after).h,/GitHub/i);assert.notDeepEqual(after,before);
   await click(canvas.right-35,canvas.bottom-35);await key('z',['Control']);await delay(350);assert.deepEqual(await save(),before);
   console.log('DES288 brand logo preview + existing insert + Undo verified');return;
 }
 await library('menu');const menuRegion=await search('hamburger');await seek('Menu','hamburger-result',menuRegion);await key('Return');await delay(450);
 const menu=world(230,170);await click(menu.x,menu.y);await delay(500);let one=await save();assert.match(source(one).h,/data-d-icon="lucide:menu"/);
 assert.equal(source(one).h.match(/data-d-icon=/g).length,1);await shot('menu-inserted');
 // Fresh search from the other public entry point, with a mouse arm and drag placement.
 await library('star','assets');const starRegion=await search('star');await at(await seek('Star','star-result',starRegion));await delay(350);
 const a=world(360,170),b=world(510,320);await input({action:'drag',from:a,to:b});await delay(650);
 let two=await save();assert.match(source(two).h,/data-d-icon="lucide:star"/);assert.equal(source(two).h.match(/data-d-icon=/g).length,2);
 await shot('star-inserted');await seek('Fill','icon-fill',dock);await seek('Stroke','icon-stroke',dock);
 const paint=async(label,hex)=>{const r=await seek(label,'edit-'+label,dock);await click(dock.right-110,r.top+r.height/2);await delay(120);await key('a',['Control']);await input({action:'text',text:hex});await key('Return');await delay(450);};
 await paint('Fill','#26dc58');await paint('Stroke','#e83948');let coloured=await save();assert.match(source(coloured).h,/data-d-icon="lucide:star"[^>]*fill="#26dc58"[^>]*stroke="#e83948"/);
 const strokeWidth=await seek('Stroke width','icon-width',dock);await click(dock.right-77,strokeWidth.top+strokeWidth.height/2);await key('a',['Control']);await input({action:'text',text:'6'});await key('Return');await delay(500);
 let edited=await save();assert.match(source(edited).h,/data-d-icon="lucide:star"[^>]*stroke-width="6"/);
 await writeFile(join(folder,'ui-icons-source.json'),JSON.stringify(source(edited)));
 const p=world(435,190);await input({action:'click',point:{x:p.x,y:p.y},button:3});await delay(450);
 const copy=await seek('Copy as SVG','icon-copy-menu');await at(copy);await delay(1500);
 const standalone=await clipboardText();assert.ok(standalone.includes('<path')&&!standalone.includes('data:image/png'),'standalone icon remains real vector');
 await writeFile(join(folder,'selection.svg'),standalone);

 // Undo/redo the numeric edit without touching the other icon or layout.
 await click(canvas.right-35,canvas.bottom-35);await key('z',['Control']);await delay(350);assert.deepEqual(await save(),coloured);await key('z',['Control','Shift']);await delay(350);assert.deepEqual(await save(),edited);
 await library('cancel');const closeRegion=await search('close');await seek('X','close-result',closeRegion);await key('Return');await delay(350);await key('Escape');await delay(350);assert.deepEqual(await save(),edited);
 await library('logo');await at(await seek('Brand Logos','brand-route'));await delay(350);const brandRegion=await search('github');await seek('GitHub','brand-github',brandRegion);
 await at(await seek('Insert','brand-insert',brandRegion));await delay(800);const branded=await save();assert.notDeepEqual(branded,edited,'Brand Logo existing insert route adds artwork');assert.equal(source(branded).h.match(/data-d-icon=/g).length,2);
 await click(canvas.right-35,canvas.bottom-35);await key('z',['Control']);await delay(350);assert.deepEqual(await save(),edited);
 const otherKeys=Object.keys(before).filter(k=>!k.startsWith(source(before).k.replace('index.html','')));for(const k of otherKeys)assert.equal(edited[k],before[k],k);
 await writeFile(join(folder,'ui-icons-source.json'),JSON.stringify(source(edited)));
 await shot('final-icon-geometry');console.log('DES288 actual Insert, Assets, search, keyboard arm, drag, width, Undo/Redo, cancel, independent layout verified');
}
