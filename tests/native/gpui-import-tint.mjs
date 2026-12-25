import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase, words} from './gpui-floating-panel.mjs';

const logo = '<svg xmlns="http://www.w3.org/2000/svg" width="220" height="140">'
  + '<rect width="110" height="140" fill="#f02040"/></svg>';
export const importTintFixture = {
  name:'Imported Tint Fixture',
  pin:{id:randomUUID(),hex:'#a15cdd'},
  shape:{
    id:randomUUID(), kind:'image', name:'Imported logo',
    color:null, rect:{x:225,y:200,width:220,height:140}, pageBackground:'#102030',
    pictureDataUri:`data:image/svg+xml;base64,${Buffer.from(logo).toString('base64')}`,
  },
};

importTintFixture.code = {
  html:`<!doctype html><html><body><main><img data-d="${importTintFixture.shape.id}" data-d-name="Imported logo" data-d-kind="image" src="${importTintFixture.shape.pictureDataUri}"></main></body></html>`,
  css:'html,body{margin:0;background:#102030} img{position:absolute;left:225px;top:200px;width:220px;height:140px}'
    +(process.env.GPUI_TEST_TINT_IMPORT_IMPORTANT==='1'
      ? '@layer authored {main img[data-d]{filter:brightness(1)!important}}' : ''),
  js:'',
};

export async function verifyImportTint({folder,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser,documentOnly=false}) {
  const original = [240,32,64], background = [16,32,48], tint = [32,160,96];
  const art = await visibleArtboard(original);
  const target = {x:Math.round(art.x+art.width/2),y:Math.round(art.y+art.height/2)};
  const clear = {x:Math.round(art.x+art.width*1.5),y:target.y};
  const worker = await cefBrowser();
  const right = window.x+window.width;
  const dock = {left:right-265,right,top:window.y+65,bottom:window.y+window.height-28};
  const click = (x,y) => input({action:'click',point:{x:Math.round(x),y:Math.round(y)}});
  const readPanel = async name => {
    await shot(name);
    return words(join(folder,name+'.png'),dock);
  };
  const needed = (labels,label) => {
    const found = phrase(labels,label);
    assert.ok(found,`Missing ${label} in ${labels.map(word=>word.text).join(' ')}`);
    return found;
  };
  const saveTintCss=async()=>{
    await key('s',['Control']);
    await delay(700);
    const {stdout}=await promisify(execFile)('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 print("\\n".join(db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/') and k.endswith('styles.css')))
`,join(folder,'projects','import-tint.desegnos')]);
    return stdout;
  };
  const changeField = async (label,offset,value) => {
    await delay(250);
    const row = needed((await readPanel('image-tint-controls')).filter(word=>word.left<dock.left+78), label);
    await click(row.left+offset,row.top+row.height/2);
    await key('a',['Control']);
    await input({action:'text',text:value});
    await key('Return');
  };

  await click(target.x,target.y);
  await delay(400);
  const layers = needed(await readPanel('image-properties'), 'Layers');
  await click(right-18,layers.top+layers.height/2);
  await delay(260);
  const labels=await readPanel('image-appearance-add');
  const appearance=needed(labels,'Appearance');
  const add=phrase(labels.filter(word=>word.top>appearance.top),'Add modifier');
  assert.ok(add,'Add appearance modifier is visible');
  await click(add.left+add.width/2,add.top+add.height/2);
  await delay(420);
  let entry;
  for(let i=0;i<6&&!entry;i++){
    const items=await readPanel('image-appearance-items');
    entry=phrase(items,'Tint');
    if(!entry){
      const anchor=phrase(items,'Brightness')||phrase(items,'Grayscale')||phrase(items,'Sepia')||phrase(items,'Invert');
      assert.ok(anchor,'Photo modifier menu is open');
      await input({action:'wheel',point:{x:Math.round(anchor.left+50),y:Math.round(anchor.top+anchor.height/2)},direction:'down',count:2});
      await delay(200);
    }
  }
  assert.ok(entry,'Tint is a dedicated modifier');
  await click(entry.left+entry.width/2,entry.top+entry.height/2);
  await delay(400);
  await waitForCanvasPixel(target,[67,133,255],'The Tint option must immediately recolor the imported image',4500,2);
  // The active dropdown also says Tint. Use the label column to find the color row.
  await changeField('Tint',130,'#20a060');
  await waitForCanvasPixel(target,tint,'An entered tint must change the original RGB pixels',4500,2);
  await waitForCanvasPixel(clear,background,'Transparent pixels must keep showing the page behind them',4500,2);
  if(documentOnly){
    // The current hex field owns focus after its committed edit; Shift+Tab
    // reaches the actual neighbouring swatch trigger without a mouse click.
    await key('Tab',['Shift']);await delay(120);await key('Return');await delay(300);
    assert.ok(phrase(await readPanel('tint-keyboard-enter'),'Project colours'),
      'Enter on focused Tint swatch opens the picker once');
    await key('Escape');await delay(200);
    await key('space');await delay(300);
    assert.ok(phrase(await readPanel('tint-keyboard-space'),'Project colours'),
      'Escape restores the swatch trigger, Space opens once');
    await key('Escape');await delay(200);
    await waitForCanvasPixel(target,tint,'Keyboard picker open/cancel changes no Tint',650,2);
  }
  const palette = [[239,68,68],[59,130,246],[234,179,8],[236,72,153],[6,182,212],[249,115,22]];
  const pin = [161,92,221];
  const locatePalette = async () => {
    const tintRow = needed((await readPanel('tint-before-picker')).filter(word=>word.left<dock.left+78), 'Tint');
    await click(tintRow.left+89,tintRow.top+tintRow.height/2);
    await delay(180);
    await shot('tint-popup-open');
    const rgb = documentOnly ? [...palette,pin] : palette;
    const {stdout}=await promisify(execFile)('python3',['-c',`
import sys,json
from PIL import Image,ImageChops
im=Image.open(sys.argv[1]).convert('RGB')
l,t,r,b=map(int,sys.argv[2:6]); im=im.crop((l,t,r,b))
points=[]
for color in json.loads(sys.argv[6]):
    diff=ImageChops.difference(im,Image.new('RGB',im.size,tuple(color)))
    a,b1,c=diff.split()
    mask=ImageChops.lighter(ImageChops.lighter(a,b1),c).point(lambda v:255 if v<=1 else 0)
    # Pick a swatch interior rather than anti-aliased text or border pixels.
    from PIL import ImageFilter
    mask=mask.filter(ImageFilter.MinFilter(5))
    box=mask.getbbox()
    if not box: raise RuntimeError(f"missing palette swatch {color}")
    pts=mask.load()
    x,y=next((x,y) for y in range(box[1],box[3]) for x in range(box[0],box[2]) if pts[x,y])
    points.append(dict(x=l+x+2,y=t+y+2))
print(json.dumps(points))
`,join(folder,'tint-popup-open.png'),String(dock.left),String(dock.top),String(dock.right),String(dock.bottom),JSON.stringify(rgb)]);
    return JSON.parse(stdout);
  };
  const move = point => input({action:'move',point});
  const probe = async (points, strength) => {
    for (const [i, rgb] of palette.entries()) {
      const start=Date.now();
      await move(points[i]);
      const expected=rgb.map((c,channel)=>Math.round(c*strength+original[channel]*(1-strength)));
      await waitForCanvasPixel(target,expected,'Hover must paint the chosen tint before commit',650,3);
      console.log('Tint hover', rgb, Date.now()-start, 'ms');
      // Moving to the next coordinate also proves the palette did not jump.
    }
    const steps=palette.map((rgb,i)=>({
      point:points[i],rgb:rgb.map((c,channel)=>Math.round(c*strength+original[channel]*(1-strength))),
    }));
    const sweep=await input({action:'hoverSweep',steps,samplePixel:target,dwellMs:120});
    console.log('Continuous tint sweep:',JSON.stringify(sweep.hoverSamples));
    assert.ok(sweep.hoverSamples.every(s=>s.latencyMs!==null && s.rgb.every((c,i)=>Math.abs(c-s.expected[i])<=3)),
      'Every swatch must appear during a 120ms sweep without waiting between moves: '+JSON.stringify(sweep.hoverSamples));
    await waitForCanvasPixel(clear,background,'Hover must preserve transparent pixels',650,2);
  };
  let points=await locatePalette();
  await probe(points,1);
  const none = needed(await readPanel('tint-none-open'), 'None');
  // The popup's None action is the narrow row above the palette. Use its
  // location (not the unrelated Properties "None" fields).
  const candidate = (await readPanel('tint-none-options')).filter(w=>w.text==='None' && w.left>dock.left+115 && w.left<dock.right-90);
  const noneRow = candidate.find(w=>w.top<points[0].y && w.top>points[0].y-200) ?? none;
  await move({x:Math.round(noneRow.left+noneRow.width/2),y:Math.round(noneRow.top+noneRow.height/2)});
  await waitForCanvasPixel(target,original,'Hovering None previews clear without committing',650,2);
  await move(points[1]);
  await waitForCanvasPixel(target,palette[1],'Returning from None keeps the palette usable',650,3);
  await move({x:Math.round(dock.left-75),y:Math.round(dock.top+100)});
  await waitForCanvasPixel(target,tint,'Leaving the palette restores committed tint',650,2);
  await key('Escape');
  await delay(200);
  await waitForCanvasPixel(target,tint,'Cancel must leave committed tint unchanged',650,2);
  if (documentOnly) {
    points=await locatePalette();
    await click(points[palette.length].x,points[palette.length].y);
    await waitForCanvasPixel(target,pin,'Clicking a pinned colour commits it',4500,3);
    // Saving immediately after the popup disappears must work without a
    // canvas focus workaround; previously the saved URL remained literal blue.
    assert.ok((await saveTintCss()).includes('desegnos-tint-pin-'+importTintFixture.pin.id.replaceAll('-','')),
      'Ctrl+S immediately after selecting a pin persists the pinned Tint');
    points=await locatePalette();
    await probe(points,1);
    await click(target.x,target.y);
    await waitForCanvasPixel(target,pin,'Outside click must restore pinned tint',650,3);
    points=await locatePalette();
    await click(points[0].x,points[0].y);
    await waitForCanvasPixel(target,palette[0],'Selecting a palette colour commits',4500,3);
    assert.match(await saveTintCss(),/url\([^)]*desegnos-tint-ef4444ff-/,
      'Ctrl+S immediately after selecting a palette colour persists literal Tint');
    await changeField('Tint',130,'#20a060');
    await waitForCanvasPixel(target,tint,'Literal tint can replace pinned tint',4500,2);
  }

  await changeField('Strength',105,'50');
  await waitForCanvasPixel(target,[136,96,80],'50% must blend the original and tint colors',4500,2);
  points=await locatePalette();
  await probe(points,.5);
  await key('Escape');
  await waitForCanvasPixel(target,[136,96,80],'Partial-strength hover cancels without an edit',650,2);
  await click(target.x,target.y);
  await key('z',['Control']);
  await waitForCanvasPixel(target,tint,'One Undo must revert the strength change',4500,2);
  const tintLabel=needed((await readPanel('tint-remove')).filter(w=>w.left<dock.left+78),'Tint');
  await click(right-24,tintLabel.top+tintLabel.height/2);
  await waitForCanvasPixel(target,original,'Removing only the Tint must restore the original source colors',4500,2);
  await cefBrowser(worker);
  console.log('Imported SVG recolored in live CEF; alpha, blend strength, Undo and original source verified.');
}
