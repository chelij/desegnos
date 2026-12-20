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

export async function verifyAuthoredCanvas({input,shot,key,pixelBounds}) {
  const paint=async()=> (await pixelBounds([[229,27,169]]))[0];
  const wait=async(check,label)=>{
    for(let n=0;n<25;n++){const result=await check();if(result)return result;await sleep(135);}
    assert.fail(label);
  };
  const before=await wait(paint,'The original authored button must appear on the live canvas');
  const at={x:before.x+Math.floor(before.width/2),y:before.y+Math.floor(before.height/2)};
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
  await input({action:'drag',from:seHandle,to:{x:seHandle.x+60,y:seHandle.y+30}});
  await sleep(700);
  await input({action:'click',point:{x:at.x+230,y:at.y+150}});
  const resized = await wait(async()=>{
    const paintBounds=await paint();
    return paintBounds && paintBounds.width > moved.width + 40 && paintBounds.height > moved.height + 15 && paintBounds;
  },`Authored button must stay resized on canvas (before: ${moved.width}x${moved.height}, after: ${JSON.stringify(await paint())})`);
  await shot('authored-button-resized');
  await input({action:'click',point:{x:resized.x+Math.floor(resized.width/2),y:resized.y+Math.floor(resized.height/2)}});
  await sleep(360);
  await key('c',['Control']);
  await key('Delete');
  await wait(async()=>!(await paint()),'Deleting the source must remove the button before Paste');
  await key('v',['Control']);
  await wait(paint,'Copy → Delete → Paste must recreate the captured authored artwork');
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

export async function verifySavedAuthoredEdits({binary,path,folder}) {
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
    assert.equal(desktop.elements.length,2,'Saving must preserve the authored button and its copy');
    assert.ok(desktop.elements.find(element=>element.id===workflowTarget.id).rect.x>400);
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
    await verifyAuthoredEditExport(folder,join(result.result.path,'index.html'),desktop.elements,moved);
    child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');
    assert.equal(await childExit(child),0);
    console.log('PASS: the authored button follows a native drag; both pasted buttons work in Chromium; a moved slot renders in Phone, not Desktop.');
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
  await key('s',['Control']);
  await sleep(380);
  console.log(`PASS: ${afterRelease.length} samples kept artwork and outline at the drop; both follow Undo and Redo.`);
}
