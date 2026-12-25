// Real editor gestures and read-only verification of the saved project heads.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {promisify} from 'node:util';
import {phrase,words} from './gpui-floating-panel.mjs';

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
  const cssKey=`code/${desktop.id}/styles.css`;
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
    await shot('workflow-failure');
    assert.fail(message);
  };
  const color=[229,27,169];
  let paintRegion;
  const artwork=async()=> (await pixelBounds([color],paintRegion??{}))[0];
  const p=await wait(artwork,'The live canvas should paint the authored button');
  // Exclude the selection toolbar's same-colour fill swatch. Both initial
  // artwork and the intended down/right Cut→Paste stay below this line.
  paintRegion={left:p.x-15,top:p.y-10,right:p.x+p.width+180,bottom:p.y+p.height+75};
  if (process.env.GPUI_TEST_BOUNDARY_DELETE_ONLY==='1') {
    const sidebar={left:x+width-260,top:y+Math.round(height*.64),right:x+width-3,bottom:y+height-30};
    const desktopRow=await wait(async()=>(await scan('explicit-desktop-layout',sidebar))
      .find(row=>row.text==='Desktop'), 'Desktop must appear in Layers');
    const {branch,heads}=await saved();
    const initial=heads[branch];
    const part=Object.keys(initial).find(key=>key.startsWith('boundary/')&&key.endsWith(project.pages[0].id));
    const ids=JSON.parse(initial[part]).sizes.map(layout=>layout.id);
    await tap(desktopRow);
    await sleep(250);
    await key('Delete');
    await sleep(450);
    await key('s',['Control']);
    await wait(async()=>{
      const latest=(await saved()).heads[branch];
      const sizes=JSON.parse(latest[part]).sizes;
      return sizes.length===ids.length-1 && !sizes.some(layout=>layout.id===desktop.id);
    },'Delete after explicit Layers selection must remove only Desktop');
    await key('z',['Control']);
    await wait(artwork,'One Undo must restore the Desktop artwork');
    await key('Delete');
    await sleep(450);
    await key('s',['Control']);
    await wait(async()=>{
      const latest=(await saved()).heads[branch];
      return JSON.parse(latest[part]).sizes.some(layout=>layout.id===desktop.id);
    },'A layout merely revealed by Undo must not be deleted again');
    console.log('PASS: only an explicitly selected Desktop layout was deleted; one Undo restored it and disarmed Delete.');
    return;
  }
  const startingCss=(await saved()).heads.Main[cssKey];
  await click(p.x+p.width/2,p.y+p.height/2);
  await sleep(400);
  await key('x',['Control']);
  await sleep(300);
  assert.ok(await artwork(),'Deferred Cut (DES-152) must keep the original visible markup until Paste');
  await input({action:'move',point:{x:Math.round(p.x+p.width/2+72),y:Math.round(p.y+p.height/2+24)}});
  await sleep(100);
  await key('v',['Control']);
  const moved=await wait(async()=>{
    const cur=await artwork();
    return cur && Math.abs(cur.x-p.x)>=36 ? cur : null;
  },'Paste after deferred Cut must move the authored button to the cursor');
  await key('z',['Control']);
  await wait(async()=>{
    const cur=await artwork();
    return cur && Math.abs(cur.x-p.x)<=14 ? cur : null;
  },'A single Undo after Cut+Paste must restore the authored button to its original position');
  await key('y',['Control']);
  await wait(async()=>{
    const cur=await artwork();
    return cur && Math.abs(cur.x-moved.x)<=14 ? cur : null;
  },'Redo must restore the completed Cut+Paste move');
  await key('s',['Control']);
  const pasted=await wait(async()=>{
    const main=(await saved()).heads.Main;
    // The historical head already contains this text. Wait for the
    // completed movement's stylesheet before inspecting persisted data.
    return main[htmlKey]?.includes('Ship it') && main[cssKey] !== startingCss && main;
  },'Save must persist the moved button and keep its authored child');
  const boundary=Object.entries(pasted).find(([key])=>key.startsWith('boundary/'))?.[1];
  assert.ok(boundary,'Saved project has boundary data');
  const stored=JSON.parse(boundary).sizes.find(size=>size.id===desktop.id);
  const originalMarkup=pasted[htmlKey];
  assert.match(originalMarkup,/<button\b[^>]*\bid=["']authored-button["'][^>]*>/i);
  const idHooks=[...originalMarkup.matchAll(/data-(?:d|desegnos-id)=["']([\da-f-]{36})["']/gi)];
  if (process.env.DESEGNOS_QA_DOCUMENT_CUTOVER==='1' || !stored.elements?.length) {
    assert.equal(stored.elements?.length??0,0,'Saved migrated layout must not recreate native artwork');
    assert.ok(idHooks.some(([,id])=>id===workflowTarget.id),'The original document layer hook must survive Cut/Paste');
  } else {
    assert.ok(idHooks.some(([,id])=>JSON.stringify(stored).includes(id)),
      'The pasted markup hook must correspond to an existing model layer');
  }
  assert.match(pasted[jsKey],/querySelector\("#authored-button"\).*addEventListener/);
  await shot('authored-button-cut-pasted-saved');

  const bottom={left:x,top:y+height-25,right:x+width,bottom:y+height};
  const status=await scan('workflow-code-button',bottom);
  const code=status.find(row=>row.text==='Code');
  assert.ok(code,'Status bar exposes Code');
  await click(code.left+code.width/2,y+height-12);
  const edge=x+width-264-480;
  const codeHeader={left:edge-12,top:y+44,right:x+width-266,bottom:y+95};
  const codeEditor={left:edge+10,top:y+86,right:x+width-268,bottom:y+height-26};
  const writeJs=async marker=>{
    const tab=await wait(async()=>(await scan('workflow-code-tabs',codeHeader))
      .find(row=>/^JS$/i.test(row.text)), 'The Code pane must expose a visible JS tab before typing');
    await tap(tab);
    await sleep(160);
    await click(edge+165,y+109);
    await key('a',['Control']);
    await input({action:'text',text:marker});
    const words=marker.replace(/^\/\/\s*/, '').split(/\s+/);
    await wait(async()=>{
      const content=(await scan('workflow-written-draft',codeEditor)).map(row=>row.text.toUpperCase()).join(' ');
      return words.every(word=>content.includes(word));
    },'The JS draft must be visible in Code before switching alternatives');
  };

  const mainDraft='// MAIN ONLY DRAFT';
  await writeJs(mainDraft);
  const bar=await scan('workflow-history-button',{...viewport,bottom:y+40});
  const menu=bar.find(row=>row.text==='Menu');
  assert.ok(menu,'Toolbar exposes the Menu');
  const toggleHistory=async()=>{
    await tap(menu);
    const history=await wait(async()=>phrase(await scan('workflow-history-menu'),'Version history'),
      'Menu must expose Version history');
    await tap(history);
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
  const closeHistory=async()=>{
    const rows=await scan('workflow-close-history');
    const title=phrase(rows,'Version history');
    if (!title && !rows.some(row=>row.text==='Alternative')) return;
    if (title) await tap(title);
    await key('Escape');
    await wait(async()=>!(await scan('workflow-history-closed')).some(row=>row.text==='Alternative'),
      'Close floating History before typing into Code');
  };

  await openHistory();
  await selectStaging();
  const cancel=await wait(async()=>(await scan('workflow-draft-protected'))
    .find(row=>row.text==='Cancel'), 'Switching alternatives must offer a safe way to keep the draft');
  assert.equal((await saved()).branch,'Main','Opening the guard cannot switch alternatives');
  await tap(cancel);
  await sleep(250);
  assert.equal((await saved()).branch,'Main','Cancel must stay on Main');
  await closeHistory();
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
  await closeHistory();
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
  await wait(async()=>/KEEP\s+PHONE\s+DRAFT/i.test((await scan('workflow-phone-draft-entered')).map(row=>row.text).join(' ')),
    'The Phone draft must be visible in Code before switching to Desktop');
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
