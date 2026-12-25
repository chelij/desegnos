import assert from 'node:assert/strict';
import {existsSync} from 'node:fs';
import {spawn,execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {randomUUID} from 'node:crypto';
import {createInterface} from 'node:readline';
import {mkdtemp,mkdir,readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as wait} from 'node:timers/promises';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from '../../scripts/xvfb.mjs';

const exec=promisify(execFile);
const root=fileURLToPath(new URL('../../',import.meta.url));
const self=fileURLToPath(import.meta.url);
const documentOnly=process.argv.includes('--document');
const website=documentOnly||process.argv.includes('--website');
if(!process.argv.includes('--isolated')){
  const folder=await mkdtemp(join(root,'test-results/gpui-artwork-transform-'));
  const before=await desktopState();
  const env=xvfbEnvironment({...process.env,EVIDENCE:folder,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',
    DESEGNOS_DATA_DIR:join(folder,'app-data'),LIBGL_ALWAYS_SOFTWARE:'1',WEBKIT_DISABLE_DMABUF_RENDERER:'1'});
  await mkdir(env.DESEGNOS_DATA_DIR);
  await createPrivateXdg(folder,env);
  const group=spawn(resolveXvfbRun(),['-d','-s','-screen 0 1600x1100x24',resolveDbusRunSession(),'--',
    'node',self,'--isolated',...(documentOnly?['--document']:website?['--website']:[])],{cwd:root,env,stdio:'inherit',detached:true});
  try {process.exitCode=await childExit(group);}
  finally{
    await stopGroup(group.pid);
    await writeFile(join(folder,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));
    console.log('Evidence:',folder);
  }
}else{
  assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
  process.env.DBUS_SESSION_BUS_ADDRESS = 'unix:path=' + join(process.env.EVIDENCE, 'unused-session-bus');
  const folder=process.env.EVIDENCE;
  const path=join(folder,'artwork.desegnos');
  const layer=randomUUID();
  let layout,originalCss;
  async function host(run){
    const child=spawn(join(root,'target/debug/desegnos'),['--gpui-backend'],{stdio:['pipe','pipe','inherit'],env:{...process.env,DESEGNOS_QA_LEGACY_NEW:'1'}});
    const lines=createInterface({input:child.stdout});
    const pending=new Map();
    let id=0;
    lines.on('line',line=>{
      const reply=JSON.parse(line);
      pending.get(reply.id)?.(reply);
      pending.delete(reply.id);
    });
    try {
      await run(async(command,args={})=>{
        const seq=++id;
        const reply=await Promise.race([new Promise(resolve=>{
          pending.set(seq,resolve);
          child.stdin.write(JSON.stringify({id:seq,command,args})+'\n');
        }),wait(15000,null,{ref:false}).then(()=>{throw Error('Timeout: '+command);})]);
        assert.equal(reply.error,undefined,JSON.stringify(reply.error));
        return reply.value;
      });
    } finally {
      child.stdin.end(JSON.stringify({id:++id,command:'__quit'})+'\n');
      assert.equal(await childExit(child),0);
      lines.close();
    }
  }
  await host(async call=>{
    let {project}=await call('new_untitled_project',{template:website?'website':'socialImage',appearance:'light'});
    const page=project.pages[0].id;
    layout=project.pages[0].sizes[0].id;
    async function edit(command){
      ({project}=await call('edit_project',{revision:project.revision,command}));
    }
    const rect={x:230,y:200,width:230,height:143};
    if(!documentOnly) await edit({type:'insert_elements',page_id:page,size_id:layout,parent_id:null,index:0,elements:[{
      id:layer,kind:'box',name:'Crimson artwork',rect,rotation:0,visible:true,locked:false,
      style:{fill:'#d72052',stroke:{color:null,width:0},radius:0,opacity:1,
        shadow:{x:0,y:0,blur:0,color:null},
        textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
      text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
    }]});
    if(website){
      originalCss=`body{margin:0;background:#fff}main{position:relative}main>div{position:absolute;left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px;background:#d72052${documentOnly?';transform:translate(9px,6px);transform-origin:18% 72%':''}}`;
      await edit({type:'set_layout_code',page_id:page,size_id:layout,code:{
        html:`<!doctype html><html><body><main><div data-d="${layer}"></div></main></body></html>`,
        css:originalCss,js:'',
      }});
    }
    assert.equal((await call('save_untitled_project',{name:'Artwork Fixture',path})).status,'saved');
  });

  const editor=spawn('npm',['run','desktop','--','--no-build'],{cwd:root,
    env:website?{...process.env,WAYLAND_DISPLAY:'unused-test-wayland',DESEGNOS_NATIVE_WAYLAND:'0'}:process.env,stdio:['ignore','pipe','pipe']});
  let log='';editor.stderr.on('data',b=>log+=b);
  let pid;
  const descendants=async p=>{
    const children=(await readFile(`/proc/${p}/task/${p}/children`,'utf8').catch(()=> '')).trim();
    return [p,...(children? (await Promise.all(children.split(/\s+/).map(Number).map(descendants))).flat() : [])];
  };
  const input=async event=>new Promise((resolve,reject)=>{
    const child=spawn('python3',[join(root,'tests/native/x11-input.py')]);
    let out='',err='';
    child.stdout.on('data',b=>out+=b);child.stderr.on('data',b=>err+=b);
    child.on('error',reject);child.on('close',code=>code?reject(Error(err)):resolve(JSON.parse(out)));
    child.stdin.end(JSON.stringify({pid,...event}));
  });
  const until=async(check,what,ms=9000)=>{
    for(const end=Date.now()+ms;Date.now()<end;){
      const value=await check();
      if(value)return value;
      await wait(160);
    }
    throw Error(what);
  };
  const click=(x,y,button=1)=>input({action:'click',point:{x,y},button});
  const key=(key,modifiers=[])=>input({action:'key',key,modifiers});
  const drag=async (x,y,tx,ty,extra)=>{
    const data=await input({action:'drag',from:{x,y},to:{x:tx,y:ty},...extra});
    await wait(500);
    return data;
  };
  async function capture(name) {
    const screenshot=join(folder,name+'.png');
    const p=await exec('python3',['-c',`
from PIL import ImageGrab,Image
from collections import deque
import os,sys
im=ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
im.save(sys.argv[1])
p=im.load()
w,h=im.size
mask={(x,y) for y in range(160,min(h,850)) for x in range(172,min(w,1210)) if (lambda c:c[0]>170 and c[1]<90 and 64<c[2]<117)(p[x,y])}
groups=[]
while mask:
  stack=[mask.pop()]; g=[]
  while stack:
    x,y=stack.pop();g.append((x,y))
    for n in [(x-1,y),(x+1,y),(x,y-1),(x,y+1)]:
      if n in mask:mask.remove(n);stack.append(n)
  if len(g)>512: # Ignore the toolbar fill swatch.
    xs,ys=zip(*g)
    groups.append((min(xs),min(ys),max(xs)+1,max(ys)+1,len(g)))
if groups:
  bounds=min(groups,key=lambda b:b[0])
  x,y,r,b,_=bounds
  def band(y):
    return sum(1 for i in range(x,r) if (lambda c:c[0]>170 and c[1]<90 and 64<c[2]<117)(p[i,y]))
  print(*bounds,band(y+min(4,(b-y)//2)),band(b-1-min(4,(b-y)//2)))
`,screenshot]);
    const values=p.stdout.trim().split(/\s+/).map(Number);
    if(values.length!==7)return null;
    const [x,y,r,b,pixels,topWidth,bottomWidth]=values;
    return {x,y,r,b,pixels,topWidth,bottomWidth,width:r-x,height:b-y,cx:(x+r)/2,cy:(y+b)/2};
  }
  async function word(name, token, within=()=>true, crop){
    const screenshot=join(folder,name+'.png');
    await exec('python3',['-c','from PIL import ImageGrab,Image; import os,sys; im=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]); im=im.crop(tuple(map(int,sys.argv[2:]))) if len(sys.argv)>2 else im; im.resize((im.width*2,im.height*2),Image.Resampling.LANCZOS).save(sys.argv[1])',screenshot,...(crop??[]).map(String)]);
    const {stdout}=await exec('tesseract',[screenshot,'stdout','--psm','11','tsv']);
    return stdout.split('\n').map(row=>row.split('\t')).filter(c=>+c[0]===5&&(c[11]?.toLowerCase()===token.toLowerCase() || token==="Transform"&&/^transfor?m$/i.test(c[11]??"")))
      .map(c=>({x:(+c[6]+(+c[8])/2)/2+(crop?.[0]??0),y:(+c[7]+(+c[9])/2)/2+(crop?.[1]??0)})).find(within);
  }
  verify: try{
    await until(async()=>{
      for(const id of await descendants(editor.pid)){
        if((await readFile(`/proc/${id}/comm`,'utf8').catch(()=> '')).trim()!=='desegnos-gpui')continue;
        pid=id;
        if(await input({action:'inspect'}).catch(()=>null))return true;
      }
    },'The real editor did not open',20000);
    const recent=await until(()=>word('home','Artwork',p=>p.y>320),'The saved artwork project was not listed');
    await click(recent.x,recent.y);
    let before=await until(()=>capture('before'),'The seeded artwork was not painted');
    if (website && before.width<140) {
      // A website opens fitted to three artboards. Match the image fixture’s
      // screen scale so the same drag cannot collapse both perspective corners.
      await input({action:'wheel',point:{x:before.cx,y:before.cy},count:6,direction:'up',modifiers:['Control']});
      before=await until(async()=>{
        const view=await capture('website-zoomed');
        return view?.width>=140&&view;
      },'The website fixture did not reach the gesture test scale');
    }
    await click(before.cx,before.cy);
    await until(()=>word('selection-toolbar','Transform',()=>true,[
      Math.max(0,Math.round(before.cx)-110), Math.max(0,before.y-70),
      Math.round(before.cx)+430, before.b+95,
    ]),
      'Transform is missing from the selected-element toolbar');
    const move = async(x,y) => (await input({action:'move',point:{x,y},cursorProbe:true})).hoverCursor;
    const matchesOriginal = current => current && Math.abs(current.x-before.x)<3
      && Math.abs(current.y-before.y)<3 && Math.abs(current.width-before.width)<3
      && Math.abs(current.height-before.height)<3;
    const requireMoved = label => until(async()=>{
      const current=await capture(label);
      return current&&Math.abs(current.x-before.x-36)<4&&Math.abs(current.y-before.y-22)<4&&current;
    },label+' did not move the artwork');
    await drag(before.cx,before.cy,before.cx+36,before.cy+22,{modifiers:['Control']});
    const movedInSelect = await requireMoved('select-move');
    await key('Z',['Control']);
    await until(async()=>matchesOriginal(await capture('select-move-undo')),'Select move was not one Undo step');
    if(documentOnly) {
      const sx=before.r+13, sy=before.y-13;
      const pivot={x:before.x+before.width*.18,y:before.y+before.height*.72};
      const expected={x:pivot.x-(before.cy-pivot.y),y:pivot.y+before.cx-pivot.x};
      const rotate=()=>drag(sx,sy,pivot.x+pivot.y-sy,pivot.y+sx-pivot.x,{modifiers:['Shift']});
      const sameQuarterTurn=async label=> {
        const result=await capture(label);
        return result&&Math.abs(result.width-before.height)<5&&Math.abs(result.height-before.width)<5&&result;
      };
      await rotate();
      const cursorRotation=await until(()=>sameQuarterTurn('document-cursor-rotated'),
        'Cursor rotation must preserve the existing CSS transform and rotate the visible artwork');
      assert.ok(Math.abs(cursorRotation.cx-expected.x)<4 && Math.abs(cursorRotation.cy-expected.y)<4, "Cursor rotation must pin the authored origin");
      await key('Z',['Control']);
      await until(async()=>matchesOriginal(await capture('document-cursor-undo')),
        'One Undo must restore Cursor rotation');
      const toolbar=await until(()=>word('document-transform-tool','Transform',()=>true,[
        Math.max(0,Math.round(before.cx)-110), Math.max(0,before.y-70),
        Math.round(before.cx)+430, before.b+95,
      ]),'Open the selected artwork Transform tool');
      await click(toolbar.x,toolbar.y);
      await wait(250);
      await rotate();
      const rotated=await until(()=>sameQuarterTurn('document-rotated'),
        'The document-only transform must rotate existing artwork');
      assert.ok(Math.abs(rotated.cx-expected.x)<4 && Math.abs(rotated.cy-expected.y)<4,
        'Rotate about the authored CSS pivot, including existing translation');
      await key('S',['Control']);
      await wait(800);
      await key('Z',['Control']);
      await until(async()=>matchesOriginal(await capture('document-undo')),'One Undo must restore authored transform paint');
      await key('Z',['Control','Shift']);
      await until(async()=> {
        const result=await capture('document-redo');
        return result&&Math.abs(result.width-rotated.width)<3&&Math.abs(result.x-rotated.x)<3;
      },'One Redo must restore composed transform paint');
      // The visible Q pivot is a separate drag: setting a new origin of
      // already-rotated artwork may not move or double-transform its pixels.
      const pivotEnd={x:Math.round(pivot.x+18),y:Math.round(pivot.y+12)};
      const matchesRotated=result=>result&&Math.abs(result.x-rotated.x)<4
        &&Math.abs(result.y-rotated.y)<4&&Math.abs(result.width-rotated.width)<4&&Math.abs(result.height-rotated.height)<4;
      await drag(Math.round(pivot.x),Math.round(pivot.y),pivotEnd.x,pivotEnd.y);
      await until(async()=>matchesRotated(await capture('document-pivot-dragged')),'Changing the pivot moved the existing artwork');
      await key('Z',['Control']);
      await until(async()=>matchesRotated(await capture('document-pivot-undo')),'Pivot drag must be its own Undo step without moving artwork');
      await key('Z',['Control','Shift']);
      await until(async()=>matchesRotated(await capture('document-pivot-redo')),'Pivot Redo must preserve the rotated artwork');
      await key('S',['Control']);
      await wait(800);
      await input({action:'close'});
      assert.equal(await childExit(editor),0);
      await host(async call=>{
        const {project}=await call('open_recent_project',{path});
        const source=project.pages[0].sizes.find(size=>size.id===layout);
        assert.deepEqual(source.elements??[],[]);
        assert.ok(source.code.css.includes(originalCss));
        assert.match(source.code.css,/transform:\s*translate\(9px,\s*6px\) matrix\(/);
        assert.ok(source.code.html.includes('data-desegnos-transform-pivot="true"'),'Pivot drag must persist the active modifier');
        assert.ok((source.code.css.match(/transform-origin/g)??[]).length>=2,'Original authored origin remains; selected override is stored');
      });
      console.log(JSON.stringify({documentOnly,authoredPivot:true,before,rotated,pivotMoved:true,undoRedo:true,saved:true}));
      break verify;
    }
    // Undo keeps the object selected, so Cursor mode already exposes its
    // rotate ring. Capture a genuinely unselected cursor for this control.
    await click(before.cx+180,before.b+150);await wait(420);
    const unselectedCursor = await move(before.r+13,before.y-13);
    await click(before.cx+Math.min(16,before.width/4),before.cy);await wait(420);
    if (website) {
      const view = await input({action:'inspect'});
      const embedded = view.children.find(c=>c.x<=before.cx&&c.y<=before.cy
        &&c.x+c.width>=before.cx&&c.y+c.height>=before.cy);
      const osr = process.env.DESEGNOS_CANVAS_BACKEND !== 'webkit'
        && (process.env.DESEGNOS_CEF_WORKER || existsSync(join(root,'target/debug/cef/desegnos-cef-worker')));
      assert.equal(Boolean(embedded), !osr, 'The expected canvas backend must own input');
      await move(before.cx,before.cy);
      await input({action:'key',key:'Q',...(embedded ? {focusChild:embedded.id} : {})});
    } else {
      const layerRow=await until(()=>word('layers','Crimson',p=>p.x>1225&&p.y>645),'Layer row missing');
      await click(layerRow.x,layerRow.y);
      await input({action:'key',key:'Q',preserveFocus:true});
    }
    const assertRotationCursor = (native,paint,quadrant) => {
      assert.deepEqual(native.slice(0,2),[1,1],'The ordinary pointer must be hidden in the rotate zone');
      assert.ok(paint?.ink>=12 && paint.halo>=12,'A high-contrast rotation arrow must be painted at the pointer');
      assert.ok(paint.offset.every((offset,i)=>offset*quadrant[i]>.5),
        `The arrow must face the grabbed corner: ${JSON.stringify({paint,quadrant})}`);
    };
    let rotateHover;
    for (const [x,y,quadrant] of [
      [before.x-13,before.y-13,[-1,-1]], [before.r+13,before.b+13,[1,1]],
      [before.x-13,before.b+13,[-1,1]], [before.r+13,before.y-13,[1,-1]],
    ]) {
      const rotation = await input({action:'move',point:{x,y},cursorProbe:true,cursorPaint:true});
      rotateHover = rotation.hoverCursor;
      assertRotationCursor(rotateHover,rotation.hoverCursorPaint,quadrant);
    }
    await capture('rotation-top-right-cursor');
    assert.notDeepEqual(rotateHover,unselectedCursor,'Q did not enable the outside-corner rotate target');
    const scaleHover=await move(before.r,before.b);
    assert.notDeepEqual(scaleHover,rotateHover,'Rotation and scale used the same cursor');
    // The center is now a dedicated pivot handle; drag the artwork body
    // away from it to exercise normal Q movement.
    const bodyX=before.cx+Math.max(12,before.width*.15), bodyY=before.cy;
    const insideHover=await move(bodyX,bodyY);
    assert.notDeepEqual(insideHover,rotateHover,'Inside the art must move, not rotate');
    await drag(bodyX,bodyY,bodyX+36,bodyY+22,{modifiers:['Control']});
    const movedInTransform = await requireMoved('transform-move');
    await key('Z',['Control']);
    await until(async()=>matchesOriginal(await capture('transform-move-undo')),'Transform move was not one Undo step');



    const chooseMode = async mode => {
      await click(before.cx,before.cy,3);
      const item=await until(()=>word('transform-menu-'+mode,mode,()=>true,[
        Math.round(before.cx)-5, Math.round(before.cy)-5,
        Math.round(before.cx)+230, Math.round(before.cy)+166,
      ]),mode+' was not offered by the Transform context menu');
      await click(item.x,item.y);
    };
    await chooseMode('Perspective');
    await drag(before.r,before.y,before.r-37,before.y);
    const projected=await until(async()=>{
      const current=await capture('perspective');
      return current&&current.bottomWidth-current.topWidth>39&&current;
    },'Perspective did not narrow the top edge with the opposite edge fixed');
    assert.ok(Math.abs(projected.r-before.r)<4&&Math.abs(projected.x-before.x)<4,
      'Perspective should keep the opposite edge in place');
    await key('Z',['Control']);
    await until(async()=>matchesOriginal(await capture('perspective-undo')),'Perspective was not one Undo step');
    await chooseMode('Transform');
    if (!website) {
      await drag(before.r,before.b,before.r+42,before.b+28,{cancelDrag:true,hold:120});
      const cancelled=await capture('cancelled');
      assert.ok(Math.abs(cancelled.width-before.width)<3&&Math.abs(cancelled.height-before.height)<3,
        'Escape committed the transform instead of cancelling it');
    }
    const scaleDrag=await drag(before.r,before.b,before.r+50,before.b+32,{modifiers:['Shift'],cursorProbe:true});
    assert.deepEqual(scaleDrag.dragCursor,scaleDrag.hoverCursor,'Scale cursor changed after the drag left the handle');
    const scaled=await until(async()=>{
      const current=await capture('scaled');
      return current?.width>before.width+24&&current.height>before.height+17&&current;
    },'Dragging the corner did not scale the visible artwork');
    assert.ok(Math.abs(scaled.x-before.x)<4&&Math.abs(scaled.y-before.y)<4,'Scale moved its opposite corner');
    assert.ok(Math.abs(scaled.width/scaled.height-before.width/before.height)<0.08,'Shift did not preserve proportions');
    const sx=scaled.r+13, sy=scaled.y-13;
    const rotateDrag=await drag(sx,sy,scaled.cx+scaled.cy-sy,scaled.cy+sx-scaled.cx,
      {modifiers:['Shift'],cursorProbe:true,cursorPaint:true});
    assert.deepEqual(rotateDrag.dragCursor,rotateDrag.hoverCursor,'Rotation lost its cursor during the drag');
    assertRotationCursor(rotateDrag.dragCursor,rotateDrag.dragCursorPaint,[1,-1]);
    const rotated=await until(async()=>{
      const current=await capture('rotated');
      return current&&Math.abs(current.width-scaled.height)<7&&Math.abs(current.height-scaled.width)<7&&current;
    },'Dragging outside a corner did not rotate the visible artwork');
    assert.ok(Math.abs(rotated.cx-scaled.cx)<4&&Math.abs(rotated.cy-scaled.cy)<4,'Rotation moved the centre');
    await chooseMode('Shear');
    const shearDrag=await drag(rotated.r,rotated.cy,rotated.r,rotated.cy+35,{cursorProbe:true});
    assert.deepEqual(shearDrag.dragCursor,shearDrag.hoverCursor,'Shear lost its cursor during the drag');
    assert.notDeepEqual(shearDrag.hoverCursor,rotateHover,'Shear mode did not change the edge cursor');
    const sheared=await until(async()=>{
      const current=await capture('sheared');
      return current&&current.height>rotated.height+20&&current;
    },'Dragging the edge handle did not shear the visible artwork');
    assert.ok(Math.abs(sheared.pixels/rotated.pixels-1)<0.06,'Shear changed area instead of slanting the artwork');
    await key('Z',['Control']);
    await until(async()=> (await capture('undo'))?.height===rotated.height,'One Undo did not restore the rotation');
    await key('Z',['Control','Shift']);
    await until(async()=> (await capture('redo'))?.height===sheared.height,'Redo did not restore the shear');
    await key('S',['Control']);
    await wait(800);
    await input({action:'close'});
    assert.equal(await childExit(editor),0);
    await host(async call=>{
      const workspace=await call('open_recent_project',{path});
      const page=workspace.project.pages[0];
      const source=page.sizes.find(size=>size.id===layout);
      // Canonical document migration stores transforms in scoped CSS, not
      // in the retired element snapshot/style model.
      const matrices = css => {
        const raw=[...css.matchAll(/transform:\s*([^;}]+)/g)].at(-1)?.[1]??'';
        return [...raw.matchAll(/matrix\(([^)]+)\)/g)].map(match=>match[1].split(',').map(Number));
      };
      assert.deepEqual(source.elements??[],[]);
      assert.ok(source.code.html.includes(layer),'Selected document hook must persist');
      const saved=matrices(source.code.css);
      assert.equal(saved.length,3,'Scale, rotation, and shear each persist in canonical CSS');
      assert.ok(saved[0][0]>1&&Math.abs(saved[0][1])<0.0001,'Saved affine starts with the completed scale');
      assert.ok(Math.abs(saved[1][0])<0.01&&Math.abs(saved[1][1])>0.95,'Saved affine includes the quarter-turn');
      assert.ok(Math.abs(saved[2][1])+Math.abs(saved[2][2])>0.01,'Saved affine includes the shear');
      assert.ok(!source.code.html.includes('data-desegnos-transform-pivot="true"'),'Ordinary body/scale/rotate must not enable a custom pivot');
      if(website)assert.ok(source.code.css.includes(originalCss),'Artwork transforms must not rewrite authored layout');
      else assert.match(source.code.css,/left:calc\(230 \* var\(--desegnos-unit\)\);top:calc\(200 \* var\(--desegnos-unit\)\);width:calc\(230 \* var\(--desegnos-unit\)\);height:calc\(143 \* var\(--desegnos-unit\)\)/);
      const {versions}=await call('get_project_history',{projectId:workspace.project.id});
      assert.equal(versions.length,12,'Only finished gestures, Undo, and Redo create versions');
      assert.deepEqual(versions.slice(0,5).map(version=>version.label),[
        'Redid a change','Undid a change','Edited page code','Edited page code','Edited page code',
      ]);
      assert.equal(new Set(versions.map(version=>version.id)).size,12);
      const restore=await call('restore_version',{version:versions[4].id});
      const restored=restore.project.pages[0].sizes.find(size=>size.id===layout);
      const affine=matrices(restored.code.css);
      assert.equal(affine.length,1,'Restore scale without later rotation or shear');
      assert.ok(affine[0][0]>1&&Math.abs(affine[0][1])<0.0001);
      assert.equal((await call('get_project_history',{projectId:workspace.project.id})).versions.length,13,
        'Restoring an older version should keep the later versions');
    });
    console.log(JSON.stringify({website,selectionToolbar:true,qShortcut:true,cursors:true,before,movedInSelect,movedInTransform,projected,scaled,rotated,sheared,undoRedo:true,saved:true}));
  }finally{
    await writeFile(join(folder,'editor.log'),log);
    if(editor.exitCode===null&&editor.signalCode===null)editor.kill('SIGTERM');
  }
}
