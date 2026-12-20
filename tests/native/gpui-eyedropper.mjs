// Run via gpui-editor.mjs --eyedropper --entry on a private display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {phrase, words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
const shape = {
  id:randomUUID(), name:'Fill target', color:'#256ac5',
  rect:{x:220,y:180,width:160,height:100},
};
const sampledHex = '#e51ba9';
const sampled = [229,27,169];
export const eyedropperFixture = {
  name:'Eyedropper fixture', shape,
  code:{
    html:`<!doctype html><html><body><template data-desegnos-model data-d="${shape.id}"></template><button id="sample"></button></body></html>`,
    css:'html,body{margin:0;background:#39405a}'
      + `#sample{position:absolute;left:500px;top:360px;width:200px;height:100px;background:${sampledHex};border:0}`
      + '#sample.pressed{background:#dc1122}',
    js:'const button=document.getElementById("sample");for(const event of ["pointerdown","click"])button.addEventListener(event,()=>button.classList.add("pressed"));',
  },
};

export async function verifyEyedropper({folder,path,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser}) {
  const point = rect => ({x:Math.round(rect.x+rect.width/2),y:Math.round(rect.y+rect.height/2)});
  const source = point(await visibleArtboard(sampled));
  const targetBox = await visibleArtboard([37,106,197]);
  const target = {...point(targetBox), y:Math.round(targetBox.y+targetBox.height*.75)};
  const worker = await cefBrowser();
  await input({action:'click',point:target});
  await delay(450);
  await shot('eyedropper-inspector');
  const right = window.x+window.width;
  const labels = await words(join(folder,'eyedropper-inspector.png'),
    {left:right-264,top:window.y+80,right,bottom:window.y+540});
  const appearance = phrase(labels,'Appearance');
  assert.ok(appearance,'The selected rectangle must show its Appearance inspector');
  const trigger = {x:right-129, y:Math.round(appearance.top+appearance.height/2+30)};
  const arm = async () => {
    await input({action:'click',point:trigger});
    await input({action:'move',point:source});
    await delay(300);
    await shot('eyedropper-armed');
    await waitForCanvasPixel(source,sampled,'Arming the eyedropper must not replace authored CEF pixels with fallback artwork',2500,2);
    await waitForCanvasPixel({x:source.x+27,y:source.y+28},sampled,'The eyedropper preview must show the sampled pixel',2500,2);
  };
  await arm();
  await key('Escape');
  await waitForCanvasPixel(target,[37,106,197],'Cancel must leave the target unchanged',2500,2);
  await arm();
  await input({action:'click',point:source});
  await waitForCanvasPixel(target,sampled,'The target must take its fill from the CEF-only source',2500,2);
  await waitForCanvasPixel(source,sampled,'Picking must not send a pointer press or click to the page',2500,2);
  await cefBrowser(worker);
  await key('s',['Control']);
  const fill = async () => JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith("boundary/"))
    layout=json.loads(db.execute("select bytes from blobs where hash=?",(part,)).fetchone()[0])["sizes"][0]
    print(json.dumps(next(e for e in layout["elements"] if e["id"]==sys.argv[2])["style"]["fill"]))
`,path,shape.id])).stdout);
  for(let i=0;i<25 && await fill()!==sampledHex;i++) await delay(120);
  assert.equal(await fill(),sampledHex,'Saving must keep the picked colour on the selected layer');
  await key('z',['Control']);
  await waitForCanvasPixel(target,[37,106,197],'One Undo must restore the original fill',2500,2);
  console.log('The eyedropper kept live authored pixels visible, sampled CSS without a DOM click, and saved an undoable fill.');
}
