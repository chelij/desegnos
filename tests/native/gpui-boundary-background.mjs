import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {phrase, words} from './gpui-floating-panel.mjs';

const old = [57,64,90];
const grey = [233,233,233];
const exec = promisify(execFile);
export const boundaryBackgroundFixture = {
  name:'Boundary color fixture',
  code:{
    html:'<!doctype html><html><body><main class="desegnos-page"></main></body></html>',
    css:'html,body{margin:0}.desegnos-page{--desegnos-unit:1px;height:100vh;background:#39405a;}',
    js:'',
  },
};

export async function pickNone({folder,input,shot,window}, point, name) {
  await input({action:'click',point});
  await delay(350);
  const capture = `${name}-picker-none`;
  await shot(capture);
  const right = window.x + window.width;
  const popup = await words(join(folder,capture+'.png'),{
    left:Math.max(window.x,Math.min(point.x-20,right-320)),
    top:Math.max(window.y,point.y-70),
    right:Math.min(right,point.x+110),
    bottom:Math.min(window.y+window.height,point.y+75),
  });
  const choices = popup.filter(word => word.text === 'None').sort((a,b)=>a.left-b.left);
  assert.ok(choices.length, 'Expected an explicit None button in the open colour picker');
  const button = choices[0];
  await input({action:'click',point:{x:button.left+button.width/2,y:button.top+button.height/2}});
}

export async function verifyBoundaryBackground({folder,input,shot,key,window,visibleArtboard,pixelBounds,canvasPixel,waitForCanvasPixel,cefBrowser}) {
  const artboard = await visibleArtboard(old);
  const worker = await cefBrowser();
  const sample = {x:artboard.x+Math.floor(artboard.width/2),y:artboard.y+Math.floor(artboard.height/2)};
  const workspace = await canvasPixel({x:sample.x,y:artboard.y+artboard.height+16});
  await input({action:'click',point:{x:artboard.x+12,y:artboard.y-12}});
  await delay(400);
  await shot('boundary-background-controls');
  const right=window.x+window.width;
  const region={left:right-265,top:window.y+65,right,bottom:window.y+window.height-40};
  const heading=phrase(await words(join(folder,'boundary-background-controls.png'),region),'Background');
  assert.ok(heading,'The selected boundary exposes its Background controls');
  const [preset]=await pixelBounds([grey],{left:region.left,right:right-85,top:Math.round(heading.top+44),bottom:Math.round(heading.top+74)});
  assert.ok(preset && preset.width>10 && preset.height>8,'The grey background swatch is visible');
  await input({action:'click',point:{x:preset.x+Math.floor(preset.width/2),y:preset.y+Math.floor(preset.height/2)}});
  await waitForCanvasPixel(sample,grey,'Changing the background must repaint the live authored artboard',4000,2);
  await key('z',['Control']);
  await waitForCanvasPixel(sample,old,'One Undo must restore the previous authored background',4000,2);
  await key('z',['Control','Shift']);
  await waitForCanvasPixel(sample,grey,'Redo must restore the chosen background',4000,2);
  await cefBrowser(worker);
  await key('s',['Control']);
  const readSaved = async () => JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
    part=lambda key: db.execute('select bytes from blobs where hash=?',(manifest[key],)).fetchone()[0].decode()
    page=json.loads(part(next(key for key in manifest if key.startswith('boundary/'))))
    print(json.dumps([page['background'],part('code/'+page['sizes'][0]['id']+'/styles.css')]))
`,join(folder,'projects','boundary-background.desegnos')])).stdout);
  let saved;
  for(let i=0;i<25;i++) {
    saved=await readSaved();
    if(saved[0]==='#e9e9e9') break;
    await delay(120);
  }
  assert.deepEqual(saved,['#e9e9e9',boundaryBackgroundFixture.code.css.replace('#39405a','#e9e9e9')]);
  const trigger = {
    x:Math.round(region.left+27),
    y:Math.round(heading.top+32),
  };
  await pickNone({folder,input,shot,window},trigger,'boundary-background');
  await waitForCanvasPixel(sample,workspace,'Clearing the background must reveal the workspace on the live canvas',4000,2);
  await key('s',['Control']);
  for(let i=0;i<25;i++) {
    saved=await readSaved();
    if(saved[0]==='transparent') break;
    await delay(120);
  }
  assert.deepEqual(saved,['transparent',boundaryBackgroundFixture.code.css.replace('#39405a','transparent')]);
  await key('z',['Control']);
  await waitForCanvasPixel(sample,grey,'Undo must bring back the cleared background',4000,2);
  await input({action:'click',point:trigger});
  await delay(250);
  await key('a',['Control']);
  await input({action:'text',text:'#1765d4'});
  await key('Return');
  await waitForCanvasPixel(sample,[23,101,212],'The shared picker must still accept a custom hex colour',4000,2);
  await cefBrowser(worker);
  console.log('Background swatches, exact picker hex, live authored pixels, Undo/Redo, and saved transparent None passed.');
}
