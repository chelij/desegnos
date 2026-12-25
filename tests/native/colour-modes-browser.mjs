// Real compiled output, private loopback Chromium. Generate with
// DES295_EXPORT_DIR=<dir> cargo test -p desegnos-core --test export colour_modes_preserve_canonical_pins
import assert from 'node:assert/strict';
import {join} from 'node:path';
import {mkdir,writeFile} from 'node:fs/promises';
import {execFileSync} from 'node:child_process';
import {setTimeout as delay} from 'node:timers/promises';
import {withExport} from './responsive-browser.mjs';
const [entry,folder]=process.argv.slice(2);
assert.ok(entry&&folder);
await mkdir(folder,{recursive:true});
const all={};
const light='rgb(245, 34, 99)',dark='rgba(40, 107, 217, 0.5)',local='rgb(55, 195, 70)';
const scope=`const f=[...document.querySelectorAll('iframe.desegnos-layout')].find(x=>x.offsetWidth);const d=f?f.contentDocument:document;const w=d?.defaultView;`;
const poll=async fn=>{for(let i=0;i<80;i++){const v=await fn();if(v)return v;await delay(50)}throw Error('Browser fixture did not load')};
await withExport(folder,entry,{allowScripts:true},async({call,evaluate,local:site})=>{
 const read=()=>evaluate(`(()=>{${scope}if(!d||!w||!d.querySelector('#surface'))return null;let c=id=>w.getComputedStyle(d.getElementById(id));let r=d.getElementById('tint').getBoundingClientRect();return {surface:c('surface').backgroundColor,alias:c('alias').backgroundColor,local:c('local').backgroundColor,dark:c('dark-child').backgroundColor,light:c('light-child').backgroundColor,ink:c('inline').color,gradient:c('gradient').backgroundImage,fill:c('path').fill,stroke:c('path').stroke,tintRect:[r.x+(f?.getBoundingClientRect().x||0),r.y+(f?.getBoundingClientRect().y||0),r.width,r.height],layout:d.location.pathname,media:w.matchMedia('(prefers-color-scheme:dark)').matches,author:w.author}})()`);
 const media=mode=>call('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:mode}]});
 const viewport=width=>call('Emulation.setDeviceMetricsOverride',{width,height:520,deviceScaleFactor:1,mobile:false});
 const theme=value=>evaluate(`(()=>{${scope}if(!d)return false;${value===null?"d.documentElement.removeAttribute('data-theme')":`d.documentElement.setAttribute('data-theme','${value}')`};return true})()`);
 const shot=async(name,rgb,rect)=>{
   const png=await call('Page.captureScreenshot',{format:'png',fromSurface:true});const path=join(folder,name+'.png');await writeFile(path,Buffer.from(png.data,'base64'));
   const actual=JSON.parse(execFileSync('python3',['-c','import sys,json;from PIL import Image;im=Image.open(sys.argv[1]).convert("RGB");print(json.dumps(im.getpixel((int(float(sys.argv[2])),int(float(sys.argv[3]))))))',path,String(rect[0]+rect[2]/2),String(rect[1]+rect[3]/2)],{encoding:'utf8'}));
   assert.ok(actual.every((v,i)=>Math.abs(v-rgb[i])<=3),name+' tint '+actual+' expected '+rgb);
   return actual;
 };
 await viewport(900);await media('light');await call('Page.navigate',{url:site.url+'/'+entry.split('/').at(-1)});
 let s=await poll(read);
 assert.equal(s.surface,light);assert.equal(s.alias,light);assert.equal(s.local,local);assert.equal(s.light,light);assert.equal(s.dark,dark);assert.equal(s.fill,light);assert.equal(s.ink,'rgb(17, 34, 51)');
 all.light={...s,tint:await shot('light',[139,49,98],s.tintRect)};
 await media('dark');s=await poll(async()=>{const r=await read();return r?.surface===dark?r:null});
 assert.equal(s.alias,dark);assert.equal(s.local,local);assert.equal(s.light,light);assert.equal(s.dark,dark);assert.equal(s.fill,dark);assert.equal(s.ink,'rgb(224, 163, 25)');assert.equal(s.stroke,'rgb(224, 163, 25)');assert.match(s.gradient,/rgba\(40, 107, 217, 0.5\)/);
 all.dark={...s,tint:await shot('dark',[34,75,126],s.tintRect)};
 await theme('light');s=await poll(async()=>{const r=await read();return r?.surface===light?r:null});assert.equal(s.local,local);assert.equal(s.ink,'rgb(224, 163, 25)');all.explicitLight=s;
 await media('light');await theme('dark');s=await poll(async()=>{const r=await read();return r?.surface===dark?r:null});assert.equal(s.local,local);all.explicitDark=s;
 await theme(null);await viewport(390);s=await poll(async()=>{const r=await read();return r?.layout!==all.light.layout?r:null});assert.equal(s.surface,light);
 await media('dark');s=await poll(async()=>{const r=await read();return r?.surface===dark?r:null});assert.equal(s.alias,dark);assert.equal(s.local,local);all.phone=s;
});
await writeFile(join(folder,'colour-modes.json'),JSON.stringify(all,null,2));console.log('Actual Website variant colours, author layers, aliases, SVG/tint alpha, nested/explicit theme, responsive layouts passed');
