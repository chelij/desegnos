// Run via gpui-editor.mjs --side-resize --entry on a private display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
const shape = {
  id:randomUUID(), name:'Background strip', color:'#e83a77',
  rect:{x:180,y:240,width:380,height:28},
};
export const sideResizeFixture = {name:'Side resize fixture',shape};

export async function verifySideResize({folder,path,input,shot,key,window,pixelBounds,guidePriority}) {
  const [paint] = await pixelBounds([[232,58,119]],{tolerance:5});
  assert.ok(paint?.width>100 && paint.height>=4 && paint.height<14,
    `The short rectangle must have overlapping resize targets: ${JSON.stringify(paint)}`);
  const midY = Math.floor(paint.y+paint.height/2);
  const click = point => input({action:'click',point});
  await click({x:Math.floor(paint.x+paint.width/2),y:midY});
  await delay(300);

  const read = async()=> JSON.parse((await exec('python3',['-c',String.raw`
import json,re,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith("boundary/"))
    layout=json.loads(db.execute("select bytes from blobs where hash=?",(part,)).fetchone()[0])["sizes"][0]
    guide_hash=manifest.get("ruler-guides")
    guides=json.loads(db.execute("select bytes from blobs where hash=?",(guide_hash,)).fetchone()[0]) if guide_hash else []
    layer=sys.argv[2]
    element=next((e for e in layout.get("elements",[]) if e["id"]==layer),None)
    if element:
        rect=element["rect"]
    else:
        prefix="code/"+layout["id"]+"/"
        def source(file):
            return db.execute("select bytes from blobs where hash=?",(manifest[prefix+file],)).fetchone()[0].decode()
        assert layer in source("index.html")
        css=source("styles.css")
        # This fixture uses the generated strip rule at its actual artboard
        # width (--desegnos-unit = 1px) and an optional managed position block.
        authored=re.search(r'\.background-strip\s*\{([^}]+)\}',css)[1]
        override=re.search(r'/\* desegnos-position:'+re.escape(layer)+r' \*/\s*[^{}]+\{([^}]+)\}',css)
        decls={}
        for raw in (authored,override[1] if override else ""):
            decls.update((a.strip(),b.removesuffix("!important").strip()) for a,b in
                (x.split(":",1) for x in raw.split(";") if ":" in x))
        def length(key):
            return float(re.match(r'(?:calc\()?([-+\d.]+)',decls[key])[1])
        dx,dy=map(float,decls.get("translate","0px 0px").replace("px","").split())
        rect=dict(x=length("left")+dx,y=length("top")+dy,width=length("width"),height=length("height"))
    print(json.dumps(dict(rect=rect,origin=[layout["x"],layout["y"]],guides=guides)))
`,path,shape.id])).stdout);
  const {rect:before,origin} = await read();
  const saveChanged = async accept => {
    await key('s',['Control']);
    let last;
    for (let i=0; i<30; i++) {
      last = await read();
      if (accept(last.rect,last)) return last.rect;
      await delay(100);
    }
    assert.fail(`Resize or Undo did not save the expected geometry: ${JSON.stringify(last)}`);
  };
  const from = {x:paint.x+paint.width,y:midY};
  const resize = (modifiers=[])=> input({
    action:'drag',from,to:{x:from.x+58,y:from.y+13},modifiers,
  });
  if (guidePriority) {
    const corner = {x:window.x+10,y:window.y+54};
    const grab = (from,to,modifiers=[])=>input({action:'drag',from,to,modifiers});
    await grab(corner,from);
    await delay(350);
    await saveChanged((_,state)=>state.guides.length===2);
    const {guides} = await read();
    await resize(['Control']);
    const resized = await saveChanged(r=>r.width>before.width+100);
    assert.deepEqual(resized,{...before,width:resized.width},
      'Crossed guides must not steal the resize handle');
    assert.deepEqual((await read()).guides,guides,'Resizing artwork must not edit either guide');
    const body = {x:from.x-Math.round(paint.width/2),y:midY};
    await grab(body,{x:body.x+50,y:body.y+38},['Control']);
    const moved = await saveChanged(r=>r.x>resized.x+80 && r.y>resized.y+60);
    assert.deepEqual(moved,{...resized,x:moved.x,y:moved.y},
      'Dragging the layer body on a guide should move it without resizing');
    assert.deepEqual((await read()).guides,guides,'Moving artwork must not edit a guide');
    const scale = paint.width/shape.rect.width;
    const label = {x:Math.round(paint.x-shape.rect.x*scale+14),y:Math.round(paint.y-shape.rect.y*scale-12)};
    await grab({x:corner.x,y:label.y},label);
    await delay(350);
    await saveChanged((_,state)=>state.guides.length===3);
    const allGuides = (await read()).guides;
    await grab(label,{x:label.x+48,y:label.y+36},['Control']);
    await saveChanged((_,state)=>state.origin[0]>origin[0]+80 && state.origin[1]>origin[1]+60);
    assert.deepEqual((await read()).guides,allGuides,'Moving a boundary by its label must not edit a guide');
    await shot('guide-priority-verified');
    console.log('Crossed guides left element resize, element move, and boundary move intact.');
    return;
  }
  await resize(['Control']); // Seed deliberate vertical drift; the side must ignore it.
  const unlocked = await saveChanged(r=>r.width>before.width+100);
  assert.deepEqual(unlocked,{...before,width:unlocked.width},
    'An unlocked side handle must resize only width on the first drag');
  await key('z',['Control']);
  await delay(400);
  assert.deepEqual(await saveChanged(r=>r.width===before.width),before,'One Undo restores the rectangle');

  await shot('side-resize-inspector');
  const right=window.x+window.width;
  const fields=await words(join(folder,'side-resize-inspector.png'),
    {left:right-260,top:window.y+146,right:right-75,bottom:window.y+266});
  const width=fields.find(f=>/^width:?$/i.test(f.text));
  const height=fields.find(f=>/^height:?$/i.test(f.text));
  assert.ok(width&&height,'The rectangle properties expose Width and Height');
  const lock={x:right-43,y:Math.round((width.top+width.height/2+height.top+height.height/2)/2)};
  await click(lock);
  await resize(); // The default grid is active; snapping must not break the ratio.
  const locked=await saveChanged(r=>r.width>before.width+100);
  assert.ok(Math.abs(locked.width/locked.height-before.width/before.height)<1e-8,
    `The aspect lock must retain the rectangle ratio even while snapping: ${JSON.stringify(locked)}`);
  await key('z',['Control']);
  await delay(400);
  assert.deepEqual(await saveChanged(r=>r.width===before.width),before,'Undo restores the locked resize');
  await click(lock);
  await resize(['Control']);
  const again=await saveChanged(r=>r.width>before.width+100);
  assert.equal(again.height,before.height,'Unlocking immediately restores one-axis resizing');
  console.log('Side handle verified at Fit: unlocked and locked drags, saved geometry, and Undo.');
}
