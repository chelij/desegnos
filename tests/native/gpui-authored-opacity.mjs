import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {promisify} from 'node:util';
import {phrase, words} from './gpui-floating-panel.mjs';
import {pickNone} from './gpui-boundary-background.mjs';

const exec = promisify(execFile);
const shape = {id:randomUUID(),name:'Authored paint target',color:'#e42c40',rect:{x:225,y:200,width:220,height:154}};
const original = [228,44,64], covered = [24,39,68];
export const authoredOpacityFixture = {
  name:'Authored opacity fixture',shape,
  code:{
    html:`<!doctype html><body><main><div id="logo" data-desegnos-id="${shape.id}"></div></main></body>`,
    css:'html,body{margin:0;background:#182744}#logo{position:absolute;left:225px;top:200px;width:220px;height:154px;background:#e42c40;}#logo:hover{cursor:pointer}',
    js:'',
  },
};

export async function verifyAuthoredOpacity({folder,input,shot,key,window,visibleArtboard,waitForCanvasPixel,cefBrowser}) {
  const art = await visibleArtboard(original);
  const point = {x:Math.round(art.x+art.width/2),y:Math.round(art.y+art.height/2)};
  const worker = await cefBrowser();
  await input({action:'click',point});
  await delay(550);
  await shot('authored-opacity-controls');
  const right = window.x+window.width;
  const bounds = {left:right-265,top:window.y+65,right,bottom:window.y+window.height-45};
  const image = join(folder,'authored-opacity-controls.png');
  const layers = phrase(await words(image,bounds),'Layers');
  assert.ok(layers,'Collapse Layers to expose the Appearance controls');
  await input({action:'click',point:{x:right-18,y:layers.top+layers.height/2}});
  await delay(300);
  await shot('authored-opacity-controls');
  const labels = await words(image,bounds);
  const opacity = phrase(labels,'Opacity');
  assert.ok(opacity,'The selected layer exposes Opacity in its Appearance inspector');
  const field = labels.find(word=>Math.abs(word.top-opacity.top)<7
    && word.left>opacity.left+65 && /^100(?:%|\.0)?$/.test(word.text));
  assert.ok(field,`The opacity field shows 100: ${labels.map(label=>label.text).join(' ')}`);
  await input({action:'click',point:{x:field.left+field.width/2,y:field.top+field.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'25'});
  await key('Return');
  const blended = original.map((value,i)=>Math.round(value*.25+covered[i]*.75));
  await waitForCanvasPixel(point,blended,'An authored layer must visibly composite at 25% opacity',4500,3);
  await input({action:'click',point});
  await delay(200);
  await key('z',['Control']);
  await waitForCanvasPixel(point,original,'Undo must restore the original authored pixels',4500,2);
  await key('z',['Control','Shift']);
  await waitForCanvasPixel(point,blended,'Redo must restore the edited opacity',4500,3);
  await cefBrowser(worker);
  await key('s',['Control']);
  const saved = async () => JSON.parse((await exec('python3',['-c',`
import json,re,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
    part=lambda tag: db.execute('select bytes from blobs where hash=?',(manifest[tag],)).fetchone()[0].decode()
    size=json.loads(part(next(tag for tag in manifest if tag.startswith('boundary/'))))['sizes'][0]
    css=part('code/'+size['id']+'/styles.css')
    if 'elements' in size:
        layer=next(e for e in size['elements'] if e['id']==sys.argv[2])
        print(json.dumps([layer['style']['opacity'],css,layer['style'].get('fill')]))
    else:
        opacity,fill=1.0,None
        for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\}]*)\\}',css):
            if '#logo' in sel or sys.argv[2] in sel:
                if m:=re.search(r'(?:^|;)\\s*opacity\\s*:\\s*([\\d.]+)',body): opacity=float(m.group(1))
                if m:=re.search(r'(?:^|;)\\s*background(?:-color)?\\s*:\\s*([^;!]+)',body):
                    val=m.group(1).strip()
                    fill=None if val in ('none','transparent') else val
        print(json.dumps([opacity,css,fill]))
`,join(folder,'projects','authored-opacity.desegnos'),shape.id])).stdout);
  let stored;
  for (let i=0;i<25;i++) {
    stored=await saved();
    if (stored[0]===.25) break;
    await delay(120);
  }
  assert.equal(stored[0],.25);
  assert.ok(stored[1].startsWith(authoredOpacityFixture.code.css));
  assert.match(stored[1], /opacity:\s*0\.25(?:\s*!important)?;/);
  const fill = phrase(labels,'Fill');
  assert.ok(fill,'The authored layer has a Fill picker');
  await pickNone({folder,input,shot,window},{x:fill.left+89,y:fill.top+fill.height/2},'authored-fill');
  await waitForCanvasPixel(point,covered,'Fill None must reveal the background on the live authored canvas',4500,3);
  await key('s',['Control']);
  for (let i=0;i<25;i++) {
    stored=await saved();
    if (stored[2]===null) break;
    await delay(120);
  }
  assert.equal(stored[2],null,'None must remove the stored fill rather than setting a transparent hex');
  assert.equal(stored[0],.25,'Clearing fill must preserve opacity');
  await key('z',['Control']);
  await waitForCanvasPixel(point,blended,'One Undo must bring back the cleared authored fill',4000,3);
  console.log('Authored opacity and Fill None update CEF, survive Undo, and save to CSS.');
}
