// Actual substring formatting, toolbar focus, project history, and source isolation.
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {promisify} from 'node:util';
import {execFile} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {phrase,words} from './gpui-floating-panel.mjs';
const exec=promisify(execFile);
const id=randomUUID(), peer=randomUUID(), colour=[237,225,118], pinRgb=[172,39,218], phoneRgb=[164,207,184];
export const richInlineFixture={
  name:'Inline rich fixture',
  pin:{id:randomUUID(),name:'Rich test violet',value:'#ac27da'},
  code:{
    html:`<!doctype html><html><body><p data-d="${id}" data-d-name="Rich paragraph" data-d-kind="text" id="rich">Alpha beta gamma delta</p><p data-d="${peer}" data-d-kind="text" id="peer">Peer unchanged</p></body></html>`,
    css:`html,body{margin:0;background:#172a44}#rich{position:absolute;left:180px;top:260px;width:850px;height:140px;background:rgb(${colour});font:400 36px/1.5 monospace;color:#202020;margin:0;padding:10px;box-sizing:border-box}#peer{position:absolute;left:180px;top:520px;color:white;font:28px monospace;margin:0}`,
    js:'/* rich control */',
  },
  phone:{
    html:`<!doctype html><html><body><p data-d="${id}" data-d-name="Phone paragraph" data-d-kind="text" id="phone">Phone sample text</p></body></html>`,
    css:`html,body{margin:0;background:#eef1ed}#phone{position:absolute;left:20px;top:140px;width:340px;height:130px;margin:0;padding:8px;background:rgb(${phoneRgb});color:#202020;font:400 25px/1.4 monospace;box-sizing:border-box}`,
    js:'',
  },
};
export async function verifyRichInline({folder,path,input,shot,key,window,visibleArtboard,pixelBounds,cefBrowser}){
  await cefBrowser();
  const rect=await visibleArtboard(colour,{tolerance:3});
  const read=async()=>{
    await key('s',['Control']);await delay(400);
    const {stdout}=await exec('python3',['-c',`
import json,sqlite3,sys
from pathlib import Path
with sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:
 m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0])
 print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')},sort_keys=True))
`,path]);
    return JSON.parse(stdout);
  };
  const root=await read(), htmlKey=Object.keys(root).find(k=>root[k].includes('Alpha beta gamma delta'));
  assert.ok(htmlKey);
  const point={x:Math.round(rect.x+rect.width*0.35),y:Math.round(rect.y+rect.height*0.45)};
  await input({action:'click',point,count:2});await delay(250);
  await key('Home');
  await input({action:'key',key:'Right',modifiers:['Shift'],count:10});
  const locate=async(label)=>{
    for(let i=0;i<6;i++){
      await delay(150);await shot('rich-format-bar');
      const rows=await words(join(folder,'rich-format-bar.png'),{left:window.x+45,top:window.y+60,right:window.x+window.width-250,bottom:window.y+window.height-30});
      const found=phrase(rows,label);
      if(found)return found;
    }
    assert.fail(label+' must be visible in the contextual canvas bar');
  };
  const bold=await locate('Bold');
  await input({action:'click',point:{x:Math.round(bold.left+bold.width/2),y:Math.round(bold.top+bold.height/2)}});
  await delay(200);
  await key('i',['Control']);await delay(180);
  await key('u',['Control']);await delay(180);
  await key('Return',['Control']);await delay(450);
  const next=await read();
  assert.ok(next[htmlKey].includes('<strong><em><u>Alpha beta</u></em></strong> gamma delta'),next[htmlKey]);
  for(const k of Object.keys(root))if(k!==htmlKey)assert.equal(next[k],root[k],k+' unchanged');
  assert.equal(next[htmlKey].replace('<strong><em><u>Alpha beta</u></em></strong>','Alpha beta'),root[htmlKey]);
  await key('z',['Control']);await delay(400);assert.deepEqual(await read(),root,'One project Undo restores exact original');
  await key('z',['Control','Shift']);await delay(400);assert.deepEqual(await read(),next,'Redo restores exact semantic formatting');
  await input({action:'click',point,count:2});await delay(250);
  await key('Home');await input({action:'key',key:'Right',modifiers:['Shift'],count:10});
  const colourButton=await locate('Colour');
  await input({action:'click',point:{x:Math.round(colourButton.left+colourButton.width/2),y:Math.round(colourButton.top+colourButton.height/2)}});
  await delay(300);
  const [swatch]=await pixelBounds([pinRgb],{left:window.x+75,top:window.y+40,right:window.x+window.width-270,bottom:window.y+window.height-25,tolerance:2});
  assert.ok(swatch,'Pinned colour is available from the contextual picker');
  await input({action:'click',point:{x:Math.round(swatch.x+swatch.width/2),y:Math.round(swatch.y+swatch.height/2)}});
  await delay(250);await key('Right');await delay(250);
  const [live]=await pixelBounds([pinRgb],{left:rect.x,top:rect.y,right:rect.x+rect.width,bottom:rect.y+rect.height,tolerance:12});
  assert.ok(live,'Newly applied pin must paint before committing the inline edit');
  await key('Home');await input({action:'key',key:'Right',modifiers:['Shift'],count:10});
  await key('k',['Control']);await delay(250);await input({action:'text',text:'/test-link'});
  const apply=await locate('Apply');
  await input({action:'click',point:{x:Math.round(apply.left+apply.width/2),y:Math.round(apply.top+apply.height/2)}});
  await delay(200);await key('Return',['Control']);await delay(450);
  const pinned=await read();
  assert.ok(pinned[htmlKey].includes('href="/test-link"')&&pinned[htmlKey].includes('var(--colour-'+richInlineFixture.pin.id+')'),pinned[htmlKey]);
  for(const k of Object.keys(root))if(k!==htmlKey)assert.equal(pinned[k],root[k],k+' unchanged');
  const [committed]=await pixelBounds([pinRgb],{left:rect.x,top:rect.y,right:rect.x+rect.width,bottom:rect.y+rect.height,tolerance:12});
  assert.ok(committed,'Pinned glyph paint persists after commit and Save');
  const phoneKey=Object.keys(root).find(k=>root[k].includes('Phone sample text'));
  const phone=await visibleArtboard(phoneRgb,{tolerance:3});
  const phonePoint={x:Math.round(phone.x+phone.width*0.3),y:Math.round(phone.y+phone.height*0.3)};
  for(let i=0;i<4;i++){
    await input({action:'click',point:phonePoint});await delay(250);
    await input({action:'click',point:phonePoint,count:2});await delay(250);
    await key('Home',['Control']);await input({action:'key',key:'Right',modifiers:['Shift'],count:5});
    await locate('Italic');
    await key('i',['Control']);
    // The click must commit the old same-ID layout before switching; an
    // immediate Save must queue after that edit, not read the old revision.
    await input({action:'click',point});const state=await read();
    assert.equal(state[htmlKey],pinned[htmlKey],'Desktop source unchanged by Phone edit');
    assert.ok(state[phoneKey].includes(i%2===0?'<em>Phone</em> sample text':'Phone sample text'),`Rapid layout toggle ${i+1}: ${state[phoneKey]}`);
  }
  console.log('Inline rich formatting: actual range bar, mouse Bold, Ctrl+I/U, exact history, new pinned-colour paint/link, four rapid same-ID layout commits.');
}
