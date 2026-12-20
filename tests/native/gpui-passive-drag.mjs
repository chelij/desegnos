// Run through gpui-editor.mjs --passive-drag --entry on a private display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {phrase, words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
const gridColor = [27,201,125], buttonColor = [181,43,214];
const layer = (name, rect) => ({
  id:randomUUID(),name,kind:'box',rect,rotation:0,visible:true,locked:false,
  style:{fill:'#dddddd',stroke:{color:null,width:0},radius:0,opacity:1,
    shadow:{x:0,y:0,blur:0,color:null},textStyle:{fontFamily:'system-ui',size:16,weight:400,
      italic:false,lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'}},
  text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
});
const grid = layer('Grid Sweep',{x:110,y:114,width:620,height:310});
const button = layer('Action Button',{x:555,y:373,width:180,height:80});
const hidden = layer('Invisible Overlay',{...grid.rect});
const shape = {id:randomUUID(),kind:'group',name:'Hero Artwork',color:null,
  rect:{x:0,y:0,width:1300,height:800},children:[grid,button,hidden]};
export const passiveDragFixture = {
  name:'Passive drag fixture',shape,
  code:{
    html:`<!doctype html><html><body><div id="grid" data-d="${grid.id}"></div><button id="button" data-d="${button.id}"></button><div id="hidden" data-d="${hidden.id}"></div><div id="marker"></div></body></html>`,
    css:`html,body{margin:0;background:#24283b}
      #grid,#hidden{position:absolute;left:350px;top:290px;width:620px;height:310px;pointer-events:none}
      #grid{background:rgb(${gridColor});overflow:hidden}
      #grid::before{content:"";position:absolute;inset:0;pointer-events:none;
        background:repeating-linear-gradient(to right,#fff8 0 2px,transparent 2px 75px);
        mask-image:linear-gradient(to right,#000,transparent 80%);animation:sweep 4s linear infinite}
      @keyframes sweep{to{background-position:75px 0}}
      #hidden{opacity:0;background:red}
      #button{position:absolute;left:555px;top:373px;width:180px;height:80px;border:0;background:rgb(${buttonColor})}
      #marker{position:absolute;left:350px;top:700px;width:140px;height:60px;background:#457bef}
      #marker.clicked{background:#f9dd45}`,
    js:'document.querySelector("#button").addEventListener("click",()=>document.querySelector("#marker").classList.add("clicked"));',
  },
};

export async function verifyPassiveDrag({folder,path,input,shot,key,window,visibleArtboard,pixelBounds,waitForCanvasPixel,cefBrowser}) {
  const middle = r=>({x:Math.round(r.x+r.width/2),y:Math.round(r.y+r.height/2)});
  const rect = await visibleArtboard(gridColor,{tolerance:5});
  const canvasDrag = from=>input({action:'drag',from,to:{x:from.x+66,y:from.y+36}});
  const gridPoint = {x:Math.round(rect.x+rect.width*.18),y:Math.round(rect.y+rect.height*.7)};
  const buttonPoint = middle(await visibleArtboard(buttonColor,{tolerance:5}));
  const marker = middle(await visibleArtboard([69,123,239],{tolerance:5}));
  const worker = await cefBrowser();
  const read = async()=>JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    m=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id").fetchone()[0])
    part=lambda key: db.execute("select bytes from blobs where hash=?",(m[key],)).fetchone()[0]
    layout=json.loads(part(next(k for k in m if k.startswith("boundary/"))))["sizes"][0]
    children=next(e for e in layout["elements"] if e["id"]==sys.argv[2])["children"]
    print(json.dumps({"geometry":{e["name"]:e["rect"] for e in children},
      "css":part("code/"+layout["id"]+"/styles.css").decode()}))
`,path,shape.id])).stdout);
  const original = (await read()).geometry;
  const save = async (accept,why) => {
    await delay(350);
    await key('s',['Control']);
    let value;
    for(let i=0;i<25;i++){
      value=await read();
      if(accept(value.geometry)) return value;
      await delay(100);
    }
    await shot('passive-drag-failed');
    assert.fail(why+': '+JSON.stringify(value.geometry));
  };
  const changed = (rect, name)=>rect[name].x>original[name].x+130 && rect[name].y>original[name].y+65;
  const undo = async name => {
    await key('z',['Control']);
    const restored = await save(rect=>rect[name].x===original[name].x,'One Undo must restore the drag');
    assert.deepEqual(restored.geometry,original);
    await key('Escape');
  };
  await canvasDrag(gridPoint);
  const moved = await save(rect=>changed(rect,'Grid Sweep'),'An unselected visible pointer-pass-through layer must drag');
  assert.deepEqual(moved.geometry['Invisible Overlay'],original['Invisible Overlay']);
  assert.deepEqual(moved.geometry['Action Button'],original['Action Button']);
  assert.match(moved.css,/#grid,#hidden[^}]*pointer-events:none/);
  const [painted] = await pixelBounds([gridColor],{tolerance:5});
  // Measure the bottom-right edge so the floating selection bar's fill swatch
  // (which sits above the live-aligned selection box with the same green) does
  // not skew the top-left union bound.
  assert.ok(
    Math.abs((painted.x+painted.width)-(rect.x+rect.width)-66)<=5
      && Math.abs((painted.y+painted.height)-(rect.y+rect.height)-36)<=5,
    'Live artwork must move with the saved layer'
  );
  await undo('Grid Sweep');

  await input({action:'click',point:buttonPoint});
  await waitForCanvasPixel(marker,[249,221,69],'The real button must still receive its click',2500,5);
  await canvasDrag(buttonPoint);
  const buttonMoved = await save(rect=>changed(rect,'Action Button'),'An ordinary hit must outrank an unselected passive layer');
  assert.deepEqual(buttonMoved.geometry['Grid Sweep'],original['Grid Sweep']);
  await undo('Action Button');

  await shot('passive-drag-layers');
  const right=window.x+window.width, bottom=window.y+window.height;
  const row=phrase(await words(join(folder,'passive-drag-layers.png'),
    {left:right-252,top:window.y+500,right:right-10,bottom:bottom-65}),'Grid Sweep');
  assert.ok(row,'Grid Sweep must be selectable from Layers');
  await input({action:'click',point:{x:Math.round(row.left+row.width/2),y:Math.round(row.top+row.height/2)}});
  await canvasDrag(buttonPoint);
  const selectedMoved = await save(rect=>changed(rect,'Grid Sweep'),'An explicitly selected passive layer must drag over a button');
  assert.deepEqual(selectedMoved.geometry['Action Button'],original['Action Button']);
  await undo('Grid Sweep');
  await cefBrowser(worker);
  console.log('Passive authored artwork dragged when unselected and over another layer when selected, without capturing website clicks or hidden layers.');
}
