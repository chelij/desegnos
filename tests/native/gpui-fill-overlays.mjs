import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {execFileSync} from 'node:child_process';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {words,phrase} from './gpui-floating-panel.mjs';
const id=randomUUID(),peer=randomUUID(),marker=randomUUID();
const image='data:image/svg+xml;base64,'+Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 440 240"><rect width="220" height="240" fill="#00ff00"/><rect x="220" width="220" height="240" fill="#ffff00"/></svg>').toString('base64');
export const fillOverlaysFixture={name:'Fill overlays fixture',code:{html:`<!doctype html><html><body><main><div id="marker" data-d="${marker}" data-d-kind="box"></div><div id="photo" data-d="${id}" data-d-kind="box" data-d-name="Overlay target" class="card"></div><div id="peer" data-d="${peer}" data-d-kind="box" data-d-name="Unchanged peer" class="card"></div></main></body></html>`,css:`html,body{margin:0;background:#243649}main{position:relative;height:900px}#marker{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}.card{position:absolute;top:180px;width:440px;height:240px;background:url("${image}") center / contain no-repeat #00ff00}#photo{left:150px}#peer{left:710px}`,js:''},phone:{html:`<!doctype html><html><body><div data-d="${id}" data-d-kind="box" data-d-name="Phone box"></div></body></html>`,css:'div{background:#ccc}',js:''}};
export async function verifyFillOverlays({folder,path,input,shot,key,window,pixelBounds,cefBrowser}){
 const dock={left:window.x+window.width-270,right:window.x+window.width,top:window.y+65,bottom:window.y+window.height-28}, canvas={left:window.x+70,right:dock.left,top:window.y+65,bottom:window.y+window.height-40};
 const click=(x,y)=>input({action:'click',point:{x:Math.round(x),y:Math.round(y)}}),at=r=>click(r.left+r.width/2,r.top+r.height/2);
 const panel=async(name)=>{await shot(name);return words(join(folder,name+'.png'),dock)};
 const scroll=async(direction,count=3)=>{await input({action:'wheel',point:{x:dock.left+140,y:direction==='down'?dock.bottom-70:dock.top+160},direction,count});await delay(160)};
 await cefBrowser();let anchor;for(let i=0;i<12&&!anchor;i++){[anchor]=await pixelBounds([[165,31,229]],{...canvas,tolerance:3});if(!anchor)await delay(300)}assert.ok(anchor);
 const scale=anchor.width/100,world=(x,y)=>({x:Math.round(anchor.x+(x-40)*scale),y:Math.round(anchor.y+(y-40)*scale)}),points=[[220,230],[480,230],[780,230]].map(p=>world(...p));
 const deselect=async()=>{await click(canvas.right-40,canvas.bottom-35);await delay(180)},select=async()=>{await deselect();await click(points[0].x,points[0].y);await delay(320)};
 const save=async()=>{await key('s',['Control']);await delay(450);return JSON.parse(execFileSync('python3',['-c',`import json,sqlite3,sys\nfrom pathlib import Path\nwith sqlite3.connect(Path(sys.argv[1]).as_uri()+'?mode=ro',uri=True) as db:\n m=json.loads(db.execute('select v.manifest from head h join versions v on h.version=v.id').fetchone()[0]);print(json.dumps({k:db.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0].decode() for k,v in m.items() if k.startswith('code/')}))`,path],{encoding:'utf8'}))};
 const initial=await save(),desktop=Object.keys(initial).find(k=>k.endsWith('index.html')&&initial[k].includes('Overlay target'));assert.ok(desktop);const cssKey=desktop.replace('index.html','styles.css');
 const verify=(s,count)=>{assert.equal(new Set([...s[cssKey].matchAll(/--desegnos-fill-overlay-([0-9a-f-]{36})/g)].map(m=>m[1])).size,count);assert.ok(s[cssKey].includes(image));for(const k in initial)if(k!==cssKey)assert.equal(s[k],initial[k],'other layout and HTML unchanged')};
 const paint=async(name,expected)=>{await deselect();await shot(name);const p=JSON.parse(execFileSync('python3',['-c',`from PIL import Image\nimport json,sys\nim=Image.open(sys.argv[1]).convert('RGB');print(json.dumps([im.getpixel((p['x'],p['y'])) for p in json.loads(sys.argv[2])]))`,join(folder,name+'.png'),JSON.stringify(points)],{encoding:'utf8'}));assert.ok(p.every((rgb,i)=>rgb.every((v,j)=>Math.abs(v-expected[i][j])<=3)),`${name}: ${JSON.stringify(p)} != ${JSON.stringify(expected)}`);};
 const seek=async label=>{await scroll('up',10);for(let i=0;i<10;i++){let row=phrase(await panel('fill-row-'+label+'-'+i),label);if(row&&row.top>dock.top+35&&row.top<dock.bottom-25)return row;await scroll('down',3)}throw new Error(`Missing ${label}`)};
 const add=async()=>{await select();await scroll('up',10);let h;for(let i=0;i<10&&!h;i++){const rows=await panel('fill-add-'+i),a=phrase(rows,'Appearance');if(a)h=phrase(rows.filter(w=>w.top>a.top),'Add modifier');if(!h)await scroll('down',3)}assert.ok(h,'Appearance Add modifier');await at(h);await delay(300);let rows=await panel('fill-menu');const menu=()=>{let b=[...rows.keys()].map(i=>phrase(rows.slice(i,i+2),'Add modifier')).filter(Boolean).at(-1);return b?rows.filter(w=>w.top>b.top+8):rows};let p=phrase(menu(),'Fill overlay');for(let i=0;!p&&i<7;i++){let row=[...rows.keys()].map(j=>phrase(rows.slice(j,j+2),'Add modifier')).filter(Boolean).at(-1);await input({action:'wheel',point:{x:dock.left+135,y:Math.round(Math.min(dock.bottom-30,(row?.top??dock.bottom-160)+120))},direction:'down',count:2});await delay(140);rows=await panel('fill-menu-scroll-'+i);p=phrase(menu(),'Fill overlay')}assert.ok(p,'Fill overlay menu');await at(p);await delay(450);};
 const edit=async(label,value,below=0)=>{await select();const h=await seek(label);await shot('fill-field-'+label+'-'+value);await click(dock.left+(label.startsWith('Overlay')?143:150),h.top+h.height/2+below);await delay(200);await shot('fill-focus-'+label+'-'+value);await key('a',['Control']);await input({action:'text',text:String(value)});await delay(100);await shot('fill-draft-'+label+'-'+value);await key('Return');await delay(500);await shot('fill-commit-'+label+'-'+value);};
 await paint('fill-initial',[[0,255,0],[255,255,0],[0,255,0]]);
 await select();let layers=phrase(await panel('fill-initial-properties'),'Layers');if(layers){await click(dock.right-18,layers.top+layers.height/2);await delay(220)}
 await add();verify(await save(),1);await paint('fill-first-default',[[0,166,0],[166,166,0],[0,255,0]]);
 await edit('Overlay 1','#0000ff');await edit('Alpha','50');let first=await save();verify(first,1);await paint('fill-blue',[[0,128,128],[128,128,128],[0,255,0]]);
 await add();verify(await save(),2);await edit('Overlay 1','#ff0000');assert.match((await save())[cssKey],/linear-gradient\(\s*(?:#ff0000|red)\s*,\s*(?:#ff0000|red)\s*\)/i,'second overlay colour commits directly');await edit('Alpha','50');let both=await save();verify(both,2);await paint('fill-red-blue',[[128,64,64],[192,64,64],[0,255,0]]);
 await select();const row=await seek('Overlay 1');await click(dock.right-22,row.top+row.height/2);await delay(450);let removed=await save();verify(removed,1);await paint('fill-remove-top',[[0,128,128],[128,128,128],[0,255,0]]);
 await key('z',['Control']);await delay(400);assert.deepEqual(await save(),both);await paint('fill-undo',[[128,64,64],[192,64,64],[0,255,0]]);
 await edit('Fill','#ca8c45');const baseEdited=await save();verify(baseEdited,2);assert.match(baseEdited[cssKey],/background-color:\s*#ca8c45/i,'base colour commits without replacing existing image');await paint('fill-base-edited',[[128,64,64],[192,64,64],[0,255,0]]);
 await select();for(let i=0;i<2;i++){const current=await seek('Overlay 1');await click(dock.right-22,current.top+current.height/2);await delay(450)}
 const withoutOverlays=await save();verify(withoutOverlays,0);await paint('fill-empty-stack',[[0,255,0],[255,255,0],[0,255,0]]);
 await edit('Fill','#9a34c2');const finalBase=await save();verify(finalBase,0);assert.match(finalBase[cssKey],/background-color:\s*#9a34c2/i);await paint('fill-base-after-remove',[[0,255,0],[255,255,0],[0,255,0]]);
 await key('z',['Control']);await delay(400);assert.deepEqual(await save(),withoutOverlays);
 // A spotlight's center is part of the actual paint, not disposable
 // inspector metadata. Verify immediate persistence and stop editing.
 await add();const radial='radial-gradient(circle at 20% 30%, #ff0000 0%, transparent 100%)';await edit('Overlay 1',radial);const spot=await save();verify(spot,1);assert.match(spot[cssKey],/radial-gradient\(circle at 20% 30%/i,'off-center spotlight persists');
 await select();const spotRow=await seek('Overlay 1');await click(dock.right-47,spotRow.top+spotRow.height/2);await delay(350);let panelRows=await panel('fill-spotlight-panel');
 assert.ok(phrase(panelRows,'Add stop'),'gradient editor opens with its stop controls');
 const stop=panelRows.find(w=>/^#?ff0000$/i.test(w.text));
 const tabs=phrase(panelRows,'Solid')??phrase(panelRows,'Linear');assert.ok(tabs,'gradient mode row');
 // OCR may mistake a tiny leading # glyph for another character. The
 // stop color field starts immediately after the swatch under these tabs.
 await click(stop?stop.left+Math.max(8,stop.width/2):dock.left+50,stop?stop.top+stop.height/2:tabs.top+tabs.height/2+27);await delay(150);await key('a',['Control']);await input({action:'text',text:'#123456'});await key('Return');await delay(500);
 const editedSpot=await save();verify(editedSpot,1);assert.match(editedSpot[cssKey],/radial-gradient\(circle at 20% 30%,\s*#123456/i,'gradient stop edit must retain center');
 await key('z',['Control']);await delay(400);assert.deepEqual(await save(),spot);
 console.log('Actual stacked background image, overlay alpha/order, peer/Phone isolation, selective remove, base Fill before and after last removal, off-center spotlight and stop edit, exact one-step Undo.');
}
