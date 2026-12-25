// Actual local Website export of the same ordinary authored runtime controls.
// Pointer metadata is deliberately omitted: this is a browser input oracle,
// with no paid generated behavior and no remote form submission.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdtemp,mkdir,readdir,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {setTimeout as delay} from 'node:timers/promises';
import {playFixture} from './gpui-play-runtime.mjs';
import {withExport} from './responsive-browser.mjs';
const binary=process.env.DESEGNOS_NATIVE_BINARY;if(!binary)throw Error('Use the exact isolated native launcher');
const scratch=await mkdtemp(join(tmpdir(),'des312-browser-'));const dest=join(scratch,'export');await mkdir(dest);
const env={...process.env,DESEGNOS_DATA_DIR:scratch};delete env.DISPLAY;delete env.WAYLAND_DISPLAY;delete env.WAYLAND_SOCKET;
const child=spawn(binary,['--gpui-backend'],{env,stdio:['pipe','pipe','inherit']});let id=0;
const requests=new Map();createInterface({input:child.stdout}).on('line',l=>{const r=JSON.parse(l),q=requests.get(r.id);if(q){requests.delete(r.id);r.error?q.reject(r.error):q.resolve(r.value);}});
const call=(command,args={})=>new Promise((resolve,reject)=>{let n=++id;requests.set(n,{resolve,reject});child.stdin.write(JSON.stringify({id:n,command,args})+'\n');});
try{
 let {project}=await call('new_untitled_project',{template:'website',appearance:'light'});
 const p=project.pages[0],size=p.sizes[0];
 ({project}=await call('edit_project',{revision:project.revision,command:{type:'set_layout_code',page_id:p.id,size_id:size.id,code:playFixture.code}}));
 let saved=await call('save_untitled_project',{path:join(scratch,'play.desegnos'),name:'Play browser'});
 project=saved.project??(await call('get_workspace')).project;
 const base=project.pages;
 let result=await call('prepare_export',{projectId:project.id,revision:project.revision,pageIds:[],preview:false,destination:dest,buildBehaviours:false});
 if(result.status==='prepared'){await call('start_export',{jobId:result.jobId});for(let i=0;i<80;i++){result=await call('get_export_job',{projectId:project.id});if(!['prepared','running','queued'].includes(result?.status))break;await delay(100)}}
 assert.equal(result.status,'ready');assert.deepEqual((await call('get_workspace')).project.pages,base);
 const entry=(await readdir(dest,{recursive:true})).find(f=>f.endsWith('/index.html')||f==='index.html');assert.ok(entry);
 const folder=join(scratch,'browser-proof');await mkdir(folder);
 await withExport(folder,join(dest,entry),{allowScripts:true},async({call,evaluate,local})=>{
   await call('Page.enable');await call('Page.setBypassCSP',{enabled:true});
   await call('Emulation.setDeviceMetricsOverride',{width:1440,height:900,deviceScaleFactor:1,mobile:false});
   await call('Page.navigate',{url:local.url+'/index.html'});
   const scope=expr=>evaluate(`(()=>{const f=[...document.querySelectorAll('iframe.desegnos-layout')].find(x=>x.offsetWidth),d=f?f.contentDocument:document,w=d?.defaultView;if(!d?.getElementById('counter'))return null;const fr=f?.getBoundingClientRect()??{x:0,y:0};${expr}})()`);
   const snap=()=>scope(`return {counter:d.getElementById('counter').dataset.count??'0',colour:w.getComputedStyle(d.getElementById('counter')).backgroundColor,external:w.getComputedStyle(d.getElementById('external')).backgroundColor,value:d.getElementById('field').value,status:w.getComputedStyle(d.getElementById('status')).backgroundColor,scroll:d.getElementById('scroll').scrollTop,active:d.activeElement?.id}`);
   const point=async(id)=>scope(`const e=d.getElementById(${JSON.stringify(id)}),r=e.getBoundingClientRect();return{x:fr.x+r.x+r.width/2,y:fr.y+r.y+r.height/2};`);
   let before;for(let i=0;i<60&&!before;i++){before=await snap();if(!before)await delay(80)}assert.ok(before);
   const click=async(id)=>{let p=await point(id);for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,...p,button:'left',clickCount:1});};
   await click('counter');await click('counter');await click('counter');
   assert.equal((await snap()).counter,'3');assert.equal((await snap()).colour,'rgb(35, 102, 194)');
   await click('external');assert.equal((await snap()).external,'rgb(28, 206, 136)');
   await click('field');await call('Input.insertText',{text:'acde'});
   for(const [key,code] of [['Backspace',8],['Tab',9],['Enter',13]]){
     await call('Input.dispatchKeyEvent',{type:'rawKeyDown',key,windowsVirtualKeyCode:code,nativeVirtualKeyCode:code});
     if(key==='Enter')await call('Input.dispatchKeyEvent',{type:'char',text:'\r',key,windowsVirtualKeyCode:code,nativeVirtualKeyCode:code});
     await call('Input.dispatchKeyEvent',{type:'keyUp',key,windowsVirtualKeyCode:code,nativeVirtualKeyCode:code});
   }
   await delay(100);let form=await snap();assert.equal(form.value,'acd');assert.equal(form.status,'rgb(57, 174, 114)');
   const q=await point('scroll');await call('Input.dispatchMouseEvent',{type:'mouseWheel',...q,deltaX:0,deltaY:240});
   await delay(300);const after=await snap();assert.ok(after.scroll>100);
   await click('cancelLink');assert.equal((await snap()).counter,'3');
   await writeFile(join(folder,'ordinary-runtime.json'),JSON.stringify({before,after,form},null,2));
   const png=await call('Page.captureScreenshot',{format:'png',fromSurface:true});
   await writeFile(join(folder,'ordinary-runtime.png'),Buffer.from(png.data,'base64'));
 });
 console.log('Native actual Website export physical counter=3, form exact acd, external handler, scroll and canceled navigation pass',scratch);
}finally{child.stdin.end(JSON.stringify({id:++id,command:'__quit'})+'\n');}
