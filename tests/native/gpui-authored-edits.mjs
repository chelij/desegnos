import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {mkdir} from 'node:fs/promises';
import {createInterface} from 'node:readline';
import {join} from 'node:path';
import {setTimeout as sleep} from 'node:timers/promises';
import {exit as childExit} from '../../scripts/native-guard.mjs';
import {verifyAuthoredEditExport} from './responsive-browser.mjs';
import {workflowTarget} from './gpui-workflow-regressions.mjs';

export async function verifyAuthoredCanvas({
  input,shot,key,pixelBounds,withPendingEdit,waitForCanvasPixel,sourceInsertion=false,
}) {
  const paint=async()=> (await pixelBounds([[229,27,169]]))[0];
  const wait=async(check,label)=>{
    for(let n=0;n<25;n++){const result=await check();if(result)return result;await sleep(135);}
    assert.fail(label);
  };
  const before=await wait(paint,'The original authored button must appear on the live canvas');
  const at={x:before.x+Math.floor(before.width/2),y:before.y+Math.floor(before.height/2)};
  if (sourceInsertion) {
    for (const offset of [0,4]) {
      await key('r');
      await input({action:'drag',from:{x:at.x-17+offset,y:at.y-12+offset},
        to:{x:at.x+19+offset,y:at.y+13+offset}});
      await sleep(420);
    }
    await waitForCanvasPixel(at,[217,217,217],
      'New source rectangles must paint above the old pink button',3500,4);
    await key('s',['Control']);
    await wait(async()=>(await input({action:'inspect'})).window.title==='Workflow fixture — Desegnos',
      'The appended source rectangles must save');
    await shot('source-rectangles-above-authored-layer');
    return;
  }
  const delta={x:85,y:40}, afterPoint={x:at.x+delta.x,y:at.y+delta.y};
  await input({action:'click',point:at});
  await sleep(310);
  await input({action:'drag',from:at,to:afterPoint});
  await sleep(600);
  // Inspect actual artwork without the selected layer's handles or toolbar.
  await input({action:'click',point:{x:at.x+230,y:at.y+150}});
  const moved=await wait(async()=>{
    const paintBounds=await paint();
    return paintBounds && Math.abs(paintBounds.x-before.x-delta.x)<6
      && Math.abs(paintBounds.y-before.y-delta.y)<6 && paintBounds;
  },'Authored pixels must follow the drag instead of snapping back after deselection');
  await shot('authored-button-moved');
  await input({action:'click',point:{x:moved.x+Math.floor(moved.width/2),y:moved.y+Math.floor(moved.height/2)}});
  await sleep(360);
  const seHandle = {x:moved.x+moved.width,y:moved.y+moved.height};
  const resize=()=>input({action:'drag',from:seHandle,to:{x:seHandle.x+60,y:seHandle.y+30}});
  if (process.env.GPUI_TEST_STALE_ARTBOARD_PICK === '1') {
    await withPendingEdit(async()=>{
      await resize();
      // This coordinate was outside the old button, but lies well inside its
      // new painted width. CEF's previous revision cannot authorize Delete.
      const point={x:seHandle.x+25,y:moved.y+Math.floor(moved.height/2)};
      await waitForCanvasPixel(point,[229,27,169],'The uncommitted resize must visibly cover the new click',2000,5);
      await input({action:'click',point});
      await key('c',['Control']);
      await key('Delete');
    });
  } else {
    await resize();
    await sleep(700);
    await input({action:'click',point:{x:at.x+230,y:at.y+150}});
    const resized = await wait(async()=>{
      const paintBounds=await paint();
      // This is a southeast resize. A transition frame that also paints
      // the pink elsewhere on the artboard is not the settled button.
      return paintBounds && Math.abs(paintBounds.x-moved.x)<3 && Math.abs(paintBounds.y-moved.y)<3
        && Math.abs(paintBounds.width-moved.width-60)<8
        && Math.abs(paintBounds.height-moved.height-30)<8 && paintBounds;
    },`Authored button must stay resized on canvas (before: ${moved.width}x${moved.height}, after: ${JSON.stringify(await paint())})`);
    await shot('authored-button-resized');
    const resizedCentre={x:resized.x+Math.floor(resized.width/2),y:resized.y+Math.floor(resized.height/2)};
    // The blank artboard body activates its layout but must not arm an
    // irreversible layout Delete, even when an earlier layer pick missed.
    await input({action:'click',point:{x:resized.x-24,y:resizedCentre.y}});
    await sleep(600);
    await key('Delete');
    await sleep(600);
    await shot('authored-artboard-after-empty-delete');
    await wait(async()=>{
      const current=await paint();
      return current && ['x','y','width','height'].every(key=>current[key]===resized[key]);
    },`Delete after an empty artboard-body click must keep the layout (before: ${JSON.stringify(resized)}, after: ${JSON.stringify(await paint())})`);
    await input({action:'click',point:resizedCentre});
    await sleep(360);
    await key('c',['Control']);
    await key('Delete');
  }
  await wait(async()=>!(await paint()),'Deleting the source must remove the button before Paste');
  await key('v',['Control']);
  try {
    await wait(paint,'Copy → Delete → Paste must recreate the captured authored artwork');
  } catch (error) {
    await shot('authored-button-paste-failure');
    throw error;
  }
  await shot('authored-button-pasted-after-delete');
  await key('z',['Control']);
  await wait(async()=>!(await paint()),'One Undo must remove just the pasted snapshot');
  await key('z',['Control']);
  await wait(paint,'The second Undo must restore the original source');
  // The original clipboard snapshot still exists after both history steps.
  await key('v',['Control']);
  await sleep(650);
  await key('s',['Control']);
  await wait(async()=>(await input({action:'inspect'})).window.title==='Workflow fixture — Desegnos',
    'The moved and copied artwork must save without errors');
  await shot('authored-button-copied');
}

export async function verifySavedAuthoredEdits({binary,path,folder,canonical=false,sourceInsertion=false}) {
  const child=spawn(binary,['--gpui-backend'],{stdio:['pipe','pipe','inherit']});
  const lines=createInterface({input:child.stdout});
  const rows=lines[Symbol.asyncIterator]();
  let serial=0;
  const call=async(command,args={})=>{
    const id=++serial;
    child.stdin.write(JSON.stringify({id,command,args})+'\n');
    for(;;){
      const next=await Promise.race([rows.next(),sleep(12000,null,{ref:false}).then(()=>{throw Error(command+' timed out')})]);
      assert.ok(!next.done,'Native host returned no result for '+command);
      const row=JSON.parse(next.value);
      if(row.id===id){assert.equal(row.error,undefined,JSON.stringify(row.error));return row.value;}
    }
  };
  try {
    let {project}=await call('open_project',{path});
    const page=project.pages[0].id;
    const desktop=project.pages[0].sizes.find(layout=>layout.label==='Desktop');
    const phone=project.pages[0].sizes.find(layout=>layout.label==='Phone');
    const sourceOnly = desktop.code && !desktop.elements?.length;
    let buttons;
    if (canonical || sourceOnly) {
      assert.ok(sourceOnly, "The exercised editor must save Desktop without a mutable layer tree");
      for (const layout of canonical ? project.pages.flatMap(page=>page.sizes) : [desktop]) {
        assert.equal(layout.elements?.length??0,0,'Saved converted layouts must not contain a mutable layer tree');
        assert.ok(layout.code && !layout.code.html.includes('data-desegnos-model'));
      }
      if (sourceInsertion) {
        const html=desktop.code.html;
        const old=html.indexOf(workflowTarget.id);
        const first=html.indexOf('data-d-name="Rectangle 1"');
        const second=html.indexOf('data-d-name="Rectangle 2"');
        assert.ok(old>=0 && first>old && second>first,
          'New source rectangles must have unique names and append above the existing DOM artwork');
        child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');
        assert.equal(await childExit(child),0);
        console.log('PASS: two native Rectangle gestures append above original artwork and save distinct names in source.');
        return;
      }
      buttons=[...desktop.code.html.matchAll(/<button\b[^>]*?\bdata-(?:d|desegnos-id)="([\da-f-]{36})"/gi)]
        .map(match=>({id:match[1]}));
      assert.equal(buttons.length,2,'The two buttons must be real saved source nodes');
      assert.ok(buttons.some(button=>button.id===workflowTarget.id),'The original source identity must survive');
      assert.equal(new Set(buttons.map(button=>button.id)).size,2);
      // Moving source artwork uses the editor's captured-document command,
      // covered by the cross-artboard GUI probe. MoveElements below is the
      // older serialized command for stored Element trees only.
      const destination=join(folder,'exports');await mkdir(destination);
      const result=await call('prepare_export',{projectId:project.id,revision:project.revision,pageIds:[],preview:false,destination,buildBehaviours:false});
      assert.equal(result.status,'ready');
      await verifyAuthoredEditExport(folder,join(result.result.path,'index.html'),buttons,null);
      child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');
      assert.equal(await childExit(child),0);
      console.log('PASS: converted legacy project reopened with source only, both buttons editable and independently clickable in export.');
      return;
    } else {
      assert.equal(desktop.elements.length,2,'Saving must preserve the authored button and its copy');
      assert.ok(desktop.elements.find(element=>element.id===workflowTarget.id).rect.x>400);
      buttons=desktop.elements;
    }
    const edit=async command=>{({project}=await call('edit_project',{revision:project.revision,command}));};
    await edit({type:'set_layout_code',page_id:page,size_id:phone.id,
      code:{html:'<!doctype html><title>Phone</title><h1>Phone content</h1>',css:'',js:''}});
    const moved={id:randomUUID(),rect:{x:30,y:100,width:170,height:90}};
    await edit({type:'insert_elements',page_id:page,size_id:desktop.id,index:2,elements:[{
      ...moved,name:'Moved model slot',kind:'box',rotation:0,visible:true,locked:false,text:'',image:null,url:null,
      layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
      style:{fill:'#8000ff',stroke:{color:null,width:0},radius:0,opacity:1,shadow:{x:0,y:0,blur:0,color:null},
        textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
    }]});
    await edit({type:'move_elements',moves:[{id:moved.id,to_page_id:page,to_parent_id:null,size_id:phone.id,index:0,rect:moved.rect}]});
    const destination=join(folder,'exports');await mkdir(destination);
    const result=await call('prepare_export',{projectId:project.id,revision:project.revision,pageIds:[],preview:false,destination,buildBehaviours:false});
    assert.equal(result.status,'ready');
    await verifyAuthoredEditExport(folder,join(result.result.path,'index.html'),buttons,moved);
    child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');
    assert.equal(await childExit(child),0);
    console.log('PASS: the authored button follows a native drag; both pasted buttons work in Chromium; moved artwork renders in Phone, not Desktop.');
  } finally {
    lines.close();
    if(child.exitCode===null&&child.signalCode===null) child.kill('SIGTERM');
  }
}

// Authored HTML keeps the label as a sibling although Layers groups it.
const groupLabelId = randomUUID();
export const authoredGroup = {
  id:randomUUID(), name:'Grouped screenshot', color:'#913bb6', rect:{x:260,y:210,width:240,height:185},
  withReference:true,
  children:[{
    id:groupLabelId,kind:'box',name:'Screenshot label',
    rect:{x:38,y:50,width:52,height:26},rotation:0,visible:true,locked:false,
    style:{fill:'#29c8c8',stroke:{color:null,width:0},radius:0,opacity:1,
      shadow:{x:0,y:0,blur:0,color:null},
      textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
    text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
  }],
};
export const authoredGroupCode = {
  html:`<!doctype html><html><body><main><div data-d="${authoredGroup.id}" id="grouped-art"></div><div data-d="${groupLabelId}" id="label"></div></main></body></html>`,
  css:'html,body,main{margin:0;background:#39405a;min-height:900px}'
    +'#grouped-art,#label{position:absolute}'
    +'#grouped-art{left:260px;top:210px;width:240px;height:185px;background:#913bb6}'
    +'#label{left:298px;top:260px;width:52px;height:26px;background:#29c8c8}',
  js:'',
};

// The tested migration requires the logical child to really be a DOM
// descendant. Keep the legacy sibling fixture separate: its old model
// grouping can still be exercised through the compatibility opener.
export const authoredNestedGroupCode = {
  ...authoredGroupCode,
  html:`<!doctype html><html><body><main><div data-d="${authoredGroup.id}" id="grouped-art"><div data-d="${groupLabelId}" id="label"></div></div></main></body></html>`,
  css:authoredGroupCode.css.replace('#label{left:298px;top:260px;', '#label{left:38px;top:50px;'),
};

// Separate real siblings, with a non-painting editor group anchor.
export const flatGroupMembers = [randomUUID(), groupLabelId];
export const authoredFlatGroupCode = {
  ...authoredGroupCode,
  html:`<!doctype html><html><body><main><div data-d="${authoredGroup.id}" data-d-kind="group" data-d-name="Grouped screenshot"></div><div data-d="${flatGroupMembers[0]}" id="grouped-art"></div><div data-d="${groupLabelId}" id="label"></div></main></body></html>`,
  css:authoredGroupCode.css+`[data-d="${authoredGroup.id}"]{display:contents}`,
  js:"document.body.dataset.fixtureChildren=document.querySelector('main').children.length;document.querySelector('#grouped-art')?.addEventListener('click',()=>{document.querySelector('#label').dataset.touched='yes';});",
};

// Different real DOM parents, with opposite world-to-parent scales.
if(process.env.GPUI_TEST_GROUP_SPLIT_WRAPPERS==='1'){
  authoredFlatGroupCode.html=authoredFlatGroupCode.html
    .replace(`<div data-d="${flatGroupMembers[0]}" id="grouped-art"></div>`,
      `<section id="purple-context"><div data-d="${flatGroupMembers[0]}" id="grouped-art"></div></section>`)
    .replace(`<div data-d="${groupLabelId}" id="label"></div>`,
      `<section id="cyan-context"><div data-d="${groupLabelId}" id="label"></div></section>`);
  authoredFlatGroupCode.css=authoredFlatGroupCode.css
    .replace('#grouped-art{left:260px;top:210px;width:240px;height:185px;', 
      '#purple-context>#grouped-art{left:0;top:0;width:120px;height:92.5px;')
    .replace('#label{left:298px;top:260px;width:52px;height:26px;',
      '#cyan-context>#label{left:0;top:0;width:104px;height:52px;')
    +'#purple-context{position:absolute;left:260px;top:210px;transform-origin:0 0;transform:scale(2)}'
    +'#cyan-context{position:absolute;left:298px;top:260px;transform-origin:0 0;transform:scale(.5)}';
}

export const paintedGroupMembers = [groupLabelId];
export const authoredPaintedGroupCode = {
  ...authoredGroupCode,
  html:authoredGroupCode.html.replace('id="grouped-art"', 'id="grouped-art" data-d-kind="group" data-d-name="Grouped screenshot"'),
  css:authoredGroupCode.css+'main > #grouped-art + #label{background:#29c8c8}',
  js:authoredFlatGroupCode.js,
};

export const authoredRightAnchoredGroupCode = {
  ...authoredPaintedGroupCode,
  css:authoredPaintedGroupCode.css.replace('#label{left:298px;', '#label{right:1090px;'),
};

export async function verifyAuthoredGroupDrag({input,shot,key,pixelBounds,withPendingEdit}) {
  const colors = [[145,59,182],[41,200,200]];
  const wait = async (sample,check,why,steps=22) => {
    let last;
    for (let i=0;i<steps;i++) {
      last=await sample();
      if (check(last)) return last;
      await sleep(110);
    }
    await shot('failed-authored-group-positions');
    assert.fail(why+'; last pixels: '+JSON.stringify(last));
  };
  const tolerance=8; // The fractional canvas scale can blend the label across scanlines.
  const before=await wait(()=>pixelBounds(colors,{tolerance}),boxes=>boxes.every(Boolean),'Both authored shapes must render');
  const delta1=[87,48],delta2=[102,-24];
  const around = (offset) => Promise.all(before.map(async (box,i) => {
    // The selection toolbar has a same-color swatch; it is not artwork.
    const x=box.x+offset[0],y=box.y+offset[1];
    return (await pixelBounds([colors[i]],{
      left:x-9,top:y-10,right:x+box.width+9,bottom:y+box.height+10,tolerance,
    }))[0];
  }));
  // At fractional zoom the exact-color mask of a tiny paint may only
  // have a couple of solid rows. The disjoint x positions rule out old paint.
  const follow=boxes=>boxes.every((box,i)=>box&&box.width>before[i].width*.65
    && box.height>Math.min(2, before[i].height*.20));
  let from={x:before[0].x+Math.round(before[0].width*.72),y:before[0].y+Math.round(before[0].height*.62)};
  const at=(p,[x,y])=>({x:p.x+x,y:p.y+y});
  await input({action:'drag',from,to:at(from,delta1)});
  await wait(()=>around(delta1),follow,'A grouped label must follow the first committed drag');
  if (process.env.GPUI_TEST_NESTED_AUTHORED_GROUP==='1' || process.env.GPUI_TEST_FLAT_EDITOR_GROUP==='1') {
    // A source-only drag can already be showing the committed-looking overlay
    // while its first document edit is still being acknowledged. Complete the
    // first save before intentionally holding the backend for the second edit.
    await key('s',['Control']);
    await wait(async()=> (await input({action:'inspect'})).window.title,
      title=>title==='Authored group fixture — Desegnos',
      'The first source-only group move must finish saving before the held drag');
  }
  from=at(from,delta1);
  const total=delta1.map((value,i)=>value+delta2[i]);
  const center={x:before[0].x+Math.round(before[0].width/2),y:before[0].y+Math.round(before[0].height/2)};
  const borderColor=[13,153,255];
  const edge=(offset)=>{
    const {x,y,height}=before[0];
    const probeY=Math.round(y+height*.37+offset[1]);
    // Fractional zoom can shift the actual left border by a few pixels.
    return Array.from({length:11},(_,i)=>({x:x+offset[0]+i-5,y:probeY}));
  };
  const points=[at(center,delta1),at(center,total),...edge(delta1),...edge(total)];
  const {beforeRelease,afterRelease}=await withPendingEdit(async()=>{
    const dragging=input({action:'drag',from,to:at(from,delta2),hold:1600,mouseReleasePixels:points});
    try {
      await sleep(360);
      await wait(()=>around(total),follow,'The second live drag must add to the previous translation',5);
      await shot('authored-group-during-second-drag');
    } finally {
      await dragging;
    }
    return dragging;
  });
  const near=(pixel,color)=>pixel.every((channel,i)=>Math.abs(channel-color[i])<=tolerance);
  const artworkAtDrop=([old,final])=>!near(old,colors[0])&&near(final,colors[0]);
  const blueEdge=([r,g,b])=>r<80&&g>95&&b>120;
  const outlineAtDrop=pixels=>!pixels.slice(2,13).some(blueEdge)
    && pixels.slice(13).some(p=>near(p,borderColor));
  assert.ok(artworkAtDrop(beforeRelease),'Artwork probes must locate the held draft: '+JSON.stringify(beforeRelease));
  assert.ok(outlineAtDrop(beforeRelease),'Outline probes must locate the held draft: '+JSON.stringify(beforeRelease));
  assert.ok(afterRelease.length>25,'Release must be sampled throughout the pending edit');
  const lostArtwork=afterRelease.findIndex(pixels=>!artworkAtDrop(pixels));
  const lostOutline=afterRelease.findIndex(pixels=>!outlineAtDrop(pixels));
  if(lostArtwork!==-1 || lostOutline!==-1) await shot('failed-authored-group-release');
  assert.equal(lostArtwork,-1,'Artwork flashed on release: '+JSON.stringify(afterRelease[lostArtwork]));
  assert.equal(lostOutline,-1,'Selection outline flashed on release: '+JSON.stringify(afterRelease[lostOutline]));
  const outlineAt=async offset=>{
    const line=edge(offset);
    return Boolean((await pixelBounds([borderColor],{
      left:line[0].x,top:line[0].y,right:line.at(-1).x+1,bottom:line[0].y+1,tolerance,
    }))[0]);
  };
  const waitForPlacement=(target,other,why)=>wait(async()=>
    follow(await around(target)) && await outlineAt(target) && !await outlineAt(other),Boolean,why);
  await waitForPlacement(total,delta1,'Committed artwork and outline must agree with the draft');
  await key('z',['Control']);
  await waitForPlacement(delta1,total,'One Undo restores both artwork and selection');
  await key('z',['Control','Shift']);
  await waitForPlacement(total,delta1,'One Redo restores both artwork and selection at the drop');
  if(process.env.GPUI_TEST_FLAT_EDITOR_GROUP==='1'){
    if(process.env.GPUI_TEST_GROUP_RIGHT_ANCHOR==='1'){
      const [beforeBox,beforeLabel]=await wait(()=>around(total),follow,'Measure the right-anchored group before resizing');
      const from={x:beforeBox.x,y:Math.round(beforeBox.y+beforeBox.height/2)};
      await input({action:'drag',from,to:{x:from.x-34,y:from.y},modifiers:['Control']});
      await wait(async()=>await around(total),([box,label])=>box&&label&&(Math.abs(box.x-beforeBox.x)<2)
        && Math.abs(box.width-beforeBox.width)<2 && Math.abs(label.x-beforeLabel.x)<2,
        'Cursor resize must not resize one part when a sibling has an unsupported right anchor');
      await key('z',['Control']);
      await waitForPlacement(delta1,total,'A refused group resize must create no Undo step');
      await key('z',['Control','Shift']);
      await waitForPlacement(total,delta1,'Redo restores the earlier normal move, not a partial resize');
      console.log('Right-anchor guard refused Cursor resize atomically; both paints and project history stayed unchanged.');
    }
    if(process.env.GPUI_TEST_GROUP_RESIZE==='1'){
      const resize=async(corner,delta,held,ratio=false,cancel=false)=>{
        const source=await wait(()=>around(total),follow,'Measure the original group before resizing');
        const frame=source[0], right=frame.x+frame.width;
        const from={x:frame.x,y:corner ? frame.y+frame.height : Math.round(frame.y+frame.height/2)};
        const target={x:from.x+delta[0],y:from.y+delta[1]};
        const sx=(frame.width-delta[0])/frame.width, sy=ratio ? sx : (frame.height+delta[1])/frame.height;
        const expected=source.map(box=>({
          x:right+(box.x-right)*sx,y:frame.y+(box.y-frame.y)*sy,
          width:box.width*sx,height:box.height*sy,
        }));
        const sample=async()=>Promise.all(expected.map(async (box,i)=>(await pixelBounds([colors[i]],{
          left:Math.floor(box.x-6),right:Math.ceil(box.x+box.width+6),
          top:Math.floor(box.y-6),bottom:Math.ceil(box.y+box.height+6),tolerance,
        }))[0]));
        const check=boxes=>boxes.every((box,i)=>box && ['x','y','width','height']
          .every(field=>Math.abs(box[field]-expected[i][field])<5));
        const intent={action:'drag',from,to:target,modifiers:ratio ? ['Control','Shift'] : ['Control']};
        if(cancel){
          const gesture=input({...intent,hold:1650});
          try{
            await sleep(350);
            await wait(sample,check,'Show the draft before cancelling the resize',6);
            await key('Escape');
          }finally{ await gesture; }
          await waitForPlacement(total,delta1,'Escape must cancel the resize even when the mouse is still held');
          await key('z',['Control']);
          await waitForPlacement(delta1,total,'Cancelled resize must not create a project history step');
          await key('z',['Control','Shift']);
          await waitForPlacement(total,delta1,'Redo restores the previous ordinary move');
          return;
        }
        if(held){
          const point={x:Math.round((expected[0].x+frame.x)/2),y:Math.round(frame.y+frame.height*.72)};
          const {beforeRelease,afterRelease}=await withPendingEdit(async()=>{
            const gesture=input({...intent,hold:1600,mouseReleasePixels:[point,{x:point.x,y:point.y+3}]});
            try{
              await sleep(350);
              await wait(sample,check,'Both members must resize while the mouse is held',6);
            }finally{ await gesture; }
            return gesture;
          });
          assert.ok(beforeRelease.every(pixel=>near(pixel,colors[0])),'Held sample must include the new painted left strip');
          assert.ok(afterRelease.length>25,'Sample release during delayed backend acknowledgement');
          const lost=afterRelease.findIndex(sample=>sample.some(pixel=>!near(pixel,colors[0])));
          if(lost!==-1){
            await shot('failed-group-resize-release');
            console.log('Unexpected resize release paint',JSON.stringify({lost,samples:afterRelease.slice(Math.max(0,lost-2),lost+5),expected}));
          }
          assert.equal(lost,-1,'Resized paint must not flash back on release');
        }else{
          await input(intent);
        }
        await wait(sample,check,'Both members must keep their measured sizes and positions on release');
        await key('z',['Control']);
        await waitForPlacement(total,delta1,'One Undo must restore the entire group resize');
        if(held){
          await key('z',['Control','Shift']);
          await wait(sample,check,'One Redo must resize both physical boxes again');
          await key('z',['Control']);
          await waitForPlacement(total,delta1,'Undo after Redo restores the original group outline');
        }
      };
      await resize(false,[-32,0],true);
      await resize(true,[-27,21],false);
      await resize(false,[-20,0],false,true);
      await resize(false,[-24,0],false,false,true);
      console.log('Cursor side, corner and constrained resize edited both real boxes; Undo, Redo and held Escape passed.');
    }
    if(process.env.GPUI_TEST_GROUP_ROTATION==='1'){
      const centerOf=box=>({x:box.x+box.width/2,y:box.y+box.height/2});
      const quarterTurn=async label=>{
        const placed=await wait(()=>around(total),follow,'Measure both paints just before rotating');
        const pivot=centerOf(placed[0]);
        const rotate=point=>({x:Math.round(pivot.x+pivot.y-point.y),y:Math.round(pivot.y+point.x-pivot.x)});
        const from={x:placed[0].x+placed[0].width+13,y:placed[0].y-13};
        const expected=placed.map(box=>rotate(centerOf(box)));
        const samples=async()=>Promise.all(expected.map(async (p,i)=>(await pixelBounds([colors[i]],{
          left:Math.floor(p.x-placed[i].height/2-6),right:Math.ceil(p.x+placed[i].height/2+6),
          top:Math.floor(p.y-placed[i].width/2-6),bottom:Math.ceil(p.y+placed[i].width/2+6),tolerance,
        }))[0]));
        const followsRotation=boxes=>boxes.every((box,i)=>box && Math.abs(box.width-placed[i].height)<5
          && Math.abs(box.height-placed[i].width)<5 && Math.abs(centerOf(box).x-expected[i].x)<4
          && Math.abs(centerOf(box).y-expected[i].y)<4);
        await input({action:'drag',from,to:rotate(from),modifiers:['Shift']});
        await wait(samples,followsRotation,label+' must rotate both physical roots around the same pivot; expected '+JSON.stringify(expected));
        await key('z',['Control']);
        await wait(()=>around(total),follow,'One Undo must restore both roots after '+label);
      };
      await quarterTurn('Cursor rotation');
      await key('Q');
      await sleep(180);
      await quarterTurn('Transform rotation');
      await key('V');
      await waitForPlacement(total,delta1,'Cursor selection bounds must return after leaving Transform');
      console.log('Cursor and Transform both rotated the two physical roots about one group pivot; one Undo restored them.');
    }
    if(process.env.GPUI_TEST_GROUP_UNGROUP==='1'){
      const atDrop=await wait(()=>around(total),follow,'Both physical roots must paint before Ungroup');
      await key('G',['Control','Shift']);
      await wait(()=>around(total),follow,'Ungroup must keep both original paints in place');
      // The pixels deliberately do not change when membership changes.
      // Wait for that edit to be acknowledged before verifying later picks.
      await key('s',['Control']);
      await wait(async()=>(await input({action:'inspect'})).window.title,
        title=>title==='Authored group fixture — Desegnos','Ungroup must finish saving before independent drag');
      const moved=[total[0]+94,total[1]];
      const from=at(center,total);
      // Ungroup selects the released layers; clear that real multiselection
      // before testing what happens when only the former anchor is dragged.
      await input({action:'click',point:{x:from.x+11,y:from.y+80}});
      await wait(()=>outlineAt(total),value=>!value,'Blank canvas click must clear the released multiselection');
      await input({action:'click',point:{x:from.x+11,y:from.y+7}});
      await input({action:'drag',from,to:{x:from.x+94,y:from.y}});
      await wait(async()=>[...(await around(moved)),...(await around(total))],
        ([movedBox,movedLabel,oldBox,oldLabel])=>movedBox&&!movedLabel&&!oldBox&&oldLabel,
        'After Ungroup, moving the former Group box must not also move the label');
      await key('z',['Control']);
      await wait(()=>around(total),follow,'Undo the independent move');
      await key('z',['Control']);
      // Undo restores membership, not necessarily the selected root. The
      // previously selected physical child intentionally stays selectable.
      // Deselect it before a fresh ordinary click that should pick the group.
      await key('s',['Control']);
      await wait(async()=>(await input({action:'inspect'})).window.title,
        title=>title==='Authored group fixture — Desegnos','Restored group must finish saving');
      await input({action:'click',point:{x:from.x+11,y:from.y+80}});
      await wait(()=>outlineAt(total),value=>!value,'Clear the previous child selection after Undo');
      await input({action:'click',point:at(center,total)});
      await waitForPlacement(total,delta1,'One more Undo restores the logical group and its selection bounds');
      assert.ok(atDrop[0]&&atDrop[1]);
      console.log('Ungroup kept both original paints, released independent selection, and one Undo restored membership.');
    }
    if(process.env.GPUI_TEST_GROUP_ALT_DRAG==='1'){
      // After the Undo/reselect above a second press at the same position
      // within the double-click interval enters the group instead of
      // initiating a group-wide drag. Let that intentional click settle.
      await sleep(600);
      const from=at(center,total);
      const shifted=[total[0]+112,total[1]+62];
      await input({action:'drag',from,to:{x:from.x+112,y:from.y+62},modifiers:['Alt']});
      await wait(()=>around(shifted),follow,'Alt-drag must duplicate and displace both real roots');
      // The floating toolbar for the newly selected copy can cover the
      // original label. Deselect on blank canvas before sampling both paints.
      await input({action:'click',point:{x:from.x-120,y:from.y+86}});
      await wait(()=>around(total),follow,'Alt-drag must leave both original paints intact');
      await key('z',['Control']);
      await wait(()=>around(shifted),boxes=>boxes.every(box=>!box),'One Undo must remove both duplicated roots');
      await input({action:'click',point:at(center,total)});
      await waitForPlacement(total,delta1,'The original group must remain selectable after Alt-drag and Undo');
      console.log('Alt-drag preserved the original group and displaced both copied roots; one Undo removed the copy.');
    }
    if(process.env.GPUI_TEST_GROUP_CLIPBOARD==='1'){
      const next=total.map((v,i)=>v+[38,100][i]);
      const same=(offset)=>input({action:'click',point:at(center,offset)});
      const pointer=async()=>{await input({action:'move',point:at(center,next)});await sleep(120);};
      const missing=boxes=>boxes.every(box=>!box);
      // A previous group reselect at this same point can be interpreted as
      // a double-click into a physical child. This case wants a whole group.
      await sleep(600);
      await same(total);
      await key('c',['Control']);
      await pointer();
      await key('v',['Control']);
      await wait(()=>around(next),follow,'Copy and Paste must move both copied members to the cursor');
      await wait(()=>around(total),follow,'Copy and Paste must retain both original members');
      await key('z',['Control']);
      await wait(()=>around(next),missing,'One Undo must remove both copied members');
      await same(total);
      await key('x',['Control']);
      await wait(()=>around(total),follow,'Cut stays deferred until Paste');
      await pointer();
      await key('v',['Control']);
      await wait(()=>around(next),follow,'Cut and Paste must move the entire original group');
      await wait(()=>around(total),missing,'Cut and Paste must leave no original paint behind');
      await key('z',['Control']);
      await wait(()=>around(total),follow,'One Undo must restore both original member locations');
      await wait(()=>around(next),missing,'Undo must also remove the whole moved group from its destination');
      await same(total);
      await waitForPlacement(total,delta1,'Picking the original after clipboard edits must still select the logical group');
    }
    await key('Delete');
    await wait(()=>pixelBounds(colors,{tolerance}),boxes=>boxes.every(box=>!box),
      'Deleting the logical group must remove both real sibling paints');
    await key('z',['Control']);
    await wait(()=>around(total),follow,'One Undo must restore both sibling paints together');
    await input({action:'click',point:at(center,total)});
    await waitForPlacement(total,delta1,'Picking a restored member must select the restored group');
    if(process.env.GPUI_TEST_GROUP_CLIPBOARD==='1'){
      await key('d',['Control']);
      await sleep(420);
    }
  }
  await key('s',['Control']);
  await sleep(380);
  console.log(`PASS: ${afterRelease.length} samples kept artwork and outline at the drop; both follow Undo and Redo.`);
}
