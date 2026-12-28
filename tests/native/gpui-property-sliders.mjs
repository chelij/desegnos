import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {clipboardText, phrase, words} from './gpui-floating-panel.mjs';

const exec = promisify(execFile);
export const propertySlidersFixture = {
  name:'Property sliders fixture',
  shape:{id:randomUUID(),name:'Filtered rectangle',color:'#ff0000',
    rect:{x:170,y:180,width:260,height:180},colorFilter:{kind:'invert',strength:0.25}},
};

export async function verifyPropertySliders({folder,path,input,shot,key,window,visibleArtboard,withPendingEdit}) {
  const scale=Number(process.env.GPUI_X11_SCALE_FACTOR)||1;
  const px=n=>Math.round(n*scale);
  const pixels = await visibleArtboard([191,64,64],{tolerance:2});
  await input({action:'click',point:{x:pixels.x+pixels.width/2,y:pixels.y+pixels.height/2}});
  await delay(450);
  const right=window.x+window.width;
  const screenshot=join(folder,'property-sliders.png');
  const dock={left:right-px(264),right,top:window.y+px(70),bottom:window.y+window.height-px(30)};
  await shot('property-sliders');
  const layers=phrase(await words(screenshot,dock),'Layers');
  assert.ok(layers,'The Layers panel can be collapsed to expose both controls');
  await input({action:'click',point:{x:right-px(18),y:layers.top+layers.height/2}});
  await delay(350);
  await shot('property-sliders');
  const fields = await words(screenshot,dock);
  const filterLabel = phrase(fields,'Invert');
  assert.ok(filterLabel,'The active Invert adjustment row is visible');
  for (const name of ['Fill','Round','Opacity']) {
    const label=phrase(fields,name);
    assert.ok(label,`${name} needs a persistent label in Appearance`);
    assert.ok(Math.abs(label.left-filterLabel.left)<px(4),`${name} and Invert must share a label column`);
  }
  for (const [name,value] of [['Width','260'],['Height','180'],['X','170'],['Y','180'],['Rotate']]) {
    const label=phrase(fields,name);
    assert.ok(label && Math.abs(label.left-filterLabel.left)<px(4),
      `${name} must use the same outside label column as Appearance`);
    if (value !== undefined) {
      assert.ok(fields.some(word=>word.text===value && word.left>label.left+px(70)
        && Math.abs(word.top-label.top)<px(6)),
        `The editable ${name} value must be to the right of its label`);
    }
  }
  // DES-324: Tab transfers focus before the coupled dimension's browser
  // readback arrives. A pristine focused field must adopt that new value.
  const readSizeField = async (name, expected) => {
    await shot('property-sliders');
    const current = await words(screenshot,dock);
    const label = phrase(current,name);
    assert.ok(label, `Missing ${name} control`);
    const value = current.find(w=>w.text===String(expected) && w.left>label.left+px(70)
      && Math.abs(w.top-label.top)<px(6));
    assert.ok(value, `${name} must display ${expected}`);
    return {label,value};
  };
  const w0=await readSizeField('Width',260);
  const h0=await readSizeField('Height',180);
  // The aspect lock lives in the fixed-width layout rail beside both rows.
  const lockPoint={x:right-px(51),y:Math.round((w0.label.top+h0.label.top)/2+w0.label.height/2)};
  await input({action:'click',point:lockPoint});
  await input({action:'click',point:{x:w0.value.left+w0.value.width/2,y:w0.value.top+w0.value.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'390'});
  await key('Tab');
  await delay(600);
  await key('a',['Control']); await key('c',['Control']);
  assert.equal(await clipboardText(),'270','Tab into Height must adopt proportional readback');
  await key('Right');
  const h1=await readSizeField('Height',270);
  await input({action:'click',point:{x:h1.value.left+h1.value.width/2,y:h1.value.top+h1.value.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'180'});
  await key('Tab',['Shift']);
  await delay(600);
  await key('a',['Control']); await key('c',['Control']);
  assert.equal(await clipboardText(),'260','Shift+Tab into Width must adopt proportional readback');
  await key('Right');
  await input({action:'click',point:{x:pixels.x+pixels.width/2,y:pixels.y+pixels.height/2}});
  await delay(200);
  // Undo twice and leave the initial dimensions/lock for the other tests.
  await key('z',['Control']); await delay(300);
  await readSizeField('Width',390); await readSizeField('Height',270);
  await key('z',['Control']); await delay(300);
  await readSizeField('Width',260); await readSizeField('Height',180);
  await input({action:'click',point:lockPoint});
  await delay(200);
  await shot('property-sliders');
  const settledFields=await words(screenshot,dock);
  const opacityLabel=phrase(settledFields,'Opacity');assert.ok(opacityLabel);
  const opacityText = {
    left:Math.floor(opacityLabel.left+px(76)),right:Math.floor(opacityLabel.left+px(134)),
    top:Math.floor(opacityLabel.top-px(7)),bottom:Math.ceil(opacityLabel.top+px(18)),
  };
  const readOpacity = async () => {
    await shot('property-opacity-field');
    return words(join(folder,'property-opacity-field.png'),opacityText);
  };
  const fullOpacity = phrase(await readOpacity(),'100');
  assert.ok(fullOpacity,'The compact percentage field shows all digits at 100%');
  await input({action:'click',point:{x:fullOpacity.left+fullOpacity.width/2,
    y:fullOpacity.top+fullOpacity.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'100.00'});
  await key('Return');
  await delay(270);
  await key('a',['Control']);
  await key('c',['Control']);
  assert.equal(await clipboardText(),'100',
    'Confirming the same value must normalize 100.00 to 100 instead of leaving a clipped value');
  await key('Right'); // Clear the blue text selection before finding blue slider pixels.
  // DES-269: Ctrl+Z while a committed numeric Properties input still owns focus
  // must stay inside the field and never undo canvas/project history.
  const readSavedOpacity=async () => {
    await key('s',['Control']);
    await delay(500);
    const {stdout}=await exec('python3',['-c',`
import json,re,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+"?mode=ro",uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from head h join versions v on h.version=v.id").fetchone()[0])
    ref=next(hash for key,hash in manifest.items() if key.startswith("boundary/"))
    page=json.loads(db.execute("select bytes from blobs where hash=?",(ref,)).fetchone()[0])
    layout=page["sizes"][0]
    if "elements" in layout:
        style=next(e for e in layout["elements"] if e["id"]==sys.argv[2])["style"]
        print(json.dumps(style["opacity"]))
    else:
        css=re.sub(r'/\\*.*?\\*/','',db.execute("select bytes from blobs where hash=?",(manifest["code/"+layout["id"]+"/styles.css"],)).fetchone()[0].decode(),flags=re.S)
        opacity=1.0
        for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\}]*)\\}',css):
            if sys.argv[2] in sel or 'filtered-rectangle' in sel:
                if m:=re.search(r'(?:^|;)\\s*opacity\\s*:\\s*([\\d.]+)',body): opacity=float(m.group(1))
        print(json.dumps(opacity))
`,path,propertySlidersFixture.shape.id]);
    return JSON.parse(stdout);
  };
  await key('a',['Control']);
  await input({action:'text',text:'57'});
  await key('Return');
  await delay(270);
  await key('a',['Control']);
  await key('c',['Control']);
  assert.equal(await clipboardText(),'57','Opacity input must keep focus with committed value 57');
  await key('Right');
  await key('z',['Control']);
  await delay(200);
  await key('a',['Control']);
  await key('c',['Control']);
  assert.equal(await clipboardText(),'57',
    'Ctrl+Z right after Enter must stay inside the field and keep committed value 57');
  await key('Right');
  const afterFocusedUndo=await readSavedOpacity();
  assert.ok(Math.abs(afterFocusedUndo-0.57)<0.02,
    `Ctrl+Z while Opacity field is focused must not undo project opacity (got ${afterFocusedUndo})`);
  // Uncommitted draft Undo/Redo stays local to the focused input.
  await key('a',['Control']);
  await input({action:'text',text:'33'});
  await delay(150);
  await key('z',['Control']);
  await delay(150);
  await key('a',['Control']);
  await key('c',['Control']);
  assert.equal(await clipboardText(),'57',
    'Ctrl+Z on an uncommitted draft must revert locally to committed value 57');
  await key('Right');
  await key('z',['Control','Shift']);
  await delay(150);
  await key('a',['Control']);
  await key('c',['Control']);
  assert.equal(await clipboardText(),'33',
    'Ctrl+Shift+Z on an uncommitted draft must redo locally to 33');
  await key('Right');
  await key('z',['Control']);
  await delay(150);
  // Explicit blur (click canvas) restores canvas Ctrl+Z to undo 57% -> 100%.
  await input({action:'click',point:{x:pixels.x+pixels.width/2,y:pixels.y+pixels.height/2}});
  await delay(200);
  await key('z',['Control']);
  await delay(300);
  const afterCanvasUndo=await readSavedOpacity();
  assert.ok(Math.abs(afterCanvasUndo-1.0)<0.02,
    `Ctrl+Z after explicit canvas blur must undo project opacity to 1.0 (got ${afterCanvasUndo})`);
  await input({action:'move',point:{x:window.x+window.width/2,y:window.y+window.height/2}});
  await delay(330);
  const sliders=async (both = true) => {
    await shot('property-sliders');
    const {stdout}=await exec('python3',['-c',`
import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert("RGB")
l,r,y,fy=map(int,sys.argv[2:6])
def px(n): return round(n*float(sys.argv[6]))
def blue(x,y):
    red,green,b=im.getpixel((x,y))
    return b>145 and b>red+45 and green>red+15
def knob(lo,hi):
    groups=[]
    for row in range(lo,hi):
        xs=[x for x in range(l,r) if blue(x,row)]
        if 2<=len(xs)<=px(17):
            if not groups or row-groups[-1][-1][0]>1: groups.append([])
            groups[-1].append((row,xs))
    best=max(groups,key=len,default=[])
    if len(best)<5: return None
    yy,xs=best[len(best)//2]
    return dict(x=round(sum(xs)/len(xs)),y=yy)
opacity=knob(y-px(8),y+px(23))
strength=knob(fy-px(8),fy+px(23))
lefts=[]
if opacity:
    for row in range(opacity["y"]-px(8),opacity["y"]+px(8)):
        x=opacity["x"]
        while x>l and blue(x,row): x-=1
        lefts.append(x+1)
span=opacity["x"]-min(lefts) if lefts else None
# Adjustment row reserves the independent remove control. Measure its own
# rail rather than borrowing the wider Opacity rail.
photo_span=None
if strength:
    x=strength["x"]
    spans=[]
    for y in range(strength["y"]-px(9),strength["y"]+px(10)):
        def painted(pos):
            c=im.getpixel((pos,y));return blue(pos,y) or (max(c)-min(c)<8 and 150<=c[0]<=245)
        if not blue(x,y): continue
        left=x;right=x
        while left>l and painted(left-1): left-=1
        while right<r-1 and painted(right+1): right+=1
        spans.append(right-left)
    rails=sorted(s for s in spans if s>px(25))
    photo_span=rails[len(rails)//2] if rails else 0
print(json.dumps([opacity,strength,span,photo_span]))
`,screenshot,String(Math.round(fullOpacity.left+px(42))),String(right-px(12)),
      String(Math.round(opacityLabel.top)),String(Math.round(filterLabel.top)),String(scale)]);
    const tracks=JSON.parse(stdout);
    assert.ok(tracks[0] && (!both || tracks[1]),`Expected visible slider knobs: ${stdout}`);
    return tracks;
  };
  const saved=async () => {
    await key('s',['Control']);
    await delay(650);
    const {stdout}=await exec('python3',['-c',`
import json,re,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+"?mode=ro",uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from head h join versions v on h.version=v.id").fetchone()[0])
    ref=next(hash for key,hash in manifest.items() if key.startswith("boundary/"))
    page=json.loads(db.execute("select bytes from blobs where hash=?",(ref,)).fetchone()[0])
    layout=page["sizes"][0]
    if "elements" in layout:
        style=next(e for e in layout["elements"] if e["id"]==sys.argv[2])["style"]
        print(json.dumps([style["opacity"],style["colorFilter"]["strength"]]))
    else:
        css=re.sub(r'/\\*.*?\\*/','',db.execute("select bytes from blobs where hash=?",(manifest["code/"+layout["id"]+"/styles.css"],)).fetchone()[0].decode(),flags=re.S)
        opacity,strength=1.0,0.0
        for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\}]*)\\}',css):
            if sys.argv[2] in sel or 'filtered-rectangle' in sel:
                if m:=re.search(r'(?:^|;)\\s*opacity\\s*:\\s*([\\d.]+)',body): opacity=float(m.group(1))
                if m:=re.search(r'invert\\(([\\d.]+)%?\\)',body):
                    val=float(m.group(1)); strength=val/100.0 if '%' in m.group(0) else val
        print(json.dumps([opacity,strength]))
`,path,propertySlidersFixture.shape.id]);
    return JSON.parse(stdout);
  };
  let [opacity,filter,railSpan,photoSpan]=await sliders();
  assert.ok(railSpan>px(48),'At 100%, the filled Opacity rail extends visibly to the thumb');
  // DES-265: dragging a slider to the exact window edge while held must NOT
  // commit early; Escape before mouse-up must restore 100% with zero Undo entries.
  const leftEdge = {x:window.x,y:opacity.y};
  const edgeHold = input({action:'drag',from:opacity,to:leftEdge,hold:1000});
  try {
    await delay(450);
    await key('Escape');
    await delay(200);
  } finally { await edgeHold; }
  await delay(250);
  assert.deepEqual(await saved(),[1,0.25],
    'Escape while holding Opacity at the leftmost window pixel must restore 100% with zero commit');
  await key('z',['Control']);
  await delay(200);
  assert.deepEqual(await saved(),[1,0.25],
    'Cancelled window-edge Opacity drag must create zero Undo entries');
  // Re-entering from the window edge while still held must resume tracking.
  const middle = {x:opacity.x-Math.round(railSpan*0.42),y:opacity.y};
  await input({action:'drag',from:opacity,to:middle,path:[opacity,leftEdge,middle]});
  await delay(250);
  let [reenterValue,reenterStrength]=await saved();
  assert.ok(Math.abs(reenterValue-0.58)<0.10,
    `Dragging to window edge and returning while held must resume tracking, got ${reenterValue} (filter ${reenterStrength})`);
  await key('z',['Control']);
  await delay(250);
  assert.deepEqual(await saved(),[1,0.25],'One Undo must revert the edge-reentry slider drag');
  const outside = {x:middle.x,y:filter.y+px(28)};
  await withPendingEdit(async () => {
    // Move off the bar while held, then move sideways and release there.
    const exit = {x:opacity.x,y:outside.y};
    await input({action:'drag',from:opacity,to:outside,path:[opacity,exit,outside]});
    await delay(160); // Sample the painted inspector while the backend cannot reply.
    const [released] = await sliders(false);
    assert.ok(Math.abs(released.x-middle.x)<px(8),
      `While held, Opacity must still track outside the bar (expected x=${middle.x}, saw ${released.x})`);
    await input({action:'move',point:opacity});
    await input({action:'move',point:{x:middle.x-px(35),y:opacity.y}});
    const [afterHover] = await sliders(false);
    assert.deepEqual(afterHover,released,'Moving back over the slider without pressing must not resume the drag');
  });
  await delay(300); // Let the resumed backend adopt the edit before starting another gesture.
  let [value,strength]=await saved();
  assert.ok(Math.abs(value-0.58)<0.10,`Opacity must track the released position, got ${value} (filter ${strength})`);
  assert.equal(strength,0.25,'Dragging opacity must not change filter strength');
  await key('z',['Control']);
  assert.deepEqual(await saved(),[1,0.25],'One Undo must revert the entire slider gesture');
  await key('z',['Control','Shift']);
  assert.deepEqual(await saved(),[value,strength],'Redo must restore the released value');
  [,filter,,photoSpan]=await sliders();
  assert.ok(photoSpan>px(25),'Invert has its own measurable slider rail');
  const filterEnd={x:filter.x+Math.round(photoSpan*0.32),y:filter.y};
  await input({action:'drag',from:filter,to:filter,releaseAt:filterEnd});
  const [afterOpacity,afterStrength]=await saved();
  assert.equal(afterOpacity,value,'Dragging filter strength must not change opacity');
  assert.ok(Math.abs(afterStrength-0.57)<0.10,`Filter strength must track the released position, got ${afterStrength}`);

  await input({action:'wheel',point:{x:right-px(145),y:dock.bottom-px(130)},direction:'down',count:9});
  await delay(320);
  await shot('property-effects');
  const effectWords = await words(join(folder,'property-effects.png'),dock);
  const behaviour = phrase(effectWords,'Behaviour');
  const addBehaviour = phrase(effectWords.filter(w=>behaviour && w.top>behaviour.top),'Add modifier');
  assert.ok(addBehaviour,'Properties must show the Add modifier trigger under Behaviour');
  await input({action:'click',point:{x:addBehaviour.left+addBehaviour.width/2,y:addBehaviour.top+addBehaviour.height/2}});
  await delay(320);
  await shot('property-effects-menu');
  const menuWords = await words(join(folder,'property-effects-menu.png'),dock);
  assert.ok(phrase(menuWords,'States') && phrase(menuWords,'Motion'),
    `+ Add behaviour menu must expose States and Motion (saw ${menuWords.map(w=>w.text).join(' ')})`);
  console.log('Appearance controls show their values; sliders and + Add behaviour menu work.');
}
