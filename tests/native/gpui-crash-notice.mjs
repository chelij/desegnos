// DES-310: a notice above the live canvas must own its input, not start
// a canvas gesture whose capture-phase release swallows the notice action.
import assert from 'node:assert/strict';
import {mkdir,readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';

export async function prepareCrashNotice(folder,launchEnv){
 const data=launchEnv.DESEGNOS_DATA_DIR;
 assert.equal(data,join(folder,'session','app-data'),'Crash fixture must use isolated data');
 const settings=join(data,'project-settings.json');
 await writeFile(settings,JSON.stringify({...JSON.parse(await readFile(settings,'utf8')),diagnosticsOptIn:true}));
 const reports=join(data,'crash-reports');await mkdir(reports,{recursive:true});
 const pending=join(reports,'pending.json');
 await writeFile(pending,JSON.stringify({kind:'unexpected-exit',version:'0.3.0',os:'linux',arch:'x86_64',time:'2026-12-24T00:00:00Z',message:'Synthetic review crash message',location:'',backtrace:''}));
 // Even in the report path, never invoke the user's browser.
 const bin=join(folder,'notice-open-stubs'),openLog=join(folder,'notice-open.log');await mkdir(bin);
 for(const tool of ['xdg-open','gio','kde-open','kde-open5','kde-open6','gnome-open','sensible-browser','x-www-browser','open']){
   await writeFile(join(bin,tool),'#!/bin/sh\nprintf "%s\\n" "$@" >> "$DESEGNOS_TEST_OPEN_LOG"\nexit 0\n',{mode:0o755});
 }
 Object.assign(launchEnv,{PATH:bin+':'+launchEnv.PATH,BROWSER:join(bin,'xdg-open'),DESEGNOS_TEST_OPEN_LOG:openLog});
 return {pending,openLog};
}

export async function verifyCrashNotice({folder,input,shot,window,visibleArtboard,cefBrowser,fixture}){
 await cefBrowser();
 const bounds={left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+window.height};
 const read=async name=>{
   await shot(name);
   const path=join(folder,name+'.png');
   return [...await words(path,bounds),...await words(path,{...bounds,top:bounds.top+40,bottom:bounds.top+300},true)];
 };
 const selectedName=(rows,name)=>phrase(rows.filter(r=>r.left>bounds.right-270&&r.top<bounds.top+340),name);
 const click=async r=>input({action:'click',point:{x:Math.round(r.left+r.width/2),y:Math.round(r.top+r.height/2)}});
 const buttons=new Map();
 const action=async(label,name)=>{
   const rows=await read(name+'-before');
   let found=phrase(rows,label)||buttons.get(label);
   if(!found&&label==='Report on GitHub'){
     // White-on-blue selected-button OCR can miss the label. It is
     // immediately left of the visible secondary Dismiss action.
     const dismiss=phrase(rows,'Dismiss');
     if(dismiss)found={...dismiss,left:dismiss.left-110,width:75};
   }
   assert.ok(found,'Visible crash notice action: '+label);buttons.set(label,found);
   await click(found);await delay(450);
   return read(name+'-after');
 };
 const paragraph=await visibleArtboard([237,225,118],{tolerance:3});
 await input({action:'click',point:{x:paragraph.x+18,y:paragraph.y+15}});await delay(350);
 const selected=await read('notice-selection-before');
 assert.ok(selectedName(selected,'Long paragraph'),'Select actual artwork before interacting with overlay');
 const expanded=await action("What's included",'notice-details');
 assert.ok(phrase(expanded,'Synthetic review crash message'),'Details must actually open');
 assert.ok(selectedName(expanded,'Long paragraph'),'Notice input must preserve selected layer');
 const folded=await action("What's included",'notice-fold');
 assert.ok(!phrase(folded,'Synthetic review crash message'),'Details close again');
 if(process.env.GPUI_TEST_CRASH_ACTION==='report'){
   await action('Report on GitHub','notice-report');
   const report=new URL((await readFile(fixture.openLog,'utf8')).trim());
   assert.equal(report.hostname,'github.com');assert.equal(report.pathname,'/chelij/desegnos/issues/new');
   assert.match(report.searchParams.get('body'),/Synthetic review crash message/);
 }else await action('Dismiss','notice-dismiss');
 assert.equal(await readFile(fixture.pending,'utf8').catch(()=>null),null,'Pending crash record removed');
 assert.ok(!phrase(await read('notice-removed'),'closed unexpectedly last time'),'Notice visibly dismissed');
 // Clear selection chrome first so a thin adjacent paragraph is not
 // mistaken for a resize handle of the previous selection.
 await input({action:'click',point:{x:window.x+window.width/2,y:window.y+window.height-110}});await delay(250);
 const peer=await visibleArtboard([73,191,142],{tolerance:3});
 await input({action:'click',point:{x:Math.round(peer.x+peer.width*0.7),y:Math.round(peer.y+peer.height*0.65)}});await delay(500);
 assert.ok(selectedName(await read('notice-canvas-after'),'Next paragraph'),'Canvas input still works outside notice');
 console.log('Crash notice: real detail toggle, report/dismiss action, selected artwork, pending removal and adjacent canvas input');
}
