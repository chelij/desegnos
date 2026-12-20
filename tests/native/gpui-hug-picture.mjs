import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {randomUUID} from 'node:crypto';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words} from './gpui-floating-panel.mjs';

const exec=promisify(execFile);
export const logoProjectName='Hug Logo Fixture';
export const logoFixture={
  id:randomUUID(),kind:'image',name:'Imported logo',color:null,
  sizing:{width:'fit',height:'fixed'},
  rect:{x:265,y:210,width:680,height:64},
  pictureDataUri:'data:image/svg+xml;base64,'+Buffer.from(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 384 128"><rect width="384" height="128" fill="#1ed28c"/></svg>',
  ).toString('base64'),
};

export async function verifyHugPicture({input,shot,key,window,folder,path,pixelBounds}) {
  async function until(read,accept,message) {
    const deadline=Date.now()+6000;
    let last;
    do {
      last=await read();
      if(accept(last)) return last;
      await delay(160);
    } while(Date.now()<deadline);
    assert.fail(message+': '+JSON.stringify(last));
  }
  const color=[30,210,140];
  const picture=async()=>(await pixelBounds([color],{tolerance:6}))[0];
  const before=await until(picture,p=>p?.width>25,'original logo paints in CEF');
  await input({action:'click',point:{x:before.x+before.width/2,y:before.y+before.height/2}});
  const right=window.x+window.width;
  const region={left:right-290,right,top:window.y+120,bottom:window.y+370};
  await shot('hug-logo-properties');
  const labels=await words(join(folder,'hug-logo-properties.png'),region);
  const field=labels.find(word=>word.text.replace(/:$/,'').toLowerCase()==='width');
  assert.ok(field,'Width row appears for the selected image');
  const saved=async()=>JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
with sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id where h.branch='Main'").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith('boundary/'))
    layout=json.loads(db.execute('select bytes from blobs where hash=?',(part,)).fetchone()[0])["sizes"][0]
    layer=next(e for e in layout["elements"] if e["id"]==sys.argv[2])
    print(json.dumps({"width":layer["rect"]["width"],"height":layer["rect"]["height"],"sizing":layer["style"].get("sizing",{}).get("width")}))
`,path,logoFixture.id])).stdout);
  assert.deepEqual(await saved(),{width:192,height:64,sizing:'fit'},
    'An existing Hug value keeps its measured dimensions when the inspector opens');
  await input({action:'click',point:{x:field.left+96,y:field.top+field.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'380'});
  await key('Return');
  await delay(350);
  await key('s',['Control']);
  const fixed=await until(saved,v=>v.sizing==='fixed','typing a width sets that dimension to Fixed');
  assert.deepEqual(fixed,{width:380,height:64,sizing:'fixed'},'Only the typed dimension changed');

  // The stretched fixed frame centers the SVG; Hug puts it back on the left edge.
  const shift=(380-192)/2*before.height/64;
  const fits=p=>p&&Math.abs(p.x-before.x-shift)<=6&&Math.abs(p.width-before.width)<=3;
  // Deselect within Desktop so GPUI handles cannot hide the SVG’s edge pixels.
  await input({action:'click',point:{x:window.x+490,y:window.y+503}});
  const paint=await until(picture,fits,'live canvas paints the logo in the fixed box');
  assert.ok(Math.abs(paint.height-before.height)<=2,
    'Fixed width did not alter the height: '+JSON.stringify({before,paint}));
  await key('z',['Control']);
  await until(picture,p=>p&&Math.abs(p.x-before.x)<=3,'one Undo restores the prior Hug mode');
  await key('s',['Control']);
  await until(saved,v=>v.sizing==='fit'&&v.width===192,'Undo restores both the size and its mode');
  await key('z',['Control','Shift']);
  await until(picture,fits,'one Redo restores the typed width');
  await key('s',['Control']);
  await delay(450);
  await shot('hug-logo-saved');
  console.log('Existing Hug is preserved; typing a Fixed width works, and Undo/Redo restores both modes.');
}
