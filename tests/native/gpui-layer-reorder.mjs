// Run via gpui-editor.mjs --entry --layer-reorder on its private display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase, words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
const rect = {x:310,y:220,width:585,height:235};
const colours = [[43,113,224],[41,192,118],[235,105,38]];
const names = ['Cobalt','Jade','Amber'];
const children = names.map((name,i)=>({
  id:randomUUID(),name,kind:'box',rect:{x:30+100*i,y:30,width:320,height:130},
  rotation:0,visible:true,locked:false,style:{fill:'#ffffff',stroke:{color:null,width:0},
    radius:0,opacity:1,shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',
      size:16,weight:400,italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
  text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
}));
const shape = {id:randomUUID(),name:'Stack group',kind:'group',color:null,rect,children};
const markup = children.map(({id},i)=>`<button id="card-${i}" data-d="${id}"></button>`).join('\n');
const cardCss = children.map(({rect:{x,y,width,height}},i)=>
  `#card-${i}{position:absolute;left:${x}px;top:${y}px;width:${width}px;height:${height}px;background:rgb(${colours[i]});border:0}`).join('\n');
export const layerStackFixture = {
  name:'Layer stack fixture',shape,
  code:{
    html:`<!doctype html><html><body><section id="stack" data-d="${shape.id}">${markup}</section><div id="marker"></div></body></html>`,
    css:`html,body{margin:0;background:#282838}#stack{position:absolute;left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px}`
      + '#marker{position:absolute;left:335px;top:395px;width:75px;height:38px;background:#6f2cb3}' + cardCss,
    js:'document.querySelector("#card-0").addEventListener("click",()=>{document.querySelector("#marker").style.background="#ea24bf"});',
  },
};

export async function verifyLayerStack({folder,path,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser}) {
  const [blue,green,orange] = colours;
  const leftBand = await visibleArtboard(blue);
  const scale = leftBand.height/130;
  const sample = dx => ({x:Math.round(leftBand.x+dx*scale),y:Math.round(leftBand.y+leftBand.height/2)});
  const pair = sample(155), triple = sample(245);
  const seen = (point,colour,why)=>waitForCanvasPixel(point,colour,why,4000,5);
  const worker = await cefBrowser();
  await seen(pair,green,'Green overlaps Blue at the start');
  await seen(triple,orange,'Orange starts above both other layers');
  const markerBounds = await visibleArtboard([111,44,179]);
  const marker = {x:Math.round(markerBounds.x+markerBounds.width/2),y:Math.round(markerBounds.y+markerBounds.height/2)};
  const right = window.x + window.width, bottom = window.y + window.height;
  const rows = async (...names) => {
    // Move away from the Layers panel so a rename tooltip can't cover a row.
    await input({action:'move',point:{x:Math.round(window.x+window.width/2),y:window.y+150}});
    await delay(150);
    await shot('layer-stack-rows');
    const labels = await words(join(folder,'layer-stack-rows.png'),
      {left:right-245,top:window.y+250,right:right-31,bottom:bottom-65});
    return names.map(name => {
      const match = phrase(labels,name);
      assert.ok(match,`${name} must appear in the Layers panel, found: ${labels.map(l=>l.text).join(' ')}`);
      return {x:Math.round(match.left+match.width/2),y:Math.round(match.top+match.height/2)};
    });
  };
  const row = async name => (await rows(name))[0];
  const click = (point,modifiers=[]) => input({action:'click',point,modifiers});
  const dragRelative = async (source,sibling,above) => {
    const [from,target] = await rows(source,sibling);
    const to = {x:target.x,y:target.y+(above?-11:11)};
    await input({action:'drag',from,to,hold:350,
      path:[from,{x:from.x,y:from.y+Math.sign(to.y-from.y)*8},to]});
  };
  const saved = async expected => {
    await key('s',['Control']);
    const takeOrder = async () => JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith("boundary/"))
    layout=json.loads(db.execute("select bytes from blobs where hash=?",(part,)).fetchone()[0])["sizes"][0]
    group=next(e for e in layout["elements"] if e["id"]==sys.argv[2])
    print(json.dumps([dict(id=e["id"], rect=e["rect"]) for e in group["children"]]))
`,path,shape.id])).stdout);
    const want = expected.map(i=>({id:children[i].id,rect:children[i].rect}));
    let actual;
    for(let i=0;i<25;i++){
      actual = await takeOrder();
      if (JSON.stringify(actual)===JSON.stringify(want)) return;
      await delay(100);
    }
    assert.deepEqual(actual,want,'Save must record only the new sibling order, not change geometry');
  };
  await click(await row(names[0]));
  await delay(300);
  await dragRelative(names[0],names[1],true);
  await seen(pair,blue,'Dragging Blue above Green must bring it forward');
  await saved([1,0,2]);
  await dragRelative(names[0],names[2],true);
  await seen(triple,blue,'Dragging Blue above Orange must bring it to the top');
  await saved([1,2,0]);
  await click(triple);
  await seen(marker,[234,36,191],'The reordered authored button must still run its listener');
  await dragRelative(names[0],names[2],false);
  await seen(triple,orange,'Dragging Blue below Orange must put it behind Orange again');
  await saved([1,0,2]);
  await key('z',['Control']);
  await seen(triple,blue,'One Undo must undo exactly one reorder');
  await dragRelative(names[0],names[1],false);
  await seen(pair,green,'Dropping under a sibling must change the actual canvas stack');
  await saved([0,1,2]);
  await click(await row(names[0]));
  await click(await row(names[1]),['Shift']);
  await dragRelative(names[1],names[2],true);
  await seen(triple,green,'Dragging two layers must retain their relative order above Orange');
  await saved([2,0,1]);
  await cefBrowser(worker);
  console.log('Dragging layers up and down reordered authored siblings, preserved their click behavior and geometry, and saved with one-step Undo.');
}
