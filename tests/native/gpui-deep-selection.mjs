// Actual browser stack order, direct selection, runtime safety, and inactive layout scope.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {promisify} from 'node:util';
import {execFile} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase,words} from './gpui-floating-panel.mjs';

const exec=promisify(execFile);
const ids=Object.fromEntries(['outer','middle','inner','leaf','solo','back','top','passive','ghost'].map(n=>[n,randomUUID()]));
const colors={leaf:[242,200,51],solo:[191,130,218],back:[38,129,196],top:[222,40,113],passive:[32,169,162],phone:[139,95,70]};
const hook=(id,name,kind='box')=>`data-d="${ids[id]}" data-d-name="${name}" data-d-kind="${kind}"`;
const passiveKind=process.env.GPUI_TEST_DEEP_PASSIVE??'div';
const passiveAttrs=`${hook('passive','Passive Card')} id="passive" style="pointer-events:none!important"`;
const passiveMarkup=passiveKind==='image'
  ? `<img ${passiveAttrs} src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='150' height='110'%3E%3Crect width='150' height='110' fill='%2320a9a2'/%3E%3C/svg%3E">`
  : passiveKind==='svg'
    ? `<svg xmlns="http://www.w3.org/2000/svg" ${passiveAttrs} viewBox="0 0 150 110"><path d="M0 0H150V110H0Z M35 25H115V85H35Z" fill="#20a9a2" fill-rule="evenodd"/></svg>`
    : `<div ${passiveAttrs}></div>`;
export const deepSelectionFixture={
  name:'Deep selection fixture',
  code:{
    html:`<!doctype html><html><body><main>
      <div ${hook('outer','Outer Group','group')} id="outer"><div ${hook('middle','Middle Group','group')} id="middle"><div ${hook('inner','Inner Group','group')} id="inner"><button ${hook('leaf','Deep Button','button')} id="leaf"></button></div></div></div>
      <div ${hook('back','Back Card')} id="back"></div><div ${hook('top','Top Card')} id="top"></div>
      ${passiveMarkup}
      <div ${hook('ghost','Invisible Card')} id="ghost"></div><div ${hook('solo','Solo Square')} id="solo"></div></main></body></html>`,
    css:`html,body{margin:0;background:#172c41}main{position:relative;height:900px}main div,button,main img,main svg{position:absolute;box-sizing:border-box}
      #outer{left:90px;top:110px;width:560px;height:440px;background:#344260}
      #middle{left:30px;top:30px;width:500px;height:380px;background:#485676}
      #inner{left:30px;top:30px;width:440px;height:320px;background:#586781}
      #leaf{left:45px;top:45px;width:180px;height:115px;border:0;background:rgb(${colors.leaf})}
      #back{left:800px;top:130px;width:320px;height:300px;z-index:1;background:rgb(${colors.back})}
      #top{left:830px;top:160px;width:240px;height:220px;z-index:30;background:rgb(${colors.top})}
      #passive{left:865px;top:190px;width:150px;height:110px;z-index:40;background:${passiveKind==='svg'?'transparent':`rgb(${colors.passive})`};clip-path:inset(0 0 0 12%)}
      #ghost{left:860px;top:185px;width:160px;height:130px;opacity:0;pointer-events:none;z-index:99;background:red}
      #solo{left:700px;top:630px;width:130px;height:130px;background:rgb(${colors.solo})}`,
    js:`const authorSheet=new CSSStyleSheet();authorSheet.replaceSync("#solo{border-radius:0px}");
      document.adoptedStyleSheets=[...document.adoptedStyleSheets,authorSheet];
      const authorSheets=[...document.adoptedStyleSheets];
      const alarm=()=>document.querySelector('#solo').style.background='#ffff00';
      new MutationObserver(alarm).observe(document.querySelector('#passive'),{attributes:true,attributeFilter:['style']});
      setInterval(()=>{if(document.adoptedStyleSheets.length!==authorSheets.length ||
        !authorSheets.every((sheet,i)=>document.adoptedStyleSheets[i]===sheet) ||
        getComputedStyle(document.querySelector('#passive')).pointerEvents!=="none") alarm()},80);`,
  },
  phone:{
    html:`<!doctype html><html><body><div ${hook('leaf','Phone Button','button')} id="phone"></div></body></html>`,
    css:`html,body{margin:0;background:#bcc5d6}#phone{position:absolute;left:40px;top:40px;width:200px;height:100px;background:rgb(${colors.phone})}`,
    js:'',
  },
};

export async function verifyDeepSelection({folder,path,input,shot,key,window,pixelBounds,visibleArtboard,cefBrowser}) {
  await cefBrowser();
  const mid=r=>({x:Math.round(r.x+r.width/2),y:Math.round(r.y+r.height/2)});
  const click=(p,modifiers=[],button=1)=>input({action:'click',point:p,modifiers,button});
  const a=await visibleArtboard(colors.leaf,{tolerance:3}), b=await visibleArtboard(colors.solo,{tolerance:3});
  const passive=await visibleArtboard(colors.passive,{tolerance:3});
  const p=mid(passive);
  if(passiveKind==='svg') p.y=passive.y+4; // painted top of ring, not its hole
  const phone=mid(await visibleArtboard(colors.phone,{tolerance:3}));
  const property={left:window.x+window.width-250,top:window.y+65,right:window.x+window.width-10,bottom:window.y+470};
  const checkName=async name=>{
    for(let i=0;i<6;i++){
      await shot('deep-selection-properties');
      if(phrase(await words(join(folder,'deep-selection-properties.png'),property),name)) return;
      await delay(250);
    }
    assert.fail('Properties must select '+name);
  };
  const readCode=async()=>{
    await key('s',['Control']);await delay(350);
    return (await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 print(json.dumps({k:v for k,v in m.items() if k.startswith("code/")},sort_keys=True))
`,path])).stdout;
  };
  const original=await readCode();
  await click(mid(b));await checkName('Solo Square');
  await click(mid(a),['Control']);await checkName('Deep Button');
  await input({action:'click',point:mid(a),modifiers:['Control'],count:2});
  await checkName('Deep Button');
  await click(p,['Alt'],3);
  const menu={left:p.x,top:p.y,right:p.x+255,bottom:p.y+125};
  let rows=[];
  for(let i=0;i<8;i++){
    await delay(250);await shot('deep-selection-stack');
    rows=await words(join(folder,'deep-selection-stack.png'),menu);
    if(phrase(rows,'Passive Card')||phrase(rows,'Canvas unavailable')) break;
  }
  const ordered=['Passive Card','Top Card','Back Card'].map(name=>phrase(rows,name));
  assert.ok(ordered.every(Boolean)&&ordered[0].top<ordered[1].top&&ordered[1].top<ordered[2].top,
    'Browser paint order includes inline-important passive layer ahead of ordinary layers');
  assert.ok(!phrase(rows,'Invisible Card'),'Invisible overlay excluded from actual stack');
  assert.ok((await pixelBounds([colors.solo],{tolerance:3}))[0],'Stack query must not fire authored style mutation observer');
  await key('Down');await key('Return');await checkName('Top Card');
  // A second inspection must not change the ordinary browser click route
  // or leak temporary constructed stylesheets into the author document.
  await click(p,['Alt'],3);await delay(350);await key('Escape');await delay(300);
  await click(p);await checkName('Top Card');
  assert.ok((await pixelBounds([colors.solo],{tolerance:3}))[0],'Repeated stack inspection must restore author stylesheet identity/count and passive input routing');
  await click(phone,['Control']);await checkName('Phone Button');
  await click(mid(a),['Control']);await checkName('Deep Button');
  await click(phone,['Control','Shift']);await checkName('2 layers');
  await click(phone,['Control','Shift']);await checkName('Deep Button');
  assert.equal(await readCode(),original,'Selection and stack inspection leave both saved layouts byte-exact');
  console.log('Deep selection: direct nested leaf, actual passive/z-order stack, no author mutation, keyboard choice and inactive duplicate-ID layout scope.');
}
