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
const website=process.argv.includes('--website');
if(!process.argv.includes('--isolated')){
  const folder=await mkdtemp(join(root,'test-results/gpui-artwork-transform-'));
  const before=await desktopState();
  const env=xvfbEnvironment({...process.env,EVIDENCE:folder,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',
    DESEGNOS_DATA_DIR:join(folder,'app-data'),LIBGL_ALWAYS_SOFTWARE:'1',WEBKIT_DISABLE_DMABUF_RENDERER:'1'});
  await mkdir(env.DESEGNOS_DATA_DIR);
  await createPrivateXdg(folder,env);
  const group=spawn(resolveXvfbRun(),['-d','-s','-screen 0 1600x1100x24',resolveDbusRunSession(),'--',
    'node',self,'--isolated',...(website?['--website']:[])],{cwd:root,env,stdio:'inherit',detached:true});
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
  let layout;
  async function host(run){
    const child=spawn(join(root,'target/debug/desegnos'),['--gpui-backend'],{stdio:['pipe','pipe','inherit']});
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
    await edit({type:'insert_elements',page_id:page,size_id:layout,parent_id:null,index:0,elements:[{
      id:layer,kind:'box',name:'Crimson artwork',rect,rotation:0,visible:true,locked:false,
      style:{fill:'#d72052',stroke:{color:null,width:0},radius:0,opacity:1,
        shadow:{x:0,y:0,blur:0,color:null},
        textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
      text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
    }]});
    if(website){
      await edit({type:'set_layout_code',page_id:page,size_id:layout,code:{
        html:`<!doctype html><html><body><main><div data-d="${layer}"></div></main></body></html>`,
        css:`body{margin:0;background:#fff}main{position:relative}main>div{position:absolute;left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px;background:#d72052}`,js:'',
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
  const click=(x,y)=>input({action:'click',point:{x,y}});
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
print(*min(groups,key=lambda b:b[0]) if groups else ())
`,screenshot]);
    const values=p.stdout.trim().split(/\s+/).map(Number);
    if(values.length!==5)return null;
    const [x,y,r,b,pixels]=values;
    return {x,y,r,b,pixels,width:r-x,height:b-y,cx:(x+r)/2,cy:(y+b)/2};
  }
  async function word(name, token, within=()=>true, crop){
    const screenshot=join(folder,name+'.png');
    await exec('python3',['-c','from PIL import ImageGrab,Image; import os,sys; im=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]); im=im.crop(tuple(map(int,sys.argv[2:]))) if len(sys.argv)>2 else im; im.resize((im.width*2,im.height*2),Image.Resampling.LANCZOS).save(sys.argv[1])',screenshot,...(crop??[]).map(String)]);
    const {stdout}=await exec('tesseract',[screenshot,'stdout','--psm','11','tsv']);
    return stdout.split('\n').map(row=>row.split('\t')).filter(c=>+c[0]===5&&(c[11]?.toLowerCase()===token.toLowerCase() || token==="Transform"&&/^transfor?m$/i.test(c[11]??"")))
      .map(c=>({x:(+c[6]+(+c[8])/2)/2+(crop?.[0]??0),y:(+c[7]+(+c[9])/2)/2+(crop?.[1]??0)})).find(within);
  }
  try{
    await until(async()=>{
      for(const id of await descendants(editor.pid)){
        if((await readFile(`/proc/${id}/comm`,'utf8').catch(()=> '')).trim()!=='desegnos-gpui')continue;
        pid=id;
        if(await input({action:'inspect'}).catch(()=>null))return true;
      }
    },'The real editor did not open',20000);
    const recent=await until(()=>word('home','Artwork',p=>p.y>320),'The saved artwork project was not listed');
    await click(recent.x,recent.y);
    const before=await until(()=>capture('before'),'The seeded artwork was not painted');
    await click(before.cx,before.cy);
    await until(()=>word('selection-toolbar','Transform',()=>true,[
      Math.max(0,Math.round(before.cx)-110), Math.max(0,before.y-70),
      Math.round(before.cx)+430, before.b+95,
    ]),
      'Transform is missing from the selected-element toolbar');
    const move = async(x,y) => (await input({action:'move',point:{x,y},cursorProbe:true})).hoverCursor;
    const unselectedCursor = await move(before.cx,before.y-23);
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
    const rotateHover=await move(before.cx,before.y-23);
    assert.notDeepEqual(rotateHover,unselectedCursor,'Q did not activate Transform with a layer selected');
    const scaleHover=await move(before.r,before.b);
    const shearHover=await move(before.cx,before.y);
    assert.notDeepEqual(scaleHover,rotateHover,'Rotation and scale used the same cursor');
    assert.notDeepEqual(shearHover,rotateHover,'Rotation and shear used the same cursor');
    assert.notDeepEqual(scaleHover,shearHover,'Scale and shear used the same cursor');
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
    const radius=scaled.cy-scaled.y+23;
    const rotateDrag=await drag(scaled.cx,scaled.y-23,scaled.cx+radius,scaled.cy,{modifiers:['Shift'],cursorProbe:true});
    assert.deepEqual(rotateDrag.dragCursor,rotateDrag.hoverCursor,'Rotation lost its cursor during the drag');
    const rotated=await until(async()=>{
      const current=await capture('rotated');
      return current&&Math.abs(current.width-scaled.height)<7&&Math.abs(current.height-scaled.width)<7&&current;
    },'Dragging the round handle did not rotate the visible artwork');
    assert.ok(Math.abs(rotated.cx-scaled.cx)<4&&Math.abs(rotated.cy-scaled.cy)<4,'Rotation moved the centre');
    const shearDrag=await drag(rotated.r,rotated.cy,rotated.r,rotated.cy+35,{cursorProbe:true});
    assert.deepEqual(shearDrag.dragCursor,shearDrag.hoverCursor,'Shear lost its cursor during the drag');
    assert.notDeepEqual(shearDrag.hoverCursor,shearHover,'Shear cursor did not follow the rotated edge');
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
      const element=page.sizes.find(size=>size.id===layout)?.elements?.find(e=>e.id===layer);
      assert.ok(element?.style.artworkTransform?.length===6,'The affine change was not saved');
      assert.deepEqual(element.rect,{x:230,y:200,width:230,height:143},'Artwork transforms must not rewrite layout');
      const {versions}=await call('get_project_history',{projectId:workspace.project.id});
      assert.equal(versions.length,6,'One initial version and five committed edits, no canceled or preview steps');
      assert.deepEqual(versions.slice(0,5).map(version=>version.label),[
        'Redid a change','Undid a change','Transformed items','Transformed items','Transformed items',
      ]);
      assert.equal(new Set(versions.map(version=>version.id)).size,6);
      const restore=await call('restore_version',{version:versions[4].id});
      const affine=restore.project.pages[0].sizes.find(size=>size.id===layout)?.elements?.find(item=>item.id===layer)?.style.artworkTransform;
      assert.ok(affine?.[0]>1&&Math.abs(affine[1])<0.0001,'Restore scale without later rotation or shear');
      assert.equal((await call('get_project_history',{projectId:workspace.project.id})).versions.length,7,
        'Restoring an older version should keep the later versions');
    });
    console.log(JSON.stringify({website,selectionToolbar:true,qShortcut:true,cursors:true,before,scaled,rotated,sheared,undoRedo:true,saved:true}));
  }finally{
    await writeFile(join(folder,'editor.log'),log);
    if(editor.exitCode===null&&editor.signalCode===null)editor.kill('SIGTERM');
  }
}
