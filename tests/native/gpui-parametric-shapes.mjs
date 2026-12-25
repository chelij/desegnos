import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase,clipboardText} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','peer'].map(k=>[k,randomUUID()]));
const tag=(k,label)=>`id="${k}" data-d="${ids[k]}" data-d-kind="box" data-d-name="${label}"`;
export const parametricFixture={name:'Shape geometry lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html:`<!doctype html><html><body><div ${tag('anchor','Anchor')}></div><div ${tag('peer','Peer')}></div></body></html>`,css:'html,body{margin:0;background:#f2f4f5}#anchor{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}#peer{position:absolute;left:950px;top:180px;width:100px;height:90px;background:#16a3ee}',js:''},phone:{html:`<!doctype html><html><body><div ${tag('peer','Phone peer')}>Phone</div></body></html>`,css:'div {color:blue}',js:''}};
export async function verifyParametricShapes({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const at=w=>click(w.left+w.width/2,w.top+w.height/2);
 const textAt=async(name,region)=>{await shot(name);return words(join(folder,name+'.png'),region);};
 const seek=async(label,name=label,region=all)=>{for(let i=0;i<6;i++){const ws=await textAt(name+'-'+i,region);const w=phrase(ws,label);if(w)return w;await delay(220);}throw Error('Missing '+label)};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const saved=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async()=>{await key('s',['Control']);await delay(1200);return saved()};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const shapes=st=>JSON.parse(execFileSync('python3',['-c',`import sys,json
from bs4 import BeautifulSoup
s=BeautifulSoup(sys.stdin.read(),'html.parser');print(json.dumps([{**json.loads(p['data-d-parametric-shape']),'d':p['d'],'id':p.parent['data-d'],'fill':p.get('fill')} for p in s.select('path[data-d-parametric-shape]')]))`],{input:source(st).h,encoding:'utf8'}));
 const base=await save();
 const menuArea={...all,left:window.x+65,right:window.x+380,top:window.y+260};
 const arm=async(kind)=>{await key('i',['Shift']);await delay(280);await at(await seek('Shape','shape-menu',menuArea));await delay(280);await at(await seek(kind,'menu-'+kind,menuArea));await delay(250);};
 const undo=async(st)=>{await key('Escape');await key('z',['Control']);await delay(300);assert.deepEqual(await save(),st);};
 const redo=async(st)=>{await key('z',['Control','Shift']);await delay(350);assert.deepEqual(await save(),st);};
 const scroll=async(dir,count)=>{await input({action:'wheel',point:{x:dock.right-8,y:dock.top+320},direction:dir,count});await delay(180);};
 const find=async(label)=>{await scroll('up',12);for(let i=0;i<9;i++){let w=await textAt('find-'+label+'-'+i,dock),p=phrase(w.map(x=>({...x,text:x.text==='Comer'?'Corner':x.text})),label);if(p&&p.top<dock.bottom-25&&p.top>dock.top+15)return p;await scroll('down',2);}throw Error('Missing '+label);};
 const edit=async(label,value)=>{let p=await find(label);await click(dock.right-77,p.top+p.height/2);await delay(120);await key('a',['Control']);await input({action:'text',text:String(value)});await key('Return');await delay(450);return save()};
 if(process.env.GPUI_EDITOR_PARAMETRIC_PHASE==='invalid'){
   const wordsFor=async name=>(await textAt(name,all)).map(w=>w.text).join(' ');
   const invalid=async(label,value,expected,range)=>{
      const st=await edit(label,value);assert.deepEqual(st,expected,label+' '+value+' must not mutate source');
      const displayed=await wordsFor('invalid-'+label+'-'+value);
      assert.match(displayed,range,label+' '+value+' precise inline constraint');
      assert.doesNotMatch(displayed,/Wait for this shape|edit its path in Code/i,label+' invalid must not claim missing bounds');
   };
   const recovered=async(label,value,prior)=>{
      const st=await edit(label,value);assert.notDeepEqual(st,prior,label+' recovery writes once');
      const displayed=await wordsFor('valid-'+label+'-'+value);
      assert.doesNotMatch(displayed,/Wait for this shape|edit its path in Code|Enter a whole number|Enter a number between/i,label+' valid recovery clears hint');
      return st;
   };
   await arm('Polygon');const p=world(310,210);await click(p.x,p.y);await delay(500);let poly=await save();
   for(const v of [2,61,'abc',3.5])await invalid('Sides',v,poly,/whole number.*3.*60/i);
   let poly7=await recovered('Sides',7,poly);assert.equal(shapes(poly7)[0].count,7);
   for(const v of [-1,4097,'abc'])await invalid('Corner radius',v,poly7,/0.*4,?096|0.*4096/i);
   let polyRounded=await recovered('Corner radius',12,poly7);assert.equal(shapes(polyRounded)[0].cornerRadius,12);
   await undo(poly7);await redo(polyRounded);
   await arm('Star');let q=world(600,350);await click(q.x,q.y);await delay(500);let star=await save();
   for(const v of [2,61,'foo'])await invalid('Points',v,star,/whole number.*3.*60/i);
   let star7=await recovered('Points',7,star);assert.equal(shapes(star7)[1].count,7);
   for(const v of [4,96,'foo'])await invalid('Inner ratio',v,star7,/5.*95/i);
   let ratio=await recovered('Inner ratio',35,star7);assert.equal(shapes(ratio)[1].innerRatio,0.35);
   for(const v of [-2,5000,'foo'])await invalid('Corner radius',v,ratio,/0.*4,?096|0.*4096/i);
   let round=await recovered('Corner radius',8,ratio);assert.equal(shapes(round)[1].cornerRadius,8);
   await undo(ratio);await redo(round);await shot('invalid-recovery-final');
   console.log('DES289 invalid ranges, nonnumeric, exact source preservation and valid recovery, single Undo/Redo verified');return;
 }
 await arm('Polygon');let p=world(240,170);await click(p.x,p.y);await delay(450);let one=await save();let poly=shapes(one)[0];assert.equal(poly.kind,'polygon');assert.equal(poly.count,5);assert.deepEqual(poly.size,[120,120]);await shot('polygon-click');
 // Shift + Alt use same initial pointer as centre and equal viewport.
 await arm('Star');const a=world(660,420),b=world(760,600);await input({action:'drag',from:a,to:b,modifiers:['Shift','Alt'],hold:300});await delay(500);
 let two=await save(),star=shapes(two)[1];assert.equal(star.kind,'star');assert.equal(star.count,5);assert.equal(star.innerRatio,0.5);assert.equal(star.size[0],star.size[1]);assert.equal(star.rotation,15);await shot('star-shift-alt');
 let counted=await edit('Points',7);assert.equal(shapes(counted)[1].count,7);
 let ratio=await edit('Inner ratio',35);assert.equal(shapes(ratio)[1].innerRatio,0.35);
 let rounded=await edit('Corner radius',18);star=shapes(rounded)[1];assert.equal(star.cornerRadius,18);assert.match(star.d,/ C|C/);assert.equal(shapes(rounded)[0].d,poly.d);await shot('rounded-star');
 await writeFile(join(folder,'parametric-source.json'),JSON.stringify(source(rounded)));
 let wrong=await edit('Points',2);assert.deepEqual(wrong,rounded);await key('Escape');await click(a.x,a.y);await delay(420);
 // Restore the last committed value before entering point mode.
 let editPoints=await find('Edit points');await at(editPoints);await delay(650);let converted=await save();assert.equal(shapes(converted).length,1);assert.ok(source(converted).h.includes(star.d),'conversion keeps the exact rounded d');
 await shot('converted-points');await undo(rounded);await redo(converted);await shot('converted-redo');
 const otherKeys=Object.keys(base).filter(k=>!k.startsWith(source(base).k.replace('index.html','')));for(const k of otherKeys)assert.equal(converted[k],base[k],k);
 await writeFile(join(folder,'converted-source.json'),JSON.stringify(source(converted)));
 console.log('DES289 native viewport modifiers, parametric fields, invalid refusal, one-step conversion/Undo/Redo complete');
}
