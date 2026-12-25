// Actual export snapshots from the core variant lifecycle; verify no local
// selector or earlier author layer suppresses the ordinary project default.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {mkdir,writeFile,readFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';
const [base,folder]=process.argv.slice(2);const all={};const pin=JSON.parse(await readFile(join(base,'pins.json'),'utf8')).surface;
await mkdir(folder,{recursive:true});
for(const snapshot of ['initial','removed','removal-undone']){
 await mkdir(join(folder,snapshot),{recursive:true});
 await withExport(join(folder,snapshot),join(base,snapshot,'index.html'),{allowScripts:true},async({call,evaluate,local})=>{
  const read=()=>evaluate(`(()=>{const f=[...document.querySelectorAll('iframe.desegnos-layout')].find(x=>x.offsetWidth),d=f?f.contentDocument:document,w=d?.defaultView;
  if(!d?.querySelector('#surface'))return null;const c=id=>w.getComputedStyle(d.getElementById(id));return {surface:c('surface').backgroundColor,alias:c('alias').backgroundColor,local:c('local').backgroundColor,head:c('head-override').backgroundColor,dark:c('dark-child').backgroundColor,light:c('light-child').backgroundColor,gradient:c('gradient').backgroundImage,fill:c('path').fill,path:d.location.pathname};})()`);
  for(const width of [900,390])for(const mode of ['light','dark']){
   await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:mode}]});
   await call('Emulation.setDeviceMetricsOverride',{width,height:650,deviceScaleFactor:1,mobile:false});
   await call('Page.navigate',{url:local.url+'/index.html'});
   let s;for(let i=0;i<80&&!s;i++){s=await read();if(!s)await delay(60)}
   assert.ok(s,snapshot+' did not load');
   const light='rgb(245, 34, 99)',dark='rgba(40, 107, 217, 0.5)',expanded=snapshot==='removal-undone';
   assert.equal(s.surface,expanded&&mode==='dark'?dark:light);
   assert.equal(s.alias,s.surface);assert.equal(s.local,'rgb(55, 195, 70)');assert.equal(s.head,'rgb(170, 68, 136)');
   assert.equal(s.light,light);assert.equal(s.dark,expanded?dark:light);assert.equal(s.fill,s.surface);
   assert.ok(s.gradient.includes(s.surface),JSON.stringify(s));all[snapshot+'-'+width+'-'+mode]=s;
   const image=await call('Page.captureScreenshot',{format:'png',fromSurface:true});await writeFile(join(folder,snapshot+'-'+width+'-'+mode+'.png'),Buffer.from(image.data,'base64'));
  }
  // The earlier authored-head layer must still win on :root, not merely
  // override an inherited value on a separate child.
  await evaluate(`(()=>{const f=[...document.querySelectorAll('iframe.desegnos-layout')].find(x=>x.offsetWidth),d=f?f.contentDocument:document;const style=[...d.querySelectorAll('style')].find(x=>x.textContent.includes('authored-head'));style.textContent+='@layer authored-head{:root{--colour-${pin}:#aa4488}}';return true})()`);
  assert.equal((await read()).surface,'rgb(170, 68, 136)','earlier authored root layer wins');
 });
}
await writeFile(join(folder,'actual-colour-modes.json'),JSON.stringify(all,null,2));
console.log('12 actual compiled initial/remove/Undo Website colour cases passed (responsive, explicit scopes, local and inline author).');
