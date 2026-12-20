// Runs via gpui-editor.mjs --canvas-context or --duplicate-layout on its guarded private X11 display.
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {words, phrase} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
const center = word => ({x:word.left+word.width/2,y:word.top+word.height/2});

export async function verifyContextDismissal({folder,input,shot,canvasPixel,waitForCanvasPixel,window:{x,y,width,height}}) {
  const {title} = (await input({action:'inspect'})).window;
  assert.match(title,/Styled canvas fixture/);
  const editor = {left:x,top:y,right:x+width,bottom:y+height};
  const toolbar = {...editor,bottom:y+43};
  const panelBand = {...editor,left:x+Math.floor(width*.38),top:y+44,bottom:y+105,right:x+width-264};
  const sidebar = {...editor,left:x+width-263,top:y+44,bottom:y+height-24};
  const down = (point, button=1) => input({action:'click',point,button});
  const grab = async (name, region) => {
    await delay(130);
    await shot(name);
    return words(join(folder,name+'.png'),region);
  };
  const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
  const {stdout} = await exec('python3',['-c',`
import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB')
color=tuple(map(int,sys.argv[2:]))
bounds=[(i%im.width,i//im.width) for i,pixel in enumerate(im.getdata()) if pixel==color]
assert len(bounds)>10000, 'The page must be visible before right-click'
print(json.dumps([min(p[0] for p in bounds),min(p[1] for p in bounds)]))
`,join(folder,'website-editor.png'),...color.map(String)]);
  const [left,top] = JSON.parse(stdout);
  const canvas = {x:left+54,y:top+42};
  const canvasSample = {x:canvas.x+119,y:canvas.y+75};
  const outside = {x:left+24,y:top+161};
  const waitOpen = async (sample, closed) => {
    for (let i=0;i<10;i++) {
      if (String(await canvasPixel(sample))!==String(closed)) return;
      await delay(45);
    }
    assert.fail('The right-click menu did not paint at its expected location');
  };
  const openCanvas = async () => {
    await down(canvas,3);
    await waitOpen(canvasSample,color);
    assert.deepEqual(await canvasPixel(outside),color,'Canvas menu preserves page artwork outside it');
  };
  if (process.env.GPUI_EDITOR_DUPLICATE_LAYOUT === '1') {
    await verifyDuplicateArtboard({folder, input, grab, down, openCanvas, canvas, sidebar});
    return;
  }
  await openCanvas();
  await input({action:'key',key:'Escape',preserveFocus:true});
  await waitForCanvasPixel(canvasSample,color,'Escape closes the canvas menu');

  const topExport = phrase(await grab('context-dismissal-toolbar',toolbar),'Export');
  assert.ok(topExport,'The editor header exposes Export');
  const readExport = async () => {
    const heading = phrase(await grab('context-dismissal-export',panelBand),'Export');
    assert.ok(heading,'The toolbar opens the Export floating panel');
    return {press:{x:heading.left+185,y:heading.top+9}, close:{x:heading.left+369,y:heading.top+6}};
  };
  const openExport = async () => {
    await down(center(topExport));
    return readExport();
  };
  const assertDismissed = async (point, button, sample, closed, label) => {
    const {mouseDownPixel} = await input({action:'click',point,button,mouseDownPixel:sample,pressMs:230});
    assert.deepEqual(mouseDownPixel,closed,`${label} must disappear before mouse-up on button ${button}`);
  };
  const assertExportClosed = async () => {
    assert.equal(phrase(await grab('context-dismissal-export-closed',panelBand),'Export'),undefined,
      'The same outside click still works on the Export panel close button');
  };

  await openCanvas();
  await assertDismissed(center(topExport),1,canvasSample,color,'Canvas popup on toolbar click');
  let panel = await readExport();
  for (const button of [1,2,3]) {
    await openCanvas();
    await assertDismissed(button===1 ? panel.close : panel.press,button,canvasSample,color,'Canvas popup');
    if (button===1) {
      await assertExportClosed();
      panel = await openExport();
    }
  }
  await down(panel.close);

  const layer = async () => {
    const text = await grab('context-dismissal-layers',sidebar);
    const heading = phrase(text,'Layers');
    assert.ok(heading,'Layers dock is visible');
    const row = phrase(text.filter(word=>word.top>heading.top+12),'Context target');
    assert.ok(row,'The test layer is visible in Layers');
    return center(row);
  };
  // Select before sampling so the inspector does not change the background under the popup.
  await down(await layer());
  const layerRow = await layer();
  const layerLeft = Math.min(layerRow.x,x+width-208);
  const layerTop = Math.min(layerRow.y,y+height-332);
  panel = await openExport();
  await shot('context-dismissal-layer-before');
  let layerSample, layerClosed;
  for (const button of [2,3,1]) {
    await down(layerRow,3);
    if (!layerSample) {
      await delay(160);
      await shot('context-dismissal-layer-open');
      const {stdout} = await exec('python3',['-c',`
import json,sys
from PIL import Image
before,after=(Image.open(path).convert('RGB') for path in sys.argv[1:3])
x,y=map(int,sys.argv[3:])
# Compare inside the popup, below the originating Layers row, not the hover background.
points=((i,j) for j in range(y+44,y+187) for i in range(x+12,x+180))
def delta(p): return sum(abs(a-b) for a,b in zip(before.getpixel(p),after.getpixel(p)))
point=max(points,key=delta)
assert delta(point)>100, 'Layers menu must visibly paint over the preselected sidebar'
print(json.dumps([dict(x=point[0],y=point[1]),before.getpixel(point)]))
`,join(folder,'context-dismissal-layer-before.png'),join(folder,'context-dismissal-layer-open.png'),
        String(Math.round(layerLeft)),String(Math.round(layerTop))]);
      [layerSample,layerClosed] = JSON.parse(stdout);
    }
    await waitOpen(layerSample,layerClosed);
    await assertDismissed(button===1 ? panel.close : panel.press,button,layerSample,layerClosed,'Layers popup');
  }
  await assertExportClosed();
  console.log('Verified both right-click menus dismiss on outside mouse-down for all three buttons; outside close still works.');
}

async function verifyDuplicateArtboard({folder,input,grab,down,openCanvas,canvas,sidebar}) {
  const readSavedLayouts = async () => JSON.parse((await exec('python3',['-c',`
import json, sqlite3, sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("SELECT v.manifest FROM versions v JOIN branches b ON b.head=v.id WHERE b.name='Main'").fetchone()[0])
    def blob(path): return db.execute('SELECT bytes FROM blobs WHERE hash=?',(manifest[path],)).fetchone()[0].decode('utf-8')
    pages=[json.loads(blob(key)) for key in manifest if key.startswith('boundary/')]
    for page in pages:
        for layout in page['sizes']:
            root = 'code/' + layout['id'] + '/'
            layout['code'] = {key:blob(root + key) for key in ('index.html','styles.css','script.js') if root + key in manifest}
    print(json.dumps(pages))
`,join(folder,'projects','theme.desegnos')])).stdout);
  const before = await readSavedLayouts();
  assert.equal(before.length,1);
  const source = before[0].sizes.find(size=>size.elements?.some(layer=>layer.name==='Context target'));
  assert.ok(source?.code['index.html'] && source.code['styles.css'],'Fixture has both a model layer and authored code');
  const save = async () => {
    await input({action:'key',key:'S',modifiers:['Control'],preserveFocus:true});
    await delay(650);
    return readSavedLayouts();
  };
  const assertDuplicate = pages => {
    assert.equal(pages.length,1,'Duplicate artboard must not create a blank new page');
    const layouts = pages[0].sizes;
    assert.equal(layouts.length,before[0].sizes.length+1);
    const copy = layouts.find(size=>!before[0].sizes.some(original=>original.id===size.id));
    assert.equal(copy.width,source.width);
    assert.equal(copy.height,source.height);
    assert.deepEqual(copy.code,source.code,'The copied artboard must keep its authored page');
    assert.deepEqual(copy.elements.map((layer,i)=>({...layer,id:source.elements[i].id})),source.elements);
    assert.notEqual(copy.elements[0].id,source.elements[0].id);
    assert.deepEqual(layouts.find(size=>size.id===source.id),source,'Duplication must not change its source');
  };
  await openCanvas();
  const menuText = await grab('context-duplicate-artboard',{
    left:canvas.x,top:canvas.y,right:canvas.x+220,bottom:canvas.y+250,
  });
  const duplicate = phrase(menuText,'Duplicate');
  assert.ok(duplicate,'The canvas context menu offers Duplicate for an artboard');
  await down(center(duplicate));
  assertDuplicate(await save());
  await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
  assert.deepEqual(await save(),before,'One undo must undo the whole copied layout');
  const layers = await grab('duplicate-layout-select-in-layers',sidebar);
  const layersHeading = phrase(layers,'Layers');
  assert.ok(layersHeading);
  const desktop = phrase(layers.filter(word=>word.top>layersHeading.top+12),'Desktop');
  assert.ok(desktop,'Select the artboard in Layers before using its keyboard shortcut');
  await down(center(desktop));
  await input({action:'key',key:'D',modifiers:['Control'],preserveFocus:true});
  assertDuplicate(await save());
  await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
  assert.deepEqual(await save(),before);
  await openCanvas();
  await input({action:'key',key:'Down',preserveFocus:true}); // Paste -> Duplicate.
  await input({action:'key',key:'Return',preserveFocus:true});
  assertDuplicate(await save());
  console.log('Verified canvas Duplicate, menu keyboard access, and Ctrl+D deep-copy the focused artboard and its authored code.');
}
