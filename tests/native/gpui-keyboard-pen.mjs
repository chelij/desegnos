// A focused native control owns activation, but canvas Enter must still
// finish an active Pen draft (one history step).
import assert from 'node:assert/strict';
import {execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';
const exec=promisify(execFile);

export async function verifyKeyboardPen({path,input,shot,key,visibleArtboard,cefBrowser}){
 await cefBrowser();
 const read=async()=>{
   await key('s',['Control']);await delay(350);
   return JSON.parse((await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')},sort_keys=True))
`,path])).stdout);
 };
 const before=await read();
 const art=await visibleArtboard([23,42,68],{tolerance:3});
 const point=(u,v)=>({x:Math.round(art.x+u*art.width),y:Math.round(art.y+v*art.height)});
 const click=async p=>input({action:'click',point:p});
 await click(point(.68,.73));await delay(200);await key('p');await delay(220);
 for(const [u,v] of [[.58,.63],[.75,.73],[.9,.62]]){await click(point(u,v));await delay(120);}
 await key('Return');await delay(600);await shot('keyboard-pen-finished');
 const after=await read();const html=Object.entries(after).find(([k,v])=>k.endsWith('index.html')&&v.includes('data-d-kind="path"'));
 assert.ok(html,'Canvas-focused Return actually commits an authored vector path');
 assert.equal(Object.keys(after).length,Object.keys(before).length,'Pen does not create a new page/layout');
 await key('z',['Control']);await delay(500);
 assert.deepEqual(await read(),before,'Finished Pen path is one project Undo');
 await key('z',['Control','Shift']);await delay(500);
 assert.deepEqual(await read(),after,'Redo restores exact vector source');
 console.log('Canvas Pen: focused Return, committed source, single Undo/Redo');
}
