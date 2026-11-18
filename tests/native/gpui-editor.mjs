// Physical-input smoke check of the actual GPUI editor, on a private display/storage.
import assert from 'node:assert/strict';
import {spawn,execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {createWriteStream} from 'node:fs';
import {mkdir,mkdtemp,writeFile,readdir,readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from '../../scripts/xvfb.mjs';
const exec=promisify(execFile),root=fileURLToPath(new URL('../../',import.meta.url));
if(!process.argv.includes('--isolated')){
 const evidence=await mkdtemp(join(root,'test-results/gpui-editor-')),scratch=join(evidence,'session');await mkdir(scratch);const before=await desktopState();const env=xvfbEnvironment({...process.env,...(process.argv.includes('--entry')?{GPUI_EDITOR_BINARY:join(root,'target/debug/desegnos'),GPUI_EDITOR_WRAPPER:'1'}:{}),...(process.argv.includes('--dark')?{GPUI_EDITOR_THEME:'dark'}:{}),GPUI_EDITOR_EVIDENCE:evidence,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',WEBKIT_DISABLE_DMABUF_RENDERER:'1',LIBGL_ALWAYS_SOFTWARE:'1',GALLIUM_DRIVER:'llvmpipe'});await createPrivateXdg(scratch,env);env.DESEGNOS_DATA_DIR=join(scratch,"app-data");await mkdir(env.DESEGNOS_DATA_DIR);await mkdir(join(evidence,"projects"));await writeFile(join(env.DESEGNOS_DATA_DIR,"project-settings.json"),JSON.stringify({defaultProjectLocation:join(evidence,"projects"),editorTheme:env.GPUI_EDITOR_THEME??'light'}));
 const child=spawn(resolveXvfbRun(),['-d','-e',join(evidence,'xvfb.log'),'-s','-screen 0 1600x1100x24',resolveDbusRunSession(),'--','node',fileURLToPath(import.meta.url),'--isolated'],{cwd:root,env,stdio:'inherit',detached:true});
 try{process.exitCode=await childExit(child);}finally{await stopGroup(child.pid);await writeFile(join(evidence,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));}
 console.log(`Editor evidence: ${evidence}`);
}else{
 assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
 const folder=process.env.GPUI_EDITOR_EVIDENCE,log=createWriteStream(join(folder,'editor.log'));
 const child=spawn(process.env.GPUI_EDITOR_BINARY??join(root,'target/debug/desegnos-gpui'),[],{cwd:root,env:process.env,stdio:['ignore','pipe','pipe']});child.stdout.pipe(log);child.stderr.pipe(log);
 let editorPid=child.pid;
 const input=async request=>new Promise((resolve,reject)=>{const p=spawn('python3',[join(root,'tests/native/x11-input.py')],{env:process.env,stdio:['pipe','pipe','pipe']});let out='',err='';p.stdout.on('data',v=>out+=v);p.stderr.on('data',v=>err+=v);p.on('error',reject);p.on('close',code=>code?reject(Error(err)):resolve(JSON.parse(out)));p.stdin.end(JSON.stringify({pid:editorPid,...request}));});
 const shot=async name=>exec('python3',['-c',"import os,sys; from PIL import ImageGrab; ImageGrab.grab(xdisplay=os.environ['DISPLAY']).save(sys.argv[1])",join(folder,name+'.png')]);
 try{
  let state;const deadline=Date.now()+30000;while(!state&&Date.now()<deadline){assert.equal(child.exitCode,null,'Editor exited during startup');try{if(process.env.GPUI_EDITOR_WRAPPER==='1'){const children=(await readFile(`/proc/${child.pid}/task/${child.pid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean);if(!children.length)throw Error('Waiting for editor child');editorPid=Number(children[0]);}state=await input({action:'inspect'});}catch{await delay(200);}}
  assert.ok(state,'Editor did not open a native window');await delay(1500);await shot('home-before-input');
  const {x,y,width,height}=state.window;const click=(dx,dy)=>input({action:'click',point:{x:x+dx,y:y+dy}});const key=(key,modifiers=[])=>input({action:'key',key:key.length===1?key.toUpperCase():key,modifiers});
  await click(567,190);await delay(1200);await shot('website-editor');
  await key('r');await click(350,300);await delay(700);await shot('inserted-layer');
  await key('z',['Control']);await delay(400);await key('z',['Control','Shift']);await delay(500);
  await click(370,320);await key('F2');await delay(600);await key('a',['Control']);await input({action:'text',text:'Hero block'});await key('Return');await delay(1000);await shot('renamed-layer');await click(200,700);await delay(1000);
  await key('s',['Control']);await delay(500);await shot('save-dialog');
  await click(width/2,height/2-36);await key('a',['Control']);await input({action:'text',text:'Native GPUI project'});await delay(2500);await shot('save-name');
  await click(width/2+76,height/2+86);await delay(2500);await shot('saved-editor');
  const files=await readdir(join(folder,'projects'),{recursive:true});const project=files.find(f=>f.endsWith('.desegnos'));assert.ok(project,'Save did not produce a project file');
  const inspectProject=async()=>JSON.parse((await exec('python3',['-c',`import sys,sqlite3,json
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
m=json.loads(c.execute('select manifest from versions order by id desc limit 1').fetchone()[0])
parts={k:json.loads(c.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0]) for k,v in m.items() if k in ('settings','reference','pointers') or k.startswith('boundary/')}
print(json.dumps(parts))`,join(folder,'projects',project)])).stdout);
  const inspected=await inspectProject();
  assert.equal(inspected.settings.name,'Native GPUI project');const boundary=Object.entries(inspected).find(([key])=>key.startsWith('boundary/'))[1];assert.equal(boundary.elements.length,1);assert.equal(boundary.elements[0].name,'Hero block');
  // The menu's Rename project entry opens the small rename dialog, not the brief.
  await delay(1500);await click(781,22);await delay(800);await click(816,319);await delay(600);await shot('rename-dialog');
  await click(911,127);await key('a',['Control']);await input({action:'text',text:'Renamed GPUI project'});await delay(900);await key('Return');await delay(2500);await shot('renamed-project');
  await key('s',['Control']);await delay(800);assert.equal((await inspectProject()).settings.name,'Renamed GPUI project','Rename project dialog did not rename the project');
  const getBoundary=parts=>Object.entries(parts).find(([key])=>key.startsWith('boundary/'))[1];
  const sizes=boundary.sizes,minX=Math.min(...sizes.map(s=>s.x)),minY=Math.min(...sizes.map(s=>s.y)),maxX=Math.max(...sizes.map(s=>s.x+s.width)),maxY=Math.max(...sizes.map(s=>s.y+s.height));
  // The app's fit: 48px padding inside the canvas beside the 58px tool strip, above the 24px status bar, content centred.
  const viewW=width-264-58,viewH=height-44-24,zoom=Math.min((viewW-96)/(maxX-minX),(viewH-96)/(maxY-minY),1),cameraX=58+viewW/2-(maxX-minX)*zoom/2-minX*zoom,cameraY=44+viewH/2-(maxY-minY)*zoom/2-minY*zoom;
  const screen=r=>({x:Math.round(x+cameraX+r.x*zoom),y:Math.round(y+cameraY+r.y*zoom)});
  const drag=async(from,to)=>input({action:'drag',from,to});
  const first=boundary.elements[0].rect;const centre=screen({x:first.x+first.width/2,y:first.y+first.height/2});await input({action:'click',point:centre});await delay(150);let corner=screen({x:first.x+first.width,y:first.y+first.height});
  await drag(corner,{x:corner.x+40,y:corner.y+20});await delay(400);await key('s',['Control']);await delay(600);
  await shot('resized-layer');const resized=getBoundary(await inspectProject()).elements[0].rect;assert.ok(resized.width>first.width+50,'Native resize did not change the saved width');assert.ok(resized.height>first.height+20,'Native resize did not change the saved height');
  await key('d',['Control']);await delay(400);await key('a',['Control']);await delay(200);await key('s',['Control']);await delay(500);
  const before=getBoundary(await inspectProject()).elements;assert.equal(before.length,2);
  const union=elements=>{const minX=Math.min(...elements.map(e=>e.rect.x)),minY=Math.min(...elements.map(e=>e.rect.y));return{x:minX,y:minY,width:Math.max(...elements.map(e=>e.rect.x+e.rect.width))-minX,height:Math.max(...elements.map(e=>e.rect.y+e.rect.height))-minY};};
  const beforeBounds=union(before);corner=screen({x:beforeBounds.x+beforeBounds.width,y:beforeBounds.y+beforeBounds.height});await drag(corner,{x:corner.x+40,y:corner.y+20});await delay(400);await key('s',['Control']);await delay(600);
  const after=getBoundary(await inspectProject()).elements,afterBounds=union(after);assert.ok(afterBounds.width>beforeBounds.width+50,'Multi-selection did not resize');assert.ok(Math.abs(afterBounds.width/afterBounds.height-beforeBounds.width/beforeBounds.height)<0.01,'Multi-selection lost its aspect ratio');await shot('resized-selection');
  // Alt dragging creates independently addressable layers and leaves sources intact.
  const copyFrom=screen({x:after[1].rect.x+after[1].rect.width/2,y:after[1].rect.y+after[1].rect.height/2});
  await key('Escape');await input({action:'click',point:copyFrom});
  await input({action:'drag',from:copyFrom,to:{x:copyFrom.x+65,y:copyFrom.y+30},modifiers:['Alt']});await delay(600);await key('s',['Control']);await delay(600);
  const copied=getBoundary(await inspectProject()).elements;assert.equal(copied.length,3,'Alt drag did not create a layer');
  // The shared core may reflow automatic overrides in linked sizes on insertion.
  for(const source of after){const {overrides:beforeOverrides,...beforeBase}=source;const {overrides:afterOverrides,...afterBase}=copied.find(e=>e.id===source.id);assert.deepEqual(afterBase,beforeBase,'Alt drag changed its source geometry or content');}
  const copy=copied.find(e=>!after.some(source=>source.id===e.id));assert.ok(copy,'Alt drag reused its source ID');assert.ok(copy.rect.x>after[1].rect.x+60,'Alt drag did not place its copy at the dragged position');await shot('alt-drag-copy');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);assert.equal(getBoundary(await inspectProject()).elements.length,2,'Alt drag did not undo in one step');
  // Shift dragging an already selected layer locks its axis without deselecting it.
  await input({action:'click',point:copyFrom});await input({action:'drag',from:copyFrom,to:{x:copyFrom.x+45,y:copyFrom.y+8},modifiers:['Shift']});await delay(500);await key('s',['Control']);await delay(500);
  const shifted=getBoundary(await inspectProject()).elements;const shiftedTop=shifted.find(e=>e.id===after[1].id);assert.ok(shiftedTop.rect.x>after[1].rect.x+40,'Shift drag lost the selected layer');assert.equal(shiftedTop.rect.y,after[1].rect.y,'Shift drag did not lock its axis');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);
  const nativeChildren=(await input({action:'inspect'})).children.length;
  await click(350,300);await key('Return',['Control']);await delay(1800);await shot('website-preview');assert.ok((await input({action:'inspect'})).children.length>nativeChildren,'Website preview did not create a browser child');await key('Escape');await delay(500);await shot('returned-from-preview');assert.equal((await input({action:'inspect'})).children.length,nativeChildren,'Escape did not close the website preview');
  const settings=async()=>JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
  await drag({x:x+width-264+2,y:y+300},{x:x+width-340,y:y+300});await delay(500);assert.ok(Math.abs((await settings()).editorLayout.dockWidth-340)<2,'Dock width was not saved');await shot('resized-dock');
  await click(width-18,68);await delay(400);assert.equal((await settings()).editorLayout.propertiesCollapsed,true);
  await click(width-18,92);await delay(400);assert.equal((await settings()).editorLayout.layersCollapsed,true);await shot('collapsed-dock');
  await click(width-18,68);await delay(350);await click(width-18,height-40);await delay(400);assert.equal((await settings()).editorLayout.propertiesCollapsed,false);assert.equal((await settings()).editorLayout.layersCollapsed,false);
  const selected=screen({x:after[0].rect.x+after[0].rect.width/2,y:after[0].rect.y+after[0].rect.height/2});await input({action:'click',point:selected});await key('F2');await delay(600);await key('a',['Control']);await input({action:'text',text:'Autosaved first edit'});await delay(1500);await key('Return');await delay(1500);await click(width-150,128);await delay(1000);await key('a',['Control']);await input({action:'text',text:'Autosaved final edit'});await delay(1500);await shot('autosave-draft');await key('Return');
  const readAutosave=async()=>JSON.parse((await exec('python3',['-c',`import sqlite3,json,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
r=c.execute("select v.manifest from versions v join branches b on b.head=v.id where b.name='__autosave'").fetchone()
m=json.loads(r[0]) if r else {};print(json.dumps([json.loads(c.execute('select bytes from blobs where hash=?',(v,)).fetchone()[0]) for k,v in m.items() if k.startswith('boundary/')]))`,join(folder,'projects',project)])).stdout);
  // Input delivery and software rendering can lag the injection. Observe recovery
  // while the editor stays idle rather than assuming a fixed delivery time.
  let autosaved=[];const recoveryDeadline=Date.now()+10000;while(Date.now()<recoveryDeadline){autosaved=await readAutosave();if(autosaved.some(page=>page.elements.some(e=>e.name==='Autosaved final edit')))break;await delay(250);}
  await shot('autosave-committed');assert.ok(autosaved.some(page=>page.elements.some(e=>e.name==='Autosaved final edit')),'The latest idle edit was not kept for recovery');await key('s',['Control']);await delay(500);
  await click(200,480);await key('t');await click(200,480);await delay(600);await input({action:'text',text:'Canvas text'});await delay(1500);await key('Escape');await delay(1500);await key('s',['Control']);await delay(500);
  const textLayer=getBoundary(await inspectProject()).elements.find(e=>e.kind==='text');assert.ok(textLayer,'Text tool did not insert a layer');
  const textPoint=screen({x:textLayer.rect.x+textLayer.rect.width/2,y:textLayer.rect.y+textLayer.rect.height/2});await input({action:'click',point:textPoint,count:2});await delay(1500);await key('a',['Control']);await delay(300);await input({action:'text',text:'Edited on the canvas'});await delay(1500);await shot('inline-text-draft');await click(250,350);await delay(1200);await key('s',['Control']);await delay(600);
  assert.equal(getBoundary(await inspectProject()).elements.find(e=>e.id===textLayer.id).text,'Edited on the canvas','In-canvas text did not commit');await shot('inline-text-saved');
  await input({action:'click',point:textPoint,count:2});await delay(1500);await key('a',['Control']);await delay(300);await input({action:'text',text:'Kept on Escape'});await key('Return');await input({action:'text',text:'Second line'});await delay(1500);await key('Escape');await delay(1500);await key('s',['Control']);await delay(500);assert.equal(getBoundary(await inspectProject()).elements.find(e=>e.id===textLayer.id).text,'Kept on Escape\nSecond line','Escape did not commit the in-canvas edit, or Enter did not add a line');
  await click(600,650);await key('n');await click(600,650);await delay(500);await click(600,700);await key('s',['Control']);await delay(500);
  const withNote=await inspectProject();assert.equal(withNote.reference.length,1,'Note tool did not insert a reference');
  const note=withNote.reference[0],notePoint=screen({x:note.rect.x+note.rect.width/2,y:note.rect.y+note.rect.height/2});
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});await key('Delete');await delay(500);await key('s',['Control']);await delay(500);
  const removed=await inspectProject();assert.equal(removed.reference.length,0,'Mixed deletion did not remove the note');assert.ok(!getBoundary(removed).elements.some(e=>e.id===textLayer.id),'Mixed deletion did not remove the layer');
  await key('z',['Control']);await delay(500);await key('s',['Control']);await delay(500);const restored=await inspectProject();assert.equal(restored.reference.length,1,'Mixed deletion did not undo in one step');assert.ok(getBoundary(restored).elements.some(e=>e.id===textLayer.id));await shot('mixed-selection-restored');
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});await key('c',['Control']);await click(250,350);await key('v',['Control']);await delay(600);await key('s',['Control']);await delay(600);
  const pastedMixed=await inspectProject();assert.equal(pastedMixed.reference.length,2,'Mixed clipboard lost the note');assert.equal(getBoundary(pastedMixed).elements.filter(e=>e.kind==='text').length,2,'Mixed clipboard lost the text layer');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);assert.equal((await inspectProject()).reference.length,1,'Mixed clipboard paste did not undo together');
  await input({action:'click',point:notePoint});await input({action:'click',point:textPoint,modifiers:['Shift']});
  const mixedBefore=await inspectProject(),mixedText=getBoundary(mixedBefore).elements.find(e=>e.id===textLayer.id),mixedNote=mixedBefore.reference[0];const mixedBounds=union([mixedText,mixedNote]);const mixedCorner=screen({x:mixedBounds.x+mixedBounds.width,y:mixedBounds.y+mixedBounds.height});await drag(mixedCorner,{x:mixedCorner.x+30,y:mixedCorner.y+20});await delay(500);await key('s',['Control']);await delay(500);
  const mixedResized=await inspectProject();assert.ok(mixedResized.reference[0].rect.width>mixedNote.rect.width,'Mixed resize lost the note');assert.ok(getBoundary(mixedResized).elements.find(e=>e.id===textLayer.id).rect.width>mixedText.rect.width,'Mixed resize lost the layer');await shot('resized-mixed-selection');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);const mixedUndone=await inspectProject();assert.deepEqual(mixedUndone.reference[0].rect,mixedNote.rect,'Mixed resize did not undo the note in one step');assert.deepEqual(getBoundary(mixedUndone).elements.find(e=>e.id===textLayer.id).rect,mixedText.rect,'Mixed resize did not undo the layer in one step');
  await click(130,520);await delay(400);await shot('responsive-before');await click(width-180,377);await delay(500);await shot('responsive-width');
  const widths=JSON.parse((await exec('python3',['-c',`from PIL import Image
import json,sys
x,y=int(sys.argv[3])+110,int(sys.argv[4])+285
def width(path):
 im=Image.open(path).convert('RGB');right=x
 while right<im.width and im.getpixel((right,y))==(255,255,255):right+=1
 return right-x
print(json.dumps([width(sys.argv[1]),width(sys.argv[2])]))`,join(folder,'responsive-before.png'),join(folder,'responsive-width.png'),String(x),String(y)])).stdout);assert.ok(widths[1]<widths[0]-30,'Responsive slider did not change the visible boundary width');
  await key('Escape');await key('s',['Control']);await delay(400);assert.deepEqual(getBoundary(await inspectProject()).sizes.map(s=>s.width),getBoundary(restored).sizes.map(s=>s.width),'Responsive preview changed the saved sizes');
  await click(250,350);await key('i',['Control']);await delay(250);await click(width-270,90);await delay(350);await shot('picture-gallery');await key('Escape');
  await click(300,700);await key('n',['Control']);await delay(400);assert.equal((await input({action:'inspect'})).window.title,'Desegnos','Home navigation did not leave the editor');await shot('home-with-project');
  if(process.env.GPUI_EDITOR_THEME==='dark') {const pixel=JSON.parse((await exec('python3',['-c',"from PIL import Image;import json,sys;print(json.dumps(Image.open(sys.argv[1]).getpixel((int(sys.argv[2]),int(sys.argv[3])))[:3]))",join(folder,'home-with-project.png'),String(x+40),String(y+700)])).stdout);assert.ok(pixel.every(channel=>channel<80),'Dark appearance did not reach the native editor surface');}
  await input({action:'close'});assert.equal(await Promise.race([childExit(child),delay(5000).then(()=>{throw Error('Saved editor did not close cleanly')})]),0);
  await writeFile(join(folder,'result.json'),JSON.stringify({completed:true,window:state.window,checks:['native startup without input','home','website template','layer insertion','undo/redo input','save dialog','native text input','home navigation','saved project name','saved layer name','rename project dialog','clean native window close','saved layer resize','proportional multi-selection resize','Alt drag copy and undo','Shift drag axis lock','in-canvas text commit and cancel','project picture gallery','mixed layer and note deletion and undo','mixed clipboard and undo','mixed resizing and one-step undo','responsive preview preserves saved sizes','idle autosave of latest edit','dock width persistence','dock collapse and restore','website preview screenshot','return from website preview'],verification:'Saved SQLite project content and clean native close asserted; screenshots retained for visual review.'},null,2));
 }finally{if(child.exitCode===null){child.kill('SIGTERM');await childExit(child);}log.end();}
}
