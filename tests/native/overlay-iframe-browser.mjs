// Actual native Website export -> physical Chromium keys. No provider,
// external site, live editor, or mocking the generated overlay runtime.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {spawn} from 'node:child_process';
import {createInterface} from 'node:readline';
import {mkdir,mkdtemp,readdir} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';

const root=resolve(import.meta.dirname,'../..'),folder=await mkdtemp(join(tmpdir(),'des-overlay-iframe-'));
const env={...process.env,DESEGNOS_DATA_DIR:join(folder,'app-data')};
for(const key of ['DISPLAY','WAYLAND_DISPLAY','WAYLAND_SOCKET','XAUTHORITY','DBUS_SESSION_BUS_ADDRESS'])delete env[key];
await mkdir(env.DESEGNOS_DATA_DIR);
const child=spawn(join(root,'target/debug/desegnos'),['--gpui-backend'],{env,stdio:['pipe','pipe','inherit']});
let serial=0;const pending=new Map();
createInterface({input:child.stdout}).on('line',line=>{
  let reply;try{reply=JSON.parse(line)}catch{return}
  const p=pending.get(reply.id);if(p){pending.delete(reply.id);reply.error?p.reject(reply.error):p.resolve(reply.value);}
});
child.on('exit',code=>{for(const p of pending.values())p.reject(Error('Backend exited '+code));pending.clear();});
const call=(command,args={})=>new Promise((resolve,reject)=>{const id=++serial;pending.set(id,{resolve,reject});child.stdin.write(JSON.stringify({id,command,args})+'\n')});
const ids=Object.fromEntries(['trigger','frame','close','inner-trigger','nested','nested-close'].map(n=>[n,randomUUID()]));
const attr=(id,kind='box')=>`data-d="${ids[id]}" data-d-kind="${kind}" data-d-name="${id}"`;
const escape=s=>s.replaceAll('&','&amp;').replaceAll('"','&quot;');
const inner='<html><body style="margin:0"><button id="inside-first">Inner first</button><input id="inside-last"></body></html>';
const close=`<button id="last" ${attr('close','button')}>Close</button>`;
const modal=`<section id="modal" ${attr('frame')}><button id="first">First</button><button id="inner-trigger" ${attr('inner-trigger','button')}>Nested modal</button><iframe id="child" srcdoc="${escape(inner)}"></iframe><iframe id="isolated" sandbox="" title="Authored opaque frame" tabindex="3" srcdoc="<button>Isolated frame</button>"></iframe>${close}<section id="nested" ${attr('nested')}><button id="nested-first">Nested first</button><iframe id="nested-child" srcdoc="${escape(inner)}"></iframe><button id="nested-last" ${attr('nested-close','button')}>Nested last</button></section></section>`;
const html=`<!doctype html><html><head><meta charset="utf-8"></head><body><button id="trigger" ${attr('trigger','button')}>Open</button><button id="background">Background</button><iframe id="outside-frame" srcdoc="${escape(inner)}" style="display:block;width:220px;height:80px;margin:20px"></iframe>${modal}</body></html>`;
const css='body{margin:0;background:#eee} #trigger{margin:20px} #modal{width:420px;height:400px;background:#cee;display:flex;flex-direction:column;gap:6px;padding:10px;box-sizing:border-box;} #nested{width:220px;height:180px;background:tomato;} #modal iframe{width:100%;height:60px;flex:none;}';
const js='window.authoredMarker=true;';
let project,page,size;
const setCode=async html=>{
  const state=await call('get_workspace');project=state.project;
  ({project}=await call('edit_project',{revision:project.revision,command:{type:'set_layout_code',page_id:page.id,size_id:size.id,code:{html,css,js}}}));
};
const addPointer=async(from,to,close)=>{
  ({project}=await call('edit_project',{revision:project.revision,command:{type:'add_pointer',pointer:{
    id:randomUUID(),from:{kind:'element',pageId:page.id,sizeId:size.id,elementId:ids[from]},
    to:{kind:'element',pageId:page.id,sizeId:size.id,elementId:ids[to]},comment:'',kind:'change',
    play:{kind:'openOverlay',settings:{placement:'center',dim:true,close:ids[close],owned:true,previousKind:'reference'}}
  }}}));
};
const exportSite=async label=>{
  const state=await call('get_workspace');project=state.project;
  const destination=join(folder,label);await mkdir(destination);
  let result=await call('prepare_export',{projectId:project.id,revision:project.revision,pageIds:[],preview:false,destination,buildBehaviours:false});
  if(result.status==='prepared'){await call('start_export',{jobId:result.jobId});for(let i=0;i<100;i++){result=await call('get_export_job',{projectId:project.id});if(!['prepared','running','queued'].includes(result?.status))break;await delay(100);}}
  assert.equal(result.status,'ready',JSON.stringify(result));assert.equal(result.provider,null,'built-in action must not invoke a provider');
  const files=await readdir(destination,{recursive:true});
  const entry=files.find(f=>f.endsWith(`index.desegnos-layout-${size.id.replaceAll('-','')}.html`))??files.find(f=>f.endsWith('/index.html'));
  assert.ok(entry);return {entry:join(destination,entry),files};
};
async function browser(entry,run){
 await withExport(folder,entry,{allowScripts:true},async({call,evaluate,local})=>{
  await call('Emulation.setDeviceMetricsOverride',{width:800,height:600,deviceScaleFactor:1,mobile:false});
  await call('Page.navigate',{url:local.url+'/'+entry.split('/').pop()});
  const until=async(expression)=>{for(let i=0;i<80;i++){if(await evaluate(expression))return;await delay(50)}throw Error('Timed out: '+expression)};
  await until('window.authoredMarker===true');
  const focus=()=>evaluate(`(()=>{const path=[];let d=document;while(d){let a=d.activeElement;path.push(a?.id||a?.tagName);if(a?.localName!=='iframe')break;try{d=a.contentDocument}catch{break}}return path})()`);
  const mouse=async(x,y)=>{for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,x,y,button:'left',clickCount:1});await delay(70)};
  const click=async id=>{const p=await evaluate(`(()=>{let r=document.getElementById('${id}').getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()`);await mouse(...p)};
  const key=async(key,modifiers=0)=>{for(const type of ['keyDown','keyUp'])await call('Input.dispatchKeyEvent',{type,key,code:key,windowsVirtualKeyCode:key==='Tab'?9:key==='Escape'?27:13,modifiers});await delay(70);return focus()};
  const expect=async(k,path,mods=0)=>assert.deepEqual(await key(k,mods),path,`${k} ${mods}`);
  const isOpen=id=>evaluate(`document.getElementById('${id}')?.matches(':popover-open')||false`);
  const clickFrame=async(frame,control)=>{
    await evaluate(`document.getElementById('${frame}').scrollIntoView({block:'nearest'})`);
    const p=await evaluate(`(()=>{let f=document.getElementById('${frame}'),r=f.getBoundingClientRect(),b=f.contentDocument.getElementById('${control}').getBoundingClientRect();return [r.x+b.x+b.width/2,r.y+b.y+b.height/2]})()`);await mouse(...p);
  };
  await run({evaluate,until,focus,click,clickFrame,key,expect,isOpen,mouse});
 });
}
try{
 ({project}=await call('new_untitled_project',{template:'website',appearance:'light'}));page=project.pages[0];size=page.sizes[0];
 await setCode(html);await addPointer('trigger','frame','close');await addPointer('inner-trigger','nested','nested-close');
 const saved=await call('save_untitled_project',{name:'Overlay iframe test',path:join(folder,'overlay-iframe.desegnos')});project=saved.project??(await call('get_workspace')).project;
 const out=await exportSite('initial');
 await browser(out.entry,async({evaluate,until,focus,click,clickFrame,expect,isOpen,key})=>{
  await until("document.getElementById('modal')?.hasAttribute('popover')");
  assert.equal(await isOpen('modal'),false);await click('trigger');assert.deepEqual(await focus(),['first']);
  assert.equal(await evaluate("document.getElementById('isolated').inert"),true);
  assert.equal(await evaluate("getComputedStyle(document.getElementById('isolated')).pointerEvents"),'none');
  await expect('Tab',['inner-trigger']);await expect('Tab',['child','inside-first']);await expect('Tab',['child','inside-last']);await expect('Tab',['last']);await expect('Tab',['first']);
  await expect('Tab',['last'],8);await expect('Tab',['child','inside-last'],8);await expect('Tab',['child','inside-first'],8);await expect('Tab',['inner-trigger'],8);
  await clickFrame('child','inside-first');await expect('Escape',['trigger']);assert.equal(await isOpen('modal'),false);
  assert.equal(await evaluate("document.getElementById('isolated').getAttribute('tabindex')"),'3');
  assert.equal(await evaluate("document.getElementById('isolated').inert"),false);
  // Closed modal must not attach a key handler to an unrelated local frame.
  await evaluate("document.getElementById('outside-frame').contentDocument.addEventListener('keydown',e=>{if(e.key==='Escape')document.body.dataset.outsideEsc='yes'})");
  await clickFrame('outside-frame','inside-first');await key('Escape');assert.equal(await evaluate("document.body.dataset.outsideEsc"),'yes');
  await click('trigger');await click('inner-trigger');assert.deepEqual(await focus(),['nested-first']);
  await expect('Tab',['nested-child','inside-first']);await expect('Tab',['nested-child','inside-last']);await expect('Tab',['nested-last']);await expect('Tab',['nested-first']);
  await expect('Tab',['nested-last'],8);await expect('Tab',['nested-child','inside-last'],8);await expect('Escape',['inner-trigger']);
  assert.equal(await isOpen('modal'),true);assert.equal(await isOpen('nested'),false);
  // A real dynamic same-origin context, with another browsing context inside.
  await evaluate(`(()=>{const f=document.createElement('iframe');f.id='dynamic';f.srcdoc='<html><body><button id="dynamic-first">Dynamic first</button><iframe id="deep" srcdoc="<input id=deep-input>"></iframe><button id="dynamic-last">Dynamic last</button></body></html>';f.style.height='90px';document.getElementById('modal').insertBefore(f,document.getElementById('last'));})()`);
  await until("!!document.getElementById('dynamic').contentDocument?.getElementById('deep')?.contentDocument?.getElementById('deep-input')");
  await clickFrame('dynamic','dynamic-first');await expect('Tab',['dynamic','deep','deep-input']);await expect('Tab',['dynamic','dynamic-last']);await expect('Tab',['last']);await expect('Tab',['dynamic','dynamic-last'],8);await expect('Tab',['dynamic','deep','deep-input'],8);
  // Replace a focused child Document, not just an element inside it.
  await evaluate("document.getElementById('dynamic').srcdoc='<html><body><button id=new-first>New child</button><input id=new-last></body></html>'");
  await until("!!document.getElementById('dynamic').contentDocument?.getElementById('new-first')");
  await clickFrame('dynamic','new-first');await expect('Tab',['dynamic','new-last']);await expect('Tab',['last']);await expect('Tab',['dynamic','new-last'],8);
  await evaluate("document.getElementById('dynamic').remove()");await delay(100);assert.deepEqual(await focus(),['first']);await expect('Escape',['trigger']);
  await click('trigger');await clickFrame('child','inside-last');await expect('Escape',['trigger']);assert.equal(await isOpen('modal'),false);
 });
 // Missing close target never disables the built-in backdrop/Escape routes.
 await setCode(html.replace(close,''));const missing=await exportSite('missing-close');
 await browser(missing.entry,async({until,click,clickFrame,expect,isOpen,mouse})=>{
  await until("document.getElementById('modal')?.hasAttribute('popover')");await click('trigger');assert.equal(await isOpen('modal'),true);
  await clickFrame('child','inside-first');await expect('Escape',['trigger']);
  await click('trigger');await mouse(5,500);assert.equal(await isOpen('modal'),false);
 });
 // A deleted frame cannot retarget another layout's matching identifier.
 await setCode(html.replace(modal,''));const broken=await exportSite('deleted-target');
 assert.ok(!broken.files.some(f=>f.endsWith('.desegnos-overlays.js')));
 await browser(broken.entry,async({evaluate,click})=>{
  await click('trigger');assert.equal(await evaluate("!!document.querySelector('[data-d-overlay-active]')"),false);
 });
 console.log('Actual native saved/exported overlay with same-origin iframe physical navigation, opaque guard, nested/dynamic/replacement/removal, missing close/deleted target: PASS',folder);
}finally{child.stdin.end(JSON.stringify({id:++serial,command:'__quit'})+'\n');}
