// Real Text Add modifier, browser paint and exact per-element history.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {promisify} from 'node:util';
import {execFile} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase,words,clipboardText} from './gpui-floating-panel.mjs';
const exec=promisify(execFile), id=randomUUID(),peer=randomUUID();
const yellow=[237,225,118],green=[73,191,142];
const paragraph='The quick brown fox crosses the open grassy field before the moon rises. A long headline and paragraph should wrap to fill several rows without losing its editable text. This last line must remain in source.';
export const typographyFixture={
 name:'Typography fixture',
 code:{
  html:`<!doctype html><html><body><main><p data-d="${id}" data-d-kind="text" data-d-name="Long paragraph" id="body-copy">${paragraph}</p><p data-d="${peer}" data-d-kind="text" data-d-name="Next paragraph" id="peer">Following paragraph 123 456.</p></main></body></html>`,
  css:`html,body{margin:0;background:#172a44}main{position:absolute;left:180px;top:180px;width:600px}p{box-sizing:border-box;margin:0;width:520px;font:400 34px/1.2 Arial;color:#202020;padding:8px;white-space:pre-wrap}#body-copy{background:rgb(${yellow})${process.env.GPUI_TEST_TYPOGRAPHY_FIXED==="1"?";height:310px":""}${process.env.GPUI_TEST_TYPOGRAPHY_PADDED==="1"?";padding-bottom:48px":""}}#peer{background:rgb(${green});font-variant-numeric:oldstyle-nums}`,
  js:'/* typography fixture */'
 },
 // Identical layer hook in another independently owned artboard.
 phone:process.env.GPUI_TEST_TYPOGRAPHY_SIDEBAR==="1"
   ? {html:`<main><p data-d="${id}" data-d-kind="text">Phone unchanged</p></main>`,
      css:'body{background:#ffffdd}p{font:20px Arial;color:#333}',js:''}
   : undefined
};
export async function verifyTypography({folder,path,input,shot,key,window,visibleArtboard,pixelBounds,cefBrowser}){
 await cefBrowser();
 const click=point=>input({action:'click',point:{x:Math.round(point.x),y:Math.round(point.y)}});
 const before=await visibleArtboard(yellow,{tolerance:3}), peerBefore=await visibleArtboard(green,{tolerance:3});
 const point={x:before.x+Math.min(18,before.width/3),y:before.y+Math.min(15,before.height/3)};
 await click(point);await delay(350);
 const right=window.x+window.width, dock={left:right-265,right,top:window.y+70,bottom:window.y+window.height-30};
 const snap=async()=>{await shot('typography-dock');return words(join(folder,'typography-dock.png'),dock);};
 const center=r=>({x:r.left+r.width/2,y:r.top+r.height/2});
 const layers=phrase(await snap(),'Layers');if(layers){await click({x:right-18,y:layers.top+layers.height/2});await delay(300);}
 const scroll=async(direction='down',count=3)=>{await input({action:'wheel',point:{x:right-110,y:dock.bottom-80},direction,count});await delay(200);};
 const find=async(label,options={})=>{
   for(let i=0;i<14;i++){
     const rows=await snap();let r=phrase(rows,label);
     if(r&&options.after){const after=phrase(rows,options.after);if(after) r=phrase(rows.filter(w=>w.top>after.top),label);}
     if(r)return r;
     await scroll(options.direction||'down',2);
   }
   assert.fail(`${label} not visible in Text properties`);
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
 const root=await read(),cssKey=Object.keys(root).find(k=>root[k].includes('#body-copy{background:'));
 assert.ok(cssKey);
 const add=async(label)=>{
    // Add modifier beneath the Text extras, not the Layout/Appearance one.
    await click(center(await find('Add modifier',{after:'Text shadow'})));
    await delay(220);const choice=await find(label);console.log("Typography menu click",label,center(choice));await click(center(choice));await delay(450);await shot("typography-after-"+label.toLowerCase().replaceAll(" ","-"));
 };
 const remove=async(label)=>{
    const r=await find(label,{direction:'up'});
    await click({x:right-19,y:r.top+r.height/2});await delay(430);
 };
 if(process.env.GPUI_TEST_TYPOGRAPHY_SIDEBAR==="1"){
   const text=await find('The quick brown fox',{direction:'up'});
   await click(center(text));await key('a',['Control']);await key('c',['Control']);
   assert.equal(await clipboardText(),paragraph,'Actual focused text property');
   await input({action:'text',text:'Short heading'});await delay(1750);
   const draftPeer=await visibleArtboard(green,{tolerance:3});
   await shot('typography-sidebar-draft');console.log('sidebar peer initial/draft',peerBefore,draftPeer);
   assert.ok(draftPeer.y<peerBefore.y-10,'Same-ID Desktop property draft must preview before commit');
   // Restore the real copied original via the editor's paste route; a
   // blind 180-character XTEST burst isn't a reliable typed-input oracle.
   await key('a',['Control']);await delay(120);await key('v',['Control']);await delay(1750);
   await key('a',['Control']);await key('c',['Control']);
   assert.equal(await clipboardText(),paragraph,'Restored focused draft');
   let restoredPeer;
   const deadline=Date.now()+3000;do {restoredPeer=await visibleArtboard(green,{tolerance:3});if(Math.abs(restoredPeer.y-peerBefore.y)<=2)break;await delay(150);}while(Date.now()<deadline);
   await shot('typography-sidebar-revert');console.log('sidebar peer restored',restoredPeer);
   assert.ok(Math.abs(restoredPeer.y-peerBefore.y)<=2,'Reverting the draft restores live reflow');
 }
 await add('Text wrap');
 let state=await read();assert.match(state[cssKey],/text-wrap-style:balance/);
 assert.ok(Object.values(state).some(v=>v.includes('This last line must remain in source.')));
 await add('Max lines');
 state=await read();assert.match(state[cssKey],/-webkit-line-clamp:2/);
 const localBounds={left:before.x-1,right:before.x+before.width+1,top:before.y-2,bottom:peerBefore.y+peerBefore.height+20,tolerance:3};
 const [after]=await pixelBounds([yellow],localBounds);assert.ok(after.height<Math.min(before.height-10,process.env.GPUI_TEST_TYPOGRAPHY_PADDED==="1"?60:45),`Clamp must visibly shorten the paragraph ${before.height}->${after.height}`);
 const [peerAfter]=await pixelBounds([green],localBounds);assert.ok(peerAfter.y<peerBefore.y-10,'Following paragraph moved with reflow');
 if(process.env.GPUI_TEST_TYPOGRAPHY_PADDED==="1"){
    await shot('typography-clamped-padding');
    const zoom=before.width/520;
    const start=Math.round(after.y+after.height-48*zoom+2);
    const {stdout}=await exec('python3',['-c',`
from PIL import Image
import sys
im=Image.open(sys.argv[1]).convert('RGB')
l,r,t,b=map(int,sys.argv[2:])
print(sum(max(im.getpixel((x,y)))<100 for y in range(t,b) for x in range(l,r)))
`,join(folder,'typography-clamped-padding.png'),String(Math.round(after.x+5)),String(Math.round(after.x+after.width-5)),String(start),String(Math.round(after.y+after.height-2))]);
    assert.equal(Number(stdout.trim()),0,'No extra glyphs may paint inside bottom padding');
 }


 if(process.env.GPUI_TEST_TYPOGRAPHY_INLINE==="1"){
    const clamped=state;
    await shot('typography-inline-before');
    const startEdit=async()=>{await input({action:'click',point,count:2});await delay(380);};
    await startEdit();const [expanded]=await pixelBounds([yellow],localBounds);
    assert.ok(expanded&&expanded.height>after.height+20,'Inline edit must reveal the hidden text instead of typing into a clipped scrollbox');
    await key('a',['Control']);await key('c',['Control']);
    assert.ok((await clipboardText()).includes('This last line must remain in source.'),'Full hidden text is editable');
    await key('End',['Control']);await input({action:'text',text:' END MARKER'});await delay(350);
    await shot('typography-inline-expanded');
    await key('Escape');await delay(450);assert.deepEqual(await read(),clamped,'Cancel restores the exact source');
    await startEdit();await key('End',['Control']);await input({action:'text',text:' END MARKER'});
    await key('Return',['Control']);await delay(500);const committed=await read();
    assert.ok(Object.values(committed).some(v=>v.includes('This last line must remain in source. END MARKER')));
    assert.equal(committed[cssKey],clamped[cssKey],'Editing text cannot rewrite the clamp source');
    await shot('typography-inline-after');
    const x=Math.round(after.x+4),y=Math.round(after.y+3),w=Math.round(after.width-8),h=Math.round(24);
    const {stdout}=await exec('python3',['-c',`
from PIL import Image,ImageChops
import sys
a,b=sys.argv[1:3];x,y,w,h=map(int,sys.argv[3:7])
rect=(x,y,x+w,y+h)
im1=Image.open(a).convert('RGB').crop(rect);im2=Image.open(b).convert('RGB').crop(rect)
delta=ImageChops.difference(im1,im2)
print(sum(max(p)>12 for p in delta.getdata())/(w*h))
`,join(folder,'typography-inline-before.png'),join(folder,'typography-inline-after.png'),...([x,y,w,h].map(String))]);
    assert.ok(Number(stdout)<0.035,`First visible lines must be restored after inline editing, not the scrolled tail (diff ${stdout})`);
    await key('z',['Control']);await delay(400);assert.deepEqual(await read(),clamped,'One Undo restores the inline text only');
    await shot('typography-after-inline-undo');
    const bounds=[Math.round(after.x-3),Math.round(after.x+after.width+3),Math.round(after.y+after.height+8),Math.round(before.y+before.height+18)];
    const {stdout:stale}=await exec('python3',['-c',`
from PIL import Image
import sys
im=Image.open(sys.argv[1]).convert('RGB')
l,r,t,b=map(int,sys.argv[2:])
def blue(px): return sum(abs(a-c) for a,c in zip(px,(13,153,255)))<=22
runs=[]
for x in list(range(l,l+7))+list(range(r-7,r)):
 run=0;longest=0
 for y in range(t,b):
  run=run+1 if blue(im.getpixel((x,y))) else 0
  longest=max(longest,run)
 runs.append(longest)
print(max(runs,default=0))
`,join(folder,'typography-after-inline-undo.png'),...bounds.map(String)]);
    assert.ok(Number(stale)<8,`Selection outline must follow restored clamped artwork after Undo; stale vertical border ${stale}px`);

 }
 await add('Paragraph spacing');
 state=await read();assert.match(state[cssKey],/margin-bottom:8px/);
 const [peerSpaced]=await pixelBounds([green],localBounds);assert.ok(peerSpaced.y>peerAfter.y,'Paragraph spacing moves following flow content');
 await add('Tabular numbers');
 const all=await read();assert.match(all[cssKey],/font-variant-numeric:tabular-nums/);
 for(const k of Object.keys(root))if(k!==cssKey)assert.equal(all[k],root[k],k+' unchanged');
 await remove('Tabular numbers');const removed=await read();assert.ok(!removed[cssKey].includes(`desegnos-typography:${id}:tabular-numbers`));
 await key('z',['Control']);await delay(400);assert.deepEqual(await read(),all,'Remove is one project Undo without refocus');
 await key('z',['Control','Shift']);await delay(400);assert.deepEqual(await read(),removed,'Redo restores exact removal');
 console.log('Typography modifiers: actual Text menu, four modifiers, clipped canvas height & following paragraph reflow, unchanged source, exact removal Undo/Redo');
}
