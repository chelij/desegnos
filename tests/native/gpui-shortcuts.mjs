import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';

const ids=Object.fromEntries(['anchor','a','b','text','peer'].map(k=>[k,randomUUID()]));
const tag=(k,label,kind='box')=>`data-d="${ids[k]}" data-d-kind="${kind}" data-d-name="${label}"`;
const rule=(k,x,y,w,h,extra)=>`[data-d="${ids[k]}"]{position:absolute;left:${x}px;top:${y}px;width:${w}px;height:${h}px;${extra}}`;
export const shortcutFixture={name:'Canonical shortcuts lab',pin:{id:randomUUID(),hex:'#a15cdd'},code:{
 html:`<!doctype html><html><body><div ${tag('anchor','Anchor')}></div><div ${tag('a','Red shape')}></div><div ${tag('b','Green shape')}></div><div ${tag('text','Sample text','text')}>Shortcut sample</div><div ${tag('peer','Peer')}></div></body></html>`,
 css:'html,body{margin:0;background:#e2c191}'+rule('anchor',40,40,100,80,'background:#a51fe5')+rule('a',230,130,220,180,'background:#ef521c')+rule('b',350,220,220,180,'background:#27b544')+rule('text',630,220,330,100,'font-size:36px;color:#123456')+rule('peer',950,60,100,90,'background:#16a3ee'),js:'const shortcutProbe=1;'},
 phone:{html:`<!doctype html><html><body><div ${tag('a','Phone only')}>Phone</div></body></html>`,css:'body{background:#345981}',js:''}};
export async function verifyCanonicalShortcuts({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28};
 const canvas={left:window.x+70,right:dock.left,top:dock.top,bottom:dock.bottom};
 const all={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const click=(x,y,opts={})=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)},...opts});
 const seek=async(label,name)=>{for(let i=0;i<7;i++){await shot(name+'-'+i);let w=phrase(await words(join(folder,name+'-'+i+'.png'),all),label);if(w)return w;await delay(200);}throw Error('Missing '+label)};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(250);}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)});
 const clickWorld=(x,y,opts={})=>{let p=world(x,y);return click(p.x,p.y,opts)};
 const save=async()=>{await key('s',['Control']);await delay(600);return JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}))};
 const source=st=>{let k=Object.keys(st).find(k=>k.endsWith('index.html')&&st[k].includes(ids.anchor));return {h:st[k],c:st[k.replace('index.html','styles.css')],j:st[k.replace('index.html','script.js')],k}};
 const base=await save();
 const undo=async(expected)=>{await key('Escape');await key('z',['Control']);await delay(350);assert.deepEqual(await save(),expected,'exact source Undo')};
 const variant=process.env.DES300_VARIANT??'booleans';
 if(variant==='booleans'){
  for(const op of ['u','s','i','e']){
   await key('Escape');await delay(250);await clickWorld(250,155);await delay(250);await clickWorld(540,365,{modifiers:['Shift']});await delay(350);
   await key(op,['Alt','Shift']);await delay(500);const result=await save();await shot('boolean-'+op);
   assert.match(source(result).h,/data-d-compound/,'real Boolean '+op);assert.ok(!source(result).h.includes(ids.a)&&!source(result).h.includes(ids.b));assert.ok(source(result).h.includes(ids.peer));
   for(const k in base)if(!k.startsWith(source(base).k.replace('index.html','')))assert.equal(result[k],base[k],'isolated '+k);
   await undo(base);
  }
 }else if(variant==='edit'){
  await clickWorld(670,245);await delay(350);
  for(const [k,re] of [['b',/font-weight:\s*(700|bold)/],['i',/font-style:\s*italic/],['u',/text-decoration(?:-line)?:\s*underline/]]){
   await key(k,['Control']);await delay(350);await shot('text-'+k);assert.match(source(await save()).c,re);
  }
  await clickWorld(250,155);await delay(300);
  for(const [k,n] of [['3','0.3'],['7','0.7'],['0','1']]){
   await key(k);await delay(450);let result=source(await save());await shot('opacity-'+k);if(k!=='0')assert.match(result.c,new RegExp('opacity:\\s*'+n.replace('.','\\.')));
  }
  await key('i');await delay(350);await clickWorld(85,70);await delay(600);await shot('sampled-purple');assert.match(source(await save()).c.split(ids.a)[1].split('}')[0],/background-color:\s*#a51fe5/i);
  await key('i',['Shift']);await delay(300);await seek('Shape','insert');
  await key('Escape');await delay(200);
  await key('F1');await delay(350);await seek('Keyboard shortcuts','f1-help');await key('Escape');await delay(200);
  await clickWorld(250,155);await delay(300);await key('slash',['Shift']);await delay(350);await seek('Keyboard shortcuts','question-help');await key('Escape');
 } else if(variant==='tools'){
  await key('p');await delay(250);await clickWorld(660,400);await clickWorld(730,440);await clickWorld(800,420);await key('Return');await delay(500);await shot('pen');
  let result=await save();assert.match(source(result).h,/data-d-kind="path"/);
  await key('a');await delay(400);await shot('points');
  await key('v');await delay(350);
  let from=world(580,520),to={x:from.x+65,y:from.y+30};
  await input({action:'drag',from,to,holdPan:true});await delay(500);let [now]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.ok(now&&now.x>anchor.x+40,'held Space pans');
  await input({action:'click',point:{x:now.x+now.width/2|0,y:now.y+now.height/2|0},holdZoom:true});await delay(450);
  let [zoomed]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.ok(zoomed&&zoomed.width>now.width,'held Z zooms');await shot('held-zoom');
  await click(zoomed.x+zoomed.width/2,zoomed.y+zoomed.height/2);await delay(400);let [released]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.equal(released?.width,zoomed.width,'ordinary click after Z release retains zoom');
  await input({action:'click',point:{x:zoomed.x+zoomed.width/2|0,y:zoomed.y+zoomed.height/2|0},holdZoom:true,modifiers:['Alt']});await delay(450);
  let [out]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.ok(out&&out.width<zoomed.width,'Alt+Z zooms out');await shot('held-zoom-out');
  await click(out.x+out.width/2,out.y+out.height/2);await delay(400);let [ordinary]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});assert.equal(ordinary?.width,out.width,'ordinary click after Alt+Z release retains zoom');
  assert.deepEqual(await save(),result,'camera shortcuts preserve source');
 }
 console.log('DES300 native canonical shortcuts '+variant+' PASS');
}
