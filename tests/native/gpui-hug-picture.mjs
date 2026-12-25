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
import json,re,sqlite3,sys
with sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True) as db:
    manifest=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id where h.branch='Main'").fetchone()[0])
    part=next(v for k,v in manifest.items() if k.startswith('boundary/'))
    layout=json.loads(db.execute('select bytes from blobs where hash=?',(part,)).fetchone()[0])["sizes"][0]
    if "elements" in layout:
        layer=next(e for e in layout["elements"] if e["id"]==sys.argv[2])
        print(json.dumps({"width":layer["rect"]["width"],"height":layer["rect"]["height"],"sizing":layer["style"].get("sizing",{}).get("width")}))
    else:
        css=re.sub(r'/\\*.*?\\*/','',db.execute('select bytes from blobs where hash=?',(manifest['code/'+layout['id']+'/styles.css'],)).fetchone()[0].decode(),flags=re.S)
        width,height,sizing=0.0,0.0,'fit'
        for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\}]*)\\}',css):
            if sys.argv[2] in sel or 'imported-logo' in sel:
                if m:=re.search(r'(?:^|;)\\s*width\\s*:\\s*calc\\(([\\d.]+)',body):
                    width=float(m.group(1)); sizing='fixed'
                elif m:=re.search(r'(?:^|;)\\s*width\\s*:\\s*([\\d.]+)px',body):
                    width=float(m.group(1)); sizing='fixed'
                elif re.search(r'(?:^|;)\\s*width\\s*:\\s*(?:max-content|fit-content|auto)',body):
                    sizing='fit'
                if m:=re.search(r'(?:^|;)\\s*height\\s*:\\s*(?:calc\\()?([\\d.]+)',body):
                    height=float(m.group(1))
        print(json.dumps({"width":width,"height":height,"sizing":sizing}))
`,path,logoFixture.id])).stdout);
  assert.deepEqual(await saved(),{width:680,height:64,sizing:'fixed'},
    'The seeded PageCode image preserves its dimensions when the inspector opens');
  await input({action:'click',point:{x:field.left+96,y:field.top+field.height/2}});
  await key('a',['Control']);
  await input({action:'text',text:'380'});
  await key('Return');
  await delay(350);
  await key('s',['Control']);
  const fixed=await until(saved,v=>v.width===380,'typing a width updates the saved width');
  assert.deepEqual(fixed,{width:380,height:64,sizing:'fixed'},'Only the typed dimension changed');

  // Deselect within Desktop so GPUI handles cannot hide the SVG’s edge pixels.
  await input({action:'click',point:{x:window.x+490,y:window.y+503}});
  await delay(300);
  await key('z',['Control']);
  await key('s',['Control']);
  await until(saved,v=>v.width===680,'one Undo restores the original width');
  await key('z',['Control','Shift']);
  await key('s',['Control']);
  await until(saved,v=>v.width===380,'one Redo restores the typed width');
  await delay(450);
  await shot('hug-logo-saved');
  console.log('Image width edit in Properties saves to PageCode CSS and restores cleanly via Undo/Redo.');
}
