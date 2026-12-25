// Actual compiled before/after Website for an unused dual token; CSS paint,
// generated pseudo text, literal DOM and inert JavaScript must remain exact.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {mkdir,writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';
const [base,folder]=process.argv.slice(2),token='--colour-00000000-0000-0000-0000-000000007383';
await mkdir(folder,{recursive:true});
const snapshots={};
for(const phase of ['before','after']){
 const run=join(folder,phase);await mkdir(run,{recursive:true});
 await withExport(run,join(base,phase,'index.html'),{allowScripts:true},async({local,call,evaluate})=>{
  await call('Page.enable');await call('Page.setBypassCSP',{enabled:true});
  for(const mode of ['light','dark']){
   await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:mode}]});
   await call('Emulation.setDeviceMetricsOverride',{width:900,height:660,deviceScaleFactor:1,mobile:false});
   await call('Page.navigate',{url:local.url+'/index.html'});
   let result;for(let i=0;i<80&&!result;i++){
    result=await evaluate(`(()=>{const d=document,w=d.defaultView,p=d.querySelector('p'),keep=d.querySelector('div[style]');if(!p||!keep||d.readyState!=='complete'||!w.fixtureText)return null;let c=e=>w.getComputedStyle(e);return{property:c(d.documentElement).getPropertyValue('${token}').trim(),text:p.textContent,pseudo:w.getComputedStyle(p,'::after').content,title:p.title,metadata:p.dataset.note,literal:w.fixtureText,alias:w.fixtureAlias,data:d.querySelector('script[type="application/json"]')?.textContent,other:c(keep).color,rect:[p.getBoundingClientRect().x,p.getBoundingClientRect().y,p.getBoundingClientRect().width,p.getBoundingClientRect().height]}})()`);
    if(!result)await delay(60);
   }
   assert.ok(result);assert.equal(result.property,phase==='after'?'':mode==='dark'?'#2356c2':'#de684b');
   assert.equal(result.other,'rgb(18, 52, 86)');
   const {property,...unchanged}=result;
   const button=await evaluate(`(()=>{const e=document.querySelector('button'),r=e.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);
   for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,x:button.x,y:button.y,button:'left',clickCount:1});
   await delay(100);unchanged.handler=await evaluate("getComputedStyle(document.querySelector('button')).opacity");
   assert.equal(unchanged.handler,'0.5','unrelated inline event still executable before/after');
   snapshots[phase+'-'+mode]=unchanged;
   const png=await call('Page.captureScreenshot',{format:'png',fromSurface:true});await writeFile(join(folder,phase+'-'+mode+'.png'),Buffer.from(png.data,'base64'));
  }
 });
}
assert.deepEqual(snapshots['before-light'],snapshots['after-light']);assert.deepEqual(snapshots['before-dark'],snapshots['after-dark']);
await writeFile(join(folder,'actual-inert-website.json'),JSON.stringify(snapshots,null,2));
console.log('Actual dual Website before/after inert-source delete preserves visible/pseudo CSS and JS literal across both OS modes');
