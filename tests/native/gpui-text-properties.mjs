import assert from 'node:assert/strict';
import {execFile, spawn} from 'node:child_process';
import {mkdir, mkdtemp, readdir, writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';
import {setTimeout as delay} from 'node:timers/promises';
import {checkDesktop, createPrivateXdg, desktopState, exit, stopGroup} from '../../scripts/native-guard.mjs';
import {spawnXvfbSession} from '../../scripts/xvfb.mjs';

const script = fileURLToPath(import.meta.url);
const root = fileURLToPath(new URL('../../', import.meta.url));
const exec = promisify(execFile);
if (!process.argv.includes('--isolated')) {
  const evidence = await mkdtemp(join(root,'test-results/gpui-text-properties-'));
  const scratch = join(evidence,'session');
  await mkdir(scratch);
  const projects = join(evidence,'projects');
  await mkdir(projects);
  const before = await desktopState();
  const env = {...process.env, DESEGNOS_DATA_DIR: join(scratch,'app-data'), DESEGNOS_DESKTOP_DISPLAY: process.env.DISPLAY ?? '',
    DESEGNOS_TEXT_TEST_EVIDENCE: evidence, WEBKIT_DISABLE_DMABUF_RENDERER:'1', LIBGL_ALWAYS_SOFTWARE:'1', GALLIUM_DRIVER:'llvmpipe'};
  delete env.GPUI_X11_SCALE_FACTOR;
  await createPrivateXdg(scratch,env);
  await mkdir(env.DESEGNOS_DATA_DIR);
  await writeFile(join(env.DESEGNOS_DATA_DIR,'project-settings.json'),
    JSON.stringify({defaultProjectLocation:projects,editorTheme:'light'}));
  const session = spawnXvfbSession({script,evidence,scratch,env,cwd:root});
  try { process.exitCode = await exit(session); } finally {
    await stopGroup(session.pid);
    await writeFile(join(evidence,'desktop-check.json'), JSON.stringify(await checkDesktop(before),null,2));
    console.log(`Text property evidence: ${evidence}`);
  }
} else {
  assert.match(process.env.DISPLAY,/^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
  assert.notEqual(process.env.DISPLAY,process.env.DESEGNOS_DESKTOP_DISPLAY);
  const evidence = process.env.DESEGNOS_TEXT_TEST_EVIDENCE;
  const editor = spawn(process.env.GPUI_EDITOR_BINARY ?? join(root,'target/debug/desegnos-gpui'),[],
    {cwd:root,env:process.env,stdio:['ignore','inherit','inherit']});
  const input = request => new Promise((resolve,reject) => {
    const child = spawn('python3',[join(root,'tests/native/x11-input.py')],
      {env:process.env,stdio:['pipe','pipe','pipe']});
    let output = '', errors = '';
    child.stdout.on('data', bytes => output += bytes);
    child.stderr.on('data', bytes => errors += bytes);
    child.on('error', reject);
    child.on('close', code => code ? reject(Error(errors)) : resolve(JSON.parse(output)));
    child.stdin.end(JSON.stringify({pid:editor.pid,...request}));
  });
  const shot = name => exec('python3',['-c',
    "import os,sys; from PIL import ImageGrab; ImageGrab.grab(xdisplay=os.environ['DISPLAY']).save(sys.argv[1])",
    join(evidence,name+'.png')]);
  try {
    let state;
    const deadline = Date.now()+30000;
    while (!state && Date.now() < deadline) {
      assert.equal(editor.exitCode,null,'Editor exited while starting');
      try { state = await input({action:'inspect'}); } catch { await delay(200); }
    }
    assert.ok(state,'Editor did not open its native window');
    const {x,y,width,height} = state.window;
    const click = (dx,dy) => input({action:'click',point:{x:x+dx,y:y+dy}});
    const key = (key,modifiers=[]) => input({action:'key',key,modifiers});
    const type = text => input({action:'text',text});
    await delay(1300);
    await click(567,190); 
    await delay(1000);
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
    await click(width-217,286);await key('A',['Control']);await type('monospace');await key('Return');
    await delay(500);
    await click(width-212,320);await key('A',['Control']);await type('54');await key('Return');
    await delay(500);
    await click(220,540);
    await shot('text-canvas-after');
    await key('S',['Control']);await delay(750);
    const readStyles = async () => JSON.parse((await exec('python3',['-c', `import json, sqlite3, sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro', uri=True)
manifest=json.loads(db.execute('select v.manifest from versions v join branches b on b.head=v.id where b.name=?', ('Main',)).fetchone()[0])
def part(hash):
    return json.loads(db.execute('select bytes from blobs where hash=?',(hash,)).fetchone()[0])
boundary=next(part(value) for key,value in manifest.items() if key.startswith('boundary/'))
layer=next(layer for layer in boundary['elements'] if layer['kind']=='text')
print(json.dumps({'style':layer['style'],'overrides':layer.get('overrides',{}),'sizeId':boundary['sizes'][0]['id']}))`,
      join(projects,file)])).stdout);
    const typography = async () => {
      const {style,overrides,sizeId} = await readStyles();
      return (overrides[sizeId]?.style ?? style).textStyle;
    };
    const styled = await typography();
    assert.deepEqual([styled.fontFamily,styled.size],['monospace',54],
      'Changing a font or its size in Properties did not survive saving');
    const glyphHeight = async name => Number((await exec('python3', ['-c', `from PIL import Image
import sys
image=Image.open(sys.argv[1]).convert('RGB').crop(tuple(map(int,sys.argv[2:])))
rows=[y for y in range(image.height) if any(max(image.getpixel((x,y))) < 140 for x in range(image.width))]
print((rows[-1]-rows[0]+1) if rows else 0)`,
      join(evidence,name+'.png'), String(x+193), String(y+470), String(x+528), String(y+530)])).stdout);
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
    await click(width-24,287);await delay(500);
    await shot('font-picker');
    await click(width-217,317); 
    await delay(600);
    await click(220,540);
    await key('S',['Control']);await delay(650);
    const picked = await typography();
    assert.deepEqual([picked.fontFamily,picked.size],['Archivo',20],
      'Picking an installed font should keep the current size');
    console.log('PASS: text size and typed or picked font render, save and undo in Properties');
  } finally {
    if (editor.exitCode === null) {
      editor.kill('SIGTERM');
      await exit(editor);
    }
  }
}
