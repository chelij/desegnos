// Run via gpui-editor.mjs --request-composer --entry with a loopback provider.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {readdir,readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {phrase,words,clipboardText} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);

export const requestComposerCode = {
  html:'<!doctype html><html><body><main></main></body></html>',
  css:'html,body,main{margin:0;background:#39405a;min-height:900px}',js:'',
};
export const composerProjectName = 'Request composer fixture';
export const otherProjectName = 'Second workspace sample';

export async function verifyRequestComposer({folder,path,project,input,shot,key,window,pixelBounds,provider}) {
  const {x,y,width,height}=window;
  const viewport={left:x,top:y,right:x+width,bottom:y+height};
  const scan=async(name,bounds=viewport)=>{
    await shot(name);
    return words(join(folder,name+'.png'),bounds);
  };
  const tap=row=>input({action:'click',point:{
    x:Math.round(row.left+row.width/2), y:Math.round(row.top+row.height/2),
  }});
  const wait=async(check,message)=>{
    for(let i=0;i<28;i++){const result=await check();if(result)return result;await sleep(125);}
    assert.fail(message);
  };
  const p=await wait(async()=>{
    const [artboard]=await pixelBounds([[57,64,90]]);
    return artboard?.width>100 && artboard;
  },'Desktop fixture must paint and place the three test outlines');
  const draw=async(left,top)=>{
    const from={x:p.x+left,y:p.y+top};
    await key('v'); await key('f'); await sleep(120);
    await input({action:'drag',from,to:{x:from.x+64,y:from.y+40}});
    await sleep(325);
  };
  const record=async prompt=>{
    const directory=join(process.env.DESEGNOS_DATA_DIR,'generation',project.id,'inline-requests');
    for(const name of (await readdir(directory)).filter(name=>name.endsWith('.json'))) {
      const entry=JSON.parse(await readFile(join(directory,name),'utf8'));
      if(entry.history?.at(-2)?.text===prompt || entry.history?.at(-1)?.text===prompt) return entry;
    }
    return null;
  };

  const first='First outline violet lighthouse';
  const second='Second outline amber sailboat';
  await draw(21,24);
  await input({action:'text',text:first});
  await key('Return');
  const firstCall=await wait(()=>provider.requests[0],'The first Request must reach the loopback provider');
  assert.match(firstCall,/First outline violet lighthouse/);
  const firstSaved=await wait(async()=>{
    const entry=await record(first);
    return entry?.status==='message' && entry;
  },'First Request must finish');
  await sleep(450);
  assert.ok(firstSaved?.areaRect,'First Request has an area');
  await key('Escape');

  await draw(p.width-128,p.height-90);
  await input({action:'text',text:second});
  await key('Return');
  const secondCall=await wait(()=>provider.requests[1],'The second Request must reach the loopback provider');
  assert.match(secondCall,/Second outline amber sailboat/);
  assert.doesNotMatch(secondCall,/First outline violet lighthouse/,'A fresh outline must not inherit another request');
  const secondSaved=await wait(async()=>{
    const entry=await record(second);
    return entry?.status==='message' && entry;
  },'Second Request must finish');
  await sleep(450);
  assert.ok(secondSaved?.areaRect,'Second Request has an area');
  assert.equal(firstSaved.pageId,secondSaved.pageId);
  assert.equal(firstSaved.sizeId,secondSaved.sizeId);
  assert.notDeepEqual(firstSaved.areaRect,secondSaved.areaRect);
  const result = await wait(async()=>phrase(await scan('composer-current-result'),'No changes made'),
    'The current Request result must remain visible');
  const resultControls = await scan('composer-result-controls',{
    left:Math.max(x,result.left-10), top:result.top,
    right:Math.min(viewport.right,result.left+390), bottom:Math.min(viewport.bottom,result.top+132),
  });
  assert.ok(resultControls.some(row=>row.text==='Done'),'The current result can still be dismissed');
  assert.ok(!resultControls.some(row=>row.text==='History'),'Conversation history belongs outside the Request card');
  await key('Escape');

  const draft='WALNUT NOTE';
  await draw(56,100);
  await input({action:'text',text:draft});
  await sleep(300);
  const textBounds={left:p.x+110,top:p.y-29,right:p.x+236,bottom:p.y+7};
  const savedText=async name=>{
    await shot(name);
    return (await words(join(folder,name+'.png'),textBounds,true)).some(row=>row.text.includes('WALNUT'));
  };
  assert.ok(await savedText('composer-unsent-before-switch'),'An unsent area Request exists before switching');
  // Snapping can give two equal screen gestures different world extents
  // because their start/end positions differ relative to the grid. Measure
  // this actual drawn outline, rather than comparing it to a different one.
  const drawnBounds=async()=>{
    const crop=[p.x+38,p.y+80,p.x+134,p.y+166].map(Math.round);
    const {stdout}=await exec('python3',['-c',`
from PIL import Image
import sys,json
im=Image.open(sys.argv[1]).convert('RGB'); l,t,r,b=map(int,sys.argv[2:])
points=[(x,y) for y in range(t,b) for x in range(l,r) if (lambda c:c[0]<90 and c[1]>95 and c[2]>190)(im.getpixel((x,y)))]
if not points: raise RuntimeError('No drawn request outline')
xs,ys=zip(*points); print(json.dumps(dict(x=min(xs),y=min(ys),width=max(xs)-min(xs)+1,height=max(ys)-min(ys)+1)))
`,join(folder,'composer-unsent-before-switch.png'),...crop.map(String)]);
    return JSON.parse(stdout);
  };
  const actualOutline=await drawnBounds();
  const zoom=p.width/project.pages[0].sizes[0].width;

  const menu=(await scan('composer-menu',{...viewport,bottom:y+42})).find(row=>row.text==='Menu');
  assert.ok(menu,'Toolbar exposes Menu');
  await tap(menu); await sleep(250);
  const home=(await scan('composer-menu-home')).find(row=>row.text==='Home');
  assert.ok(home,'Menu exposes Home without clearing the Request');
  await tap(home); await sleep(550);
  const recent=phrase(await scan('composer-recent'),otherProjectName);
  assert.ok(recent,'The other project is available through Recent Projects');
  await tap(recent);
  await wait(async()=>(await input({action:'inspect'})).window.title.includes(otherProjectName),'The other project must open');
  const back=await wait(async()=>{
    // A 1380px-wide header contains several independent OCR lines. Read the
    // tab strip only so the tab text is not joined to the other chrome.
    const box={left:x+120,top:y+4,right:x+510,bottom:y+38};
    await shot('composer-project-tabs');
    return phrase(await words(join(folder,'composer-project-tabs.png'),box,true),composerProjectName);
  },'The original project stays available in its tab');
  assert.ok(back,'The original project stays available in its tab');
  await tap(back);
  await wait(async()=>(await input({action:'inspect'})).window.title.includes(composerProjectName),'The original project must reopen');
  await sleep(450);
  assert.ok(await savedText('composer-unsent-after-switch'),'Text and its on-canvas composer must survive a project switch');

  const currentBranch=async()=> (await exec('python3',['-c',`
from pathlib import Path
import sqlite3,sys
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    print(db.execute('select branch from head').fetchone()[0])
`,path])).stdout.trim();
  const clickHistory=async()=>{
    const rows=await scan('composer-history-toggle');
    if(phrase(rows,'Version history') && rows.some(row=>row.text==='Alternative')){
      await key('Escape');await sleep(350);return;
    }
    const menu=await wait(async()=>(await scan('composer-history-menu',{...viewport,bottom:y+42})).find(row=>row.text==='Menu'),'Version history is accessible through Menu');
    await tap(menu);await sleep(220);
    const action=await wait(async()=>phrase(await scan('composer-history-action'),'Version history'),'Menu exposes Version history');
    await tap(action);await sleep(450);
  };
  const selectAlternative=async(from,to)=>{
    let rows=await scan('composer-history-'+from);
    if(!rows.some(row=>row.text==='Alternative')) {
      await clickHistory();
      rows=await scan('composer-history-'+from);
    }
    const label=rows.find(row=>row.text==='Alternative');
    assert.ok(label && rows.some(row=>row.text===from),'History shows the current '+from+' alternative');
    // Click the actual dropdown beneath its Alternative label, not the
    // similarly named branch summary further down in the history panel.
    await input({action:'click',point:{x:Math.round(label.left+label.width/2),y:Math.round(label.top+label.height+24)}});
    await sleep(280);
    const target=await wait(async()=>(await scan('composer-choose-'+to)).filter(row=>row.text.toLowerCase()===to.toLowerCase()&&row.top>label.top)
      .sort((a,b)=>a.top-b.top)[0],'History shows the '+to+' option');
    await tap(target);
    await wait(async()=>(await currentBranch())===to,'The requested alternative opens');
    await sleep(400);
  };

  assert.equal(await currentBranch(),'Main');
  await selectAlternative('Main','Staging');
  await clickHistory();
  assert.ok(!(await savedText('composer-no-cross-alternative')),'Main’s unsent draft must not appear on Staging');
  assert.equal(provider.requests.length,2,'Switching alternatives cannot send a draft');
  await selectAlternative('Staging','Main');
  await clickHistory();
  assert.ok(await savedText('composer-return-to-original-alternative'),'Main restores its own unsent draft');

  await input({action:'click',point:{x:Math.round((textBounds.left+textBounds.right)/2),
    y:Math.round((textBounds.top+textBounds.bottom)/2)}});
  await key('Return');
  const thirdCall=await wait(()=>provider.requests[2],'The restored Request must be sent');
  assert.match(thirdCall,/WALNUT NOTE/);
  assert.doesNotMatch(thirdCall,/amber sailboat|violet lighthouse/);
  const restored=await wait(()=>record(draft),'The restored Request must use its original project');
  assert.equal(restored.projectId,project.id);
  assert.equal(restored.pageId,firstSaved.pageId);
  assert.equal(restored.sizeId,firstSaved.sizeId);
  assert.ok(restored.areaRect?.x>firstSaved.areaRect.x && restored.areaRect?.y>firstSaved.areaRect.y);
  assert.ok(restored.areaRect?.x<secondSaved.areaRect.x && restored.areaRect?.y<secondSaved.areaRect.y);
  assert.ok(Math.abs(restored.areaRect.width*zoom-actualOutline.width)<=4
      && Math.abs(restored.areaRect.height*zoom-actualOutline.height)<=4
      && Math.abs(p.x+restored.areaRect.x*zoom-actualOutline.x)<=4
      && Math.abs(p.y+restored.areaRect.y*zoom-actualOutline.y)<=4,
    'The submitted rectangle must retain the actual drawn outline with grid snapping: '+JSON.stringify({actualOutline,areaRect:restored.areaRect,zoom}));
  await wait(async()=>{
    const entry=await record(draft);
    return entry?.status==='message' && entry;
  },'The restored Request must finish');
  const currentPrompt=await wait(async()=>phrase(await scan('live-chat-current-turn'),'WALNUT NOTE'),
    'The active chat must show the current prompt');
  // Activate the dimmed result card by its header before reading controls.
  await input({action:'click',point:{x:Math.round(currentPrompt.left+200),y:Math.round(currentPrompt.top-45)}});
  await sleep(350);
  const replyField = await wait(async()=>{
    const rows=await scan('live-chat-active-controls',{
      left:currentPrompt.left-10,top:currentPrompt.top,
      right:Math.min(viewport.right,currentPrompt.left+390),bottom:Math.min(viewport.bottom,currentPrompt.top+240),
    });
    return rows.find(row=>/^Reply[.…]*$/i.test(row.text));
  },'The current reply field must be visible in the active card');
  await tap(replyField);
  const reply='Make that label larger';
  await input({action:'text',text:reply});
  await key('Return');
  const replyWire=await wait(()=>provider.requests[3],'The live reply must reach the provider');
  assert.match(replyWire,/WALNUT NOTE/,'Live follow-ups retain their current visible conversation');
  assert.match(replyWire,/Make that label larger/);
  assert.doesNotMatch(replyWire,/amber sailboat|violet lighthouse/,'An active conversation must never replay archived requests');
  const continued=await wait(async()=>{
    const entry=await record(reply);
    return entry?.status==='message' && entry;
  },'The continued Request must finish');
  assert.deepEqual(continued.areaRect,restored.areaRect);
  assert.deepEqual(continued.history.filter(turn=>turn.role==='user').map(turn=>turn.text),[draft,reply]);
  console.log('PASS: the live box shows its active conversation; archived requests and alternative drafts stay separate.');
}

// Selected-layer entry points have a different owner than area requests.
// Same authored hook UUID on independent layouts is legal; neither the field,
// overlay, persisted draft nor provider's exact selected ID may cross layouts.
const sharedRequestLayer='19410000-1111-4111-8111-111111111111';
const unpaintedRequestLayer='19410000-1111-4111-8111-111111111112';
const largeRequestLayer='19410000-1111-4111-8111-111111111113';
export const selectedRequestDesktop={
  html:`<!doctype html><html><body><main><div data-d="${largeRequestLayer}" data-d-name="LargeRequestLayer" data-d-kind="box"></div><div data-d="${sharedRequestLayer}" data-d-name="WalnutLayer" data-d-kind="box"></div><div data-d="${unpaintedRequestLayer}" data-d-name="HiddenLayer" data-d-kind="box"></div></main></body></html>`,
  css:'html,body,main{margin:0;background:#39405a;min-height:900px}'
    +`[data-d="${largeRequestLayer}"]{position:absolute;left:40px;top:50px;width:1000px;height:600px;background:#c61c7b}`
    +`[data-d="${sharedRequestLayer}"]{position:absolute;left:1050px;top:700px;width:220px;height:150px;background:#e42c40}`
    +`[data-d="${unpaintedRequestLayer}"]{position:absolute;left:100px;top:100px;width:200px;height:120px;background:red;display:none}`,
  js:'',
};
export const selectedRequestPhone={
  html:`<!doctype html><html><body><main><div data-d="${sharedRequestLayer}" data-d-name="PineappleLayer" data-d-kind="box"></div></main></body></html>`,
  css:'html,body,main{margin:0;min-height:844px}'
    +`[data-d="${sharedRequestLayer}"]{position:absolute;left:40px;top:500px;width:280px;height:220px;background:#33aa11}`,
  js:'',
};
export async function verifySelectedRequestDrafts({folder,project,input,shot,key,window,pixelBounds,provider}) {
  const scan=async(name,bounds)=>{await shot(name);return words(join(folder,name+'.png'),bounds);};
  const wait=async(fn,why)=>{for(let i=0;i<75;i++){const result=await fn();if(result)return result;await sleep(175);}assert.fail(why);};
  const tap=row=>input({action:'click',point:{x:Math.round(row.left+row.width/2),y:Math.round(row.top+row.height/2)}});
  const viewport={left:window.x+60,top:window.y+60,right:window.x+window.width-270,bottom:window.y+window.height-25};
  const sidebar={left:window.x+window.width-265,top:window.y+45,right:window.x+window.width-5,bottom:window.y+window.height-28};
  const findRow=label=>wait(async()=>phrase(await scan('request-layers',sidebar),label),'Missing layer '+label);
  // Detect the active Request card's blue perimeter on the actual private
  // display, independent of its implementation's reported coordinates.
  // Both normal and multiple-draft card widths are possible; selection
  // outlines have a different size. Measure the target before opening it.
  const cardRect=async name=>{
    await shot(name);
    const {stdout}=await exec('python3',['-c',`
import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB')
l,t,r,b=map(int,sys.argv[2:6]); scale=float(sys.argv[6])
a=im.crop((l,t,r,b)); w,h=a.size
data=list(a.getdata()); runs=[]
for y in range(h):
 start=None
 for x in range(w+1):
  blue=False
  if x<w:
   p=data[y*w+x]; blue=p[0]<90 and p[1]>95 and p[2]>210
  if blue and start is None:start=x
  if not blue and start is not None:
   if any(abs((x-start)-n*scale)<=8*scale for n in (292,380)):
    runs.append((y,start,x))
   start=None
cards=[]
for y,x1,x2 in runs:
 for y2,a1,a2 in runs:
  if abs((y2-y)-155*scale)<=3*scale and abs(x1-a1)<=3*scale and abs(x2-a2)<=3*scale:
   cards.append(dict(x=l+x1-2*scale,y=t+y,width=x2-x1+4*scale,height=y2-y+1))
print(json.dumps(cards))
`,join(folder,name+'.png'),viewport.left,viewport.top,viewport.right,viewport.bottom,String(Number(process.env.GPUI_X11_SCALE_FACTOR)||1)]);
    return JSON.parse(stdout).at(-1);
  };
  const large=await wait(async()=>(await pixelBounds([[198,28,123]],{tolerance:3}))[0],'Large target live paint');
  await key('v');
  await input({action:'click',point:{x:Math.round(large.x+large.width/2),y:Math.round(large.y+large.height/2)}});
  await key('k',['Control']);await sleep(400);
  const largeCard=await wait(()=>cardRect('request-large-contained'),'Large active Request composer');
  // At the harness fit zoom this selected box has room for the whole
  // card; at a larger DPI where it doesn't, still prove anchor overlap.
  if(large.width>=largeCard.width&&large.height>=largeCard.height){
    assert.ok(largeCard.x>=large.x-3&&largeCard.y>=large.y-3&&largeCard.x+largeCard.width<=large.x+large.width+3&&largeCard.y+largeCard.height<=large.y+large.height+3,'Composer fits inside current selected artwork');
  }else{
    assert.ok(largeCard.x<large.x+large.width&&largeCard.x+largeCard.width>large.x&&largeCard.y<large.y+large.height&&largeCard.y+largeCard.height>large.y,'Composer overlaps its smaller target');
  }
  // Camera-only gestures must not move keyboard focus to the canvas
  // while the composer is open; otherwise typing could trigger editor tools.
  await input({action:'text',text:'ANCHOR FOCUS'});
  const panStart={x:window.x+Math.round(window.width*0.55),y:window.y+window.height-100};
  const panEnd={x:panStart.x+36,y:panStart.y-17};
  await input({action:'drag',button:2,from:panStart,to:panEnd});await sleep(350);
  await input({action:'text',text:' AFTER PAN'});await sleep(300);
  await key('a',['Control']);await key('c',['Control']);await sleep(160);
  assert.equal(await clipboardText(),'ANCHOR FOCUS AFTER PAN','Panning with an active Request retains text focus');
  await key('BackSpace');await sleep(200);
  await input({action:'drag',button:2,from:panEnd,to:panStart});await sleep(350);
  await key('Escape');
  // The selected large layer's floating action bar can cover the small
  // rectangle. Deselect on clear canvas before clicking the small target.
  await input({action:'click',point:{x:Math.round(window.x+window.width*0.55),y:window.y+window.height-72}});
  await sleep(400);
  const box=await wait(async()=>(await pixelBounds([[228,44,64]],{tolerance:3}))[0],'Desktop paint');
  await key('v');
  await input({action:'click',point:{x:Math.round(box.x+box.width/2),y:Math.round(box.y+box.height/2)}});
  await wait(async()=>phrase(await scan('walnut-selected',{...sidebar,bottom:window.y+160}),'WalnutLayer'),'Walnut layer selected');
  const button=await wait(async()=>phrase(await scan('selected-request-toolbar',viewport),'Request'),'Selected layer Request button');
  await tap(button);
  await sleep(400);
  const smallCard=await wait(()=>cardRect('request-small-anchored'),'Small active Request composer');
  assert.ok(smallCard.x<box.x+box.width&&smallCard.x+smallCard.width>box.x&&smallCard.y<box.y+box.height&&smallCard.y+smallCard.height>box.y,'Small selected layer anchors the Request while its controls stay visible');
  await input({action:'text',text:'DESKTOP DRAFT WALNUT'});
  const copied=async()=>{await key('a',['Control']);await key('c',['Control']);await sleep(125);const value=await clipboardText();await key('Right');return value;};
  assert.equal(await copied(),'DESKTOP DRAFT WALNUT','Floating Request button opens a focused layer input');
  await tap(await findRow('PineappleLayer'));
  await key('k',['Control']);await sleep(400);
  await input({action:'text',text:'PHONE DRAFT PINEAPPLE'});
  assert.equal(await copied(),'PHONE DRAFT PINEAPPLE','Other layout has a separate field');
  await tap(await findRow('WalnutLayer'));
  await key('k',['Control']);await sleep(400);
  assert.equal(await copied(),'DESKTOP DRAFT WALNUT','Returning restores Desktop draft exactly');
  const owner=project.requestOwner, page=project.pages[0];
  const phone=page.sizes.find(size=>size.label==='Phone');
  const file=join(process.env.DESEGNOS_DATA_DIR,`request-drafts-${project.id}-${owner}.json`);
  const stored=await wait(async()=>{try {const record=JSON.parse(await readFile(file,'utf8'));return Object.keys(record).length>=2&&record;}catch{return false;}},'Persist both drafts');
  assert.equal(stored[`${page.sizes[0].id}/${sharedRequestLayer}`].text,'DESKTOP DRAFT WALNUT');
  assert.equal(stored[`${phone.id}/${sharedRequestLayer}`].text,'PHONE DRAFT PINEAPPLE');
  await key('Return');await wait(()=>provider.requests[0],'Desktop request reaches provider');
  assert.match(provider.requests[0],/DESKTOP DRAFT WALNUT/);
  assert.doesNotMatch(provider.requests[0],/PHONE DRAFT PINEAPPLE/);
  const records=join(process.env.DESEGNOS_DATA_DIR,'generation',project.id,'inline-requests');
  await wait(async()=>{
    for(const file of (await readdir(records)).filter(name=>name.endsWith('.json'))) {
      const entry=JSON.parse(await readFile(join(records,file),'utf8'));
      if(entry.history?.some(turn=>turn.text==='DESKTOP DRAFT WALNUT') && entry.status==='message')return true;
    }
    return false;
  },'Desktop Request finishes');
  await key('Escape');
  await tap(await findRow('HiddenLayer'));await sleep(500);await shot('hidden-row-selected');
  await key('k',['Control']);await sleep(700);await shot('hidden-request-open');
  await input({action:'text',text:'Reveal the selected hidden layer'});await sleep(500);await shot('hidden-request-typed');
  assert.equal(await copied(),'Reveal the selected hidden layer','Unpainted selected hook opens a focused Request');
  const elementPill=await wait(async()=>phrase(await scan('hidden-request-scope',viewport),'Element'),'Element scope available for hidden layer');
  await tap(elementPill);await sleep(400);
  // Clicking the scope selector can move focus. Refocus the selected draft,
  // then Return sends that draft, not the separate Send all requests action.
  const promptText=await wait(async()=>phrase(await scan('hidden-request-send',viewport),'Reveal the selected hidden layer'),'Hidden request text visible');
  await tap(promptText);await key('Return');
  const wire=await wait(()=>provider.requests.at(1),'Hidden request reaches provider');
  assert.ok(wire.includes('Element Request'));
  const text=JSON.parse(wire).messages.find(m=>m.role==='user').content.find(part=>part.type==='text'&&part.text.startsWith('Current canvas state:')).text;
  const selectedLine=text.split('\n').find(line=>line.startsWith('Selected edit targets'));
  assert.match(selectedLine,new RegExp(unpaintedRequestLayer));
  assert.doesNotMatch(selectedLine,new RegExp(sharedRequestLayer));
  await wait(async()=>{
    for(const file of (await readdir(records)).filter(name=>name.endsWith('.json'))) {
      const entry=JSON.parse(await readFile(join(records,file),'utf8'));
      if(entry.history?.some(turn=>turn.text==='Reveal the selected hidden layer')&&entry.status==='message')return true;
    }
    return false;
  },'Hidden request finishes');
  await key('Escape');await key('s',['Control']);await sleep(650);
  console.log('Selected Request toolbar, shortcut, duplicate-layout draft text, persistence and hidden selection passed.');
}
