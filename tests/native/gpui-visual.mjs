import assert from 'node:assert/strict';
import {spawn, execFile} from 'node:child_process';
import {promisify} from 'node:util';
import {createWriteStream} from 'node:fs';
import {mkdir, mkdtemp, writeFile, stat, readdir} from 'node:fs/promises';
import {join, extname} from 'node:path';
import {fileURLToPath} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {createPrivateXdg, desktopState, checkDesktop, stopGroup, exit as childExit} from '../../scripts/native-guard.mjs';
import {resolveXvfbRun, resolveDbusRunSession, xvfbEnvironment} from '../../scripts/xvfb.mjs';

const exec = promisify(execFile);
const root = fileURLToPath(new URL('../../', import.meta.url));
const THEME = process.env.GPUI_VISUAL_THEME === 'dark' ? 'dark' : 'light';

async function staleBinaries() {
  const modified = async path => { try { return (await stat(path)).mtimeMs; } catch { return 0; } };
  const built = Math.min(await modified(join(root, 'target/debug/desegnos-gpui')), await modified(join(root, 'target/debug/desegnos')));
  if (!built) return true;
  const sources = [join(root, 'Cargo.toml'), join(root, 'Cargo.lock'), join(root, 'scripts/prepare-gpui.mjs')];
  for (const file of await readdir(join(root, 'crates'), {recursive: true})) {
    if (extname(file) === '.rs' || file.endsWith('Cargo.toml')) sources.push(join(root, 'crates', file));
  }
  for (const file of sources) if (await modified(file) > built) return true;
  return false;
}

if (!process.argv.includes('--isolated')) {
  if (await staleBinaries()) {
    console.log('Building the native binaries…');
    const build = spawn('node', [join(root, 'scripts/gpui.mjs'), 'build'], {cwd: root, stdio: 'inherit'});
    assert.equal(await childExit(build), 0, 'The native build failed');
  }
  const evidence = await mkdtemp(join(root, 'test-results/gpui-visual-'));
  const scratch = join(evidence, 'session');
  await mkdir(scratch);
  const before = await desktopState();
  const env = xvfbEnvironment({
    ...process.env,
    GPUI_VISUAL_EVIDENCE: evidence,
    GPUI_VISUAL_SHOTS: join(root, `test-results/visual-audit/gpui${THEME === 'light' ? '' : `-${THEME}`}`),
    DESEGNOS_DESKTOP_DISPLAY: process.env.DISPLAY ?? '',
    WEBKIT_DISABLE_DMABUF_RENDERER: '1',
    LIBGL_ALWAYS_SOFTWARE: '1',
    GALLIUM_DRIVER: 'llvmpipe',
  });
  await createPrivateXdg(scratch, env);
  env.DESEGNOS_DATA_DIR = join(scratch, 'app-data');
  await mkdir(env.DESEGNOS_DATA_DIR);
  await mkdir(join(evidence, 'projects'));
  await writeFile(join(env.DESEGNOS_DATA_DIR, 'project-settings.json'), JSON.stringify({
    defaultProjectLocation: join(evidence, 'projects'),
    editorTheme: THEME,
  }));
  const child = spawn(resolveXvfbRun(), ['-d', '-e', join(evidence, 'xvfb.log'), '-s', '-screen 0 1600x1100x24',
    resolveDbusRunSession(), '--', process.execPath, fileURLToPath(import.meta.url), '--isolated'],
    {cwd: root, env, stdio: ['ignore', 'inherit', 'inherit'], detached: true});
  try {
    process.exitCode = await childExit(child);
  } finally {
    await stopGroup(child.pid);
    await writeFile(join(evidence, 'desktop-check.json'), JSON.stringify(await checkDesktop(before), null, 2));
  }
  console.log(`Visual audit evidence: ${evidence}`);
  process.exit();
}


assert.match(process.env.DISPLAY ?? '', /^:(9\d|[1-9]\d{2,})(\.\d+)?$/);
assert.notEqual(process.env.DISPLAY, process.env.DESEGNOS_DESKTOP_DISPLAY);
assert.equal(process.env.GDK_BACKEND, 'x11');
assert.equal(process.env.WAYLAND_DISPLAY, undefined);

const evidence = process.env.GPUI_VISUAL_EVIDENCE;
const shots = process.env.GPUI_VISUAL_SHOTS;
const binary = join(root, 'target/debug/desegnos-gpui');
const native = join(root, 'target/debug/desegnos');
await mkdir(shots, {recursive: true});
const log = createWriteStream(join(evidence, 'gpui.log'));

const WINDOW = {width: 1380, height: 900};
const captured = [];
const skipped = [];

const APP_BAR = 44;
const SPACE = {2: 4, 3: 6, 4: 8, 5: 12, 6: 16, 8: 32, 9: 48};
const START_RAIL = 196;
const HOME_PAD = SPACE[9];
const TILE_GAP = SPACE[6];
const TILE_COLUMNS = 5;
const TILE_W = (WINDOW.width - START_RAIL - HOME_PAD * 2 - TILE_GAP * (TILE_COLUMNS - 1)) / TILE_COLUMNS;
const TILE_PREVIEW = Math.round((TILE_W - 2 - SPACE[3] * 2) * 2 / 3 + SPACE[3] * 2);
const HOME_HEADING_LINE = 24;
const TILE_TOP = APP_BAR + SPACE[8] + HOME_HEADING_LINE + SPACE[5];
const TILE_LABEL = SPACE[3] * 2 + 13 + 1;
const TILE_LABEL_CENTRE = TILE_TOP + TILE_PREVIEW + TILE_LABEL / 2;
const tileCentre = index => START_RAIL + HOME_PAD + index * (TILE_W + TILE_GAP) + TILE_W / 2;
const PALETTE_ROW = {x: 690, y: 100, step: 29};
const PANEL = {close: {x: 1331, y: 71}, text: {x: 1100, y: 192}, action: {x: 1108, y: 226}};
const PROPERTIES = {x: 1240, y: 300};
const TEXT_FIELD = {x: 1260, y: 408};
const FILL_FIELD = {x: 1212, y: 220};
const BOUNDARY_LABEL = {x: 90, y: 49};
const SECOND_PAGE_ROW = {x: 1200, y: 713};
const SIZES_PLUS = {x: 1338, y: 375};
const ADD_PHONE = {x: 1150, y: 402};
const GRID_BUTTON = {x: 1242, y: 888};
const HISTORY_BUTTON = {x: 966, y: 22};
const LAYERS = {boundary: {x: 1200, y: 739}, top: {x: 1200, y: 768}};
const SAVE = {name: {x: WINDOW.width / 2, y: WINDOW.height / 2 - 36}, submit: {x: WINDOW.width / 2 + 76, y: WINDOW.height / 2 + 86}};
const RECENT_ROW = {x: 300, y: 392};

// Starting a drag on the horizontal ruler creates a guide, not an artboard.
const PAGE = {from: {x: 74, y: 86}, to: {x: 554, y: 483}};
const PAGE_TWO = {from: {x: 810, y: 86}, to: {x: 1090, y: 204}};
const RECT = {from: {x: 114, y: 290}, to: {x: 374, y: 360}};
const ELLIPSE = {from: {x: 404, y: 124}, to: {x: 522, y: 220}};
const LINE = {from: {x: 404, y: 292}, to: {x: 522, y: 324}};
const TEXT_POINT = {x: 124, y: 413};
const REQUEST_AREA = {from: {x: 396, y: 111}, to: {x: 532, y: 227}};
const MOVE = {from: {x: 170, y: 425}, to: {x: 230, y: 445}};
const SECOND_RECT = {from: {x: 114, y: 129}, to: {x: 274, y: 209}};
const DRAW_RECT_BUTTON = {x: 890, y: 110};
const PASTE_INDEPENDENT = {x: 1108, y: 146};

let app = spawn(binary, [], {
  cwd: root,
  env: {...process.env, DESEGNOS_NATIVE_BINARY: native},
  stdio: ['ignore', 'pipe', 'pipe'],
});
app.stdout.pipe(log);
app.stderr.pipe(log);
let appPid = app.pid;
let window = null;

function assertRunning() {
  assert.equal(app.exitCode, null, `The GPUI editor exited (${app.exitCode}); see ${join(evidence, 'gpui.log')}`);
  assert.equal(app.signalCode, null, 'The GPUI editor was killed');
}

const input = request => new Promise((resolve, reject) => {
  const helper = spawn('python3', [join(root, 'tests/native/x11-input.py')],
    {env: process.env, stdio: ['pipe', 'pipe', 'pipe']});
  let output = '';
  let error = '';
  helper.stdout.on('data', chunk => output += chunk);
  helper.stderr.on('data', chunk => error += chunk);
  helper.on('error', reject);
  helper.on('close', code => code ? reject(Error(error.trim())) : resolve(JSON.parse(output)));
  helper.stdin.end(JSON.stringify({pid: appPid, ...request}));
});

const inspect = async () => {
  const state = await input({action: 'inspect'});
  window = state.window;
  return state;
};

async function waitForWindow() {
  const deadline = Date.now() + 30000;
  let state;
  while (!state && Date.now() < deadline) {
    assertRunning();
    try { state = await inspect(); } catch { await delay(200); }
  }
  assert.ok(state, 'The GPUI editor did not open a native window');
  return state;
}

const click = (x, y, extra = {}) => input({action: 'click', point: {x: window.x + x, y: window.y + y}, ...extra});
const key = (name, modifiers = []) => input({action: 'key', key: name, modifiers});
const type = (text, modifiers = []) => input({action: 'text', text, modifiers});
const drag = ({from, to}, extra = {}) => input({
  action: 'drag',
  from: {x: window.x + from.x, y: window.y + from.y},
  to: {x: window.x + to.x, y: window.y + to.y},
  ...extra,
});
const wheel = (x, y, count = 20) => input({
  action: 'wheel', point: {x: window.x + x, y: window.y + y}, direction: 'down', count,
});

const chunk = (name, path) => new Promise((resolve, reject) => {
  const right = window.x + WINDOW.width;
  const bottom = window.y + WINDOW.height;
  const child = spawn('python3', ['-c',
    'import os,sys; from PIL import ImageGrab; im=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]); ' +
    'im.crop(tuple(int(v) for v in sys.argv[3:7])).save(sys.argv[1])',
    path, name, String(window.x), String(window.y), String(right), String(bottom)],
  {env: process.env, stdio: ['ignore', 'ignore', 'pipe']});
  let error = '';
  child.stderr.on('data', value => error += value);
  child.on('error', reject);
  child.on('close', code => code ? reject(Error(error || `screenshot exited ${code}`)) : resolve());
});

const shot = name => chunk(name, join(shots, name));

async function readInlineRequests() {
  // The Request toolbar sends an inline request. Successful submission is
  // durable in per-project Request History, not a pending generation item.
  const script = `import glob,json,os,sys
records=[]
for path in glob.glob(os.path.join(sys.argv[1],'generation','*','inline-requests','*.json')):
    with open(path) as handle:
        record=json.load(handle)
    assert record['source']=='inline'
    records.append(record)
print(json.dumps(records))`;
  const {stdout} = await exec('python3', ['-c', script, process.env.DESEGNOS_DATA_DIR],
    {maxBuffer: 16 * 1024 * 1024});
  return JSON.parse(stdout || '[]');
}

async function waitForRequest(text, predicate, label) {
  const deadline = Date.now() + 15000;
  let seen = [];
  let lastError = null;
  while (Date.now() < deadline) {
    assertRunning();
    try {
      seen = (await readInlineRequests()).map(record => ({
        ...record, text:record.history.findLast(turn=>turn.role==='user')?.text,
      }));
      const match = seen.find(request => request.text === text && predicate(request));
      if (match) return match;
      lastError = null;
    } catch (error) {
      lastError = error;
    }
    await delay(250);
  }
  throw Error(`${label}: request ${JSON.stringify(text)} was not persisted` +
    (lastError ? ` (${lastError.message})` : ` (saw ${JSON.stringify(seen.map(
      ({text, pageId, sizeId, elementIds, areaRect}) => ({text, pageId, sizeId, elementIds, areaRect}),
    ))})`));
}

async function readProjectSettings(path) {
  const script = `import sqlite3,json,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
row=c.execute('select manifest from versions order by id desc limit 1').fetchone()
if not row: print('{}')
else:
    digest=json.loads(row[0]).get('settings')
    blob=c.execute('select bytes from blobs where hash=?',(digest,)).fetchone() if digest else None
    print(json.dumps(json.loads(blob[0])) if blob else '{}')`;
  const {stdout} = await exec('python3', ['-c', script, path]);
  return JSON.parse(stdout || '{}');
}

async function waitForSavedProject(file, expectedName) {
  const directory = join(evidence, 'projects');
  const deadline = Date.now() + 20000;
  let listing = [];
  let lastError = null;
  while (Date.now() < deadline) {
    assertRunning();
    listing = await readdir(directory, {recursive: true}).catch(() => []);
    const match = listing.find(candidate => candidate === file || candidate.endsWith(`/${file}`));
    if (match) {
      const path = join(directory, match);
      const info = await stat(path);
      if (info.isFile() && info.size > 0) {
        try {
          const settings = await readProjectSettings(path);
          assert.equal(settings.name, expectedName, `Saved project ${file} has the wrong name`);
          return path;
        } catch (error) {
          lastError = error;
        }
      }
    }
    await delay(250);
  }
  throw Error(`Save did not produce a committed ${file} in ${directory}` +
    (lastError ? ` (${lastError.message})` : ` (saw ${JSON.stringify(listing)})`));
}

async function waitForTitle(title, label) {
  const deadline = Date.now() + 8000;
  let seen = '';
  while (Date.now() < deadline) {
    assertRunning();
    try { seen = (await inspect()).window?.title ?? ''; } catch { seen = ''; }
    if (title instanceof RegExp ? title.test(seen) : seen === title) return seen;
    await delay(150);
  }
  throw Error(`${label}: expected window title ${title}, saw ${JSON.stringify(seen)}`);
}

const debugShot = async label => {
  try { await chunk(label, join(evidence, `${label}.png`)); } catch {}
};

async function step(file, action, after) {
  try {
    if (process.env.DESEGNOS_ABORT_AT && file.startsWith(process.env.DESEGNOS_ABORT_AT)) {
      process.kill(app.pid, 'SIGABRT');
      await delay(4000);
      process.exit(3);
    }
    await action();
    await delay(350);
    await shot(file);
    if (after) await after();
    captured.push(file);
    console.log(`CAPTURED ${file}`);
  } catch (error) {
    skipped.push({file, reason: error.message});
    console.error(`SKIPPED ${file}: ${error.message}`);
    await debugShot(file.replace(/\.png$/, ''));
  }
}

const clickAway = () => click(400, 700);

async function palette(query, row = 0) {
  await type('/', ['Control']);
  await delay(450);
  if (query) {
    await type(query);
    await delay(450);
  }
  if (row === 0) await key('Return');
  else await click(PALETTE_ROW.x, PALETTE_ROW.y + PALETTE_ROW.step * row);
  await delay(700);
}

const goHome = async () => {
  // Clicking a blank canvas while Request is active opens a text field that
  // catches Ctrl+N. Dismiss overlays and switch to Select before focusing it.
  await key('Escape');
  await type('v');
  await clickAway();
  await delay(250);
  await key('N', ['Control']);
  await delay(1500);
};
const backToCanvas = async () => {
  await palette('Back to canvas');
  await delay(1500);
};

try {
  await waitForWindow();
  await delay(2000);

  await step('01-Click-Blank-canvas-on-the-start-page.png', async () => {
    await click(tileCentre(0), TILE_LABEL_CENTRE);
    await delay(1600);
  });

  await step('02-Create-every-start-page-template-and-return-Home.png', async () => {
    await key('N', ['Control']);
    await delay(1200);
    for (let index = 1; index <= 4; index++) {
      await click(tileCentre(index), TILE_LABEL_CENTRE);
      await delay(1400);
      await key('N', ['Control']);
      await delay(1200);
    }
  });

  await step('03-Click-Blank-canvas-again-for-drawing.png', async () => {
    await click(tileCentre(0), TILE_LABEL_CENTRE);
    await delay(1600);
  });

  await step('04-The-tool-strip-lists-tools-in-workflow-order.png', async () => {
    await clickAway();
    await delay(400);
  });

  await step('05-Draw-a-Page-boundary-by-clicking-the-Boundary-button-and-its.png', async () => {
    await type('b');
    await delay(200);
    await drag(PAGE);
    await delay(1200);
  });

  await step('06-Draw-another-Page-boundary-from-the-unified-Boundary-flyout.png', async () => {
    await type('b');
    await delay(200);
    await drag(PAGE_TWO);
    await delay(1200);
  });

  await step('07-Draw-a-rectangle-by-clicking-the-Rectangle-button.png', async () => {
    await type('r');
    await delay(200);
    await drag(RECT);
    await delay(1000);
  });

  await step('08-Ctrl-Z-undoes-the-rectangle-and-Shift-Ctrl-Z-redoes-it.png', async () => {
    await key('Z', ['Control']);
    await delay(450);
    await key('Z', ['Control', 'Shift']);
    await delay(600);
  });

  await step('09-Draw-an-ellipse-by-clicking-the-Ellipse-button.png', async () => {
    await type('o');
    await delay(200);
    await drag(ELLIPSE);
    await delay(900);
  });

  await step('10-Draw-a-line-by-clicking-the-Line-button.png', async () => {
    await type('l');
    await delay(200);
    await drag(LINE);
    await delay(900);
  });

  await step('11-Type-text-by-clicking-the-Text-button-inside-the-boundary.png', async () => {
    await type('t');
    await delay(200);
    await click(TEXT_POINT.x, TEXT_POINT.y);
    await delay(800);
    await type('Smoke text');
    await delay(250);
    await key('Escape');
    await delay(700);
  });

  let pickedLayers;
  await step('12-Request-picks-two-layers-takes-typed-text-and-queues-a-pendi.png', async () => {
    await type('f');
    await delay(250);
    // Start with the ellipse: a draft opened at the rectangle covers the ellipse.
    await click(460, 170, {modifiers: ['Shift']});
    await delay(400);
    await click(244, 324, {modifiers: ['Shift']});
    await delay(600);
    await type('Make these two layers one card');
    await delay(300);
    await key('Return');
    pickedLayers = await waitForRequest('Make these two layers one card',
      request => new Set(request.elementIds).size === 2 && request.pageId && request.sizeId
        && request.areaRect == null, 'State 12');
  });

  await step('13-A-request-rectangle-drawn-over-a-layer-targets-it.png', async () => {
    await key('Escape');
    await type('f');
    await delay(250);
    await drag(REQUEST_AREA);
    await delay(800);
    await type('Turn this ellipse into a badge');
    await delay(300);
    await key('Return');
    const area = await waitForRequest('Turn this ellipse into a badge',
      request => request.elementIds.length === 1 && request.pageId && request.sizeId
        && request.areaRect?.width > 0 && request.areaRect?.height > 0, 'State 13');
    if (pickedLayers) {
      assert.deepEqual([area.pageId, area.sizeId], [pickedLayers.pageId, pickedLayers.sizeId]);
      assert.ok(pickedLayers.elementIds.includes(area.elementIds[0]),
        'The request area targets the same ellipse assigned in the two-layer request');
    }
  });

  // The shape shortcut must open an area draft rather than an empty legacy panel.
  await key('Escape');
  await type('v');
  await click(460, 170);
  await delay(250);
  await key('F', ['Shift']);
  await delay(600);
  await type('Add a dot inside this ellipse outline');
  await key('Return');
  const shapeRequest = await waitForRequest('Add a dot inside this ellipse outline',
    request => request.elementIds.length === 1 && request.pageId && request.sizeId
      && request.areaRect?.width > 0 && request.areaRect?.height > 0, 'Shape outline shortcut');
  if (pickedLayers) assert.ok(pickedLayers.elementIds.includes(shapeRequest.elementIds[0]));
  assert.deepEqual(shapeRequest.areaRect, {x:328,y:40,width:120,height:96},
    'Request from a shape sends the actual offset ellipse bounds');
  console.log('PASS: Shift+F submits the selected shape’s page-local area.');
  await key('Escape');

  await step('14-Select-the-text-layer-by-clicking-the-Select-button-and-move.png', async () => {
    await key('Escape');
    await type('v');
    await delay(250);
    await click(MOVE.from.x, MOVE.from.y);
    await delay(450);
    await drag(MOVE);
    await delay(800);
  });

  await step('15-Change-the-selected-layer-fill-in-Properties.png', async () => {
    await wheel(PROPERTIES.x, PROPERTIES.y, 9);
    await delay(500);
    await click(FILL_FIELD.x, FILL_FIELD.y);
    await delay(300);
    await key('A', ['Control']);
    await type('#ff0000');
    await delay(200);
    await key('Return');
    await delay(2600);
  });

  await step('16-A-new-rectangle-starts-with-the-last-picked-fill.png', async () => {
    await clickAway();
    await delay(300);
    await type('r');
    await delay(200);
    await drag(SECOND_RECT);
    await delay(900);
    await key('Z', ['Control']);
    await delay(500);
  });

  await step('17-Select-both-layers-group-and-ungroup-them.png', async () => {
    await type('v');
    await delay(200);
    await key('A', ['Control']);
    await delay(500);
    await type('g', ['Control']);
    await delay(800);
    await type('g', ['Control', 'Shift']);
    await delay(800);
  });

  await step('18-Copy-and-paste-through-the-paste-choice.png', async () => {
    await type('v');
    await delay(200);
    await key('A', ['Control']);
    await delay(300);
    await key('C', ['Control']);
    await delay(300);
    await key('V', ['Control', 'Shift']);
    await delay(900);
    await key('Return');
    await delay(1000);
  });

  await step('19-Add-a-Phone-size-to-the-boundary.png', async () => {
    await click(BOUNDARY_LABEL.x, BOUNDARY_LABEL.y);
    await delay(800);
    await wheel(PROPERTIES.x, PROPERTIES.y, 20);
    await delay(600);
    await click(SIZES_PLUS.x, SIZES_PLUS.y);
    await delay(600);
    await wheel(PROPERTIES.x, PROPERTIES.y, 20);
    await delay(500);
    await click(ADD_PHONE.x, ADD_PHONE.y);
    await delay(1600);
  });

  await step('20-Delete-removes-a-selected-layer-from-Layers.png', async () => {
    await click(LAYERS.top.x, LAYERS.top.y);
    await delay(500);
    await key('Delete');
    await delay(1300);
  });

  await step('21-Delete-removes-a-selected-boundary-from-Layers.png', async () => {
    await input({action: 'wheel', point: {x: window.x + LAYERS.top.x, y: window.y + LAYERS.top.y}, direction: 'up', count: 20});
    await delay(400);
    await click(SECOND_PAGE_ROW.x, SECOND_PAGE_ROW.y);
    await delay(500);
    await key('Delete');
    await delay(1300);
  });

  await step('22-Export-open.png', async () => {
    await type('e', ['Control']);
    await delay(1300);
  });

  await step('23-Surface-sweep-Export.png', async () => {
    await key('Escape');
    await delay(600);
    await type('e', ['Control']);
    await delay(1100);
  }, async () => {
    await key('Escape');
    await delay(500);
  });

  await step('24-History-open.png', async () => {
    await click(HISTORY_BUTTON.x, HISTORY_BUTTON.y);
    await delay(1300);
  });

  await step('25-Surface-sweep-History.png', async () => {
    await key('Escape');
    await delay(600);
    await click(HISTORY_BUTTON.x, HISTORY_BUTTON.y);
    await delay(1100);
  }, async () => {
    await key('Escape');
    await delay(500);
  });

  await step('26-Preview-open.png', async () => {
    await key('Return', ['Control']);
    await delay(3200);
  });

  await step('27-Surface-sweep-Preview.png', async () => {
    await key('Escape');
    await delay(900);
    await key('Return', ['Control']);
    await delay(3200);
  }, async () => {
    await key('Escape');
    await delay(900);
  });

  await step('28-Command-palette-open.png', async () => {
    await key('Escape');
    await delay(600);
    await type('/', ['Control']);
    await delay(900);
  });

  await step('29-Surface-sweep-Command-palette.png', async () => {
    await type('Keyboard shortcuts');
    await delay(600);
    await click(PALETTE_ROW.x, PALETTE_ROW.y);
    await delay(900);
    await key('Escape');
    await delay(500);
    await type('/', ['Control']);
    await delay(900);
  });

  await step('30-Keyboard-shortcuts-open.png', async () => {
    await type('Keyboard shortcuts');
    await delay(500);
    await click(PALETTE_ROW.x, PALETTE_ROW.y);
    await delay(1000);
  });

  await step('31-Surface-sweep-Keyboard-shortcuts.png', async () => {
    await key('Escape');
    await delay(600);
    await key('F1');
    await delay(1000);
  });

  await step('32-AI-settings-open.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('AI settings');
    await delay(1500);
  });

  await step('33-Surface-sweep-AI-settings.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('AI settings');
    await delay(1200);
  });

  await step('34-Project-brief-open.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('Project brief');
    await delay(1300);
  });

  await step('35-Surface-sweep-Project-brief.png', async () => {
    await key('Escape');
    await delay(600);
    await palette('Project brief');
    await delay(1100);
  });

  await step('36-Grid-settings-open.png', async () => {
    await key('Escape');
    await delay(600);
    await click(GRID_BUTTON.x, GRID_BUTTON.y);
    await delay(1000);
  });

  await step('37-Surface-sweep-Grid-settings.png', async () => {
    await key('Escape');
    await delay(600);
    await click(GRID_BUTTON.x, GRID_BUTTON.y);
    await delay(900);
  });

  await step('38-Surface-sweep-Keyboard-shortcuts-on-Home.png', async () => {
    await key('Escape');
    await delay(500);
    await goHome();
    await key('F1');
    await delay(1000);
  }, async () => {
    await key('Escape');
    await delay(600);
    await backToCanvas();
    await palette('Fit all boundaries');
    await delay(900);
  });

  await step('39-Ctrl-S-saves-the-project-into-a-temporary-file.png', async () => {
    await key('S', ['Control']);
    await delay(900);
    await click(SAVE.name.x, SAVE.name.y);
    await delay(300);
    await key('A', ['Control']);
    await type('Smoke canvas');
    await delay(300);
    await click(SAVE.submit.x, SAVE.submit.y);
    await waitForSavedProject('Smoke canvas.desegnos', 'Smoke canvas');
    await delay(1200);
  });

  await step('40-Reopen-the-saved-project-from-Home.png', async () => {
    await goHome();
    await waitForTitle('Desegnos', 'State 40 did not reach Home');
    await click(RECENT_ROW.x, RECENT_ROW.y);
    await waitForTitle(/Smoke canvas/, 'State 40 did not reopen the saved project');
    await delay(2000);
  });

  await step('41-Closed-surfaces-stay-closed-after-relaunch.png', async () => {
    await input({action: 'close'});
    await delay(900);
    if (app.exitCode === null) {
      await click(688, 481);
      await delay(400);
    }
    assert.equal(await Promise.race([
      childExit(app),
      delay(8000).then(() => { throw Error('The editor did not close cleanly'); }),
    ]), 0, 'The editor did not exit with status 0');
    app = spawn(binary, [], {
      cwd: root,
      env: {...process.env, DESEGNOS_NATIVE_BINARY: native},
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    app.stdout.pipe(log);
    app.stderr.pipe(log);
    appPid = app.pid;
    await waitForWindow();
    await delay(2600);
  });

  await input({action: 'close'});
  await delay(200);
} catch (error) {
  console.error(error.stack ?? error.message);
  process.exitCode = 1;
  await debugShot('fatal');
} finally {
  if (app.exitCode === null) {
    app.kill('SIGTERM');
    await childExit(app);
  }
  log.end();
  await writeFile(join(evidence, 'result.json'), JSON.stringify({
    window: WINDOW,
    theme: THEME,
    captured,
    skipped,
    shots,
  }, null, 2));
  console.log(`\n${captured.length}/${captured.length + skipped.length} states captured into ${shots}`);
  if (skipped.length) {
    console.log('Skipped states:');
    for (const item of skipped) console.log(`  ${item.file}: ${item.reason}`);
    process.exitCode = 1;
  }
}
