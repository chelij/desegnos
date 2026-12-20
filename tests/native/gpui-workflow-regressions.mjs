// Real editor gestures and read-only verification of the saved project heads.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {promisify} from 'node:util';
import {words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
export const workflowTarget = {
  id:randomUUID(), name:'Authored button', color:'#25d181',
  rect:{x:220,y:180,width:160,height:100},
};
export const workflowCode = {
  html:`<!doctype html><html><body><main><button data-d="${workflowTarget.id}" id="authored-button"><span>Ship it</span></button></main></body></html>`,
  css:'html,body,main{margin:0;background:#39405a;min-height:900px}'
    +'#authored-button{position:absolute;left:220px;top:180px;width:160px;height:100px;background:#e51ba9;border:0}',
  js:'document.querySelector("#authored-button")?.addEventListener("click",()=>document.title="clicked")',
};

async function savedHeads(path) {
  const {stdout} = await exec('python3',['-c',`
from pathlib import Path
import json,sqlite3,sys
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    branch=db.execute("select branch from head").fetchone()[0]
    rows=db.execute("select branches.name,versions.manifest from branches join versions on versions.id=branches.head")
    result={}
    for name,manifest in rows:
        hashes=json.loads(manifest)
        result[name]={key:db.execute("select bytes from blobs where hash=?",(value,)).fetchone()[0].decode()
            for key,value in hashes.items() if key.startswith(("code/","boundary/"))}
    print(json.dumps(dict(branch=branch,heads=result)))
`,path]);
  return JSON.parse(stdout);
}

export async function verifyWorkflows({folder, path, project, input, shot, key, window, pixelBounds}) {
  const {x,y,width,height}=window;
  const viewport={left:x,top:y,right:x+width,bottom:y+height};
  const desktop=project.pages[0].sizes.find(size=>size.label==='Desktop');
  const phone=project.pages[0].sizes.find(size=>size.label==='Phone');
  const htmlKey=`code/${desktop.id}/index.html`, jsKey=`code/${desktop.id}/script.js`;
  const phoneJs=`code/${phone.id}/script.js`;
  const saved=()=>savedHeads(path);
  const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
  const tap=row=>click(row.left+row.width/2,row.top+row.height/2);
  const scan=async(name,bounds=viewport)=>{
    await shot(name);
    return words(join(folder,name+'.png'),bounds);
  };
  const wait=async (predicate,message)=>{
    for(let i=0;i<40;i++){ const value=await predicate(); if(value)return value; await sleep(100); }
    assert.fail(message);
  };
  const color=[229,27,169];
  const artwork=async()=> (await pixelBounds([color]))[0];
  const p=await wait(artwork,'The live canvas should paint the authored button');
  await click(p.x+p.width/2,p.y+p.height/2);
  await sleep(400);
  await key('x',['Control']);
  await wait(async()=>!(await artwork()),'Cut should remove the original visible markup');
  await key('v',['Control']);
  await wait(artwork,'Paste must bring back the authored button, not just its Layers row');
  await key('s',['Control']);
  const pasted=await wait(async()=>{
    const main=(await saved()).heads.Main;
    return main[htmlKey]?.includes('Ship it') && main;
  },'Save must keep the pasted button and its authored child');
  const boundary=Object.entries(pasted).find(([key])=>key.startsWith('boundary/'))?.[1];
  assert.ok(boundary,'Saved project has boundary data');
  const stored=JSON.parse(boundary).sizes.find(size=>size.id===desktop.id);
  const originalMarkup=pasted[htmlKey];
  assert.match(originalMarkup,/<button\b[^>]*\bid=["']authored-button["'][^>]*>/i);
  const idHooks=[...originalMarkup.matchAll(/data-(?:d|desegnos-id)=["']([\da-f-]{36})["']/gi)];
  assert.ok(idHooks.some(([,id])=>JSON.stringify(stored).includes(id)),
    'The pasted markup hook must correspond to an existing model layer');
  assert.match(pasted[jsKey],/querySelector\("#authored-button"\).*addEventListener/);
  await shot('authored-button-cut-pasted-saved');

  const bottom={left:x,top:y+height-25,right:x+width,bottom:y+height};
  const status=await scan('workflow-code-button',bottom);
  const code=status.find(row=>row.text==='Code');
  assert.ok(code,'Status bar exposes Code');
  await tap(code);
  await sleep(300);
  const edge=x+width-264-480;
  const writeJs=async marker=>{
    await click(edge+111,y+64);
    await sleep(160);
    await click(edge+165,y+109);
    await key('a',['Control']);
    await input({action:'text',text:marker});
    await sleep(230);
  };

  const mainDraft='// MAIN ONLY DRAFT';
  await writeJs(mainDraft);
  const bar=await scan('workflow-history-button',{...viewport,bottom:y+40});
  const preview=bar.find(row=>row.text==='Preview');
  assert.ok(preview,'Toolbar locates History, immediately before Preview');
  const historyPoint={x:x+width-260,y:y+22};
  const toggleHistory=async()=>{
    await input({action:'move',point:historyPoint});
    await sleep(100);
    await click(historyPoint.x,historyPoint.y);
  };
  const openHistory=async()=>{
    for (let attempts=0;attempts<3;attempts++) {
      let rows=await scan('workflow-history-state');
      if (rows.some(row=>row.text==='Alternative')) return;
      await toggleHistory();
      await sleep(450);
      rows=await scan('workflow-history-state');
      if (rows.some(row=>row.text==='Alternative')) return;
    }
    assert.fail('The History toolbar button must open the alternative picker');
  };
  const selectStaging=async()=>{
    const history=await scan('workflow-history');
    const current=history.find(row=>row.text==='Main');
    assert.ok(current,'History shows Main as current');
    await tap(current);
    await sleep(230);
    const options=await scan('workflow-alternative-options');
    const staging=options.filter(row=>row.text.toLowerCase()==='staging').sort((a,b)=>a.top-b.top)[0];
    assert.ok(staging,'History exposes Staging in the dropdown');
    await tap(staging);
    await sleep(400);
  };

  await openHistory();
  await selectStaging();
  const dialog=await scan('workflow-draft-protected');
  const cancel=dialog.find(row=>row.text==='Cancel');
  assert.ok(cancel,'Switching alternatives must offer a safe way to keep the draft');
  assert.equal((await saved()).branch,'Main','Opening the guard cannot switch alternatives');
  await tap(cancel);
  await sleep(250);
  assert.equal((await saved()).branch,'Main','Cancel must stay on Main');
  // Clicking the Code buffer also takes focus back from the dropdown/modal.
  // Close the floating History window if it is still over the code.
  const afterCancel=await scan('workflow-after-cancel');
  const heading=afterCancel.find(row=>row.text==='History');
  if(heading) await click(heading.left+370,heading.top+heading.height/2);
  await sleep(220);
  await click(edge+155,y+109);
  await key('s',['Control']);
  await wait(async()=>{
    const {heads}=await saved();
    return heads.Main[jsKey]===mainDraft && heads.Staging[jsKey]===workflowCode.js;
  },'Ctrl+S must write only the alternative that owns the draft');
  await openHistory();
  await selectStaging();
  await wait(async()=> (await saved()).branch==='Staging','A saved draft no longer blocks switching');
  const panel=await scan('workflow-staging-selected');
  if(panel.find(row=>row.text==='History')) await toggleHistory();
  await sleep(230);

  const sidebar={left:x+width-260,top:y+Math.round(height*.64),right:x+width-3,bottom:y+height-30};
  const choose=async label=>{
    const row=(await scan('workflow-select-'+label,sidebar)).find(row=>row.text===label);
    assert.ok(row,'Layers shows '+label);
    await tap(row);
    await sleep(320);
    return row;
  };
  await choose('Phone');
  const keptDraft='// KEEP PHONE DRAFT';
  await writeJs(keptDraft);
  const desktopRow=await choose('Desktop');
  await writeJs('// DRAFT ON DELETED DESKTOP');
  const beforeDelete=(await saved()).heads.Staging;
  const pagePart=Object.keys(beforeDelete).find(key=>key.startsWith('boundary/') && key.endsWith(project.pages[0].id));
  assert.ok(pagePart,'Find the original saved boundary');
  const siblings=JSON.parse(beforeDelete[pagePart]).sizes.filter(size=>size.id!==desktop.id);
  assert.equal(siblings.length,2,'The Desktop fixture must have both Tablet and Phone siblings');

  // Select the artboard row, not the focused Code field. This deliberately
  // uses the keyboard route, which used to delete the complete page.
  await tap(desktopRow);
  await sleep(240);
  await key('Delete');
  await sleep(650);
  await click(x+515,y+100);
  await key('s',['Control']);
  await wait(async()=>{
    const view=await saved();
    const stage=view.heads.Staging;
    return view.branch==='Staging' && !stage[htmlKey] && stage[phoneJs]===keptDraft
      && view.heads.Main[jsKey]===mainDraft;
  },'Deleting a layout must not block saving a surviving Phone draft, or change Main');
  const {heads}=await saved();
  assert.deepEqual(JSON.parse(heads.Staging[pagePart]).sizes,siblings,
    'Desktop Delete must keep the saved Tablet and Phone layout records unchanged');
  for (const size of siblings) {
    for (const part of Object.keys(beforeDelete).filter(key=>key.startsWith(`code/${size.id}/`) && key!==phoneJs)) {
      assert.equal(heads.Staging[part],beforeDelete[part],'Deleting Desktop cannot alter sibling layout code');
    }
  }
  await shot('workflow-saved-with-removed-layout');
  console.log('PASS: authored Cut/Paste survives save, drafts cannot cross alternatives, and keyboard Delete preserves both sibling layouts.');
}
