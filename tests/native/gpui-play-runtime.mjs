// Physical Play/Preview regression on an isolated synthetic project.
// The colours encode actual per-click counts, not merely handler presence.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';

export const playTemplate=process.env.GPUI_PLAY_TEMPLATE??'website';
const ids=Object.fromEntries(['marker','counter','sweep','external','toggle','tally','panel','show','hide','swap','donor','swapped','form','field','submit','status','scroll','cancelLink','link','pressMarker'].map(k=>[k,randomUUID()]));
const tag=(id,kind='box',label=id)=>`id="${id}" data-d="${ids[id]}" data-d-kind="${kind}" data-d-name="${label}"`;
const colours=['#aa4488','#39ae72','#ed9941','#2366c2','#b34ad1','#178d74','#dd3455','#673cd1'];
const coords={marker:[40,40,100,80],counter:[170,80,185,100],external:[390,80,185,100],toggle:[610,80,185,100],tally:[820,80,100,70],panel:[610,220,180,100],
 show:[170,220,140,65],hide:[330,220,140,65],swap:[170,330,140,65],donor:[330,330,110,65],swapped:[470,330,110,65],
 form:[170,430,390,130],status:[580,430,100,65],scroll:[710,430,220,110],cancelLink:[170,610,185,65],link:[390,610,185,65],pressMarker:[820,165,100,60]};
const rule=(id)=>`#${id}{position:absolute;left:${coords[id][0]}px;top:${coords[id][1]}px;width:${coords[id][2]}px;height:${coords[id][3]}px;box-sizing:border-box;margin:0}`;
const code={html:`<!doctype html><html><body><main>
<div ${tag('marker')}></div>
<button ${tag('counter','text','Counter')} onclick="advance(this)"><span>Counter</span></button>
<div ${tag('sweep','box','Grid Sweep')}></div>
<button ${tag('external','text','External listener')}><span>External</span></button>
<button ${tag('toggle','text','Toggle')} onclick="advance(document.querySelector('#tally'))">Toggle</button>
<div ${tag('tally')}></div><div ${tag('panel')}></div>
<button ${tag('show','text')}>Show</button><button ${tag('hide','text')}>Hide</button>
<button ${tag('swap','text')}>Swap</button><div ${tag('donor')}></div><div ${tag('swapped')}></div>
<form ${tag('form','box')} onsubmit="event.preventDefault();document.querySelector('#status').style.backgroundColor=document.querySelector('#field').value==='acd'?'#39ae72':'#dd3455'">
<input ${tag('field','text')} type="text" placeholder="Type here"><button ${tag('submit','text')}>Submit</button></form>
<div ${tag('status')}></div><div ${tag('scroll')}><div class="stripe first"></div><div class="stripe last"></div></div>
<a ${tag('cancelLink','text')} href="${playTemplate==='slideDeck'?'/slide-2':'/second'}" onclick="event.preventDefault();this.style.backgroundColor='#39ae72'">Canceled link</a>
<a ${tag('link','text')} href="${playTemplate==='slideDeck'?'/slide-2':'/second'}">Next page</a>
<div ${tag('pressMarker')}></div></main></body></html>`,
css:'html,body{margin:0;background:#ece7de}main{position:relative;width:100%;height:800px;font:20px Arial}button,a{display:block;border:0;text-align:center;font:20px Arial;color:#181818;text-decoration:none;cursor:pointer}'+Object.keys(coords).map(rule).join('\n')+
`#marker{background:#a51fe5}#counter,#tally{background:${colours[0]}}#external{background:#8a4aae}#toggle{background:#b88a36}#panel{display:none;background:#2e9ad1}#show,#hide,#swap{background:#bbbbbb}
#donor{background:#d65384}#swapped{background:#629e47}#sweep{position:absolute;left:157px;top:70px;width:220px;height:120px;pointer-events:none;z-index:20;background:linear-gradient(90deg,#ffffff00 95%,#1ccf82 95%)}
#field{position:absolute;left:15px;top:14px;width:230px;height:60px;font:28px Arial;background:#fefefe;border:1px solid #444}#field:focus{background:#f5d36a}#submit{position:absolute;left:260px;top:14px;width:110px;height:60px;background:#dedede}#status{background:#697c92}#scroll{overflow:auto;background:#b0b0b0}#scroll .stripe{height:180px}#scroll .first{background:#168f9c}#scroll .last{background:#e37c24}#cancelLink{background:#9c6d97}#link{background:#518ca1}#pressMarker{background:#597bab}`,
js:`const sequence=${JSON.stringify(colours)};function advance(node){const n=Number(node.dataset.count||0)+1;node.dataset.count=n;node.style.backgroundColor=sequence[n%sequence.length]}document.getElementById('external').addEventListener('click',()=>{document.getElementById('external').style.backgroundColor='#1cce88'});document.getElementById('counter').addEventListener('pointerdown',()=>{document.getElementById('pressMarker').style.backgroundColor='#f9dd45'});`};
const second={html:`<!doctype html><html><body><div data-d="${ids.marker}" id="marker"></div><div data-d="${ids.tally}" id="tally"></div></body></html>`,css:'html,body{margin:0;background:#ece7de}#marker{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#e052b8}#tally{position:absolute;left:820px;top:80px;width:100px;height:70px;background:#aa4488}',js:''};
export const playFixture={name:'Runtime input lab',code,second,ids};

export async function verifyPlayRuntime({folder,path,input,shot,key,window,pixelBounds,canvasPixel,waitForCanvasPixel}){
 const full={left:window.x+5,top:window.y+5,right:window.x+window.width-5,bottom:window.y+window.height-5,tolerance:3};
 const read=()=>JSON.parse(execFileSync('python3',['-c',`import sqlite3,json,sys
from pathlib import Path
db=sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True)
head=db.execute('select version from head').fetchone()[0]
m=json.loads(db.execute('select manifest from versions where id=?',(head,)).fetchone()[0])
print(json.dumps(dict(head=head,parts=m)))`,path],{encoding:'utf8'}));
 const click=point=>input({action:'click',point});
 const base=read();
 const rgb=h=>[1,3,5].map(i=>parseInt(h.slice(i,i+2),16));
 const locate=async(hex='#a51fe5')=>{
   for(let i=0;i<40;i++){const [r]=await pixelBounds([rgb(hex)],full);if(r?.width>8)return r;await delay(100)}
   throw Error('Runtime marker missing '+hex);
 };
 let marker=await locate();
 const world=(x,y)=>({x:Math.round(marker.x+(x-40)*marker.width/100),y:Math.round(marker.y+(y-40)*marker.height/80)});
 const pt=(id,f=.5,g=.5)=>{const[x,y,w,h]=coords[id];return world(x+w*f,y+h*g)};
 const expect=async(id,hex,label,f=.16,g=.18)=>{
   await waitForCanvasPixel(pt(id,f,g),rgb(hex),label,5000,4);
 };
 const stop=async(route='Escape')=>{
    let bounds;
    if(route==='Escape')await key('Escape');
    else{
      await shot('stop-'+route+'-before');
      // Actual light-theme active control surface, not tiny OCR text.
      // The pill's right-end inner button is 40px wide at this fixture's
      // 100% DPI. The toolbar active surface is the Stop button itself.
      const crop=route==='hud'
        ?{left:window.x+180,top:window.y+48,right:window.x+window.width-280,bottom:window.y+105}
        :{left:window.x+window.width-520,top:window.y,right:window.x+window.width,bottom:window.y+48};
      [bounds]=await pixelBounds([[221,241,255]],crop);
      assert.ok(bounds?.width>(route==='hud'?120:30)&&bounds.height>=20&&bounds.height<=36,'actual '+route+' active control bounds');
      await click({x:Math.round(bounds.x+(route==='hud'?bounds.width-20:bounds.width/2)),y:Math.round(bounds.y+bounds.height/2)});
    }
    await delay(650);marker=await locate();await expect('counter',colours[0],'Stop resets author counter');
    if(bounds){
       await shot('stop-'+route+'-after');
       const [remaining]=await pixelBounds([[221,241,255]],{left:bounds.x,top:bounds.y,right:bounds.x+bounds.width,bottom:bounds.y+bounds.height});
       assert.ok(!remaining||remaining.width<8,'physical '+route+' Stop removes active runtime control');
    }
 };
 const start=async()=>{
   if(playTemplate==='website')await key('space',['Shift']);
   else{
      await shot('play-toolbar');
      const b=phrase(await words(join(folder,'play-toolbar.png'),{left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+85}),'Play');
      assert.ok(b,'actual single Play toolbar entry');
      await click({x:Math.round(b.left+b.width/2),y:Math.round(b.top+b.height/2)});
   }
   await delay(600);marker=await locate();await expect('counter',colours[0],'fresh Play realm');
 };
 // Editing the same physical counter must not run either pointerdown or click handlers.
 await click(pt('counter'));await delay(250);
 await expect('counter',colours[0],'editor click cannot activate author runtime');
 await key('Escape');await delay(150);
 const [pressBase,pressYellow]=await pixelBounds([rgb('#597bab'),rgb('#f9dd45')],full);
 assert.ok(pressBase?.width>8&&!pressYellow,'editor pointerdown cannot activate author runtime');
 await shot('edit-counter-unchanged');

 if(playTemplate==='website'){
    await shot('website-toolbar');assert.ok(phrase(await words(join(folder,'website-toolbar.png'),{left:window.x,top:window.y,right:window.x+window.width,bottom:window.y+85}),'Preview'),'Website still has single Preview toolbar');
 }
 await start();await click(pt('counter'));await expect('counter',colours[1],'counter exactly once through passive Grid Sweep');
 await expect('pressMarker','#f9dd45','actual runtime pointerdown');
 await input({action:'click',point:pt('counter'),count:2});await expect('counter',colours[3],'two rapid physical clicks each exactly once');
 await input({action:'drag',from:pt('counter'),to:world(1000,350)});await expect('counter',colours[3],'drag away from trigger cannot click');
 if(playTemplate!=='slideDeck'){
   await input({action:'drag',from:pt('counter'),to:{x:window.x+window.width-35,y:window.y+window.height-100}});
   await expect('counter',colours[3],'release outside canvas cancels runtime pointer');
 }

 await click(pt('external'));await expect('external','#1cce88','external listener receives actual click');
 await click(pt('toggle'));await expect('tally',colours[1],'wired trigger authored listener once');
 await expect('panel','#2e9ad1','native Toggle shows actual target');
 await expect('counter',colours[3],'designer Toggle preserves independent author state');
 await click(pt('toggle'));await expect('tally',colours[2],'second wired click exactly once');
 await expect('panel','#ece7de','second Toggle hides target');
 await input({action:'click',point:pt('toggle'),count:2});await expect('tally',colours[4],'rapid wired double click exact count');
 await expect('panel','#ece7de','rapid Toggle parity');
 await click(pt('show'));await expect('panel','#2e9ad1','native Show');
 await click(pt('hide'));await expect('panel','#ece7de','native Hide');
 await click(pt('swap'));await expect('swapped','#d65384','native Swap');
 await expect('counter',colours[3],'Swap preserves independent authored runtime state');
 // Actual CEF form focus, keyboard edits, Tab and Return. No editor shortcuts/history.
 await click(world(250,475));await delay(200);
 await waitForCanvasPixel(world(198,452),rgb('#f5d36a'),'runtime input focus',3000,4);
 await shot('runtime-field-focused');
 await input({action:'text',text:'acde'});await key('BackSpace');await shot('runtime-field-typed');
 await key('Tab');await delay(100);await shot('runtime-field-tab');
 await key('Return');await shot('runtime-field-submit');
 await expect('status','#39ae72','native Tab/Return submits exact text acd');
 await input({action:'wheel',point:pt('scroll'),direction:'down',count:8});await delay(300);
 await expect('scroll','#e37c24','runtime wheel scrolls artwork, not camera',.6,.5);
 const currentMarker=await locate();assert.ok(Math.abs(marker.x-currentMarker.x)<=2&&Math.abs(marker.y-currentMarker.y)<=2,'wheel leaves native camera unchanged');
 if(playTemplate==='website'){
   const prev=marker.width;
   await input({action:'wheel',point:world(500,300),direction:'up',count:1,modifiers:['Control']});
   await delay(400);marker=await locate();assert.ok(Math.abs(marker.width-prev)>2,'Ctrl wheel remains camera zoom in native Play');
   await expect('counter',colours[3],'zoom preserves runtime state');
 }

 await key('z',['Control']);await delay(100); // no project history while playing
 if(playTemplate!=='socialImage'){
   await click(pt('cancelLink'));await expect('cancelLink','#39ae72','author preventDefault cancels native link');
   await click(pt('link'));marker=await locate('#e052b8');await shot('runtime-second-page');
   await expect('tally',colours[0],'same hook in other page has independent runtime state');
 }
 await stop();
 assert.deepEqual(read(),base,'runtime activation/keys/action/scroll/navigation create no saved history or source change before explicit Save');
 await key('s',['Control']);await delay(350);
 // An explicit Save may make an identical checkpoint; its manifest must
 // be exactly unchanged. The pre-Save assertion gates unsolicited history.
 assert.deepEqual(read().parts,base.parts,'runtime cannot alter canonical source in the Save');
 await start();await expect('tally',colours[0],'re-enter resets deterministic and author state');
 await expect('panel','#ece7de','re-enter resets native Toggle');
 await click(pt('counter'));await expect('counter',colours[1],'new runtime before rapid restart');
 await key('Escape');await key('space',['Shift']);
 await delay(500);marker=await locate();await expect('counter',colours[0],'rapid Stop/re-enter discards prior browser realm');
 await click(pt('counter'));await expect('counter',colours[1],'fresh runtime delivers only one click');
 await stop();
 if(playTemplate==='website'){
    // Select the authored layer and enter Transform. The restored Properties
    // title must be the layer (not Page); screenshot geometry/tool is retained.
    await click(pt('counter'));await key('q');await delay(220);await shot('preplay-transform-context');
    const dock={left:window.x+window.width-310,top:window.y+40,right:window.x+window.width,bottom:window.y+190};
    const before=await words(join(folder,'preplay-transform-context.png'),dock);
    assert.ok(phrase(before,'Counter'),'actual selected Counter Properties before Play');
    await start();await click(pt('counter'));await expect('counter',colours[1],'runtime before HUD Stop');
    await stop('hud');await shot('restored-transform-context');
    assert.ok(phrase(await words(join(folder,'restored-transform-context.png'),dock),'Counter'),'HUD Stop restores former selected layer');
    await start();await click(pt('counter'));await expect('counter',colours[1],'runtime before toolbar Stop');
    await stop('toolbar');
    assert.ok(phrase(await words(join(folder,'stop-toolbar-after.png'),dock),'Counter'),'toolbar Stop restores selected layer');
 }
 await shot('runtime-proof-final');
 console.log('PASS actual editor passive click suppression, trusted Play click count/rapid/drag, authored and deterministic coexist, Show/Hide/Swap, focus/form/keyboard/scroll, navigation, Stop and exact source/head');
}
