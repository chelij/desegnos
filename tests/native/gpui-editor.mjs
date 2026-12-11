import assert from 'node:assert/strict';
import {spawn,execFile} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {promisify} from 'node:util';
import {createWriteStream} from 'node:fs';
import {createInterface} from 'node:readline';
import {mkdir,mkdtemp,writeFile,readdir,readFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg,desktopState,checkDesktop,stopGroup,exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun,resolveDbusRunSession,xvfbEnvironment} from '../../scripts/xvfb.mjs';
const exec=promisify(execFile),root=fileURLToPath(new URL('../../',import.meta.url));

async function seedProject(path, name, code, secondPage = false, appearanceFixture) {
  const native = spawn(join(root,'target/debug/desegnos'), ['--gpui-backend'],
    {stdio:['pipe','pipe','inherit']});
  const lines = createInterface({input:native.stdout});
  const replies = lines[Symbol.asyncIterator]();
  let id = 0;
  const call = async (command, args) => {
    native.stdin.write(JSON.stringify({id:++id,command,args})+'\n');
    for (;;) {
      const row = await Promise.race([
        replies.next(),
        delay(10000, null, {ref:false}).then(() => { throw Error(`Timed out waiting for ${command}`); }),
      ]);
      assert.ok(!row.done, 'Native host closed before returning the fixture');
      const reply = JSON.parse(row.value);
      if (reply.id !== id) continue;
      assert.equal(reply.error, undefined);
      return reply.value;
    }
  };
  try {
    let {project} = await call('new_untitled_project', {template:'website',appearance:'light'});
    const edit = async command => {
      ({project} = await call('edit_project', {revision:project.revision,command}));
    };
    if (code) await edit({type:'set_page_code',page_id:project.pages[0].id,code});
    if (appearanceFixture) {
      const {mode,svg} = appearanceFixture;
      const page = project.pages[0];
      await edit({type:'set_page_appearance',page_id:page.id,appearance:mode});
      await edit({type:'insert_elements',page_id:page.id,parent_id:null,index:0,
        picture_data_uri:`data:image/svg+xml;base64,${svg}`,
        elements:[{
          id:randomUUID(),kind:'image',name:'Appearance SVG',
          rect:{x:0,y:0,width:576,height:360},rotation:0,visible:true,locked:false,
          style:{
            fill:null,stroke:{color:null,width:0},radius:0,opacity:1,
            shadow:{x:0,y:0,blur:0,color:null},
            textStyle:{fontFamily:'system-ui',size:16,weight:400,italic:false,
              lineHeight:1.4,letterSpacing:0,color:'#000000',align:'left'},
          },
          text:'',image:null,url:null,layout:{kind:'free'},children:[],meta:{requests:[],context:[]},
        }],
      });
    }
    if (secondPage) {
      const base = project.pages[0].sizes[0];
      await edit({type:'add_canvas_page',name:'Second page',path:'/second',size:{
        ...base,id:randomUUID(),x:base.x-base.width-120,
      }});
      await edit({type:'set_page_code',page_id:project.pages[1].id,code:{
        ...code,css:'html,body{margin:0;background:#25d181}main{height:900px}',
      }});
    }
    const saved = await call('save_untitled_project', {name,path});
    assert.equal(saved.status, 'saved');
    native.stdin.end(JSON.stringify({id:++id,command:'__quit'})+'\n');
    assert.equal(await childExit(native), 0);
  } finally {
    lines.close();
    if (native.exitCode === null && native.signalCode === null) native.kill('SIGTERM');
  }
}

if(!process.argv.includes('--isolated')){
 const evidence=await mkdtemp(join(root,'test-results/gpui-editor-')),scratch=join(evidence,'session');await mkdir(scratch);const before=await desktopState();const env=xvfbEnvironment({...process.env,...(process.argv.includes('--entry')?{GPUI_EDITOR_BINARY:join(root,'target/debug/desegnos'),GPUI_EDITOR_WRAPPER:'1'}:{}),...(process.argv.includes('--dark')?{GPUI_EDITOR_THEME:'dark'}:{}),...(process.argv.includes('--menu-only')?{GPUI_EDITOR_MENU_ONLY:'1'}:{}),GPUI_EDITOR_EVIDENCE:evidence,DESEGNOS_DESKTOP_DISPLAY:process.env.DISPLAY??'',WEBKIT_DISABLE_DMABUF_RENDERER:'1',LIBGL_ALWAYS_SOFTWARE:'1',GALLIUM_DRIVER:'llvmpipe'});await createPrivateXdg(scratch,env);env.DESEGNOS_DATA_DIR=join(scratch,"app-data");await mkdir(env.DESEGNOS_DATA_DIR);await mkdir(join(evidence,"projects"));await writeFile(join(env.DESEGNOS_DATA_DIR,"project-settings.json"),JSON.stringify({defaultProjectLocation:join(evidence,"projects"),editorTheme:env.GPUI_EDITOR_THEME??'light'}));
 if (env.GPUI_EDITOR_MENU_ONLY==='1') {
  await writeFile(join(env.DESEGNOS_DATA_DIR,'recent-projects.json'), JSON.stringify([
   {path:join(evidence,'projects','recent-fixture.desegnos'), name:'Menu test project'},
  ]));
 }
 if (process.argv.includes('--selected-undo')) env.GPUI_EDITOR_SELECTED_UNDO='1';
 if (process.argv.includes('--guides')) env.GPUI_EDITOR_GUIDES='1';
 if (process.argv.includes('--nudge') || process.argv.includes('--property-wheel')) env.GPUI_EDITOR_NUDGE='1';
 if (process.argv.includes('--property-wheel')) env.GPUI_EDITOR_PROPERTY_WHEEL='1';
 if (process.argv.includes('--reopen-appearance')) env.GPUI_EDITOR_REOPEN_APPEARANCE='1';
 if (process.argv.includes('--pan-appearance')) env.GPUI_EDITOR_PAN_APPEARANCE='1';
 if (process.argv.includes('--boundary-outline')) env.GPUI_EDITOR_BOUNDARY_OUTLINE='1';
 if (process.argv.includes('--canvas-context')) env.GPUI_EDITOR_CANVAS_CONTEXT='1';
 if (process.argv.includes('--live-menus')) env.GPUI_EDITOR_LIVE_MENUS='1';
 if (process.argv.includes('--live-zoom')) env.GPUI_EDITOR_LIVE_ZOOM='1';
 const screen = env.GPUI_EDITOR_PAN_APPEARANCE === '1' && Number(env.GPUI_X11_SCALE_FACTOR) > 1
   ? '2048x1440x24' : '1600x1100x24';
 const child=spawn(resolveXvfbRun(),['-d','-e',join(evidence,'xvfb.log'),'-s',`-screen 0 ${screen}`,resolveDbusRunSession(),'--','node',fileURLToPath(import.meta.url),'--isolated'],{cwd:root,env,stdio:'inherit',detached:true});
 try{process.exitCode=await childExit(child);}finally{await stopGroup(child.pid);await writeFile(join(evidence,'desktop-check.json'),JSON.stringify(await checkDesktop(before),null,2));}
 console.log(`Editor evidence: ${evidence}`);
}else{
 assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
 const folder=process.env.GPUI_EDITOR_EVIDENCE,log=createWriteStream(join(folder,'editor.log'));
 const panAppearance = process.env.GPUI_EDITOR_PAN_APPEARANCE === '1';
 const reopenAppearance = process.env.GPUI_EDITOR_REOPEN_APPEARANCE === '1';
 const nudge = process.env.GPUI_EDITOR_NUDGE === '1';
 const boundaryOutline = process.env.GPUI_EDITOR_BOUNDARY_OUTLINE === '1';
 const canvasContext = process.env.GPUI_EDITOR_CANVAS_CONTEXT === '1';
 const liveMenus = process.env.GPUI_EDITOR_LIVE_MENUS === '1';
 const liveZoom = process.env.GPUI_EDITOR_LIVE_ZOOM === '1';
 const styledCanvas = panAppearance || canvasContext || liveMenus || liveZoom;
 const nudgePath = join(folder,'projects','nudge.desegnos');
 if (nudge) await seedProject(nudgePath, 'Nudge fixture');
 if (reopenAppearance) {
   const svg = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="1440" height="900">
     <style>rect{fill:#f59e0b}@media(prefers-color-scheme:dark){rect{fill:#25d181}}</style>
     <rect width="1440" height="900"/>
   </svg>`).toString('base64');
   for (const mode of ['light','dark']) {
     await seedProject(join(folder,'projects',mode+'.desegnos'), `Saved ${mode} page`, null, false, {mode,svg});
   }
 }
 if (styledCanvas) await seedProject(join(folder,'projects','theme.desegnos'), 'Styled canvas fixture', {
   html:'<!doctype html><html><body><main></main></body></html>',
   css:'html,body{margin:0;background:#e03d31}main{height:900px}@media(prefers-color-scheme:dark){body{background:#305f95}}'
     + (panAppearance ? 'main:after{content:"";position:absolute;left:0;right:0;top:760px;height:24px;background:#2efa79}'
       + 'main:before{content:"";position:absolute;left:48%;width:24px;top:0;height:720px;background:#f9da31}' : ''),
 }, liveZoom);
 const child=spawn(process.env.GPUI_EDITOR_BINARY??join(root,'target/debug/desegnos-gpui'),[],{cwd:root,env:process.env,stdio:['ignore','pipe','pipe']});child.stdout.pipe(log);child.stderr.pipe(log);
 let editorPid=child.pid;
 const input=async request=>new Promise((resolve,reject)=>{const p=spawn('python3',[join(root,'tests/native/x11-input.py')],{env:process.env,stdio:['pipe','pipe','pipe']});let out='',err='';p.stdout.on('data',v=>out+=v);p.stderr.on('data',v=>err+=v);p.on('error',reject);p.on('close',code=>code?reject(Error(err)):resolve(JSON.parse(out)));p.stdin.end(JSON.stringify({pid:editorPid,...request}));});
 const shot=async name=>exec('python3',['-c',"import os,sys; from PIL import ImageGrab; ImageGrab.grab(xdisplay=os.environ['DISPLAY']).save(sys.argv[1])",join(folder,name+'.png')]);
 try{
  let state;const deadline=Date.now()+30000;while(!state&&Date.now()<deadline){assert.equal(child.exitCode,null,'Editor exited during startup');try{if(process.env.GPUI_EDITOR_WRAPPER==='1'){const children=(await readFile(`/proc/${child.pid}/task/${child.pid}/children`,'utf8')).trim().split(/\s+/).filter(Boolean);if(!children.length)throw Error('Waiting for editor child');editorPid=Number(children[0]);}state=await input({action:'inspect'});}catch{await delay(200);}}
  assert.ok(state,'Editor did not open a native window');await delay(1500);await shot('home-before-input');
  const {x,y,width,height}=state.window;const click=(dx,dy)=>input({action:'click',point:{x:x+dx,y:y+dy}});const key=(key,modifiers=[])=>input({action:'key',key:key.length===1?key.toUpperCase():key,modifiers});
  const panScale = panAppearance ? Number(process.env.GPUI_X11_SCALE_FACTOR) || 1 : 1;
  await (styledCanvas || nudge || reopenAppearance ? click(300*panScale,392*panScale) : click(567,190));await delay(1200);await shot('website-editor');
  const canvasPixel = async point => JSON.parse((await exec('python3', ['-c',
    'import json, os, sys; from PIL import ImageGrab; print(json.dumps(ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).getpixel(tuple(map(int, sys.argv[1:])))))',
    String(point.x), String(point.y)])).stdout);
  const waitForCanvasPixel = async (point, expected, message, timeout = 2500, tolerance = 0) => {
    const deadline = Date.now() + timeout;
    let pixel;
    do {
      pixel = await canvasPixel(point);
      if (pixel.every((channel, i) => Math.abs(channel - expected[i]) <= tolerance)) return;
      await delay(80);
    } while (Date.now() < deadline);
    assert.deepEqual(pixel, expected, message);
  };
  if (reopenAppearance) {
    const verify = async mode => {
      let state;
      const expected = new RegExp(`Saved ${mode} page`);
      const deadline = Date.now()+6000;
      do {
        state = await input({action:'inspect'});
        if (expected.test(state.window.title) && state.children.length) break;
        await delay(100);
      } while (Date.now()<deadline);
      assert.match(state.window.title,expected);
      const [page] = state.children;
      assert.ok(page,'The saved page must render in its browser surface');
      const at = fraction => ({x:page.x+Math.round(page.width*fraction),y:page.y+Math.round(page.height*0.2)});
      const color = mode==='dark'?[37,209,129]:[245,158,11];
      await waitForCanvasPixel(at(0.20), color,
        `The reopened SVG must use the saved ${mode} page appearance`);
      await waitForCanvasPixel(at(1.18), color,
        `The cached tablet view must use the saved ${mode} page appearance`);
    };
    await verify('dark');
    for (const mode of ['light','dark']) {
      await input({action:'move',point:{x:x+width-120,y:y+200}});
      await key('n',['Control']);
      await delay(400);
      assert.equal((await input({action:'inspect'})).window.title,'Desegnos');
      await shot(`home-before-${mode}`);
      await click(300,mode==='dark'?392:438);
      await delay(1200);
      await verify(mode);
    }
    console.log('Saved dark and light appearance survived reopening, including embedded SVGs');
  } else if (process.env.GPUI_EDITOR_GUIDES === '1') {
    const at = (dx,dy) => ({x:x+dx,y:y+dy});
    const corner = at(10,54), target = at(425,345);
    const guideAxes = async (point) => JSON.parse((await exec('python3',['-c',`
import json, os, sys
from PIL import ImageGrab
x, y = map(int, sys.argv[1:])
image = ImageGrab.grab(xdisplay=os.environ['DISPLAY']).convert('RGB')
def blue(px, py):
    r, g, b = image.getpixel((px, py))
    return b - r > 55 and g - r > 40
print(json.dumps([
    any(all(blue(x+d, y+n) for n in range(30, 50)) for d in range(-2, 3)),
    any(all(blue(x+n, y+d) for n in range(30, 50)) for d in range(-2, 3)),
]))
`,String(point.x),String(point.y)])).stdout);
    assert.deepEqual(await guideAxes(target), [false,false]);
    const drag = input({action:'drag',from:corner,to:target,hold:1750});
    try {
      await delay(500);
      assert.deepEqual(await guideAxes(target), [true,true], 'Both guides must follow the corner drag');
      await shot('guides-dragging');
    } finally {
      await drag;
    }
    await delay(300);
    assert.deepEqual(await guideAxes(target), [true,true], 'Both guides must remain at the drop point');
    await shot('guides-released');
    const labelChanges = JSON.parse((await exec('python3',['-c',`
import json, sys
from PIL import Image, ImageChops
dragging, released = [Image.open(path).convert('RGB') for path in sys.argv[1:3]]
x, y, right, top = map(int, sys.argv[3:])
changed = ImageChops.difference(dragging, released)
regions = [(x + 2, top + 68, x + 100, top + 92), (right - 390, y - 18, right - 264, y - 2)]
print(json.dumps([sum(pixel != (0, 0, 0) for pixel in changed.crop(region).getdata()) for region in regions]))
`,join(folder,'guides-dragging.png'),join(folder,'guides-released.png'),
      String(target.x),String(target.y),String(x+width),String(y)])).stdout);
    assert.ok(labelChanges.every(changed => changed > 12), 'Both guide labels must disappear on release');

    await input({action:'click',point:corner,button:3});
    await delay(250);
    assert.deepEqual(await guideAxes(target), [false,false], 'Right-clicking the corner must clear the guides');

    for (const [from, expected] of [[at(425,54),[false,true]], [at(10,345),[true,false]]]) {
      await input({action:'drag',from,to:target});
      await delay(250);
      assert.deepEqual(await guideAxes(target), expected, 'Each ruler must still create a single guide');
      await input({action:'drag',from:target,to:from});
      await delay(250);
      assert.deepEqual(await guideAxes(target), [false,false], 'Returning a guide to its ruler must remove it');
    }
    console.log('Corner and single-axis guide drags passed');
  } else if (liveZoom) {
    const {children:[page]} = await input({action:'inspect'});
    assert.ok(page, 'The styled page must open in an embedded canvas');
    const at = (dx,dy) => ({x:page.x+Math.round(page.width*dx),y:page.y+Math.round(page.height*dy)});
    const from = at(0.24,0.25), to = at(0.76,0.66), sample = at(0.16,0.4);
    const cached = at(-0.55,0.4);
    const cachedColor = await canvasPixel(cached);
    assert.deepEqual(cachedColor,[255,255,255],'The inactive page must use its cached artwork');
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await waitForCanvasPixel(sample,color,'The active page must show its CSS before zoom');
    await input({action:'move',point:from});
    const gesture = input({action:'drag',from,to,hold:850,holdZoom:true});
    try {
      await delay(365);
      const {children} = await input({action:'inspect'});
      assert.deepEqual(children.map(child=>child.id),[page.id],
        'Box zoom must keep the same active page mapped throughout the drag');
      await waitForCanvasPixel(sample,color,'Box zoom must preserve the active page’s CSS',500);
      assert.deepEqual(await canvasPixel(cached),cachedColor,'The inactive page must stay cached during box zoom');
    } finally {
      await gesture;
    }
    await delay(300);
    const {children:[zoomed]} = await input({action:'inspect'});
    assert.equal(zoomed.id,page.id);
    assert.ok(zoomed.width>page.width,'Releasing the box must zoom in');
    const rulerDigest = async () => (await exec('python3',['-c',`
import hashlib, os, sys
from PIL import ImageGrab
x,y = map(int,sys.argv[1:])
image = ImageGrab.grab(bbox=(x+120,y+44,x+540,y+62), xdisplay=os.environ['DISPLAY'])
print(hashlib.sha256(image.tobytes()).hexdigest())
`,String(x),String(y)])).stdout;
    const ruler = await rulerDigest();
    await input({action:'drag',from,to});
    await delay(250);
    assert.equal(await rulerDigest(),ruler,'A drag after releasing Z must leave the camera still');
    await click(width-341,height-12);
    await delay(350);
    const {children:[fitted]} = await input({action:'inspect'});
    const secondLeft = fitted.x - Math.round(fitted.width*(1+120/1440));
    await input({action:'click',point:{x:secondLeft+12,y:fitted.y-12}});
    const sampleY = fitted.y+Math.round(fitted.height*0.4);
    await waitForCanvasPixel({x:secondLeft+Math.round(fitted.width/2),y:sampleY},[37,209,129],
      'Selecting the second page must make it live');
    await waitForCanvasPixel({x:fitted.x+Math.round(fitted.width/2),y:sampleY},[255,255,255],
      'The previously active page must return to cached artwork');
    assert.equal((await input({action:'inspect'})).children.length,1,'Only the active page may stay live');
    console.log('Box zoom preserved the active page CSS, kept the other page cached, and released the Z tool');
  } else if (liveMenus) {
    assert.match((await input({action:'inspect'})).window.title, /Styled canvas fixture/);
    const at = (dx,dy) => ({x:x+dx,y:y+dy});
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await click(49,396);
    await input({action:'drag',from:at(350,350),to:at(890,350)});
    const page = at(710,425), menu = at(width-436,306), flyout = at(1085,396);
    await waitForCanvasPixel(page,color,'The styled page must move under the top Menu');
    await waitForCanvasPixel(flyout,color,'The page must also intersect the flyout area');
    await click(width-451,22);
    await delay(400);
    await shot('top-menu-open');
    await waitForCanvasPixel(page,color,'Opening the top Menu must preserve the page');
    assert.notDeepEqual(await canvasPixel(menu),color,'The top Menu must paint over the page');
    await input({action:'move',point:at(width-436,396)});
    await delay(350);
    await shot('top-menu-flyout');
    assert.notDeepEqual(await canvasPixel(flyout),color,'The flyout must paint over the page');
    await waitForCanvasPixel(page,color,'Showing a flyout must preserve the rest of the page');
    await input({action:'click',point:page});
    await waitForCanvasPixel(menu,color,'Clicking the page must dismiss the Menu without moving the canvas');
    await click(width-49,22);
    const dimmed = color.map(channel => Math.round(channel * (255-115) / 255));
    const settingsBackdrop = at(1060,440);
    await waitForCanvasPixel(settingsBackdrop,dimmed,'Settings must dim the live page behind its dialog',2500,1);
    await input({action:'move',point:settingsBackdrop});
    await input({action:'key',key:'Escape',preserveFocus:true});
    await waitForCanvasPixel(settingsBackdrop,color,'Closing Settings must restore the original page color');
    await input({action:'move',point:at(width-451,22)});
    await key('slash',['Control']);
    await delay(400);
    await waitForCanvasPixel(settingsBackdrop,color,'The command palette must keep the page visible beside it');
    assert.notDeepEqual(await canvasPixel(page),color,'The command palette must paint over the page');
    await key('Escape');
    await waitForCanvasPixel(page,color,'Closing the palette must reveal the live page');

    const {children:[artboard]} = await input({action:'inspect'});
    await input({action:'click',point:{x:artboard.x+12,y:artboard.y-12}});
    const picker = at(1150,408);
    const inspector = await canvasPixel(picker);
    await click(width-238,324);
    await delay(450);
    await shot('color-picker-open');
    assert.notDeepEqual(await canvasPixel(picker),inspector,'The color picker must paint over the inspector');
    await waitForCanvasPixel(page,color,'Opening a color picker must preserve the rest of the page');
    await input({action:'click',point:page});
    await waitForCanvasPixel(picker,inspector,'Clicking the canvas must dismiss the color picker');

    await click(width-451,22);
    await key('r');
    await key('Return');
    await delay(500);
    const besidePanel = at(670,425);
    await waitForCanvasPixel(besidePanel,color,'A side panel must preserve the page alongside it');
    await input({action:'move',point:besidePanel});
    await input({action:'key',key:'A',modifiers:['Control'],preserveFocus:true});
    await input({action:'text',text:'Renamed live canvas fixture'});
    await input({action:'key',key:'Return',preserveFocus:true});
    await delay(600);
    assert.match((await input({action:'inspect'})).window.title, /Renamed live canvas fixture/,
      'The focused side-panel field must receive keys while the pointer is over the live page');
    console.log('Top Menu, flyout, Settings, palette, color picker, and side panel preserved the live canvas');
  } else if (canvasContext) {
    assert.match((await input({action:'inspect'})).window.title, /Styled canvas fixture/);
    const {children:[canvas]} = await input({action:'inspect'});
    assert.ok(canvas, 'The embedded canvas must be visible');
    const at = (dx, dy) => ({x:canvas.x+dx,y:canvas.y+dy});
    const anchor = at(100,30), outside = at(40,100), paste = at(210,104);
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await waitForCanvasPixel(outside, color, 'The page CSS must be visible before right-click');
    await input({action:'click',point:anchor,button:3});
    await delay(400);
    await waitForCanvasPixel(outside, color, 'Opening the menu must preserve artwork outside the menu');
    assert.notDeepEqual(await canvasPixel(paste),color,'The menu must paint over the page');
    await input({action:'click',point:paste});
    await waitForCanvasPixel(paste, color, 'Clicking the Paste row must close the menu');
    await input({action:'click',point:anchor,button:3});
    await delay(300);
    assert.notDeepEqual(await canvasPixel(paste),color,'Right-click must reopen the menu');
    await input({action:'move',point:outside});
    await input({action:'key',key:'Escape',preserveFocus:true});
    await waitForCanvasPixel(paste, color, 'Escape must close the menu while the pointer is over the page');
    console.log('Canvas context menu preserved the page and accepted mouse and keyboard input');
  } else if (boundaryOutline) {
    const {children:[canvas]} = await input({action:'inspect'});
    assert.ok(canvas, 'The embedded canvas must be visible');
    await input({action:'click',point:{x:canvas.x+12,y:canvas.y-12}});
    const countOutlines = async name => {
      await shot(name);
      return JSON.parse((await exec('python3',['-c',`import json, sys
from PIL import Image
rgb = Image.open(sys.argv[1]).convert('RGB')
x, y = map(int, sys.argv[2:])
bands = []
for dx in range(-8, 9):
    r, g, b = rgb.getpixel((x + dx, y))
    if b > r + 30 and b > g + 15:
        if not bands or bands[-1][-1] != dx - 1:
            bands.append([])
        bands[-1].append(dx)
print(json.dumps(bands))`, join(folder,name+'.png'), String(canvas.x), String(canvas.y+100)])).stdout);
    };
    await delay(400);
    const outlines = await countOutlines('boundary-selected');
    assert.equal(outlines.length, 1, `Selected boundary painted ${outlines.length} blue outlines at ${JSON.stringify(outlines)}`);
    assert.ok(outlines[0].every(offset => offset < 0), 'The selection outline must sit outside the artboard');
    await input({action:'move',point:{x:canvas.x + canvas.width + 14,y:canvas.y + 80}});
    await key('r');
    await delay(350);
    assert.equal((await input({action:'inspect'})).children.length, 0, 'The rectangle tool must reveal the native canvas');
    assert.deepEqual(await countOutlines('boundary-selected-native'), outlines, 'The selection outline must stay in place when the canvas switches renderers');
    console.log('Single boundary selection outline passed');
  } else if (nudge) {
    assert.match((await input({action:'inspect'})).window.title, /Nudge fixture/);
    const moveOffCanvas = () => input({action:'move',point:{x:x+850,y:y+175}});
    await moveOffCanvas();
    await key('r');
    await click(300,330);
    await delay(700);
    const point = {x:x+320,y:y+345};
    await waitForCanvasPixel(point, [217,217,217], 'The rectangle must be visible');
    const saveElements = async ({overCanvas = false} = {}) => {
      if (!overCanvas) await moveOffCanvas();
      await input({action:'key',key:'S',modifiers:['Control'],preserveFocus:overCanvas});
      await delay(700);
      return JSON.parse((await exec('python3',['-c',`import json, sqlite3, sys
c = sqlite3.connect('file:' + sys.argv[1] + '?mode=ro', uri=True)
manifest = json.loads(c.execute("select v.manifest from versions v join branches b on b.head=v.id where b.name='Main'").fetchone()[0])
digest = next(value for key, value in manifest.items() if key.startswith('boundary/'))
page = json.loads(c.execute('select bytes from blobs where hash=?', (digest,)).fetchone()[0])
print(json.dumps(page['elements']))`, nudgePath])).stdout);
    };
    const saveRect = async options => (await saveElements(options))[0].rect;
    const original = await saveRect();
    await input({action:'click',point});
    await delay(300);
    const {children} = await input({action:'inspect'});
    assert.ok(children.some(child => point.x >= child.x && point.x < child.x + child.width
      && point.y >= child.y && point.y < child.y + child.height), 'Pointer must be inside the embedded canvas');
    await input({action:'key',key:'Right',preserveFocus:true});
    await input({action:'key',key:'Down',modifiers:['Shift'],preserveFocus:true});
    await input({action:'key',key:'Up',count:3,preserveFocus:true});
    const nudged = {...original,x:original.x+1,y:original.y+7};
    assert.deepEqual(await saveRect({overCanvas:true}), nudged,
      'Ctrl+S over the embedded canvas must save every arrow-key nudge');
    if (process.env.GPUI_EDITOR_PROPERTY_WHEEL === '1') {
      const field = {x:x+width-205,y:y+299};
      await input({action:'click',point:field});
      await input({action:'wheel',point:field,direction:'up',count:20});
      await delay(400);
      const wheeled = {...nudged,x:nudged.x+20};
      await input({action:'move',point});
      assert.deepEqual(await saveRect({overCanvas:true}), wheeled,
        'Ctrl+S over the embedded canvas must save every wheel step in the focused X field');
      await key('z',['Control']);
      assert.deepEqual(await saveRect(), nudged, 'Undo must revert the wheel burst');
      await key('z',['Control','Shift']);
      assert.deepEqual(await saveRect(), wheeled, 'Redo must restore the wheel burst');
      console.log('Repeated wheel steps and undo/redo in Properties passed');
    } else {
      await click(width-205,654);
      await input({action:'key',key:'Right',preserveFocus:true});
      await input({action:'key',key:'Down',modifiers:['Shift'],preserveFocus:true});
      assert.deepEqual(await saveRect(), {...nudged,x:nudged.x+1,y:nudged.y+10},
        'Arrow keys must nudge the element after clicking its Layers row');
      await input({action:'click',point});
      await delay(250);
      await input({action:'key',key:'C',modifiers:['Control'],preserveFocus:true});
      await input({action:'key',key:'V',modifiers:['Control'],preserveFocus:true});
      const elements = await saveElements({overCanvas:true});
      assert.equal(elements.length, 2, 'Pasting with the source box selected must create a sibling');
      assert.notEqual(elements[0].id, elements[1].id, 'The pasted layer must have a new identity');
      assert.deepEqual(elements[1].rect, {...elements[0].rect,x:elements[0].rect.x+16,y:elements[0].rect.y+16},
        'Paste must place the copied rectangle at the standard offset');
      console.log('Live canvas copy and paste, Layers nudging, and saving passed');
    }
  } else if (panAppearance) {
    assert.match((await input({action:'inspect'})).window.title, /Styled canvas fixture/);
    const at = (dx,dy) => ({x:x+Math.round(dx*panScale),y:y+Math.round(dy*panScale)});
    await input({action:'click',point:at(49,396)});
    const from = at(320,345), to = at(405,405);
    const color = process.env.GPUI_EDITOR_THEME === 'dark' ? [48,95,149] : [224,61,49];
    await waitForCanvasPixel(from, color, 'Canvas must show the page’s theme before panning');
    const {children:[before]} = await input({action:'inspect'});
    assert.ok(before, 'The page must start in the embedded canvas');
    const drag = input({action:'drag',from,to,hold:1700});
    let during;
    try {
      await delay(550);
      await waitForCanvasPixel(to, color, 'Panning must preserve the page’s theme', 650);
      const {children} = await input({action:'inspect'});
      during = children[0];
      assert.ok(during, 'The embedded page must remain visible while dragging');
      assert.ok(Math.abs(during.x - before.x - (to.x - from.x)) <= 2, 'Pan must follow horizontal pointer motion');
      assert.ok(Math.abs(during.y - before.y - (to.y - from.y)) <= 2, 'Pan must follow vertical pointer motion');
    } finally {
      await drag;
    }
    await waitForCanvasPixel(to, color, 'Releasing the drag must preserve the page’s theme');
    await input({action:'move',point:at(450,440)});
    await delay(150);
    const {children:[released]} = await input({action:'inspect'});
    assert.deepEqual([released.x,released.y], [during.x,during.y], 'Panning must stop when the button is released');
    const ruler = at(400,51), belowRuler = at(400,73), up = at(405,85);
    const rulerColor = await canvasPixel(ruler);
    assert.notDeepEqual(rulerColor,color,'The ruler must be visible before panning the page over it');
    const band = async () => JSON.parse((await exec('python3',['-c',`
import json, os, sys
from PIL import ImageGrab
x = int(sys.argv[1])
im = ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
print(json.dumps([y for y in range(im.height) if im.getpixel((x,y)) == (46,250,121)]))
`,String(at(400,0).x)])).stdout);
    const bandBefore = await band();
    assert.ok(bandBefore.length >= 4, 'The test stripe must be visible before clipping');
    const panUp = input({action:'drag',from:to,to:up,hold:1700});
    try {
      await delay(550);
      const {children:[clipped]} = await input({action:'inspect'});
      assert.equal(clipped?.y, at(0,64).y,'The live page must stop at the bottom of the top ruler');
      assert.deepEqual(clipped.hostBounds.slice(2), released.hostBounds.slice(2),
        'Crossing the ruler must clip the page without resizing the browser surface');
      const bandAfter = await band();
      assert.ok(Math.abs(bandAfter.length - bandBefore.length) <= 1,
        'The visible stripe must keep the same height while the page is clipped');
      assert.ok(Math.abs(bandAfter[0] - bandBefore[0] - (up.y-to.y)) <= 1,
        'The visible stripe must move by the pointer displacement');
      await waitForCanvasPixel(ruler,rulerColor,'The ruler must remain visible during the drag',650);
      await waitForCanvasPixel(belowRuler,color,'The live page must remain visible below the ruler',650);
    } finally {
      await panUp;
    }
    await waitForCanvasPixel(ruler,rulerColor,'Releasing the drag must leave the ruler visible');
    await input({action:'drag',from:up,to});
    await delay(350);
    const {children:[returned]} = await input({action:'inspect'});
    assert.deepEqual([returned.x,returned.y], [released.x,released.y], 'Reversing the pan must restore the original position');
    const start = {x:returned.x+Math.round(returned.width*0.36),y:returned.y+Math.round(returned.height*0.4)};
    const path = Array.from({length:57}, (_, i) => ({
      x:start.x+Math.round(Math.sin(i/3)*110*panScale),
      y:start.y,
    }));
    const {panSamples} = await input({action:'drag',from:start,to:path.at(-1),path,
      panProbe:{canvasId:returned.id,y:start.y,color:0xf9da31}});
    assert.ok(new Set(panSamples.map(([edge])=>edge)).size>=6,
      `The rapid-pan check must sample several distinct positions: ${JSON.stringify(panSamples)}`);
    const anchor = panSamples[0][1]-panSamples[0][0];
    assert.ok(panSamples.every(([edge,marker])=>marker !== null && Math.abs(marker-edge-anchor)<=2),
      `The live page marker must move with its edge during every captured reversal: ${JSON.stringify(panSamples)}`);
    console.log('Canvas appearance and ruler clipping while panning passed');
  } else if (process.env.GPUI_EDITOR_SELECTED_UNDO === '1') {
    const point = {x:x+320,y:y+345};
    const blank = [255,255,255], rectangle = [217,217,217];
    await waitForCanvasPixel(point, blank, 'The blank artboard must be visible');
    await key('r');
    await click(300,330);
    await delay(700);
    await click(320,345);
    await delay(400);
    const {children} = await input({action:'inspect'});
    assert.ok(children.some(child => point.x >= child.x && point.x < child.x + child.width
      && point.y >= child.y && point.y < child.y + child.height), 'Pointer must be inside the embedded canvas');
    await waitForCanvasPixel(point, rectangle, 'Inserted rectangle must fill the sample point');
    await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
    await waitForCanvasPixel(point, blank, 'Ctrl+Z must remove the selected rectangle');
    await input({action:'key',key:'Z',modifiers:['Control','Shift'],preserveFocus:true});
    await waitForCanvasPixel(point, rectangle, 'Ctrl+Shift+Z must restore the rectangle');
    for (const key of ['Delete','BackSpace']) {
      await input({action:'click',point});
      await delay(300);
      await input({action:'key',key,preserveFocus:true});
      await waitForCanvasPixel(point, blank, `${key} must remove the selected rectangle`);
      await input({action:'key',key:'Z',modifiers:['Control'],preserveFocus:true});
      await waitForCanvasPixel(point, rectangle, 'Ctrl+Z must restore the deleted rectangle');
    }
    console.log('Selected canvas element undo, redo, and deletion passed');
  } else {
  const move = (dx, dy) => input({action:'move', point:{x:x+dx, y:y+dy}});
  const menuPixels = async (name, points) => {
    await delay(300);
    await shot(name);
    return JSON.parse((await exec('python3', ['-c', "from PIL import Image; import json, sys; image = Image.open(sys.argv[1]).convert('RGB'); print(json.dumps([image.getpixel(tuple(point)) for point in json.loads(sys.argv[2])]))",
      join(folder, name+'.png'), JSON.stringify(points.map(([dx, dy]) => [x+dx, y+dy]))])).stdout);
  };
  const hasRecent = process.env.GPUI_EDITOR_MENU_ONLY==='1';
  const aiY = 367 + (hasRecent ? 29 : 0), settingsY = 493 + (hasRecent ? 29 : 0);
  const samples = [[748,57], [950,57], [748,aiY], [950,aiY], [970,aiY], [970,settingsY]];
  const rowPixels = (x, y) => Array.from({length:33}, (_, i) => [x,y-16+i]);
  const assertAligned = async (name, rowY, selectedColor) => {
    const pixels = await menuPixels(name, [...rowPixels(748,rowY), ...rowPixels(970,rowY)]);
    const highlight = block => block.map(color => color.every((channel, i) => channel === selectedColor[i]));
    const parent = highlight(pixels.slice(0,33)), child = highlight(pixels.slice(33));
    assert.equal(parent.filter(Boolean).length, 28, name + ': parent row not highlighted');
    assert.deepEqual(child, parent, name + ': first submenu row not aligned with its parent');
  };

  await click(781,22);
  const closedFlyout = await menuPixels('menu-initial', samples);
  const selectedColor = closedFlyout[0], surfaceColor = closedFlyout[2];
  assert.notDeepEqual(selectedColor, surfaceColor, 'Initial selection was not painted');
  assert.deepEqual(closedFlyout[1], selectedColor, 'Initial selection did not span the row');

  if (hasRecent) {
    await move(950,144);
    await delay(300);
    await move(970,144);
    await assertAligned('menu-recent-aligned', 144, selectedColor);
    await move(950,115);
  }

  await move(950,aiY);
  const hovered = await menuPixels('menu-hover', samples);
  assert.deepEqual(hovered.slice(2,4), [selectedColor, selectedColor], 'Hover did not highlight the whole parent row');
  assert.notDeepEqual(hovered[4], closedFlyout[4], 'Flyout did not open on hover');
  await move(959,aiY);
  await move(970,aiY);
  await assertAligned('menu-ai-style-aligned', aiY, selectedColor);
  await move(950,aiY+29);
  const afterLeaf = await menuPixels('menu-hover-leaf', samples);
  assert.deepEqual(afterLeaf[4], closedFlyout[4], 'Flyout stayed open over a different root command');
  await move(950,aiY);
  await delay(300);
  await click(1000,aiY);
  const afterClick = await menuPixels('menu-child-click', samples);
  assert.notDeepEqual(afterClick[0], surfaceColor, 'Clicking a submenu command did not dismiss the popup');

  await click(781,22);
  await move(950,aiY);
  await delay(300);
  await key('Left');
  const keyboardBack = await menuPixels('menu-keyboard-back', samples);
  assert.deepEqual(keyboardBack[4], closedFlyout[4], 'Left arrow did not close the flyout');
  await key('Escape');
  const keyboardClosed = await menuPixels('menu-keyboard-closed', samples);
  assert.deepEqual(keyboardClosed[0], afterClick[0], 'Escape did not dismiss the root menu');
  if (hasRecent) {
    const shortHeight = 600;
    await input({action:'resize', width, height:shortHeight});
    await delay(400);
    assert.equal((await input({action:'inspect'})).window.height, shortHeight);
    await click(781,22);
    await move(950,aiY);
    await delay(300);
    await move(970,aiY);
    await assertAligned('menu-ai-style-short-window', aiY, selectedColor);
    await move(950,settingsY);
    await click(900,settingsY);
    const tabY = 79, tabStart = width/2;
    const tabPoints = [[tabStart-268,tabY+8],[tabStart-180,tabY+8],[tabStart-109,tabY+8],[tabStart-39,tabY+8]];
    const tabPaint = async (name, selected) => {
      const colors = await menuPixels(name, tabPoints);
      const [red,green,blue] = colors[selected];
      assert.ok(blue>red+65 && blue>green, name + ': selected tab not highlighted');
      for (const [index,color] of colors.entries()) {
        if (index !== selected) assert.notDeepEqual(color, colors[selected], name + ': more than one active tab');
      }
    };
    await tabPaint('unified-settings-general', 0);
    await click(tabStart-210,163);
    await click(tabStart-111,353);
    await delay(350);
    const saved = async () => JSON.parse(await readFile(join(process.env.DESEGNOS_DATA_DIR,'project-settings.json'),'utf8'));
    assert.equal((await saved()).showStartPage,false,'General tab did not save the startup setting');
    assert.equal((await saved()).pasteMode,'linked','General tab did not save the paste setting');

    await click(tabStart-190,tabY);
    await tabPaint('unified-settings-appearance', 1);
    await click(tabStart-28,275);
    await delay(350);
    assert.equal((await saved()).editorUiScale,125,'Appearance did not save the interface size');

    await click(tabStart-116,tabY);
    await tabPaint('unified-settings-ai', 2);
    await click(tabStart-54,tabY);
    await tabPaint('unified-settings-web-search', 3);
    await key('Escape');
    await delay(300);
    await click(width-130,22);
    await tabPaint('unified-settings-connect-ai', 2);
    await key('Escape');
    await delay(250);
    console.log('Native menu checks passed');
  } else {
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
  await delay(1500);await click(781,22);await delay(800);await click(816,319);await delay(600);await shot('rename-dialog');
  await click(911,127);await key('a',['Control']);await input({action:'text',text:'Renamed GPUI project'});await delay(900);await key('Return');await delay(2500);await shot('renamed-project');
  await key('s',['Control']);await delay(800);assert.equal((await inspectProject()).settings.name,'Renamed GPUI project','Rename project dialog did not rename the project');
  const getBoundary=parts=>Object.entries(parts).find(([key])=>key.startsWith('boundary/'))[1];
  const sizes=boundary.sizes,minX=Math.min(...sizes.map(s=>s.x)),minY=Math.min(...sizes.map(s=>s.y)),maxX=Math.max(...sizes.map(s=>s.x+s.width)),maxY=Math.max(...sizes.map(s=>s.y+s.height));
  const viewW=width-264-58,viewH=height-44-24,zoom=Math.min((viewW-96)/(maxX-minX),(viewH-96)/(maxY-minY),1),cameraX=58+viewW/2-(maxX-minX)*zoom/2-minX*zoom,cameraY=44+viewH/2-(maxY-minY)*zoom/2-minY*zoom;
  const screen=r=>({x:Math.round(x+cameraX+r.x*zoom),y:Math.round(y+cameraY+r.y*zoom)});
  const drag=async(from,to)=>input({action:'drag',from,to});
  const first=boundary.elements[0].rect;const centre=screen({x:first.x+first.width/2,y:first.y+first.height/2});await input({action:'click',point:centre});await delay(150);let corner=screen({x:first.x+first.width,y:first.y+first.height});
  await drag(corner,{x:corner.x+40,y:corner.y+20});await delay(400);await key('s',['Control']);await delay(600);
  await shot('resized-layer');const resized=getBoundary(await inspectProject()).elements[0].rect;assert.ok(resized.width>first.width+50,'Native resize did not change the saved width');assert.ok(resized.height>first.height+20,'Native resize did not change the saved height');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);
  assert.deepEqual(getBoundary(await inspectProject()).elements[0].rect,first,'Resize Undo restores the original rectangle');
  await key('z',['Control','Shift']);await delay(400);await key('s',['Control']);await delay(500);
  assert.deepEqual(getBoundary(await inspectProject()).elements[0].rect,resized,'Resize Redo restores the changed rectangle');
  const opacityOf = async () => {
    const element = getBoundary(await inspectProject()).elements[0];
    return Object.values(element.overrides).map(over => over.style.opacity);
  };
  await click(width - 17, 558); await delay(700);
  await shot('opacity-layers-collapsed');
  const slider = JSON.parse((await exec('python3', ['-c', `import json,sys
from PIL import Image
im=Image.open(sys.argv[1]).convert('RGB')
left,right,top,bottom=int(sys.argv[2]),int(sys.argv[3]),int(sys.argv[4]),int(sys.argv[5])
points=[(px,py) for py in range(top,bottom) for px in range(left,right)
        if (lambda r,g,b: b>150 and b>r+40 and g>r)(*im.getpixel((px,py)))]
if not points: print(json.dumps(None)); raise SystemExit
rows=sorted({py for _,py in points})
clusters=[[rows[0]]]
for value in rows[1:]:
    (clusters[-1].append(value) if value-clusters[-1][-1]<=8 else clusters.append([value]))
knob_rows=clusters[-1]
y=round(sum(knob_rows)/len(knob_rows))
xs=[px for px,py in points if y-8<=py<=y+8]
knob=round(sum(xs)/len(xs))
# The track is the bar around the thumb; its ends are where the panel background resumes,
# whatever the theme's background colour is.
background=im.getpixel((right-2,y))
def bare(px):
    colour=im.getpixel((px,y))
    return sum(abs(colour[index]-background[index]) for index in range(3))<12
start=knob
while start>left and not bare(start): start-=1
end=knob
while end<right and not bare(end): end+=1
print(json.dumps({'x':knob,'y':y,'start':start+1,'end':end-1}))`,
    join(folder, 'opacity-layers-collapsed.png'), String(x + 1220), String(x + width - 4),
    String(y + 400), String(y + height - 40)], {env: process.env})).stdout);
  assert.ok(slider, 'Opacity slider not found in the Properties panel');
  await drag({x: slider.x, y: slider.y}, {x: Math.round(slider.start + (slider.end - slider.start) * 0.45), y: slider.y});
  await delay(700); await shot('opacity-preview-committed');
  await key('s', ['Control']); await delay(600);
  const committed = await opacityOf();
  assert.ok(committed.some(opacity => Math.abs(opacity - 0.45) < 0.05), `Opacity slider committed ${committed.join(', ')} instead of about 0.45`);
  await key('z', ['Control']); await delay(400); await key('s', ['Control']); await delay(600);
  const undone = await opacityOf();
  assert.ok(undone.every(opacity => opacity === 1), `One undo did not restore full opacity: ${undone.join(', ')}`);
  await click(width - 18, height - 40); await delay(600); await shot('opacity-restored-dock');
  await key('d',['Control']);await delay(400);await key('a',['Control']);await delay(200);await key('s',['Control']);await delay(500);
  const before=getBoundary(await inspectProject()).elements;assert.equal(before.length,2);
  const union=elements=>{const minX=Math.min(...elements.map(e=>e.rect.x)),minY=Math.min(...elements.map(e=>e.rect.y));return{x:minX,y:minY,width:Math.max(...elements.map(e=>e.rect.x+e.rect.width))-minX,height:Math.max(...elements.map(e=>e.rect.y+e.rect.height))-minY};};
  const beforeBounds=union(before);corner=screen({x:beforeBounds.x+beforeBounds.width,y:beforeBounds.y+beforeBounds.height});await drag(corner,{x:corner.x+40,y:corner.y+20});await delay(400);await key('s',['Control']);await delay(600);
  const after=getBoundary(await inspectProject()).elements,afterBounds=union(after);assert.ok(afterBounds.width>beforeBounds.width+50,'Multi-selection did not resize');assert.ok(Math.abs(afterBounds.width/afterBounds.height-beforeBounds.width/beforeBounds.height)<0.01,'Multi-selection lost its aspect ratio');await shot('resized-selection');
  const copyFrom=screen({x:after[1].rect.x+after[1].rect.width/2,y:after[1].rect.y+after[1].rect.height/2});
  await key('Escape');await input({action:'click',point:copyFrom});
  await input({action:'drag',from:copyFrom,to:{x:copyFrom.x+65,y:copyFrom.y+30},modifiers:['Alt']});await delay(600);await key('s',['Control']);await delay(600);
  const copied=getBoundary(await inspectProject()).elements;assert.equal(copied.length,3,'Alt drag did not create a layer');
  for(const source of after){const {overrides:beforeOverrides,...beforeBase}=source;const {overrides:afterOverrides,...afterBase}=copied.find(e=>e.id===source.id);assert.deepEqual(afterBase,beforeBase,'Alt drag changed its source geometry or content');}
  const copy=copied.find(e=>!after.some(source=>source.id===e.id));assert.ok(copy,'Alt drag reused its source ID');assert.ok(copy.rect.x>after[1].rect.x+60,'Alt drag did not place its copy at the dragged position');await shot('alt-drag-copy');
  await key('z',['Control']);await delay(400);await key('s',['Control']);await delay(500);assert.equal(getBoundary(await inspectProject()).elements.length,2,'Alt drag did not undo in one step');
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
  await writeFile(join(folder,'result.json'),JSON.stringify({completed:true,window:state.window,checks:['native startup without input','home','website template','layer insertion','undo/redo input','save dialog','native text input','home navigation','saved project name','saved layer name','full-width menu highlight, hover flyouts, and mouse/keyboard activation','rename project dialog','clean native window close','saved layer resize','native resize Undo/Redo saves exact geometry','opacity slider preview, one-step commit and undo','proportional multi-selection resize','Alt drag copy and undo','Shift drag axis lock','in-canvas text commit and cancel','project picture gallery','mixed layer and note deletion and undo','mixed clipboard and undo','mixed resizing and one-step undo','responsive preview preserves saved sizes','idle autosave of latest edit','dock width persistence','dock collapse and restore','website preview screenshot','return from website preview'],verification:'Saved SQLite project content, opacity and one-step undo, and a clean native close asserted; screenshots retained for visual review.'},null,2));
  }
  }
 }finally{
  if ((boundaryOutline || nudge || styledCanvas || process.env.GPUI_EDITOR_MENU_ONLY==='1' || process.env.GPUI_EDITOR_SELECTED_UNDO==='1') && editorPid!==child.pid) {
   try { process.kill(editorPid, 'SIGKILL'); } catch (error) { if (error.code!=='ESRCH') throw error; }
  }
  if(child.exitCode===null){child.kill('SIGTERM');await childExit(child);}log.end();
 }
}
