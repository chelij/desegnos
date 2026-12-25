import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['marker','stack','a','b','c','peer','pinned','hidden'].map(k=>[k,randomUUID()]));
const layer=(k,n)=>`data-d="${ids[k]}" data-d-kind="box" data-d-name="${n}"`;
const rule=(k,body)=>`[data-d="${ids[k]}"]{${body}}`;
const colors={a:[239,37,57],b:[39,181,68],c:[36,91,231]};
const variant=process.env.DES298_VARIANT??'row';
const column=variant==='column';
const reverse=variant==='reverse';
const wrapped=variant==='wrap';
const direction=column?'column':reverse?'row-reverse':'row';
const css='html,body{margin:0;background:#e2c191;min-height:100%}'+
 rule('marker','position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5')+
 rule('stack',`position:absolute;left:180px;top:150px;width:${column?210:wrapped?290:650}px;height:${column?590:wrapped?300:180}px;display:flex;flex-direction:${direction};flex-wrap:${wrapped?'wrap':'nowrap'};box-sizing:border-box;padding:20px;gap:24px;background:#a8c0c8;align-items:flex-start;align-content:flex-start`)+
 rule('a',`flex:none;width:100px;height:90px;background:rgb(${colors.a})`)+
 rule('b',`flex:none;width:120px;height:90px;background:rgb(${colors.b});${column?'margin-top:4px':'margin-left:4px'}`)+
 rule('c',`flex:none;width:140px;height:95px;background:rgb(${colors.c})`)+
 rule('pinned','position:absolute;right:4px;bottom:4px;width:20px;height:20px;background:#123456')+
 rule('hidden','display:none')+rule('peer','position:absolute;left:1050px;top:90px;width:140px;height:100px;background:#2493ff');
const markup=`<!doctype html><html><body><div ${layer('marker','Marker')}></div><section ${layer('stack','Test Stack')}><div ${layer('hidden','Hidden first')}></div><div ${layer('pinned','Pinned first')}></div><div ${layer('a','Red item')}></div><div ${layer('b','Green item')}></div><div ${layer('c','Blue item')}></div></section><div ${layer('peer','Untouched peer')}></div></body></html>`;
export const stackReorderFixture={name:'Stack reorder lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html:markup,css,js:'const stackProbe=1;'},phone:{html:`<!doctype html><html><body><div ${layer('stack','Phone stack')}><div ${layer('a','Phone only')}>Phone only</div></div></body></html>`,css:'body{background:#345981}',js:''}};
export async function verifyStackReorder({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:window.y+window.height-28};
 const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
 const center=r=>({x:Math.round(r.x+r.width/2),y:Math.round(r.y+r.height/2)});
 const save=async()=>{await key('s',['Control']);await delay(650);return JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}))};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes('Test Stack'));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const order=st=>['a','b','c'].sort((a,b)=>source(st).h.indexOf(ids[a])-source(st).h.indexOf(ids[b]));
 let stackRegion=canvas;
 const rects=async()=>{let out={};for(let k of ['a','b','c']){let [r]=await pixelBounds([colors[k]],{...stackRegion,tolerance:3});assert.ok(r,k+' visible');out[k]=r;}return out};
 await cefBrowser();await delay(1200);const [anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.ok(anchor);const scale=anchor.width/100;
 const world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const ul=world(180,150),br=world(180+(column?210:wrapped?290:650),150+(column?590:wrapped?300:180));
 stackRegion={left:ul.x,top:ul.y,right:br.x,bottom:br.y};
 const selectParent=world(187,157);await click(selectParent.x,selectParent.y);await delay(700);await shot('stack-parent-initial');
 const base=await save();assert.deepEqual(order(base),['a','b','c']);
 let r=await rects();const from=center(r.a);await click(from.x,from.y);await delay(450);
 const to=column?{x:r.c.x+r.c.width/2,y:r.c.y+r.c.height+21}:reverse?{x:r.c.x-14,y:r.c.y+r.c.height/2}:{x:r.c.x+r.c.width+18,y:r.c.y+r.c.height/2};
 let drag=input({action:'drag',from,to,hold:1600,pressMs:180});await delay(700);await shot('stack-insertion-line');await key('Escape');await drag;await delay(550);assert.deepEqual(await save(),base,'Escape cancels stack reorder');
 let from2=from;await click(from2.x,from2.y);await delay(350);console.log('drag coords',variant,from2,to,r);await input({action:'drag',from:from2,to,pressMs:180});await delay(450);await shot('stack-released');const reordered=await save();assert.deepEqual(order(reordered),['b','c','a']);
 for(const k in base)if(k!==source(base).k)assert.equal(reordered[k],base[k],k+' isolated');
 await key('z',['Control']);await delay(500);assert.deepEqual(await save(),base,'one Undo restores source');
 await key('y',['Control']);await delay(500);assert.deepEqual(await save(),reordered,'one Redo');
 // Select the actual Stack background (padding vs painted child).
 let p=world(187,157);await click(p.x,p.y);await delay(750);
 let field;
 for(let i=0;i<7&&!field;i++){await shot('stack-gap-'+i);field=phrase(await words(join(folder,'stack-gap-'+i+'.png'),dock),'Gap');if(!field){await input({action:'wheel',point:{x:dock.left+150,y:dock.bottom-70},direction:'down',count:3});await delay(200)}}
 assert.ok(field,'Stack Gap field');
 const set=async(n)=>{await click(dock.left+155,field.top+field.height/2);await key('a',['Control']);await input({action:'text',text:String(n)});await key('Return');await delay(1000);return save()};
 const negative=await set("-12px");assert.ok(source(negative).c.includes('desegnos-negative-stack-gap'),source(negative).c);
 await shot('negative-gap');const nr=await rects();console.log('gap actual canvas',variant,scale,nr);
 const snapshot=join(folder,'negative-stack.desegnos');
 execFileSync('python3',['-c',`import sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as src,sqlite3.connect(sys.argv[2]) as dst:src.backup(dst)`,path,snapshot]);
 await writeFile(join(folder,'stack-source.json'),JSON.stringify({ids,variant,source:source(negative),base:source(base),reordered:source(reordered),negativeRects:nr,scale,snapshot}));
 assert.deepEqual(order(negative),['b','c','a']);
 if(wrapped){
   await shot('wrapped-padding-before');
   let rows=await words(join(folder,'wrapped-padding-before.png'),dock);
   const label=phrase(rows,'Padding:')??phrase(rows,'Padding');assert.ok(label,'wrapped padding remains accessible');
   assert.ok(rows.some(w=>w.text==='20'&&Math.abs(w.top-label.top)<8),'effective Padding reads original 20');
   await click(dock.left+155,label.top+label.height/2);await key('a',['Control']);await input({action:'text',text:'30'});await key('Return');await delay(1000);
   const padded=await save();assert.ok(source(padded).c.includes('calc((30px) - (-12px))'),'wrapped Padding recomputes compensation');
   await click(p.x,p.y);await delay(250);await key('z',['Control']);await delay(500);assert.deepEqual(await save(),negative,'one Padding Undo restores source');
 }
 if(process.env.DES298_PREVIEW==='1'){
   await click(p.x,p.y);await delay(300);await key('Return',['Control']);await delay(900);
   const all={left:window.x,top:window.y+65,right:window.x+window.width,bottom:window.y+window.height-28};
   let art;for(let i=0;i<8;i++){[art]=await pixelBounds([[226,193,145]],{...all,tolerance:3});if(art&&art.width>650)break;await delay(200)}
   assert.ok(art&&art.width>650,'actual Preview opens');await shot('negative-gap-preview');
   await key('Escape');await delay(550);await click(p.x,p.y);await delay(350);
 }
 if(process.env.DES298_EXTRAS==='1'){
   // Pin the first visible flow child after negative gap, then restore it.
   const first=center(nr.b);await click(first.x,first.y);await delay(550);
   let add;for(let i=0;i<5&&!add;i++){await shot('stack-detach-'+i);add=phrase(await words(join(folder,'stack-detach-'+i+'.png'),dock),'Add modifier');if(!add)await delay(200);}
   assert.ok(add);await click(add.left+add.width/2,add.top+add.height/2);await delay(250);await shot('stack-detach-menu');
   const menu=phrase(await words(join(folder,'stack-detach-menu.png'),dock),'Ignore Stack');assert.ok(menu,'Ignore Stack available');
   await click(menu.left+menu.width/2,menu.top+menu.height/2);await delay(900);const pinned=await save();
   assert.ok(source(pinned).c.includes('desegnos-ignore-stack:'+ids.b));
   assert.ok(source(pinned).c.includes(':not(:is([data-d="'+ids.b+'"]'),'first detached item excluded from negative gap');
   await click(p.x,p.y);await delay(300);await key('z',['Control']);await delay(550);assert.deepEqual(await save(),negative,'detaching first item one Undo');await click(p.x,p.y);await delay(450);
 }
 const zero=await set(0);assert.ok(!source(zero).c.includes('desegnos-negative-stack-gap'));
 await click(p.x,p.y);await delay(250);await key('z',['Control']);await delay(500);assert.deepEqual(await save(),negative,'one gap Undo restores negative');
 await key('y',['Control']);await delay(500);assert.deepEqual(await save(),zero,'one gap Redo restores zero');
 let positive=await set(24);assert.ok(!source(positive).c.includes('desegnos-negative-stack-gap'));
 console.log('Actual Stack reorder, Escape, Undo/Redo, negative/zero/positive and phone isolation passed',variant);
}
