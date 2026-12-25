import assert from 'node:assert/strict';
import {execFile, spawn} from 'node:child_process';
import {mkdir, mkdtemp, readdir, readFile, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';
import {checkDesktop, createPrivateXdg, desktopState, exit, stopGroup} from '../../scripts/native-guard.mjs';
import {spawnXvfbSession} from '../../scripts/xvfb.mjs';

const script = fileURLToPath(import.meta.url);
import {words} from './gpui-floating-panel.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const anchorProbe = process.argv.includes('--anchor') || process.env.DESEGNOS_POSITION_ANCHOR_TEST === '1';
const exec = promisify(execFile);
if (!process.argv.includes('--isolated')) {
  const evidence = await mkdtemp(join(root,anchorProbe?'test-results/gpui-position-anchor-':'test-results/gpui-text-properties-'));
  const scratch = join(evidence,'session');
  await mkdir(scratch);
  const projects = join(evidence,'projects');
  await mkdir(projects);
  const before = await desktopState();
  const env = {...process.env, DESEGNOS_DATA_DIR: join(scratch,'app-data'), DESEGNOS_DESKTOP_DISPLAY: process.env.DISPLAY ?? '',
    DESEGNOS_TEXT_TEST_EVIDENCE: evidence, WEBKIT_DISABLE_DMABUF_RENDERER:'1', LIBGL_ALWAYS_SOFTWARE:'1', GALLIUM_DRIVER:'llvmpipe'};
  delete env.GPUI_X11_SCALE_FACTOR;
  if (anchorProbe) env.DESEGNOS_POSITION_ANCHOR_TEST='1';
  await createPrivateXdg(scratch,env);
  await mkdir(env.DESEGNOS_DATA_DIR);
  await writeFile(join(env.DESEGNOS_DATA_DIR,'project-settings.json'),
    JSON.stringify({defaultProjectLocation:projects,editorTheme:'light'}));
  const session = spawnXvfbSession({script,evidence,scratch,env,cwd:root});
  try { process.exitCode = await exit(session); } finally {
    await stopGroup(session.pid);
    await writeFile(join(evidence,'desktop-check.json'), JSON.stringify(await checkDesktop(before),null,2));
    console.log(`Property evidence: ${evidence}`);
  }
} else {
  assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
  const evidence = process.env.DESEGNOS_TEXT_TEST_EVIDENCE;
  // The fixture uses no system file dialogs or stored credentials.
  process.env.DBUS_SESSION_BUS_ADDRESS='unix:path='+join(evidence,'unused-session-bus');
  const editor = spawn(process.env.GPUI_EDITOR_BINARY ?? join(root,anchorProbe?'target/debug/desegnos':'target/debug/desegnos-gpui'),[],
    {cwd:root,env:process.env,stdio:['ignore','inherit','inherit']});
  // The Linux launcher now supervises its GPUI child instead of exec'ing
  // it. Only send input to a window owned by this isolated editor process.
  let inputPid = editor.pid;
  async function resolveEditorWindowPid() {
    const queue = [editor.pid];
    for (const pid of queue) {
      const args = (await readFile(`/proc/${pid}/cmdline`, 'utf8').catch(()=> '')).split('\0');
      if (args[0]?.split('/').at(-1) === 'desegnos-gpui' && !args.includes('--gpui-backend')) {
        inputPid = pid;
        return;
      }
      const children = (await readFile(`/proc/${pid}/task/${pid}/children`, 'utf8').catch(()=> '')).trim();
      if (children) queue.push(...children.split(/\s+/).map(Number));
    }
  }
  const input = request => new Promise((resolve,reject) => {
    const child = spawn('python3',[join(root,'tests/native/x11-input.py')],
      {env:process.env,stdio:['pipe','pipe','pipe']});
    let output = '', errors = '';
    child.stdout.on('data', bytes => output += bytes);
    child.stderr.on('data', bytes => errors += bytes);
    child.on('error', reject);
    child.on('close', code => code ? reject(Error(errors)) : resolve(JSON.parse(output)));
    child.stdin.end(JSON.stringify({pid:inputPid,...request}));
  });
  const shot = name => exec('python3',['-c',
    "import os,sys; from PIL import ImageGrab; ImageGrab.grab(xdisplay=os.environ['DISPLAY']).save(sys.argv[1])",
    join(evidence,name+'.png')]);
  try {
    let state;
    const deadline = Date.now()+30000;
    while (!state && Date.now() < deadline) {
      assert.equal(editor.exitCode,null,'Editor exited while starting');
      try { await resolveEditorWindowPid(); state = await input({action:'inspect'}); } catch { await delay(200); }
    }
    assert.ok(state,'Editor did not open its native window');
    const {x,y,width,height} = state.window;
    const click = (dx,dy) => input({action:'click',point:{x:x+dx,y:y+dy}});
    const key = (key,modifiers=[]) => input({action:'key',key,modifiers});
    const type = text => input({action:'text',text});
    await delay(1300);
    await click(567,190); 
    await delay(1000);
    if (anchorProbe) {
      await key('R');await click(300,330);await delay(650);
      await click(320,345);await delay(450);
      await key('S',['Control']);await delay(650);
      await click(width/2,height/2-36);await key('A',['Control']);await type('Anchor regression');
      await click(width/2+76,height/2+86);await delay(900);
      const projects = join(evidence,'projects');
      const file = (await readdir(projects)).find(name => name.endsWith('.desegnos'));
      assert.ok(file,'Save did not create an anchor fixture');
      const readLayoutState = async () => JSON.parse((await exec('python3',['-c',`import json,re,sqlite3,sys
with sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True) as db:
    m=json.loads(db.execute("select v.manifest from versions v join head h on h.version=v.id where h.branch='Main'").fetchone()[0])
    sizes=json.loads(db.execute("select bytes from blobs where hash=?",(next(v for k,v in m.items() if k.startswith('boundary/')),)).fetchone()[0])['sizes']
    if 'elements' in sizes[0]:
        print(json.dumps([next(layer["rect"] for layer in sizes[0]['elements'] if layer['kind']=='box'),sizes[1:]]))
    else:
        css=db.execute("select bytes from blobs where hash=?",(m['code/'+sizes[0]['id']+'/styles.css'],)).fetchone()[0].decode()
        html=db.execute("select bytes from blobs where hash=?",(m['code/'+sizes[0]['id']+'/index.html'],)).fetchone()[0].decode()
        bid=re.search(r'data-d="([^"]+)"[^>]*data-d-kind="box"|data-d-kind="box"[^>]*data-d="([^"]+)"',html)
        layer_id=(bid.group(1) or bid.group(2)) if bid else ''
        num=lambda pat,body: float(re.search(pat,body).group(1))
        rect={'x':0.0,'y':0.0,'width':0.0,'height':0.0}
        clean=re.sub(r'/\\*.*?\\*/','',css,flags=re.S)
        for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\{\\}]*)\\}',clean):
            if 'rectangle-' in sel or (layer_id and layer_id in sel):
                for prop,key in [('left','x'),('top','y'),('width','width'),('height','height')]:
                    if hit:=re.search(r'(?:^|;)\\s*'+prop+r'\\s*:\\s*calc\\(([\\d.-]+)',body): rect[key]=float(hit.group(1))
                    elif hit:=re.search(r'(?:^|;)\\s*'+prop+r'\\s*:\\s*([\\d.-]+)px',body): rect[key]=float(hit.group(1))
                if hit:=re.search(r'(?:^|;)\\s*translate\\s*:\\s*([\\d.-]+)px\\s+([\\d.-]+)px',body):
                    rect['x']+=float(hit.group(1)); rect['y']+=float(hit.group(2))
        print(json.dumps([rect,sizes[1:]]))
`,join(projects,file)])).stdout);
      const [before,otherLayouts] = await readLayoutState();
      const readRect = async()=> (await readLayoutState())[0];
      const save = async()=>{await key('S',['Control']);await delay(650);return readRect();};
      await shot('anchor-default');
      const fields = await words(join(evidence,'anchor-default.png'),{
        left:x+width-255,top:y+80,right:x+width-12,bottom:y+342,
      });
      const widthText=fields.find(v=>/^width:?$/i.test(v.text));
      const heightText=fields.find(v=>/^height:?$/i.test(v.text));
      const xText=fields.find(v=>/^x:?$/i.test(v.text));
      assert.ok(widthText&&heightText&&xText,'Width, Height and X fields are visible');
      assert.ok(fields.some(v=>v.text===String(before.width)&&Math.abs(v.top-widthText.top)<4),
        'The complete width value must remain visible at the default dock width');
      const field = async(item,value)=>{
        await click(item.left+96-x,item.top+item.height/2-y);
        await key('A',['Control']);await type(String(value));await key('Return');await delay(400);
      };
      const [ax,ay] = JSON.parse((await exec('python3',['-c',`from PIL import Image
import json, sys
im=Image.open(sys.argv[1]).convert("RGB")
l,t,r,b=map(int,sys.argv[2:])
points=[(x,y) for y in range(t,b) for x in range(l,r) if im.getpixel((x,y))==(13,153,255)]
print(json.dumps([int(sum(x for x,y in points)/len(points)),int(sum(y for x,y in points)/len(points))] if points else []))
`,join(evidence,'anchor-default.png'),String(x+width-68),String(heightText.top+16),String(x+width-12),String(heightText.top+77)])).stdout);
      assert.ok(Number.isFinite(ax)&&Number.isFinite(ay),'Top-left anchor is selected initially');
      await click(ax+16-x,ay+16-y); // center, from the top-left point
      await delay(200);
      assert.deepEqual(await readRect(),before,'Selecting a point does not move the layer');
      await field(widthText,before.width+30);
      const centered=await save();
      assert.deepEqual(centered,{...before,x:before.x-15,width:before.width+30},
        'A width edit keeps the center fixed and changes neither Y nor height');

      await field(xText,before.x+before.width/2+25);
      const translated=await save();
      // Blink reports live CSS geometry in 1/64px steps. Numeric fields
      // commit that measured anchor, so the intended position is equal
      // within one layout-pixel quantum while dimensions stay exact.
      assert.deepEqual({y:translated.y,width:translated.width,height:translated.height},
        {y:centered.y,width:centered.width,height:centered.height});
      assert.ok(Math.abs(translated.x-(centered.x+25))<=1/64,
        'X edits address the chosen point and translate without resizing');
      await click(ax+16-x,ay+16-y);
      await key('Right');await key('Down'); // move the anchor to bottom right
      await click(ax+16-x,(widthText.top+heightText.top)/2+heightText.height/2-y); // aspect lock above the anchor rail
      const widthAfter=translated.width*2;
      await field(widthText,widthAfter);
      const locked=await save();
      assert.deepEqual([locked.width,locked.height],[widthAfter,translated.height*2]);
      assert.ok(Math.abs(locked.x-(translated.x-translated.width))<=1/64
        && Math.abs(locked.y-(translated.y-translated.height))<=1/64,
        'A locked resize preserves both coordinates of the keyboard-selected bottom-right point');
      assert.deepEqual((await readLayoutState())[1],otherLayouts,'Other layouts must be unchanged');

      await click(width-96,widthText.top-22-y); // leave the number input before Undo
      await key('Z',['Control']);await delay(450);
      assert.deepEqual(await save(),translated,'One Undo restores the complete anchored resize');
      await shot('anchor-resize');
      await input({action:'close'});
      assert.equal(await exit(editor),0);
      console.log('PASS: inspector anchor, X positioning, aspect lock, keyboard choice, save and undo');
      process.exitCode=0;
    } else {
    await click(200,480);await key('T');await click(200,480);
    await delay(500);await type('Typography Test WWiii');await delay(650);
    await key('Escape');await delay(650);
    await key('S',['Control']);await delay(700);
    await click(width/2,height/2-36);await key('A',['Control']);await type('Text property regression');await delay(500);
    await click(width/2+76,height/2+86);await delay(1200);
    const projects = join(evidence,'projects');
    const file = (await readdir(projects)).find(name => name.endsWith('.desegnos'));
    assert.ok(file,'Save did not create a test project');

    await click(220,484);await delay(450);
    await shot('text-selected');
    const fields = await words(join(evidence,'text-selected.png'),{
      left:x+width-258,top:y+260,right:x+width-8,bottom:y+480,
    });
    const fontField = fields.find(({text})=>/^system.ui$/i.test(text));
    const sizeField = fields.find(({text,left})=>text==='20' && left<x+width-135);
    assert.ok(fontField && sizeField,'The text Font and Size fields must be visible in Properties');
    const clickField = item=>click(Math.round(item.left+item.width/2-x),Math.round(item.top+item.height/2-y));
    await clickField(fontField);await key('A',['Control']);await type('monospace');await key('Return');
    await delay(500);
    await clickField(sizeField);await key('A',['Control']);await type('54');await key('Return');
    await delay(500);
    await click(220,540);
    await shot('text-canvas-after');
    await key('S',['Control']);await delay(750);
    const readTextLayer = async () => JSON.parse((await exec('python3',['-c', `import json, re, sqlite3, sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro', uri=True)
manifest=json.loads(db.execute('select v.manifest from versions v join branches b on b.head=v.id where b.name=?', ('Main',)).fetchone()[0])
def part(hash):
    return db.execute('select bytes from blobs where hash=?',(hash,)).fetchone()[0]
boundary=next(json.loads(part(value)) for key,value in manifest.items() if key.startswith('boundary/'))
layout=boundary['sizes'][0]
if 'elements' in layout:
    layer=next(layer for layer in layout['elements'] if layer['kind']=='text')
    assert not layer.get('overrides'), 'v15 text must not write legacy overrides'
    print(json.dumps(layer))
else:
    html=part(manifest['code/'+layout['id']+'/index.html']).decode()
    css=re.sub(r'/\\*.*?\\*/','',part(manifest['code/'+layout['id']+'/styles.css']).decode(),flags=re.S)
    tid=re.search(r'data-d="([^"]+)"[^>]*data-d-kind="text"|data-d-kind="text"[^>]*data-d="([^"]+)"',html)
    layer_id=(tid.group(1) or tid.group(2)) if tid else ''
    font_family,size,fixed_width,fixed_height=None,None,False,False
    rect={'x':0.0,'y':0.0,'width':0.0,'height':0.0}
    # Descend into @layer wrappers: the managed winning declaration is a
    # leaf rule, not the body of the enclosing layer.
    for sel,body in re.findall(r'([^\\{\\}]+)\\{([^\\{\\}]*)\\}',css):
        if 'text-' in sel or (layer_id and layer_id in sel):
            if m:=re.search(r'(?:^|;)\\s*font-family\\s*:\\s*([^;!]+)',body): font_family=m.group(1).split(',')[0].strip().strip(chr(34)+chr(39))
            if m:=re.search(r'(?:^|;)\\s*font-size\\s*:\\s*(?:calc\\()?([\\d.]+)',body): size=float(m.group(1))
            if re.search(r'(?:^|;)\\s*width\\s*:\\s*(?:calc\\()?([\\d.]+)',body): fixed_width=True
            elif re.search(r'(?:^|;)\\s*width\\s*:\\s*(?:auto|max-content|fit-content)',body): fixed_width=False
            if re.search(r'(?:^|;)\\s*height\\s*:\\s*(?:calc\\()?([\\d.]+)',body): fixed_height=True
            elif re.search(r'(?:^|;)\\s*height\\s*:\\s*(?:auto|max-content|fit-content)',body): fixed_height=False
            for prop,key in [('left','x'),('top','y'),('width','width'),('height','height')]:
                if m:=re.search(r'(?:^|;)\\s*'+prop+r'\\s*:\\s*(?:calc\\()?([\\d.-]+)',body): rect[key]=float(m.group(1))
    sizing={}
    if fixed_width: sizing['fixedTextWidth']=True
    if fixed_height: sizing['fixedTextHeight']=True
    print(json.dumps({'rect':rect,'style':{'sizing':sizing,'textStyle':{'fontFamily':font_family,'size':size}}}))`,
      join(projects,file)])).stdout);
    const typography = async () => (await readTextLayer()).style.textStyle;
    const styled = await typography();
    assert.deepEqual([styled.fontFamily,styled.size],['monospace',54],
      'Changing a font or its size in Properties did not survive saving');
    const glyphHeight = async (name, bottom = 530) => Number((await exec('python3', ['-c', `from PIL import Image
import sys
image=Image.open(sys.argv[1]).convert('RGB').crop(tuple(map(int,sys.argv[2:])))
rows=[y for y in range(image.height) if any(max(image.getpixel((x,y))) < 140 for x in range(image.width))]
print((rows[-1]-rows[0]+1) if rows else 0)`,
      join(evidence,name+'.png'), String(x+193), String(y+470), String(x+528), String(y+bottom)])).stdout);
    const beforeHeight = await glyphHeight('text-selected');
    const afterHeight = await glyphHeight('text-canvas-after');
    assert.ok(beforeHeight > 0 && afterHeight >= beforeHeight * 2,
      `The larger font size did not draw larger on canvas: ${beforeHeight} → ${afterHeight}px`);

    await key('Z',['Control']);await delay(650);
    await key('S',['Control']);await delay(650);
    const undone = await typography();
    assert.deepEqual([undone.fontFamily,undone.size],['monospace',20],
      'One Undo should revert only the size, leaving the preceding font change');

    await click(220,484);await delay(350);
    await click(width-24,Math.round(fontField.top+fontField.height/2-y));await delay(500);
    await shot('font-picker');
    const listed = await words(join(evidence,'font-picker.png'),{
      left:x+width-390,top:y+230,right:x+width-8,bottom:y+height-35,
    });
    const archivo = listed.find(({text})=>text==='Archivo');
    assert.ok(archivo,'The system font picker must list Archivo');
    await clickField(archivo);
    await delay(600);
    await click(220,540);
    await key('S',['Control']);await delay(650);
    const picked = await typography();
    assert.deepEqual([picked.fontFamily,picked.size],['Archivo',20],
      'Picking an installed font should keep the current size');

    await shot('text-before-fixed-width');
    const initialHeight = await glyphHeight('text-before-fixed-width', 600);
    await click(220,484);await delay(450);await shot('text-layout-fields');
    const inspector = {left:x+width-258,top:y+80,right:x+width-8,bottom:y+420};
    const textHeader = (await words(join(evidence,'text-layout-fields.png'),inspector))
      .find(({text,left,top})=>text==='Text' && left<inspector.left+55 && top>y+135);
    assert.ok(textHeader,'The Text section header is visible');
    await clickField(textHeader);await delay(350);await shot('text-layout-expanded');
    const layoutFields = await words(join(evidence,'text-layout-expanded.png'),inspector);
    const widthLabel = layoutFields.find(({text})=>/^width:?$/i.test(text));
    const heightLabel = layoutFields.find(({text})=>/^height:?$/i.test(text));
    assert.ok(widthLabel && heightLabel,'Text Width and Height fields are visible');
    const editDimension = async (label, value) => {
      await click(label.left+96-x,label.top+label.height/2-y);
      await key('A',['Control']);await type(String(value));await key('Return');await delay(450);
      await click(220,680);await delay(400);
      await key('S',['Control']);await delay(700);
    };
    await editDimension(widthLabel,60);
    await shot('text-after-fixed-width');
    const wrapped = await glyphHeight('text-after-fixed-width', 600);
    assert.ok(initialHeight>0 && wrapped>initialHeight+10,
      `A narrowed text box must visibly wrap its lines: ${initialHeight} → ${wrapped}px`);
    const narrow = await readTextLayer();
    assert.equal(narrow.rect.width,60);
    assert.equal(narrow.style.sizing.fixedTextWidth,true);
    assert.equal(narrow.style.sizing.fixedTextHeight,undefined,'Width must not fix the other axis');

    await click(204,484);await delay(450); // Reselect inside the narrowed 60px box.
    await editDimension(heightLabel,150);
    const fixed = await readTextLayer();
    assert.deepEqual([fixed.rect.width,fixed.rect.height],[60,150]);
    assert.equal(fixed.style.sizing.fixedTextHeight,true);
    await key('Z',['Control']);await delay(500);
    await key('S',['Control']);await delay(650);
    const restored = await readTextLayer();
    assert.deepEqual([restored.rect,restored.style.sizing],[narrow.rect,narrow.style.sizing],
      'Undo restores only the height edit and keeps the explicit width');
    console.log(`PASS: typography and explicit text dimensions render, save and undo in Properties (${initialHeight} → ${wrapped}px glyph height after narrowing)`);
    }
  } finally {
    if (editor.exitCode === null) {
      editor.kill('SIGTERM');
      await exit(editor);
    }
  }
}
