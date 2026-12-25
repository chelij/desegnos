import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const ids=Object.fromEntries(['anchor','shape','open','ring','peer'].map(k=>[k,randomUUID()]));
const layer=(id,name,kind)=>`data-d="${ids[id]}" data-d-name="${name}" data-d-kind="${kind}"`;
const vector=(id,name,d,fill,compound=false)=>`<div ${layer(id,name,'path')}${compound?' data-d-compound="true"':''}><svg viewBox="0 0 1 1" preserveAspectRatio="none" style="display:block;width:100%;height:100%;overflow:visible"><path d="${d}" fill="${fill}" stroke="${fill==='none'?'#12588d':'none'}" stroke-width="4" vector-effect="non-scaling-stroke"${compound?' fill-rule="evenodd"':''}/></svg></div>`;
const css=(id,x,y,w,h,paint='')=>`[data-d="${ids[id]}"]{position:absolute;left:${x}px;top:${y}px;width:${w}px;height:${h}px;${paint}}`;
export const pointsFixture={name:'Point edit lab',pin:{id:randomUUID(),hex:'#d71c84'},code:{
 html:'<!doctype html><html><body>'+ `<div ${layer('anchor','Calibration','box')}></div>`+
 vector('shape','Point Lab','M 0 0 L 0.5 0 L 1 0 L 1 1 L 0.5 1 L 0 1 Z','#ef521c')+
 vector('open','Open Line','M 0 0 C 0.2 0.4 0.3 0.4 0.5 0.5 C 0.7 0.6 0.8 0.8 1 1','none')+
 vector('ring','Compound Ring','M 0 0 L 1 0 L 1 1 L 0 1 Z M 0.3 0.3 L 0.7 0.3 L 0.7 0.7 L 0.3 0.7 Z','#19a171',true)+
 `<div ${layer('peer','Peer','box')}></div></body></html>`,
 css:'html,body{margin:0;background:#edf0f3}'+css('anchor',40,40,100,80,'background:#a51fe5')+css('shape',260,160,360,300)+css('open',690,180,260,220)+css('ring',700,475,320,240)+css('peer',1060,80,90,110,'background:#19a4e2'),js:''},
 phone:{html:`<!doctype html><html><body><div ${layer('peer','Phone peer','box')}>Peer</div></body></html>`,css:'div{color:blue}',js:''}};
export async function verifyVectorPoints({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y,mods=[])=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},modifiers:mods});
 const seek=async(label,name=label,region=dock)=>{for(let i=0;i<7;i++){await shot(name+'-'+i);const w=phrase(await words(join(folder,name+'-'+i+'.png'),region),label);if(w)return w;await delay(180)}throw Error('Missing '+label)};
 const at=w=>click(w.left+w.width/2,w.top+w.height/2);
 await cefBrowser();let anchor;for(let i=0;i<10&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const cw=(x,y,mods=[])=>{let p=world(x,y);return click(p.x,p.y,mods)};
 const drag=(a,b,modifiers=[])=>input({action:'drag',from:world(...a),to:world(...b),hold:350,modifiers});
 const saved=()=>JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}));
 const save=async()=>{await key('s',['Control']);await delay(650);return saved()};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],k}};
 const pathData=(st,id='shape')=>JSON.parse(execFileSync('python3',['-c',`import json,sys,re
from bs4 import BeautifulSoup
o=json.load(sys.stdin);s=BeautifulSoup(o['h'],'html.parser');p=s.find(attrs={'data-d':o['id']}).find('path');print(json.dumps({'d':p['d'],'modes':p.get('data-d-handle-modes')}))`],{encoding:'utf8',input:JSON.stringify({...source(st),id:ids[id]})}));
 const npoints=d=>{const commands=[...d.matchAll(/([MLC])([^MLCZ]*)/g)].map(m=>m[2].trim().split(/[ ,]+/).map(Number).slice(-2));return commands.length-(d.includes('Z')&&commands.length>1&&commands.at(-1).every((v,i)=>Math.abs(v-commands[0][i])<1e-7)?1:0)};
 const undo=async(expected)=>{await key('z',['Control']);await delay(480);assert.deepEqual(await save(),expected)};
 const redo=async(expected)=>{await key('z',['Control','Shift']);await delay(480);assert.deepEqual(await save(),expected)};
 const phase=process.env.GPUI_EDITOR_POINTS_PHASE??'closed';
 const base=await save();
 if(phase==='compound'){
   await cw(715,500);await delay(400);await at(await seek('Edit points','compound-edit'));await delay(450);
   await cw(700,475);await cw(796,547,['Shift']);await delay(300);await shot('compound-selected');
   assert.ok(phrase(await words(join(folder,'compound-selected.png'),dock),'2 selected'));
   await key('Right',['Shift']);await delay(400);let next=await save();assert.notEqual(pathData(next,'ring').d,pathData(base,'ring').d);
   assert.equal((pathData(next,'ring').d.match(/M/g)||[]).length,2);
   await writeFile(join(folder,'compound-points-source.json'),JSON.stringify(source(next)));
   await undo(base);await redo(next);await key('a',['Control']);await delay(200);await shot('all-contour-selected');
   assert.ok(phrase(await words(join(folder,'all-contour-selected.png'),dock),'8 selected'));
   await key('Delete');await delay(300);assert.deepEqual(await save(),next,'whole compound delete must refuse');await shot('compound-minimum-refusal');
   await undo(base);console.log('Compound cross-contour multi-anchor nudge, exact Undo/Redo, select all, no-invalid-delete passed');return;
 }
 if(phase==='open'){
   await cw(820,290);await delay(400);await at(await seek('Edit points','open-line-edit'));await delay(450);
   await cw(690,180);await cw(820,290,['Shift']);await delay(250);await shot('open-selected');assert.ok(phrase(await words(join(folder,'open-selected.png'),dock),'2 selected'));
   await key('Right',['Shift']);await delay(400);let next=await save();assert.notEqual(pathData(next,'open').d,pathData(base,'open').d);assert.equal(npoints(pathData(next,'open').d),3);await undo(base);
   await cw(820,290);await delay(300);await at(await seek('Mirrored','open-mode'));await delay(400);let mirror=await save();assert.match(pathData(mirror,'open').modes,/mirrored/);
   await key('Escape');await cw(820,290);await delay(350);await at(await seek('Edit points','reopen-open'));await delay(350);await cw(820,290);await shot('open-reopen-mode');
   await writeFile(join(folder,'open-points-source.json'),JSON.stringify(source(mirror)));await undo(base);
   console.log('Open curve multi-anchor movement, mirrored mode, reentry and exact Undo passed');return;
 }
 await cw(420,300);await delay(450);await at(await seek('Edit points','open-points'));await delay(500);await shot('initial-points');
 await cw(260,160);await cw(440,160,['Shift']);await delay(250);await shot('selected-two');await key('Right',['Shift']);await delay(500);
 let nudged=await save();assert.notEqual(pathData(nudged).d,pathData(base).d);assert.equal(npoints(pathData(nudged).d),6);await writeFile(join(folder,'nudged.json'),JSON.stringify(source(nudged)));
 await undo(base);await redo(nudged);await undo(base);
 await cw(260,160);await cw(440,160,['Shift']);await drag([260,160],[290,200],['Control']);await delay(600);let moved=await save();assert.notEqual(pathData(moved).d,pathData(base).d);await shot('multi-drag');await writeFile(join(folder,'moved.json'),JSON.stringify(source(moved)));await undo(base);
 await cw(260,160);await cw(440,160,['Shift']);await input({action:'drag',from:world(260,160),to:world(295,195),cancelDrag:true,hold:250,modifiers:['Control']});await delay(350);assert.deepEqual(await save(),base,'Escape cancels whole multi-anchor drag');
 await drag([220,125],[490,195]);await delay(300);await shot('marquee-two');await key('Delete');await delay(450);let deleted=await save();assert.equal(npoints(pathData(deleted).d),4);await undo(base);
 await drag([350,160],[350,215],['Control']);await delay(500);let bent=await save();assert.equal(npoints(pathData(bent).d),6);assert.match(pathData(bent).d,/C/);await shot('bent');await writeFile(join(folder,'bent.json'),JSON.stringify(source(bent)));await undo(base);
 await cw(350,160);await delay(500);let inserted=await save();assert.equal(npoints(pathData(inserted).d),7);await undo(base);
 await cw(440,160);await delay(250);await at(await seek('Mirrored','mirror-mode'));await delay(450);let mirrored=await save();assert.match(pathData(mirrored).modes,/mirrored/);await shot('mirror-selected');await at(await seek('Angle only','angle-mode'));await delay(450);let angle=await save();assert.match(pathData(angle).modes,/angle_only/);
 await at(await seek('Disconnected','disconnect-mode'));await delay(500);let free=await save();assert.match(pathData(free).modes,/disconnected/);await undo(angle);await redo(free);await shot('mode-final');
 for(const k of Object.keys(base).filter(k=>!k.startsWith(source(base).k.replace('index.html',''))))assert.equal(free[k],base[k],k);
 await writeFile(join(folder,'points-source.json'),JSON.stringify(source(free)));console.log('Actual Edit Points select/nudge/group drag/marquee delete/segment bend/insertion/modes/history & layout isolation passed');
}
