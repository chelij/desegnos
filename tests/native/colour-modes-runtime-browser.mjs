// Actual compiled Website output, isolated local Chromium, physical click.
// Inline handler execution is enabled in this synthetic local harness only.
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {mkdir,writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';
const [base,folder]=process.argv.slice(2),token='--colour-00000000-0000-0000-0000-000000007364';
const all={};
await mkdir(folder,{recursive:true});
for(const mode of ['inline','external','dynamic','inline-dark','inert','url-src','url-base64','url-href']){
 const runFolder=join(folder,mode);await mkdir(runFolder,{recursive:true});
 await withExport(runFolder,join(base,mode,'index.html'),{allowScripts:true},async({call,evaluate,local})=>{
  await call('Page.enable');await call('Page.setBypassCSP',{enabled:true});
  await call('Emulation.setDeviceMetricsOverride',{width:900,height:660,deviceScaleFactor:1,mobile:false});
  if(mode==='inline-dark')await call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'dark'}]});
  await call('Page.navigate',{url:local.url+'/index.html'});
  const read=()=>evaluate(`(()=>{const f=[...document.querySelectorAll('iframe.desegnos-layout')].find(x=>x.offsetWidth),d=f?f.contentDocument:document,w=d?.defaultView,e=d?.getElementById('target');if(!e||d.readyState!=='complete')return null;const r=e.getBoundingClientRect(),fr=f?.getBoundingClientRect()??{x:0,y:0};return {value:w.getComputedStyle(d.documentElement).getPropertyValue('${token}').trim(),paint:w.getComputedStyle(e).backgroundColor,x:r.x+fr.x+r.width/2,y:r.y+fr.y+r.height/2};})()`);
  let before;for(let i=0;i<80&&!before;i++){const r=await read();if(r?.paint==='rgb(170, 68, 136)')before=r;if(!before)await delay(60)}
  assert.ok(before);assert.equal(before.value,mode==='inert'?'':mode==='inline-dark'?'#2356c2':'#39ae72');
  assert.equal(before.paint,'rgb(170, 68, 136)');
  for(const type of ['mousePressed','mouseReleased'])await call('Input.dispatchMouseEvent',{type,x:before.x,y:before.y,button:'left',clickCount:1});
  await delay(180);let after=await read();
  assert.equal(after.paint,mode==='inert'?'rgb(170, 68, 136)':mode==='inline-dark'?'rgb(35, 86, 194)':'rgb(57, 174, 114)');
  all[mode]={before,after};const png=await call('Page.captureScreenshot',{format:'png',fromSurface:true});await writeFile(join(folder,mode+'.png'),Buffer.from(png.data,'base64'));
 });
}
await writeFile(join(folder,'actual-runtime.json'),JSON.stringify(all,null,2));
console.log('Actual Website runtime colour inline, external, dynamic, Dark and inert control passed');
