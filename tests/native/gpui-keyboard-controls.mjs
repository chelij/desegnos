// Guard GPUI's single keyboard-click route and actual roving segment focus.
// The fixture is a disposable typography project created by gpui-editor.mjs.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const exec=promisify(execFile);

export async function verifyKeyboardControls({folder,path,input,shot,key,window,visibleArtboard,cefBrowser}){
 const w=window,right=w.x+w.width;
 const region={left:w.x,top:w.y,right,bottom:w.y+w.height};
 const dock={left:right-265,top:w.y+70,right,bottom:w.y+w.height-30};
 const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
 const at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const scan=async(name,area=region)=>{await shot(name);return words(join(folder,name+'.png'),area)};
 const find=async(label)=>{
   for(let i=0;i<8;i++){
     const labelBox=phrase(await scan('keyboard-controls-dock',dock),label);
     if(labelBox)return labelBox;
     await input({action:'wheel',point:{x:right-110,y:dock.bottom-80},direction:'down',count:2});await delay(140);
   }
   assert.fail('Expected Text property '+label);
 };
 const read=async()=>{
   await key('s',['Control']);await delay(350);
   const {stdout}=await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')},sort_keys=True))
`,path]);return JSON.parse(stdout);
 };
 await cefBrowser();
 const body=await visibleArtboard([237,225,118],{tolerance:3});await click(body.x+18,body.y+12);await delay(350);
 const layers=phrase(await scan('keyboard-controls-before',dock),'Layers');if(layers){await click(right-18,layers.top+layers.height/2);await delay(200);}
 const initial=await read(),cssKey=Object.keys(initial).find(k=>initial[k].includes('#body-copy{background:'));assert.ok(cssKey);
 const caseRow=await find('Case');
 // Click the current None segment, then physically traverse successive
 // neighbors. A stale focus on None causes the historical upper→upper bug.
 await click(dock.left+72,caseRow.top+caseRow.height/2);await delay(250);
 const moveCase=async(direction,expected)=>{
   await key(direction);await delay(400);const s=await read();
   if(expected)assert.match(s[cssKey],new RegExp('text-transform:\\s*'+expected+'(?:[;}]|\\s)'));
   else assert.doesNotMatch(s[cssKey],/text-transform:\s*(uppercase|lowercase|capitalize)/);
   return s;
 };
 await moveCase('Right','uppercase');await moveCase('Right','lowercase');
 const upper=await moveCase('Left','uppercase');
 await key('Return');await key('space');await delay(350);assert.deepEqual(await read(),upper,'Enter/Space on the focused selected segment must not reapply the old choice');
 await moveCase('Right','lowercase');await moveCase('Right','capitalize');await moveCase('Right',null);await moveCase('Left','capitalize');
 await shot('keyboard-case-actual-roving');
 const list=await find('List');await click(dock.left+75,list.top+list.height/2);await delay(250);
 for(const style of ['disc','decimal',null]){
   await key('Right');await delay(400);const s=await read();
   if(style)assert.match(s[cssKey],new RegExp('list-style-type:\\s*'+style+'(?:[;}]|\\s)'));
   else assert.doesNotMatch(s[cssKey],/list-style-type:\s*(disc|decimal)/);
 }
 await key('Escape');
 // Focus Menu from its actual following toolbar control using Tab traversal.
 // Menu used to track a non-tab-stop explicit handle.
 const menu=phrase(await scan('keyboard-menu-location'),'Menu');assert.ok(menu);
 const focusMenu=async(name)=>{
   await click(menu.left+menu.width+56,menu.top+menu.height/2);await delay(250);await key('Tab',['Shift']);await delay(200);
   await shot(name);
   const {stdout}=await exec('python3',['-c',`
from PIL import Image
import numpy as np,sys
im=np.array(Image.open(sys.argv[1]).convert('RGB'))
l,t,r,b=map(int,sys.argv[2:]);a=im[t:b,l:r]
print(int(np.sum(np.max(np.abs(a.astype(int)-np.array([13,153,255])),axis=2)<8)))
`,join(folder,name+'.png'),String(Math.floor(menu.left)-20),String(Math.floor(menu.top)-14),String(Math.ceil(menu.left+menu.width)+30),String(Math.ceil(menu.top+menu.height)+14)]);
   assert.ok(Number(stdout)>10,'Menu must be a real Tab stop with a focus ring');
 };
 const menuVisible=async(name)=>{const r=await scan(name);return !!phrase(r,'Open recent')&&!!phrase(r,'New project')};
 for(const k of ['Return','space','Down','Up']){
   await focusMenu('keyboard-menu-focus-'+k);await key(k);await delay(350);assert.ok(await menuVisible('keyboard-menu-open-'+k),k+' opens Menu once');
   await key('Escape');await delay(220);
 }
 await focusMenu('keyboard-menu-typeahead-focus');await key('Down');await delay(200);
 await input({action:'text',text:'keyboard'});await delay(250);await key('Return');await delay(450);
 const help=await scan('keyboard-menu-help-result');assert.ok(phrase(help,'Keyboard shortcuts'),'Activated the highlighted safe menu action');
 assert.ok(!phrase(help,'Open recent'),'Menu must not reopen on the same Enter release');
 await key('Escape');await delay(200);
 console.log('Keyboard controls: actual Case/List consecutive roving arrows + single activation, Menu Tab/Enter/Space/arrows + selected safe action.');
}
