import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase,clipboardText} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','outer','inner','a','b','peer'].map(k=>[k,randomUUID()]));
const tag=(k,label,kind='box')=>`data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${label}"`;
const css=(k,x,y,w,h,fill)=>`[data-d="${ids[k]}"]{position:absolute;left:${x}px;top:${y}px;width:${w}px;height:${h}px;background:${fill}}`;
export const booleanFixture={name:'Boolean lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{html:`<!doctype html><html><body><div ${tag('anchor','Anchor')}></div><div ${tag('outer','Outer')}></div><div ${tag('inner','Inner','ellipse')}></div><div ${tag('a','Box A')}></div><div ${tag('b','Box B')}></div><div ${tag('peer','Peer')}></div></body></html>`,css:'html,body{margin:0;background:#f2f4f5}'+css('anchor',40,40,100,80,'#a51fe5')+css('outer',230,130,320,280,'#ef521c')+css('inner',310,190,160,160,'#165edc')+`[data-d="${ids.inner}"]{border-radius:50%}`+css('a',640,180,200,180,'#ef881c')+css('b',770,280,180,180,'#aa22cc')+css('peer',950,60,100,90,'#16a3ee'),js:''},phone:{html:`<!doctype html><html><body><div ${tag('peer','Phone peer')}>Phone</div></body></html>`,css:'div{color:blue}',js:''}};
const phase=process.env.GPUI_EDITOR_BOOLEAN_PHASE??'normal';
if(phase==='wrapper'||phase==='wrapper-left'){
 const root=(k,fill)=>`<svg ${tag(k,k,'path')} viewBox="0 0 1 1" preserveAspectRatio="none" style="display:block;overflow:visible"><path d="M 0 0 L 1 0 L 1 1 L 0 1 Z" fill="${fill}"/></svg>`;
 for(const [k,fill] of [['outer','#ef521c'],['inner','#165edc']]){
   const markup=new RegExp('<div data-d="'+ids[k]+'"[^>]*></div>');
   booleanFixture.code.html=booleanFixture.code.html.replace(markup,root(k,fill));
   booleanFixture.code.css=booleanFixture.code.css.replace(new RegExp('(\\[data-d="'+ids[k]+'"\\]\\{[^}]*?)background:[^}]+'), '$1');
 }
 booleanFixture.code.css=booleanFixture.code.css.replace(`[data-d="${ids.inner}"]{border-radius:50%}`,'')+(phase==='wrapper-left'?'div[data-d-kind=path]{left:230.005px!important}':'div[data-d-kind=path]{background:#803a14!important;border:12px solid #db8029!important;transform:translate(11px,7px)!important}');
}
if(phase==='structural'){
 booleanFixture.code.html=booleanFixture.code.html.replace(`<div ${tag('outer','Outer')}`,`<div id="first" ${tag('outer','Outer')}`).replace(`<div ${tag('peer','Peer')}`,`<div id="peer" ${tag('peer','Peer')}`);
 booleanFixture.code.css+='#first ~ #peer{background:#eaa319}';
}
if(phase==='flow'){
 booleanFixture.code.css=booleanFixture.code.css.replace(`[data-d="${ids.inner}"]{position:absolute`,`[data-d="${ids.inner}"]{position:relative`);
}
if(phase==='nested'){
 booleanFixture.code.html=booleanFixture.code.html.replace(`<div ${tag('a','Box A')}`,`<section style="position:absolute;left:600px;top:40px;width:600px;height:500px"><div ${tag('a','Box A')}`).replace(`<div ${tag('peer','Peer')}></div>`,`<div ${tag('peer','Peer')}></div></section>`);
 for(const [k,x,y,w,h] of [['a',40,140,200,180],['b',170,240,180,180],['peer',350,20,100,90]]){
   booleanFixture.code.css=booleanFixture.code.css.replace(new RegExp('(\\[data-d="'+ids[k]+'"\\]\\{position:absolute;)left:[^;]+;top:[^;]+;'),'$1left:'+x+'px;top:'+y+'px;');
 }
 booleanFixture.code.css+='aside i:first-child{color:#fff} section{box-sizing:border-box} svg{display:block}';
}
export async function verifyVectorBoolean({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const at=w=>click(w.left+w.width/2,w.top+w.height/2);
 const seek=async(label,name=label,region=all)=>{for(let i=0;i<7;i++){await shot(name+'-'+i);const ws=await words(join(folder,name+'-'+i+'.png'),region);let w=phrase(ws,label);if(w)return w;await delay(200);}throw Error('Missing '+label)};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const clickWorld=(x,y,opts={})=>{let p=world(x,y);return click(p.x,p.y,opts)};
 const saved=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async()=>{await key('s',['Control']);await delay(1000);return saved()};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const compound=st=>JSON.parse(execFileSync('python3',['-c',`import json,sys
from bs4 import BeautifulSoup
doc=BeautifulSoup(sys.stdin.read(),'html.parser');print(json.dumps([{"id":p['data-d'],"d":p.path['d'],"fill":p.path.get("fill"),"rule":p.path.get("fill-rule")} for p in doc.select('[data-d-compound]')]))`],{input:source(st).h,encoding:'utf8'}));
 const base=await save();
 const undo=async(expected)=>{await key('Escape');await key('z',['Control']);await delay(450);assert.deepEqual(await save(),expected)};
 const redo=async(expected)=>{await key('z',['Control','Shift']);await delay(450);assert.deepEqual(await save(),expected)};
 if(['wrapper','wrapper-left','structural','flow'].includes(phase)){
   await clickWorld(250,155);await delay(400);await clickWorld(390,270,{modifiers:['Shift']});await delay(500);
   await at(await seek('Combine','guard-combine',canvas));await delay(250);await at(await seek('Union','guard-union'));await delay(400);
   await shot('guard-refusal');const notice=(await words(join(folder,'guard-refusal.png'),all)).map(x=>x.text).join(' ');
   const expected=phase==='wrapper'||phase==='wrapper-left'?/shared CSS.*Code/i:phase==='structural'?/structural CSS.*Code/i:/absolute.*parent|absolutely positioned sibling/i;
   assert.match(notice,expected,'actionable refusal: '+notice);if(phase==='wrapper-left')assert.match(notice,/left/i);
   assert.deepEqual(await save(),base,'refusal preserves exact all code blobs');
   // A refusal never creates an Undo step: the first Undo has nothing to undo.
   await key('z',['Control']);await delay(400);assert.deepEqual(await save(),base);
   if(phase==='structural'){
     // Same shared selector remains untouched when a different pair is combined.
     await key('Escape');await clickWorld(660,205);await delay(400);await clickWorld(915,425,{modifiers:['Shift']});await delay(350);
     await at(await seek('Combine','guard-unrelated-combine',canvas));await delay(250);await at(await seek('Union','guard-unrelated-union'));await delay(700);
     const valid=await save();assert.equal(compound(valid).length,1);assert.ok(source(valid).c.includes('#first ~ #peer'));
     await undo(base);await redo(valid);await writeFile(join(folder,'compound-source.json'),JSON.stringify(source(valid)));
   }
   console.log('DES290 '+phase+' exact refusal, actionable notice, no history and valid unrelated control where applicable');return;
 }
 await clickWorld(250,155);await delay(400);await clickWorld(390,270,{modifiers:['Shift']});await delay(500);
 await at(await seek('Combine','selection-combine',canvas));await delay(250);await at(await seek('Subtract','subtract-menu'));await delay(700);await shot('ring-attempt');
 let ring=await save();let [r]=compound(ring);assert.ok(r,'compound saved');assert.equal(r.rule,'evenodd');assert.equal((r.d.match(/M/g)||[]).length,2);assert.equal(r.fill,'#ef521c');await shot('ring-after-subtract');
 assert.ok(!source(ring).h.includes(ids.outer)&&!source(ring).h.includes(ids.inner));await undo(base);await redo(ring);
 // Click the empty interior after clearing selection; it must not select the
 // transparent wrapper. The Properties heading is no longer the result.
 await key('Escape');await clickWorld(390,270);await delay(450);await shot('hole-pick');
 const holeWords=await words(join(folder,'hole-pick.png'),dock);
 assert.ok(!phrase(holeWords,'Subtract'),'transparent hole must not select its wrapper');
 await clickWorld(250,155);await delay(350);await clickWorld(250,155,{button:3});await delay(300);
 await at(await seek('Copy as SVG','copy-svg'));await delay(1000);let svg=await clipboardText();
 assert.match(svg,/fill-rule="evenodd"/);assert.ok(!svg.includes('data:image/png'));await writeFile(join(folder,'compound-selection.svg'),svg);
 // Edit an inner contour independently using native Points.
 await clickWorld(250,155);await delay(350);
 let ep=await seek('Edit points','points',dock);await at(ep);await delay(500);
 let a=world(390,190),b=world(400,165);await input({action:'drag',from:a,to:b,hold:300});await delay(600);
 let edited=await save();assert.notEqual(compound(edited)[0].d,r.d);assert.equal((compound(edited)[0].d.match(/M/g)||[]).length,2);await shot('compound-points');await undo(ring);await redo(edited);
 await key('Escape');await delay(250);await clickWorld(660,205);await delay(400);await clickWorld(915,425,{modifiers:['Shift']});await delay(400);
 await clickWorld(660,205,{button:3});await delay(300);await at(await seek('Combine','combine-context'));await delay(200);await at(await seek('Union','union-menu'));await delay(700);let united=await save();assert.equal(compound(united).length,2);assert.ok(source(united).h.includes(ids.peer));await shot('union-actual');await undo(edited);await redo(united);
 for(const k of Object.keys(base).filter(k=>!k.startsWith(source(base).k.replace('index.html',''))))assert.equal(united[k],base[k],k);
 await key('Escape');await clickWorld(660,205);await delay(300);await clickWorld(970,80,{modifiers:['Shift']});await delay(400);
 await at(await seek('Combine','disjoint-combine',canvas));await delay(250);await at(await seek('Union','disjoint-union'));await delay(650);
 let disjoint=await save();assert.equal(compound(disjoint).length,2);
 const island=compound(disjoint).find(x=>x.id!==r.id);assert.equal((island.d.match(/M/g)||[]).length,2);
 await key('Escape');await key('p');await delay(300);await clickWorld(970,80);await delay(500);await shot('pen-second-island');
 assert.ok(phrase(await words(join(folder,'pen-second-island.png'),dock),'Done'),'Pen opens a compound from the second island');
 await key('Escape');await undo(united);await redo(disjoint);
 await writeFile(join(folder,'compound-source.json'),JSON.stringify(source(disjoint)));
 console.log('DES290 selection Combine, ring hole, edited inner contour, second union, exact Undo/Redo and layout isolation verified');
}
