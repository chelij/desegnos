// Run via gpui-editor.mjs --request-composer --entry with a loopback provider.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {readdir,readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {phrase,words} from './gpui-floating-panel.mjs';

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
  const back=phrase(await scan('composer-project-tabs',{...viewport,bottom:y+42}),composerProjectName);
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
  const toolbar=await scan('composer-history-toolbar',{...viewport,bottom:y+43});
  const preview=toolbar.find(row=>row.text==='Preview');
  assert.ok(preview,'The Preview button locates its neighboring History button');
  const historyPoint={x:Math.round(preview.left-46),y:y+22};
  const clickHistory=async()=>{
    await input({action:'move',point:historyPoint});
    await sleep(140);
    await input({action:'click',point:historyPoint});
    await sleep(360);
  };
  const selectAlternative=async(from,to)=>{
    let rows=await scan('composer-history-'+from);
    if(!rows.some(row=>row.text==='Alternative')) {
      await clickHistory();
      rows=await scan('composer-history-'+from);
    }
    const current=rows.find(row=>row.text===from);
    assert.ok(current,'History shows the current '+from+' alternative');
    await tap(current);
    await sleep(240);
    const target=(await scan('composer-choose-'+to)).filter(row=>row.text.toLowerCase()===to.toLowerCase())
      .sort((a,b)=>a.top-b.top)[0];
    assert.ok(target,'History shows the '+to+' option');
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
  assert.ok(Math.abs(restored.areaRect.width-firstSaved.areaRect.width)<=8 && Math.abs(restored.areaRect.height-firstSaved.areaRect.height)<=8,
    'The submitted rectangle must retain the dimensions of the drawn outline with grid snapping');
  await wait(async()=>{
    const entry=await record(draft);
    return entry?.status==='message' && entry;
  },'The restored Request must finish');
  const send = await wait(async()=>{
    const rows=await scan('live-chat-current-turn');
    if (!phrase(rows,'WALNUT NOTE')) return null;
    return rows.find(row=>row.text==='Send');
  },'The active chat must show the current prompt above its reply field');
  await input({action:'click',point:{x:Math.round(send.left-115),y:Math.round(send.top+send.height/2)}});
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
