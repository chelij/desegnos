import assert from 'node:assert/strict';
import {spawn,execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {createHash,randomUUID} from 'node:crypto';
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
const transformedParent=process.argv.includes('--transformed-parent');
const refuseRestyle=process.argv.includes('--reject-restyle');
const hasParent=transformedParent||refuseRestyle;
const pictureAsset=process.argv.includes('--picture-asset');
assert.ok(!(transformedParent&&refuseRestyle),'Choose one fixture variant');
if(!process.argv.includes('--isolated')){
  const folder=await mkdtemp(join(root,'test-results/gpui-document-alt-copy-'));
  const before=await desktopState();
  const env=xvfbEnvironment({...process.env,EVIDENCE:folder,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',
    DESEGNOS_DATA_DIR:join(folder,'app-data'),LIBGL_ALWAYS_SOFTWARE:'1',WEBKIT_DISABLE_DMABUF_RENDERER:'1'});
  await mkdir(env.DESEGNOS_DATA_DIR);
  await createPrivateXdg(folder,env);
  const group=spawn(resolveXvfbRun(),['-d','-s','-screen 0 1600x1100x24',resolveDbusRunSession(),'--',
    'node',self,'--isolated',...(transformedParent?['--transformed-parent']:[]),...(refuseRestyle?['--reject-restyle']:[]),...(pictureAsset?['--picture-asset']:[])],{cwd:root,env,stdio:'inherit',detached:true});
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
  const wrapper=randomUUID();
  const redSvg='<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="#d72052"/></svg>';
  const pictureUri='data:image/svg+xml;base64,'+Buffer.from(redSvg).toString('base64');
  const checksum=createHash('sha256').update(pictureUri).digest().subarray(0,16);
  checksum[6]=(checksum[6]&0x0f)|0x80; checksum[8]=(checksum[8]&0x3f)|0x80;
  const hex=checksum.toString('hex');
  const pictureId=hex.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/,'$1-$2-$3-$4-$5');
  const picturePath='assets/'+hex+'.svg';
  let layout,originalCss;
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
    let {project}=await call('new_untitled_project',{template:'website',appearance:'light'});
    const page=project.pages[0].id;
    layout=project.pages[0].sizes[0].id;
    async function edit(command){
      ({project}=await call('edit_project',{revision:project.revision,command}));
    }
    const rect={x:230,y:200,width:230,height:143};
    const cssSelector=hasParent?'main>div':'body>div';
    originalCss=`body{margin:0;background:#fff}${transformedParent?'main{position:relative;transform:rotate(12deg);transform-origin:0 0}':''}${cssSelector}{position:absolute;left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px;background:#d72052;transform:translate(9px,6px);transform-origin:18% 72%}`;
    if(pictureAsset) originalCss=originalCss.replace('background:#d72052;','');
    const imageStyle=pictureAsset?` style="background:url('${picturePath}') center / cover"`:'';
    const artwork=`<div data-d="${layer}"${imageStyle}></div>`;
    const body=hasParent?`<main data-d="${wrapper}">${artwork}</main>`:artwork;
    let clip='';
    if(transformedParent){
      clip=`<svg data-d-vector-clip="${layer}" aria-hidden="true" width="0" height="0" style="position:absolute;pointer-events:none"><defs><clipPath id="d-clip-${layer}" clipPathUnits="objectBoundingBox"><path d="M 0.02 0.10 L 0.90 0.05 L 0.95 0.94 L 0.07 0.95 Z"/></clipPath></defs></svg>`;
      originalCss+=`
/* desegnos:vector-clip ${layer} */
[data-d="${layer}"],[data-desegnos-id="${layer}"]{clip-path:url(#d-clip-${layer})!important;}
`;
    }
    if(refuseRestyle)originalCss+='main>div:first-child{border-radius:25px}';
    const html=`<!doctype html><html><body>${body}${clip}</body></html>`;
    if(pictureAsset){
      const empty='<!doctype html><html><body></body></html>';
      await edit({type:'set_layout_code',page_id:page,size_id:layout,code:{html:empty,css:'',js:''}});
      await edit({type:'restore_authored_cut',page_id:page,size_id:layout,html:{expected:empty,text:html},
        css:{expected:'',text:originalCss},insertions:[],pictures:{[pictureId]:pictureUri}});
    }else{
      await edit({type:'set_layout_code',page_id:page,size_id:layout,code:{html,css:originalCss,js:''}});
    }
    assert.equal((await call('save_untitled_project',{name:'Artwork Fixture',path})).status,'saved');
  });

  const editor=spawn(join(root,'target/debug/desegnos'),[],{cwd:root,
    env:{...process.env,WAYLAND_DISPLAY:'unused-test-wayland',DESEGNOS_NATIVE_WAYLAND:'0'},stdio:['ignore','pipe','pipe']});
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
  async function capture(name, all=false) {
    const screenshot=join(folder,name+'.png');
    const p=await exec('python3',['-c',`
from PIL import ImageGrab,Image
import json,os,sys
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
print(json.dumps(sorted(groups)))
`,screenshot]);
    const boxes=JSON.parse(p.stdout).map(([x,y,r,b,pixels])=>({
      x,y,r,b,pixels,width:r-x,height:b-y,cx:(x+r)/2,cy:(y+b)/2,
    }));
    return all?boxes:boxes[0]??null;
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
    let before=await until(()=>capture('before'),'The seeded artwork was not painted');
    if (before.width<140) {
      // Leave enough pixels to measure the displacements of both painted bounds.
      await input({action:'wheel',point:{x:before.cx,y:before.cy},count:6,direction:'up',modifiers:['Control']});
      before=await until(async()=>{
        const view=await capture('website-zoomed');
        return view?.width>=140&&view;
      },'The website fixture did not reach the gesture test scale');
    }

    const isRed = c => c && c[0] > 170 && c[1] < 90 && c[2] > 64 && c[2] < 117;
    const origin={x:Math.round(before.cx),y:Math.round(before.cy)};
    const target={x:Math.round(before.cx+before.width+44),y:Math.round(before.cy+32)};
    const paint=[origin,target];
    if(pictureAsset && !hasParent){
      await click(origin.x,origin.y);
      await wait(250);
      await key('C',['Control']);
      await key('Delete');
      await until(async()=>!(await capture('picture-deleted')),'Delete did not remove the only rendered picture');
      await key('V',['Control']);
      await until(()=>capture('picture-pasted'),'Paste did not restore the picture bytes after Delete');
      await key('Z',['Control']);
      await until(async()=>!(await capture('picture-paste-undo')),'One Undo did not remove the pasted image');
      await key('Z',['Control']);
      await until(async()=>{
        const restored=await capture('picture-delete-undo');
        return restored && Math.max(Math.abs(before.x-restored.x),Math.abs(before.y-restored.y))<=1;
      },'Undo Delete did not restore the original picture at its exact position');
    }
    await input({action:'click',point:origin,modifiers:['Alt']});
    const cancelled=await input({action:'drag',from:origin,to:target,modifiers:['Alt','Control'],
        cancelDrag:true,hold:650,mouseReleasePixels:paint});
    assert.equal(isRed(cancelled.beforeRelease[0]),true,'Escape moved the original');
    assert.equal(isRed(cancelled.beforeRelease[1]),false,'Escape retained the preview copy');
    const released=await input({action:'drag',from:origin,to:target,modifiers:['Alt','Control'],
        hold:1400,mouseReleasePixels:paint});
    if(refuseRestyle){
      assert.ok([released.beforeRelease,...released.afterRelease].every(([source,copy])=>isRed(source)&&!isRed(copy)),
        'A structural selector must never silently restyle a provisional or committed copy');
    }else{
      assert.ok(released.beforeRelease.every(isRed),'Both source and copy must be visible while held');
      assert.ok(released.afterRelease.every(frame=>frame.every(isRed)),'Neither layer may flash away on release');
      const both=await until(async()=>{
        const all=await capture('both-after-release',true);
        return all.length===2&&all;
      },'Releasing the drag should leave exactly two painted shapes');
      // Picture rasterization can change the antialiased edges by a pixel
      // after restoring the source. Compare centers to measure translation.
      assert.ok(
        Math.max(Math.abs(both[0].cx-before.cx),Math.abs(both[0].cy-before.cy))<=1,
        `Alt-drag moved the original center from (${before.cx},${before.cy}) to (${both[0].cx},${both[0].cy})`,
      );
      assert.ok(
        Math.hypot(both[1].cx-before.cx-(target.x-origin.x),both[1].cy-before.cy-(target.y-origin.y))<=2,
        `The copy missed the pointer delta; artwork bounds: ${JSON.stringify({before,both,origin,target})}`,
      );
      await key('Z',['Control']);
      await wait(350);
      const undone=await input({action:'drag',from:origin,to:origin,modifiers:['Alt'],hold:350,mouseReleasePixels:paint});
      assert.ok(isRed(undone.beforeRelease[0])&&!isRed(undone.beforeRelease[1]),'One Undo must remove only the copy');
      await key('Z',['Control','Shift']);
      await wait(350);
      const redone=await input({action:'drag',from:origin,to:origin,modifiers:['Alt'],hold:350,mouseReleasePixels:paint});
      assert.ok(redone.beforeRelease.every(isRed),'One Redo must restore the copy');
    }
    await key('S',['Control']);
    await wait(800);
    await input({action:'close'});
    assert.equal(await childExit(editor),0);
    await host(async call=>{
      const {project}=await call('open_recent_project',{path});
      const saved=project.pages[0].sizes.find(size=>size.id===layout);
      assert.deepEqual(saved.elements??[],[]);
      assert.equal([...saved.code.html.matchAll(/data-d="([^"]+)"/g)].length,(hasParent?2:1)+(refuseRestyle?0:1));
      assert.ok(saved.code.html.includes(layer) && saved.code.css.includes(originalCss));
      if(refuseRestyle)assert.equal(saved.code.css,originalCss,'Refusing a copy must not write CSS');
      else {
        assert.match(saved.code.css,/translate:\s*-?\d+(?:\.\d+)?px -?\d+(?:\.\d+)?px/);
        assert.ok(!saved.code.css.includes(`desegnos-position:${layer}`),'The original must keep its authored placement');
      }
      if(pictureAsset){
        const preview=await call('prepare_export',{projectId:project.id,revision:project.revision,pageIds:[project.pages[0].id],preview:true});
        assert.equal(preview.status,'ready');
        const asset=await fetch(new URL(picturePath,preview.result.previewUrl));
        assert.equal(asset.status,200);
        assert.equal(await asset.text(),redSvg);
        await call('close_preview');
      }
      if(transformedParent){
        const clips=[...saved.code.html.matchAll(/<clipPath id="(d-clip-[^"]+)"[^>]*>/g)];
        assert.equal(clips.length,2,'The source and copy must have separately scoped vector clips');
        assert.notEqual(clips[0][1],clips[1][1]);
        assert.ok(clips.every(([,id])=>saved.code.css.includes(`url(#${id})`)));
      }
    });
    console.log(JSON.stringify({altCopy:true,transformedParent,refuseRestyle,pictureAsset,cancel:true,saved:true}));
  }finally{
    await writeFile(join(folder,'editor.log'),log);
    if(editor.exitCode===null&&editor.signalCode===null)editor.kill('SIGTERM');
  }
}
