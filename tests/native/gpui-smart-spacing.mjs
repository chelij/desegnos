// Real equal-gap move, computed positioning, hidden alignment regression, and held-only measurement chrome.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';

const exec = promisify(execFile);
const ids = Object.fromEntries(['a','b','c','d'].map(n=>[n,randomUUID()]));
const paint = [[222,40,113],[38,129,196],[230,170,42]];
const guide = [240,74,136];
export const smartSpacingFixture = {
  name:'Smart spacing fixture',
  code:{
    html:`<!doctype html><html><body><main>${Object.entries(ids).map(([n,id])=>
      `<div id="${n}" data-d="${id}" data-d-kind="box"></div>`).join('')}</main></body></html>`,
    css:`/* smart-spacing-control */html,body{margin:0;background:#182c41}
      main{position:relative;height:1200px}main>div{position:relative;box-sizing:border-box}
      #a{left:110px;top:190px;width:200px;height:130px;background:rgb(${paint[0]})}
      #b{left:334px;top:190px;width:180px;height:130px;background:rgb(${paint[1]})}
      #c{left:850px;top:190px;width:190px;height:130px;background:rgb(${paint[2]})}
      #d{left:542px;top:390px;width:60px;height:90px;opacity:0;pointer-events:none;background:#f00}`,
    js:"document.querySelectorAll('main>div').forEach(el=>el.style.position='absolute')",
  },
};

export async function verifySmartSpacing({path,input,shot,key,pixelBounds,visibleArtboard,cefBrowser}) {
  await cefBrowser();
  const a=await visibleArtboard(paint[0],{tolerance:2}), b=await visibleArtboard(paint[1],{tolerance:2});
  const c=await visibleArtboard(paint[2],{tolerance:2});
  const zoom=(a.width/200+b.width/180+c.width/190)/3;
  const target=b.x+b.width+24*zoom;
  const from={x:Math.round(c.x+c.width/2),y:Math.round(c.y+c.height/2)};
  // Pointer over the unsnapped position closer to the invisible decoy x542
  // than the intended equal-gap x538. No other snap family is enabled.
  const to={x:Math.round(from.x+target-c.x+Math.max(3,Math.round(8*zoom))),y:from.y};
  const readCss=async()=>{
    await key('s',['Control']);await delay(350);
    const {stdout}=await exec('python3',['-c',`
import sqlite3,json,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 for k,v in m.items():
  if k.endswith('styles.css'):
   css=db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode()
   if 'smart-spacing-control' in css: print(css); break
`,path]);
    assert.ok(stdout.includes('smart-spacing-control'),'Read actual saved Desktop stylesheet');
    return stdout;
  };
  const before=await readCss();
  const centers=[(a.x+a.width+b.x)/2,(b.x+b.width+target)/2];
  const labels=()=>Promise.all(centers.map(async x=>(await pixelBounds([guide],{
    left:Math.round(x-23),right:Math.round(x+23),top:a.y-40,bottom:a.y-3,tolerance:2
  }))[0]));
  const position=async()=>(await pixelBounds([paint[2]],{top:a.y-2,bottom:a.y+a.height+3,tolerance:2}))[0];
  let held;
  const dragging=input({action:'drag',from,to,hold:1200});
  try {
    await delay(650);
    held=await position();
    assert.ok(held,'Held artwork moved at the actual canvas');
    const visible=await labels();
    assert.ok(visible.every(r=>r&&r.width>=25&&r.height>=10),'Both measurement labels are clear above selected row, not on its handles');
    await shot('equal-gaps-held');
  } finally { await dragging; }
  await delay(500);
  const released=await position();
  assert.ok(released&&Math.abs(held.x-released.x)<=1,'Releasing retains the exact snapped artwork position');
  assert.ok((await labels()).every(r=>r===null),'Gap callouts disappear on release');
  await shot('equal-gaps-released');
  const after=await readCss();
  const move=after.match(/translate\s*:\s*(-?[\d.]+)px\s+(-?[\d.]+)px\s*!important/);
  assert.ok(move,'Saved placement exists for moved card');
  assert.equal(850+Number(move[1])-514,24,'Actual saved gap must be exactly 24px despite invisible decoy');
  assert.equal(Number(move[2]),0,'Perpendicular alignment is unchanged');
  await key('z',['Control']);await delay(400);assert.equal(await readCss(),before,'One Undo restores original document');
  await key('z',['Control','Shift']);await delay(400);assert.equal(await readCss(),after,'One Redo restores snapped document');
  console.log('Smart spacing: both held callouts clear; exact 24px saved with invisible decoy; no drop jump; single Undo/Redo.');
}
