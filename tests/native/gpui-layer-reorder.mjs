// Run with --entry --layer-reorder or --entry --document-layer-reorder on a private display.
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
const markup = children.map(({id},i)=>`<button id="card-${i}" data-d="${id}" data-d-name="${names[i]}"></button>`).join('\n');
const cardCss = children.map(({rect:{x,y,width,height}},i)=>
  `#card-${i}{position:absolute;left:${x}px;top:${y}px;width:${width}px;height:${height}px;background:rgb(${colours[i]});border:0}`).join('\n');
export const layerStackFixture = {
  name:'Layer stack fixture',shape,
  code:{
    html:`<!doctype html><html><body><section id="stack" data-d="${shape.id}" data-d-name="Stack group" data-d-kind="group">${markup}</section><div id="marker"></div></body></html>`,
    css:`html,body{margin:0;background:#282838}#stack{position:absolute;left:${rect.x}px;top:${rect.y}px;width:${rect.width}px;height:${rect.height}px}`
      + '#marker{position:absolute;left:335px;top:395px;width:75px;height:38px;background:#6f2cb3}' + cardCss,
    js:'document.querySelector("#card-0").addEventListener("click",()=>{document.querySelector("#marker").style.background="#ea24bf"});',
  },
};

const dropBox = randomUUID();
// Exercise exact padding-edge coordinates without changing the regular Group fixture.
const dropBorder = process.env.GPUI_DOC_DROP_BORDER === '7' ? 7 : 0;
const dropIntoGrid = process.env.GPUI_DOC_DROP_GRID === '1';
const dropIntoFlow = dropIntoGrid || process.env.GPUI_DOC_DROP_STACK === '1';
const invisibleChild = randomUUID();
export const documentLayerStackCode = {
  ...layerStackFixture.code,
  html: layerStackFixture.code.html
    .replace('</section>', `<span id="invisible-child" data-d="${invisibleChild}" data-d-name="Invisible decoration"></span></section>`)
    .replace('</body>', `<section id="drop-box" data-d="${dropBox}" data-d-name="Drop box" data-d-kind="group"></section></body>`),
  css: layerStackFixture.code.css +
    (dropIntoFlow
      ? `\n#drop-box{position:absolute;left:430px;top:410px;width:585px;height:235px;pointer-events:none;display:${dropIntoGrid ? 'grid;grid-template-columns:360px 130px' : 'flex'};gap:20px;padding:12px}`
      : `\n#drop-box{position:absolute;left:330px;top:225px;width:585px;height:235px;pointer-events:none;border:${dropBorder}px solid transparent}`) +
    '\n#invisible-child{position:absolute;left:650px;top:40px;width:100px;height:90px;opacity:0;pointer-events:none}',
};

export async function verifyLayerStack({folder,path,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser,documentOnly=false}) {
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
    let labels = [];
    for(let i=0;i<6;i++){
      await delay(175);
      await shot('layer-stack-rows');
      labels = await words(join(folder,'layer-stack-rows.png'),
        {left:right-245,top:window.y+250,right:right-31,bottom:bottom-65});
      const matches=names.map(name=>phrase(labels,name));
      if(matches.every(Boolean)) return matches.map(match=>({
        x:Math.round(match.left+match.width/2),y:Math.round(match.top+match.height/2),
      }));
    }
    assert.fail(`${names.join(', ')} must appear in the Layers panel, found: ${labels.map(l=>l.text).join(' ')}`);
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
    if sys.argv[3] == 'document':
        sid=layout['id']
        def source(file):
            key=manifest['code/'+sid+'/'+file]
            return db.execute("select bytes from blobs where hash=?",(key,)).fetchone()[0].decode()
        import re
        print(json.dumps(dict(order=[int(i) for i in re.findall(r'<button id="card-(\\d)"', source('index.html'))],
            css=source('styles.css'), js=source('script.js'), elements=layout.get('elements', []))))
    else:
        assert 'elements' in layout, 'Legacy layer-reorder probe requires legacy fixture elements; use --document-layer-reorder for PageCode projects.'
        group=next(e for e in layout["elements"] if e["id"]==sys.argv[2])
        print(json.dumps([dict(id=e["id"], rect=e["rect"]) for e in group["children"]]))
`,path,shape.id,documentOnly?'document':'legacy'])).stdout);
    const want = documentOnly ? {order:expected,css:documentLayerStackCode.css,js:documentLayerStackCode.js,elements:[]}
      : expected.map(i=>({id:children[i].id,rect:children[i].rect}));
    let actual;
    for(let i=0;i<25;i++){
      actual = await takeOrder();
      if (JSON.stringify(actual)===JSON.stringify(want)) return;
      await delay(100);
    }
    assert.deepEqual(actual,want,'Save must record only the new sibling order, not change geometry');
  };
  if(documentOnly){
    await click(sample(45));
    // The accepted DOM hit reaches Properties asynchronously. Wait for that
    // selection before testing a shortcut that requires a selected sibling.
    let selected = false;
    for (let i=0; i<12 && !selected; i++) {
      await delay(80);
      await shot('layer-stack-key-selection');
      const labels = await words(join(folder,'layer-stack-key-selection.png'),
        {left:right-335,top:window.y+60,right:right-31,bottom:window.y+300});
      selected = Boolean(phrase(labels,names[0]));
    }
    assert.ok(selected,'The Canvas click must select Cobalt before testing Bring Forward');
    await key('bracketright',['Control']);
    await seen(pair,blue,'Bring forward shortcut changes the live paint order');
    await saved([1,0,2]);
    await key('z',['Control']);
    await seen(pair,green,'One Undo restores the original paint order');
    await saved([0,1,2]);
  }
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
  if(documentOnly){
    const {x,y}=await row('Drop box');
    await click(await row(names[0])); // clear the earlier multi-selection
    const from=await row(names[0]);
    const to={x,y};
    await input({action:'drag',from,to,hold:350,
      path:[from,{x:from.x,y:from.y+Math.sign(to.y-from.y)*8},to]});
    const readSource=async()=>JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from html.parser import HTMLParser
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith("boundary/"))
    layout=json.loads(db.execute("select bytes from blobs where hash=?",(part,)).fetchone()[0])["sizes"][0]
    def source(file):
        key=manifest['code/'+layout['id']+'/'+file]
        return db.execute("select bytes from blobs where hash=?",(key,)).fetchone()[0].decode()
    class Parent(HTMLParser):
        section=None
        parent=None
        def handle_starttag(self,tag,attrs):
            props=dict(attrs)
            if tag=='section':
                self.section=props.get('id')
            if props.get('id')=='card-0':
                self.parent=self.section
        def handle_endtag(self,tag):
            if tag=='section':
                self.section=None
    html=Parent()
    html.feed(source('index.html'))
    print(json.dumps(dict(parent=html.parent,css=source('styles.css'),js=source('script.js'),elements=layout.get('elements',[]))))
`,path])).stdout);
    const expectParent=async parent=>{
      await key('s',['Control']);
      let actual;
      for(let i=0;i<30;i++){
        actual=await readSource();
        if(actual.parent===parent) return actual;
        await delay(100);
      }
      assert.equal(actual.parent,parent,'The Layers drop must commit in the source document');
    };
    const moved=await expectParent('drop-box');
    assert.equal(moved.js,documentLayerStackCode.js);
    assert.deepEqual(moved.elements,[]);
    const managed = moved.css.slice(documentLayerStackCode.css.length);
    if(dropIntoFlow){
      assert.match(managed,/position:\s*static!important/);
      assert.match(managed,/left:\s*auto!important/);
      assert.match(managed,/top:\s*auto!important/);
      if(dropIntoGrid) {
        assert.match(managed,/grid-column-start:\s*auto!important/);
        assert.match(managed,/grid-row-start:\s*auto!important/);
      }
      await seen({x:Math.round(leftBand.x+(442-340+50)*scale),y:Math.round(leftBand.y+(422-250+30)*scale)},
        blue,'The dropped layer must paint inside the flow container at its padding edge');
    }else{
      const left = managed.match(/left:\s*([\d.-]+)px!important/)?.[1];
      const top = managed.match(/top:\s*([\d.-]+)px!important/)?.[1];
      assert.deepEqual([Number(left),Number(top)],[10-dropBorder,25-dropBorder],
        'The drop must keep the exact artboard position at the destination padding edge');
      await seen(sample(45),blue,'A reparented layer must not jump on the canvas');
    }
    await key('z',['Control']);
    const undone=await expectParent('stack');
    assert.equal(undone.css,documentLayerStackCode.css,'One Undo restores the original ancestry and CSS');
    // The far opacity-zero child has a real layout box, but must not widen the
    // Group selection beyond the outermost painted card.
    const paintedEdge = await visibleArtboard(orange);
    await click(await row('Stack group'));
    const edgeX = Math.round(paintedEdge.x + paintedEdge.width);
    const edgeY = Math.round(paintedEdge.y + paintedEdge.height * .34);
    let outlinePixels = 0;
    for (let n=0; n<15 && outlinePixels<5; n++) {
      await delay(100);
      await shot('group-tight-visible-extent');
      const {stdout} = await exec('python3',['-c',`
from PIL import Image
import sys
p=Image.open(sys.argv[1]).convert('RGB')
x,y=map(int,sys.argv[2:])
patch=p.crop((x-4,y-9,x+5,y+10))
print(sum(1 for r,g,b in patch.getdata() if abs(r-13)<=12 and abs(g-153)<=14 and abs(b-255)<=14))
`,join(folder,'group-tight-visible-extent.png'),String(edgeX),String(edgeY)]);
      outlinePixels = Number(stdout);
    }
    assert.ok(outlinePixels>=5,'Selection right edge must hug the visible amber card, not the invisible child');
  }
  await cefBrowser(worker);
  console.log('Dragging layers up and down reordered authored siblings, preserved their click behavior and geometry, and saved with one-step Undo.');
}
